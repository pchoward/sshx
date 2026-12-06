//! SCP-only endpoints on the same authenticated connection as the shell.

mod protocol;
mod transfer;

use std::io;
use std::sync::Arc;
use std::time::Duration;

use russh::client::{Handle, Msg};
use russh::{Channel, ChannelMsg};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::connection::ClientHandler;
use crate::error::{Error, Result};
use crate::fs::{FileEntry, FileKind, posix};
use crate::remote_fs::{AttrChange, ChangeReport, Recurse, StopToken};

const EXEC_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT: usize = 32 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Scp {
    handle: Arc<Handle<ClientHandler>>,
}

pub(crate) use transfer::copy;

pub(crate) struct Metadata {
    pub entry: FileEntry,
    pub uid: u32,
    pub gid: u32,
}

// Use NUL separators so remote file names can contain whitespace and newlines.
// The GNU and BSD stat formats yield the same scalar fields.
const META: &str = r#"
metadata() {
    p=$1
    follow=${2:-0}
    flag=''
    if [ "$follow" = 1 ]; then flag=-L; fi
    link=''
    dir=0
    if [ "$follow" = 0 ] && [ -L "$p" ]; then
        kind=l
        if [ -d "$p" ]; then dir=1; fi
        link=$(readlink "$p" && printf '.') || return 1
        link=${link%.}
        link=${link%?}
    elif [ -d "$p" ]; then kind=d
    elif [ -f "$p" ]; then kind=f
    elif [ -e "$p" ]; then kind=o
    else return 1
    fi
    info=$(stat $flag -c '%a %s %Y %u %g %U %G' "$p" 2>/dev/null) ||
        info=$(stat $flag -f '%Lp %z %m %u %g %Su %Sg' "$p") || return 1
    printf '%s\000%s\000%s\000%s\000%s\000' "$kind" "$info" "$dir" "$p" "$link"
}
"#;

impl Scp {
    pub(crate) fn new(handle: Arc<Handle<ClientHandler>>) -> Self {
        Self { handle }
    }

    pub(crate) async fn canonicalize(&self, path: &str) -> Result<String> {
        let command = format!("CDPATH= cd -P -- {} && pwd -P", shell_path(path)?);
        let mut output = self.exec("open the folder", path, &command).await?;
        if output.pop() != Some(b'\n') {
            return Err(invalid_output("open the folder", path));
        }
        String::from_utf8(output).map_err(|_| invalid_output("open the folder", path))
    }

    pub(crate) async fn list(&self, path: &str) -> Result<Vec<FileEntry>> {
        // Shell expansion gives each filename its own argument, including
        // hidden files, without parsing a potentially ambiguous ls display.
        let script = format!(
            "{META}\nCDPATH= cd -P -- {} && ls -d . >/dev/null || exit 1\n\
             for p in ./* ./.[!.]* ./..?*; do\n\
               if [ -e \"$p\" ] || [ -L \"$p\" ]; then metadata \"$p\" || exit 1; fi\n\
             done",
            shell_path(path)?
        );
        let output = self.exec("open the folder", path, &script).await?;
        records(&output, path).map(|rows| rows.into_iter().map(|metadata| metadata.entry).collect())
    }

    pub(crate) async fn mkdir(&self, path: &str) -> Result<()> {
        self.path_command("create the folder", "mkdir", path).await
    }

    pub(crate) async fn rmdir(&self, path: &str) -> Result<()> {
        self.path_command("delete", "rmdir", path).await
    }

    pub(crate) async fn remove(&self, path: &str) -> Result<()> {
        self.path_command("delete", "rm -f", path).await
    }

    pub(crate) async fn rename(&self, from: &str, to: &str, replace: bool) -> Result<()> {
        let dest = shell_path(to)?;
        let source = shell_path(from)?;
        let condition = if replace {
            format!("[ ! -d {dest} ] || [ -L {dest} ]")
        } else {
            format!("[ ! -e {dest} ] && [ ! -L {dest} ]")
        };
        let command = format!(
            "{condition} || {{ printf '%s\\n' 'It already exists' >&2; exit 1; }}; \
             mv -fT {source} {dest} 2>/dev/null || {{ {condition} && mv -f {source} {dest}; }}"
        );
        self.exec("rename", to, &command).await.map(|_| ())
    }

    pub(crate) async fn symlink(&self, link: &str, target: &str) -> Result<()> {
        if target.contains('\0') {
            return Err(Error::Other(
                "Remote paths cannot contain NUL characters".into(),
            ));
        }
        let command = format!(
            "ln -s -- {} {}",
            posix::shell_quote(target),
            shell_path(link)?
        );
        self.exec("create the link", link, &command)
            .await
            .map(|_| ())
    }

    pub(crate) async fn chmod(&self, path: &str, mode: u32) -> Result<()> {
        self.path_command(
            "change permissions of",
            &format!("chmod {:04o}", mode & 0o7777),
            path,
        )
        .await
    }

    async fn path_command(&self, op: &'static str, command: &str, path: &str) -> Result<()> {
        self.exec(op, path, &format!("{command} {}", shell_path(path)?))
            .await
            .map(|_| ())
    }

