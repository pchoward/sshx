//! Copying one file between the local disk and the server, the way the
//! transfer queue needs it:
//!
//! - **Pipelined:** many SFTP read/write requests are in flight at once
//!   (default 32 KiB × 64, like OpenSSH's `sftp`), which is what makes SFTP
//!   fast on links with latency. `depth: 1` is the compatibility mode for
//!   servers that misbehave with many outstanding requests.
//! - **`.filepart`:** data goes to `<name>.filepart` and is renamed over the
//!   real name only when complete, so an interrupted copy never looks like a
//!   finished file. A later attempt continues from the partial file's size.
//! - **Speed limit:** a shared [`RateLimiter`].
//! - **Preserve:** modification time and, optionally, permissions.

use std::io::SeekFrom;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::stream::{FuturesOrdered, StreamExt};
use russh_sftp::client::RawSftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::error::{Error, Result};
use crate::remote_fs::StopToken;
use crate::scp::{self, Scp};
use crate::transfer::Direction;

pub const PART_SUFFIX: &str = ".filepart";

/// Most bytes that can be in flight (chunk × depth is clamped to this).
/// Writes at explicit offsets can land out of order, so a partial upload may
/// have holes in its last window: a resume starts this far before its end.
pub const RESUME_BACKOFF: u64 = 8 * 1024 * 1024;

/// A remote endpoint for queued file operations.
pub struct XferChannel(Backend);

enum Backend {
    Sftp(SftpXfer),
    Scp(Scp),
}

impl XferChannel {
    pub(crate) async fn new(raw: RawSftpSession) -> Result<Self> {
        Ok(Self(Backend::Sftp(SftpXfer::new(raw).await?)))
    }

    pub(crate) fn new_scp(client: Scp) -> Self {
        Self(Backend::Scp(client))
    }

    pub async fn remote_size(&self, path: &str) -> Result<Option<u64>> {
        Ok(self
            .remote_attrs(path)
            .await?
            .map(|attrs| attrs.size.unwrap_or(0)))
    }

    pub async fn remote_attrs(&self, path: &str) -> Result<Option<FileAttributes>> {
        match &self.0 {
            Backend::Sftp(sftp) => sftp.remote_attrs(path).await,
            Backend::Scp(client) => {
                Ok(client
                    .stat(path, true)
                    .await?
                    .map(|metadata| FileAttributes {
                        size: Some(metadata.entry.size),
                        uid: Some(metadata.uid),
                        gid: Some(metadata.gid),
                        permissions: metadata.entry.permissions,
                        mtime: metadata
                            .entry
                            .mtime
                            .and_then(|time| u32::try_from(time).ok()),
                        ..FileAttributes::empty()
                    }))
            }
        }
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        match &self.0 {
            Backend::Sftp(sftp) => sftp.mkdir(path).await,
            Backend::Scp(client) => client.mkdir(path).await,
        }
    }

    pub async fn remove(&self, path: &str) -> Result<()> {
        match &self.0 {
            Backend::Sftp(sftp) => sftp.remove(path).await,
            Backend::Scp(client) => client.remove(path).await,
        }
    }

    pub async fn close(&self) {
        if let Backend::Sftp(sftp) = &self.0 {
            sftp.close().await;
        }
    }
}

struct SftpXfer {
    pub(crate) raw: RawSftpSession,
    posix_rename: bool,
    /// Largest read/write the server accepts (`limits@openssh.com`);
    /// 32 KiB, the size every server must accept, if it doesn't say.
    max_read: u32,
    max_write: u32,
}

/// What SFTP v3 servers must accept.
pub const SAFE_CHUNK: u32 = 32 * 1024;
/// Upper bound for auto-sized requests (OpenSSH allows 255 KiB).
pub const MAX_CHUNK: u32 = 255 * 1024;

impl SftpXfer {
    pub(crate) async fn new(raw: RawSftpSession) -> Result<Self> {
        let v = raw.init().await?;
        // Requests can wait behind a full pipeline on a slow link: allow more
        // than russh-sftp's 10 s default before calling the server dead.
        raw.set_timeout(60);
        let posix_rename = v.extensions.contains_key("posix-rename@openssh.com");
        let (mut max_read, mut max_write) = (SAFE_CHUNK, SAFE_CHUNK);
        if v.extensions.contains_key("limits@openssh.com")
            && let Ok(l) = raw.limits().await
        {
            let fit = |n: u64| {
                if n == 0 {
                    SAFE_CHUNK
                } else {
                    n.min(MAX_CHUNK as u64) as u32
                }
            };
            max_read = fit(l.max_read_len);
            max_write = fit(l.max_write_len);
        }
        Ok(Self {
            raw,
            posix_rename,
            max_read,
            max_write,
        })
    }

