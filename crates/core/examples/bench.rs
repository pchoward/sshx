//! Throughput of the copy engine: upload then download one file.
//!
//! cargo run --release -p sshx-core --example bench -- <file> [host] [port] [chunk_kib] [depth]
//! Logs in as the Docker test user (tester/testpass). Used by bench/run.sh.

use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use secrecy::SecretString;
use sshx_core::copy::{self, CopyOptions, FileCopy, RateLimiter, WriteMode};
use sshx_core::remote_fs::StopToken;
use sshx_core::transfer::Direction;
use sshx_core::*;

struct AcceptAll;

#[async_trait]
impl HostKeyVerifier for AcceptAll {
    async fn verify(&self, _: &HostKeyInfo) -> HostKeyDecision {
        HostKeyDecision::AcceptOnce
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let file = args
        .get(1)
        .expect("usage: bench <file> [host] [port] [chunk_kib] [depth]");
    let host = args.get(2).cloned().unwrap_or_else(|| "127.0.0.1".into());
    let port: u16 = args.get(3).map_or(2221, |p| p.parse().unwrap());
    // 0 = as large as the server allows
    let chunk: u32 = args.get(4).map_or(0, |c| c.parse().unwrap()) * 1024;
    let depth: usize = args.get(5).map_or(64, |d| d.parse().unwrap());

    let mut o = ConnectOptions::new(host, port, "tester");
    o.auth = vec![AuthMethod::Password(SecretString::from(
        "testpass".to_owned(),
    ))];
    let conn = Connection::connect(o, Arc::new(AcceptAll), Arc::new(NoPrompter)).await?;
    let ch = conn.open_xfer_channel().await?;
    let opts = CopyOptions {
        chunk,
        depth,
        ..Default::default()
    };
    let lim = RateLimiter::new(0);
    let size = std::fs::metadata(file)?.len() as f64 / 1e6;
    let remote = "/tmp/sshx-bench.bin";
    let back = format!("{file}.back");

    for (dir, src, dst) in [
        (Direction::Upload, file.as_str(), remote),
        (Direction::Download, remote, back.as_str()),
    ] {
        let job = FileCopy {
            direction: dir,
            src: src.into(),
            dst: dst.into(),
            mtime: None,
            perms: None,
            mode: WriteMode::Fresh,
            known_good: 0,
        };
        let t = Instant::now();
        copy::copy_file(&ch, &job, &opts, &lim, &StopToken::new(), |_| {}).await?;
        let s = t.elapsed().as_secs_f64();
        println!("sshx {dir:?}: {:.1} MB/s ({s:.2} s)", size / s);
    }
    let _ = std::fs::remove_file(&back);
    ch.remove(remote).await?;
    Ok(())
}
