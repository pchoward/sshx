//! Runs the transfer queue (`sshx_core::queue`) on live connections.
//!
//! One scheduler task starts items as limits allow; each item runs in its
//! own task on its own SFTP channel (idle channels are reused per
//! connection). Running items hold a connection [`Lease`], so closing a tab
//! does not cut a transfer. Items wait while no connection to their server
//! is open and continue once one is.
//!
//! The UI gets `queue-changed` (fetch a snapshot) and `queue-progress`
//! (bytes and speed of running items) events, at most ~4 a second.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sshx_core::copy::{self, Copied};
use sshx_core::queue::{
    ConflictChoice, Decision, Existing, ItemError, ItemId, ItemState, Queue, QueueItem,
    QueueSettings, Target, is_retryable, renamed,
};
use sshx_core::transfer::{Direction, Plan};
use sshx_core::{
    Connection, CopyOptions, Error, FileCopy, RateLimiter, StopToken, WriteMode, XferChannel,
};
use tauri::{AppHandle, Emitter};
use tokio::sync::Notify;

use crate::state::{AppState, Lease};

const TICK: Duration = Duration::from_millis(250);
const SAVE_EVERY: Duration = Duration::from_secs(2);
const LOG_LINES: usize = 1000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    /// Unix milliseconds.
    pub time: u64,
    pub error: bool,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub items: Vec<QueueItem>,
    pub settings: QueueSettings,
    pub log: Vec<LogLine>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunProgress {
    pub id: ItemId,
    pub done_bytes: u64,
    /// Bytes per second, smoothed.
    pub bps: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub items: Vec<RunProgress>,
    pub total_bps: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopWhy {
    Pause,
    Cancel,
}

struct Run {
    stop: StopToken,
    why: Option<StopWhy>,
    /// The destination actually written (after Rename), for cleanup.
    dst: Option<String>,
    began: Instant,
    last_bytes: u64,
    last_at: Instant,
    bps: f64,
    fresh: bool,
}

struct Inner {
    q: Queue,
    runs: HashMap<ItemId, Run>,
    log: VecDeque<LogLine>,
    /// Needs saving / a `queue-changed` event.
    dirty: bool,
    changed: bool,
}

struct Pooled {
    conn: Weak<Connection>,
    ch: XferChannel,
}

pub struct QueueManager {
    app: AppHandle,
    state: Arc<AppState>,
    path: PathBuf,
    inner: Mutex<Inner>,
    wake: Notify,
    limiter: Arc<RateLimiter>,
    pool: Mutex<Vec<Pooled>>,
}

enum Outcome {
    Done {
        written_to: Option<String>,
        copied: Copied,
    },
    Skipped(&'static str),
    Conflict(Existing),
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn human(bytes: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < U.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", U[u])
    }
}

impl QueueManager {
    /// Load the saved queue and start the scheduler.
    pub fn start(app: AppHandle, state: Arc<AppState>) -> Arc<Self> {
        let path = state.data_dir.join("queue.json");
        let (q, warn) = match Queue::load(&path) {
            Ok(q) => (q, None),
            Err(e) => {
                // Keep the damaged file for inspection; start empty.
                let _ = std::fs::rename(&path, path.with_extension("json.damaged"));
                (Queue::default(), Some(e.to_string()))
            }
        };
        let limiter = RateLimiter::new(q.settings.speed_limit_kib * 1024);
        let m = Arc::new(Self {
            app,
            state,
            path,
            inner: Mutex::new(Inner {
                q,
                runs: HashMap::new(),
                log: VecDeque::new(),
                dirty: false,
                changed: true,
            }),
            wake: Notify::new(),
            limiter,
            pool: Mutex::new(Vec::new()),
        });
        if let Some(w) = warn {
            m.log(true, w);
        }
        tauri::async_runtime::spawn(m.clone().scheduler());
        m
    }

    /// Look again for work (an item was added, a connection opened...).
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    fn log(&self, error: bool, text: String) {
        if error {
            tracing::warn!("{text}");
        } else {
            tracing::info!("{text}");
        }
        let mut g = self.inner.lock().unwrap();
        g.log.push_back(LogLine {
            time: now_ms(),
            error,
            text,
        });
        while g.log.len() > LOG_LINES {
            g.log.pop_front();
        }
        g.changed = true;
    }

    fn touch(&self, f: impl FnOnce(&mut Queue)) {
        let mut g = self.inner.lock().unwrap();
        f(&mut g.q);
        g.dirty = true;
        g.changed = true;
        drop(g);
        self.wake();
    }

    // ------------------------------------------------------------ commands

    pub fn add(
        &self,
        batch: &str,
        target: &Target,
        direction: Direction,
        plan: &Plan,
        choice: Option<ConflictChoice>,
    ) -> usize {
        let mut n = 0;
        self.touch(|q| n = q.add_plan(batch, target, direction, plan, choice).len());
        let verb = match direction {
            Direction::Upload => "upload",
            Direction::Download => "download",
        };
        self.log(
            false,
            format!(
                "Queued {verb} of {} files ({}) with {}",
                plan.files,
                human(plan.total_bytes),
                target.label()
            ),
        );
        n
    }

    pub fn snapshot(&self) -> Snapshot {
        let g = self.inner.lock().unwrap();
        Snapshot {
            items: g.q.items.clone(),
            settings: g.q.settings.clone(),
            log: g.log.iter().cloned().collect(),
        }
    }

    pub fn pause(&self, ids: &[ItemId]) {
        let mut g = self.inner.lock().unwrap();
        for id in g.q.pause(ids) {
            if let Some(r) = g.runs.get_mut(&id) {
                r.why = Some(StopWhy::Pause);
                r.stop.stop();
            }
        }
        g.dirty = true;
        g.changed = true;
    }

    pub fn resume(&self, ids: &[ItemId]) {
        self.touch(|q| q.resume(ids));
    }

    /// Remove items; running ones stop. Partial files are deleted.
    pub fn cancel(self: &Arc<Self>, ids: &[ItemId]) {
        let mut g = self.inner.lock().unwrap();
        let gone = g.q.remove(ids);
        let mut idle = Vec::new();
        for it in gone {
            match g.runs.get_mut(&it.id) {
                // The runner deletes its own partial file once it stops.
                Some(r) => {
                    r.why = Some(StopWhy::Cancel);
                    r.stop.stop();
                }
                None if it.started => idle.push(it),
                None => {}
            }
        }
        g.dirty = true;
        g.changed = true;
        drop(g);
        if !idle.is_empty() {
            let me = self.clone();
            tauri::async_runtime::spawn(async move { me.remove_parts(idle).await });
        }
        self.wake();
    }

    pub fn clear(&self, states: &[ItemState]) {
        self.touch(|q| {
            q.clear(states);
        });
    }

    pub fn answer_conflict(&self, id: ItemId, choice: ConflictChoice, apply_to_all: bool) {
        self.touch(|q| q.answer_conflict(id, choice, apply_to_all));
    }

    pub fn set_settings(&self, s: QueueSettings) {
        self.limiter.set_rate(s.speed_limit_kib * 1024);
        self.touch(|q| q.settings = s);
    }

    /// Delete `.filepart` files of removed items that were not running.
    async fn remove_parts(&self, items: Vec<QueueItem>) {
        for it in items {
            match it.direction {
                Direction::Download => copy::remove_part(None, it.direction, &it.dst).await,
                Direction::Upload => {
                    let Some(lease) = Lease::for_target(&self.state, &it.target) else {
                        continue; // not connected: the part stays (harmless)
                    };
                    if let Ok(ch) = self.channel(&lease).await {
                        let dst = it.written_to.as_deref().unwrap_or(&it.dst);
                        copy::remove_part(Some(&ch), it.direction, dst).await;
                        self.give_back(&lease, ch);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ scheduling

    async fn scheduler(self: Arc<Self>) {
        let mut last_save = Instant::now();
        let mut last_changed = Instant::now() - TICK;
        loop {
            tokio::select! {
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep(TICK) => {}
            }
            self.start_runnable();

            // Progress, change notices, saving.
            let (progress, changed, save) = {
                let mut g = self.inner.lock().unwrap();
                let now = Instant::now();
                let mut items = Vec::new();
                let mut total = 0.0;
                let Inner { q, runs, .. } = &mut *g;
                for (id, r) in runs.iter_mut() {
                    let done = q.get(*id).map_or(0, |i| i.done_bytes);
                    let dt = now.duration_since(r.last_at).as_secs_f64();
                    if dt >= 0.2 {
                        let inst = done.saturating_sub(r.last_bytes) as f64 / dt;
                        r.bps = if r.fresh {
                            inst
                        } else {
                            0.7 * r.bps + 0.3 * inst
                        };
                        r.fresh = false;
                        r.last_bytes = done;
                        r.last_at = now;
                    }
                    total += r.bps;
                    items.push(RunProgress {
                        id: *id,
                        done_bytes: done,
                        bps: r.bps as u64,
                    });
                }
                if !runs.is_empty() {
                    g.dirty = true; // keep done_bytes/started reasonably fresh on disk
                }
                let changed = g.changed && last_changed.elapsed() >= Duration::from_millis(200);
                if changed {
                    g.changed = false;
                }
                let save = (g.dirty && last_save.elapsed() >= SAVE_EVERY).then(|| {
                    g.dirty = false;
                    g.q.clone()
                });
                let p = (!items.is_empty()).then_some(Progress {
                    items,
                    total_bps: total as u64,
                });
                (p, changed, save)
            };
            if let Some(p) = progress {
                let _ = self.app.emit("queue-progress", p);
            }
            if changed {
                last_changed = Instant::now();
                let _ = self.app.emit("queue-changed", ());
            }
            if let Some(q) = save {
                last_save = Instant::now();
                let path = self.path.clone();
                let r = tokio::task::spawn_blocking(move || q.save(&path)).await;
                if let Ok(Err(e)) = r {
                    tracing::warn!(error = %e, "could not save the transfer queue");
                }
            }
            self.prune_pool();
        }
    }

    fn start_runnable(self: &Arc<Self>) {
        loop {
            let mut g = self.inner.lock().unwrap();
            let st = &self.state;
            let Some(id) = g.q.next_runnable(|t| st.conn_for_target(t).is_some()) else {
                return;
            };
            let target = g.q.get(id).map(|i| i.target.clone()).unwrap();
            let Some(lease) = Lease::for_target(st, &target) else {
                return; // closed in between; next tick
            };
            g.q.start(id);
            let now = Instant::now();
            let done = g.q.get(id).map_or(0, |i| i.done_bytes);
            g.runs.insert(
                id,
                Run {
                    stop: StopToken::new(),
                    why: None,
                    dst: None,
                    began: now,
                    last_bytes: done,
                    last_at: now,
                    bps: 0.0,
                    fresh: true,
                },
            );
            g.dirty = true;
            g.changed = true;
            drop(g);
            tauri::async_runtime::spawn(self.clone().run_item(id, lease));
        }
    }

    /// A channel for this connection: an idle one, or a new one.
    async fn channel(&self, lease: &Lease) -> sshx_core::Result<XferChannel> {
        let reuse = {
            let mut pool = self.pool.lock().unwrap();
            pool.iter()
                .position(|p| {
                    p.conn
                        .upgrade()
                        .is_some_and(|c| Arc::ptr_eq(&c, &lease.conn))
                })
                .map(|i| pool.swap_remove(i).ch)
        };
        match reuse {
            Some(ch) => Ok(ch),
            None => lease.conn.open_xfer_channel().await,
        }
    }

    fn give_back(&self, lease: &Lease, ch: XferChannel) {
        self.pool.lock().unwrap().push(Pooled {
            conn: Arc::downgrade(&lease.conn),
            ch,
        });
    }

    /// Close idle channels of closed connections, and all of them once the
    /// queue has nothing left to run.
    fn prune_pool(&self) {
        let idle = {
            let g = self.inner.lock().unwrap();
            g.runs.is_empty() && !g.q.items.iter().any(|i| i.state == ItemState::Queued)
        };
        let drop_these: Vec<Pooled> = {
            let mut pool = self.pool.lock().unwrap();
            let (dead, keep) = std::mem::take(&mut *pool)
                .into_iter()
                .partition(|p| idle || p.conn.upgrade().is_none_or(|c| c.is_closed()));
            *pool = keep;
            dead
        };
        if !drop_these.is_empty() {
            tauri::async_runtime::spawn(async move {
                for p in drop_these {
                    p.ch.close().await;
                }
            });
        }
    }

    // ------------------------------------------------------------ running

    async fn run_item(self: Arc<Self>, id: ItemId, lease: Lease) {
        let Some(item) = self.inner.lock().unwrap().q.get(id).cloned() else {
            return;
        };
        let stop = self
            .inner
            .lock()
            .unwrap()
            .runs
            .get(&id)
            .map(|r| r.stop.clone());
        let Some(stop) = stop else { return };

        let ch = match self.channel(&lease).await {
            Ok(ch) => Some(ch),
            Err(e) => {
                self.failed(&item, &e);
                None
            }
        };
        let Some(ch) = ch else {
            self.inner.lock().unwrap().runs.remove(&id);
            self.wake();
            return;
        };
        let res = self.execute(&ch, &item, &stop).await;
        let run = self.inner.lock().unwrap().runs.remove(&id);
        let mut healthy = true;
        match res {
            Ok(Outcome::Done { written_to, copied }) => {
                let secs = run
                    .as_ref()
                    .map_or(0.0, |r| r.began.elapsed().as_secs_f64());
                if !item.is_dir {
                    let mut text = format!(
                        "{} {} ({}",
                        if item.direction == Direction::Upload {
                            "Uploaded"
                        } else {
                            "Downloaded"
                        },
                        written_to.as_deref().unwrap_or(&item.dst),
                        human(copied.size)
                    );
                    if copied.resumed_from > 0 {
                        text += &format!(", resumed at {}", human(copied.resumed_from));
                    }
                    if secs >= 0.5 {
                        let rate = copied.size.saturating_sub(copied.resumed_from) as f64 / secs;
                        text += &format!(", {}/s", human(rate as u64));
                    }
                    text.push(')');
                    self.log(false, text);
                }
                self.touch(|q| q.finish_done(id, written_to));
            }
            Ok(Outcome::Skipped(why)) => {
                self.log(false, format!("Skipped {} ({why})", item.dst));
                self.touch(|q| q.finish_skipped(id));
            }
            Ok(Outcome::Conflict(ex)) => self.touch(|q| q.finish_conflict(id, ex)),
            Err(Error::Stopped) => {
                healthy = false;
                match run.as_ref().and_then(|r| r.why) {
                    Some(StopWhy::Cancel) => {
                        let dst = run
                            .as_ref()
                            .and_then(|r| r.dst.clone())
                            .unwrap_or(item.dst.clone());
                        copy::remove_part(Some(&ch), item.direction, &dst).await;
                        self.log(false, format!("Cancelled {}", item.dst));
                        self.touch(|_| {});
                    }
                    _ => {
                        self.log(false, format!("Paused {}", item.dst));
                        self.touch(|q| q.finish_paused(id));
                    }
                }
            }
            Err(e) => {
                healthy = !is_retryable(&e);
                self.failed(&item, &e);
            }
        }
        if healthy && !lease.conn.is_closed() {
            self.give_back(&lease, ch);
        } else {
            tauri::async_runtime::spawn(async move { ch.close().await });
        }
        drop(lease);
        self.wake();
    }

    fn failed(&self, item: &QueueItem, e: &Error) {
        let retry_ok = is_retryable(e);
        let mut again = false;
        self.touch(|q| again = q.finish_failed(item.id, ItemError::from(e), retry_ok));
        self.log(
            true,
            format!(
                "{} {}: {e}{}",
                if item.is_dir {
                    "Could not create"
                } else {
                    "Could not copy"
                },
                item.src,
                if again { " (will retry)" } else { "" }
            ),
        );
    }

    async fn existing(
        ch: &XferChannel,
        direction: Direction,
        path: &str,
    ) -> sshx_core::Result<Option<Existing>> {
        Ok(match direction {
            Direction::Upload => ch.remote_attrs(path).await?.map(|a| Existing {
                size: a.size.unwrap_or(0),
                mtime: a.mtime.map(i64::from),
            }),
            Direction::Download => match tokio::fs::metadata(path).await {
                Ok(m) => Some(Existing {
                    size: m.len(),
                    mtime: m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64),
                }),
                Err(_) => None,
            },
        })
    }

    async fn execute(
        &self,
        ch: &XferChannel,
        item: &QueueItem,
        stop: &StopToken,
    ) -> sshx_core::Result<Outcome> {
        let id = item.id;
        if item.is_dir {
            match item.direction {
                Direction::Upload => {
                    if ch.remote_attrs(&item.dst).await?.is_none() {
                        ch.mkdir(&item.dst).await?;
                    }
                }
                Direction::Download => tokio::fs::create_dir_all(&item.dst).await.map_err(|e| {
                    Error::fs_io_pub("create the folder", std::path::Path::new(&item.dst), e)
                })?,
            }
            return Ok(Outcome::Done {
                written_to: None,
                copied: Copied::default(),
            });
        }

        let existing = Self::existing(ch, item.direction, &item.dst).await?;
        let decision = self.inner.lock().unwrap().q.decide(id, existing);
        let resume_part = if item.started {
            WriteMode::ContinuePart
        } else {
            WriteMode::Fresh
        };
        let (dst, mode, renamed_to) = match decision {
            Decision::Ask => {
                return Ok(Outcome::Conflict(existing.unwrap_or(Existing {
                    size: 0,
                    mtime: None,
                })));
            }
            Decision::Skip => {
                let why = match self.inner.lock().unwrap().q.choice_for(id) {
                    Some(ConflictChoice::Resume) => "already complete",
                    Some(ConflictChoice::OverwriteIfNewer) => "not newer",
                    _ => "exists",
                };
                return Ok(Outcome::Skipped(why));
            }
            Decision::Copy { append_dst: true } => (item.dst.clone(), WriteMode::AppendDst, None),
            Decision::Copy { append_dst: false } => (item.dst.clone(), resume_part, None),
            Decision::CopyRenamed => {
                let mut n = 1;
                let free = loop {
                    let cand = renamed(&item.dst, n);
                    if Self::existing(ch, item.direction, &cand).await?.is_none() {
                        break cand;
                    }
                    n += 1;
                    if n > 999 {
                        return Err(Error::Other(format!("No free name for {}", item.dst)));
                    }
                };
                (free.clone(), resume_part, Some(free))
            }
        };
        if let Some(r) = self.inner.lock().unwrap().runs.get_mut(&id) {
            r.dst = Some(dst.clone());
        }
        let opts = {
            let g = self.inner.lock().unwrap();
            let s = &g.q.settings;
            CopyOptions {
                chunk: 0,
                depth: if s.compat_mode { 1 } else { 64 },
                preserve_mtime: s.preserve_mtime,
                preserve_perms: s.preserve_perms,
            }
        };
        let job = FileCopy {
            direction: item.direction,
            src: item.src.clone(),
            dst,
            mtime: item.mtime,
            perms: item.perms,
            mode,
            // Everything below the progress we saw acknowledged is there.
            known_good: if mode == WriteMode::ContinuePart {
                item.done_bytes
            } else {
                0
            },
        };
        let copied = copy::copy_file(ch, &job, &opts, &self.limiter, stop, |done| {
            self.inner.lock().unwrap().q.progress(id, done);
        })
        .await?;
        Ok(Outcome::Done {
            written_to: renamed_to,
            copied,
        })
    }
}

// ---------------------------------------------------------------- commands

type Qs<'a> = tauri::State<'a, Arc<QueueManager>>;

/// Put a planned transfer (from `transfer_plan`) in the queue. `choice`
/// answers conflicts for the whole batch in advance; `None` asks per file.
#[tauri::command]
pub fn queue_add(
    state: tauri::State<'_, Arc<AppState>>,
    qm: Qs<'_>,
    plan_id: String,
    choice: Option<ConflictChoice>,
) -> Result<usize, crate::files::CmdError> {
    let planned = state
        .plans
        .lock()
        .unwrap()
        .remove(&plan_id)
        .ok_or_else(|| "This transfer is no longer available".to_string())?;
    let target = state
        .conns
        .lock()
        .unwrap()
        .get(&planned.conn_id)
        .map(|e| Target {
            session_id: e.info.session_id,
            host: e.info.host.clone(),
            port: e.info.port,
            username: e.info.username.clone(),
        })
        .ok_or_else(|| "The connection is closed".to_string())?;
    Ok(qm.add(&plan_id, &target, planned.direction, &planned.plan, choice))
}

#[tauri::command]
pub fn queue_snapshot(qm: Qs<'_>) -> Snapshot {
    qm.snapshot()
}

#[tauri::command]
pub fn queue_pause(qm: Qs<'_>, ids: Vec<ItemId>) {
    qm.pause(&ids);
}

/// Resume paused items and retry failed ones.
#[tauri::command]
pub fn queue_resume(qm: Qs<'_>, ids: Vec<ItemId>) {
    qm.resume(&ids);
}

#[tauri::command]
pub fn queue_cancel(qm: Qs<'_>, ids: Vec<ItemId>) {
    qm.inner().cancel(&ids);
}

#[tauri::command]
pub fn queue_clear(qm: Qs<'_>, states: Vec<ItemState>) {
    qm.clear(&states);
}

#[tauri::command]
pub fn queue_answer(qm: Qs<'_>, id: ItemId, choice: ConflictChoice, apply_to_all: bool) {
    qm.answer_conflict(id, choice, apply_to_all);
}

#[tauri::command]
pub fn queue_settings(qm: Qs<'_>, settings: QueueSettings) {
    qm.set_settings(settings);
}
