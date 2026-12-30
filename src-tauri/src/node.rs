//! karlsend sidecar process manager: start, stop, auto-restart, resync and log capture.
//!
//! Start, stop, restart and resync hold one operation lock from beginning to end, so two of them never
//! mix (two starts at once would leave a second node behind). Every started process has a number: an
//! exit which is reported late never touches the state of a newer process.

use crate::child::{ChildEvent, NodeChild};
use crate::parse::{self, SyncLine, Upnp};
use serde::Serialize;
use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Runtime};
use tauri_plugin_shell::ShellExt;
use tokio::sync::{Mutex, Notify};

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const LOG_CAPACITY: usize = 5_000;
#[cfg(not(test))]
const GRACEFUL_TIMEOUT: Duration = Duration::from_secs(20);
#[cfg(test)]
const GRACEFUL_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a killed process may take to disappear.
const KILL_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// A run at least this long counts as stable and clears the crash streak.
const STABLE_RUN: Duration = Duration::from_secs(600);
/// An exit within this time after the start is likely to repeat (bad setting, port in use, ...).
const QUICK_EXIT: Duration = Duration::from_secs(60);
const MAX_QUICK_EXITS: u32 = 5;
/// The error of the last run stays visible until the new one has been up this long.
const ERROR_VISIBLE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum NodeState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Crashed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    /// Current step in words, e.g. "Downloading blocks".
    pub step: String,
    /// Progress of this step, if known.
    pub percent: Option<u8>,
    /// Estimated rest of this step.
    pub eta_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeStatus {
    pub state: NodeState,
    pub pid: Option<u32>,
    pub uptime_secs: Option<u64>,
    /// Consecutive unexpected exits; reset after the node has run stably for `STABLE_RUN`.
    pub restarts: u32,
    pub last_exit_code: Option<i32>,
    /// Unix time (seconds) of the last unexpected exit, if any since the app started.
    pub last_crash_unix: Option<u64>,
    /// Why the node does not run or stopped, for the UI.
    pub last_error: Option<String>,
    /// Seconds until the next automatic start after an unexpected exit.
    pub retry_in_secs: Option<u64>,
    pub data_dir: String,
    /// wRPC address the running node was started with; the settings may have changed since.
    pub rpc_borsh: Option<String>,
    pub sync: Option<SyncStatus>,
    /// Result of the UPnP port mapping, `upnp_ok` is unknown while the node still tries.
    pub upnp_ok: Option<bool>,
    pub upnp_message: Option<String>,
}

/// Everything needed to start karlsend.
#[derive(Debug, Clone, Default)]
pub struct StartConfig {
    pub data_dir: PathBuf,
    pub args: Vec<String>,
    pub auto_restart: bool,
    pub rpc_borsh: String,
}

struct SyncState {
    step: String,
    percent: Option<u8>,
    /// Start of the step and its percentage then, for the time estimate.
    since: Instant,
    from_percent: u8,
}

impl SyncState {
    fn status(&self) -> SyncStatus {
        let eta_secs = self.percent.and_then(|p| {
            let done = p.saturating_sub(self.from_percent) as f64;
            // The first percents say little about the speed
            (done >= 3.0).then(|| (self.since.elapsed().as_secs_f64() / done * (100 - p) as f64) as u64)
        });
        SyncStatus { step: self.step.clone(), percent: self.percent, eta_secs }
    }
}

struct Inner {
    child: Option<NodeChild>,
    /// Number of the current process, see the module description.
    generation: u64,
    state: NodeState,
    started_at: Option<Instant>,
    restarts: u32,
    quick_exits: u32,
    last_exit_code: Option<i32>,
    last_crash_unix: Option<u64>,
    last_error: Option<String>,
    /// Last error karlsend printed in this run.
    error_line: Option<String>,
    /// Set from karlsend's output when its database is locked by another process.
    data_dir_locked: bool,
    /// Set when Desktop ends the process, so the exit is not treated as a crash.
    stopping: bool,
    /// Time of the next automatic start; cleared to cancel it.
    retry_at: Option<Instant>,
    config: StartConfig,
    sync: Option<SyncState>,
    upnp: Option<Upnp>,
}