    pub(crate) async fn read_file(&self, path: &str, max: u64) -> Result<Vec<u8>> {
        let mut wire = self.stream("-f", path).await?;
        let map = |error| scp_io("open", path, error);
        let len = wire
            .download_start(posix::file_name(path))
            .await
            .map_err(map)?;
        if len > max || usize::try_from(len).is_err() {
            return Err(Error::too_large(path, max));
        }
        let mut bytes = vec![0; len as usize];
        wire.receive(&mut bytes).await.map_err(map)?;
        wire.download_finish().await.map_err(map)?;
        Ok(bytes)
    }

    pub(crate) async fn write_file(&self, path: &str, bytes: &[u8], private: bool) -> Result<()> {
        if private {
            let file = shell_path(path)?;
            self.exec(
                "create the private file",
                path,
                &format!("umask 077; set -C; : > {file}"),
            )
            .await?;
        }
        let result = self.send_file(path, bytes).await;
        if private && result.is_err() {
            let _ = self.remove(path).await;
        }
        result
    }

    pub(super) async fn send_file(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let mut wire = self.stream("-t", path).await?;
        let map = |error| scp_io("save", path, error);
        wire.upload_start(bytes.len() as u64).await.map_err(map)?;
        wire.send(bytes).await.map_err(map)?;
        wire.upload_finish().await.map_err(map)
    }

    pub(crate) async fn change_attrs(
        &self,
        paths: &[String],
        change: &AttrChange,
        recurse: Recurse,
        stop: &StopToken,
        mut progress: impl FnMut(u64),
    ) -> Result<ChangeReport> {
        let mut pending = paths.to_vec();
        let mut report = ChangeReport::default();
        while let Some(path) = pending.pop() {
            stop.check()?;
            match self.stat(&path, false).await {
                Ok(Some(metadata)) => {
                    let kind = metadata.entry.kind;
                    let wanted = kind != FileKind::Symlink
                        && match recurse {
                            Recurse::FilesOnly => kind != FileKind::Dir,
                            Recurse::DirsOnly => kind == FileKind::Dir,
                            Recurse::None | Recurse::All => true,
                        };
                    if wanted {
                        match self.apply_attrs(metadata, change).await {
                            Ok(()) => report.changed += 1,
                            Err(error) => report.fail(&path, error),
                        }
                    } else {
                        report.skipped += 1;
                    }
                    if recurse != Recurse::None && kind == FileKind::Dir {
                        match self.list(&path).await {
                            Ok(children) => {
                                pending.extend(children.into_iter().map(|entry| entry.path))
                            }
                            Err(error) => report.fail(&path, error),
                        }
                    }
                }
                Ok(None) => report.fail(
                    &path,
                    scp_error("change", &path, "No such file or directory"),
                ),
                Err(error) => report.fail(&path, error),
            }
            progress(report.changed + report.skipped + report.failed);
        }
        Ok(report)
    }

    async fn apply_attrs(&self, metadata: Metadata, change: &AttrChange) -> Result<()> {
        let path = metadata.entry.path;
        let arg = shell_path(&path)?;
        if change.uid.is_some() || change.gid.is_some() {
            let uid = change.uid.unwrap_or(metadata.uid);
            let gid = change.gid.unwrap_or(metadata.gid);
            self.exec(
                "change ownership of",
                &path,
                &format!("chown -h {uid}:{gid} {arg}"),
            )
            .await?;
        }
        if let Some(mode) = change.mode {
            let mode = mode.apply(metadata.entry.permissions.unwrap_or_default());
            self.exec(
                "change permissions of",
                &path,
                &format!("[ ! -L {arg} ] && chmod {mode:04o} {arg}"),
            )
            .await?;
        }
        Ok(())
    }

    pub(crate) async fn stat(&self, path: &str, follow: bool) -> Result<Option<Metadata>> {
        let command = format!(
            "{META}\np={}\n\
             if [ -e \"$p\" ] {}; then metadata \"$p\" {}; fi",
            shell_path(path)?,
            if follow { "" } else { "|| [ -L \"$p\" ]" },
            u8::from(follow),
        );
        let output = self.exec("read", path, &command).await?;
        let mut rows = records(&output, &posix::parent(path))?;
        if let Some(metadata) = rows.first_mut() {
            metadata.entry.path = path.to_owned();
            metadata.entry.name = posix::file_name(path).into();
        }
        Ok(rows.pop())
    }

    async fn stream(
        &self,
        mode: &str,
        path: &str,
    ) -> Result<protocol::Wire<impl AsyncRead + AsyncWrite + Unpin + Send>> {
        if path.contains(['\r', '\n']) {
            return Err(Error::Other(
                "SCP cannot transfer paths containing line breaks".into(),
            ));
        }
        let command = format!("LC_ALL=C scp {mode} -- {}", shell_path(path)?);
        let channel = tokio::time::timeout(EXEC_TIMEOUT, self.open_exec(&command))
            .await
            .map_err(|_| Error::Timeout)??;
        Ok(protocol::Wire::new(channel.into_stream()))
    }

