use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use telefiles_core::SecretStore;
use telefiles_core::index::IndexStore;
use telefiles_providers::{GoogleDriveProvider, StorageProvider};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

/// Lightweight real HTTP mock of Google Drive API v3 for deterministic end-to-end testing.
async fn spawn_mock_gdrive() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");

    let files: Arc<Mutex<HashMap<String, serde_json::Value>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let blobs: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
    let seq: Arc<Mutex<u64>> = Arc::new(Mutex::new(1));

    files.lock().unwrap().insert(
        "f-doc1".into(),
        json!({
            "id": "f-doc1",
            "name": "Notes.txt",
            "mimeType": "text/plain",
            "size": "11",
            "parents": ["root"],
            "modifiedTime": "2026-12-20T10:00:00Z",
            "createdTime": "2026-12-20T10:00:00Z",
            "starred": false,
            "trashed": false
        }),
    );
    blobs
        .lock()
        .unwrap()
        .insert("f-doc1".into(), b"Hello Drive".to_vec());

    let base_for_sessions = base.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let files = Arc::clone(&files);
            let blobs = Arc::clone(&blobs);
            let seq = Arc::clone(&seq);
            let base_url = base_for_sessions.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                let raw = &buf[..n];
                let hdr_end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(n);
                let hdr_str = String::from_utf8_lossy(&raw[..hdr_end]);
                let body = &raw[(hdr_end + 4).min(n)..];
                let mut lines = hdr_str.lines();
                let req_line = lines.next().unwrap_or("");
                let mut parts = req_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let target = parts.next().unwrap_or("");

                let respond_json = |code: &str, v: serde_json::Value, extra: &str| {
                    let s = v.to_string();
                    format!(
                        "HTTP/1.1 {code}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{s}",
                        s.len()
                    )
                };

                let resp_bytes: Vec<u8> = if target.starts_with("/drive/v3/files/root") {
                    respond_json("200 OK", json!({"id": "root"}), "").into_bytes()
                } else if target.starts_with("/drive/v3/about") {
                    respond_json(
                        "200 OK",
                        json!({"user":{"emailAddress":"tester@example.invalid","displayName":"Tester"},"storageQuota":{"usage":"11","limit":"1000000"}}),
                        "",
                    )
                    .into_bytes()
                } else if target.starts_with("/drive/v3/changes/startPageToken") {
                    respond_json("200 OK", json!({"startPageToken": "tok-1"}), "").into_bytes()
                } else if target.starts_with("/drive/v3/changes?") {
                    respond_json(
                        "200 OK",
                        json!({
                            "newStartPageToken": "tok-2",
                            "changes": [{
                                "fileId": "f-delta",
                                "removed": false,
                                "file": {
                                    "id": "f-delta",
                                    "name": "DeltaAdded.md",
                                    "mimeType": "text/markdown",
                                    "size": "5",
                                    "parents": ["root"],
                                    "modifiedTime": "2026-12-25T09:00:00Z",
                                    "starred": true,
                                    "trashed": false
                                }
                            }]
                        }),
                        "",
                    )
                    .into_bytes()
                } else if method == "GET" && target.starts_with("/drive/v3/files?") {
                    let list: Vec<_> = files.lock().unwrap().values().cloned().collect();
                    respond_json("200 OK", json!({"files": list}), "").into_bytes()
                } else if method == "GET" && target.contains("alt=media") {
                    let id = target
                        .trim_start_matches("/drive/v3/files/")
                        .split('?')
                        .next()
                        .unwrap_or("");
                    let data = blobs.lock().unwrap().get(id).cloned().unwrap_or_default();
                    let range_hdr = hdr_str
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .unwrap_or("");
                    if let Some((_, spec)) = range_hdr.split_once("bytes=") {
                        let (a, b) = spec.trim().split_once('-').unwrap_or(("0", "0"));
                        let s: usize = a.parse().unwrap_or(0);
                        let e: usize = b
                            .parse()
                            .unwrap_or(data.len().saturating_sub(1))
                            .min(data.len().saturating_sub(1));
                        let slice = &data[s..=e];
                        let mut out = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {s}-{e}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len(),
                            slice.len()
                        )
                        .into_bytes();
                        out.extend_from_slice(slice);
                        out
                    } else {
                        let mut out = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        )
                        .into_bytes();
                        out.extend_from_slice(&data);
                        out
                    }
                } else if method == "POST"
                    && target.starts_with("/upload/drive/v3/files?uploadType=resumable")
                {
                    let loc = format!("Location: {base_url}/upload-session/1\r\n");
                    respond_json("200 OK", json!({}), &loc).into_bytes()
                } else if method == "PUT" && target.starts_with("/upload-session/") {
                    let id = {
                        let mut s = seq.lock().unwrap();
                        *s += 1;
                        format!("f-up-{}", *s)
                    };
                    let meta = json!({
                        "id": id,
                        "name": "Uploaded.txt",
                        "mimeType": "text/plain",
                        "size": body.len().to_string(),
                        "parents": ["root"],
                        "modifiedTime": "2026-12-25T09:10:00Z",
                        "starred": false,
                        "trashed": false
                    });
                    files.lock().unwrap().insert(id.clone(), meta.clone());
                    blobs.lock().unwrap().insert(id, body.to_vec());
                    respond_json("200 OK", meta, "").into_bytes()
                } else if method == "PATCH" && target.starts_with("/drive/v3/files/") {
                    let id = target
                        .trim_start_matches("/drive/v3/files/")
                        .split('?')
                        .next()
                        .unwrap_or("");
                    let patch: serde_json::Value =
                        serde_json::from_slice(body).unwrap_or(json!({}));
                    let mut map = files.lock().unwrap();
                    let entry = map
                        .entry(id.to_string())
                        .or_insert_with(|| json!({"id": id}));
                    if let (Some(obj), Some(pobj)) = (entry.as_object_mut(), patch.as_object()) {
                        for (k, v) in pobj {
                            obj.insert(k.clone(), v.clone());
                        }
                    }
                    respond_json("200 OK", entry.clone(), "").into_bytes()
                } else {
                    respond_json("404 Not Found", json!({"error": target}), "").into_bytes()
                };
                let _ = stream.write_all(&resp_bytes).await;
                let _ = stream.flush().await;
            });
        }
    });

    base
}

