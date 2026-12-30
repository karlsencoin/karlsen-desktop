//! Persistent user settings stored as JSON in the app config directory.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

const FILE_NAME: &str = "settings.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Node data directory (passed as --appdir). Empty = app data dir default.
    pub data_dir: String,
    /// Start the node automatically when the app launches.
    pub auto_start_node: bool,
    /// Restart the node automatically if it exits unexpectedly.
    pub auto_restart_node: bool,
    /// gRPC listen address.
    pub rpc_listen: String,
    /// wRPC Borsh listen address (used by the dashboard and the wallet).
    pub rpc_listen_borsh: String,
    /// P2P listen address.
    pub p2p_listen: String,
    pub upnp_enabled: bool,
    pub utxo_index: bool,
    /// Peers passed as --addpeer so a fresh node finds the network immediately,
    /// even when DNS seeders are slow or unreachable. Discovery still adds others.
    /// Entries may be "host:port" (resolved by the app at node start, because
    /// karlsend --addpeer only accepts IP addresses) or "ip:port".
    pub bootstrap_peers: Vec<String>,
    /// Keep running in the system tray when the window is closed.
    pub run_in_background: bool,
    /// Start Karlsen Desktop (hidden in the tray) when the user logs in to the computer.
    pub start_with_system: bool,
    /// Ask GitHub once a day whether a newer version exists.
    pub check_for_updates: bool,
    /// Extra raw arguments appended to the karlsend command line.
    pub extra_args: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            data_dir: String::new(),
            auto_start_node: true,
            auto_restart_node: true,
            rpc_listen: "127.0.0.1:42110".into(),
            rpc_listen_borsh: "127.0.0.1:43110".into(),
            p2p_listen: "0.0.0.0:42111".into(),
            // On, like karlsend itself: a node reachable from the internet strengthens the
            // network. Settings shows it clearly and the dashboard reports the result.
            upnp_enabled: true,
            utxo_index: true,
            bootstrap_peers: vec![
                // DNS name first so a VPS move only needs a DNS update; the raw IP is a
                // fallback for when the name does not resolve (DNS outage, record missing).
                "p2p.karlsencoin.org:42111".into(),
                "72.62.146.74:42111".into(),
            ],
            run_in_background: false,
            start_with_system: false,
            check_for_updates: true,
            extra_args: Vec::new(),
        }
    }
}