    pub(super) async fn exec(
        &self,
        op: &'static str,
        path: &str,
        command: &str,
    ) -> Result<Vec<u8>> {
        tokio::time::timeout(EXEC_TIMEOUT, async {
            let mut channel = self.open_exec(command).await?;
            let mut data = Vec::new();
            let mut detail = Vec::new();
            let mut status = None;
            while let Some(message) = channel.wait().await {
                match message {
                    ChannelMsg::Data { data: bytes } => {
                        if data.len() + bytes.len() > MAX_OUTPUT {
                            channel.close().await?;
                            return Err(Error::Other(
                                "The server returned too much file information".into(),
                            ));
                        }
                        data.extend_from_slice(&bytes);
                    }
                    ChannelMsg::ExtendedData { data, .. } if detail.len() < 4096 => {
                        detail.extend_from_slice(&data[..data.len().min(4096 - detail.len())]);
                    }
                    ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                    _ => {}
                }
            }
            match status {
                Some(0) => Ok(data),
                Some(_) => Err(scp_error(op, path, String::from_utf8_lossy(&detail).trim())),
                None => Err(scp_error(
                    op,
                    path,
                    "SSH session closed before the operation finished",
                )),
            }
        })
        .await
        .map_err(|_| Error::Timeout)?
    }

    async fn open_exec(&self, command: &str) -> Result<Channel<Msg>> {
        let mut channel = self.handle.channel_open_session().await?;
        channel
            .exec(true, format!("export LC_ALL=C; {command}"))
            .await?;
        // A request acknowledgement precedes stdout; retain remaining packets.
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return Ok(channel),
                Some(
                    ChannelMsg::Failure
                    | ChannelMsg::Close
                    | ChannelMsg::Eof
                    | ChannelMsg::ExitStatus { .. },
                )
                | None => {
                    let _ = channel.close().await;
                    return Err(Error::Other("The server refused SSH file commands".into()));
                }
                _ => {}
            }
        }
    }
}

pub(super) fn shell_path(path: &str) -> Result<String> {
    if path.contains('\0') {
        return Err(Error::Other(
            "Remote paths cannot contain NUL characters".into(),
        ));
    }
    let argument = if path.starts_with('-') {
        format!("./{path}")
    } else {
        path.to_owned()
    };
    Ok(posix::shell_quote(&argument))
}

pub(super) fn scp_io(op: &'static str, path: &str, error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::TimedOut => Error::Timeout,
        io::ErrorKind::UnexpectedEof => {
            scp_error(op, path, "SCP connection closed during transfer")
        }
        _ => scp_error(op, path, &error.to_string()),
    }
}

fn scp_error(op: &'static str, path: &str, detail: &str) -> Error {
    let reason = if detail.to_ascii_lowercase().contains("permission denied") {
        "Permission denied".into()
    } else {
        format!("Could not {op}")
    };
    Error::Fs {
        op,
        path: path.into(),
        reason,
        detail: detail.into(),
    }
}

fn invalid_output(op: &'static str, path: &str) -> Error {
    scp_error(op, path, "The server returned invalid file information")
}

fn records(output: &[u8], parent: &str) -> Result<Vec<Metadata>> {
    let error = || invalid_output("read", parent);
    let mut fields = std::str::from_utf8(output)
        .map_err(|_| error())?
        .split_terminator('\0');
    let mut rows = Vec::new();
    while let Some(kind) = fields.next() {
        let info = fields.next().ok_or_else(error)?;
        let target_is_dir = fields.next().ok_or_else(error)? == "1";
        let name = posix::file_name(fields.next().ok_or_else(error)?);
        let link = fields.next().ok_or_else(error)?;
        let mut stat = info.split_whitespace();
        let mode = u32::from_str_radix(stat.next().ok_or_else(error)?, 8).map_err(|_| error())?;
        let size = stat
            .next()
            .ok_or_else(error)?
            .parse()
            .map_err(|_| error())?;
        let mtime = stat
            .next()
            .ok_or_else(error)?
            .parse()
            .map_err(|_| error())?;
        let uid = stat
            .next()
            .ok_or_else(error)?
            .parse()
            .map_err(|_| error())?;
        let gid = stat
            .next()
            .ok_or_else(error)?
            .parse()
            .map_err(|_| error())?;
        let owner = stat.next().map(str::to_owned);
        let group = stat.next().map(str::to_owned);
        let kind = match kind {
            "f" => FileKind::File,
            "d" => FileKind::Dir,
            "l" => FileKind::Symlink,
            "o" => FileKind::Other,
            _ => return Err(error()),
        };
        rows.push(Metadata {
            uid,
            gid,
            entry: FileEntry {
                name: name.into(),
                path: posix::join(parent, name),
                kind,
                size,
                mtime: Some(mtime),
                permissions: Some(mode & 0o7777),
                owner,
                group,
                link_target: (kind == FileKind::Symlink).then(|| link.into()),
                target_is_dir,
                hidden: name.starts_with('.'),
            },
        });
    }
    Ok(rows)
}