#[tokio::test]
async fn gdrive_full_scan_delta_sync_upload_and_range_download() {
    let base = spawn_mock_gdrive().await;
    let tmp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(SecretStore::file_only(tmp.path()));
    let gd = GoogleDriveProvider::with_endpoints(
        tmp.path(),
        secrets,
        &format!("{base}/drive/v3"),
        &format!("{base}/upload/drive/v3"),
        &format!("{base}/token"),
    );
    gd.set_tokens(
        "fake-access",
        "fake-refresh",
        chrono::Utc::now().timestamp_millis() + 3_600_000,
        "tester@example.invalid",
        "test",
    )
    .unwrap();

    let mut idx = IndexStore::new("gdrive");
    let scanned = gd.sync(&mut idx, true).await.unwrap();
    assert_eq!(scanned, 1);
    let node = idx.get("/Notes.txt").unwrap().clone();
    let slice = gd.download_range(&node, 6, 10).await.unwrap();
    assert_eq!(slice, b"Drive");

    // Incremental delta sync via changes.list adds DeltaAdded.md
    let delta = gd.sync(&mut idx, false).await.unwrap();
    assert_eq!(delta, 1);
    assert!(idx.get("/DeltaAdded.md").unwrap().favorite);

    // Resumable upload
    let src = tmp.path().join("Uploaded.txt");
    std::fs::write(&src, b"Resumable Rust payload").unwrap();
    let (_tx, rx) = watch::channel(false);
    let up = gd
        .upload_file(
            &src,
            "/",
            "Uploaded.txt",
            false,
            &mut idx,
            rx,
            Arc::new(|_, _| {}),
        )
        .await
        .unwrap();
    assert_eq!(up.size, 22);

    // Trash & restore
    gd.move_to_trash("/Notes.txt", &mut idx).await.unwrap();
    assert_eq!(idx.list_trashed().len(), 1);
    gd.restore_from_trash("/Notes.txt", &mut idx).await.unwrap();
    assert_eq!(idx.list_trashed().len(), 0);
}