    /// Size of a remote file, `None` if it doesn't exist.
    pub async fn remote_size(&self, path: &str) -> Result<Option<u64>> {
        Ok(self.remote_attrs(path).await?.map(|a| a.size.unwrap_or(0)))
    }

    /// Attributes of a remote path, `None` if it doesn't exist.
    pub async fn remote_attrs(&self, path: &str) -> Result<Option<FileAttributes>> {
        match self.raw.stat(path).await {
            Ok(a) => Ok(Some(a.attrs)),
            Err(SftpError::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
            Err(e) => Err(Error::fs_sftp("read", path, e)),
        }
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.raw
            .mkdir(path, FileAttributes::default())
            .await
            .map(|_| ())
            .map_err(|e| Error::fs_sftp("create the folder", path, e))
    }

    pub async fn remove(&self, path: &str) -> Result<()> {
        self.raw
            .remove(path)
            .await
            .map(|_| ())
            .map_err(|e| Error::fs_sftp("delete", path, e))
    }

    /// Rename, replacing `to` if it exists.
    async fn replace(&self, from: &str, to: &str) -> Result<()> {
        if self.posix_rename {
            return self
                .raw
                .posix_rename(from, to)
                .await
                .map(|_| ())
                .map_err(|e| Error::fs_sftp("rename", from, e));
        }
        // Plain SFTP rename fails if the target exists.
        if self.remote_attrs(to).await?.is_some() {
            self.remove(to).await?;
        }
        self.raw
            .rename(from, to)
            .await
            .map(|_| ())
            .map_err(|e| Error::fs_sftp("rename", from, e))
    }

    pub async fn close(&self) {
        let _ = self.raw.close_session();
    }
}

/// Bytes per second shared by every running copy; 0 = unlimited.
/// Token bucket that starts empty and holds at most one second of tokens;
/// going over borrows from the future and sleeps it off, so large chunks
/// work at low limits too.
#[derive(Debug, Default)]
pub struct RateLimiter {
    rate: AtomicU64,
    state: std::sync::Mutex<Bucket>,
}

#[derive(Debug)]
struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Default for Bucket {
    fn default() -> Self {
        Self {
            tokens: 0.0,
            at: Instant::now(),
        }
    }
}

impl RateLimiter {
    pub fn new(bytes_per_sec: u64) -> Arc<Self> {
        let l = Arc::new(Self::default());
        l.set_rate(bytes_per_sec);
        l
    }

    pub fn set_rate(&self, bytes_per_sec: u64) {
        self.rate.store(bytes_per_sec, Ordering::Relaxed);
    }

    pub fn rate(&self) -> u64 {
        self.rate.load(Ordering::Relaxed)
    }

    /// Take `n` bytes and return how long to wait before sending them.
    pub fn reserve(&self, n: usize) -> Duration {
        let rate = self.rate();
        if rate == 0 {
            return Duration::ZERO;
        }
        let mut b = self.state.lock().unwrap();
        let now = Instant::now();
        let rate = rate as f64;
        b.tokens = (b.tokens + now.duration_since(b.at).as_secs_f64() * rate).min(rate);
        b.at = now;
        b.tokens -= n as f64;
        if b.tokens < 0.0 {
            Duration::from_secs_f64(-b.tokens / rate)
        } else {
            Duration::ZERO
        }
    }

