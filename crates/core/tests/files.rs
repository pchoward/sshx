//! File browser and transfer tests against the Docker test server
//! (`tests/docker`, fixtures in /srv/fixtures). Skipped when the server is
//! down unless SSHX_REQUIRE_IT=1.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use secrecy::SecretString;
use sshx_core::copy;
use sshx_core::cwd::{OscCwdParser, TAB_ENV};
use sshx_core::transfer::{self, Direction};
use sshx_core::*;

const MODERN: u16 = 2221;
const SCP_ONLY: u16 = 2223;
const FIX: &str = "/srv/fixtures";

fn host() -> String {
    std::env::var("SSHX_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into())
}

async fn server_missing(port: u16) -> bool {
    let up = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::TcpStream::connect((host().as_str(), port)),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false);
    if !up {
        if std::env::var("SSHX_REQUIRE_IT").as_deref() == Ok("1") {
            panic!("test SSH server not reachable on port {port}");
        }
        eprintln!("SKIP: test SSH server not reachable on port {port}");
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

async fn connect(port: u16) -> Connection {
    let mut o = ConnectOptions::new(host(), port, "tester");
    o.auth = vec![AuthMethod::Password(SecretString::from(
        "testpass".to_owned(),
    ))];
    Connection::connect(o, Arc::new(AcceptAll), Arc::new(NoPrompter))
        .await
        .unwrap()
}

/// A fresh remote scratch folder per test (tests run in parallel).
async fn scratch(fs: &RemoteFs) -> String {
    let d = format!("{}/it-{}", fs.home(), uuid::Uuid::new_v4());
    fs.mkdir(&d).await.unwrap();
    d
}

/// Run a plan the simple way: folders, then each file fresh.
async fn run_plan(
    ch: &XferChannel,
    direction: Direction,
    plan: &transfer::Plan,
    stop: &StopToken,
    mut progress: impl FnMut(u64),
) -> Result<u64> {
    let lim = RateLimiter::new(0);
    let mut total = 0;
    for it in &plan.items {
        if it.is_dir {
            match direction {
                Direction::Upload => {
                    if ch.remote_attrs(&it.dst).await?.is_none() {
                        ch.mkdir(&it.dst).await?;
                    }
                }
                Direction::Download => std::fs::create_dir_all(&it.dst).unwrap(),
            }
            continue;
        }
        let job = FileCopy {
            direction,
            src: it.src.clone(),
            dst: it.dst.clone(),
            mtime: it.mtime,
            perms: it.perms,
            mode: WriteMode::Fresh,
            known_good: 0,
        };
        let base = total;
        let c = copy::copy_file(ch, &job, &CopyOptions::default(), &lim, stop, |d| {
            progress(base + d)
        })
        .await?;
        total += c.size;
    }
    Ok(total)
}

#[tokio::test]
async fn listing_shows_attributes_links_and_owners() {
    if server_missing(MODERN).await {
        return;
    }
    let conn = connect(MODERN).await;
    let fs = conn.browse().await.unwrap();
    assert_eq!(fs.home(), "/home/tester");
    let l = fs.list(FIX).await.unwrap();
    let get = |n: &str| {
        l.iter()
            .find(|e| e.name == n)
            .unwrap_or_else(|| panic!("{n} missing"))
    };

    let mut names: Vec<_> = l.iter().map(|e| e.name.as_str()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            ".hidden",
            "broken-link",
            "hello.txt",
            "link-to-hello",
            "link-to-sub",
            "locked",
            "owned.txt",
            "sub",
            "with space.txt"
        ]
    );
    let h = get("hello.txt");
    assert_eq!(
        (h.kind, h.size, h.permissions),
        (FileKind::File, 6, Some(0o644))
    );
    assert_eq!(h.mtime, Some(1704164645)); // 2024-01-02 03:04:05 UTC
    assert_eq!(
        (h.owner.as_deref(), h.group.as_deref()),
        (Some("root"), Some("root"))
    );
    assert_eq!(h.path, "/srv/fixtures/hello.txt");
    let o = get("owned.txt");
    assert_eq!(
        (o.owner.as_deref(), o.permissions),
        (Some("tester"), Some(0o640))
    );
    assert!(get(".hidden").hidden && !h.hidden);
    assert_eq!(get("with space.txt").path, "/srv/fixtures/with space.txt");

    let lf = get("link-to-hello");
    assert_eq!(
        (lf.kind, lf.link_target.as_deref(), lf.target_is_dir),
        (FileKind::Symlink, Some("hello.txt"), false)
    );
    let ld = get("link-to-sub");
    assert!(ld.target_is_dir && ld.is_navigable());
    let b = get("broken-link");
    assert_eq!(
        (b.link_target.as_deref(), b.target_is_dir),
        (Some("nowhere"), false)
    );
    assert_eq!(get("sub").kind, FileKind::Dir);

    // Navigating through a link to a folder works.
    let sub = fs.list("/srv/fixtures/link-to-sub").await.unwrap();
    assert_eq!(sub[0].name, "nested.txt");
    assert_eq!(fs.canonicalize("/srv/fixtures/sub/..").await.unwrap(), FIX);

    // Plain-language errors.
    let e = fs.list("/srv/fixtures/locked").await.unwrap_err();
    assert_eq!(e.to_string(), "Permission denied: /srv/fixtures/locked");
    let e = fs.list("/nope").await.unwrap_err();
    assert_eq!(e.to_string(), "No such file or directory: /nope");
}

#[tokio::test]
async fn file_operations() {
    if server_missing(MODERN).await {
        return;
    }
    let conn = connect(MODERN).await;
    let fs = conn.browse().await.unwrap();
    let d = scratch(&fs).await;
    let p = |n: &str| format!("{d}/{n}");

    fs.mkdir(&p("a")).await.unwrap();
    assert!(fs.mkdir(&p("a")).await.is_err());
    fs.mkdir(&p("a/deep")).await.unwrap();
    conn.exec(&format!(
        "printf 12345 > '{}'; printf xy > '{}'",
        p("a/f.txt"),
        p("a/deep/g.txt")
    ))
    .await
    .unwrap();
    // A link to a folder outside: deleting the tree must not follow it.
    fs.symlink(&p("a/out"), "/srv/fixtures/sub").await.unwrap();
    let st = fs.stat(&p("a/out")).await.unwrap();
    assert_eq!(
        (st.kind, st.link_target.as_deref(), st.target_is_dir),
        (FileKind::Symlink, Some("/srv/fixtures/sub"), true)
    );

    let size = fs.dir_size(&p("a"), &StopToken::new()).await.unwrap();
    assert_eq!((size.files, size.dirs), (3, 1)); // f.txt, g.txt, the link; deep/
    assert_eq!(size.bytes, 5 + 2 + "/srv/fixtures/sub".len() as u64);

    fs.rename(&p("a/f.txt"), &p("a/renamed.txt")).await.unwrap();
    let e = fs
        .rename(&p("a/renamed.txt"), &p("a/deep"))
        .await
        .unwrap_err();
    assert!(e.to_string().starts_with("It already exists"), "{e}");
    fs.set_permissions(&p("a/renamed.txt"), 0o600)
        .await
        .unwrap();
    assert_eq!(
        fs.stat(&p("a/renamed.txt")).await.unwrap().permissions,
        Some(0o600)
    );

    let stop = StopToken::new();
    stop.stop();
    assert!(matches!(
        fs.remove(&p("a"), &stop).await,
        Err(Error::Stopped)
    ));

    fs.remove(&d, &StopToken::new()).await.unwrap();
    assert!(!fs.exists(&d).await.unwrap());
    assert!(
        fs.exists("/srv/fixtures/sub/nested.txt").await.unwrap(),
        "link target was deleted"
    );
    let e = fs
        .remove("/srv/fixtures/hello.txt", &StopToken::new())
        .await
        .unwrap_err();
    assert!(e.to_string().starts_with("Permission denied"), "{e}");
}

fn pseudo_random(n: usize, seed: u32) -> Vec<u8> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 24) as u8
        })
        .collect()
}

