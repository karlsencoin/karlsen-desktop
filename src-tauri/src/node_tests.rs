//! Lifecycle tests with a stand-in for karlsend.

use crate::node::{NodeManager, NodeState, StartConfig};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::Duration;
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};

const STUB: &str = r#"#!/bin/sh
# Stand-in karlsend: records its pid, takes a pretend database lock, sleeps.
for a in "$@"; do
  case "$a" in
    --appdir=*) DIR="${a#--appdir=}" ;;
    --ignore-term) trap '' TERM ;;
    --fail) echo "2026-01-01 00:00:00.000+00:00 [ERROR] the port is in use"; echo "$$" >> "$DIR/pids"; exit 1 ;;
  esac
done
echo "$$" >> "$DIR/pids"
if [ -f "$DIR/LOCKPID" ] && kill -0 "$(cat "$DIR/LOCKPID")" 2>/dev/null; then
  echo "IO error: While lock file: $DIR/karlsen-mainnet/datadir/meta/LOCK: Resource temporarily unavailable"
  exit 1
fi
echo $$ > "$DIR/LOCKPID"
mkdir -p "$DIR/karlsen-mainnet/datadir"
echo "x [INFO ] IBD: Processed 10 blocks (10%) last block timestamp: y"
echo "x [INFO ] IBD: Processed 50 blocks (50%) last block timestamp: y"
echo "x [WARN ] [UPnP] Error adding port mapping: no gateway"
exec sleep 600
"#;

fn app() -> tauri::App<MockRuntime> {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        use std::os::unix::fs::PermissionsExt;
        let exe = std::env::current_exe().unwrap();
        // The shell plugin looks next to the executable, for tests one folder above "deps"
        for dir in [exe.parent().unwrap(), exe.parent().unwrap().parent().unwrap()] {
            let stub = dir.join("karlsend");
            let _ = std::fs::remove_file(&stub);
            std::fs::write(&stub, STUB).unwrap();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    });
    mock_builder().plugin(tauri_plugin_shell::init()).build(mock_context(noop_assets())).unwrap()
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kd-node-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn config(dir: &Path, extra: &[&str], auto_restart: bool) -> impl FnOnce() -> anyhow::Result<StartConfig> + Send + 'static {
    let mut args = vec![format!("--appdir={}", dir.display())];
    args.extend(extra.iter().map(|s| s.to_string()));
    let c = StartConfig { data_dir: dir.to_path_buf(), args, auto_restart, rpc_borsh: "127.0.0.1:43110".into() };
    move || Ok(c)
}

fn pids(dir: &Path) -> Vec<i32> {
    std::fs::read_to_string(dir.join("pids")).unwrap_or_default().lines().filter_map(|l| l.parse().ok()).collect()
}

fn alive(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).map(|s| !s.contains(") Z ")).unwrap_or(false)
}

async fn ms(n: u64) {
    tokio::time::sleep(Duration::from_millis(n)).await
}

