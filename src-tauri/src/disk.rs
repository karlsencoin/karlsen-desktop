//! Size of the chain data and free space of its drive.

use serde::Serialize;
use std::path::{Path, PathBuf};

/// Below this the user is warned: RocksDB stops writing when the drive is full.
const LOW_SPACE: u64 = 10 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub chain_bytes: u64,
    pub free_bytes: Option<u64>,
    pub low_space: bool,
}

/// Blocking: walks the chain folder (a few thousand files).
pub fn info(data_dir: &Path) -> DiskInfo {
    let free_bytes = existing_parent(data_dir).and_then(|d| free_space(&d));
    DiskInfo {
        chain_bytes: dir_size(&crate::chain::chain_dir(data_dir)),
        free_bytes,
        low_space: free_bytes.is_some_and(|b| b < LOW_SPACE),
    }
}

/// The data folder may not exist before the first start.
fn existing_parent(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|d| d.exists()).map(Path::to_path_buf)
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            // DirEntry::metadata does not follow links, so the walk stays inside the folder
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0, // RocksDB removes files all the time
        })
        .sum()
}

#[cfg(unix)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` is a valid C string and `st` is written by the call before it is read.
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut st) == 0).then(|| st.f_bavail as u64 * st.f_frsize as u64)
    }
}

#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: `path` is a null-terminated wide string, the unused outputs may be null.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_files_and_reads_free_space() {
        let dir = std::env::temp_dir().join(format!("kd-disk-{}", std::process::id()));
        let db = crate::chain::chain_dir(&dir).join("meta");
        std::fs::create_dir_all(&db).unwrap();
        std::fs::write(db.join("a.sst"), [0u8; 1000]).unwrap();
        std::fs::write(db.join("../b"), [0u8; 24]).unwrap();
        let i = info(&dir);
        assert_eq!(i.chain_bytes, 1024);
        assert!(i.free_bytes.unwrap() > 0);
        std::fs::remove_dir_all(&dir).unwrap();
        // Folder not created yet: the drive is still known
        let i = info(&dir.join("x/y"));
        assert_eq!(i.chain_bytes, 0);
        assert!(i.free_bytes.is_some());
    }
}