#[derive(Clone)]
pub struct NodeManager {
    inner: Arc<Mutex<Inner>>,
    /// Held by start, stop, restart and resync. Lock order: `op` before `inner`.
    op: Arc<Mutex<()>>,
    logs: Arc<std::sync::Mutex<VecDeque<String>>>,
    exited: Arc<Notify>,
}

impl NodeManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                child: None,
                generation: 0,
                state: NodeState::Stopped,
                started_at: None,
                restarts: 0,
                quick_exits: 0,
                last_exit_code: None,
                last_crash_unix: None,
                last_error: None,
                error_line: None,
                data_dir_locked: false,
                stopping: false,
                retry_at: None,
                config: StartConfig::default(),
                sync: None,
                upnp: None,
            })),
            op: Arc::new(Mutex::new(())),
            logs: Arc::new(std::sync::Mutex::new(VecDeque::with_capacity(LOG_CAPACITY))),
            exited: Arc::new(Notify::new()),
        }
    }

    pub async fn status(&self) -> NodeStatus {
        let mut g = self.inner.lock().await;
        if g.state == NodeState::Running {
            let up = g.started_at.map_or(Duration::ZERO, |t| t.elapsed());
            // A node that has stayed up for STABLE_RUN is healthy again: clear the crash streak
            // so the UI stops flagging it and the next crash starts from the shortest backoff.
            if up >= STABLE_RUN {
                g.restarts = 0;
            }
            if up >= ERROR_VISIBLE {
                g.last_error = None;
            }
        }
        NodeStatus {
            state: g.state,
            pid: g.child.as_ref().map(|c| c.pid()),
            uptime_secs: g.started_at.map(|t| t.elapsed().as_secs()),
            restarts: g.restarts,
            last_exit_code: g.last_exit_code,
            last_crash_unix: g.last_crash_unix,
            last_error: g.last_error.clone(),
            retry_in_secs: g.retry_at.map(|t| t.saturating_duration_since(Instant::now()).as_secs()),
            data_dir: g.config.data_dir.display().to_string(),
            rpc_borsh: g.child.is_some().then(|| g.config.rpc_borsh.clone()),
            sync: g.sync.as_ref().map(SyncState::status),
            upnp_ok: g.upnp.as_ref().map(|u| matches!(u, Upnp::Mapped(_))),
            upnp_message: g.upnp.as_ref().map(|u| match u {
                Upnp::Mapped(m) | Upnp::Failed(m) => m.clone(),
            }),
        }
    }

    pub fn logs(&self) -> Vec<String> {
        self.logs.lock().unwrap().iter().cloned().collect()
    }

    pub fn push_log<R: Runtime>(&self, app: &AppHandle<R>, line: String) {
        {
            let mut logs = self.logs.lock().unwrap();
            if logs.len() == LOG_CAPACITY {
                logs.pop_front();
            }
            logs.push_back(line.clone());
        }
        let _ = app.emit("node-log", line);
    }

    async fn emit_status<R: Runtime>(&self, app: &AppHandle<R>) {
        let _ = app.emit("node-status", self.status().await);
    }

    /// Shows an error which keeps the node from running, in the status and in the log.
    async fn fail<R: Runtime>(&self, app: &AppHandle<R>, error: &str) {
        {
            let mut g = self.inner.lock().await;
            g.last_error = Some(error.to_string());
            if g.child.is_none() {
                g.state = NodeState::Stopped;
            }
        }
        self.push_log(app, format!("DESKTOP: {error}"));
        self.emit_status(app).await;
    }

    /// Start karlsend; does nothing if it runs. `config` may block (it looks up host names).
    pub async fn start<R, F>(&self, app: &AppHandle<R>, config: F) -> anyhow::Result<()>
    where
        R: Runtime,
        F: FnOnce() -> anyhow::Result<StartConfig> + Send + 'static,
    {
        let _op = self.op.lock().await;
        self.start_locked(app, config).await
    }

    /// Stop karlsend, or cancel its automatic start. Returns once the process is gone.
    pub async fn stop<R: Runtime>(&self, app: &AppHandle<R>) -> anyhow::Result<()> {
        let _op = self.op.lock().await;
        self.stop_locked(app).await
    }

    pub async fn restart<R, F>(&self, app: &AppHandle<R>, config: F) -> anyhow::Result<()>
    where
        R: Runtime,
        F: FnOnce() -> anyhow::Result<StartConfig> + Send + 'static,
    {
        let _op = self.op.lock().await;
        self.stop_locked(app).await?;
        self.start_locked(app, config).await
    }

    /// Stop the node, delete its chain data and start a fresh sync. Returns false if there was
    /// nothing to delete. `data_dir` is the folder the user has confirmed.
    pub async fn delete_and_resync<R, F>(&self, app: &AppHandle<R>, data_dir: PathBuf, config: F) -> anyhow::Result<bool>
    where
        R: Runtime,
        F: FnOnce() -> anyhow::Result<StartConfig> + Send + 'static,
    {
        let _op = self.op.lock().await;
        self.stop_locked(app).await?;
        self.push_log(app, format!("DESKTOP: deleting {}", crate::chain::chain_dir(&data_dir).display()));
        let moved = {
            let dir = data_dir.clone();
            tokio::task::spawn_blocking(move || crate::chain::set_aside(&dir)).await?
        };
        let moved = match moved {
            Ok(m) => m.is_some(),
            Err(e) => {
                self.fail(app, &format!("The chain data was not deleted. {e:#}")).await;
                return Err(e);
            }
        };
        self.remove_leftovers(app, data_dir);
        self.start_locked(app, config).await?;
        Ok(moved)
    }

    /// Deletes set aside chain data in the background, it can be many gigabytes.
    pub fn remove_leftovers<R: Runtime>(&self, app: &AppHandle<R>, data_dir: PathBuf) {
        let (this, app) = (self.clone(), app.clone());
        std::thread::spawn(move || {
            for e in crate::chain::remove_leftovers(&data_dir) {
                this.push_log(&app, format!("DESKTOP: {e}"));
            }
        });
    }

    async fn start_locked<R, F>(&self, app: &AppHandle<R>, config: F) -> anyhow::Result<()>
    where
        R: Runtime,
        F: FnOnce() -> anyhow::Result<StartConfig> + Send + 'static,
    {
        {
            let mut g = self.inner.lock().await;
            if g.child.is_some() {
                return Ok(());
            }
            g.state = NodeState::Starting;
            g.last_error = None;
            g.retry_at = None;
            g.quick_exits = 0;
        }
        self.emit_status(app).await;
        let prepared = tokio::task::spawn_blocking(move || {
            let c = config()?;
            std::fs::create_dir_all(&c.data_dir)
                .map_err(|e| anyhow::anyhow!("The data folder {} cannot be used: {e}", c.data_dir.display()))?;
            Ok::<_, anyhow::Error>(c)
        })
        .await?;
        match prepared {
            Ok(c) => self.inner.lock().await.config = c,
            Err(e) => {
                self.fail(app, &format!("{e:#}")).await;
                return Err(e);
            }
        }
        self.spawn(app).await
    }

    /// Boxed explicitly: spawn -> on_exit -> spawn is recursive, and an explicit
    /// `Send` bound lets the restart task be spawned on the runtime.
    fn spawn<'a, R: Runtime>(&'a self, app: &'a AppHandle<R>) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(self.spawn_inner(app))
    }

    /// Runs the process with the stored configuration. The caller holds `op`.
    async fn spawn_inner<R: Runtime>(&self, app: &AppHandle<R>) -> anyhow::Result<()> {
        let args = {
            let mut g = self.inner.lock().await;
            g.state = NodeState::Starting;
            g.retry_at = None;
            g.error_line = None;
            g.data_dir_locked = false;
            g.stopping = false;
            g.sync = None;
            g.upnp = None;
            g.config.args.clone()
        };
        self.emit_status(app).await;
        self.push_log(app, format!("DESKTOP: starting karlsend {}", args.join(" ")));

        // The shell plugin resolves the sidecar path; crate::child spawns it so Linux can
        // tie karlsend's lifetime to Desktop's (PR_SET_PDEATHSIG).
        let spawned = app
            .shell()
            .sidecar("karlsend")
            .map_err(anyhow::Error::from)
            .and_then(|c| Ok(crate::child::spawn(c.args(&args).into())?));
        let (mut rx, child) = match spawned {
            Ok(v) => v,
            Err(e) => {
                self.fail(app, &format!("karlsend cannot be started: {e:#}")).await;
                return Err(e);
            }
        };
        if let Err(e) = crate::job::bind_to_desktop_lifetime(child.pid()) {
            // Not fatal: the node runs, it just may outlive a killed Desktop.
            self.push_log(app, format!("DESKTOP: warning: {e}"));
        }
        let generation = {
            let mut g = self.inner.lock().await;
            g.generation += 1;
            g.child = Some(child);
            g.state = NodeState::Running;
            g.started_at = Some(Instant::now());
            g.generation
        };
        self.emit_status(app).await;

        let this = self.clone();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            while let Some(event) = rx.recv().await {
                match event {
                    ChildEvent::Stdout(b) => this.on_output(&app, generation, &mut out, &b).await,
                    ChildEvent::Stderr(b) => this.on_output(&app, generation, &mut err, &b).await,
                    ChildEvent::Error(e) => this.push_log(&app, format!("DESKTOP: node error: {e}")),
                    ChildEvent::Terminated(code) => {
                        // A last line without a line end
                        this.on_output(&app, generation, &mut out, b"\n").await;
                        this.on_output(&app, generation, &mut err, b"\n").await;
                        this.on_exit(&app, generation, code).await;
                        break;
                    }
                }
            }
        });
        Ok(())
    }

    /// Splits the output into lines. Bytes are collected until the line is complete, so a character
    /// cut in two by the pipe is not damaged.
    async fn on_output<R: Runtime>(&self, app: &AppHandle<R>, generation: u64, buf: &mut Vec<u8>, bytes: &[u8]) {
        buf.extend_from_slice(bytes);
        while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line).trim_end().to_string();
            if !line.is_empty() {
                self.read_line(generation, &line).await;
                self.push_log(app, line);
            }
        }
    }

    async fn read_line(&self, generation: u64, line: &str) {
        let sync = parse::sync_line(line);
        let upnp = parse::upnp_line(line);
        let is_error = parse::is_error_line(line);
        let locked = parse::is_db_lock_error(line);
        if sync.is_none() && upnp.is_none() && !is_error && !locked {
            return;
        }
        let mut g = self.inner.lock().await;
        if g.generation != generation {
            return;
        }
        g.data_dir_locked |= locked;
        if is_error {
            g.error_line = Some(parse::shorten(line.split_once("[ERROR] ").map_or(line, |(_, m)| m), 300));
        }
        if upnp.is_some() {
            g.upnp = upnp;
        }
        match sync {
            Some(SyncLine::Finished) => g.sync = None,
            Some(SyncLine::Working(step)) => {
                if g.sync.as_ref().is_none_or(|s| s.step != step) {
                    g.sync = Some(SyncState { step: step.into(), percent: None, since: Instant::now(), from_percent: 0 });
                }
            }
            Some(SyncLine::Progress(p)) => {
                let step = format!("Downloading {}", p.step);
                match g.sync.as_mut().filter(|s| s.step == step && s.percent.is_some_and(|old| old <= p.percent)) {
                    Some(s) => s.percent = Some(p.percent),
                    None => {
                        g.sync =
                            Some(SyncState { step, percent: Some(p.percent), since: Instant::now(), from_percent: p.percent })
                    }
                }
            }
            None => {}
        }
    }

    async fn on_exit<R: Runtime>(&self, app: &AppHandle<R>, generation: u64, code: Option<i32>) {
        self.push_log(app, format!("DESKTOP: karlsend exited (code {})", code.map_or("none".into(), |c| c.to_string())));
        let retry = {
            let mut g = self.inner.lock().await;
            if g.generation != generation {
                return;
            }
            let ran = g.started_at.map_or(Duration::ZERO, |t| t.elapsed());
            g.child = None;
            g.started_at = None;
            g.sync = None;
            g.upnp = None;
            g.last_exit_code = code;
            if g.stopping {
                g.state = NodeState::Stopped;
                None
            } else if g.data_dir_locked {
                // Restarting cannot help while another karlsend holds the database.
                g.state = NodeState::Crashed;
                g.last_error = Some(format!(
                    "The data folder {} is in use by another karlsend. Close the other node, then press Start.",
                    g.config.data_dir.display()
                ));
                None
            } else {
                // A crash after a long stable run is a fresh incident, not part of a crash loop.
                if ran >= STABLE_RUN {
                    g.restarts = 0;
                }
                g.quick_exits = if ran < QUICK_EXIT { g.quick_exits + 1 } else { 0 };
                g.restarts += 1;
                g.state = NodeState::Crashed;
                g.last_crash_unix =
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs());
                let reason = parse::explain_exit_code(code)
                    .map(str::to_string)
                    .or_else(|| g.error_line.clone())
                    .unwrap_or_else(|| "See the KARLSEND tab for its last messages.".into());
                let give_up = g.quick_exits >= MAX_QUICK_EXITS;
                g.last_error = Some(if give_up {
                    format!("The node stopped {} times right after the start and is not started again. {reason}", g.quick_exits)
                } else {
                    format!("The node stopped unexpectedly. {reason}")
                });
                let backoff = Duration::from_secs(2u64.saturating_pow(g.restarts.min(6))).min(MAX_BACKOFF);
                (g.config.auto_restart && !give_up).then(|| {
                    g.retry_at = Some(Instant::now() + backoff);
                    backoff
                })
            }
        };
        self.exited.notify_waiters();
        if let Some(e) = self.inner.lock().await.last_error.clone() {
            self.push_log(app, format!("DESKTOP: {e}"));
        }
        self.emit_status(app).await;

        if let Some(backoff) = retry {
            self.push_log(app, format!("DESKTOP: restarting in {}s", backoff.as_secs()));
            let (this, app) = (self.clone(), app.clone());
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(backoff).await;
                let _op = this.op.lock().await;
                // Skip if the user stopped or started the node in the meantime.
                let wanted = {
                    let g = this.inner.lock().await;
                    g.generation == generation && g.child.is_none() && g.retry_at.is_some()
                };
                if wanted {
                    let _ = this.spawn(&app).await; // a failure is shown by spawn
                }
            });
        }
    }

    /// The caller holds `op`.
    async fn stop_locked<R: Runtime>(&self, app: &AppHandle<R>) -> anyhow::Result<()> {
        let child = {
            let mut g = self.inner.lock().await;
            g.retry_at = None;
            match g.child.clone() {
                Some(c) => {
                    g.stopping = true;
                    g.state = NodeState::Stopping;
                    Some(c)
                }
                None => {
                    g.state = NodeState::Stopped;
                    g.last_error = None;
                    None
                }
            }
        };
        self.emit_status(app).await;
        let Some(child) = child else { return Ok(()) };
        self.push_log(app, "DESKTOP: stopping karlsend".into());

        // Windows has no SIGTERM equivalent for console-less children, `terminate` is a kill there;
        // karlsend replays the RocksDB log on startup, so that is recoverable.
        let _ = child.terminate();
        if self.wait_exit(GRACEFUL_TIMEOUT).await {
            return Ok(());
        }
        self.push_log(app, "DESKTOP: graceful stop timed out, killing".into());
        let _ = child.kill();
        if self.wait_exit(KILL_TIMEOUT).await {
            return Ok(());
        }
        let error = format!("karlsend (process {}) does not end. End it by hand or restart the computer.", child.pid());
        self.fail(app, &error).await;
        anyhow::bail!(error)
    }

    /// Waits until the current process has ended, false on a timeout.
    async fn wait_exit(&self, timeout: Duration) -> bool {
        tokio::time::timeout(timeout, async {
            loop {
                let exited = self.exited.notified();
                tokio::pin!(exited);
                exited.as_mut().enable();
                if self.inner.lock().await.child.is_none() {
                    return;
                }
                exited.await;
            }
        })
        .await
        .is_ok()
    }
}
