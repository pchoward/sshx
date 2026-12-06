//! The shell's working directory, for "open SFTP here" and "follow terminal".
//!
//! 1. Passive: shells that report it with OSC 7 (`file://host/path`),
//!    OSC 633;P;Cwd= (VS Code shell integration) or OSC 1337;CurrentDir=
//!    (iTerm2). [`OscCwdParser`] watches the output stream for those.
//! 2. Probe (Linux servers): the shell channel is tagged with the
//!    environment variable [`TAB_ENV`]; [`probe_command`] finds the
//!    process carrying it and reads `/proc/<pid>/cwd`.

/// Environment variable that tags our shell. `LC_*` because stock
/// Debian/Ubuntu/RHEL sshd configs accept those (`AcceptEnv LANG LC_*`).
pub const TAB_ENV: &str = "LC_SSHX_TAB";

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const MAX_OSC: usize = 4096;

#[derive(Debug, Default)]
enum State {
    #[default]
    Ground,
    Esc,
    /// Inside `ESC ]` … collecting the payload.
    Osc,
    /// Inside OSC, just saw ESC (maybe the `ESC \` terminator).
    OscEsc,
}

/// Incremental parser: feed it every output chunk; sequences may be split
/// across chunks.
#[derive(Debug, Default)]
pub struct OscCwdParser {
    state: State,
    buf: Vec<u8>,
}

impl OscCwdParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the last working directory reported in `data`, if any.
    pub fn feed(&mut self, data: &[u8]) -> Option<String> {
        let mut found = None;
        for &b in data {
            self.state = match self.state {
                State::Ground => {
                    if b == ESC {
                        State::Esc
                    } else {
                        State::Ground
                    }
                }
                State::Esc => {
                    if b == b']' {
                        self.buf.clear();
                        State::Osc
                    } else if b == ESC {
                        State::Esc
                    } else {
                        State::Ground
                    }
                }
                State::Osc => match b {
                    BEL => {
                        found = parse_osc(&self.buf).or(found);
                        State::Ground
                    }
                    ESC => State::OscEsc,
                    _ if self.buf.len() >= MAX_OSC => State::Ground,
                    _ => {
                        self.buf.push(b);
                        State::Osc
                    }
                },
                State::OscEsc => {
                    if b == b'\\' {
                        found = parse_osc(&self.buf).or(found);
                    }
                    if b == b']' {
                        self.buf.clear();
                        State::Osc
                    } else {
                        State::Ground
                    }
                }
            };
        }
        found
    }
}

fn parse_osc(payload: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(payload).ok()?;
    let path = if let Some(rest) = s.strip_prefix("7;") {
        // file://host/path (host may be empty); path is percent-encoded.
        let rest = rest.strip_prefix("file://")?;
        let slash = rest.find('/')?;
        percent_decode(&rest[slash..])?
    } else if let Some(rest) = s.strip_prefix("633;P;Cwd=") {
        unescape_633(rest)
    } else {
        s.strip_prefix("1337;CurrentDir=")?.to_owned()
    };
    (path.starts_with('/') || path.chars().nth(1) == Some(':')).then_some(path)
}

fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// VS Code escapes `\` and characters ≤ 0x20 / `;` as `\xHH`.
fn unescape_633(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.peek() {
                Some('\\') => {
                    it.next();
                    out.push('\\');
                }
                Some('x') => {
                    it.next();
                    let h: String = it.by_ref().take(2).collect();
                    match u8::from_str_radix(&h, 16) {
                        Ok(v) => out.push(v as char),
                        Err(_) => {
                            out.push_str("\\x");
                            out.push_str(&h);
                        }
                    }
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Shell command (run on an exec channel) that prints `pid comm cwd` for
/// every process of this user carrying `TAB_ENV=<tag>`. Linux only (/proc).
pub fn probe_command(tag: &str) -> String {
    // The tag is generated by us (a UUID), but never trust it into a shell.
    let tag: String = tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    format!(
        "for p in /proc/[0-9]*; do \
           grep -qzx '{TAB_ENV}={tag}' \"$p/environ\" 2>/dev/null && \
           printf '%s %s %s\\n' \"${{p#/proc/}}\" \"$(cat \"$p/comm\" 2>/dev/null)\" \"$(readlink \"$p/cwd\" 2>/dev/null)\"; \
         done"
    )
}

const SHELLS: &[&str] = &[
    "bash", "zsh", "sh", "dash", "ksh", "mksh", "fish", "tcsh", "csh", "ash", "busybox",
];

/// Pick the shell's cwd from [`probe_command`] output: the newest (highest
/// pid) shell process, since a nested shell is where the user types.
/// Falls back to the oldest tagged process.
pub fn pick_probe_result(output: &str) -> Option<String> {
    let rows: Vec<(u32, &str, &str)> = output
        .lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, ' ');
            let pid = it.next()?.parse().ok()?;
            let comm = it.next()?;
            let cwd = it.next()?;
            cwd.starts_with('/').then_some((pid, comm, cwd))
        })
        .collect();
    rows.iter()
        .filter(|(_, c, _)| SHELLS.contains(&c.trim_start_matches('-')))
        .max_by_key(|(p, _, _)| *p)
        .or_else(|| rows.iter().min_by_key(|(p, _, _)| *p))
        .map(|(_, _, cwd)| (*cwd).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc7_and_split_chunks() {
        let mut p = OscCwdParser::new();
        assert_eq!(p.feed(b"plain text"), None);
        assert_eq!(
            p.feed(b"\x1b]7;file://host/home/t/my%20dir\x07$ "),
            Some("/home/t/my dir".into())
        );
        // split across chunks, ST terminator
        assert_eq!(p.feed(b"x\x1b]7;file:///tm"), None);
        assert_eq!(p.feed(b"p\x1b\\"), Some("/tmp".into()));
        // last one wins
        assert_eq!(
            p.feed(b"\x1b]7;file:///a\x07\x1b]0;title\x07\x1b]7;file:///b\x07"),
            Some("/b".into())
        );
    }

    #[test]
    fn osc633_and_1337() {
        let mut p = OscCwdParser::new();
        assert_eq!(
            p.feed(b"\x1b]633;P;Cwd=/srv/a\\x3bb\x07"),
            Some("/srv/a;b".into())
        );
        assert_eq!(
            p.feed(b"\x1b]1337;CurrentDir=/var/log\x07"),
            Some("/var/log".into())
        );
        assert_eq!(p.feed(b"\x1b]633;A\x07\x1b]2;not a path\x07"), None);
    }

    #[test]
    fn oversized_osc_is_dropped() {
        let mut p = OscCwdParser::new();
        let mut data = b"\x1b]7;file:///".to_vec();
        data.extend(std::iter::repeat_n(b'a', 10_000));
        data.push(BEL);
        assert_eq!(p.feed(&data), None);
        assert_eq!(p.feed(b"\x1b]7;file:///ok\x07"), Some("/ok".into()));
    }

    #[test]
    fn probe_pick() {
        let out = "1200 bash /home/t\n1300 vim /home/t/src\n1400 bash /tmp/x y\n";
        assert_eq!(pick_probe_result(out), Some("/tmp/x y".into()));
        assert_eq!(pick_probe_result("1300 vim /etc\n"), Some("/etc".into()));
        assert_eq!(pick_probe_result(""), None);
        assert!(probe_command("ab;rm -rf /").contains("LC_SSHX_TAB=abrm-rf"));
    }
}
