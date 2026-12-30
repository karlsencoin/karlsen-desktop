//! Safe deletion of the chain database for a new sync.

use anyhow::{bail, Context};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

const DELETING_PREFIX: &str = "datadir.deleting-";

/// Layout (verified on karlsend 3.3.2): <appdir>/karlsen-mainnet/{datadir,logs}.
/// Only the database is ever deleted; the logs stay, so earlier problems can still be inspected.
pub fn chain_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("karlsen-mainnet").join("datadir")
}

/// Moves the chain database out of the way, so that karlsend starts with an empty one. Returns the
/// folder which `remove_leftovers` has to delete, `None` if there was no database.
///
/// Refuses if any process has the database open. The rename is a single step: on an error the
/// database is still complete.
pub fn set_aside(data_dir: &Path) -> anyhow::Result<Option<PathBuf>> {
    if !data_dir.is_absolute() {
        bail!("The data folder \"{}\" is not a full path.", data_dir.display());
    }
    let dir = chain_dir(data_dir);
    let Ok(meta) = fs::symlink_metadata(&dir) else { return Ok(None) };
    if !meta.is_dir() {
        bail!("{} is a link or a file, not a folder. Delete the chain data by hand.", dir.display());
    }
    for lock in lock_files(&dir, 4) {
        if is_locked(&lock) {
            bail!("The data folder {} is in use by another karlsend. Close the other node first.", data_dir.display());
        }
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let target = dir.with_file_name(format!("{DELETING_PREFIX}{stamp}"));
    fs::rename(&dir, &target).with_context(|| format!("Cannot move {}", dir.display()))?;
    Ok(Some(target))
}

/// Deletes folders left by `set_aside`, also those of an earlier run which was interrupted. Blocking.
pub fn remove_leftovers(data_dir: &Path) -> Vec<String> {
    let mut errors = Vec::new();
    let Some(parent) = chain_dir(data_dir).parent().map(Path::to_path_buf) else { return errors };
    for e in fs::read_dir(parent).into_iter().flatten().flatten() {
        let ours = e.file_name().to_string_lossy().strip_prefix(DELETING_PREFIX).is_some_and(|s| s.parse::<u128>().is_ok());
        if ours && e.file_type().is_ok_and(|t| t.is_dir()) {
            if let Err(err) = fs::remove_dir_all(e.path()) {
                errors.push(format!("cannot delete {}: {err}", e.path().display()));
            }
        }
    }
    errors
}

/// RocksDB keeps one LOCK file per database (meta, utxoindex, consensus-*).
fn lock_files(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() && depth > 0 => out.extend(lock_files(&e.path(), depth - 1)),
            Ok(t) if t.is_file() && e.file_name() == "LOCK" => out.push(e.path()),
            _ => {}
        }
    }
    out
}

/// Whether another process holds the lock, checked the way RocksDB takes it.
#[cfg(unix)]
fn is_locked(path: &Path) -> bool {
    use std::os::fd::AsRawFd;
    let Ok(file) = OpenOptions::new().read(true).write(true).open(path) else { return true };
    // SAFETY: plain fcntl call on an open file; F_GETLK only asks and changes nothing.
    unsafe {
        let mut l: libc::flock = std::mem::zeroed();
        l.l_type = libc::F_WRLCK as _;
        l.l_whence = libc::SEEK_SET as _;
        libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut l) != 0 || l.l_type as i32 != libc::F_UNLCK as i32
    }
}

#[cfg(windows)]
fn is_locked(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    // RocksDB opens it without sharing, so nobody else can open it while the database is in use
    OpenOptions::new().read(true).write(true).share_mode(0).open(path).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kd-chain-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(chain_dir(&d).join("meta")).unwrap();
        fs::create_dir_all(d.join("karlsen-mainnet/logs")).unwrap();
        fs::write(chain_dir(&d).join("meta/LOCK"), b"").unwrap();
        d
    }

    #[test]
    fn sets_the_database_aside_and_deletes_it() {
        let d = tmp("ok");
        fs::create_dir_all(d.join("karlsen-mainnet/datadir.deleting-mine")).unwrap(); // not created by us
        let moved = set_aside(&d).unwrap().unwrap();
        assert!(!chain_dir(&d).exists() && moved.join("meta/LOCK").exists());
        assert!(remove_leftovers(&d).is_empty());
        assert!(!moved.exists());
        assert!(d.join("karlsen-mainnet/logs").exists() && d.join("karlsen-mainnet/datadir.deleting-mine").exists());
        assert!(set_aside(&d).unwrap().is_none(), "nothing left to delete");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn refuses_relative_paths() {
        assert!(set_aside(Path::new("")).is_err());
        assert!(set_aside(Path::new("kls")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links() {
        let d = tmp("link");
        let real = d.join("elsewhere");
        fs::rename(chain_dir(&d), &real).unwrap();
        std::os::unix::fs::symlink(&real, chain_dir(&d)).unwrap();
        assert!(set_aside(&d).is_err());
        assert!(real.join("meta/LOCK").exists());
        fs::remove_dir_all(d).unwrap();
    }

    /// Another process holds the database lock like RocksDB does.
    #[cfg(target_os = "linux")]
    #[test]
    fn refuses_a_database_in_use() {
        use std::io::Read;
        let d = tmp("inuse");
        let lock = chain_dir(&d).join("meta/LOCK");
        let mut holder = std::process::Command::new("python3")
            .args(["-c", "import fcntl,sys,time\nf=open(sys.argv[1],'r+')\nfcntl.lockf(f,fcntl.LOCK_EX)\nprint('x',flush=True)\ntime.sleep(60)"])
            .arg(&lock)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        holder.stdout.as_mut().unwrap().read_exact(&mut [0u8; 1]).unwrap();
        let e = set_aside(&d).unwrap_err().to_string();
        assert!(e.contains("in use by another karlsend"), "{e}");
        assert!(lock.exists());
        holder.kill().unwrap();
        holder.wait().unwrap();
        assert!(set_aside(&d).unwrap().is_some());
        fs::remove_dir_all(d).unwrap();
    }
}
