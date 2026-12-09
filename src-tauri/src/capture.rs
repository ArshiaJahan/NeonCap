//! Recording engine entry point. Shared types + helpers here; the capture backend is per OS:
//! Windows = ddagrab + WASAPI (capture_win.rs), macOS = avfoundation (capture_mac.rs).

use crate::{paths, platform};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
#[path = "capture_win.rs"]
mod backend;
#[cfg(target_os = "macos")]
#[path = "capture_mac.rs"]
mod backend;

pub use backend::{warm_up, Recorder};
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Target {
    /// "region" | "window" | "screen"
    pub kind: String,
    /// index into platform::monitors()
    pub monitor: usize,
    /// physical px relative to the monitor's top-left; w/h even
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub label: String,
    #[serde(default)]
    pub hwnd: isize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Master {
    pub path: PathBuf,
    pub duration_s: f64,
    pub width: i32,
    pub height: i32,
    pub fps: u32,
    pub has_sys: bool,
    pub has_mic: bool,
    pub size_bytes: u64,
    pub stem: String,
}

pub fn cmd(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Container duration in seconds, read from ffmpeg's own header dump (no ffprobe needed).
pub fn probe_duration(p: &Path) -> f64 {
    let Ok(o) = cmd(paths::ffmpeg()).args(["-hide_banner", "-i"]).arg(p).stdin(Stdio::null()).output() else {
        return 0.0;
    };
    let err = String::from_utf8_lossy(&o.stderr);
    err.lines()
        .find_map(|l| l.trim().strip_prefix("Duration: "))
        .and_then(|d| d.split(',').next())
        .and_then(|hms| {
            let v: Vec<f64> = hms.trim().split(':').filter_map(|x| x.parse().ok()).collect();
            (v.len() == 3).then(|| v[0] * 3600.0 + v[1] * 60.0 + v[2])
        })
        .unwrap_or(0.0)
}

// ───────────────────────── screenshots ─────────────────────────

pub fn screenshot(t: &Target) -> Result<PathBuf, String> {
    let mons = platform::monitors();
    let m = mons.iter().find(|m| m.index == t.monitor).ok_or("display not found")?;
    let (w, h, bgra) = platform::capture_region_bgra(m, t.x, t.y, t.w, t.h)?;
    let path = paths::pictures_dir().join(format!("NEONCAP_{}.png", paths::stamp()));
    let mut rgba = bgra.clone();
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    image::save_buffer(&path, &rgba, w, h, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())?;
    platform::copy_bgra_to_clipboard(w, h, &bgra)?;
    Ok(path)
}
