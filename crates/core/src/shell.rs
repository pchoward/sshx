//! Interactive PTY shell channel.

use russh::client::Msg;
use russh::{Channel, ChannelMsg, ChannelReadHalf, ChannelWriteHalf};

use crate::error::Result;

#[derive(Debug, Clone)]
pub struct PtyOptions {
    pub term: String,
    pub cols: u32,
    pub rows: u32,
    /// Environment for the shell. Servers only accept names their `AcceptEnv`
    /// lists (stock Debian/Ubuntu: `LANG LC_*`); refusals are ignored.
    pub env: Vec<(String, String)>,
}

impl Default for PtyOptions {
    fn default() -> Self {
        Self {
            term: "xterm-256color".into(),
            cols: 80,
            rows: 24,
            env: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub enum ShellEvent {
    Output(Vec<u8>),
    ExitStatus(u32),
    /// The channel is closed; no more events follow.
    Closed,
}

pub struct Shell {
    reader: ChannelReadHalf,
    writer: ChannelWriteHalf<Msg>,
}

impl Shell {
    pub(crate) async fn start(ch: Channel<Msg>, pty: PtyOptions) -> Result<Self> {
        for (k, v) in &pty.env {
            ch.set_env(false, k.as_str(), v.as_str()).await?;
        }
        ch.request_pty(true, &pty.term, pty.cols, pty.rows, 0, 0, &[])
            .await?;
        ch.request_shell(true).await?;
        let (reader, writer) = ch.split();
        Ok(Self { reader, writer })
    }

    pub async fn write(&self, data: &[u8]) -> Result<()> {
        self.writer.data_bytes(data.to_vec()).await?;
        Ok(())
    }

    pub async fn resize(&self, cols: u32, rows: u32) -> Result<()> {
        self.writer.window_change(cols, rows, 0, 0).await?;
        Ok(())
    }

    /// Next event from the server. Returns `Closed` once, then keeps returning it.
    pub async fn next_event(&mut self) -> ShellEvent {
        loop {
            match self.reader.wait().await {
                None | Some(ChannelMsg::Close) => return ShellEvent::Closed,
                Some(ChannelMsg::Data { data }) => return ShellEvent::Output(data.to_vec()),
                // stderr on a PTY channel is unusual, but show it anyway
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    return ShellEvent::Output(data.to_vec());
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    return ShellEvent::ExitStatus(exit_status);
                }
                Some(_) => continue,
            }
        }
    }

    pub async fn close(&self) -> Result<()> {
        self.writer.close().await?;
        Ok(())
    }
}
