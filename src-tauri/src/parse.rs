//! Reads facts from karlsend's log lines which its RPC does not offer: sync progress, the result of
//! the UPnP port mapping and the reason of a failed start. Unknown lines are ignored, so a changed
//! log text only hides the detail.

/// Progress of one download step of the initial block download (IBD).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    /// "block headers", "blocks", ...
    pub step: String,
    pub percent: u8,
}

/// What a log line says about the sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncLine {
    Progress(Progress),
    /// A step without a known total, e.g. the UTXO set.
    Working(&'static str),
    Finished,
}

/// Text after the "[INFO ] " column.
fn message(line: &str) -> &str {
    line.split_once("] ").map_or(line, |(_, m)| m)
}

pub fn sync_line(line: &str) -> Option<SyncLine> {
    let m = message(line);
    if let Some(rest) = m.strip_prefix("IBD: Processed ") {
        // "117711 blocks (55%) last block timestamp: ..."
        let (count, rest) = rest.split_once(' ')?;
        count.parse::<u64>().ok()?;
        let (step, rest) = rest.split_once(" (")?;
        let percent = rest.split_once("%)")?.0.parse::<u8>().ok()?.min(100);
        return Some(SyncLine::Progress(Progress { step: step.to_string(), percent }));
    }
    if m.starts_with("IBD with peer ") && m.contains(" completed") {
        return Some(SyncLine::Finished);
    }
    if m.starts_with("Starting IBD with headers proof") {
        return Some(SyncLine::Working("Checking the chain history"));
    }
    if m.starts_with("Received ") && m.contains(" UTXO set chunks") {
        return Some(SyncLine::Working("Downloading the coin set (UTXO set)"));
    }
    None
}

/// Result of the UPnP port mapping, in words for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Upnp {
    Mapped(String),
    Failed(String),
}

pub fn upnp_line(line: &str) -> Option<Upnp> {
    let m = message(line).strip_prefix("[UPnP] ")?;
    if let Some(e) = m.strip_prefix("Error adding port mapping: ") {
        return Some(Upnp::Failed(format!("The router did not open the port through UPnP ({}).", shorten(e, 160))));
    }
    if m.starts_with("Non-publicly routable external ip") {
        return Some(Upnp::Failed(
            "Your router has no public IP address: there is another router in front of it, or your internet provider \
             shares one address between customers (CGNAT). Opening a port on your router alone does not help."
                .into(),
        ));
    }
    if m.starts_with("Added port mapping") || m.starts_with("Found existing mapping") {
        return Some(Upnp::Mapped("The router opened the port through UPnP.".into()));
    }
    None
}

/// Lines which explain why karlsend stopped.
pub fn is_error_line(line: &str) -> bool {
    line.contains("[ERROR]") || line.contains("panicked at") || line.starts_with("error:")
}

pub fn shorten(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).chain(['…']).collect()
}

/// RocksDB reports a database held by another process as
/// "Failed to create lock file: ...LOCK" on Windows (seen with karlsend 3.3.0) and
/// "While lock file: ...LOCK: Resource temporarily unavailable" on Linux.
pub fn is_db_lock_error(line: &str) -> bool {
    line.contains("LOCK") && (line.contains("Failed to create lock file") || line.contains("While lock file"))
}

/// Exit codes of Windows which mean that the program could not run at all.
pub fn explain_exit_code(code: Option<i32>) -> Option<&'static str> {
    match code? as u32 {
        0xC000_0135 => Some("A Microsoft Visual C++ runtime file is missing. Install Karlsen Desktop again."),
        0xC000_001D => Some("This computer's processor does not support an instruction the node needs."),
        0xC000_0017 | 0xC000_012D => Some("The computer ran out of memory."),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_rocksdb_lock_error() {
        let windows = r#"[ERROR] thread 'main' panicked at database\src\db\conn_builder.rs:167:114: called `Result::unwrap()` on an `Err` value: Error { message: "IO error: Failed to create lock file: C:\\Users\\Mine8\\AppData\\Local\\rusty-karlsen\\karlsen-mainnet\\datadir\\meta/LOCK: Dosya ba?ka bir i?lem taraf?ndan kullan?ld???ndan" }"#;
        assert!(is_db_lock_error(windows));
        let linux = "IO error: While lock file: /home/karl/.rusty-karlsen/karlsen-mainnet/datadir/meta/LOCK: Resource temporarily unavailable";
        assert!(is_db_lock_error(linux));
        assert!(!is_db_lock_error("[INFO ] Accepted block abc via relay"));
    }

    // Lines copied from the logs of karlsend 3.3.2
    #[test]
    fn reads_sync_progress() {
        let p = |step: &str, percent| Some(SyncLine::Progress(Progress { step: step.into(), percent }));
        let l = "2026-12-29 16:47:35.121+03:00 [INFO ] IBD: Processed 117711 blocks (55%) last block timestamp: 2026-12-28 13:33:04.000:+0300";
        assert_eq!(sync_line(l), p("blocks", 55));
        let l = "2026-12-29 16:49:39.925+03:00 [INFO ] IBD: Processed 1023 block headers (48%) last block timestamp: 2026-12-29 16:24:01.000:+0300";
        assert_eq!(sync_line(l), p("block headers", 48));
        assert_eq!(sync_line("2026-12-29 16:49:33.878+03:00 [INFO ] IBD: Processed 213468 blocks (100%)"), p("blocks", 100));
        let l = "2026-12-29 16:49:49.845+03:00 [INFO ] IBD with peer 88.99.173.150:42111 completed successfully";
        assert_eq!(sync_line(l), Some(SyncLine::Finished));
        assert!(matches!(sync_line("x [INFO ] Received 10 UTXO set chunks so far, totaling in 9 UTXOs"), Some(SyncLine::Working(_))));
        for l in ["", "[INFO ] Accepted block abc via relay", "[INFO ] IBD: Processed x blocks (1%)", "[INFO ] IBD: Processed 5"] {
            assert_eq!(sync_line(l), None);
        }
    }

    #[test]
    fn reads_upnp_result() {
        let l = "2026-12-29 13:51:47.761+00:00 [WARN ] [UPnP] Error adding port mapping: IO error: Resource temporarily unavailable (os error 11)";
        assert!(matches!(upnp_line(l), Some(Upnp::Failed(m)) if m.contains("os error 11")));
        assert!(matches!(upnp_line("x [INFO ] [UPnP] Added port mapping to default external port: 1.2.3.4:42111"), Some(Upnp::Mapped(_))));
        assert!(matches!(upnp_line("x [INFO ] [UPnP] Non-publicly routable external ip from gateway using upnp 100.64.0.1 not added to store"), Some(Upnp::Failed(m)) if m.contains("CGNAT")));
        assert_eq!(upnp_line("x [INFO ] [UPnP] Attempting to register upnp... (to disable run the node with --disable-upnp)"), None);
    }

    #[test]
    fn explains_windows_exit_codes() {
        assert!(explain_exit_code(Some(-1073741515)).unwrap().contains("Visual C++"));
        assert_eq!(explain_exit_code(Some(1)), None);
        assert_eq!(explain_exit_code(None), None);
    }
}
