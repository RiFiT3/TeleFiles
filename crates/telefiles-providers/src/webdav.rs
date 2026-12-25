use crate::provider::StorageProvider;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use subtle::ConstantTimeEq;
use telefiles_core::error::{Result, TeleFilesError};
use telefiles_core::index::{IndexNode, IndexStore, NodeKind, normalize_path, parent_of};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;

/// Lightweight authenticated loopback HTTP/1.1 WebDAV bridge used ONLY for `rclone mount`.
/// Never serves UI HTML/JS; binds strictly to `127.0.0.1:0` with a random bearer token.
pub struct LoopbackWebDav {
    pub addr: SocketAddr,
    pub token: String,
    shutdown_tx: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl LoopbackWebDav {
    pub async fn start(
        provider: Arc<dyn StorageProvider>,
        index: Arc<Mutex<IndexStore>>,
        temp_dir: PathBuf,
        encrypt_uploads: bool,
    ) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| TeleFilesError::io("binding loopback WebDAV bridge", e))?;
        let addr = listener
            .local_addr()
            .map_err(|e| TeleFilesError::io("reading loopback WebDAV addr", e))?;
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let tok_clone = token.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accept = listener.accept() => {
                        let Ok((stream, _)) = accept else { continue };
                        let prov = Arc::clone(&provider);
                        let idx = Arc::clone(&index);
                        let td = temp_dir.clone();
                        let tok = tok_clone.clone();
                        tokio::spawn(async move {
                            let _ = handle_conn(stream, prov, idx, td, &tok, encrypt_uploads).await;
                        });
                    }
                }
            }
        });
        Ok(Self {
            addr,
            token,
            shutdown_tx,
            task,
        })
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn stop(self) {
        let _ = self.shutdown_tx.send(true);
        self.task.abort();
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn percent_decode_path(raw: &str) -> String {
    let path_only = raw.split('?').next().unwrap_or(raw);
    let mut out = Vec::with_capacity(path_only.len());
    let bytes = path_only.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(b) = u8::from_str_radix(hex_str, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    normalize_path(&String::from_utf8_lossy(&out))
}

fn percent_encode_href(path: &str) -> String {
    let mut out = String::new();
    for seg in path.split('/') {
        if seg.is_empty() {
            continue;
        }
        out.push('/');
        for b in seg.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    if out.is_empty() { "/".to_string() } else { out }
}

fn format_prop_entry(node: &IndexNode) -> String {
    let href = if node.kind == NodeKind::Dir && node.path != "/" {
        format!("{}/", percent_encode_href(&node.path))
    } else {
        percent_encode_href(&node.path)
    };
    let res_type = if node.kind == NodeKind::Dir {
        "<D:collection/>"
    } else {
        ""
    };
    let name = xml_escape(&node.name);
    let modified = chrono::DateTime::from_timestamp_millis(node.mtime_ms.max(0))
        .map(|dt| dt.to_rfc2822().replace("+0000", "GMT"))
        .unwrap_or_else(|| "Thu, 01 Jan 1970 00:00:00 GMT".into());
    let etag = xml_escape(&node.etag());
    format!(
        "<D:response><D:href>{href}</D:href><D:propstat><D:prop>\
        <D:displayname>{name}</D:displayname>\
        <D:resourcetype>{res_type}</D:resourcetype>\
        <D:getcontentlength>{}</D:getcontentlength>\
        <D:getcontenttype>{}</D:getcontenttype>\
        <D:getlastmodified>{modified}</D:getlastmodified>\
        <D:getetag>\"{etag}\"</D:getetag>\
        </D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
        if node.kind == NodeKind::Dir {
            0
        } else {
            node.size
        },
        xml_escape(&node.mime),
    )
}

async fn write_simple(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes()).await;
    if !body.is_empty() {
        let _ = stream.write_all(body).await;
    }
    let _ = stream.flush().await;
}

async fn handle_conn(
    stream: TcpStream,
    provider: Arc<dyn StorageProvider>,
    index: Arc<Mutex<IndexStore>>,
    temp_dir: PathBuf,
    expected_token: &str,
    encrypt_uploads: bool,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).await? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        let mut s = reader.into_inner();
        write_simple(&mut s, "400 Bad Request", "text/plain", b"Bad Request").await;
        return Ok(());
    }
    let method = parts[0].to_ascii_uppercase();
    let req_path = percent_decode_path(parts[1]);

    let mut headers: HashMap<String, String> = HashMap::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    // Constant-time bearer token check
    let auth_ok = headers
        .get("authorization")
        .and_then(|h| {
            h.strip_prefix("Bearer ")
                .or_else(|| h.strip_prefix("bearer "))
        })
        .map(|tok| tok.as_bytes().ct_eq(expected_token.as_bytes()).into())
        .unwrap_or(false);
    if !auth_ok {
        let mut s = reader.into_inner();
        write_simple(&mut s, "401 Unauthorized", "text/plain", b"Unauthorized").await;
        return Ok(());
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    match method.as_str() {
        "OPTIONS" => {
            let mut s = reader.into_inner();
            let resp = "HTTP/1.1 200 OK\r\nDAV: 1, 2\r\nAllow: OPTIONS, PROPFIND, GET, HEAD, PUT, DELETE, MKCOL, MOVE\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = s.write_all(resp.as_bytes()).await;
        }
        "PROPFIND" => {
            // Drain request body if any
            if content_len > 0 && content_len <= 64 * 1024 {
                let mut sink = vec![0u8; content_len];
                let _ = reader.read_exact(&mut sink).await;
            }
            let depth = headers.get("depth").map(String::as_str).unwrap_or("1");
            let mut entries = Vec::new();
            let found = {
                let guard = index.lock().await;
                if let Some(node) = guard.get(&req_path).cloned() {
                    if !node.is_trashed() {
                        entries.push(format_prop_entry(&node));
                        if node.kind == NodeKind::Dir && depth != "0" {
                            for child in guard.list(&req_path) {
                                entries.push(format_prop_entry(child));
                            }
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            let mut s = reader.into_inner();
            if !found {
                write_simple(&mut s, "404 Not Found", "text/plain", b"Not Found").await;
            } else {
                let xml = format!(
                    "<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\">{}</D:multistatus>",
                    entries.join("")
                );
                write_simple(
                    &mut s,
                    "207 Multi-Status",
                    "application/xml; charset=utf-8",
                    xml.as_bytes(),
                )
                .await;
            }
        }
        "HEAD" | "GET" => {
            let node_opt = {
                let guard = index.lock().await;
                guard
                    .get(&req_path)
                    .cloned()
                    .filter(|n| !n.is_trashed() && n.kind == NodeKind::File)
            };
            let mut s = reader.into_inner();
            let Some(node) = node_opt else {
                write_simple(&mut s, "404 Not Found", "text/plain", b"Not Found").await;
                return Ok(());
            };
            if method == "HEAD" {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                    node.mime, node.size
                );
                let _ = s.write_all(hdr.as_bytes()).await;
                return Ok(());
            }
            if let Some(range_hdr) = headers.get("range")
                && let Some((start, end)) = parse_http_range(range_hdr, node.size)
            {
                match provider.download_range(&node, start, end).await {
                    Ok(bytes) => {
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Type: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            node.mime,
                            node.size,
                            bytes.len()
                        );
                        let _ = s.write_all(hdr.as_bytes()).await;
                        let _ = s.write_all(&bytes).await;
                        return Ok(());
                    }
                    Err(e) => {
                        write_simple(
                            &mut s,
                            "502 Bad Gateway",
                            "text/plain",
                            e.to_string().as_bytes(),
                        )
                        .await;
                        return Ok(());
                    }
                }
            }
            let tmp_dl = temp_dir.join(format!("dav-dl-{}", uuid::Uuid::new_v4()));
            let (_tx, rx) = watch::channel(false);
            let prog = Arc::new(|_d, _t| {});
            match provider.download_file(&node, &tmp_dl, rx, prog).await {
                Ok(len) => {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                        node.mime
                    );
                    let _ = s.write_all(hdr.as_bytes()).await;
                    if let Ok(mut f) = tokio::fs::File::open(&tmp_dl).await {
                        let _ = tokio::io::copy(&mut f, &mut s).await;
                    }
                    let _ = tokio::fs::remove_file(&tmp_dl).await;
                }
                Err(e) => {
                    write_simple(
                        &mut s,
                        "502 Bad Gateway",
                        "text/plain",
                        e.to_string().as_bytes(),
                    )
                    .await;
                }
            }
        }
        "MKCOL" => {
            let mut idx = index.lock().await;
            let res = provider.mkdir(&req_path, &mut idx).await;
            let mut s = reader.into_inner();
            match res {
                Ok(_) => write_simple(&mut s, "201 Created", "text/plain", b"").await,
                Err(e) => {
                    write_simple(
                        &mut s,
                        "500 Internal Server Error",
                        "text/plain",
                        e.to_string().as_bytes(),
                    )
                    .await
                }
            }
        }
        "PUT" => {
            let _ = std::fs::create_dir_all(&temp_dir);
            let tmp_up = temp_dir.join(format!("dav-up-{}", uuid::Uuid::new_v4()));
            {
                let mut f = tokio::fs::File::create(&tmp_up).await?;
                let mut rem = content_len;
                let mut buf = vec![0u8; 64 * 1024];
                while rem > 0 {
                    let to_read = rem.min(buf.len());
                    let n = reader.read(&mut buf[..to_read]).await?;
                    if n == 0 {
                        break;
                    }
                    f.write_all(&buf[..n]).await?;
                    rem -= n;
                }
                f.flush().await?;
            }
            let dir = parent_of(&req_path);
            let fname = req_path.rsplit('/').next().unwrap_or("file").to_string();
            let (_tx, rx) = watch::channel(false);
            let prog = Arc::new(|_d, _t| {});
            let mut idx = index.lock().await;
            let res = provider
                .upload_file(&tmp_up, &dir, &fname, encrypt_uploads, &mut idx, rx, prog)
                .await;
            let _ = tokio::fs::remove_file(&tmp_up).await;
            let mut s = reader.into_inner();
            match res {
                Ok(_) => write_simple(&mut s, "201 Created", "text/plain", b"").await,
                Err(e) => {
                    write_simple(
                        &mut s,
                        "500 Internal Server Error",
                        "text/plain",
                        e.to_string().as_bytes(),
                    )
                    .await
                }
            }
        }
        "DELETE" => {
            let mut idx = index.lock().await;
            let res = provider.move_to_trash(&req_path, &mut idx).await;
            let mut s = reader.into_inner();
            match res {
                Ok(()) => write_simple(&mut s, "204 No Content", "text/plain", b"").await,
                Err(e) => {
                    write_simple(
                        &mut s,
                        "404 Not Found",
                        "text/plain",
                        e.to_string().as_bytes(),
                    )
                    .await
                }
            }
        }
        "MOVE" => {
            let dest = headers.get("destination").and_then(|d| {
                url::Url::parse(d)
                    .ok()
                    .map(|u| percent_decode_path(u.path()))
                    .or_else(|| Some(percent_decode_path(d)))
            });
            let mut s = reader.into_inner();
            let Some(dest_path) = dest else {
                write_simple(
                    &mut s,
                    "400 Bad Request",
                    "text/plain",
                    b"Missing Destination header",
                )
                .await;
                return Ok(());
            };
            let mut idx = index.lock().await;
            match provider
                .rename_or_move(&req_path, &dest_path, &mut idx)
                .await
            {
                Ok(()) => write_simple(&mut s, "201 Created", "text/plain", b"").await,
                Err(e) => {
                    write_simple(
                        &mut s,
                        "500 Internal Server Error",
                        "text/plain",
                        e.to_string().as_bytes(),
                    )
                    .await
                }
            }
        }
        _ => {
            let mut s = reader.into_inner();
            write_simple(&mut s, "405 Method Not Allowed", "text/plain", b"").await;
        }
    }
    Ok(())
}

fn parse_http_range(hdr: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let spec = hdr.strip_prefix("bytes=")?;
    let (a, b) = spec.split_once('-')?;
    let start: u64 = if a.is_empty() {
        let suffix: u64 = b.parse().ok()?;
        total.saturating_sub(suffix)
    } else {
        a.parse().ok()?
    };
    let end: u64 = if b.is_empty() || a.is_empty() {
        total - 1
    } else {
        b.parse::<u64>().ok()?.min(total - 1)
    };
    if start > end || start >= total {
        return None;
    }
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockStorageProvider;
    use telefiles_core::index::DriveKind;

    #[tokio::test]
    async fn webdav_propfind_put_get_range_delete_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let prov = Arc::new(MockStorageProvider::new(
            "tg-1",
            "Test",
            DriveKind::Telegram,
            None,
        ));
        let idx = Arc::new(Mutex::new(IndexStore::new("tg-1")));
        let dav = LoopbackWebDav::start(prov, idx, tmp.path().to_path_buf(), false)
            .await
            .unwrap();
        let client = reqwest::Client::new();

        // Unauthorized rejected
        let unauth = client
            .request(
                reqwest::Method::from_bytes(b"PROPFIND").unwrap(),
                format!("{}/", dav.url()),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status().as_u16(), 401);

        // MKCOL + PUT + GET Range + DELETE
        let r = client
            .request(
                reqwest::Method::from_bytes(b"MKCOL").unwrap(),
                format!("{}/Notes", dav.url()),
            )
            .bearer_auth(&dav.token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 201);

        let r = client
            .put(format!("{}/Notes/hello.txt", dav.url()))
            .bearer_auth(&dav.token)
            .body("Hello WebDAV World!")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 201);

        let r = client
            .get(format!("{}/Notes/hello.txt", dav.url()))
            .bearer_auth(&dav.token)
            .header("Range", "bytes=6-11")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 206);
        assert_eq!(r.text().await.unwrap(), "WebDAV");

        let r = client
            .delete(format!("{}/Notes/hello.txt", dav.url()))
            .bearer_auth(&dav.token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 204);

        dav.stop();
    }
}
