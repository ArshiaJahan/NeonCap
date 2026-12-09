use std::path::PathBuf;

pub fn videos_dir() -> PathBuf {
    let d = dirs::video_dir()
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Videos"))
        .join("NEONCAP");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn pictures_dir() -> PathBuf {
    let d = dirs::picture_dir()
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Pictures"))
        .join("NEONCAP");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Masters (near-lossless intermediates) live in a hidden-ish subfolder.
pub fn masters_dir() -> PathBuf {
    let d = videos_dir().join(".masters");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string()
}

/// Find ffmpeg: bundled next to the exe first (sidecar / resources), then PATH.
pub fn ffmpeg() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for cand in [
                dir.join("ffmpeg.exe"),
                dir.join("ffmpeg"),
                dir.join("bin").join("ffmpeg.exe"),
                dir.join("resources").join("ffmpeg.exe"),
            ] {
                if cand.is_file() {
                    return cand;
                }
            }
        }
    }
    // GUI apps on macOS don't inherit the shell PATH: look in Homebrew's prefixes explicitly.
    #[cfg(target_os = "macos")]
    for cand in ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg", "/opt/local/bin/ffmpeg"] {
        if std::path::Path::new(cand).is_file() {
            return PathBuf::from(cand);
        }
    }
    PathBuf::from(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" })
}

pub fn settings_file() -> PathBuf {
    let d = dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("NEONCAP");
    let _ = std::fs::create_dir_all(&d);
    d.join("settings.json")
}
