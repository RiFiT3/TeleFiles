use aes::cipher::{KeyIvInit, StreamCipher};
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use telefiles_core::error::{Result, TeleFilesError};
use telefiles_core::proxy::{ProxyKind, ProxyServer, open_http_connect_tunnel};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

type Aes256Ctr = ctr::Ctr128BE<aes::Aes256>;

/// Default Telegram DC2 address used for credential-free proxy reachability probes.
const PROBE_DC_IP: &str = "149.154.167.51";
const PROBE_DC_PORT: u16 = 443;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyProbeStatus {
    Responded,
    Reachable,
    Unreachable,
}

#[derive(Debug, Clone)]
pub struct ProxyProbeResult {
    pub status: ProxyProbeStatus,
    pub latency_ms: u64,
    pub detail: String,
}

/// Official Telegram production DC IPv4/IPv6 mapping (used when MTProto proxy handshake needs `dc_id`).
pub fn dc_id_for_ip(ip: &str, custom_map: &HashMap<String, i16>) -> i16 {
    if let Some(&dc) = custom_map.get(ip) {
        return dc;
    }
    match ip {
        "149.154.175.50" | "149.154.175.53" | "2001:b28:f23d:f001::a" => 1,
        "149.154.167.50" | "149.154.167.51" | "149.154.167.41" | "2001:67c:4e8:f002::a" => 2,
        "149.154.175.100" | "2001:b28:f23d:f003::a" => 3,
        "149.154.167.91" | "149.154.167.92" | "2001:67c:4e8:f004::a" => 4,
        "91.108.56.130" | "91.108.56.100" | "91.108.56.165" | "2001:b28:f23f:f005::a" => 5,
        _ => 2,
    }
}