impl Settings {
    /// Loads the settings value by value, so one bad value does not reset the others. If anything was
    /// not readable the file is kept as settings.json.bad and the second result describes it.
    pub fn load(config_dir: &Path) -> (Self, Option<String>) {
        let path = config_dir.join(FILE_NAME);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => return (Self::default(), Some(format!("The settings cannot be read ({e}). Default settings are shown."))),
        };
        let (settings, bad) = Self::parse(&text);
        if bad.is_empty() {
            return (settings, None);
        }
        let kept = config_dir.join(format!("{FILE_NAME}.bad"));
        let _ = std::fs::copy(&path, &kept);
        let message = format!(
            "The settings file is damaged; default values are used for: {}. The old file is kept as {}. \
             Check the settings, save them, then start the node.",
            bad.join(", "),
            kept.display()
        );
        (settings, Some(message))
    }

    /// Returns the settings and the names of the values which could not be used.
    fn parse(text: &str) -> (Self, Vec<String>) {
        let Ok(serde_json::Value::Object(file)) = serde_json::from_str(text) else {
            return (Self::default(), vec!["all settings".into()]);
        };
        let mut good = Self::default();
        let mut bad = Vec::new();
        for (key, value) in file {
            let mut all = serde_json::to_value(&good).expect("settings are plain data");
            let Some(slot) = all.get_mut(&key) else { continue }; // written by another version
            *slot = value;
            match serde_json::from_value(all) {
                Ok(s) => good = s,
                Err(_) => bad.push(key),
            }
        }
        (good, bad)
    }

    pub fn save(&self, config_dir: &Path) -> anyhow::Result<()> {
        std::fs::create_dir_all(config_dir)?;
        let tmp = config_dir.join(format!("{FILE_NAME}.tmp"));
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(self)?)?;
        f.sync_all()?;
        drop(f);
        // Atomic replace so a crash never leaves a half-written file.
        std::fs::rename(tmp, config_dir.join(FILE_NAME))?;
        Ok(())
    }

    /// Checks values entered by the user and returns them cleaned up, or what is wrong.
    pub fn validated(mut self) -> Result<Self, String> {
        self.data_dir = self.data_dir.trim().to_string();
        if !self.data_dir.is_empty() && !expand_home(&self.data_dir).is_absolute() {
            return Err("Data Folder: enter the full path, for example D:\\Karlsen or /data/karlsen.".into());
        }
        if self.data_dir.chars().any(char::is_control) {
            return Err("Data Folder: the path contains characters which are not allowed.".into());
        }
        let fields = [("gRPC", &mut self.rpc_listen), ("wRPC", &mut self.rpc_listen_borsh), ("P2P", &mut self.p2p_listen)];
        let mut ports = Vec::new();
        for (name, value) in fields {
            *value = value.trim().to_string();
            match value.parse::<SocketAddr>() {
                Ok(a) if a.port() != 0 && !ports.contains(&a.port()) => ports.push(a.port()),
                Ok(_) => return Err(format!("{name}: every address needs its own port.")),
                Err(_) => return Err(format!("{name}: enter an IP address and a port, for example 127.0.0.1:42110.")),
            }
        }
        for p in &self.bootstrap_peers {
            let ok = p.rsplit_once(':').is_some_and(|(host, port)| {
                !host.is_empty() && !host.starts_with('-') && port.parse::<u16>().is_ok_and(|p| p != 0)
            });
            if !ok {
                return Err(format!("Bootstrap peers: \"{p}\" is not host:port."));
            }
        }
        for a in &self.extra_args {
            let name = a.split('=').next().unwrap_or_default();
            if let Some((_, hint)) = REFUSED_ARGS.iter().find(|(n, _)| *n == name || (n.len() == 2 && a.starts_with(n) && !a.starts_with("--"))) {
                return Err(format!("Extra arguments: {name} cannot be used here. {hint}"));
            }
        }
        Ok(self)
    }

    /// Changes to `new` which open the node to others or change what it runs with. They are confirmed
    /// in a window of the system, which a web page can not press.
    pub fn risky_changes(&self, new: &Self) -> Vec<String> {
        let mut out = Vec::new();
        for (name, old, addr) in
            [("gRPC", &self.rpc_listen, &new.rpc_listen), ("wRPC", &self.rpc_listen_borsh, &new.rpc_listen_borsh)]
        {
            let local = addr.parse::<SocketAddr>().is_ok_and(|a| a.ip().is_loopback());
            if old != addr && !local {
                out.push(format!("{name} on {addr}: other computers can use your node's interface."));
            }
        }
        if self.extra_args != new.extra_args && !new.extra_args.is_empty() {
            out.push(format!("Extra arguments for karlsend: {}", new.extra_args.join(" ")));
        }
        out
    }

    /// The network Desktop works with is the mainnet; a resync must not guess where other data is.
    pub fn uses_other_data(&self) -> bool {
        self.extra_args.iter().any(|a| {
            let name = a.split('=').next().unwrap_or_default();
            ["--testnet", "--devnet", "--simnet", "--appdir", "--configfile"].contains(&name) || a.starts_with("-b") || a.starts_with("-C")
        })
    }

    /// Resolve the effective node data directory (passed as --appdir).
    /// Empty setting = `default_dir` itself, karlsend's own default folder, so chain data of a
    /// node run on its own is reused (layout: <appdir>/karlsen-mainnet/{datadir,logs}).
    pub fn resolved_data_dir(&self, default_dir: &Path) -> PathBuf {
        if self.data_dir.trim().is_empty() {
            default_dir.to_path_buf()
        } else {
            expand_home(self.data_dir.trim())
        }
    }

    /// Build the karlsend command line from the settings.
    pub fn node_args(&self, data_dir: &Path) -> Vec<String> {
        let mut args = vec![
            "--yes".to_string(),
            format!("--appdir={}", data_dir.display()),
            format!("--rpclisten={}", self.rpc_listen),
            format!("--rpclisten-borsh={}", self.rpc_listen_borsh),
            format!("--listen={}", self.p2p_listen),
        ];
        if self.utxo_index {
            args.push("--utxoindex".into());
        }
        for peer in resolve_peers(&self.bootstrap_peers) {
            args.push(format!("--addpeer={peer}"));
        }
        if !self.upnp_enabled {
            args.push("--disable-upnp".into());
        }
        args.extend(self.extra_args.iter().cloned());
        args
    }
}

