//! The transfer queue as data: items, states, limits, conflicts and
//! persistence. No I/O apart from loading/saving the queue file; the app
//! runs items with [`crate::copy`] and reports back here.
//!
//! One item per file or folder (like FileZilla), grouped in batches (one
//! batch per drag/F5). A folder item must finish before anything inside it
//! starts. Limits: `max_running` in total and `per_connection` per server.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::transfer::{Direction, Plan};

pub type ItemId = u64;

/// The server an item belongs to. Items run on any live connection to it,
/// so a queue saved before a restart continues once you connect again.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub session_id: Option<uuid::Uuid>,
    pub host: String,
    pub port: u16,
    pub username: String,
}

impl Target {
    pub fn label(&self) -> String {
        if self.port == 22 {
            format!("{}@{}", self.username, self.host)
        } else {
            format!("{}@{}:{}", self.username, self.host, self.port)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemState {
    Queued,
    Running,
    Paused,
    /// The destination exists and nobody said what to do yet.
    Conflict,
    Failed,
    Done,
    Skipped,
}

impl ItemState {
    pub fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Skipped)
    }
}

/// What to do when the destination file exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConflictChoice {
    Overwrite,
    /// Overwrite only if the source is newer; otherwise skip.
    OverwriteIfNewer,
    /// Continue the existing file from its size (skip if it's complete).
    Resume,
    /// Copy under a free name: `name (1).ext`.
    Rename,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemError {
    pub message: String,
    pub detail: String,
}

impl From<&Error> for ItemError {
    fn from(e: &Error) -> Self {
        let detail = match e {
            Error::Fs { op, detail, .. } => format!("{op}: {detail}"),
            other => format!("{other:?}"),
        };
        Self {
            message: e.to_string(),
            detail,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueItem {
    pub id: ItemId,
    pub batch: String,
    pub target: Target,
    pub direction: Direction,
    pub src: String,
    pub dst: String,
    pub is_dir: bool,
    pub size: u64,
    /// Source modification time (seconds since 1970), when known.
    pub mtime: Option<i64>,
    pub perms: Option<u32>,
    pub state: ItemState,
    pub done_bytes: u64,
    pub error: Option<ItemError>,
    pub attempts: u32,
    /// A `.filepart` of ours exists for this item (resume from it).
    pub started: bool,
    /// The answer for this item's conflict, once given.
    pub choice: Option<ConflictChoice>,
    /// The folder item that has to be created first.
    pub parent: Option<ItemId>,
    /// Where it was actually written (differs from `dst` after Rename).
    pub written_to: Option<String>,
    /// The file found at the destination, while in `Conflict`.
    #[serde(default)]
    pub existing: Option<Existing>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QueueSettings {
    pub max_running: usize,
    pub per_connection: usize,
    /// KiB/s for all transfers together; 0 = unlimited.
    pub speed_limit_kib: u64,
    pub preserve_mtime: bool,
    pub preserve_perms: bool,
    /// One request at a time, for servers that choke on pipelining.
    pub compat_mode: bool,
    /// Automatic retries of a failed file (network errors) before it fails.
    pub auto_retries: u32,
}

impl Default for QueueSettings {
    fn default() -> Self {
        Self {
            max_running: 3,
            per_connection: 2,
            speed_limit_kib: 0,
            preserve_mtime: true,
            preserve_perms: false,
            compat_mode: false,
            auto_retries: 2,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Queue {
    pub items: Vec<QueueItem>,
    /// "Apply to all" answers per batch.
    pub batch_choice: HashMap<String, ConflictChoice>,
    pub settings: QueueSettings,
    next_id: ItemId,
}

/// What the runner should do with an item whose turn has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Copy; `append_dst` = continue the existing destination file.
    Copy {
        append_dst: bool,
    },
    /// Copy under a new name (the runner picks one with [`renamed`]).
    CopyRenamed,
    Skip,
    Ask,
}

/// What is known about an existing destination file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Existing {
    pub size: u64,
    pub mtime: Option<i64>,
}

impl Queue {
    // ---- adding

    /// Add a planned transfer as one batch. Returns the new item ids.
    pub fn add_plan(
        &mut self,
        batch: &str,
        target: &Target,
        direction: Direction,
        plan: &Plan,
        choice: Option<ConflictChoice>,
    ) -> Vec<ItemId> {
        if let Some(c) = choice {
            self.batch_choice.insert(batch.to_owned(), c);
        }
        let mut dirs: HashMap<String, ItemId> = HashMap::new();
        let mut ids = Vec::new();
        for p in &plan.items {
            self.next_id += 1;
            let id = self.next_id;
            let parent = parent_of(&p.dst, direction).and_then(|d| dirs.get(&d).copied());
            if p.is_dir {
                dirs.insert(p.dst.clone(), id);
            }
            self.items.push(QueueItem {
                id,
                batch: batch.to_owned(),
                target: target.clone(),
                direction,
                src: p.src.clone(),
                dst: p.dst.clone(),
                is_dir: p.is_dir,
                size: p.size,
                mtime: p.mtime,
                perms: p.perms,
                // An existing folder needs nothing: its contents still go in.
                state: if p.is_dir && p.exists {
                    ItemState::Done
                } else {
                    ItemState::Queued
                },
                done_bytes: 0,
                error: None,
                attempts: 0,
                started: false,
                choice: None,
                parent,
                written_to: None,
                existing: None,
            });
            ids.push(id);
        }
        ids
    }

    pub fn get(&self, id: ItemId) -> Option<&QueueItem> {
        self.items.iter().find(|i| i.id == id)
    }

    fn get_mut(&mut self, id: ItemId) -> Option<&mut QueueItem> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    // ---- scheduling

    pub fn running(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.state == ItemState::Running)
            .count()
    }

    fn running_on(&self, t: &Target) -> usize {
        self.items
            .iter()
            .filter(|i| i.state == ItemState::Running && &i.target == t)
            .count()
    }

    /// The next item to start, if limits allow. `live` says whether a
    /// connection to a target is open right now.
    pub fn next_runnable(&self, live: impl Fn(&Target) -> bool) -> Option<ItemId> {
        if self.running() >= self.settings.max_running.max(1) {
            return None;
        }
        let state: HashMap<ItemId, ItemState> =
            self.items.iter().map(|i| (i.id, i.state)).collect();
        let mut full: HashSet<&Target> = HashSet::new();
        for i in &self.items {
            if i.state != ItemState::Queued || full.contains(&i.target) {
                continue;
            }
            if let Some(p) = i.parent
                && !state.get(&p).is_none_or(|s| s.finished())
            {
                continue;
            }
            if self.running_on(&i.target) >= self.settings.per_connection.max(1) {
                full.insert(&i.target);
                continue;
            }
            if !live(&i.target) {
                full.insert(&i.target);
                continue;
            }
            return Some(i.id);
        }
        None
    }

    pub fn start(&mut self, id: ItemId) {
        if let Some(i) = self.get_mut(id) {
            i.state = ItemState::Running;
            i.attempts += 1;
            i.error = None;
        }
    }

    pub fn progress(&mut self, id: ItemId, done_bytes: u64) {
        if let Some(i) = self.get_mut(id) {
            i.done_bytes = done_bytes;
            if !i.is_dir && done_bytes > 0 {
                i.started = true;
            }
        }
    }

    /// The conflict answer that applies to an item, if any.
    pub fn choice_for(&self, id: ItemId) -> Option<ConflictChoice> {
        let i = self.get(id)?;
        i.choice
            .or_else(|| self.batch_choice.get(&i.batch).copied())
    }

    /// Decide what to do with an item about to run, given its destination.
    pub fn decide(&self, id: ItemId, existing: Option<Existing>) -> Decision {
        let Some(i) = self.get(id) else {
            return Decision::Skip;
        };
        let Some(ex) = existing else {
            return Decision::Copy { append_dst: false };
        };
        match self.choice_for(id) {
            None => Decision::Ask,
            Some(ConflictChoice::Overwrite) => Decision::Copy { append_dst: false },
            Some(ConflictChoice::Skip) => Decision::Skip,
            Some(ConflictChoice::Rename) => Decision::CopyRenamed,
            Some(ConflictChoice::OverwriteIfNewer) => match (i.mtime, ex.mtime) {
                (Some(s), Some(d)) if s <= d => Decision::Skip,
                _ => Decision::Copy { append_dst: false },
            },
            Some(ConflictChoice::Resume) => {
                if ex.size == i.size {
                    Decision::Skip // already complete
                } else if ex.size < i.size {
                    Decision::Copy { append_dst: true }
                } else {
                    Decision::Copy { append_dst: false } // longer than the source: replace
                }
            }
        }
    }

    pub fn finish_done(&mut self, id: ItemId, written_to: Option<String>) {
        if let Some(i) = self.get_mut(id) {
            i.state = ItemState::Done;
            i.done_bytes = i.size.max(i.done_bytes);
            i.started = false;
            i.written_to = written_to;
        }
    }

    pub fn finish_skipped(&mut self, id: ItemId) {
        if let Some(i) = self.get_mut(id) {
            i.state = ItemState::Skipped;
            i.started = false;
        }
    }

    pub fn finish_conflict(&mut self, id: ItemId, existing: Existing) {
        if let Some(i) = self.get_mut(id) {
            i.state = ItemState::Conflict;
            i.existing = Some(existing);
            i.attempts = i.attempts.saturating_sub(1); // asking is not an attempt
        }
    }

    /// Started but could not run (no connection right now): back to waiting.
    pub fn unstart(&mut self, id: ItemId) {
        if let Some(i) = self.get_mut(id)
            && i.state == ItemState::Running
        {
            i.state = ItemState::Queued;
            i.attempts = i.attempts.saturating_sub(1);
        }
    }

    /// A failed attempt. Returns true if it was put back in the queue for an
    /// automatic retry (`retryable` errors only, up to `auto_retries`).
    pub fn finish_failed(&mut self, id: ItemId, err: ItemError, retryable: bool) -> bool {
        let retries = self.settings.auto_retries;
        let Some(i) = self.get_mut(id) else {
            return false;
        };
        let again = retryable && i.attempts <= retries;
        i.state = if again {
            ItemState::Queued
        } else {
            ItemState::Failed
        };
        i.error = Some(err);
        again
    }

    /// The runner stopped because of pause.
    pub fn finish_paused(&mut self, id: ItemId) {
        if let Some(i) = self.get_mut(id) {
            i.state = ItemState::Paused;
        }
    }

    // ---- user actions

    /// Pause items. Returns the running ones, which the caller must stop
    /// (they become Paused when their runner reports back).
    pub fn pause(&mut self, ids: &[ItemId]) -> Vec<ItemId> {
        let mut running = Vec::new();
        for i in self.items.iter_mut().filter(|i| ids.contains(&i.id)) {
            match i.state {
                ItemState::Queued => i.state = ItemState::Paused,
                ItemState::Running => running.push(i.id),
                _ => {}
            }
        }
        running
    }

    /// Resume paused items and retry failed ones.
    pub fn resume(&mut self, ids: &[ItemId]) {
        for i in self.items.iter_mut().filter(|i| ids.contains(&i.id)) {
            if matches!(i.state, ItemState::Paused | ItemState::Failed) {
                i.state = ItemState::Queued;
                i.attempts = 0;
            }
        }
    }

    /// Remove items (and everything inside removed folders). Returns the
    /// removed items so the caller can stop running ones and delete their
    /// partial files.
    pub fn remove(&mut self, ids: &[ItemId]) -> Vec<QueueItem> {
        let mut gone: HashSet<ItemId> = ids.iter().copied().collect();
        // Children of removed folders go too (they could never start).
        loop {
            let more: Vec<ItemId> = self
                .items
                .iter()
                .filter(|i| !gone.contains(&i.id) && i.parent.is_some_and(|p| gone.contains(&p)))
                .filter(|i| !i.state.finished())
                .map(|i| i.id)
                .collect();
            if more.is_empty() {
                break;
            }
            gone.extend(more);
        }
        let (out, keep) = std::mem::take(&mut self.items)
            .into_iter()
            .partition(|i| gone.contains(&i.id));
        self.items = keep;
        self.forget_empty_batches();
        out
    }

    /// Remove all items in the given states (e.g. "Clear successful").
    pub fn clear(&mut self, states: &[ItemState]) -> Vec<QueueItem> {
        let ids: Vec<ItemId> = self
            .items
            .iter()
            .filter(|i| states.contains(&i.state))
            .map(|i| i.id)
            .collect();
        // Finished items have no children waiting on them; remove exactly these.
        let (out, keep) = std::mem::take(&mut self.items)
            .into_iter()
            .partition(|i| ids.contains(&i.id));
        self.items = keep;
        self.forget_empty_batches();
        out
    }

    /// Answer a conflict. With `apply_to_all`, the answer also goes to every
    /// other waiting and future conflict of the same batch.
    pub fn answer_conflict(&mut self, id: ItemId, choice: ConflictChoice, apply_to_all: bool) {
        let Some(batch) = self.get(id).map(|i| i.batch.clone()) else {
            return;
        };
        if apply_to_all {
            self.batch_choice.insert(batch.clone(), choice);
        }
        for i in &mut self.items {
            let hit =
                i.id == id || (apply_to_all && i.batch == batch && i.state == ItemState::Conflict);
            if hit && i.state == ItemState::Conflict {
                i.choice = Some(choice);
                i.state = ItemState::Queued;
                i.existing = None;
            }
        }
    }

    /// The conflict to show next (oldest first).
    pub fn next_conflict(&self) -> Option<&QueueItem> {
        self.items.iter().find(|i| i.state == ItemState::Conflict)
    }

    fn forget_empty_batches(&mut self) {
        let live: HashSet<&String> = self.items.iter().map(|i| &i.batch).collect();
        self.batch_choice.retain(|b, _| live.contains(b));
    }

    // ---- persistence

    /// Load a saved queue. Items that were running go back to the queue
    /// (they resume from their `.filepart`).
    pub fn load(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(Error::fs_io("read", path, e)),
        };
        let mut q: Queue = serde_json::from_str(&text)
            .map_err(|e| Error::Other(format!("The transfer queue file is damaged: {e}")))?;
        for i in &mut q.items {
            if i.state == ItemState::Running {
                i.state = ItemState::Queued;
            }
        }
        q.next_id = q
            .items
            .iter()
            .map(|i| i.id)
            .max()
            .unwrap_or(0)
            .max(q.next_id);
        Ok(q)
    }

    /// Save atomically (write a temp file, then rename).
    pub fn save(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self).map_err(|e| Error::Other(e.to_string()))?;
        std::fs::write(&tmp, text).map_err(|e| Error::fs_io("write", &tmp, e))?;
        std::fs::rename(&tmp, path).map_err(|e| Error::fs_io("write", path, e))
    }
}

/// Parent folder of a destination path, in the destination's syntax.
fn parent_of(dst: &str, direction: Direction) -> Option<String> {
    match direction {
        Direction::Upload => {
            let t = dst.trim_end_matches('/');
            t.rfind('/').map(|i| {
                if i == 0 {
                    "/".to_owned()
                } else {
                    t[..i].to_owned()
                }
            })
        }
        Direction::Download => Path::new(dst).parent().map(|p| p.display().to_string()),
    }
}

/// `dir/name (n).ext` for the Rename choice (`n` from 1); works for `/`
/// and `\\` paths.
pub fn renamed(dst: &str, n: u32) -> String {
    let cut = dst.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let (dir, name) = dst.split_at(cut);
    // Keep ".tar.gz"-style double extensions together.
    let ext_at = name
        .find(".tar.")
        .or_else(|| name.rfind('.').filter(|&i| i > 0));
    match ext_at {
        Some(i) => format!("{dir}{} ({n}){}", &name[..i], &name[i..]),
        None => format!("{dir}{name} ({n})"),
    }
}

/// Network-type errors worth an automatic retry (on the same or a new
/// connection), as opposed to permission or disk-full errors.
pub fn is_retryable(e: &Error) -> bool {
    match e {
        Error::Fs { detail, .. } => {
            let d = detail.to_ascii_lowercase();
            d.contains("timeout")
                || d.contains("session closed")
                || d.contains("connection")
                || d.contains("broken pipe")
        }
        Error::Stopped => false,
        Error::Other(_) => false,
        _ => true, // SSH/channel level errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::PlanItem;

    fn target(h: &str) -> Target {
        Target {
            session_id: None,
            host: h.into(),
            port: 22,
            username: "u".into(),
        }
    }

    fn plan(items: &[(&str, bool, bool)]) -> Plan {
        let mut p = Plan::default();
        for (dst, is_dir, exists) in items {
            p.items.push(PlanItem {
                src: format!("/local{dst}"),
                dst: (*dst).into(),
                size: if *is_dir { 0 } else { 100 },
                is_dir: *is_dir,
                exists: *exists,
                mtime: Some(1000),
                perms: Some(0o644),
            });
        }
        p
    }

    fn states(q: &Queue) -> Vec<ItemState> {
        q.items.iter().map(|i| i.state).collect()
    }

    #[test]
    fn folders_first_and_limits() {
        let mut q = Queue::default();
        let a = target("a");
        q.add_plan(
            "b1",
            &a,
            Direction::Upload,
            &plan(&[
                ("/r/d", true, false),
                ("/r/d/1", false, false),
                ("/r/d/2", false, false),
                ("/r/d/3", false, false),
                ("/r/x", false, false),
            ]),
            None,
        );
        let live = |_: &Target| true;
        // Only the folder and the file outside it can start.
        let d = q.next_runnable(live).unwrap();
        assert_eq!(q.get(d).unwrap().dst, "/r/d");
        q.start(d);
        let x = q.next_runnable(live).unwrap();
        assert_eq!(q.get(x).unwrap().dst, "/r/x");
        q.start(x);
        // per_connection = 2 reached
        assert_eq!(q.next_runnable(live), None);
        q.finish_done(d, None);
        let f1 = q.next_runnable(live).unwrap();
        assert_eq!(q.get(f1).unwrap().dst, "/r/d/1");
        q.start(f1);
        assert_eq!(q.next_runnable(live), None);

        // Another server has its own per-connection budget, within max_running = 3.
        q.add_plan(
            "b2",
            &target("b"),
            Direction::Upload,
            &plan(&[("/y", false, false), ("/z", false, false)]),
            None,
        );
        let y = q.next_runnable(live).unwrap();
        assert_eq!(q.get(y).unwrap().dst, "/y");
        q.start(y);
        assert_eq!(q.running(), 3);
        assert_eq!(q.next_runnable(live), None);
        // Nothing runs on a server without a live connection.
        q.finish_done(y, None);
        assert_eq!(q.next_runnable(|t: &Target| t.host != "b"), None);
    }

    #[test]
    fn existing_folder_is_done_and_its_files_run() {
        let mut q = Queue::default();
        q.add_plan(
            "b",
            &target("a"),
            Direction::Download,
            &plan(&[("/l/d", true, true), ("/l/d/f", false, false)]),
            None,
        );
        assert_eq!(states(&q), vec![ItemState::Done, ItemState::Queued]);
        assert!(q.next_runnable(|_: &Target| true).is_some());
    }

    #[test]
    fn conflicts_and_apply_to_all() {
        let mut q = Queue::default();
        let ids = q.add_plan(
            "b",
            &target("a"),
            Direction::Upload,
            &plan(&[
                ("/f1", false, true),
                ("/f2", false, true),
                ("/f3", false, true),
            ]),
            None,
        );
        let e = Existing {
            size: 50,
            mtime: Some(2000),
        };
        let ex = Some(e);
        assert_eq!(q.decide(ids[0], None), Decision::Copy { append_dst: false });
        assert_eq!(q.decide(ids[0], ex), Decision::Ask);
        q.start(ids[0]);
        q.finish_conflict(ids[0], e);
        q.start(ids[1]);
        q.finish_conflict(ids[1], e);
        assert_eq!(q.get(ids[0]).unwrap().attempts, 0);
        assert_eq!(q.next_conflict().unwrap().id, ids[0]);

        // Answer one only.
        q.answer_conflict(ids[0], ConflictChoice::Skip, false);
        assert_eq!(q.get(ids[0]).unwrap().state, ItemState::Queued);
        assert_eq!(q.get(ids[1]).unwrap().state, ItemState::Conflict);
        assert_eq!(q.decide(ids[0], ex), Decision::Skip);
        assert_eq!(q.decide(ids[2], ex), Decision::Ask);

        // Apply to all: the waiting one and future ones.
        q.answer_conflict(ids[1], ConflictChoice::Resume, true);
        assert_eq!(q.get(ids[1]).unwrap().state, ItemState::Queued);
        assert_eq!(q.decide(ids[1], ex), Decision::Copy { append_dst: true });
        assert_eq!(
            q.decide(
                ids[2],
                Some(Existing {
                    size: 100,
                    mtime: None
                })
            ),
            Decision::Skip
        );
        assert_eq!(
            q.decide(
                ids[2],
                Some(Existing {
                    size: 500,
                    mtime: None
                })
            ),
            Decision::Copy { append_dst: false }
        );
    }

    #[test]
    fn overwrite_if_newer_and_rename() {
        let mut q = Queue::default();
        let ids = q.add_plan(
            "b",
            &target("a"),
            Direction::Upload,
            &plan(&[("/f", false, true)]),
            Some(ConflictChoice::OverwriteIfNewer),
        );
        // source mtime 1000
        assert_eq!(
            q.decide(
                ids[0],
                Some(Existing {
                    size: 1,
                    mtime: Some(999)
                })
            ),
            Decision::Copy { append_dst: false }
        );
        assert_eq!(
            q.decide(
                ids[0],
                Some(Existing {
                    size: 1,
                    mtime: Some(1000)
                })
            ),
            Decision::Skip
        );
        assert_eq!(
            q.decide(
                ids[0],
                Some(Existing {
                    size: 1,
                    mtime: None
                })
            ),
            Decision::Copy { append_dst: false }
        );
        q.batch_choice.insert("b".into(), ConflictChoice::Rename);
        assert_eq!(
            q.decide(
                ids[0],
                Some(Existing {
                    size: 1,
                    mtime: None
                })
            ),
            Decision::CopyRenamed
        );

        assert_eq!(renamed("/srv/a.txt", 1), "/srv/a (1).txt");
        assert_eq!(renamed("/srv/backup.tar.gz", 2), "/srv/backup (2).tar.gz");
        assert_eq!(renamed("/srv/.bashrc", 1), "/srv/.bashrc (1)");
        assert_eq!(renamed("C:\\x\\Makefile", 3), "C:\\x\\Makefile (3)");
    }

    #[test]
    fn pause_resume_retry_remove() {
        let mut q = Queue::default();
        let ids = q.add_plan(
            "b",
            &target("a"),
            Direction::Upload,
            &plan(&[
                ("/d", true, false),
                ("/d/f", false, false),
                ("/g", false, false),
            ]),
            None,
        );
        q.start(ids[2]);
        q.progress(ids[2], 40);
        assert!(q.get(ids[2]).unwrap().started);
        // Pausing a running item asks the caller to stop it.
        assert_eq!(q.pause(&ids), vec![ids[2]]);
        assert_eq!(q.get(ids[0]).unwrap().state, ItemState::Paused);
        q.finish_paused(ids[2]);
        assert_eq!(q.next_runnable(|_: &Target| true), None);
        q.resume(&[ids[2]]);
        assert_eq!(q.next_runnable(|_: &Target| true), Some(ids[2]));

        // Network errors retry automatically, then fail; retry resets.
        q.start(ids[2]);
        let err = ItemError {
            message: "x".into(),
            detail: String::new(),
        };
        assert!(q.finish_failed(ids[2], err.clone(), true));
        q.start(ids[2]);
        assert!(q.finish_failed(ids[2], err.clone(), true));
        q.start(ids[2]);
        assert!(!q.finish_failed(ids[2], err.clone(), true));
        assert_eq!(q.get(ids[2]).unwrap().state, ItemState::Failed);
        q.resume(&[ids[2]]);
        assert_eq!(q.get(ids[2]).unwrap().state, ItemState::Queued);
        assert_eq!(q.get(ids[2]).unwrap().attempts, 0);
        // Permission errors don't retry.
        q.start(ids[2]);
        assert!(!q.finish_failed(ids[2], err, false));

        // Removing a folder removes what's waiting inside it.
        let gone = q.remove(&[ids[0]]);
        assert_eq!(gone.len(), 2);
        assert_eq!(q.items.len(), 1);
    }

    #[test]
    fn persistence_requeues_running_items() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        assert_eq!(Queue::load(&path).unwrap(), Queue::default());
        let mut q = Queue::default();
        q.settings.speed_limit_kib = 512;
        let ids = q.add_plan(
            "b",
            &target("a"),
            Direction::Download,
            &plan(&[("/f", false, false), ("/g", false, false)]),
            Some(ConflictChoice::Skip),
        );
        q.start(ids[0]);
        q.progress(ids[0], 10);
        q.save(&path).unwrap();
        let mut back = Queue::load(&path).unwrap();
        assert_eq!(back.items[0].state, ItemState::Queued);
        assert!(back.items[0].started);
        assert_eq!(back.settings.speed_limit_kib, 512);
        assert_eq!(back.choice_for(ids[1]), Some(ConflictChoice::Skip));
        let new = back.add_plan(
            "c",
            &target("a"),
            Direction::Download,
            &plan(&[("/h", false, false)]),
            None,
        );
        assert!(new[0] > ids[1], "ids must stay unique after loading");
        // Clearing finished items forgets the batch's answer when the batch is gone.
        back.finish_done(ids[0], None);
        back.finish_done(ids[1], None);
        back.clear(&[ItemState::Done]);
        assert!(back.batch_choice.is_empty());
    }
}
