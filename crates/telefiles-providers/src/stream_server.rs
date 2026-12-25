use crate::provider::StorageProvider;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use subtle::ConstantTimeEq;
use telefiles_core::error::{Result, TeleFilesError};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
pub enum StreamSource {
    LocalFile {
        path: PathBuf,
        mime: String,
        name: String,
    },
    ProviderRange {
        provider: Arc<dyn StorageProvider>,
        node: telefiles_core::index::IndexNode,
    },
}

struct RegisteredMedia {
    source: StreamSource,
    subtitle_vtt: Option<Vec<u8>>,
}

/// Token-scoped HTTP/1.1 range streaming server for:
/// - Loopback playback (`127.0.0.1:0`) — embedded player, VLC handoff, encrypted video thumbnails
/// - Scoped LAN TV casting (`<lan_ip>:0`) — Chromecast & DLNA/UPnP with WebVTT CORS support
///
/// Never serves UI HTML/JS. Every URL requires a random 256-bit unguessable token.
pub struct StreamServer {
    pub addr: SocketAddr,
    entries: Arc<RwLock<HashMap<String, RegisteredMedia>>>,
    shutdown_tx: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl StreamServer {
    pub async fn start_loopback() -> Result<Self> {
        Self::bind(IpAddr::V4(Ipv4Addr::LOCALHOST)).await
    }

    pub async fn start_lan(bind_ip: IpAddr) -> Result<Self> {
        Self::bind(bind_ip).await
    }

    async fn bind(ip: IpAddr) -> Result<Self> {
        let listener = TcpListener::bind(SocketAddr::new(ip, 0))
            .await
            .map_err(|e| TeleFilesError::io("binding media stream server", e))?;
        let addr = listener
            .local_addr()
            .map_err(|e| TeleFilesError::io("reading media stream addr", e))?;
        let entries: Arc<RwLock<HashMap<String, RegisteredMedia>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let entries_bg = Arc::clone(&entries);
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { continue };
                        let map = Arc::clone(&entries_bg);
                        tokio::spawn(async move {
                            let _ = handle_conn(stream, map).await;
                        });
                    }
                }
            }
        });

        Ok(Self {
            addr,
            entries,
            shutdown_tx,
            task,
        })
    }

    /// Registers a media source and returns `(token, media_url, optional_subtitle_url)`.
    pub fn register(
        &self,
        source: StreamSource,
        subtitle_vtt: Option<Vec<u8>>,
    ) -> (String, String, Option<String>) {
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let ext = match &source {
            StreamSource::LocalFile { name, .. } => name.as_str(),
            StreamSource::ProviderRange { node, .. } => node.name.as_str(),
        };
        let ext = {
            let raw = ext.rsplit('.').next().unwrap_or("bin").to_ascii_lowercase();
            if raw.chars().all(|c| c.is_ascii_alphanumeric()) && raw.len() <= 8 {
                raw
            } else {
                "bin".to_string()
            }
        };
        let has_sub = subtitle_vtt.is_some();
        if let Ok(mut map) = self.entries.write() {
            map.insert(
                token.clone(),
                RegisteredMedia {
                    source,
                    subtitle_vtt,
                },
            );
        }
        let base = format!("http://{}/s/{token}", self.addr);
        let media_url = format!("{base}/media.{ext}");
        let sub_url = has_sub.then(|| format!("{base}/sub.vtt"));
        (token, media_url, sub_url)
    }

    pub fn unregister(&self, token: &str) {
        if let Ok(mut map) = self.entries.write() {
            map.remove(token);
        }
    }

    pub fn stop(self) {
        let _ = self.shutdown_tx.send(true);
        self.task.abort();
    }
}

impl Drop for StreamServer {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        self.task.abort();
    }
}

impl std::fmt::Debug for StreamServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamServer")
            .field("addr", &self.addr)
            .finish()
    }
}

fn find_entry_ct(
    entries: &RwLock<HashMap<String, RegisteredMedia>>,
    token: &str,
) -> Option<(StreamSource, Option<Vec<u8>>)> {
    let guard = entries.read().ok()?;
    for (k, v) in guard.iter() {
        if bool::from(k.as_bytes().ct_eq(token.as_bytes())) {
            return Some((v.source.clone(), v.subtitle_vtt.clone()));
        }
    }
    None
}

async fn write_headers(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    extra: &[(&str, String)],
    content_len: u64,
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {content_len}\r\n\
         Accept-Ranges: bytes\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, HEAD, OPTIONS\r\n\
         Access-Control-Allow-Headers: Range, Content-Type\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n"
    );
    for (k, v) in extra {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await
}