/// karlsend options which are set by Desktop itself (a second one is an error) or are not safe here.
const REFUSED_ARGS: [(&str, &str); 17] = [
    ("--appdir", "Use the Data Folder field."),
    ("-b", "Use the Data Folder field."),
    ("--configfile", "Enter the options directly."),
    ("-C", "Enter the options directly."),
    ("--rpclisten", "Use the gRPC field."),
    ("--rpclisten-borsh", "Use the wRPC field."),
    ("--listen", "Use the P2P field."),
    ("--utxoindex", "Use the UTXO index option."),
    ("--disable-upnp", "Use the UPnP option."),
    ("--yes", "It is always set."),
    ("--reset-db", "It would delete the chain data at every start. Use \"Delete chain data and resync\"."),
    ("--nogrpc", "Desktop sets the gRPC address."),
    ("--testnet", "Karlsen Desktop works with the main network."),
    ("--devnet", "Karlsen Desktop works with the main network."),
    ("--simnet", "Karlsen Desktop works with the main network."),
    ("--netsuffix", "Karlsen Desktop works with the main network."),
    ("--version", "It would end the node at once."),
];

/// karlsend understands "~" in --appdir, so Desktop has to look in the same place.
fn expand_home(path: &str) -> PathBuf {
    #[allow(deprecated)] // correct on all supported systems since Rust 1.85
    let home = std::env::home_dir();
    match (path.strip_prefix('~'), home) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with(['/', '\\']) => home.join(rest.trim_start_matches(['/', '\\'])),
        _ => PathBuf::from(path),
    }
}

