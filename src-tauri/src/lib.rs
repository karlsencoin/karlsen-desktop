//! Karlsen Desktop v3 - Tauri backend.
//!
//! The window also shows the wallet, a separate project with its own dependencies. So the commands here
//! do not trust their caller: settings are checked, risky changes and the deletion of the chain data are
//! confirmed in a window of the system, only known web pages are opened, and the window can not leave
//! the app.

mod chain;
mod child;
mod disk;
mod emission;
mod job;
mod links;
mod node;
#[cfg(all(test, unix))]
mod node_tests;
mod parse;
mod settings;
mod update;

use node::{NodeManager, NodeStatus, StartConfig};
use settings::Settings;
use std::path::PathBuf;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, RunEvent, State, Url, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex;

/// Passed by the system at login: start in the tray without opening the window.
const HIDDEN_ARG: &str = "--hidden";

struct AppState {
    node: NodeManager,
    settings: Mutex<Settings>,
    /// Problem with the settings file; the node is not started automatically then.
    settings_warning: Mutex<Option<String>>,
    config_dir: PathBuf,
    default_data_dir: PathBuf,
}

type CmdResult<T> = Result<T, String>;

fn err<E: Into<anyhow::Error>>(e: E) -> String {
    format!("{:#}", e.into())
}

impl AppState {
    /// Start configuration from the saved settings. The returned function looks up host names,
    /// so it has to run on a blocking thread.
    async fn start_config(&self) -> impl FnOnce() -> anyhow::Result<StartConfig> + Send + 'static {
        let s = self.settings.lock().await.clone();
        let data_dir = s.resolved_data_dir(&self.default_data_dir);
        move || {
            anyhow::ensure!(data_dir.is_absolute(), "The data folder \"{}\" is not a full path.", data_dir.display());
            Ok(StartConfig {
                args: s.node_args(&data_dir),
                data_dir,
                auto_restart: s.auto_restart_node,
                rpc_borsh: s.rpc_listen_borsh.clone(),
            })
        }
    }

    async fn data_dir(&self) -> PathBuf {
        self.settings.lock().await.resolved_data_dir(&self.default_data_dir)
    }
}

/// karlsend's own default application directory (rusty-karlsen `get_app_dir()`):
/// `%LOCALAPPDATA%\\rusty-karlsen` on Windows, `~/.rusty-karlsen` elsewhere.
/// Desktop uses the same folder by default, so an existing node's chain data is reused
/// and the database never lands in a roaming profile.
fn karlsend_default_app_dir(app: &AppHandle) -> tauri::Result<PathBuf> {
    #[cfg(windows)]
    return Ok(app.path().local_data_dir()?.join("rusty-karlsen"));
    #[cfg(not(windows))]
    return Ok(app.path().home_dir()?.join(".rusty-karlsen"));
}

/// Asks in a window of the system. False if the user cancels or closes it.
async fn confirm(app: &AppHandle, title: &str, text: String, ok: &str) -> bool {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app
        .dialog()
        .message(text)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(ok.into(), "Cancel".into()));
    if let Some(w) = app.get_webview_window("main") {
        dialog = dialog.parent(&w);
    }
    dialog.show(move |yes| {
        let _ = tx.send(yes);
    });
    rx.await.unwrap_or(false)
}

#[tauri::command]
async fn node_status(state: State<'_, AppState>) -> CmdResult<NodeStatus> {
    let mut status = state.node.status().await;
    if status.data_dir.is_empty() {
        status.data_dir = state.data_dir().await.display().to_string();
    }
    Ok(status)
}

#[tauri::command]
fn node_logs(state: State<'_, AppState>) -> Vec<String> {
    state.node.logs()
}

#[tauri::command]
async fn node_start(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    state.node.start(&app, state.start_config().await).await.map_err(err)
}

#[tauri::command]
async fn node_stop(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    state.node.stop(&app).await.map_err(err)
}

#[tauri::command]
async fn node_restart(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    state.node.restart(&app, state.start_config().await).await.map_err(err)
}

