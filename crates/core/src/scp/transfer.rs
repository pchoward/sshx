//! Queue transfers on SCP-only hosts. Uploads commit acknowledged segments;
//! downloads retain a sequential local prefix and read past it on resume.

use std::io;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use super::{Scp, scp_io, shell_path};
use crate::copy::{
    Copied, CopyOptions, FileCopy, PART_SUFFIX, RESUME_BACKOFF, RateLimiter, WriteMode,
    set_local_mtime,
};
use crate::error::{Error, Result};
use crate::fs::{FileKind, posix};
use crate::remote_fs::StopToken;
use crate::transfer::Direction;

const MAX_SEGMENT: u64 = 8 * 1024 * 1024;
const IO_CHUNK: usize = 64 * 1024;

pub(crate) async fn copy(
    scp: &Scp,
    job: &FileCopy,
    options: &CopyOptions,
    limiter: &RateLimiter,
    stop: &StopToken,
    progress: impl FnMut(u64),
) -> Result<Copied> {
    let target = match job.mode {
        WriteMode::AppendDst => job.dst.clone(),
        _ => format!("{}{}", job.dst, PART_SUFFIX),
    };
    match job.direction {
        Direction::Upload => upload(scp, job, &target, options, limiter, stop, progress).await,
        Direction::Download => download(scp, job, &target, options, limiter, stop, progress).await,
    }
}

async fn upload(
    scp: &Scp,
    job: &FileCopy,
    target: &str,
    options: &CopyOptions,
    limiter: &RateLimiter,
    stop: &StopToken,
    mut progress: impl FnMut(u64),
) -> Result<Copied> {
    let source = Path::new(&job.src);
    let local_error = |error| Error::fs_io("read", source, error);
    let mut local = tokio::fs::File::open(source).await.map_err(local_error)?;
    let size = local.metadata().await.map_err(local_error)?.len();
    let remote = scp.stat(target, false).await?;
    if remote
        .as_ref()
        .is_some_and(|metadata| metadata.entry.kind != FileKind::File)
    {
        return Err(Error::Other(
            "The SCP upload target is not a regular file".into(),
        ));
    }
    let existing = remote.as_ref().map_or(0, |metadata| metadata.entry.size);
    let offset = match job.mode {
        WriteMode::Fresh => 0,
        WriteMode::ContinuePart if job.known_good > 0 => existing.min(job.known_good),
        WriteMode::ContinuePart => existing.saturating_sub(RESUME_BACKOFF),
        WriteMode::AppendDst => existing,
    };
    let resumed_from = if offset > size { 0 } else { offset };
    local
        .seek(io::SeekFrom::Start(resumed_from))
        .await
        .map_err(local_error)?;
    let target_arg = shell_path(target)?;
    if existing != resumed_from && (resumed_from > 0 || job.mode == WriteMode::AppendDst) {
        scp.exec(
            "prepare the partial file",
            target,
            &format!(
                "[ -f {target_arg} ] && [ ! -L {target_arg} ] && \
             dd if=/dev/null of={target_arg} bs=1 seek={resumed_from} 2>/dev/null"
            ),
        )
        .await?;
    }
    progress(resumed_from);

    let staging_template = shell_path(&posix::join(&posix::parent(target), ".sshx-scp-XXXXXXXX"))?;
    let staging = scp
        .exec(
            "create a transfer staging folder",
            target,
            &format!("mktemp -d {staging_template}"),
        )
        .await?;
    let staging = String::from_utf8(staging)
        .ok()
        .and_then(|s| s.strip_suffix('\n').map(str::to_owned))
        .filter(|path| {
            posix::file_name(path).starts_with(".sshx-scp-")
                && posix::parent(path) == posix::parent(target)
        })
        .ok_or_else(|| Error::Other("The server returned an invalid staging folder".into()))?;
    let stage = posix::join(&staging, "payload");
    let result = async {
        let mut done = resumed_from;
        let mut buffer = vec![0; IO_CHUNK];
        // Keep progress and pause responsive when the speed limit is low.
        let rate = limiter.rate();
        let segment_size = if rate == 0 {
            MAX_SEGMENT
        } else {
            rate.clamp(IO_CHUNK as u64, MAX_SEGMENT)
        };
        loop {
            stop.check()?;
            let length = (size - done).min(segment_size);
            let mut wire = scp.stream("-t", &stage).await?;
            let wire_error = |error| scp_io("upload", target, error);
            wire.upload_start(length).await.map_err(wire_error)?;
            let mut sent = 0;
            while sent < length {
                stop.check()?;
                let count = (length - sent).min(buffer.len() as u64) as usize;
                local
                    .read_exact(&mut buffer[..count])
                    .await
                    .map_err(local_error)?;
                limiter.acquire(count).await;
                stop.check()?;
                wire.send(&buffer[..count]).await.map_err(wire_error)?;
                sent += count as u64;
            }
            wire.upload_finish().await.map_err(wire_error)?;
            drop(wire);
            if done == 0 && job.mode != WriteMode::AppendDst {
                scp.rename(&stage, target, true).await?;
            } else {
                let stage_arg = shell_path(&stage)?;
                let command = format!(
                    "[ ! -L {target_arg} ] && {{ [ ! -e {target_arg} ] || \
                     {{ [ -f {target_arg} ] && [ \"$(wc -c < {target_arg})\" -eq {done} ]; }}; }} \
                     && cat {stage_arg} >> {target_arg}"
                );
                scp.exec("commit the SCP segment", target, &command).await?;
            }
            done += length;
            progress(done);
            if done == size {
                break;
            }
        }
        if options.preserve_perms
            && let Some(mode) = job.perms
        {
            let _ = scp.chmod(target, mode).await;
        }
        if options.preserve_mtime
            && let Some(time) = job.mtime
        {
            let _ = scp
                .exec(
                    "set modification time",
                    target,
                    &format!("touch -m -d '@{}' {target_arg}", time.max(0)),
                )
                .await;
        }
        if target != job.dst {
            scp.rename(target, &job.dst, true).await?;
        }
        Ok(Copied { resumed_from, size })
    }
    .await;
    let _ = scp.remove(&stage).await;
    let _ = scp.rmdir(&staging).await;
    result
}

