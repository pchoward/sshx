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
    assert!(matches!(conn.open_sftp_session().await, Err(Error::NoSftp)));
    let fs = conn.browse().await.unwrap();
    assert!(fs.is_scp());
    let fixtures = fs.list(FIX).await.unwrap();
    assert!(fixtures.iter().any(|entry| entry.name == "hello.txt"));
    let scratch = scratch(&fs).await;
    let from = format!("{scratch}/.file with a 'quote'");
    let to = format!("{scratch}/renamed file");
    fs.write_file(&from, b"SCP file contents").await.unwrap();
    assert_eq!(fs.read_file(&from, 32).await.unwrap(), b"SCP file contents");
    assert!(
        fs.list(&scratch)
            .await
            .unwrap()
            .iter()
            .any(|entry| entry.path == from && entry.hidden)
    );
    fs.rename(&from, &to).await.unwrap();
    let link = format!("{scratch}/link");
    fs.symlink(&link, &to).await.unwrap();
    assert_eq!(
        fs.stat(&link).await.unwrap().link_target.as_deref(),
        Some(to.as_str())
    );
    fs.remove(&scratch, &StopToken::new()).await.unwrap();
    assert!(!fs.exists(&scratch).await.unwrap());
}

#[tokio::test]
async fn scp_queue_transport_resumes_upload_and_download() {
    if server_missing(SCP_ONLY).await {
        return;
    }
    let conn = connect(SCP_ONLY).await;
    let fs = conn.browse().await.unwrap();
    let scratch = scratch(&fs).await;
    let channel = conn.open_xfer_channel().await.unwrap();
    let temp = tempfile::tempdir().unwrap();
    let local = temp.path().join("file.txt");
    let downloaded = temp.path().join("downloaded.txt");
    let segment = 8 * 1024 * 1024;
    let mut content = vec![b'a'; segment];
    content.extend_from_slice(b"tail");
    tokio::fs::write(&local, &content).await.unwrap();
    let remote = format!("{scratch}/queue file.txt");
    let options = CopyOptions::default();
    let limiter = RateLimiter::new(0);
    let stopped = StopToken::new();
    let mut upload = FileCopy {
        direction: Direction::Upload,
        src: local.to_string_lossy().into_owned(),
        dst: remote.clone(),
        mtime: None,
        perms: None,
        mode: WriteMode::Fresh,
        known_good: 0,
    };
    let first = copy::copy_file(&channel, &upload, &options, &limiter, &stopped, |done| {
        if done >= segment as u64 {
            stopped.stop();
        }
    })
    .await;
    assert!(matches!(first, Err(Error::Stopped)), "{first:?}");
    assert_eq!(
        channel
            .remote_size(&format!("{remote}.filepart"))
            .await
            .unwrap(),
        Some(segment as u64)
    );
    upload.mode = WriteMode::ContinuePart;
    upload.known_good = segment as u64;
    let copied = copy::copy_file(
        &channel,
        &upload,
        &options,
        &limiter,
        &StopToken::new(),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(copied.resumed_from, segment as u64);

    let part = temp.path().join("downloaded.txt.filepart");
    tokio::fs::write(&part, &content[..100]).await.unwrap();
    let download = FileCopy {
        direction: Direction::Download,
        src: remote,
        dst: downloaded.to_string_lossy().into_owned(),
        mtime: None,
        perms: None,
        mode: WriteMode::ContinuePart,
        known_good: 0,
    };
    let copied = copy::copy_file(
        &channel,
        &download,
        &options,
        &limiter,
        &StopToken::new(),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(copied.resumed_from, 100);
    assert_eq!(tokio::fs::read(downloaded).await.unwrap(), content);
    fs.remove(&scratch, &StopToken::new()).await.unwrap();
}

#[tokio::test]
async fn chmod_chown_recursive() {
    if server_missing(MODERN).await {
        return;
    }
    let c = connect(MODERN).await;
    let fs = c.browse().await.unwrap();
    let d = scratch(&fs).await;
    fs.mkdir(&format!("{d}/sub")).await.unwrap();
    c.exec(&format!(
        "cd {d} && printf a > a.txt && printf b > sub/b.txt && chmod 600 a.txt sub/b.txt && chmod 700 sub && ln -s /etc/passwd link"
    ))
    .await
    .unwrap();
    let stop = StopToken::new();
    let mode = |p: &str| {
        let fs = fs.clone();
        let p = format!("{d}/{p}");
        async move { fs.stat(&p).await.unwrap().permissions.unwrap() }
    };

    // Files only, into folders: group read added, owner execute cleared.
    let ch = AttrChange {
        mode: Some(ModeChange {
            set: 0o040,
            clear: 0o100,
        }),
        uid: None,
        gid: None,
    };
    let r = fs
        .change_attrs(
            std::slice::from_ref(&d),
            &ch,
            Recurse::FilesOnly,
            &stop,
            |_| {},
        )
        .await
        .unwrap();
    assert_eq!((r.changed, r.failed), (2, 0), "{r:?}");
    assert_eq!(mode("a.txt").await, 0o640);
    assert_eq!(mode("sub/b.txt").await, 0o640);
    assert_eq!(mode("sub").await, 0o700, "folder left alone");
    // The symlink was skipped, so /etc/passwd is unchanged.
    assert_eq!(
        fs.stat("/etc/passwd").await.unwrap().permissions.unwrap() & 0o777,
        0o644
    );

    // Group by name (tester is in staff), everything.
    let (_, gid) = c.resolve_ids(None, Some("staff")).await.unwrap();
    assert_eq!(gid, Some(50));
    let r = fs
        .change_attrs(
            std::slice::from_ref(&d),
            &AttrChange {
                mode: None,
                uid: None,
                gid,
            },
            Recurse::All,
            &stop,
            |_| {},
        )
        .await
        .unwrap();
    assert_eq!(r.failed, 0, "{r:?}");
    let listed = fs.list(&format!("{d}/sub")).await.unwrap();
    assert_eq!(listed[0].group.as_deref(), Some("staff"));

    // Owner root: not allowed for a normal user; reported, not fatal.
    let (uid, _) = c.resolve_ids(Some("root"), None).await.unwrap();
    assert_eq!(uid, Some(0));
    let r = fs
        .change_attrs(
            &[format!("{d}/a.txt")],
            &AttrChange {
                mode: None,
                uid,
                gid: None,
            },
            Recurse::None,
            &stop,
            |_| {},
        )
        .await
        .unwrap();
    assert_eq!(r.failed, 1);
    assert!(
        r.errors[0].1.contains("ermission") || r.errors[0].1.contains("refused"),
        "{r:?}"
    );
    assert!(c.resolve_ids(Some("no-such-user-x"), None).await.is_err());

    fs.remove(&d, &stop).await.unwrap();
}

#[tokio::test]
async fn sync_compare_walks_both_sides() {
    use sshx_core::sync::{self, ActionKind, SyncMode, SyncOptions};
    if server_missing(MODERN).await {
        return;
    }
    let c = connect(MODERN).await;
    let fs = c.browse().await.unwrap();
    let d = scratch(&fs).await;
    c.exec(&format!(
        "cd {d} && mkdir -p keep gone && printf same > keep/same.txt && printf old > keep/changed.txt && touch -d '2020-01-01' keep/changed.txt keep/same.txt && printf x > gone/extra.txt && ln -s keep link"
    ))
    .await
    .unwrap();
    let local = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(local.path().join("keep/new")).unwrap();
    std::fs::write(local.path().join("keep/same.txt"), "same").unwrap();
    std::fs::write(local.path().join("keep/changed.txt"), "newer!").unwrap();
    std::fs::write(local.path().join("keep/new/n.txt"), "n").unwrap();
    // Same mtime as the remote copy.
    let t = std::time::UNIX_EPOCH + Duration::from_secs(1_577_836_800);
    std::fs::File::options()
        .write(true)
        .open(local.path().join("keep/same.txt"))
        .unwrap()
        .set_modified(t)
        .unwrap();

    let stop = StopToken::new();
    let (ltree, _) = sync::walk_local(local.path(), &stop).await.unwrap();
    let (rtree, skipped) = sync::walk_remote(&fs, &d, &stop).await.unwrap();
    assert!(skipped.iter().any(|s| s.ends_with("/link")), "{skipped:?}");
    let o = SyncOptions {
        mode: SyncMode::Mirror,
        ..Default::default()
    };
    let r = sync::diff(&ltree, &rtree, &o);
    let got: Vec<(String, ActionKind)> =
        r.actions.iter().map(|a| (a.path.clone(), a.kind)).collect();
    assert_eq!(
        got,
        vec![
            ("gone".into(), ActionKind::Delete),
            ("keep/changed.txt".into(), ActionKind::Update),
            ("keep/new".into(), ActionKind::Create),
            ("keep/new/n.txt".into(), ActionKind::Create),
        ]
    );
    assert_eq!(r.same, 1);
    fs.remove(&d, &stop).await.unwrap();
}

#[tokio::test]
async fn edit_read_and_write_in_place() {
    if server_missing(MODERN).await {
        return;
    }
    let c = connect(MODERN).await;
    let fs = c.browse().await.unwrap();
    let d = scratch(&fs).await;
    let f = format!("{d}/conf.txt");
    // Larger than one request, odd mode: both must survive a save.
    let body: String = (0..5000).map(|i| format!("line {i} é\n")).collect();
    fs.write_file(&f, body.as_bytes()).await.unwrap();
    c.exec(&format!("chmod 640 {f}")).await.unwrap();
    let got = fs.read_file(&f, text::MAX_EDIT_BYTES).await.unwrap();
    assert_eq!(got, body.as_bytes());
    let t = text::decode(&got).unwrap();
    assert_eq!(t.text, body);

    // Shorter content: truncated, mode unchanged.
    fs.write_file(&f, b"short\n").await.unwrap();
    assert_eq!(fs.read_file(&f, 100).await.unwrap(), b"short\n");
    assert_eq!(fs.stat(&f).await.unwrap().permissions, Some(0o640));

    // Size limit, binary refusal, permission denied.
    let e = fs.read_file(&f, 3).await.unwrap_err();
    assert!(e.to_string().contains("larger"), "{e}");
    let e = fs
        .write_file("/etc/sshx-e2e-denied", b"x")
        .await
        .unwrap_err();
    assert!(e.is_permission_denied(), "{e:?}");
    let e = fs.read_file("/etc/shadow", 1_000_000).await.unwrap_err();
    assert!(e.is_permission_denied(), "{e:?}");
    let bin = fs.read_file("/bin/sh", 50_000_000).await.unwrap();
    assert_eq!(text::decode(&bin), Err(text::NotText::Binary));
}

#[tokio::test]
async fn private_staging_file() {
    if server_missing(MODERN).await {
        return;
    }
    let c = connect(MODERN).await;
    let fs = c.browse().await.unwrap();
    let d = scratch(&fs).await;
    let f = format!("{d}/stage");
    fs.create_private(&f, b"secret-ish").await.unwrap();
    assert_eq!(fs.stat(&f).await.unwrap().permissions, Some(0o600));
    // Never reuses an existing name.
    assert!(fs.create_private(&f, b"x").await.is_err());
    assert_eq!(fs.read_file(&f, 100).await.unwrap(), b"secret-ish");
}