/// Probes any SOCKS5, HTTP, or MTProto proxy without needing Telegram API credentials.
pub async fn probe_proxy(proxy: &ProxyServer, timeout: Duration) -> ProxyProbeResult {
    let start = Instant::now();
    let res = tokio::time::timeout(timeout, async {
        match proxy.kind {
            ProxyKind::Socks5 => {
                let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
                    .await
                    .map_err(|e| format!("Connect failed: {e}"))?;
                let has_auth = !proxy.username.is_empty() || !proxy.password.is_empty();
                let greet: &[u8] = if has_auth { &[5, 2, 0, 2] } else { &[5, 1, 0] };
                stream
                    .write_all(greet)
                    .await
                    .map_err(|e| format!("Write failed: {e}"))?;
                let mut resp = [0u8; 2];
                stream
                    .read_exact(&mut resp)
                    .await
                    .map_err(|e| format!("No SOCKS5 reply: {e}"))?;
                if resp[0] != 5 {
                    return Ok((
                        ProxyProbeStatus::Reachable,
                        "Port open (unexpected SOCKS version)".to_string(),
                    ));
                }
                if resp[1] == 2 {
                    if !has_auth {
                        return Ok((
                            ProxyProbeStatus::Reachable,
                            "Proxy requires username/password".to_string(),
                        ));
                    }
                    let u = proxy.username.as_bytes();
                    let p = proxy.password.as_bytes();
                    let mut auth = Vec::with_capacity(3 + u.len() + p.len());
                    auth.push(1);
                    auth.push(u.len().min(255) as u8);
                    auth.extend_from_slice(&u[..u.len().min(255)]);
                    auth.push(p.len().min(255) as u8);
                    auth.extend_from_slice(&p[..p.len().min(255)]);
                    stream
                        .write_all(&auth)
                        .await
                        .map_err(|e| format!("Auth write failed: {e}"))?;
                    let mut ar = [0u8; 2];
                    stream
                        .read_exact(&mut ar)
                        .await
                        .map_err(|e| format!("Auth read failed: {e}"))?;
                    if ar[1] != 0 {
                        return Ok((
                            ProxyProbeStatus::Reachable,
                            "SOCKS5 credentials rejected".to_string(),
                        ));
                    }
                } else if resp[1] != 0 {
                    return Ok((
                        ProxyProbeStatus::Reachable,
                        "SOCKS5 auth method unsupported".to_string(),
                    ));
                }
                let octets: [u8; 4] = PROBE_DC_IP.parse::<std::net::Ipv4Addr>().unwrap().octets();
                let req = [
                    5,
                    1,
                    0,
                    1,
                    octets[0],
                    octets[1],
                    octets[2],
                    octets[3],
                    (PROBE_DC_PORT >> 8) as u8,
                    (PROBE_DC_PORT & 0xff) as u8,
                ];
                stream
                    .write_all(&req)
                    .await
                    .map_err(|e| format!("CONNECT write failed: {e}"))?;
                let mut reply = [0u8; 4];
                stream
                    .read_exact(&mut reply)
                    .await
                    .map_err(|e| format!("CONNECT reply failed: {e}"))?;
                if reply[1] == 0 {
                    Ok((
                        ProxyProbeStatus::Responded,
                        "SOCKS5 tunnel to Telegram DC succeeded".to_string(),
                    ))
                } else {
                    Ok((
                        ProxyProbeStatus::Reachable,
                        format!("SOCKS5 reached, tunnel code {}", reply[1]),
                    ))
                }
            }
            ProxyKind::Http => {
                match open_http_connect_tunnel(proxy, PROBE_DC_IP, PROBE_DC_PORT, timeout).await {
                    Ok(_) => Ok((
                        ProxyProbeStatus::Responded,
                        "HTTP CONNECT tunnel to Telegram DC succeeded".to_string(),
                    )),
                    Err(e) => {
                        // Distinguish port unreachable vs proxy rejected.
                        let msg = e.to_string();
                        if msg.contains("rejected") {
                            Ok((ProxyProbeStatus::Reachable, msg))
                        } else {
                            Err(msg)
                        }
                    }
                }
            }
            ProxyKind::Mtproto => {
                let raw_secret = hex::decode(&proxy.secret)
                    .map_err(|_| "Invalid MTProto secret hex".to_string())?;
                let (secret16, padded) =
                    parse_mtproto_secret_bytes(&raw_secret).map_err(|e| e.to_string())?;
                let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
                    .await
                    .map_err(|e| format!("Connect failed: {e}"))?;
                let (init_pkt, _enc, _dec) = build_mtproto_obfuscated_init(&secret16, 2, padded);
                stream
                    .write_all(&init_pkt)
                    .await
                    .map_err(|e| format!("Handshake write failed: {e}"))?;
                // If proxy keeps connection open (or replies without immediate FIN/RST), it is reachable.
                let mut buf = [0u8; 16];
                match tokio::time::timeout(Duration::from_millis(1200), stream.read(&mut buf)).await
                {
                    Ok(Ok(0)) => Err(
                        "MTProto proxy closed connection immediately (wrong secret or blocked)."
                            .to_string(),
                    ),
                    Ok(Err(e)) => Err(format!("MTProto proxy read error: {e}")),
                    Ok(Ok(_)) => Ok((
                        ProxyProbeStatus::Responded,
                        "MTProto proxy accepted handshake and replied".to_string(),
                    )),
                    Err(_) => Ok((
                        ProxyProbeStatus::Reachable,
                        "MTProto proxy accepted obfuscated handshake".to_string(),
                    )),
                }
            }
        }
    })
    .await;

    let latency_ms = start.elapsed().as_millis() as u64;
    match res {
        Ok(Ok((status, detail))) => ProxyProbeResult {
            status,
            latency_ms,
            detail,
        },
        Ok(Err(detail)) => ProxyProbeResult {
            status: ProxyProbeStatus::Unreachable,
            latency_ms,
            detail,
        },
        Err(_) => ProxyProbeResult {
            status: ProxyProbeStatus::Unreachable,
            latency_ms,
            detail: "Proxy probe timed out.".to_string(),
        },
    }
}

/// Parses a decoded MTProto secret into `(16-byte key secret, use_padded_intermediate)`.
pub fn parse_mtproto_secret_bytes(raw: &[u8]) -> Result<([u8; 16], bool)> {
    if raw.len() == 16 {
        let mut key = [0u8; 16];
        key.copy_from_slice(raw);
        Ok((key, false))
    } else if raw.len() == 17 && raw[0] == 0xdd {
        let mut key = [0u8; 16];
        key.copy_from_slice(&raw[1..17]);
        Ok((key, true))
    } else {
        Err(TeleFilesError::Proxy(
            "MTProto secret must be 16 bytes or 17 bytes starting with 'dd'.".into(),
        ))
    }
}