fn read(p: &Path) -> Vec<u8> {
    std::fs::read(p).unwrap()
}

#[tokio::test]
async fn upload_and_download_round_trip() {
    if server_missing(MODERN).await {
        return;
    }
    let conn = connect(MODERN).await;
    let fs = conn.browse().await.unwrap();
    let ch = conn.open_xfer_channel().await.unwrap();
    let remote = scratch(&fs).await;

    let local = tempfile::tempdir().unwrap();
    let src = local.path().join("tree");
    std::fs::create_dir_all(src.join("sub/inner")).unwrap();
    let big = pseudo_random(3 * 1024 * 1024 + 17, 7);
    std::fs::write(src.join("big.bin"), &big).unwrap();
    std::fs::write(src.join("sub/inner/small.txt"), b"small").unwrap();
    std::fs::write(src.join("empty"), b"").unwrap();

    let stop = StopToken::new();
    let plan = transfer::plan_upload(&fs, std::slice::from_ref(&src), &remote, &stop)
        .await
        .unwrap();
    assert_eq!(
        (plan.files, plan.conflicts, plan.total_bytes),
        (3, 0, big.len() as u64 + 5)
    );
    assert!(plan.items[0].is_dir && plan.items[0].dst == format!("{remote}/tree"));
    let mut calls = 0;
    let done = run_plan(&ch, Direction::Upload, &plan, &stop, |_| calls += 1)
        .await
        .unwrap();
    assert_eq!(done, plan.total_bytes);
    assert!(calls > 3);
    assert_eq!(
        fs.stat(&format!("{remote}/tree/big.bin"))
            .await
            .unwrap()
            .size,
        big.len() as u64
    );

    // Uploading again: everything conflicts.
    let again = transfer::plan_upload(&fs, std::slice::from_ref(&src), &remote, &stop)
        .await
        .unwrap();
    assert_eq!(again.conflicts, 3);

    let back = local.path().join("back");
    std::fs::create_dir(&back).unwrap();
    let plan = transfer::plan_download(&fs, &[format!("{remote}/tree")], &back, &stop)
        .await
        .unwrap();
    assert_eq!(plan.files, 3);
    run_plan(&ch, Direction::Download, &plan, &stop, |_| {})
        .await
        .unwrap();
    assert_eq!(read(&back.join("tree/big.bin")), big);
    assert_eq!(read(&back.join("tree/sub/inner/small.txt")), b"small");
    assert_eq!(read(&back.join("tree/empty")), b"");

    // Links: to a file → downloaded as the file; to a folder → skipped.
    let plan = transfer::plan_download(
        &fs,
        &[
            "/srv/fixtures/link-to-hello".into(),
            "/srv/fixtures/link-to-sub".into(),
            "/srv/fixtures/broken-link".into(),
        ],
        &back,
        &stop,
    )
    .await
    .unwrap();
    assert_eq!(plan.files, 1);
    assert_eq!(plan.skipped.len(), 2);
    run_plan(&ch, Direction::Download, &plan, &stop, |_| {})
        .await
        .unwrap();
    assert_eq!(read(&back.join("link-to-hello")), b"hello\n");

    // A stopped upload leaves only the partial file, never a short file
    // under the real name.
    let plan = transfer::plan_upload(&fs, &[src.join("big.bin")], &remote, &stop)
        .await
        .unwrap();
    let stop2 = StopToken::new();
    let s2 = stop2.clone();
    let r = run_plan(&ch, Direction::Upload, &plan, &stop2, |done| {
        if done > 512 * 1024 {
            s2.stop();
        }
    })
    .await;
    assert!(matches!(r, Err(Error::Stopped)), "{r:?}");
    assert!(!fs.exists(&format!("{remote}/big.bin")).await.unwrap());
    copy::remove_part(Some(&ch), Direction::Upload, &format!("{remote}/big.bin")).await;
    assert!(
        !fs.exists(&format!("{remote}/big.bin.filepart"))
            .await
            .unwrap()
    );

    // Permission errors are reported in plain language.
    let plan = transfer::plan_upload(&fs, &[src.join("empty")], "/srv/fixtures", &stop)
        .await
        .unwrap();
    let e = run_plan(&ch, Direction::Upload, &plan, &stop, |_| {})
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "Permission denied: /srv/fixtures/empty");

    fs.remove(&remote, &StopToken::new()).await.unwrap();
}

