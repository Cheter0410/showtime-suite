//! Folders Showtime Suite uses.

use std::path::{Path, PathBuf};

/// Replace `path` with `data` in one step (a temporary file renamed over it),
/// so a crash never leaves a cut-off file behind.
pub fn write_replacing(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let r = std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// Settings and the cached catalog.
pub fn config_dir() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("showtime-suite"))
}

/// Downloads (deleted after installing).
pub fn download_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("showtime-suite")
        .join("downloads")
}

/// Linux: where apps installed by Showtime Suite live (one folder per app).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn linux_apps_dir() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("showtime-suite").join("apps"))
}