    /// Wait until `n` bytes may be sent.
    pub async fn acquire(&self, n: usize) {
        let wait = self.reserve(n);
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CopyOptions {
    /// Bytes per request; 0 = as large as the server allows (see [`XferChannel`]).
    pub chunk: u32,
    /// Requests in flight; 1 = compatibility mode.
    pub depth: usize,
    pub preserve_mtime: bool,
    pub preserve_perms: bool,
}

impl Default for CopyOptions {
    fn default() -> Self {
        Self {
            chunk: 0,
            depth: 64,
            preserve_mtime: true,
            preserve_perms: false,
        }
    }
}

/// Where the data goes and where it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    /// Start over in `<dst>.filepart`, then rename over `dst`.
    Fresh,
    /// Continue `<dst>.filepart` from its current size (fresh if there is none).
    ContinuePart,
    /// Continue `dst` itself from its size (the "Resume" conflict choice
    /// for a file that was copied partly by another program).
    AppendDst,
}

#[derive(Debug, Clone)]
pub struct FileCopy {
    pub direction: Direction,
    pub src: String,
    pub dst: String,
    /// Source modification time (seconds) and permissions, for preserving.
    pub mtime: Option<i64>,
    pub perms: Option<u32>,
    pub mode: WriteMode,
    /// For `ContinuePart` uploads: bytes known to be on the server from an
    /// earlier attempt's acknowledgements (0 = unknown). Resuming starts
    /// there instead of [`RESUME_BACKOFF`] before the end of the partial file.
    pub known_good: u64,
}

/// Outcome of one copy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Copied {
    /// Bytes already there when this attempt started (resumed).
    pub resumed_from: u64,
    /// Final size of the file.
    pub size: u64,
}

/// Chunk size and depth, with chunk × depth kept within [`RESUME_BACKOFF`].
fn window(opts: &CopyOptions, server_max: u32) -> (usize, usize) {
    let want = if opts.chunk == 0 {
        server_max
    } else {
        opts.chunk.min(server_max)
    };
    let chunk = (want as usize).clamp(1024, MAX_CHUNK as usize);
    let depth = opts
        .depth
        .clamp(1, (RESUME_BACKOFF as usize / chunk).max(1));
    (chunk, depth)
}

fn part_path(dst: &str) -> String {
    format!("{dst}{PART_SUFFIX}")
}

/// Copy one file. `progress` is called with the number of bytes of this
/// file that are done (including resumed bytes) after each chunk.
pub async fn copy_file(
    ch: &XferChannel,
    job: &FileCopy,
    opts: &CopyOptions,
    limiter: &RateLimiter,
    stop: &StopToken,
    progress: impl FnMut(u64),
) -> Result<Copied> {
    match (&ch.0, job.direction) {
        (Backend::Sftp(sftp), Direction::Upload) => {
            upload(sftp, job, opts, limiter, stop, progress).await
        }
        (Backend::Sftp(sftp), Direction::Download) => {
            download(sftp, job, opts, limiter, stop, progress).await
        }
        (Backend::Scp(client), _) => scp::copy(client, job, opts, limiter, stop, progress).await,
    }
}

async fn upload(
    ch: &SftpXfer,
    job: &FileCopy,
    opts: &CopyOptions,
    limiter: &RateLimiter,
    stop: &StopToken,
    mut progress: impl FnMut(u64),
) -> Result<Copied> {
    let src = Path::new(&job.src);
    let target = match job.mode {
        WriteMode::AppendDst => job.dst.clone(),
        _ => part_path(&job.dst),
    };
    let mut local = tokio::fs::File::open(src)
        .await
        .map_err(|e| Error::fs_io("read", src, e))?;
    let size = local
        .metadata()
        .await
        .map_err(|e| Error::fs_io("read", src, e))?
        .len();

    let mut offset = match job.mode {
        WriteMode::Fresh => 0,
        WriteMode::ContinuePart => {
            let part = ch.remote_size(&target).await?.unwrap_or(0);
            if job.known_good > 0 {
                part.min(job.known_good)
            } else {
                part.saturating_sub(RESUME_BACKOFF)
            }
        }
        WriteMode::AppendDst => ch.remote_size(&target).await?.unwrap_or(0),
    };
    if offset > size {
        offset = 0; // the partial file is longer than the source: start over
    }
    let mut flags = OpenFlags::WRITE | OpenFlags::CREATE;
    if offset == 0 {
        flags |= OpenFlags::TRUNCATE;
    }
    let handle = ch
        .raw
        .open(target.as_str(), flags, FileAttributes::default())
        .await
        .map_err(|e| Error::fs_sftp("write", &job.dst, e))?
        .handle;
    local
        .seek(SeekFrom::Start(offset))
        .await
        .map_err(|e| Error::fs_io("read", src, e))?;
    let resumed_from = offset;
    progress(offset);

    let res = async {
        // Acknowledged in order: everything below `acked` is on the server,
        // and at most one window lies between `acked` and `sent`.
        let mut inflight = FuturesOrdered::new();
        let mut acked = offset;
        let mut sent = offset;
        let (chunk, depth) = window(opts, ch.max_write);
        // With a speed limit, the next request may go out at `ready`; acks
        // keep being handled meanwhile.
        let mut ready = tokio::time::Instant::now();
        loop {
            // Keep the pipeline full.
            while inflight.len() < depth && sent < size && tokio::time::Instant::now() >= ready {
                stop.check()?;
                let n = chunk.min((size - sent) as usize);
                let mut buf = vec![0u8; n];
                local
                    .read_exact(&mut buf)
                    .await
                    .map_err(|e| Error::fs_io("read", src, e))?;
                ready = tokio::time::Instant::now() + limiter.reserve(n);
                let at = sent;
                let h = handle.clone();
                inflight.push_back(async move { ch.raw.write(h, at, buf).await.map(|_| n as u64) });
                sent += n as u64;
            }
            let more = inflight.len() < depth && sent < size;
            let r = tokio::select! {
                biased;
                Some(r) = inflight.next(), if !inflight.is_empty() => r,
                _ = tokio::time::sleep_until(ready), if more => continue,
                else => break,
            };
            acked += r.map_err(|e| Error::fs_sftp("write", &job.dst, e))?;
            progress(acked);
            stop.check()?;
        }
        Ok::<_, Error>(())
    }
    .await;
    let _ = ch.raw.close(handle).await;
    res?;

    if opts.preserve_mtime || opts.preserve_perms {
        let mut attrs = FileAttributes::empty();
        if opts.preserve_mtime
            && let Some(m) = job.mtime
        {
            let m = m.clamp(0, u32::MAX as i64) as u32;
            attrs.mtime = Some(m);
            attrs.atime = Some(m);
        }
        if opts.preserve_perms {
            attrs.permissions = job.perms.map(|p| p & 0o7777);
        }
        // Best effort: some servers refuse setstat (e.g. on mounted shares).
        if let Err(e) = ch.raw.setstat(target.as_str(), attrs).await {
            tracing::debug!(error = %e, path = %target, "could not set times/permissions");
        }
    }
    if target != job.dst {
        ch.replace(&target, &job.dst).await?;
    }
    Ok(Copied { resumed_from, size })
}

async fn download(
    ch: &SftpXfer,
    job: &FileCopy,
    opts: &CopyOptions,
    limiter: &RateLimiter,
    stop: &StopToken,
    mut progress: impl FnMut(u64),
) -> Result<Copied> {
    let target = match job.mode {
        WriteMode::AppendDst => job.dst.clone(),
        _ => part_path(&job.dst),
    };
    let target_path = Path::new(&target);
    let attrs = ch.remote_attrs(&job.src).await?.ok_or_else(|| {
        Error::fs_io(
            "read",
            Path::new(&job.src),
            std::io::ErrorKind::NotFound.into(),
        )
    })?;
    let size = attrs.size.unwrap_or(0);

    let mut offset = match job.mode {
        WriteMode::Fresh => 0,
        _ => tokio::fs::metadata(target_path)
            .await
            .map(|m| m.len())
            .unwrap_or(0),
    };
    if offset > size {
        offset = 0;
    }
    let mut local = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(offset == 0)
        .open(target_path)
        .await
        .map_err(|e| Error::fs_io("write", target_path, e))?;
    if offset > 0 {
        // Drop anything past the resume point (a write may have been cut).
        local
            .set_len(offset)
            .await
            .map_err(|e| Error::fs_io("write", target_path, e))?;
        local
            .seek(SeekFrom::Start(offset))
            .await
            .map_err(|e| Error::fs_io("write", target_path, e))?;
    }
    // Fewer, larger writes: each tokio file write is a trip to the blocking pool.
    let mut local = tokio::io::BufWriter::with_capacity(1 << 20, local);
    let handle = ch
        .raw
        .open(job.src.as_str(), OpenFlags::READ, FileAttributes::default())
        .await
        .map_err(|e| Error::fs_sftp("read", &job.src, e))?
        .handle;
    let resumed_from = offset;
    progress(offset);

    let res = async {
        // Reads are issued ahead and written to disk in order.
        let mut inflight = FuturesOrdered::new();
        let mut next = offset; // next offset to request
        let mut done = offset; // bytes written to disk
        let (chunk, depth) = window(opts, ch.max_read);
        let chunk = chunk as u64;
        let mut eof = false;
        let mut ready = tokio::time::Instant::now();
        loop {
            while !eof
                && inflight.len() < depth
                && next < size
                && tokio::time::Instant::now() >= ready
            {
                stop.check()?;
                let len = chunk.min(size - next) as u32;
                ready = tokio::time::Instant::now() + limiter.reserve(len as usize);
                let at = next;
                let h = handle.clone();
                inflight.push_back(async move { (at, len, ch.raw.read(h, at, len).await) });
                next += len as u64;
            }
            let more = !eof && inflight.len() < depth && next < size;
            let (at, len, r) = tokio::select! {
                biased;
                Some(x) = inflight.next(), if !inflight.is_empty() => x,
                _ = tokio::time::sleep_until(ready), if more => continue,
                else => break,
            };
            stop.check()?;
            debug_assert_eq!(at, done);
            let mut data = match r {
                Ok(d) => d.data,
                Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => {
                    // The file got shorter while we copied it.
                    eof = true;
                    Vec::new()
                }
                Err(e) => return Err(Error::fs_sftp("read", &job.src, e)),
            };
            // A server may return less than asked for: fetch the rest of this
            // range before moving on, so the file stays in order.
            while !eof && (data.len() as u32) < len {
                let more_at = at + data.len() as u64;
                match ch
                    .raw
                    .read(handle.clone(), more_at, len - data.len() as u32)
                    .await
                {
                    Ok(d) if d.data.is_empty() => eof = true,
                    Ok(d) => data.extend_from_slice(&d.data),
                    Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => eof = true,
                    Err(e) => return Err(Error::fs_sftp("read", &job.src, e)),
                }
            }
            local
                .write_all(&data)
                .await
                .map_err(|e| Error::fs_io("write", target_path, e))?;
            done += data.len() as u64;
            progress(done);
            if eof {
                // Requests already issued past the end just return EOF.
                break;
            }
        }
        local
            .flush()
            .await
            .map_err(|e| Error::fs_io("write", target_path, e))?;
        Ok::<_, Error>(done)
    }
    .await;
    let _ = ch.raw.close(handle).await;
    let final_size = res?;
    drop(local);

    if opts.preserve_mtime
        && let Some(m) = job.mtime.or(attrs.mtime.map(i64::from))
    {
        let t = UNIX_EPOCH + Duration::from_secs(m.max(0) as u64);
        set_local_mtime(target_path, t);
    }
    #[cfg(unix)]
    if opts.preserve_perms
        && let Some(p) = job.perms.or(attrs.permissions)
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(target_path, std::fs::Permissions::from_mode(p & 0o7777));
    }
    if target != job.dst {
        // Replaces an existing file on Windows too (MoveFileEx REPLACE_EXISTING).
        tokio::fs::rename(target_path, &job.dst)
            .await
            .map_err(|e| Error::fs_io("rename", target_path, e))?;
    }
    Ok(Copied {
        resumed_from,
        size: final_size,
    })
}