#[tokio::test]
async fn shell_cwd_probe_and_osc7() {
    if server_missing(MODERN).await {
        return;
    }
    let conn = connect(MODERN).await;
    let tag = uuid::Uuid::new_v4().to_string();
    let mut shell = conn
        .open_shell(PtyOptions {
            env: vec![(TAB_ENV.into(), tag.clone())],
            ..Default::default()
        })
        .await
        .unwrap();
    shell
        .write(b"cd /srv/fixtures/sub && printf '\\033]7;file://h/srv/fixtures/sub\\007' && echo RE''ADY\n")
        .await
        .unwrap();
    let mut parser = OscCwdParser::new();
    let mut seen = None;
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !String::from_utf8_lossy(&out).contains("READY\r\n") {
        let ev = tokio::time::timeout_at(deadline, shell.next_event())
            .await
            .expect("shell output");
        if let ShellEvent::Output(d) = ev {
            seen = parser.feed(&d).or(seen);
            out.extend(d);
        }
    }
    assert_eq!(seen.as_deref(), Some("/srv/fixtures/sub"));
    assert_eq!(
        conn.probe_cwd(&tag).await.unwrap().as_deref(),
        Some("/srv/fixtures/sub")
    );
    // Nested shell: the probe follows the innermost one.
    shell.write(b"bash\ncd /tmp && echo I''N2\n").await.unwrap();
    out.clear();
    while !String::from_utf8_lossy(&out).contains("IN2\r\n") {
        if let ShellEvent::Output(d) = tokio::time::timeout_at(deadline, shell.next_event())
            .await
            .unwrap()
        {
            out.extend(d);
        }
    }
    assert_eq!(conn.probe_cwd(&tag).await.unwrap().as_deref(), Some("/tmp"));
    assert_eq!(conn.probe_cwd("no-such-tag").await.unwrap(), None);
}

#[tokio::test]
async fn browse_without_sftp_subsystem() {
    if server_missing(SCP_ONLY).await {
        return;
    }
    let conn = connect(SCP_ONLY).await;
    assert!(matches!(conn.browse().await, Err(Error::NoSftp)));
}
