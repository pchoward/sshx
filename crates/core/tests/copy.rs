//! Pipelined copy, `.filepart` resume and preserve against the Docker test
//! server. The "dropped connection" tests go through a small TCP proxy in
//! the test that cuts the connection mid-transfer (instead of toxiproxy).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use async_trait::async_trait;
use secrecy::SecretString;
use sshx_core::copy::{self, Copied};
use sshx_core::remote_fs::StopToken;
use sshx_core::transfer::Direction;
use sshx_core::*;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

const MODERN: u16 = 2221;

fn host() -> String {
    std::env::var("SSHX_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into())
}

async fn server_missing() -> bool {
    let up = tokio::time::timeout(
        Duration::from_secs(2),
        TcpStream::connect((host().as_str(), MODERN)),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false);
    if !up {
        if std::env::var("SSHX_REQUIRE_IT").as_deref() == Ok("1") {
            panic!("test SSH server not reachable");
        }
        eprintln!("SKIP: test SSH server not reachable");
    }
    !up
}

struct AcceptAll;

#[async_trait]
impl HostKeyVerifier for AcceptAll {
    async fn verify(&self, _: &HostKeyInfo) -> HostKeyDecision {
        HostKeyDecision::AcceptOnce
    }
}

async fn connect_to(host: &str, port: u16) -> Connection {
    let mut o = ConnectOptions::new(host, port, "tester");
    o.auth = vec![AuthMethod::Password(SecretString::from(
        "testpass".to_owned(),
    ))];
    Connection::connect(o, Arc::new(AcceptAll), Arc::new(NoPrompter))
        .await
        .unwrap()
}

/// Deterministic, incompressible-ish bytes, so a hole or a shifted block shows.
fn data(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// Forwards one connection to the server until `cut` is notified, then drops it.
async fn cutting_proxy() -> (u16, Arc<Notify>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let cut = Arc::new(Notify::new());
    let c = cut.clone();
    tokio::spawn(async move {
        let (mut a, _) = l.accept().await.unwrap();
        let mut b = TcpStream::connect((host().as_str(), MODERN)).await.unwrap();
        tokio::select! {
            _ = tokio::io::copy_bidirectional(&mut a, &mut b) => {}
            _ = c.notified() => {}
        }
        // both sockets dropped here
    });
    (port, cut)
}

struct Scratch {
    remote: String,
    local: tempfile::TempDir,
}

async fn scratch(conn: &Connection) -> Scratch {
    let fs = conn.browse().await.unwrap();
    let remote = format!("{}/cp-{}", fs.home(), uuid::Uuid::new_v4());
    fs.mkdir(&remote).await.unwrap();
    Scratch {
        remote,
        local: tempfile::tempdir().unwrap(),
    }
}

fn job(direction: Direction, src: &str, dst: &str, mode: WriteMode) -> FileCopy {
    FileCopy {
        direction,
        src: src.to_owned(),
        dst: dst.to_owned(),
        mtime: None,
        perms: None,
        mode,
        known_good: 0,
    }
}

async fn run(ch: &XferChannel, j: &FileCopy, opts: &CopyOptions) -> Result<Copied> {
    let lim = RateLimiter::new(0);
    copy::copy_file(ch, j, opts, &lim, &StopToken::new(), |_| {}).await
}

fn lp(dir: &Path, name: &str) -> String {
    dir.join(name).display().to_string()
}

#[tokio::test]
async fn pipelined_round_trip_preserves_mtime() {
    if server_missing().await {
        return;
    }
    let conn = connect_to(&host(), MODERN).await;
    let s = scratch(&conn).await;
    let ch = conn.open_xfer_channel().await.unwrap();
    let body = data(5 * 1024 * 1024 + 123, 7); // not a multiple of the chunk
    let src = lp(s.local.path(), "src.bin");
    std::fs::write(&src, &body).unwrap();
    let remote = format!("{}/up.bin", s.remote);

    let mut up = job(Direction::Upload, &src, &remote, WriteMode::Fresh);
    up.mtime = Some(1_704_164_645);
    up.perms = Some(0o640);
    let opts = CopyOptions {
        preserve_perms: true,
        ..Default::default()
    };
    let c = run(&ch, &up, &opts).await.unwrap();
    assert_eq!(c.size, body.len() as u64);
    let a = ch.remote_attrs(&remote).await.unwrap().unwrap();
    assert_eq!(a.size, Some(body.len() as u64));
    assert_eq!(a.mtime, Some(1_704_164_645));
    assert_eq!(a.permissions.unwrap() & 0o777, 0o640);
    assert_eq!(
        ch.remote_size(&format!("{remote}.filepart")).await.unwrap(),
        None
    );

    let back = lp(s.local.path(), "back.bin");
    let down = job(Direction::Download, &remote, &back, WriteMode::Fresh);
    run(&ch, &down, &opts).await.unwrap();
    assert_eq!(std::fs::read(&back).unwrap(), body);
    let m = std::fs::metadata(&back).unwrap().modified().unwrap();
    assert_eq!(
        m.duration_since(UNIX_EPOCH).unwrap().as_secs(),
        1_704_164_645
    );
    assert!(!Path::new(&format!("{back}.filepart")).exists());

    // Fresh over an existing file replaces it.
    std::fs::write(&src, b"short").unwrap();
    run(&ch, &up, &opts).await.unwrap();
    run(&ch, &down, &opts).await.unwrap();
    assert_eq!(std::fs::read(&back).unwrap(), b"short");
    conn.browse()
        .await
        .unwrap()
        .remove(&s.remote, &StopToken::new())
        .await
        .unwrap();
}

#[tokio::test]
async fn compatibility_mode_and_append_resume() {
    if server_missing().await {
        return;
    }
    let conn = connect_to(&host(), MODERN).await;
    let s = scratch(&conn).await;
    let ch = conn.open_xfer_channel().await.unwrap();
    let body = data(300_000, 3);
    let src = lp(s.local.path(), "a.bin");
    std::fs::write(&src, &body).unwrap();
    let remote = format!("{}/a.bin", s.remote);
    let compat = CopyOptions {
        depth: 1,
        ..Default::default()
    };
    run(
        &ch,
        &job(Direction::Upload, &src, &remote, WriteMode::Fresh),
        &compat,
    )
    .await
    .unwrap();

    // "Resume" a local copy someone else started: the first 100 000 bytes are there.
    let dst = lp(s.local.path(), "partial.bin");
    std::fs::write(&dst, &body[..100_000]).unwrap();
    let c = run(
        &ch,
        &job(Direction::Download, &remote, &dst, WriteMode::AppendDst),
        &compat,
    )
    .await
    .unwrap();
    assert_eq!(c.resumed_from, 100_000);
    assert_eq!(std::fs::read(&dst).unwrap(), body);
    conn.browse()
        .await
        .unwrap()
        .remove(&s.remote, &StopToken::new())
        .await
        .unwrap();
}

/// Cut the connection once `cut_at` bytes are done, expect an error, then
/// finish on a new connection from the `.filepart` and compare.
async fn resume_after_drop(direction: Direction, use_known_good: bool) {
    let direct = connect_to(&host(), MODERN).await;
    let s = scratch(&direct).await;
    let dch = direct.open_xfer_channel().await.unwrap();
    let body = data(40 * 1024 * 1024, 11);
    let local_src = lp(s.local.path(), "big.bin");
    std::fs::write(&local_src, &body).unwrap();
    let remote = format!("{}/big.bin", s.remote);
    let local_dst = lp(s.local.path(), "big-down.bin");
    if direction == Direction::Download {
        run(
            &dch,
            &job(Direction::Upload, &local_src, &remote, WriteMode::Fresh),
            &CopyOptions::default(),
        )
        .await
        .unwrap();
    }
    let (src, dst) = match direction {
        Direction::Upload => (local_src.as_str(), remote.as_str()),
        Direction::Download => (remote.as_str(), local_dst.as_str()),
    };

    // 1st attempt through the proxy, slowed down so the cut lands mid-file.
    let (port, cut) = cutting_proxy().await;
    let via = connect_to("127.0.0.1", port).await;
    let ch = via.open_xfer_channel().await.unwrap();
    let lim = RateLimiter::new(40 * 1024 * 1024);
    let fired = AtomicBool::new(false);
    let last = std::sync::atomic::AtomicU64::new(0);
    let first = copy::copy_file(
        &ch,
        &job(direction, src, dst, WriteMode::Fresh),
        &CopyOptions::default(),
        &lim,
        &StopToken::new(),
        |done| {
            last.store(done, Ordering::Relaxed);
            if done >= 20 * 1024 * 1024 && !fired.swap(true, Ordering::Relaxed) {
                cut.notify_one();
            }
        },
    )
    .await;
    assert!(first.is_err(), "the cut connection should fail the copy");
    // The real name doesn't exist yet: only the partial file does.
    match direction {
        Direction::Upload => assert_eq!(dch.remote_size(&remote).await.unwrap(), None),
        Direction::Download => assert!(!Path::new(&local_dst).exists()),
    }

    // 2nd attempt on a new connection continues the partial file.
    let mut again = job(direction, src, dst, WriteMode::ContinuePart);
    if use_known_good {
        again.known_good = last.load(Ordering::Relaxed);
    }
    let c = run(&dch, &again, &CopyOptions::default()).await.unwrap();
    assert!(c.resumed_from > 0, "did not resume: {c:?}");
    assert!(c.resumed_from < body.len() as u64);
    if use_known_good {
        // Exactly where the acknowledgements stopped, not 8 MiB before.
        assert_eq!(c.resumed_from, last.load(Ordering::Relaxed));
    }
    eprintln!(
        "{direction:?}: resumed from {} of {}",
        c.resumed_from,
        body.len()
    );

    let check = lp(s.local.path(), "check.bin");
    let got = match direction {
        Direction::Upload => {
            run(
                &dch,
                &job(Direction::Download, &remote, &check, WriteMode::Fresh),
                &CopyOptions::default(),
            )
            .await
            .unwrap();
            std::fs::read(&check).unwrap()
        }
        Direction::Download => std::fs::read(&local_dst).unwrap(),
    };
    assert!(got == body, "content differs after resume");
    direct
        .browse()
        .await
        .unwrap()
        .remove(&s.remote, &StopToken::new())
        .await
        .unwrap();
}

#[tokio::test]
async fn upload_resumes_after_dropped_connection() {
    if server_missing().await {
        return;
    }
    resume_after_drop(Direction::Upload, false).await;
}

#[tokio::test]
async fn upload_resumes_from_acknowledged_bytes() {
    if server_missing().await {
        return;
    }
    resume_after_drop(Direction::Upload, true).await;
}

#[tokio::test]
async fn download_resumes_after_dropped_connection() {
    if server_missing().await {
        return;
    }
    resume_after_drop(Direction::Download, false).await;
}

#[tokio::test]
async fn speed_limit_is_respected() {
    if server_missing().await {
        return;
    }
    let conn = connect_to(&host(), MODERN).await;
    let s = scratch(&conn).await;
    let ch = conn.open_xfer_channel().await.unwrap();
    let src = lp(s.local.path(), "s.bin");
    std::fs::write(&src, data(3 * 1024 * 1024, 5)).unwrap();
    let lim = RateLimiter::new(1024 * 1024); // 1 MiB/s: ~2 s after the 1 s burst
    let t = std::time::Instant::now();
    let mut first_progress = None;
    copy::copy_file(
        &ch,
        &job(
            Direction::Upload,
            &src,
            &format!("{}/s.bin", s.remote),
            WriteMode::Fresh,
        ),
        &CopyOptions::default(),
        &lim,
        &StopToken::new(),
        |done| {
            if done > 0 && first_progress.is_none() {
                first_progress = Some(t.elapsed());
            }
        },
    )
    .await
    .unwrap();
    let e = t.elapsed();
    // Progress is reported while the limit holds requests back, not at the end.
    let fp = first_progress.unwrap();
    assert!(
        fp < Duration::from_millis(1500),
        "first progress after {fp:?}"
    );
    assert!(
        e >= Duration::from_millis(1700),
        "too fast for the limit: {e:?}"
    );
    assert!(e < Duration::from_secs(6), "{e:?}");
    conn.browse()
        .await
        .unwrap()
        .remove(&s.remote, &StopToken::new())
        .await
        .unwrap();
}
