//! Which algorithms the connection uses (for the status bar).
//!
//! russh 0.66 computes this internally but doesn't expose it: the
//! `Handler::kex_done` callback takes a type from a private module. So we
//! read the server's cleartext KEXINIT as it passes through the socket and
//! apply the RFC 4253 §7.1 rule ourselves: the first client algorithm that
//! the server also supports.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use russh::Preferred;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Algorithms agreed with the server in the initial key exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Negotiated {
    pub kex: String,
    pub host_key: String,
    /// Client→server cipher.
    pub cipher: String,
    /// Client→server MAC; not used by AEAD ciphers (see [`Negotiated::is_aead`]).
    pub mac: String,
}

impl Negotiated {
    /// The cipher authenticates itself, so no separate MAC is used.
    pub fn is_aead(&self) -> bool {
        self.cipher.contains("gcm") || self.cipher.contains("poly1305")
    }
}

/// The server's algorithm lists from its KEXINIT.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerKexinit {
    pub kex: Vec<String>,
    pub host_key: Vec<String>,
    pub cipher_c2s: Vec<String>,
    pub mac_c2s: Vec<String>,
}

const SSH_MSG_KEXINIT: u8 = 20;
/// Banner lines + first packet never need more than this; give up after.
const MAX_BUFFER: usize = 64 * 1024;

/// The bytes aren't an SSH banner followed by a KEXINIT packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotKexinit;

/// Parse the server's identification lines and first binary packet.
/// `Ok(None)` = need more bytes; `Err` = not parseable (stop looking).
pub fn parse_server_hello(buf: &[u8]) -> Result<Option<ServerKexinit>, NotKexinit> {
    // RFC 4253 §4.2: the server may send other lines before "SSH-".
    let mut pos = 0;
    loop {
        let Some(nl) = buf[pos..].iter().position(|&b| b == b'\n') else {
            return Ok(None);
        };
        let line = &buf[pos..pos + nl];
        pos += nl + 1;
        if line.starts_with(b"SSH-") {
            break;
        }
    }
    let pkt = &buf[pos..];
    if pkt.len() < 5 {
        return Ok(None);
    }
    let len = u32::from_be_bytes(pkt[..4].try_into().unwrap()) as usize;
    if !(5..=35000).contains(&len) {
        return Err(NotKexinit);
    }
    if pkt.len() < 4 + len {
        return Ok(None);
    }
    let padding = pkt[4] as usize;
    let payload = pkt.get(5..4 + len - padding).ok_or(NotKexinit)?;
    if payload.first() != Some(&SSH_MSG_KEXINIT) || payload.len() < 17 {
        return Err(NotKexinit);
    }
    let mut rest = &payload[17..]; // message byte + 16-byte cookie
    let mut lists = Vec::with_capacity(5);
    for _ in 0..5 {
        if rest.len() < 4 {
            return Err(NotKexinit);
        }
        let n = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        let s = rest.get(4..4 + n).ok_or(NotKexinit)?;
        let s = std::str::from_utf8(s).map_err(|_| NotKexinit)?;
        lists.push(
            s.split(',')
                .filter(|x| !x.is_empty())
                .map(str::to_owned)
                .collect(),
        );
        rest = &rest[4 + n..];
    }
    let mut it = lists.into_iter();
    Ok(Some(ServerKexinit {
        kex: it.next().unwrap(),
        host_key: it.next().unwrap(),
        cipher_c2s: it.next().unwrap(),
        mac_c2s: {
            it.next();
            it.next().unwrap()
        }, // skip s2c cipher
    }))
}

/// Markers in the kex list that announce extensions, not real algorithms.
fn is_pseudo(name: &str) -> bool {
    name.starts_with("ext-info-") || name.starts_with("kex-strict-")
}

fn first_common<'a>(
    client: impl IntoIterator<Item = &'a str>,
    server: &[String],
) -> Option<String> {
    client
        .into_iter()
        .filter(|c| !is_pseudo(c))
        .find(|c| server.iter().any(|s| s == c))
        .map(str::to_owned)
}

/// Apply the RFC 4253 rule to our preferences and the server's lists.
pub fn negotiate(client: &Preferred, server: &ServerKexinit) -> Option<Negotiated> {
    let host_keys: Vec<String> = client.key.iter().map(|k| k.to_string()).collect();
    Some(Negotiated {
        kex: first_common(client.kex.iter().map(|k| k.as_ref()), &server.kex)?,
        host_key: first_common(host_keys.iter().map(String::as_str), &server.host_key)?,
        cipher: first_common(client.cipher.iter().map(|c| c.as_ref()), &server.cipher_c2s)?,
        mac: first_common(client.mac.iter().map(|m| m.as_ref()), &server.mac_c2s)
            .unwrap_or_else(|| "none".into()),
    })
}