pub(crate) fn set_local_mtime(path: &Path, t: SystemTime) {
    let r = std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(t));
    if let Err(e) = r {
        tracing::debug!(error = %e, path = %path.display(), "could not set modification time");
    }
}

/// Remove a leftover partial file (on cancel).
pub async fn remove_part(ch: Option<&XferChannel>, direction: Direction, dst: &str) {
    let part = part_path(dst);
    match direction {
        Direction::Upload => {
            if let Some(ch) = ch {
                let _ = ch.remove(&part).await;
            }
        }
        Direction::Download => {
            let _ = tokio::fs::remove_file(&part).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn limiter_paces_bytes() {
        // The bucket starts empty (no burst at the start): 300 KB at 200 KB/s ≈ 1.5 s.
        let l = RateLimiter::new(200_000);
        let t = Instant::now();
        l.acquire(200_000).await;
        l.acquire(100_000).await;
        let e = t.elapsed();
        assert!(e >= Duration::from_millis(1400), "{e:?}");
        assert!(e < Duration::from_millis(2200), "{e:?}");
    }

    #[tokio::test]
    async fn unlimited_does_not_wait() {
        let l = RateLimiter::new(0);
        let t = Instant::now();
        l.acquire(1 << 30).await;
        assert!(t.elapsed() < Duration::from_millis(50));
    }
}
