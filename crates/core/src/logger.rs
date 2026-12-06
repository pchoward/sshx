//! Session logging to a file, with SecureCRT-style filename tokens and
//! optional per-line timestamps. Logs are the raw terminal stream (escape
//! sequences included), like SecureCRT's raw log.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, Local, Timelike};

/// Expand filename tokens:
/// `%H` host, `%S` session name, `%U` user, `%P` port,
/// `%Y` year, `%M` month, `%D` day, `%h` hour, `%m` minute, `%s` second, `%%` literal %.
/// Characters that are invalid in file names are replaced in substituted values.
pub fn expand_tokens(
    template: &str,
    host: &str,
    session: &str,
    user: &str,
    port: u16,
    now: DateTime<Local>,
) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if r#"<>:"/\|?*"#.contains(c) || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect()
    };
    let mut out = String::new();
    let mut chars = template.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('H') => out.push_str(&clean(host)),
            Some('S') => out.push_str(&clean(session)),
            Some('U') => out.push_str(&clean(user)),
            Some('P') => out.push_str(&port.to_string()),
            Some('Y') => out.push_str(&format!("{:04}", now.year())),
            Some('M') => out.push_str(&format!("{:02}", now.month())),
            Some('D') => out.push_str(&format!("{:02}", now.day())),
            Some('h') => out.push_str(&format!("{:02}", now.hour())),
            Some('m') => out.push_str(&format!("{:02}", now.minute())),
            Some('s') => out.push_str(&format!("{:02}", now.second())),
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

pub struct SessionLogger {
    path: PathBuf,
    out: BufWriter<File>,
    timestamps: bool,
    at_line_start: bool,
}

impl SessionLogger {
    /// Open (append) the log file, creating parent directories.
    pub fn open(path: &Path, timestamps: bool) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self {
            path: path.to_owned(),
            out: BufWriter::new(file),
            timestamps,
            at_line_start: true,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.write_at(data, Local::now())
    }

    pub fn write_at(&mut self, data: &[u8], now: DateTime<Local>) -> std::io::Result<()> {
        if !self.timestamps {
            return self.out.write_all(data);
        }
        let stamp = now.format("[%Y-%m-%d %H:%M:%S] ").to_string();
        for chunk in data.split_inclusive(|&b| b == b'\n') {
            if self.at_line_start {
                self.out.write_all(stamp.as_bytes())?;
            }
            self.out.write_all(chunk)?;
            self.at_line_start = chunk.ends_with(b"\n");
        }
        Ok(())
    }

    pub fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

impl Drop for SessionLogger {
    fn drop(&mut self) {
        let _ = self.out.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 3, 7, 9, 5, 2).unwrap()
    }

    #[test]
    fn tokens() {
        assert_eq!(
            expand_tokens("%H_%Y%M%D_%h%m.log", "web01", "s", "u", 22, t()),
            "web01_20260307_0905.log"
        );
        assert_eq!(
            expand_tokens(
                "logs/%S-%U@%H:%P-%s 100%%.log",
                "h",
                "fw/core",
                "root",
                2222,
                t()
            ),
            "logs/fw_core-root@h:2222-02 100%.log"
        );
        assert_eq!(expand_tokens("a%zb%", "h", "s", "u", 22, t()), "a%zb%");
    }

    #[test]
    fn timestamps_per_line_across_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub/x.log");
        let mut l = SessionLogger::open(&p, true).unwrap();
        l.write_at(b"one\ntw", t()).unwrap();
        l.write_at(b"o\nthree", t()).unwrap();
        drop(l);
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "[2026-03-07 09:05:02] one\n[2026-03-07 09:05:02] two\n[2026-03-07 09:05:02] three"
        );
    }

    #[test]
    fn raw_mode_appends() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.log");
        SessionLogger::open(&p, false)
            .unwrap()
            .write(b"a\x1b[0m\n")
            .unwrap();
        SessionLogger::open(&p, false).unwrap().write(b"b").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"a\x1b[0m\nb");
    }
}
