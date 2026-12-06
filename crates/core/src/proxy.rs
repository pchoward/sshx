//! Reaching the SSH server through a SOCKS5 or HTTP CONNECT proxy.
//! Small client implementations (RFC 1928 + RFC 1929 user/password, and
//! HTTP/1.1 CONNECT with Basic auth). The proxy resolves the host name.

use base64::Engine;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    #[default]
    Socks5,
    Http,
}

#[derive(Debug, Clone)]
pub struct ProxyOptions {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<SecretString>,
}

fn fail(msg: impl Into<String>) -> Error {
    Error::Proxy(msg.into())
}

/// Ask the proxy on `stream` for a tunnel to `host:port`.
pub async fn handshake<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    p: &ProxyOptions,
    host: &str,
    port: u16,
) -> Result<()> {
    match p.kind {
        ProxyKind::Socks5 => socks5(stream, p, host, port).await,
        ProxyKind::Http => http_connect(stream, p, host, port).await,
    }
}

fn io(e: std::io::Error) -> Error {
    fail(format!("the proxy closed the connection ({e})"))
}

async fn socks5<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    p: &ProxyOptions,
    host: &str,
    port: u16,
) -> Result<()> {
    let with_auth = p.username.is_some();
    // Greeting: offer "no auth", plus user/password if we have it.
    let methods: &[u8] = if with_auth { &[0x00, 0x02] } else { &[0x00] };
    let mut hello = vec![0x05, methods.len() as u8];
    hello.extend_from_slice(methods);
    s.write_all(&hello).await.map_err(io)?;
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.map_err(io)?;
    if r[0] != 0x05 {
        return Err(fail("this is not a SOCKS5 proxy"));
    }
    match r[1] {
        0x00 => {}
        0x02 if with_auth => {
            let user = p.username.as_deref().unwrap_or("").as_bytes();
            let pass = p
                .password
                .as_ref()
                .map(|x| x.expose_secret().as_bytes())
                .unwrap_or(b"");
            if user.len() > 255 || pass.len() > 255 {
                return Err(fail("proxy user name or password is too long"));
            }
            let mut a = vec![0x01, user.len() as u8];
            a.extend_from_slice(user);
            a.push(pass.len() as u8);
            a.extend_from_slice(pass);
            s.write_all(&a).await.map_err(io)?;
            let mut r = [0u8; 2];
            s.read_exact(&mut r).await.map_err(io)?;
            if r[1] != 0x00 {
                return Err(fail("the proxy rejected the user name or password"));
            }
        }
        0x02 => return Err(fail("the proxy needs a user name and password")),
        _ => return Err(fail("the proxy accepts none of our login methods")),
    }
    // CONNECT with a domain name (the proxy resolves it), or an IP literal.
    let mut req = vec![0x05, 0x01, 0x00];
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(a)) => {
            req.push(0x01);
            req.extend_from_slice(&a.octets());
        }
        Ok(std::net::IpAddr::V6(a)) => {
            req.push(0x04);
            req.extend_from_slice(&a.octets());
        }
        Err(_) => {
            if host.len() > 255 {
                return Err(fail("host name too long for SOCKS5"));
            }
            req.push(0x03);
            req.push(host.len() as u8);
            req.extend_from_slice(host.as_bytes());
        }
    }
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).await.map_err(io)?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head).await.map_err(io)?;
    if head[1] != 0x00 {
        let why = match head[1] {
            0x02 => "the proxy's rules don't allow this connection",
            0x03 => "the network is unreachable from the proxy",
            0x04 => "the host is unreachable from the proxy",
            0x05 => "the server refused the connection (from the proxy)",
            0x06 => "the connection timed out at the proxy",
            _ => "the proxy could not connect",
        };
        return Err(fail(format!("{why} (SOCKS reply {})", head[1])));
    }
    // Skip the bound address.
    let skip = match head[3] {
        0x01 => 4,
        0x04 => 16,
        0x03 => {
            let mut l = [0u8; 1];
            s.read_exact(&mut l).await.map_err(io)?;
            l[0] as usize
        }
        _ => return Err(fail("the proxy sent an invalid reply")),
    };
    let mut rest = vec![0u8; skip + 2];
    s.read_exact(&mut rest).await.map_err(io)?;
    Ok(())
}