/// Builds the 64-byte Telegram Obfuscated2 initialization header and paired AES-256-CTR ciphers.
pub fn build_mtproto_obfuscated_init(
    secret16: &[u8; 16],
    dc_id: i16,
    padded: bool,
) -> ([u8; 64], Aes256Ctr, Aes256Ctr) {
    let tag: [u8; 4] = if padded {
        [0xdd, 0xdd, 0xdd, 0xdd]
    } else {
        [0xef, 0xef, 0xef, 0xef]
    };
    let mut rng = rand::thread_rng();
    let mut init = [0u8; 64];
    loop {
        rng.fill_bytes(&mut init[..56]);
        if init[0] == 0xef {
            continue;
        }
        let first4 = &init[0..4];
        if first4 == b"HEAD"
            || first4 == b"POST"
            || first4 == b"GET "
            || first4 == b"OPTI"
            || first4 == [0x16, 0x03, 0x01, 0x02]
            || first4 == [0xdd, 0xdd, 0xdd, 0xdd]
            || first4 == [0xee, 0xee, 0xee, 0xee]
        {
            continue;
        }
        if init[4..8] == [0, 0, 0, 0] {
            continue;
        }
        break;
    }
    init[56..60].copy_from_slice(&tag);
    init[60..62].copy_from_slice(&dc_id.to_le_bytes());
    let mut tail = [0u8; 2];
    rng.fill_bytes(&mut tail);
    init[62..64].copy_from_slice(&tail);

    let mut init_rev = init;
    init_rev.reverse();

    let mut enc_hash = Sha256::new();
    enc_hash.update(&init[8..40]);
    enc_hash.update(secret16);
    let enc_key: [u8; 32] = enc_hash.finalize().into();
    let enc_iv: [u8; 16] = init[40..56].try_into().unwrap();

    let mut dec_hash = Sha256::new();
    dec_hash.update(&init_rev[8..40]);
    dec_hash.update(secret16);
    let dec_key: [u8; 32] = dec_hash.finalize().into();
    let dec_iv: [u8; 16] = init_rev[40..56].try_into().unwrap();

    let mut enc_cipher = Aes256Ctr::new(&enc_key.into(), &enc_iv.into());
    let dec_cipher = Aes256Ctr::new(&dec_key.into(), &dec_iv.into());

    let mut encrypted = init;
    enc_cipher.apply_keystream(&mut encrypted);
    init[56..64].copy_from_slice(&encrypted[56..64]);

    (init, enc_cipher, dec_cipher)
}

/// Strips trailing 0..=15 random padding bytes from a received `PaddedIntermediate` frame.
pub fn strip_mtproto_padded_frame(frame: &[u8]) -> &[u8] {
    let total = frame.len();
    if total < 4 {
        return frame;
    }
    // Transport error: negative 32-bit LE status code.
    if total < 20 {
        let code = i32::from_le_bytes(frame[0..4].try_into().unwrap());
        if code < 0 {
            return &frame[..4];
        }
        return &frame[..total - (total % 4)];
    }
    // Unencrypted MTProto handshake message (auth_key_id == 0): 8 + 8 + 4 + msg_len.
    if frame[..8] == [0u8; 8] {
        let msg_len = u32::from_le_bytes(frame[16..20].try_into().unwrap()) as usize;
        if 20 + msg_len <= total {
            return &frame[..20 + msg_len];
        }
    }
    // Encrypted MTProto 2.0 packet: auth_key_id (8) + msg_key (16) + AES-IGE blocks (16 * k).
    if total >= 24 {
        let ct_len = (total - 24) & !15;
        return &frame[..24 + ct_len];
    }
    &frame[..total - (total % 4)]
}