/// Turn "host:port" / "ip:port" entries into unique "ip:port" strings for --addpeer.
/// Unresolvable entries are skipped: bootstrap peers only speed up the first connection,
/// the node still finds the network through its built-in DNS seeders without them.
/// Blocking (DNS lookup); call from a blocking context.
pub fn resolve_peers(entries: &[String]) -> Vec<String> {
    use std::net::{SocketAddr, ToSocketAddrs};
    let mut out: Vec<String> = Vec::new();
    for entry in entries.iter().map(|e| e.trim()).filter(|e| !e.is_empty()) {
        let addrs: Vec<SocketAddr> = match entry.parse::<SocketAddr>() {
            Ok(a) => vec![a],
            Err(_) => entry.to_socket_addrs().map(|it| it.collect()).unwrap_or_default(),
        };
        for a in addrs {
            let s = a.to_string();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_data_dir_is_karlsend_default_folder() {
        let def = Path::new("/home/karl/.rusty-karlsen");
        assert_eq!(Settings::default().resolved_data_dir(def), def);
        let custom = Settings { data_dir: " /data/kls ".into(), ..Settings::default() };
        assert_eq!(custom.resolved_data_dir(def), Path::new("/data/kls"));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kd-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn home_is_expanded_like_karlsend_does() {
        #[allow(deprecated)]
        let home = std::env::home_dir().unwrap();
        let s = Settings { data_dir: "~/kls".into(), ..Settings::default() };
        assert_eq!(s.resolved_data_dir(Path::new("/x")), home.join("kls"));
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("/a/~b"), Path::new("/a/~b"));
        assert_eq!(expand_home("~other/x"), Path::new("~other/x"));
    }

    #[test]
    fn one_bad_value_keeps_the_others() {
        let dir = tmp("bad");
        let s = Settings { data_dir: "/data/kls".into(), upnp_enabled: false, ..Settings::default() };
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), (s.clone(), None));
        let file = dir.join(FILE_NAME);
        let txt = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, txt.replace("\"runInBackground\": false", "\"runInBackground\": null")).unwrap();
        let (l, warning) = Settings::load(&dir);
        assert_eq!(l, s);
        assert!(warning.unwrap().contains("runInBackground"));
        assert!(dir.join("settings.json.bad").exists());
        std::fs::write(&file, "{").unwrap();
        let (l, warning) = Settings::load(&dir);
        assert_eq!(l, Settings::default());
        assert!(warning.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_or_foreign_settings_are_no_error() {
        let dir = tmp("other");
        assert_eq!(Settings::load(&dir), (Settings::default(), None));
        // Written by v3.0.0 (without the new values) or by a later version
        std::fs::write(dir.join(FILE_NAME), r#"{"dataDir":"/d","upnpEnabled":false,"futureOption":5}"#).unwrap();
        let (s, warning) = Settings::load(&dir);
        assert!(warning.is_none() && s.data_dir == "/d" && !s.upnp_enabled && s.check_for_updates && !s.start_with_system);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn values_are_checked() {
        let base = Settings::default;
        assert!(base().validated().is_ok());
        let extra = |a: &[&str]| Settings { extra_args: a.iter().map(|s| s.to_string()).collect(), ..base() }.validated();
        assert!(extra(&["--archival", "--ram-scale=0.5", "--loglevel", "debug", "-d=debug"]).is_ok());
        for a in ["--appdir=/x", "-b/x", "-b", "--reset-db", "--testnet", "--rpclisten=0.0.0.0", "-C=/x"] {
            assert!(extra(&[a]).is_err(), "{a}");
        }
        assert!(Settings { data_dir: "kls".into(), ..base() }.validated().is_err());
        assert!(Settings { rpc_listen: "localhost:1".into(), ..base() }.validated().is_err());
        assert!(Settings { rpc_listen: "127.0.0.1:43110".into(), ..base() }.validated().is_err(), "same port twice");
        assert!(Settings { bootstrap_peers: vec!["host".into()], ..base() }.validated().is_err());
        assert!(Settings { bootstrap_peers: vec!["[::1]:42111".into(), "a.b:1".into()], ..base() }.validated().is_ok());
    }

    #[test]
    fn risky_changes_are_named() {
        let old = Settings::default();
        assert!(old.risky_changes(&Settings { upnp_enabled: false, rpc_listen: "127.0.0.1:1".into(), ..old.clone() }).is_empty());
        let new = Settings { rpc_listen_borsh: "0.0.0.0:43110".into(), extra_args: vec!["--archival".into()], ..old.clone() };
        assert_eq!(old.risky_changes(&new).len(), 2);
        assert!(new.risky_changes(&new).is_empty(), "already confirmed");
    }

    #[test]
    fn resolve_peers_keeps_ips_dedups_and_skips_bad_names() {
        let peers = vec![
            "72.62.146.74:42111".to_string(),
            " 72.62.146.74:42111 ".to_string(),
            "no-such-host.invalid:42111".to_string(),
            "".to_string(),
        ];
        assert_eq!(resolve_peers(&peers), vec!["72.62.146.74:42111".to_string()]);
    }
}