async fn download(
    scp: &Scp,
    job: &FileCopy,
    target: &str,
    options: &CopyOptions,
    limiter: &RateLimiter,
    stop: &StopToken,
    mut progress: impl FnMut(u64),
) -> Result<Copied> {
    let metadata = scp
        .stat(&job.src, true)
        .await?
        .ok_or_else(|| Error::fs_io("read", Path::new(&job.src), io::ErrorKind::NotFound.into()))?;
    if metadata.entry.kind != FileKind::File {
        return Err(Error::Other(
            "The SCP download source is not a regular file".into(),
        ));
    }
    let remote_error = |error| scp_io("download", &job.src, error);
    let mut wire = scp.stream("-f", &job.src).await?;
    let size = wire
        .download_start(posix::file_name(&job.src))
        .await
        .map_err(remote_error)?;
    let path = Path::new(target);
    let local_error = |error| Error::fs_io("write", path, error);
    let existing = if job.mode == WriteMode::Fresh {
        0
    } else {
        match tokio::fs::metadata(path).await {
            Ok(meta) => meta.len(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(local_error(error)),
        }
    };
    let resumed_from = if existing > size { 0 } else { existing };
    let mut local = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(resumed_from == 0)
        .open(path)
        .await
        .map_err(local_error)?;
    local
        .seek(io::SeekFrom::Start(resumed_from))
        .await
        .map_err(local_error)?;
    progress(resumed_from);
    let mut buffer = vec![0; IO_CHUNK];
    let mut received = 0;
    while received < size {
        stop.check()?;
        let boundary = if received < resumed_from {
            resumed_from
        } else {
            size
        };
        let count = (boundary - received).min(buffer.len() as u64) as usize;
        limiter.acquire(count).await;
        stop.check()?;
        wire.receive(&mut buffer[..count])
            .await
            .map_err(remote_error)?;
        received += count as u64;
        if received > resumed_from {
            local
                .write_all(&buffer[..count])
                .await
                .map_err(local_error)?;
            progress(received);
        }
    }
    wire.download_finish().await.map_err(remote_error)?;
    local.flush().await.map_err(local_error)?;
    drop(local);
    if options.preserve_mtime
        && let Some(time) = job.mtime.or(metadata.entry.mtime)
    {
        set_local_mtime(path, UNIX_EPOCH + Duration::from_secs(time.max(0) as u64));
    }
    #[cfg(unix)]
    if options.preserve_perms
        && let Some(mode) = job.perms.or(metadata.entry.permissions)
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o7777));
    }
    if target != job.dst {
        tokio::fs::rename(path, &job.dst)
            .await
            .map_err(local_error)?;
    }
    Ok(Copied { resumed_from, size })
}
