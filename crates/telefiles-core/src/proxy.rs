use crate::error::{Result, TeleFilesError};
use base64::Engine;
use base64::engine::general_purpose::{
    STANDARD as B64_STD, URL_SAFE as B64_URL, URL_SAFE_NO_PAD as B64_URL_NP,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    Socks5,
    Http,
    Mtproto,
}

impl std::fmt::Display for ProxyKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Socks5 => write!(f, "SOCKS5"),
            Self::Http => write!(f, "HTTP"),
            Self::Mtproto => write!(f, "MTProto"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyServer {
    pub id: String,
    pub name: String,
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub username: String,
    /// Password is kept out of Debug output to avoid leaking secrets in logs.
    #[serde(default)]
    pub password: String,
    /// MTProto hex secret (16 bytes or 17 bytes starting with 0xdd).
    #[serde(default)]
    pub secret: String,
}

impl ProxyServer {
    pub fn display_name(&self) -> String {
        if self.name.trim().is_empty() {
            format!("{}:{}", self.host, self.port)
        } else {
            self.name.clone()
        }
    }

    pub fn validate(mut self) -> Result<Self> {
        self.host = self.host.trim().to_string();
        if self.host.is_empty()
            || self.host.contains(char::is_whitespace)
            || self.host.contains('/')
        {
            return Err(TeleFilesError::Proxy(
                "Enter a valid proxy server host.".into(),
            ));
        }
        if self.port == 0 {
            return Err(TeleFilesError::Proxy(
                "Proxy port must be between 1 and 65535.".into(),
            ));
        }
        if self.id.trim().is_empty() {
            self.id = uuid::Uuid::new_v4().to_string();
        }
        self.name = self.name.trim().chars().take(80).collect();
        if self.kind == ProxyKind::Mtproto {
            self.secret = normalize_mtproto_secret(&self.secret)?;
            self.username.clear();
            self.password.clear();
        } else {
            self.secret.clear();
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ProxyConfig {
    pub enabled: bool,
    pub active_id: String,
    pub servers: Vec<ProxyServer>,
}

impl ProxyConfig {
    pub fn normalized(mut self) -> Self {
        self.servers = self
            .servers
            .into_iter()
            .filter_map(|s| s.validate().ok())
            .collect();
        if !self.servers.iter().any(|s| s.id == self.active_id) {
            self.active_id = self
                .servers
                .first()
                .map(|s| s.id.clone())
                .unwrap_or_default();
        }
        self.enabled = self.enabled && !self.active_id.is_empty();
        self
    }

    pub fn active(&self) -> Option<&ProxyServer> {
        if !self.enabled {
            return None;
        }
        self.servers.iter().find(|s| s.id == self.active_id)
    }
}

/// Validates and converts an MTProto secret (hex, base64, or base64url) to lowercase hex.
/// Rejects fake-TLS (`0xee`-prefixed) secrets with a clear error explaining current support.
pub fn normalize_mtproto_secret(raw: &str) -> Result<String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(TeleFilesError::Proxy(
            "MTProto proxy secret is missing.".into(),
        ));
    }
    let decoded = if s.len().is_multiple_of(2) && s.chars().all(|c| c.is_ascii_hexdigit()) {
        hex::decode(s).map_err(|_| TeleFilesError::Proxy("Invalid MTProto hex secret.".into()))?
    } else if let Ok(b) = B64_STD.decode(s) {
        b
    } else if let Ok(b) = B64_URL.decode(s) {
        b
    } else if let Ok(b) = B64_URL_NP.decode(s.trim_end_matches('=')) {
        b
    } else {
        return Err(TeleFilesError::Proxy(
            "Invalid MTProto proxy secret encoding.".into(),
        ));
    };

    if decoded.len() >= 17 && decoded[0] == 0xee {
        return Err(TeleFilesError::Proxy(
            "Fake-TLS MTProto secrets (starting with 'ee') are not supported yet. Use a SOCKS5, HTTP, or standard/dd MTProto proxy.".into(),
        ));
    }
    if decoded.len() == 16 || (decoded.len() == 17 && decoded[0] == 0xdd) {
        Ok(hex::encode(decoded))
    } else {
        Err(TeleFilesError::Proxy(
            "MTProto secret must decode to 16 bytes (standard) or 17 bytes starting with 'dd'."
                .into(),
        ))
    }
}

/// Parses shared Telegram proxy links:
/// `tg://proxy`, `tg://socks`, `https://t.me/proxy`, `https://t.me/socks`, `https://telegram.me/...`.
pub fn parse_proxy_link(link: &str) -> Result<ProxyServer> {
    let parsed = Url::parse(link.trim())
        .map_err(|_| TeleFilesError::Proxy("Could not parse proxy link URL.".into()))?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    let host_part = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let path_trimmed = parsed.path().trim_matches('/').to_ascii_lowercase();

    let kind_str = if scheme == "tg" {
        host_part
    } else if (scheme == "https" || scheme == "http")
        && matches!(host_part.as_str(), "t.me" | "www.t.me" | "telegram.me")
    {
        path_trimmed
    } else {
        return Err(TeleFilesError::Proxy(
            "Expected tg://proxy, tg://socks, or https://t.me/proxy|socks link.".into(),
        ));
    };

    let mut server = String::new();
    let mut port: Option<u16> = None;
    let mut user = String::new();
    let mut pass = String::new();
    let mut secret = String::new();

    for (k, v) in parsed.query_pairs() {
        match k.to_ascii_lowercase().as_str() {
            "server" => server = v.trim().to_string(),
            "port" => port = v.trim().parse::<u16>().ok(),
            "user" => user = v.trim().to_string(),
            "pass" => pass = v.to_string(),
            "secret" => secret = v.trim().to_string(),
            _ => {}
        }
    }
    let port = port.filter(|p| *p > 0).ok_or_else(|| {
        TeleFilesError::Proxy("Proxy link is missing a valid port (1-65535).".into())
    })?;

    let kind = match kind_str.as_str() {
        "proxy" => ProxyKind::Mtproto,
        "socks" => ProxyKind::Socks5,
        _ => {
            return Err(TeleFilesError::Proxy(
                "Unsupported proxy link type (expected 'proxy' or 'socks').".into(),
            ));
        }
    };

    ProxyServer {
        id: uuid::Uuid::new_v4().to_string(),
        name: format!("{server}:{port}"),
        kind,
        host: server,
        port,
        username: user,
        password: pass,
        secret,
    }
    .validate()
}

/// Opens a TCP tunnel to `target_host:target_port` via an HTTP CONNECT proxy.
pub async fn open_http_connect_tunnel(
    proxy: &ProxyServer,
    target_host: &str,
    target_port: u16,
    timeout: Duration,
) -> Result<TcpStream> {
    let connect_fut = async {
        let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
            .await
            .map_err(|e| TeleFilesError::Proxy(format!("HTTP proxy connect failed: {e}")))?;
        let mut req = format!(
            "CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\n"
        );
        if !proxy.username.is_empty() || !proxy.password.is_empty() {
            let creds = format!("{}:{}", proxy.username, proxy.password);
            let encoded = B64_STD.encode(creds.as_bytes());
            req.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
        }
        req.push_str("\r\n");
        stream
            .write_all(req.as_bytes())
            .await
            .map_err(|e| TeleFilesError::Proxy(format!("HTTP proxy write failed: {e}")))?;

        let mut buf = Vec::with_capacity(1024);
        let mut chunk = [0u8; 512];
        loop {
            let n = stream
                .read(&mut chunk)
                .await
                .map_err(|e| TeleFilesError::Proxy(format!("HTTP proxy read failed: {e}")))?;
            if n == 0 {
                return Err(TeleFilesError::Proxy(
                    "HTTP proxy closed the connection.".into(),
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
            if buf.len() > 16384 {
                return Err(TeleFilesError::Proxy(
                    "HTTP proxy response headers too large.".into(),
                ));
            }
        }
        let first_line = String::from_utf8_lossy(&buf)
            .lines()
            .next()
            .unwrap_or("")
            .to_string();
        if !first_line.starts_with("HTTP/1.") || !first_line.contains(" 200") {
            return Err(TeleFilesError::Proxy(format!(
                "HTTP proxy rejected tunnel: {first_line}"
            )));
        }
        Ok(stream)
    };
    tokio::time::timeout(timeout, connect_fut)
        .await
        .map_err(|_| TeleFilesError::Proxy("HTTP proxy timed out.".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_socks_and_mtproto_links() {
        let socks =
            parse_proxy_link("tg://socks?server=127.0.0.1&port=1080&user=alice&pass=pw").unwrap();
        assert_eq!(socks.kind, ProxyKind::Socks5);
        assert_eq!(socks.host, "127.0.0.1");
        assert_eq!(socks.port, 1080);
        assert_eq!(socks.username, "alice");

        let secret = "dd0102030405060708090a0b0c0d0e0f10";
        let mt = parse_proxy_link(&format!(
            "https://t.me/proxy?server=proxy.example&port=443&secret={secret}"
        ))
        .unwrap();
        assert_eq!(mt.kind, ProxyKind::Mtproto);
        assert_eq!(mt.secret, secret);
    }

    #[test]
    fn rejects_fake_tls_mtproto_secret() {
        let fake_tls = "ee0102030405060708090a0b0c0d0e0f106578616d706c652e636f6d";
        let err = normalize_mtproto_secret(fake_tls).unwrap_err();
        assert!(err.to_string().contains("Fake-TLS"));
    }
}