/// Local authenticated loopback SOCKS5 bridge allowing `grammers-mtsender` to use
/// HTTP CONNECT proxies and MTProto proxies (16-byte standard and `0xdd` 17-byte padded).
pub struct LocalSocksBridge {
    pub local_addr: SocketAddr,
    auth_user: String,
    auth_pass: String,
    shutdown_tx: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl LocalSocksBridge {
    pub async fn start(proxy: ProxyServer, dc_map: HashMap<String, i16>) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| TeleFilesError::io("binding local proxy bridge", e))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| TeleFilesError::io("reading local proxy bridge addr", e))?;
        let auth_user = uuid::Uuid::new_v4().simple().to_string();
        let auth_pass = uuid::Uuid::new_v4().simple().to_string();
        let user_arc = Arc::new(auth_user.clone());
        let pass_arc = Arc::new(auth_pass.clone());
        let proxy_arc = Arc::new(proxy);
        let dc_arc = Arc::new(dc_map);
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
                        let px = Arc::clone(&proxy_arc);
                        let u = Arc::clone(&user_arc);
                        let p = Arc::clone(&pass_arc);
                        let dm = Arc::clone(&dc_arc);
                        tokio::spawn(async move {
                            let _ = handle_socks_client(stream, px, dm, &u, &p).await;
                        });
                    }
                }
            }
        });

        Ok(Self {
            local_addr,
            auth_user,
            auth_pass,
            shutdown_tx,
            task,
        })
    }

    pub fn socks5_url(&self) -> String {
        format!(
            "socks5://{}:{}@{}",
            self.auth_user, self.auth_pass, self.local_addr
        )
    }

    pub fn stop(self) {
        let _ = self.shutdown_tx.send(true);
        self.task.abort();
    }
}

impl Drop for LocalSocksBridge {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        self.task.abort();
    }
}