/// Automatic start and the Start button at the same moment.
#[tokio::test(flavor = "multi_thread")]
async fn simultaneous_starts_run_one_node() {
    let app = app();
    let h = app.handle().clone();
    for i in 0..15 {
        let dir = tmp(&format!("double{i}"));
        let nm = NodeManager::new();
        let run = || {
            let (nm, h, c) = (nm.clone(), h.clone(), config(&dir, &[], false));
            tokio::spawn(async move { nm.start(&h, c).await.unwrap() })
        };
        let (a, b, c) = (run(), run(), run());
        a.await.unwrap();
        b.await.unwrap();
        c.await.unwrap();
        ms(100).await;
        assert_eq!(pids(&dir).len(), 1);
        nm.stop(&h).await.unwrap();
        assert!(!alive(pids(&dir)[0]));
        assert_eq!(nm.status().await.state, NodeState::Stopped);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// The node ignores the polite stop: it is killed, and the next one stays under control.
#[tokio::test(flavor = "multi_thread")]
async fn restart_after_a_slow_stop_keeps_the_new_node() {
    let app = app();
    let h = app.handle().clone();
    let dir = tmp("slow");
    let nm = NodeManager::new();
    nm.start(&h, config(&dir, &["--ignore-term"], true)).await.unwrap();
    ms(300).await;
    nm.restart(&h, config(&dir, &[], true)).await.unwrap();
    ms(1500).await;
    let p = pids(&dir);
    let st = nm.status().await;
    assert_eq!(p.len(), 2, "{:?}", nm.logs());
    assert!(!alive(p[0]) && alive(p[1]));
    assert_eq!((st.state, st.pid), (NodeState::Running, Some(p[1] as u32)));
    nm.stop(&h).await.unwrap();
    assert!(!alive(p[1]));
}

#[tokio::test(flavor = "multi_thread")]
async fn resync_uses_the_given_folder_and_restarts() {
    let app = app();
    let h = app.handle().clone();
    let dir = tmp("resync");
    let db = dir.join("karlsen-mainnet/datadir");
    std::fs::create_dir_all(&db).unwrap();
    std::fs::write(db.join("000001.sst"), b"chain").unwrap();
    std::fs::create_dir_all(dir.join("karlsen-mainnet/logs")).unwrap();
    let nm = NodeManager::new(); // never started before
    assert!(nm.delete_and_resync(&h, dir.clone(), config(&dir, &[], true)).await.unwrap());
    ms(500).await;
    assert!(!db.join("000001.sst").exists() && dir.join("karlsen-mainnet/logs").exists());
    let left = std::fs::read_dir(dir.join("karlsen-mainnet")).unwrap().count();
    assert_eq!(left, 2, "logs and the new datadir only");
    assert_eq!(nm.status().await.state, NodeState::Running);
    nm.stop(&h).await.unwrap();
    assert!(nm.delete_and_resync(&h, PathBuf::from("relative"), config(&dir, &[], true)).await.is_err());
    assert!(nm.status().await.last_error.unwrap().contains("was not deleted"));
}

#[tokio::test(flavor = "multi_thread")]
async fn folder_in_use_is_explained_and_not_retried() {
    let app = app();
    let h = app.handle().clone();
    let dir = tmp("foreign");
    let mut foreign = std::process::Command::new("sleep").arg("30").spawn().unwrap();
    std::fs::write(dir.join("LOCKPID"), foreign.id().to_string()).unwrap();
    let nm = NodeManager::new();
    nm.start(&h, config(&dir, &[], true)).await.unwrap();
    ms(400).await;
    let st = nm.status().await;
    assert!(st.last_error.unwrap().contains("in use by another karlsend"));
    assert_eq!((st.state, st.retry_in_secs), (NodeState::Crashed, None));
    foreign.kill().unwrap();
    foreign.wait().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn unusable_data_folder_is_shown() {
    let app = app();
    let h = app.handle().clone();
    let nm = NodeManager::new();
    assert!(nm.start(&h, config(Path::new("/proc/nope/kls"), &[], true)).await.is_err());
    let st = nm.status().await;
    assert_eq!(st.state, NodeState::Stopped);
    assert!(st.last_error.unwrap().contains("/proc/nope/kls"));
    assert!(!nm.logs().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_shows_the_reason_and_stop_cancels_the_retry() {
    let app = app();
    let h = app.handle().clone();
    let dir = tmp("crash");
    let nm = NodeManager::new();
    nm.start(&h, config(&dir, &["--fail"], true)).await.unwrap();
    ms(400).await;
    let st = nm.status().await;
    assert_eq!((st.state, st.restarts), (NodeState::Crashed, 1));
    assert!(st.last_error.unwrap().contains("the port is in use"));
    assert!(st.retry_in_secs.is_some());
    nm.stop(&h).await.unwrap();
    ms(2500).await;
    let st = nm.status().await;
    assert_eq!((st.state, st.retry_in_secs, st.last_error), (NodeState::Stopped, None, None));
    assert_eq!(pids(&dir).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn crashed_node_is_started_again() {
    let app = app();
    let h = app.handle().clone();
    let dir = tmp("again");
    let nm = NodeManager::new();
    nm.start(&h, config(&dir, &[], true)).await.unwrap();
    ms(300).await;
    unsafe { libc::kill(pids(&dir)[0], libc::SIGKILL) };
    ms(3000).await;
    let st = nm.status().await;
    assert_eq!((st.state, st.restarts), (NodeState::Running, 1));
    assert_eq!(st.pid, Some(pids(&dir)[1] as u32));
    nm.stop(&h).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn status_shows_sync_and_upnp() {
    let app = app();
    let h = app.handle().clone();
    let dir = tmp("sync");
    let nm = NodeManager::new();
    nm.start(&h, config(&dir, &[], true)).await.unwrap();
    ms(300).await;
    let st = nm.status().await;
    let sync = st.sync.unwrap();
    assert_eq!((sync.step.as_str(), sync.percent), ("Downloading blocks", Some(50)));
    assert_eq!(st.upnp_ok, Some(false));
    assert_eq!(st.rpc_borsh.as_deref(), Some("127.0.0.1:43110"));
    nm.stop(&h).await.unwrap();
    let st = nm.status().await;
    assert!(st.sync.is_none() && st.upnp_ok.is_none() && st.rpc_borsh.is_none());
}
