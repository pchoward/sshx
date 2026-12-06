//! Single-file legacy SCP framing over an authenticated SSH exec channel.

use std::io;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufStream};
use tokio::time::timeout;

const IO_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_LINE: usize = 8192;

pub(super) struct Wire<S> {
    stream: BufStream<S>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Wire<S> {
    pub(super) fn new(stream: S) -> Self {
        Self {
            stream: BufStream::new(stream),
        }
    }

    pub(super) async fn upload_start(&mut self, size: u64) -> io::Result<()> {
        self.wait_ack().await?;
        self.send(format!("C0600 {size} payload\n").as_bytes())
            .await?;
        self.wait_ack().await
    }

    pub(super) async fn download_start(&mut self, expected: &str) -> io::Result<u64> {
        self.send(&[0]).await?;
        let kind = self.read_byte().await?;
        match kind {
            1 | 2 => return Err(self.server_error().await),
            b'C' => {}
            _ => return Err(invalid("Expected an SCP file header")),
        }
        let header = self.read_line().await?;
        let mut fields = header.splitn(3, ' ');
        let mode = fields
            .next()
            .ok_or_else(|| invalid("SCP file mode is missing"))?;
        let size = fields
            .next()
            .and_then(|size| size.parse().ok())
            .ok_or_else(|| invalid("Invalid SCP file size"))?;
        let name = fields
            .next()
            .ok_or_else(|| invalid("SCP filename is missing"))?;
        if mode.len() != 4 || !mode.bytes().all(|byte| (b'0'..=b'7').contains(&byte)) {
            return Err(invalid("Invalid SCP file mode"));
        }
        if name != expected {
            return Err(invalid(
                "SCP response does not match the requested filename",
            ));
        }
        self.send(&[0]).await?;
        Ok(size)
    }

    pub(super) async fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        timeout(IO_TIMEOUT, async {
            self.stream.write_all(bytes).await?;
            self.stream.flush().await
        })
        .await?
    }

    pub(super) async fn receive(&mut self, bytes: &mut [u8]) -> io::Result<()> {
        timeout(IO_TIMEOUT, self.stream.read_exact(bytes)).await??;
        Ok(())
    }

    pub(super) async fn upload_finish(&mut self) -> io::Result<()> {
        self.send(&[0]).await?;
        self.wait_ack().await?;
        timeout(IO_TIMEOUT, self.stream.shutdown()).await?
    }

    pub(super) async fn download_finish(&mut self) -> io::Result<()> {
        self.wait_ack().await?;
        self.send(&[0]).await?;
        timeout(IO_TIMEOUT, self.stream.shutdown()).await?
    }

    async fn read_byte(&mut self) -> io::Result<u8> {
        timeout(IO_TIMEOUT, self.stream.read_u8()).await?
    }

    async fn wait_ack(&mut self) -> io::Result<()> {
        match self.read_byte().await? {
            0 => Ok(()),
            1 | 2 => Err(self.server_error().await),
            _ => Err(invalid("Invalid SCP acknowledgement")),
        }
    }

    async fn server_error(&mut self) -> io::Error {
        let message = self
            .read_line()
            .await
            .unwrap_or_else(|_| "Server refused SCP".into());
        io::Error::other(message)
    }

    async fn read_line(&mut self) -> io::Result<String> {
        let mut line = Vec::new();
        let mut reader = (&mut self.stream).take(MAX_LINE as u64);
        timeout(IO_TIMEOUT, reader.read_until(b'\n', &mut line)).await??;
        if line.pop() != Some(b'\n') {
            return Err(invalid("Incomplete SCP control line"));
        }
        String::from_utf8(line).map_err(|_| invalid("Invalid SCP control line encoding"))
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn receives_a_file_with_a_space_in_its_name() {
        let (client, mut peer) = tokio::io::duplex(256);
        let server = tokio::spawn(async move {
            assert_eq!(peer.read_u8().await.unwrap(), 0);
            peer.write_all(b"C0644 3 a file\n").await.unwrap();
            assert_eq!(peer.read_u8().await.unwrap(), 0);
            peer.write_all(b"abc\0").await.unwrap();
            assert_eq!(peer.read_u8().await.unwrap(), 0);
        });
        let mut wire = Wire::new(client);
        assert_eq!(wire.download_start("a file").await.unwrap(), 3);
        let mut bytes = [0; 3];
        wire.receive(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"abc");
        wire.download_finish().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_invalid_or_unexpected_headers() {
        for header in [
            b"C0644 3 other\n".as_slice(),
            b"C9999 3 requested\n",
            b"D0755 0 requested\n",
        ] {
            let (client, mut peer) = tokio::io::duplex(256);
            peer.write_all(header).await.unwrap();
            let error = Wire::new(client)
                .download_start("requested")
                .await
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
    }
}