async fn handle_socks_client(
    mut client: TcpStream,
    proxy: Arc<ProxyServer>,
    dc_map: Arc<HashMap<String, i16>>,
    expected_user: &str,
    expected_pass: &str,
) -> std::io::Result<()> {
    // 1. SOCKS5 greeting (require username/password auth = method 2)
    let mut ver_n = [0u8; 2];
    client.read_exact(&mut ver_n).await?;
    if ver_n[0] != 5 {
        return Ok(());
    }
    let mut methods = vec![0u8; ver_n[1] as usize];
    client.read_exact(&mut methods).await?;
    if !methods.contains(&2) {
        client.write_all(&[5, 0xff]).await?;
        return Ok(());
    }
    client.write_all(&[5, 2]).await?;

    // 2. RFC 1929 username/password verification (constant-time)
    let mut aver = [0u8; 2];
    client.read_exact(&mut aver).await?;
    if aver[0] != 1 {
        client.write_all(&[1, 1]).await?;
        return Ok(());
    }
    let mut ubuf = vec![0u8; aver[1] as usize];
    client.read_exact(&mut ubuf).await?;
    let plen = client.read_u8().await? as usize;
    let mut pbuf = vec![0u8; plen];
    client.read_exact(&mut pbuf).await?;
    let ok_u = bool::from(ubuf.as_slice().ct_eq(expected_user.as_bytes()));
    let ok_p = bool::from(pbuf.as_slice().ct_eq(expected_pass.as_bytes()));
    if !(ok_u && ok_p) {
        client.write_all(&[1, 1]).await?;
        return Ok(());
    }
    client.write_all(&[1, 0]).await?;

    // 3. SOCKS5 CONNECT request
    let mut hdr = [0u8; 4];
    client.read_exact(&mut hdr).await?;
    if hdr[0] != 5 || hdr[1] != 1 {
        client.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Ok(());
    }
    let target_host = match hdr[3] {
        1 => {
            let mut b = [0u8; 4];
            client.read_exact(&mut b).await?;
            IpAddr::from(b).to_string()
        }
        3 => {
            let len = client.read_u8().await? as usize;
            let mut b = vec![0u8; len];
            client.read_exact(&mut b).await?;
            String::from_utf8_lossy(&b).into_owned()
        }
        4 => {
            let mut b = [0u8; 16];
            client.read_exact(&mut b).await?;
            IpAddr::from(b).to_string()
        }
        _ => {
            client.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            return Ok(());
        }
    };
    let target_port = client.read_u16().await?;

    match proxy.kind {
        ProxyKind::Http => {
            match open_http_connect_tunnel(
                &proxy,
                &target_host,
                target_port,
                Duration::from_secs(12),
            )
            .await
            {
                Ok(mut upstream) => {
                    client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                }
                Err(_) => {
                    let _ = client.write_all(&[5, 4, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                }
            }
        }
        ProxyKind::Mtproto => {
            let Ok(raw_secret) = hex::decode(&proxy.secret) else {
                let _ = client.write_all(&[5, 1, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                return Ok(());
            };
            let Ok((secret16, padded)) = parse_mtproto_secret_bytes(&raw_secret) else {
                let _ = client.write_all(&[5, 1, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                return Ok(());
            };
            let upstream = match tokio::time::timeout(
                Duration::from_secs(12),
                TcpStream::connect((proxy.host.as_str(), proxy.port)),
            )
            .await
            {
                Ok(Ok(s)) => s,
                _ => {
                    let _ = client.write_all(&[5, 4, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                    return Ok(());
                }
            };
            let dc_id = dc_id_for_ip(&target_host, &dc_map);
            client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            relay_mtproto(client, upstream, &secret16, dc_id, padded).await?;
        }
        ProxyKind::Socks5 => {
            let _ = client.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await;
        }
    }
    Ok(())
}

async fn relay_mtproto(
    mut client: TcpStream,
    mut upstream: TcpStream,
    secret16: &[u8; 16],
    dc_id: i16,
    padded: bool,
) -> std::io::Result<()> {
    let (init, mut enc, mut dec) = build_mtproto_obfuscated_init(secret16, dc_id, padded);
    upstream.write_all(&init).await?;
    upstream.flush().await?;

    // Consume grammers' initial 0xef Abridged protocol tag byte (already encoded inside init[56..60]).
    let first = client.read_u8().await?;
    if first != 0xef {
        return Ok(());
    }

    let (mut cr, mut cw) = client.split();
    let (mut ur, mut uw) = upstream.split();

    if !padded {
        let up_fut = async {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                let n = cr.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                enc.apply_keystream(&mut buf[..n]);
                uw.write_all(&buf[..n]).await?;
            }
            let _ = uw.shutdown().await;
            Ok::<(), std::io::Error>(())
        };
        let dn_fut = async {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                let n = ur.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                dec.apply_keystream(&mut buf[..n]);
                cw.write_all(&buf[..n]).await?;
            }
            let _ = cw.shutdown().await;
            Ok::<(), std::io::Error>(())
        };
        let _ = tokio::try_join!(up_fut, dn_fut);
    } else {
        // Translate Abridged (from grammers) <-> PaddedIntermediate (for 0xdd MTProxy).
        let up_fut = async {
            while let Ok(b0) = cr.read_u8().await {
                let payload_len = if b0 < 0x7f {
                    (b0 as usize) * 4
                } else {
                    let mut rest = [0u8; 3];
                    cr.read_exact(&mut rest).await?;
                    let words =
                        (rest[0] as usize) | ((rest[1] as usize) << 8) | ((rest[2] as usize) << 16);
                    words * 4
                };
                if payload_len > 16 * 1024 * 1024 {
                    break;
                }
                let mut payload = vec![0u8; payload_len];
                cr.read_exact(&mut payload).await?;
                let pad_len = (rand::random::<u8>() & 0x0f) as usize;
                let total_len = payload_len + pad_len;
                let mut frame = Vec::with_capacity(4 + total_len);
                frame.extend_from_slice(&(total_len as u32).to_le_bytes());
                frame.extend_from_slice(&payload);
                if pad_len > 0 {
                    let mut pad = vec![0u8; pad_len];
                    rand::thread_rng().fill_bytes(&mut pad);
                    frame.extend_from_slice(&pad);
                }
                enc.apply_keystream(&mut frame);
                uw.write_all(&frame).await?;
            }
            let _ = uw.shutdown().await;
            Ok::<(), std::io::Error>(())
        };
        let dn_fut = async {
            loop {
                let mut len_b = [0u8; 4];
                if ur.read_exact(&mut len_b).await.is_err() {
                    break;
                }
                dec.apply_keystream(&mut len_b);
                let total_len = u32::from_le_bytes(len_b) as usize;
                if total_len == 0 || total_len > 16 * 1024 * 1024 {
                    break;
                }
                let mut body = vec![0u8; total_len];
                ur.read_exact(&mut body).await?;
                dec.apply_keystream(&mut body);
                let payload = strip_mtproto_padded_frame(&body);
                let words = payload.len() / 4;
                if words < 0x7f {
                    cw.write_u8(words as u8).await?;
                } else {
                    let hdr = (0x7fu32 | ((words as u32) << 8)).to_le_bytes();
                    cw.write_all(&hdr).await?;
                }
                cw.write_all(&payload[..words * 4]).await?;
            }
            let _ = cw.shutdown().await;
            Ok::<(), std::io::Error>(())
        };
        let _ = tokio::try_join!(up_fut, dn_fut);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_socks::tcp::Socks5Stream;

    #[tokio::test]
    async fn http_connect_bridge_authenticates_and_relays() {
        // Echo target server
        let echo_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_addr = echo_l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = echo_l.accept().await.unwrap();
            let mut buf = [0u8; 5];
            s.read_exact(&mut buf).await.unwrap();
            s.write_all(&buf).await.unwrap();
        });

        // Mock HTTP CONNECT proxy
        let px_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let px_addr = px_l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = px_l.accept().await.unwrap();
            let mut req = vec![0u8; 512];
            let n = s.read(&mut req).await.unwrap();
            let text = String::from_utf8_lossy(&req[..n]);
            assert!(text.starts_with(&format!("CONNECT {echo_addr} HTTP/1.1")));
            assert!(text.contains("Proxy-Authorization: Basic "));
            let mut up = TcpStream::connect(echo_addr).await.unwrap();
            s.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let _ = tokio::io::copy_bidirectional(&mut s, &mut up).await;
        });

        let proxy = ProxyServer {
            id: "http-1".into(),
            name: "Local HTTP".into(),
            kind: ProxyKind::Http,
            host: "127.0.0.1".into(),
            port: px_addr.port(),
            username: "u".into(),
            password: "p".into(),
            secret: String::new(),
        };
        let bridge = LocalSocksBridge::start(proxy, HashMap::new())
            .await
            .unwrap();
        let mut s = Socks5Stream::connect_with_password(
            bridge.local_addr,
            echo_addr.to_string(),
            &bridge.auth_user,
            &bridge.auth_pass,
        )
        .await
        .unwrap();
        s.write_all(b"hello").await.unwrap();
        let mut got = [0u8; 5];
        s.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"hello");

        // Wrong local auth must fail
        let bad = Socks5Stream::connect_with_password(
            bridge.local_addr,
            echo_addr.to_string(),
            "wrong",
            "creds",
        )
        .await;
        assert!(bad.is_err());
        bridge.stop();
    }

    #[tokio::test]
    async fn mtproto_bridge_roundtrips_standard_and_dd_padded() {
        for (secret_hex, expect_tag, padded) in [
            ("0102030405060708090a0b0c0d0e0f10", [0xef; 4], false),
            ("dd0102030405060708090a0b0c0d0e0f10", [0xdd; 4], true),
        ] {
            let px_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let px_addr = px_l.local_addr().unwrap();
            let secret16: [u8; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];

            tokio::spawn(async move {
                let (mut s, _) = px_l.accept().await.unwrap();
                let mut init = [0u8; 64];
                s.read_exact(&mut init).await.unwrap();
                let mut rev = init;
                rev.reverse();
                let mut h_dec = Sha256::new();
                h_dec.update(&init[8..40]);
                h_dec.update(secret16);
                let srv_dec_key: [u8; 32] = h_dec.finalize().into();
                let srv_dec_iv: [u8; 16] = init[40..56].try_into().unwrap();
                let mut h_enc = Sha256::new();
                h_enc.update(&rev[8..40]);
                h_enc.update(secret16);
                let srv_enc_key: [u8; 32] = h_enc.finalize().into();
                let srv_enc_iv: [u8; 16] = rev[40..56].try_into().unwrap();
                let mut s_dec = Aes256Ctr::new(&srv_dec_key.into(), &srv_dec_iv.into());
                let mut s_enc = Aes256Ctr::new(&srv_enc_key.into(), &srv_enc_iv.into());
                let mut dec_init = init;
                s_dec.apply_keystream(&mut dec_init);
                assert_eq!(&dec_init[56..60], &expect_tag);
                let dc = i16::from_le_bytes(dec_init[60..62].try_into().unwrap());
                assert_eq!(dc, 2);

                if !padded {
                    let mut buf = [0u8; 9]; // abridged len(1)=2 + 8 bytes payload
                    s.read_exact(&mut buf).await.unwrap();
                    s_dec.apply_keystream(&mut buf);
                    assert_eq!(&buf, &[2, b'T', b'E', b'L', b'E', b'1', b'2', b'3', b'4']);
                    s_enc.apply_keystream(&mut buf);
                    s.write_all(&buf).await.unwrap();
                } else {
                    let mut lb = [0u8; 4];
                    s.read_exact(&mut lb).await.unwrap();
                    s_dec.apply_keystream(&mut lb);
                    let total = u32::from_le_bytes(lb) as usize;
                    let mut body = vec![0u8; total];
                    s.read_exact(&mut body).await.unwrap();
                    s_dec.apply_keystream(&mut body);
                    // Verify unencrypted header + 24-byte encrypted payload alignment
                    assert_eq!(&body[..24], &[0u8; 24]);
                    // Reply with 24-byte encrypted-shaped packet + 5 random padding bytes
                    let mut reply_body = vec![1u8; 24];
                    reply_body[..8].copy_from_slice(&[9u8; 8]);
                    reply_body.extend_from_slice(&[0xaa, 0xbb, 0xcc, 0xdd, 0xee]);
                    let mut out = (reply_body.len() as u32).to_le_bytes().to_vec();
                    out.extend_from_slice(&reply_body);
                    s_enc.apply_keystream(&mut out);
                    s.write_all(&out).await.unwrap();
                }
            });

            let proxy = ProxyServer {
                id: "mt-1".into(),
                name: "Local MT".into(),
                kind: ProxyKind::Mtproto,
                host: "127.0.0.1".into(),
                port: px_addr.port(),
                username: String::new(),
                password: String::new(),
                secret: secret_hex.into(),
            };
            let bridge = LocalSocksBridge::start(proxy, HashMap::new())
                .await
                .unwrap();
            let mut s = Socks5Stream::connect_with_password(
                bridge.local_addr,
                "149.154.167.51:443",
                &bridge.auth_user,
                &bridge.auth_pass,
            )
            .await
            .unwrap();

            // Simulate grammers Abridged transport (leading 0xef tag).
            if !padded {
                s.write_all(&[0xef, 2, b'T', b'E', b'L', b'E', b'1', b'2', b'3', b'4'])
                    .await
                    .unwrap();
                let mut got = [0u8; 9];
                s.read_exact(&mut got).await.unwrap();
                assert_eq!(&got, &[2, b'T', b'E', b'L', b'E', b'1', b'2', b'3', b'4']);
            } else {
                let mut pkt = vec![0xef, 6]; // 6 words = 24 bytes
                pkt.extend_from_slice(&[0u8; 24]);
                s.write_all(&pkt).await.unwrap();
                let mut got = [0u8; 25]; // abridged len(1)=6 + 24 bytes (5 pad bytes stripped!)
                s.read_exact(&mut got).await.unwrap();
                assert_eq!(got[0], 6);
                assert_eq!(&got[1..9], &[9u8; 8]);
            }
            bridge.stop();
        }
    }

    #[test]
    fn strip_padded_handles_encrypted_and_handshake_packets() {
        let mut enc = vec![1u8; 8 + 16 + 32 + 7];
        assert_eq!(strip_mtproto_padded_frame(&enc).len(), 8 + 16 + 32);
        enc[..8].copy_from_slice(&[0; 8]);
        enc[16..20].copy_from_slice(&20u32.to_le_bytes());
        assert_eq!(strip_mtproto_padded_frame(&enc).len(), 40);
        let err_pkt = [(-404i32).to_le_bytes().as_slice(), &[0xde, 0xad, 0xbe]].concat();
        assert_eq!(strip_mtproto_padded_frame(&err_pkt).len(), 4);
    }
}