/// Returns a message for the user, or nothing if the user cancelled.
#[tauri::command]
async fn node_delete_and_resync(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Option<String>> {
    if state.settings.lock().await.uses_other_data() {
        return Err("The extra arguments select another network or folder. Remove them first.".into());
    }
    let data_dir = state.data_dir().await;
    let text = format!(
        "This stops the node, deletes the downloaded blockchain data in\n{}\nand syncs again from scratch.\n\n\
         A karlsend which is run separately with this folder loses its chain data too.\n\n\
         Your wallet is not affected.",
        chain::chain_dir(&data_dir).display()
    );
    if !confirm(&app, "Delete chain data", text, "Delete and resync").await {
        return Ok(None);
    }
    let config = state.start_config().await;
    let deleted = state.node.delete_and_resync(&app, data_dir, config).await.map_err(err)?;
    let message = if deleted { "Chain data deleted, the node syncs again." } else { "There was no chain data. The node was started." };
    Ok(Some(message.into()))
}

/// Mainnet block reward schedule at a DAA score (pure computation, no node call).
#[tauri::command]
fn block_reward_info(daa_score: u64) -> emission::BlockRewardInfo {
    emission::block_reward_info(daa_score)
}

#[tauri::command]
async fn disk_info(state: State<'_, AppState>) -> CmdResult<disk::DiskInfo> {
    let dir = state.data_dir().await;
    tokio::task::spawn_blocking(move || disk::info(&dir)).await.map_err(err)
}

#[tauri::command]
async fn get_settings(state: State<'_, AppState>) -> CmdResult<Settings> {
    Ok(state.settings.lock().await.clone())
}

#[tauri::command]
async fn settings_warning(state: State<'_, AppState>) -> CmdResult<Option<String>> {
    Ok(state.settings_warning.lock().await.clone())
}

/// Save settings and return them as stored, or nothing if the user cancelled. Node-affecting changes
/// take effect after a node restart, which the UI offers explicitly.
#[tauri::command]
async fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> CmdResult<Option<Settings>> {
    let new = settings.validated()?;
    let old = state.settings.lock().await.clone();
    let risky = old.risky_changes(&new);
    if !risky.is_empty() {
        let text = format!("Save these settings?\n\n{}", risky.join("\n\n"));
        if !confirm(&app, "Karlsen Desktop settings", text, "Save").await {
            return Ok(None);
        }
    }
    if new.start_with_system != old.start_with_system {
        apply_autostart(&app, new.start_with_system).map_err(|e| format!("Start with the computer: {e}"))?;
    }
    new.save(&state.config_dir).map_err(err)?;
    *state.settings.lock().await = new.clone();
    *state.settings_warning.lock().await = None;
    Ok(Some(new))
}

fn apply_autostart(app: &AppHandle, on: bool) -> Result<(), String> {
    let launcher = app.autolaunch();
    let result = if on {
        launcher.enable()
    } else if launcher.is_enabled().unwrap_or(false) {
        launcher.disable()
    } else {
        Ok(())
    };
    result.map_err(|e| e.to_string())
}

#[tauri::command]
fn open_external(app: AppHandle, url: String) -> CmdResult<()> {
    if !links::is_allowed(&url) {
        return Err("This link is not on the list of known pages.".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(err)
}

/// Newer version, if there is one and the user wants to know.
#[tauri::command]
async fn check_update(state: State<'_, AppState>) -> CmdResult<Option<String>> {
    if !state.settings.lock().await.check_for_updates {
        return Ok(None);
    }
    tokio::task::spawn_blocking(update::newer_version).await.map_err(err)?.map_err(err)
}

/// The window shows the app only; web pages are opened in the system browser instead.
fn is_app_page(url: &Url) -> bool {
    match url.scheme() {
        "tauri" | "blob" => true,
        "about" => url.path() == "blank",
        "http" | "https" => {
            url.host_str() == Some("tauri.localhost") || (cfg!(debug_assertions) && url.host_str() == Some("localhost"))
        }
        _ => false,
    }
}

fn show_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // A second launch focuses the running instance instead of
            // starting another karlsend on the same ports.
            show_main_window(app);
        }))
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::Builder::new().arg(HIDDEN_ARG).build())
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let default_data_dir = karlsend_default_app_dir(app.handle())?;
            let (settings, warning) = Settings::load(&config_dir);
            let auto_start = settings.auto_start_node && warning.is_none();
            let start_with_system = settings.start_with_system;
            let data_dir = settings.resolved_data_dir(&default_data_dir);
            let node = NodeManager::new();
            node.remove_leftovers(app.handle(), data_dir);

            app.manage(AppState {
                node,
                settings: Mutex::new(settings),
                settings_warning: Mutex::new(warning),
                config_dir,
                default_data_dir,
            });

            // The window is created here instead of by the configuration, to set the navigation filter.
            let hidden = std::env::args().any(|a| a == HIDDEN_ARG);
            let config = app.config().app.windows.first().cloned().expect("window configuration");
            WebviewWindowBuilder::from_config(app.handle(), &config)?
                .visible(!hidden)
                .on_navigation(is_app_page)
                .build()?;

            // Tray menu: show window / quit.
            let show = MenuItem::with_id(app, "show", "Show Karlsen Desktop", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &quit])?;
            let mut tray = TrayIconBuilder::new()
                .tooltip("Karlsen Desktop")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => show_main_window(app),
                    "quit" => app.exit(0),
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;

            // An update may have moved the program, so the entry is written again.
            if start_with_system {
                if let Err(e) = apply_autostart(app.handle(), true) {
                    app.state::<AppState>().node.push_log(app.handle(), format!("DESKTOP: start with the computer: {e}"));
                }
            }
            if auto_start {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let state = handle.state::<AppState>();
                    let config = state.start_config().await;
                    let _ = state.node.start(&handle, config).await; // a failure is shown in the status
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let background = tauri::async_runtime::block_on(async {
                    app.state::<AppState>().settings.lock().await.run_in_background
                });
                if background {
                    // Hide to tray; the node keeps running.
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            node_status,
            node_logs,
            node_start,
            node_stop,
            node_restart,
            node_delete_and_resync,
            get_settings,
            settings_warning,
            save_settings,
            block_reward_info,
            disk_info,
            open_external,
            check_update,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Karlsen Desktop");

    app.run(|app, event| {
        if let RunEvent::ExitRequested { .. } = event {
            // Always stop karlsend before the process exits so RocksDB closes cleanly.
            let app = app.clone();
            tauri::async_runtime::block_on(async move {
                let state = app.state::<AppState>();
                let _ = state.node.stop(&app).await;
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::is_app_page;

    #[test]
    fn the_window_stays_in_the_app() {
        for ok in ["tauri://localhost/index.html", "http://tauri.localhost/wallet/index.html?node=x", "about:blank"] {
            assert!(is_app_page(&ok.parse().unwrap()), "{ok}");
        }
        for bad in ["https://example.com/?data=x", "https://karlsencoin.org/", "file:///etc/passwd", "data:text/html,x", "http://tauri.localhost.example.com/"] {
            assert!(!is_app_page(&bad.parse().unwrap()), "{bad}");
        }
    }
}