fn parse_range(hdr: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let spec = hdr.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (a, b) = first.split_once('-')?;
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

async fn handle_conn(
    stream: TcpStream,
    entries: Arc<RwLock<HashMap<String, RegisteredMedia>>>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).await? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        let mut s = reader.into_inner();
        let _ = write_headers(&mut s, "400 Bad Request", "text/plain", &[], 0).await;
        return Ok(());
    }
    let method = parts[0].to_ascii_uppercase();
    let raw_target = parts[1].split('?').next().unwrap_or(parts[1]);

    let mut range_hdr: Option<String> = None;
    let mut total_hdr_bytes = 0usize;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        total_hdr_bytes += n;
        if n == 0 || line == "\r\n" || line == "\n" || total_hdr_bytes > 16384 {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("range")
        {
            range_hdr = Some(v.trim().to_string());
        }
    }

    let mut s = reader.into_inner();
    if method == "OPTIONS" {
        let _ = write_headers(&mut s, "204 No Content", "text/plain", &[], 0).await;
        return Ok(());
    }
    if method != "GET" && method != "HEAD" {
        let _ = write_headers(&mut s, "405 Method Not Allowed", "text/plain", &[], 0).await;
        return Ok(());
    }

    // Expected path: /s/<token>/<filename>
    let mut segs = raw_target.trim_start_matches('/').splitn(3, '/');
    let prefix = segs.next().unwrap_or("");
    let token = segs.next().unwrap_or("");
    let item = segs.next().unwrap_or("");
    if prefix != "s" || token.is_empty() {
        let _ = write_headers(&mut s, "403 Forbidden", "text/plain", &[], 0).await;
        return Ok(());
    }

    let Some((source, sub_vtt)) = find_entry_ct(&entries, token) else {
        let _ = write_headers(&mut s, "404 Not Found", "text/plain", &[], 0).await;
        return Ok(());
    };

    if item == "sub.vtt" {
        let Some(vtt) = sub_vtt else {
            let _ = write_headers(&mut s, "404 Not Found", "text/plain", &[], 0).await;
            return Ok(());
        };
        write_headers(
            &mut s,
            "200 OK",
            "text/vtt; charset=utf-8",
            &[],
            vtt.len() as u64,
        )
        .await?;
        if method == "GET" {
            let _ = s.write_all(&vtt).await;
        }
        let _ = s.flush().await;
        return Ok(());
    }

    match source {
        StreamSource::LocalFile { path, mime, .. } => {
            let Ok(mut file) = tokio::fs::File::open(&path).await else {
                let _ = write_headers(&mut s, "404 Not Found", "text/plain", &[], 0).await;
                return Ok(());
            };
            let total = file.metadata().await?.len();
            let (status, start, end, extra) =
                match range_hdr.as_deref().and_then(|r| parse_range(r, total)) {
                    Some((a, b)) => (
                        "206 Partial Content",
                        a,
                        b,
                        vec![("Content-Range", format!("bytes {a}-{b}/{total}"))],
                    ),
                    None => {
                        if range_hdr.is_some() && total > 0 {
                            let _ = write_headers(
                                &mut s,
                                "416 Range Not Satisfiable",
                                "text/plain",
                                &[("Content-Range", format!("bytes */{total}"))],
                                0,
                            )
                            .await;
                            return Ok(());
                        }
                        ("200 OK", 0, total.saturating_sub(1), vec![])
                    }
                };
            let len = if total == 0 { 0 } else { end - start + 1 };
            write_headers(&mut s, status, &mime, &extra, len).await?;
            if method == "GET" && len > 0 {
                file.seek(std::io::SeekFrom::Start(start)).await?;
                let mut rem = len;
                let mut buf = vec![0u8; 64 * 1024];
                while rem > 0 {
                    let take = (rem as usize).min(buf.len());
                    let n = file.read(&mut buf[..take]).await?;
                    if n == 0 {
                        break;
                    }
                    if s.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    rem -= n as u64;
                }
            }
            let _ = s.flush().await;
        }
        StreamSource::ProviderRange { provider, node } => {
            let size = node.size;
            let mime = &node.mime;
            let (status, start, end, extra) =
                match range_hdr.as_deref().and_then(|r| parse_range(r, size)) {
                    Some((a, b)) => (
                        "206 Partial Content",
                        a,
                        b,
                        vec![("Content-Range", format!("bytes {a}-{b}/{size}"))],
                    ),
                    None => {
                        if range_hdr.is_some() && size > 0 {
                            let _ = write_headers(
                                &mut s,
                                "416 Range Not Satisfiable",
                                "text/plain",
                                &[("Content-Range", format!("bytes */{size}"))],
                                0,
                            )
                            .await;
                            return Ok(());
                        }
                        ("200 OK", 0, size.saturating_sub(1), vec![])
                    }
                };
            let len = if size == 0 { 0 } else { end - start + 1 };
            if method == "HEAD" || len == 0 {
                write_headers(&mut s, status, mime, &extra, len).await?;
                let _ = s.flush().await;
                return Ok(());
            }
            // Stream in bounded 1 MiB chunks so large videos never bloat RAM.
            const CHUNK: u64 = 1024 * 1024;
            let first_end = (start + CHUNK.min(len) - 1).min(end);
            match provider.download_range(&node, start, first_end).await {
                Ok(first_bytes) => {
                    write_headers(&mut s, status, mime, &extra, len).await?;
                    let mut pos = start;
                    let mut rem = len;
                    if !first_bytes.is_empty() {
                        let use_len = first_bytes.len().min(rem as usize);
                        if s.write_all(&first_bytes[..use_len]).await.is_err() {
                            return Ok(());
                        }
                        pos += use_len as u64;
                        rem -= use_len as u64;
                    }
                    while rem > 0 {
                        let chunk_end = (pos + CHUNK.min(rem) - 1).min(end);
                        match provider.download_range(&node, pos, chunk_end).await {
                            Ok(bytes) if !bytes.is_empty() => {
                                let take = bytes.len().min(rem as usize);
                                if s.write_all(&bytes[..take]).await.is_err() {
                                    break;
                                }
                                pos += take as u64;
                                rem -= take as u64;
                            }
                            _ => break,
                        }
                    }
                }
                Err(_) => {
                    let _ = write_headers(&mut s, "502 Bad Gateway", "text/plain", &[], 0).await;
                }
            }
            let _ = s.flush().await;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockStorageProvider;
    use telefiles_core::index::{DriveKind, IndexStore};
    use tokio::sync::watch;

    #[tokio::test]
    async fn stream_server_enforces_token_ranges_and_vtt() {
        let srv = StreamServer::start_loopback().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let file_path = tmp.path().join("sample.mp4");
        std::fs::write(&file_path, b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ").unwrap();

        let vtt = b"WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nHello TV!\n".to_vec();
        let (tok, media_url, sub_url) = srv.register(
            StreamSource::LocalFile {
                path: file_path.clone(),
                mime: "video/mp4".into(),
                name: "sample.mp4".into(),
            },
            Some(vtt),
        );

        let client = reqwest::Client::new();
        // Wrong token rejected
        let bad = client
            .get(format!("http://{}/s/badtoken/media.mp4", srv.addr))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status().as_u16(), 404);

        // Range request on local file
        let r = client
            .get(&media_url)
            .header("Range", "bytes=10-15")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 206);
        assert_eq!(r.text().await.unwrap(), "ABCDEF");

        // Subtitle VTT with CORS header
        let sub = client.get(sub_url.unwrap()).send().await.unwrap();
        assert_eq!(sub.status().as_u16(), 200);
        assert_eq!(
            sub.headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
        assert!(sub.text().await.unwrap().contains("Hello TV!"));

        // ProviderRange streaming
        let prov = Arc::new(MockStorageProvider::new(
            "tg-1",
            "Mock",
            DriveKind::Telegram,
            None,
        ));
        let mut idx = IndexStore::new("tg-1");
        let (_tx, rx) = watch::channel(false);
        let prog = Arc::new(|_, _| {});
        let node = prov
            .upload_file(&file_path, "/", "sample.mp4", false, &mut idx, rx, prog)
            .await
            .unwrap();
        let (_tok2, p_url, _) = srv.register(
            StreamSource::ProviderRange {
                provider: prov,
                node,
            },
            None,
        );
        let pr = client
            .get(&p_url)
            .header("Range", "bytes=2-5")
            .send()
            .await
            .unwrap();
        assert_eq!(pr.status().as_u16(), 206);
        assert_eq!(pr.text().await.unwrap(), "2345");

        srv.unregister(&tok);
        let gone = client.get(&media_url).send().await.unwrap();
        assert_eq!(gone.status().as_u16(), 404);
        srv.stop();
    }
}
