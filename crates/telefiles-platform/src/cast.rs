use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use telefiles_core::error::{Result, TeleFilesError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;

const CAST_NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
const CAST_NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
const CAST_NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
const CAST_NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";
const CAST_APP_MEDIA: &str = "CC1AD845"; // Default Media Receiver

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CastKind {
    Chromecast,
    Dlna,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CastDevice {
    pub id: String,
    pub kind: CastKind,
    pub name: String,
    pub model: String,
    pub ip: String,
    pub port: u16,
    pub video: bool,
    pub audio: bool,
    pub hevc: bool,
    // DLNA-specific SOAP control URLs
    pub av_transport: Option<String>,
    pub av_service: Option<String>,
    pub rendering_control: Option<String>,
    pub rc_service: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CastPlaybackState {
    pub device_name: String,
    pub media_name: String,
    pub status: String, // "Connecting" | "Buffering" | "Playing" | "Paused" | "Stopped" | "Finished" | "Error"
    pub position_secs: f64,
    pub duration_secs: f64,
    pub volume: f32,
    pub muted: bool,
    pub error: Option<String>,
}

/// Finds the local IPv4 address used by the OS to reach `target_ip` (sends zero packets).
pub fn local_ip_for(target_ip: &str) -> Option<IpAddr> {
    let target: IpAddr = target_ip.parse().ok()?;
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect(SocketAddr::new(target, 80)).ok()?;
    let local = sock.local_addr().ok()?.ip();
    if local.is_loopback() || local.is_unspecified() {
        None
    } else {
        Some(local)
    }
}

// ==================== mDNS (Chromecast) ====================

fn encode_dns_name(name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for part in name.split('.').filter(|p| !p.is_empty()) {
        let b = part.as_bytes();
        out.push(b.len().min(63) as u8);
        out.extend_from_slice(&b[..b.len().min(63)]);
    }
    out.push(0);
    out
}

pub fn build_mdns_query(service: &str) -> Vec<u8> {
    let mut out = vec![0u8; 12];
    out[4] = 0;
    out[5] = 1; // QDCOUNT = 1
    out.extend_from_slice(&encode_dns_name(service));
    out.extend_from_slice(&12u16.to_be_bytes()); // PTR
    out.extend_from_slice(&0x8001u16.to_be_bytes()); // IN + QU (unicast response requested)
    out
}

fn read_dns_name(buf: &[u8], mut pos: usize) -> (String, usize) {
    let mut parts = Vec::new();
    let mut jumped = false;
    let mut end_pos = pos;
    let mut guard = 0usize;
    while pos < buf.len() && guard < 128 {
        guard += 1;
        let len = buf[pos] as usize;
        if len == 0 {
            pos += 1;
            break;
        }
        if (len & 0xc0) == 0xc0 {
            if pos + 1 >= buf.len() {
                break;
            }
            let ptr = ((len & 0x3f) << 8) | (buf[pos + 1] as usize);
            if !jumped {
                end_pos = pos + 2;
            }
            jumped = true;
            pos = ptr;
            continue;
        }
        if pos + 1 + len > buf.len() {
            break;
        }
        parts.push(String::from_utf8_lossy(&buf[pos + 1..pos + 1 + len]).into_owned());
        pos += 1 + len;
    }
    (parts.join("."), if jumped { end_pos } else { pos })
}

#[derive(Debug, Clone)]
enum DnsRecordValue {
    Ptr(String),
    Srv { port: u16, target: String },
    A(String),
    Txt(HashMap<String, String>),
    Other,
}

#[derive(Debug, Clone)]
struct DnsRecord {
    name: String,
    value: DnsRecordValue,
}

fn parse_dns_response(buf: &[u8]) -> Vec<DnsRecord> {
    let mut recs = Vec::new();
    if buf.len() < 12 {
        return recs;
    }
    let qd = u16::from_be_bytes([buf[4], buf[5]]) as usize;
    let total = u16::from_be_bytes([buf[6], buf[7]]) as usize
        + u16::from_be_bytes([buf[8], buf[9]]) as usize
        + u16::from_be_bytes([buf[10], buf[11]]) as usize;
    let mut pos = 12usize;
    for _ in 0..qd {
        let (_, next) = read_dns_name(buf, pos);
        pos = next.saturating_add(4);
        if pos > buf.len() {
            return recs;
        }
    }
    for _ in 0..total {
        if pos >= buf.len() {
            break;
        }
        let (name, next) = read_dns_name(buf, pos);
        if next + 10 > buf.len() {
            break;
        }
        let rtype = u16::from_be_bytes([buf[next], buf[next + 1]]);
        let rlen = u16::from_be_bytes([buf[next + 8], buf[next + 9]]) as usize;
        let start = next + 10;
        if start + rlen > buf.len() {
            break;
        }
        let value = match rtype {
            12 => DnsRecordValue::Ptr(read_dns_name(buf, start).0),
            33 if rlen >= 6 => DnsRecordValue::Srv {
                port: u16::from_be_bytes([buf[start + 4], buf[start + 5]]),
                target: read_dns_name(buf, start + 6).0,
            },
            1 if rlen == 4 => DnsRecordValue::A(
                Ipv4Addr::new(buf[start], buf[start + 1], buf[start + 2], buf[start + 3])
                    .to_string(),
            ),
            16 => {
                let mut map = HashMap::new();
                let mut p = start;
                while p < start + rlen {
                    let l = buf[p] as usize;
                    p += 1;
                    if p + l > start + rlen {
                        break;
                    }
                    let s = String::from_utf8_lossy(&buf[p..p + l]);
                    if let Some((k, v)) = s.split_once('=') {
                        map.insert(k.to_ascii_lowercase(), v.to_string());
                    }
                    p += l;
                }
                DnsRecordValue::Txt(map)
            }
            _ => DnsRecordValue::Other,
        };
        recs.push(DnsRecord { name, value });
        pos = start + rlen;
    }
    recs
}

pub fn parse_chromecast_mdns(buf: &[u8], source_ip: &str) -> Vec<CastDevice> {
    let recs = parse_dns_response(buf);
    let mut out = Vec::new();
    for rec in &recs {
        if !rec
            .name
            .to_ascii_lowercase()
            .ends_with("_googlecast._tcp.local")
        {
            continue;
        }
        let DnsRecordValue::Ptr(ref instance) = rec.value else {
            continue;
        };
        let inst_lc = instance.to_ascii_lowercase();
        let srv = recs.iter().find_map(|r| {
            if r.name.to_ascii_lowercase() == inst_lc
                && let DnsRecordValue::Srv { port, ref target } = r.value
            {
                Some((port, target.clone()))
            } else {
                None
            }
        });
        let txt = recs
            .iter()
            .find_map(|r| {
                if r.name.to_ascii_lowercase() == inst_lc
                    && let DnsRecordValue::Txt(ref m) = r.value
                {
                    Some(m.clone())
                } else {
                    None
                }
            })
            .unwrap_or_default();
        let ip = srv
            .as_ref()
            .and_then(|(_, target)| {
                let t_lc = target.to_ascii_lowercase();
                recs.iter().find_map(|r| {
                    if r.name.to_ascii_lowercase() == t_lc
                        && let DnsRecordValue::A(ref addr) = r.value
                    {
                        Some(addr.clone())
                    } else {
                        None
                    }
                })
            })
            .unwrap_or_else(|| source_ip.to_string());
        let port = srv.map(|(p, _)| p).unwrap_or(8009);
        let model = txt.get("md").cloned().unwrap_or_default();
        let model_lc = model.to_ascii_lowercase();
        let is_group = model_lc.contains("group");
        let ca: u32 = txt.get("ca").and_then(|v| v.parse().ok()).unwrap_or(0);
        let video = !is_group
            && if ca != 0 {
                (ca & 1) == 1
            } else {
                !(model_lc.contains("mini")
                    || model_lc.contains("nest audio")
                    || model_lc.contains("speaker"))
            };
        let id = format!(
            "cast:{}",
            txt.get("id").map(|s| s.as_str()).unwrap_or(instance)
        );
        let name = txt.get("fn").cloned().unwrap_or_else(|| {
            instance
                .split("._googlecast")
                .next()
                .unwrap_or(instance)
                .to_string()
        });
        out.push(CastDevice {
            id,
            kind: CastKind::Chromecast,
            name,
            hevc: model_lc.contains("ultra")
                || model_lc.contains("google tv")
                || model_lc.contains("streamer"),
            model,
            ip,
            port,
            video,
            audio: true,
            av_transport: None,
            av_service: None,
            rendering_control: None,
            rc_service: None,
        });
    }
    out
}

// ==================== SSDP / UPnP (DLNA) ====================

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn extract_xml_tag(xml: &str, name: &str) -> String {
    let lower = xml.to_ascii_lowercase();
    let needle = name.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(lt) = lower[pos..].find('<') {
        let abs = pos + lt;
        let rest = &lower[abs + 1..];
        let after_ns = rest
            .split_once(':')
            .filter(|(ns, _)| !ns.contains([' ', '>', '/']))
            .map(|(_, r)| r)
            .unwrap_or(rest);
        let ns_offset = rest.len() - after_ns.len();
        if let Some(after_tag) = after_ns.strip_prefix(&needle)
            && after_tag
                .chars()
                .next()
                .is_some_and(|c| c == '>' || c.is_ascii_whitespace())
            && let Some(gt) = after_tag.find('>')
        {
            let content_start = abs + 1 + ns_offset + needle.len() + gt + 1;
            let close_needle = "</";
            let mut search = content_start;
            while let Some(cl) = lower[search..].find(close_needle) {
                let c_abs = search + cl;
                let c_rest = &lower[c_abs + 2..];
                let c_after_ns = c_rest
                    .split_once(':')
                    .filter(|(ns, _)| !ns.contains([' ', '>', '/']))
                    .map(|(_, r)| r)
                    .unwrap_or(c_rest);
                if c_after_ns.starts_with(&needle) {
                    return xml_unescape(xml[content_start..c_abs].trim());
                }
                search = c_abs + 2;
            }
            break;
        }
        pos = abs + 1;
    }
    String::new()
}

pub fn parse_dlna_description(xml: &str, location_url: &str) -> Option<CastDevice> {
    let base_str = {
        let ub = extract_xml_tag(xml, "URLBase");
        if ub.is_empty() {
            location_url.to_string()
        } else {
            ub
        }
    };
    let base_url = url::Url::parse(&base_str).ok()?;
    let lower = xml.to_ascii_lowercase();
    let mut pos = 0usize;
    let mut av: Option<(String, String)> = None;
    let mut rc: Option<(String, String)> = None;

    while let Some(start_rel) = lower[pos..].find("service>") {
        let s_pos = pos + start_rel;
        if let Some(open_lt) = lower[..s_pos].rfind('<')
            && !lower[open_lt..s_pos].starts_with("</")
            && let Some(end_rel) = lower[s_pos + 8..].find("service>")
        {
            let next_search = s_pos + 8 + end_rel;
            let block = &xml[open_lt..next_search + 8];
            let stype = extract_xml_tag(block, "serviceType");
            let curl = extract_xml_tag(block, "controlURL");
            if !stype.is_empty()
                && !curl.is_empty()
                && let Ok(abs) = base_url.join(&curl)
            {
                let abs_s = abs.to_string();
                if stype.to_ascii_lowercase().contains(":service:avtransport:") {
                    av = Some((stype, abs_s));
                } else if stype
                    .to_ascii_lowercase()
                    .contains(":service:renderingcontrol:")
                {
                    rc = Some((stype, abs_s));
                }
            }
            pos = next_search + 8;
            continue;
        }
        pos = s_pos + 8;
    }

    let (av_service, av_transport) = av?;
    let udn = {
        let u = extract_xml_tag(xml, "UDN");
        if u.is_empty() {
            location_url.to_string()
        } else {
            u
        }
    };
    let friendly = extract_xml_tag(xml, "friendlyName");
    let manufacturer = extract_xml_tag(xml, "manufacturer");
    let model_name = extract_xml_tag(xml, "modelName");
    let dev_type = extract_xml_tag(xml, "deviceType");
    let model = [manufacturer, model_name.clone()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let ip = url::Url::parse(location_url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_default();
    let lower_combo = format!("{dev_type} {model_name}").to_ascii_lowercase();
    let video = !lower_combo.contains("audio")
        || lower_combo.contains("tv")
        || lower_combo.contains("video");

    Some(CastDevice {
        id: format!("dlna:{}", udn.trim_start_matches("uuid:")),
        kind: CastKind::Dlna,
        name: if friendly.is_empty() {
            "DLNA Device".into()
        } else {
            friendly
        },
        model,
        ip,
        port: base_url.port_or_known_default().unwrap_or(80),
        video,
        audio: true,
        hevc: false,
        av_transport: Some(av_transport),
        av_service: Some(av_service),
        rendering_control: rc.as_ref().map(|(_, u)| u.clone()),
        rc_service: rc.map(|(s, _)| s),
    })
}

/// Discovers Chromecast devices (mDNS) and DLNA/UPnP renderers (SSDP) on the local network.
pub async fn discover_cast_devices(timeout: Duration) -> Vec<CastDevice> {
    let mut devices: HashMap<String, CastDevice> = HashMap::new();
    let mut dlna_locs: Vec<String> = Vec::new();
    let query = build_mdns_query("_googlecast._tcp.local");
    let ssdp_req = b"M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:service:AVTransport:1\r\nUSER-AGENT: TeleFiles UPnP/1.0\r\n\r\n";

    let mdns_sock = UdpSocket::bind("0.0.0.0:0").ok();
    let ssdp_sock = UdpSocket::bind("0.0.0.0:0").ok();

    if let Some(ref s) = mdns_sock {
        let _ = s.set_nonblocking(true);
        let _ = s.set_multicast_ttl_v4(255);
        let _ = s.send_to(&query, "224.0.0.251:5353");
    }
    if let Some(ref s) = ssdp_sock {
        let _ = s.set_nonblocking(true);
        let _ = s.set_multicast_ttl_v4(4);
        let _ = s.send_to(ssdp_req, "239.255.255.250:1900");
    }

    let deadline = Instant::now() + timeout;
    let mut resent = false;
    let mut buf = [0u8; 4096];

    while Instant::now() < deadline {
        if !resent && deadline.saturating_duration_since(Instant::now()) < timeout / 2 {
            resent = true;
            if let Some(ref s) = mdns_sock {
                let _ = s.send_to(&query, "224.0.0.251:5353");
            }
            if let Some(ref s) = ssdp_sock {
                let _ = s.send_to(ssdp_req, "239.255.255.250:1900");
            }
        }
        if let Some(ref s) = mdns_sock
            && let Ok((n, src)) = s.recv_from(&mut buf)
        {
            for d in parse_chromecast_mdns(&buf[..n], &src.ip().to_string()) {
                devices.entry(d.id.clone()).or_insert(d);
            }
        }
        if let Some(ref s) = ssdp_sock
            && let Ok((n, _src)) = s.recv_from(&mut buf)
        {
            let text = String::from_utf8_lossy(&buf[..n]);
            for line in text.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("location")
                {
                    let loc = v.trim().to_string();
                    if !dlna_locs.contains(&loc)
                        && (loc.starts_with("http://") || loc.starts_with("https://"))
                    {
                        dlna_locs.push(loc);
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }

    // Fetch UPnP description XMLs concurrently (bounded timeout).
    if !dlna_locs.is_empty() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_default();
        let futs = dlna_locs.into_iter().take(16).map(|loc| {
            let c = client.clone();
            async move {
                let xml = c.get(&loc).send().await.ok()?.text().await.ok()?;
                parse_dlna_description(&xml, &loc)
            }
        });
        for d in futures_join_all(futs).await.into_iter().flatten() {
            devices.entry(d.id.clone()).or_insert(d);
        }
    }

    let mut list: Vec<CastDevice> = devices.into_values().collect();
    list.sort_by_key(|a| a.name.to_lowercase());
    list
}

async fn futures_join_all<I, F, T>(iter: I) -> Vec<T>
where
    I: IntoIterator<Item = F>,
    F: std::future::Future<Output = T>,
{
    let mut out = Vec::new();
    for f in iter {
        out.push(f.await);
    }
    out
}

// ==================== CastV2 Protobuf Framing ====================

fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut out = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() && shift <= 63 {
        let b = buf[*pos];
        *pos += 1;
        out |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Some(out);
        }
        shift += 7;
    }
    None
}

fn write_pb_str(out: &mut Vec<u8>, field: u8, s: &str) {
    out.push((field << 3) | 2);
    write_varint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

/// Encodes a length-prefixed CastV2 protobuf message (`CastMessage`).
pub fn encode_cast_message(src: &str, dst: &str, ns: &str, json_payload: &str) -> Vec<u8> {
    let mut pb = Vec::with_capacity(64 + json_payload.len());
    pb.push(0x08); // field 1: protocol_version = CASTV2_1_0 (0)
    pb.push(0x00);
    write_pb_str(&mut pb, 2, src);
    write_pb_str(&mut pb, 3, dst);
    write_pb_str(&mut pb, 4, ns);
    pb.push(0x28); // field 5: payload_type = STRING (0)
    pb.push(0x00);
    write_pb_str(&mut pb, 6, json_payload);
    let mut framed = Vec::with_capacity(4 + pb.len());
    framed.extend_from_slice(&(pb.len() as u32).to_be_bytes());
    framed.extend_from_slice(&pb);
    framed
}

#[derive(Debug, Default)]
pub struct DecodedCastMessage {
    pub source: String,
    pub destination: String,
    pub namespace: String,
    pub payload: String,
}

pub fn decode_cast_message(pb: &[u8]) -> DecodedCastMessage {
    let mut msg = DecodedCastMessage::default();
    let mut pos = 0usize;
    while pos < pb.len() {
        let Some(tag) = read_varint(pb, &mut pos) else {
            break;
        };
        let field = tag >> 3;
        let wire = tag & 7;
        match wire {
            0 => {
                if read_varint(pb, &mut pos).is_none() {
                    break;
                }
            }
            2 => {
                let Some(len) = read_varint(pb, &mut pos) else {
                    break;
                };
                let len = len as usize;
                if pos + len > pb.len() {
                    break;
                }
                let slice = &pb[pos..pos + len];
                pos += len;
                let s = String::from_utf8_lossy(slice).into_owned();
                match field {
                    2 => msg.source = s,
                    3 => msg.destination = s,
                    4 => msg.namespace = s,
                    6 => msg.payload = s,
                    _ => {}
                }
            }
            _ => break,
        }
    }
    msg
}

/// Custom certificate verifier used ONLY for LAN Chromecast port 8009 (devices use self-signed certs).
#[derive(Debug)]
struct LanCastCertVerifier;

impl ServerCertVerifier for LanCastCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    #[allow(deprecated)]
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub enum CastCommand {
    Play,
    Pause,
    Stop,
    Seek(f64),
    SetVolume(f32),
    SetMuted(bool),
    ToggleSubtitles(bool),
}

/// Active background TV casting handle (supports both Chromecast CastV2 and DLNA/UPnP).
pub struct ActiveCastSession {
    pub state: Arc<Mutex<CastPlaybackState>>,
    cmd_tx: mpsc::Sender<CastCommand>,
    task: JoinHandle<()>,
}

impl ActiveCastSession {
    pub fn snapshot(&self) -> CastPlaybackState {
        self.state.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn send(&self, cmd: CastCommand) {
        let _ = self.cmd_tx.try_send(cmd);
    }

    pub fn stop(self) {
        let _ = self.cmd_tx.try_send(CastCommand::Stop);
        self.task.abort();
    }
}

impl Drop for ActiveCastSession {
    fn drop(&mut self) {
        let _ = self.cmd_tx.try_send(CastCommand::Stop);
        self.task.abort();
    }
}

pub fn start_cast_session(
    device: CastDevice,
    media_name: String,
    media_url: String,
    mime: String,
    subtitle_url: Option<String>,
) -> Result<ActiveCastSession> {
    let state = Arc::new(Mutex::new(CastPlaybackState {
        device_name: device.name.clone(),
        media_name: media_name.clone(),
        status: "Connecting".into(),
        volume: 1.0,
        ..Default::default()
    }));
    let (cmd_tx, cmd_rx) = mpsc::channel(32);
    let st_bg = Arc::clone(&state);
    let task = match device.kind {
        CastKind::Chromecast => tokio::spawn(async move {
            if let Err(e) = run_chromecast(
                device,
                media_name,
                media_url,
                mime,
                subtitle_url,
                st_bg.clone(),
                cmd_rx,
            )
            .await
                && let Ok(mut g) = st_bg.lock()
            {
                g.status = "Error".into();
                g.error = Some(e.to_string());
            }
        }),
        CastKind::Dlna => tokio::spawn(async move {
            if let Err(e) = run_dlna(
                device,
                media_name,
                media_url,
                mime,
                subtitle_url,
                st_bg.clone(),
                cmd_rx,
            )
            .await
                && let Ok(mut g) = st_bg.lock()
            {
                g.status = "Error".into();
                g.error = Some(e.to_string());
            }
        }),
    };
    Ok(ActiveCastSession {
        state,
        cmd_tx,
        task,
    })
}

async fn run_chromecast(
    device: CastDevice,
    media_name: String,
    media_url: String,
    mime: String,
    subtitle_url: Option<String>,
    state: Arc<Mutex<CastPlaybackState>>,
    mut cmd_rx: mpsc::Receiver<CastCommand>,
) -> Result<()> {
    let tcp = tokio::time::timeout(
        Duration::from_secs(8),
        TcpStream::connect((device.ip.as_str(), device.port)),
    )
    .await
    .map_err(|_| TeleFilesError::Network("Timed out connecting to Chromecast.".into()))?
    .map_err(|e| TeleFilesError::Network(format!("Chromecast connect failed: {e}")))?;

    #[allow(deprecated)]
    let tls_cfg =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| TeleFilesError::Other(e.to_string()))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(LanCastCertVerifier))
            .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(tls_cfg));
    let server_name = ServerName::try_from("chromecast.local".to_string())
        .map_err(|_| TeleFilesError::Other("Invalid TLS server name".into()))?;
    let tls = connector
        .connect(server_name, tcp)
        .await
        .map_err(|e| TeleFilesError::Network(format!("Chromecast TLS failed: {e}")))?;

    let (mut reader, mut writer) = tokio::io::split(tls);
    let sender_id = format!(
        "sender-telefiles-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );

    let connect_msg = encode_cast_message(
        &sender_id,
        "receiver-0",
        CAST_NS_CONNECTION,
        r#"{"type":"CONNECT"}"#,
    );
    writer
        .write_all(&connect_msg)
        .await
        .map_err(|e| TeleFilesError::Network(e.to_string()))?;
    let launch_msg = encode_cast_message(
        &sender_id,
        "receiver-0",
        CAST_NS_RECEIVER,
        &serde_json::json!({ "type": "LAUNCH", "appId": CAST_APP_MEDIA, "requestId": 1 })
            .to_string(),
    );
    writer
        .write_all(&launch_msg)
        .await
        .map_err(|e| TeleFilesError::Network(e.to_string()))?;

    let mut transport_id: Option<String> = None;
    let mut media_session_id: Option<i64> = None;
    let mut req_id = 2i64;
    let mut ping_iv = tokio::time::interval(Duration::from_secs(5));
    let mut len_buf = [0u8; 4];

    loop {
        tokio::select! {
            _ = ping_iv.tick() => {
                let ping = encode_cast_message(&sender_id, "receiver-0", CAST_NS_HEARTBEAT, r#"{"type":"PING"}"#);
                if writer.write_all(&ping).await.is_err() {
                    break;
                }
            }
            maybe_cmd = cmd_rx.recv() => {
                let Some(cmd) = maybe_cmd else { break };
                let Some(ref tid) = transport_id else {
                    if matches!(cmd, CastCommand::Stop) { break; }
                    continue;
                };
                match cmd {
                    CastCommand::Stop => {
                        if let Some(mid) = media_session_id {
                            let msg = serde_json::json!({"type":"STOP","mediaSessionId":mid,"requestId":req_id});
                            let _ = writer.write_all(&encode_cast_message(&sender_id, tid, CAST_NS_MEDIA, &msg.to_string())).await;
                        }
                        if let Ok(mut g) = state.lock() { g.status = "Stopped".into(); }
                        break;
                    }
                    CastCommand::Play => {
                        if let Some(mid) = media_session_id {
                            let msg = serde_json::json!({"type":"PLAY","mediaSessionId":mid,"requestId":req_id});
                            req_id += 1;
                            let _ = writer.write_all(&encode_cast_message(&sender_id, tid, CAST_NS_MEDIA, &msg.to_string())).await;
                        }
                    }
                    CastCommand::Pause => {
                        if let Some(mid) = media_session_id {
                            let msg = serde_json::json!({"type":"PAUSE","mediaSessionId":mid,"requestId":req_id});
                            req_id += 1;
                            let _ = writer.write_all(&encode_cast_message(&sender_id, tid, CAST_NS_MEDIA, &msg.to_string())).await;
                        }
                    }
                    CastCommand::Seek(secs) => {
                        if let Some(mid) = media_session_id {
                            let msg = serde_json::json!({"type":"SEEK","mediaSessionId":mid,"currentTime":secs.max(0.0),"requestId":req_id});
                            req_id += 1;
                            let _ = writer.write_all(&encode_cast_message(&sender_id, tid, CAST_NS_MEDIA, &msg.to_string())).await;
                        }
                    }
                    CastCommand::SetVolume(level) => {
                        let msg = serde_json::json!({"type":"SET_VOLUME","volume":{"level":level.clamp(0.0,1.0)},"requestId":req_id});
                        req_id += 1;
                        let _ = writer.write_all(&encode_cast_message(&sender_id, "receiver-0", CAST_NS_RECEIVER, &msg.to_string())).await;
                    }
                    CastCommand::SetMuted(muted) => {
                        let msg = serde_json::json!({"type":"SET_VOLUME","volume":{"muted":muted},"requestId":req_id});
                        req_id += 1;
                        let _ = writer.write_all(&encode_cast_message(&sender_id, "receiver-0", CAST_NS_RECEIVER, &msg.to_string())).await;
                    }
                    CastCommand::ToggleSubtitles(on) => {
                        if let Some(mid) = media_session_id {
                            let active = if on && subtitle_url.is_some() { vec![1] } else { vec![] };
                            let msg = serde_json::json!({"type":"EDIT_TRACKS_INFO","mediaSessionId":mid,"activeTrackIds":active,"requestId":req_id});
                            req_id += 1;
                            let _ = writer.write_all(&encode_cast_message(&sender_id, tid, CAST_NS_MEDIA, &msg.to_string())).await;
                        }
                    }
                }
            }
            read_res = reader.read_exact(&mut len_buf) => {
                if read_res.is_err() { break; }
                let msg_len = u32::from_be_bytes(len_buf) as usize;
                if msg_len == 0 || msg_len > 2 * 1024 * 1024 { break; }
                let mut pb = vec![0u8; msg_len];
                if reader.read_exact(&mut pb).await.is_err() { break; }
                let msg = decode_cast_message(&pb);
                let Ok(data) = serde_json::from_str::<serde_json::Value>(&msg.payload) else { continue };
                let dtype = data.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if msg.namespace == CAST_NS_HEARTBEAT && dtype == "PING" {
                    let pong = encode_cast_message(&sender_id, &msg.source, CAST_NS_HEARTBEAT, r#"{"type":"PONG"}"#);
                    let _ = writer.write_all(&pong).await;
                } else if dtype == "RECEIVER_STATUS" {
                    if let Some(vol) = data.pointer("/status/volume") && let Ok(mut g) = state.lock() {
                        if let Some(lv) = vol.get("level").and_then(|v| v.as_f64()) { g.volume = lv as f32; }
                        if let Some(m) = vol.get("muted").and_then(|v| v.as_bool()) { g.muted = m; }
                    }
                    if transport_id.is_none()
                        && let Some(apps) = data.pointer("/status/applications").and_then(|v| v.as_array())
                        && let Some(app) = apps.iter().find(|a| a.get("appId").and_then(|v| v.as_str()) == Some(CAST_APP_MEDIA))
                        && let Some(tid) = app.get("transportId").and_then(|v| v.as_str())
                    {
                        let tid_s = tid.to_string();
                        let _ = writer.write_all(&encode_cast_message(&sender_id, &tid_s, CAST_NS_CONNECTION, r#"{"type":"CONNECT"}"#)).await;
                        let mut media_obj = serde_json::json!({
                            "contentId": media_url,
                            "streamType": "BUFFERED",
                            "contentType": mime,
                            "metadata": { "type": 0, "metadataType": 0, "title": media_name },
                        });
                        let mut active_tracks: Vec<i32> = Vec::new();
                        if let Some(ref sub) = subtitle_url {
                            media_obj["tracks"] = serde_json::json!([{
                                "trackId": 1,
                                "type": "TEXT",
                                "trackContentId": sub,
                                "trackContentType": "text/vtt",
                                "name": "Subtitles",
                                "subtype": "SUBTITLES"
                            }]);
                            media_obj["textTrackStyle"] = serde_json::json!({
                                "fontScale": 0.85,
                                "foregroundColor": "#FFFFFFFF",
                                "backgroundColor": "#000000C7",
                                "edgeType": "NONE",
                                "windowType": "NONE"
                            });
                            active_tracks.push(1);
                        }
                        let load = serde_json::json!({
                            "type": "LOAD",
                            "requestId": req_id,
                            "autoplay": true,
                            "media": media_obj,
                            "activeTrackIds": active_tracks,
                        });
                        req_id += 1;
                        let _ = writer.write_all(&encode_cast_message(&sender_id, &tid_s, CAST_NS_MEDIA, &load.to_string())).await;
                        transport_id = Some(tid_s);
                        if let Ok(mut g) = state.lock() { g.status = "Buffering".into(); }
                    }
                } else if dtype == "MEDIA_STATUS"
                    && let Some(st) = data.pointer("/status/0")
                {
                    if let Some(mid) = st.get("mediaSessionId").and_then(|v| v.as_i64()) {
                        media_session_id = Some(mid);
                    }
                    if let Ok(mut g) = state.lock() {
                        if let Some(ct) = st.get("currentTime").and_then(|v| v.as_f64()) { g.position_secs = ct; }
                        if let Some(dur) = st.pointer("/media/duration").and_then(|v| v.as_f64()) { g.duration_secs = dur; }
                        match st.get("playerState").and_then(|v| v.as_str()).unwrap_or("") {
                            "PLAYING" => g.status = "Playing".into(),
                            "PAUSED" => g.status = "Paused".into(),
                            "BUFFERING" => g.status = "Buffering".into(),
                            "IDLE" => {
                                let reason = st.get("idleReason").and_then(|v| v.as_str()).unwrap_or("");
                                g.status = if reason == "FINISHED" {
                                    "Finished".into()
                                } else if reason == "ERROR" {
                                    g.error = Some("TV could not decode this media format. Try Convert to MP4 first.".into());
                                    "Error".into()
                                } else {
                                    "Stopped".into()
                                };
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

// ==================== DLNA / UPnP SOAP ====================

fn soap_envelope(service: &str, action: &str, body_inner: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{action} xmlns:u="{service}">{body_inner}</u:{action}></s:Body></s:Envelope>"#
    )
}

pub fn format_dlna_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

fn parse_dlna_time(s: &str) -> f64 {
    let mut parts = s.trim().split(':').filter_map(|p| p.parse::<f64>().ok());
    let h = parts.next().unwrap_or(0.0);
    let m = parts.next().unwrap_or(0.0);
    let sec = parts.next().unwrap_or(0.0);
    h * 3600.0 + m * 60.0 + sec
}

async fn soap_call(
    client: &reqwest::Client,
    url: &str,
    service: &str,
    action: &str,
    inner: &str,
) -> Result<String> {
    let body = soap_envelope(service, action, inner);
    let resp = client
        .post(url)
        .header("Content-Type", r#"text/xml; charset="utf-8""#)
        .header("SOAPACTION", format!(r#""{service}#{action}""#))
        .body(body)
        .send()
        .await
        .map_err(|e| TeleFilesError::Network(format!("DLNA {action} failed: {e}")))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(TeleFilesError::Network(format!(
            "DLNA {action} returned HTTP {status}"
        )));
    }
    Ok(text)
}

async fn run_dlna(
    device: CastDevice,
    media_name: String,
    media_url: String,
    mime: String,
    subtitle_url: Option<String>,
    state: Arc<Mutex<CastPlaybackState>>,
    mut cmd_rx: mpsc::Receiver<CastCommand>,
) -> Result<()> {
    let av_url = device
        .av_transport
        .clone()
        .ok_or_else(|| TeleFilesError::Other("DLNA device missing AVTransport URL".into()))?;
    let av_svc = device
        .av_service
        .clone()
        .unwrap_or_else(|| "urn:schemas-upnp-org:service:AVTransport:1".into());
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .build()
        .map_err(|e| TeleFilesError::Network(e.to_string()))?;

    let sub_meta = subtitle_url
        .as_deref()
        .map(|s| {
            format!(
                r#"<sec:CaptionInfoEx sec:type="vtt">{}</sec:CaptionInfoEx>"#,
                xml_escape(s)
            )
        })
        .unwrap_or_default();
    let didl = format!(
        r#"<DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/" xmlns:sec="http://www.sec.co.kr/"><item id="0" parentID="-1" restricted="1"><dc:title>{}</dc:title><res protocolInfo="http-get:*:{}:*">{}</res>{sub_meta}<upnp:class>object.item.videoItem</upnp:class></item></DIDL-Lite>"#,
        xml_escape(&media_name),
        xml_escape(&mime),
        xml_escape(&media_url),
    );
    soap_call(
        &client,
        &av_url,
        &av_svc,
        "SetAVTransportURI",
        &format!(
            "<InstanceID>0</InstanceID><CurrentURI>{}</CurrentURI><CurrentURIMetaData>{}</CurrentURIMetaData>",
            xml_escape(&media_url),
            xml_escape(&didl)
        ),
    )
    .await?;
    soap_call(
        &client,
        &av_url,
        &av_svc,
        "Play",
        "<InstanceID>0</InstanceID><Speed>1</Speed>",
    )
    .await?;
    if let Ok(mut g) = state.lock() {
        g.status = "Playing".into();
    }

    let mut poll = tokio::time::interval(Duration::from_secs(2));
    loop {
        tokio::select! {
            _ = poll.tick() => {
                if let Ok(xml) = soap_call(&client, &av_url, &av_svc, "GetPositionInfo", "<InstanceID>0</InstanceID>").await {
                    let rel = extract_xml_tag(&xml, "RelTime");
                    let dur = extract_xml_tag(&xml, "TrackDuration");
                    if let Ok(mut g) = state.lock() {
                        if !rel.is_empty() { g.position_secs = parse_dlna_time(&rel); }
                        if !dur.is_empty() { g.duration_secs = parse_dlna_time(&dur); }
                    }
                }
                if let Ok(xml) = soap_call(&client, &av_url, &av_svc, "GetTransportInfo", "<InstanceID>0</InstanceID>").await {
                    let ts = extract_xml_tag(&xml, "CurrentTransportState");
                    if let Ok(mut g) = state.lock() {
                        match ts.as_str() {
                            "PLAYING" => g.status = "Playing".into(),
                            "PAUSED_PLAYBACK" => g.status = "Paused".into(),
                            "TRANSITIONING" => g.status = "Buffering".into(),
                            "STOPPED" => g.status = "Stopped".into(),
                            _ => {}
                        }
                    }
                }
            }
            maybe_cmd = cmd_rx.recv() => {
                let Some(cmd) = maybe_cmd else { break };
                match cmd {
                    CastCommand::Stop => {
                        let _ = soap_call(&client, &av_url, &av_svc, "Stop", "<InstanceID>0</InstanceID>").await;
                        if let Ok(mut g) = state.lock() { g.status = "Stopped".into(); }
                        break;
                    }
                    CastCommand::Play => {
                        let _ = soap_call(&client, &av_url, &av_svc, "Play", "<InstanceID>0</InstanceID><Speed>1</Speed>").await;
                    }
                    CastCommand::Pause => {
                        let _ = soap_call(&client, &av_url, &av_svc, "Pause", "<InstanceID>0</InstanceID>").await;
                    }
                    CastCommand::Seek(secs) => {
                        let target = format_dlna_time(secs);
                        let _ = soap_call(&client, &av_url, &av_svc, "Seek", &format!("<InstanceID>0</InstanceID><Unit>REL_TIME</Unit><Target>{target}</Target>")).await;
                    }
                    CastCommand::SetVolume(vol) => {
                        if let (Some(rc_u), Some(rc_s)) = (&device.rendering_control, &device.rc_service) {
                            let v = (vol.clamp(0.0, 1.0) * 100.0).round() as u32;
                            let _ = soap_call(&client, rc_u, rc_s, "SetVolume", &format!("<InstanceID>0</InstanceID><Channel>Master</Channel><DesiredVolume>{v}</DesiredVolume>")).await;
                            if let Ok(mut g) = state.lock() { g.volume = vol.clamp(0.0, 1.0); }
                        }
                    }
                    CastCommand::SetMuted(muted) => {
                        if let (Some(rc_u), Some(rc_s)) = (&device.rendering_control, &device.rc_service) {
                            let m = if muted { 1 } else { 0 };
                            let _ = soap_call(&client, rc_u, rc_s, "SetMute", &format!("<InstanceID>0</InstanceID><Channel>Master</Channel><DesiredMute>{m}</DesiredMute>")).await;
                            if let Ok(mut g) = state.lock() { g.muted = muted; }
                        }
                    }
                    CastCommand::ToggleSubtitles(_) => {}
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn castv2_protobuf_roundtrip() {
        let json = r#"{"type":"PING","requestId":7}"#;
        let framed = encode_cast_message("sender-1", "receiver-0", CAST_NS_HEARTBEAT, json);
        let len = u32::from_be_bytes(framed[..4].try_into().unwrap()) as usize;
        assert_eq!(len + 4, framed.len());
        let decoded = decode_cast_message(&framed[4..]);
        assert_eq!(decoded.source, "sender-1");
        assert_eq!(decoded.destination, "receiver-0");
        assert_eq!(decoded.namespace, CAST_NS_HEARTBEAT);
        assert_eq!(decoded.payload, json);
    }

    #[test]
    fn parses_dlna_description_xml() {
        let xml = r#"<root xmlns="urn:schemas-upnp-org:device-1-0"><device>
            <deviceType>urn:schemas-upnp-org:device:MediaRenderer:1</deviceType>
            <friendlyName>Living Room TV</friendlyName>
            <manufacturer>LG</manufacturer>
            <modelName>OLED55</modelName>
            <UDN>uuid:abc-123</UDN>
            <serviceList>
                <service>
                    <serviceType>urn:schemas-upnp-org:service:AVTransport:1</serviceType>
                    <controlURL>/upnp/control/AVTransport1</controlURL>
                </service>
                <service>
                    <serviceType>urn:schemas-upnp-org:service:RenderingControl:1</serviceType>
                    <controlURL>/upnp/control/RenderingControl1</controlURL>
                </service>
            </serviceList>
        </device></root>"#;
        let dev = parse_dlna_description(xml, "http://192.168.1.25:49152/desc.xml").unwrap();
        assert_eq!(dev.name, "Living Room TV");
        assert_eq!(dev.id, "dlna:abc-123");
        assert_eq!(
            dev.av_transport.as_deref(),
            Some("http://192.168.1.25:49152/upnp/control/AVTransport1")
        );
        assert!(dev.video);
        assert_eq!(format_dlna_time(3725.0), "01:02:05");
        assert!((parse_dlna_time("01:02:05") - 3725.0).abs() < 0.01);
    }

    #[test]
    fn parses_mdns_chromecast_response() {
        let mut pkt = vec![0u8; 12];
        pkt[6] = 0;
        pkt[7] = 4; // ANCOUNT = 4 (PTR, SRV, TXT, A)

        let svc = "_googlecast._tcp.local";
        let inst = "TV._googlecast._tcp.local";
        let host = "tv.local";

        // PTR
        pkt.extend_from_slice(&encode_dns_name(svc));
        pkt.extend_from_slice(&12u16.to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.extend_from_slice(&120u32.to_be_bytes());
        let ptr_val = encode_dns_name(inst);
        pkt.extend_from_slice(&(ptr_val.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&ptr_val);

        // SRV
        pkt.extend_from_slice(&encode_dns_name(inst));
        pkt.extend_from_slice(&33u16.to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.extend_from_slice(&120u32.to_be_bytes());
        let host_enc = encode_dns_name(host);
        pkt.extend_from_slice(&((6 + host_enc.len()) as u16).to_be_bytes());
        pkt.extend_from_slice(&[0, 0, 0, 0]);
        pkt.extend_from_slice(&8009u16.to_be_bytes());
        pkt.extend_from_slice(&host_enc);

        // TXT
        pkt.extend_from_slice(&encode_dns_name(inst));
        pkt.extend_from_slice(&16u16.to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.extend_from_slice(&120u32.to_be_bytes());
        let txt_items = [
            "id=deadbeef",
            "fn=Bedroom TV",
            "md=Chromecast Ultra",
            "ca=5",
        ];
        let mut txt_data = Vec::new();
        for it in txt_items {
            txt_data.push(it.len() as u8);
            txt_data.extend_from_slice(it.as_bytes());
        }
        pkt.extend_from_slice(&(txt_data.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&txt_data);

        // A
        pkt.extend_from_slice(&encode_dns_name(host));
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.extend_from_slice(&120u32.to_be_bytes());
        pkt.extend_from_slice(&4u16.to_be_bytes());
        pkt.extend_from_slice(&[192, 168, 1, 55]);

        let list = parse_chromecast_mdns(&pkt, "192.168.1.99");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Bedroom TV");
        assert_eq!(list[0].ip, "192.168.1.55");
        assert_eq!(list[0].port, 8009);
        assert!(list[0].video);
        assert!(list[0].hevc);
    }
}
