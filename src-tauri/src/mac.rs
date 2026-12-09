//! macOS helpers: monitors and windows (via xcap / CoreGraphics), capture exclusion
//! (NSWindow.sharingType), clipboard, remote-viewer detection.
//!
//! Coordinate convention matches Windows: monitor/window rects are PHYSICAL pixels
//! (CoreGraphics points × backing scale), so the overlay maths is identical on both OSes.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Monitor {
    /// Index in CGGetActiveDisplayList order — matches ffmpeg avfoundation "Capture screen N"
    pub index: usize,
    /// CGDirectDisplayID as a string
    pub device: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub primary: bool,
    pub scale: f64,
    /// Usable area (below the menu bar), physical px
    pub work: (i32, i32, i32, i32),
}

/// Menu bar height in points (37 pt on notched MacBooks; 24 pt elsewhere — use the larger).
const MENU_BAR_PT: f64 = 38.0;

pub fn monitors() -> Vec<Monitor> {
    let Ok(all) = xcap::Monitor::all() else { return vec![] };
    all.iter()
        .enumerate()
        .filter_map(|(i, m)| {
            let s = m.scale_factor().ok()? as f64;
            let (x, y) = (m.x().ok()? as f64 * s, m.y().ok()? as f64 * s);
            let (w, h) = (m.width().ok()? as f64 * s, m.height().ok()? as f64 * s);
            let top = (MENU_BAR_PT * s).round();
            Some(Monitor {
                index: i,
                device: m.id().ok()?.to_string(),
                x: x as i32,
                y: y as i32,
                w: w as i32,
                h: h as i32,
                primary: m.is_primary().unwrap_or(i == 0),
                scale: s,
                work: (x as i32, (y + top) as i32, w as i32, (h - top) as i32),
            })
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct WinInfo {
    pub hwnd: isize,
    pub title: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

fn primary_scale() -> f64 {
    monitors().iter().find(|m| m.primary).map(|m| m.scale).unwrap_or(2.0)
}

/// Visible, titled windows of other apps, front-most first (CGWindowList order).
pub fn windows() -> Vec<WinInfo> {
    let me = std::process::id();
    let s = primary_scale();
    let Ok(all) = xcap::Window::all() else { return vec![] };
    all.iter()
        .filter_map(|w| {
            if w.pid().ok()? == me || w.is_minimized().unwrap_or(false) {
                return None;
            }
            let title = w.title().ok().filter(|t| !t.trim().is_empty()).or_else(|| w.app_name().ok())?;
            let (ww, wh) = (w.width().ok()? as f64 * s, w.height().ok()? as f64 * s);
            if ww < 40.0 || wh < 40.0 {
                return None;
            }
            Some(WinInfo {
                hwnd: w.id().ok()? as isize,
                title,
                x: (w.x().ok()? as f64 * s) as i32,
                y: (w.y().ok()? as f64 * s) as i32,
                w: ww as i32,
                h: wh as i32,
            })
        })
        .collect()
}

/// Current bounds of a window (physical px) by CGWindowID.
pub fn window_rect(id: isize) -> Option<(i32, i32, i32, i32)> {
    windows().into_iter().find(|w| w.hwnd == id).map(|w| (w.x, w.y, w.w, w.h))
}

/// NSWindowSharingNone (0) hides a window from screen capture; ReadOnly (1) is the default.
/// Must run on the main thread; `ns_window` is the raw NSWindow pointer.
pub fn set_capture_hidden(ns_window: isize, hidden: bool) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    if ns_window == 0 {
        return;
    }
    let obj = ns_window as *mut AnyObject;
    let sharing: usize = if hidden { 0 } else { 1 };
    unsafe {
        let _: () = msg_send![obj, setSharingType: sharing];
    }
}

/// Is a remote-viewing / screen-sharing host running?
pub fn remote_viewer() -> Option<String> {
    let out = std::process::Command::new("ps").args(["-axco", "comm"]).output().ok()?;
    let list = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
    const HOSTS: [(&str, &str); 7] = [
        ("parsecd", "Parsec"),
        ("anydesk", "AnyDesk"),
        ("teamviewer", "TeamViewer"),
        ("rustdesk", "RustDesk"),
        ("sunshine", "Sunshine"),
        ("chrome remote desktop host", "Chrome Remote Desktop"),
        ("screensharingagent", "Screen Sharing"),
    ];
    HOSTS
        .iter()
        .find(|(p, _)| list.lines().any(|l| l.trim() == *p))
        .map(|(_, n)| n.to_string())
}

/// Put a file on the pasteboard so ⌘V in Finder / Slack / Discord attaches it.
pub fn copy_file_to_clipboard(path: &str) -> Result<(), String> {
    let esc = path.replace('\\', "\\\\").replace('"', "\\\"");
    let st = std::process::Command::new("osascript")
        .args(["-e", &format!("set the clipboard to (POSIX file \"{esc}\")")])
        .status()
        .map_err(|e| e.to_string())?;
    if st.success() { Ok(()) } else { Err("could not copy the file".into()) }
}

pub fn copy_bgra_to_clipboard(w: u32, h: u32, bgra: &[u8]) -> Result<(), String> {
    let mut rgba = bgra.to_vec();
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: rgba.into() })
        .map_err(|e| e.to_string())
}

/// Grab a region (physical px, monitor-relative) as BGRA.
pub fn capture_region_bgra(m: &Monitor, x: i32, y: i32, w: i32, h: i32) -> Result<(u32, u32, Vec<u8>), String> {
    let xm = xcap::Monitor::all()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|xm| xm.id().map(|id| id.to_string() == m.device).unwrap_or(false))
        .ok_or("display not found")?;
    // xcap works in points on macOS; the returned image is at backing (pixel) resolution.
    let s = m.scale;
    let pt = |v: i32| (v as f64 / s).round().max(0.0) as u32;
    let img = xm.capture_region(pt(x), pt(y), pt(w).max(1), pt(h).max(1)).map_err(|e| {
        format!("{e}. Allow NEONCAP in System Settings › Privacy & Security › Screen Recording, then restart it.")
    })?;
    let (iw, ih) = (img.width(), img.height());
    let mut bgra = img.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Ok((iw, ih, bgra))
}

pub fn dpi_aware() {}