async fn http_connect<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    p: &ProxyOptions,
    host: &str,
    port: u16,
) -> Result<()> {
    let target = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(u) = &p.username {
        let pass = p
            .password
            .as_ref()
            .map(|x| x.expose_secret().to_owned())
            .unwrap_or_default();
        let token = base64::engine::general_purpose::STANDARD.encode(format!("{u}:{pass}"));
        req += &format!("Proxy-Authorization: Basic {token}\r\n");
    }
    req += "\r\n";
    s.write_all(req.as_bytes()).await.map_err(io)?;
    // Read the response head byte by byte so nothing of the SSH stream is
    // consumed after it.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024 {
            return Err(fail("the proxy's reply is too long"));
        }
        let mut b = [0u8; 1];
        s.read_exact(&mut b).await.map_err(io)?;
        head.push(b[0]);
    }
    let text = String::from_utf8_lossy(&head);
    let status_line = text.lines().next().unwrap_or("");
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    match code {
        200..=299 => Ok(()),
        401 | 407 => Err(fail(if p.username.is_some() {
            "the proxy rejected the user name or password"
        } else {
            "the proxy needs a user name and password"
        })),
        _ => Err(fail(format!("the proxy refused: {status_line}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    fn opts(kind: ProxyKind, auth: bool) -> ProxyOptions {
        ProxyOptions {
            kind,
            host: "proxy".into(),
            port: 1080,
            username: auth.then(|| "u".to_owned()),
            password: auth.then(|| SecretString::from("p".to_owned())),
        }
    }

    #[tokio::test]
    async fn socks5_with_auth_and_domain() {
        let (mut c, mut srv) = duplex(1024);
        let server = tokio::spawn(async move {
            let mut b = [0u8; 4];
            srv.read_exact(&mut b).await.unwrap();
            assert_eq!(b, [5, 2, 0, 2]);
            srv.write_all(&[5, 2]).await.unwrap();
            let mut a = [0u8; 5];
            srv.read_exact(&mut a).await.unwrap();
            assert_eq!(a, [1, 1, b'u', 1, b'p']);
            srv.write_all(&[1, 0]).await.unwrap();
            let mut r = vec![0u8; 5 + 11 + 2];
            srv.read_exact(&mut r).await.unwrap();
            assert_eq!(&r[..5], &[5, 1, 0, 3, 11]);
            assert_eq!(&r[5..16], b"example.org");
            assert_eq!(&r[16..], &22u16.to_be_bytes());
            srv.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0, b'S'])
                .await
                .unwrap();
        });
        handshake(&mut c, &opts(ProxyKind::Socks5, true), "example.org", 22)
            .await
            .unwrap();
        server.await.unwrap();
        // The byte after the reply belongs to the tunnel.
        let mut b = [0u8; 1];
        c.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"S");
    }

    #[tokio::test]
    async fn socks5_refusal_is_plain_language() {
        let (mut c, mut srv) = duplex(1024);
        tokio::spawn(async move {
            let mut b = [0u8; 3];
            srv.read_exact(&mut b).await.unwrap();
            srv.write_all(&[5, 0]).await.unwrap();
            let mut r = [0u8; 10];
            srv.read_exact(&mut r).await.unwrap();
            srv.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0])
                .await
                .unwrap();
        });
        let e = handshake(&mut c, &opts(ProxyKind::Socks5, false), "10.0.0.1", 22)
            .await
            .unwrap_err();
        assert!(e.to_string().contains("refused"), "{e}");
    }

    #[tokio::test]
    async fn http_connect_basic_auth() {
        let (mut c, mut srv) = duplex(4096);
        tokio::spawn(async move {
            let mut buf = Vec::new();
            while !buf.ends_with(b"\r\n\r\n") {
                let mut b = [0u8; 1];
                srv.read_exact(&mut b).await.unwrap();
                buf.push(b[0]);
            }
            let t = String::from_utf8(buf).unwrap();
            assert!(t.starts_with("CONNECT h:22 HTTP/1.1\r\n"), "{t}");
            assert!(t.contains("Proxy-Authorization: Basic dTpw\r\n"), "{t}");
            srv.write_all(b"HTTP/1.1 200 Connection established\r\nX: y\r\n\r\nSSH")
                .await
                .unwrap();
        });
        handshake(&mut c, &opts(ProxyKind::Http, true), "h", 22)
            .await
            .unwrap();
        let mut b = [0u8; 3];
        c.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"SSH");
    }

    #[tokio::test]
    async fn http_407_explains() {
        let (mut c, mut srv) = duplex(4096);
        tokio::spawn(async move {
            let mut b = [0u8; 64];
            let _ = srv.read(&mut b).await;
            srv.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                .await
                .unwrap();
        });
        let e = handshake(&mut c, &opts(ProxyKind::Http, false), "h", 22)
            .await
            .unwrap_err();
        assert!(e.to_string().contains("needs a user name"), "{e}");
    }
}