/// Passes all I/O through unchanged; remembers the server's KEXINIT lists.
pub struct KexinitTap<S> {
    inner: S,
    buf: Option<Vec<u8>>,
    out: Arc<Mutex<Option<ServerKexinit>>>,
}

impl<S> KexinitTap<S> {
    pub fn new(inner: S) -> (Self, Arc<Mutex<Option<ServerKexinit>>>) {
        let out = Arc::new(Mutex::new(None));
        let tap = Self {
            inner,
            buf: Some(Vec::new()),
            out: out.clone(),
        };
        (tap, out)
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for KexinitTap<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let res = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let (Poll::Ready(Ok(())), Some(seen)) = (&res, self.buf.as_mut()) {
            seen.extend_from_slice(&buf.filled()[before..]);
            match parse_server_hello(seen) {
                Ok(None) if seen.len() < MAX_BUFFER => {}
                Ok(Some(k)) => {
                    *self.out.lock().unwrap() = Some(k);
                    self.buf = None;
                }
                _ => self.buf = None,
            }
        }
        res
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for KexinitTap<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, b)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }
    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AlgorithmProfile;

    fn name_list(v: &str) -> Vec<u8> {
        let mut o = (v.len() as u32).to_be_bytes().to_vec();
        o.extend_from_slice(v.as_bytes());
        o
    }

    fn hello(lists: [&str; 6]) -> Vec<u8> {
        let mut payload = vec![SSH_MSG_KEXINIT];
        payload.extend_from_slice(&[7; 16]);
        for l in lists {
            payload.extend(name_list(l));
        }
        for _ in 0..4 {
            payload.extend(name_list("")); // compression, languages
        }
        payload.extend_from_slice(&[0, 0, 0, 0, 0]);
        let padding = 4;
        let len = (1 + payload.len() + padding) as u32;
        let mut out = b"banner line\r\nSSH-2.0-OpenSSH_9.6\r\n".to_vec();
        out.extend_from_slice(&len.to_be_bytes());
        out.push(padding as u8);
        out.extend(payload);
        out.extend_from_slice(&[0; 4]);
        out
    }

    #[test]
    fn parses_kexinit_incrementally() {
        let data = hello([
            "curve25519-sha256,diffie-hellman-group14-sha1",
            "ssh-ed25519",
            "aes128-cbc,chacha20-poly1305@openssh.com",
            "aes128-cbc",
            "hmac-sha1",
            "hmac-sha1",
        ]);
        for cut in [0, 10, 40, data.len() - 1] {
            assert_eq!(parse_server_hello(&data[..cut]), Ok(None), "cut {cut}");
        }
        let k = parse_server_hello(&data).unwrap().unwrap();
        assert_eq!(k.kex, ["curve25519-sha256", "diffie-hellman-group14-sha1"]);
        assert_eq!(
            k.cipher_c2s,
            ["aes128-cbc", "chacha20-poly1305@openssh.com"]
        );
        assert_eq!(k.mac_c2s, ["hmac-sha1"]);
        assert_eq!(
            parse_server_hello(b"SSH-2.0-x\r\n\0\0\0\x09\x04\x05abcdefgh"),
            Err(NotKexinit)
        );
    }

    #[test]
    fn client_preference_wins() {
        let server = ServerKexinit {
            kex: vec![
                "diffie-hellman-group14-sha1".into(),
                "curve25519-sha256".into(),
            ],
            host_key: vec!["ssh-ed25519".into()],
            cipher_c2s: vec!["aes128-cbc".into(), "aes256-gcm@openssh.com".into()],
            mac_c2s: vec!["hmac-sha1".into()],
        };
        let n = negotiate(&AlgorithmProfile::Modern.preferred(), &server).unwrap();
        assert_eq!(n.kex, "curve25519-sha256");
        assert_eq!(n.cipher, "aes256-gcm@openssh.com");
        assert!(n.is_aead());

        let legacy_only = ServerKexinit {
            kex: ["ext-info-s", "diffie-hellman-group14-sha1"]
                .map(String::from)
                .to_vec(),
            cipher_c2s: vec!["aes128-cbc".into()],
            ..server
        };
        assert!(negotiate(&AlgorithmProfile::Modern.preferred(), &legacy_only).is_none());
        let n = negotiate(&AlgorithmProfile::Legacy.preferred(), &legacy_only).unwrap();
        assert_eq!(
            (n.kex.as_str(), n.cipher.as_str(), n.mac.as_str()),
            ("diffie-hellman-group14-sha1", "aes128-cbc", "hmac-sha1")
        );
    }
}
