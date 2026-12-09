//! Windows-specific helpers: monitors, top-level windows, capture exclusion, clipboard.
#![cfg(windows)]

use serde::Serialize;
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use windows::core::BOOL;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindow, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetWindowDisplayAffinity, GWL_EXSTYLE,
    GW_OWNER, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WS_EX_TOOLWINDOW, GetSystemMetrics, SM_REMOTESESSION,
};

#[derive(Debug, Clone, Serialize)]
pub struct Monitor {
    /// Index in EnumDisplayMonitors order (stable for one session)
    pub index: usize,
    /// GDI device name, e.g. \\.\DISPLAY1 — used to match DXGI outputs
    pub device: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub primary: bool,
    pub scale: f64,
    /// Work area (excludes taskbar), physical px
    pub work: (i32, i32, i32, i32),
}

pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn cb(hm: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        let out = unsafe { &mut *(lp.0 as *mut Vec<Monitor>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(hm, &mut info as *mut _ as *mut MONITORINFO) }.as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let wa = info.monitorInfo.rcWork;
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = unsafe { GetDpiForMonitor(hm, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
            let dev = String::from_utf16_lossy(&info.szDevice)
                .trim_end_matches('\0')
                .to_string();
            out.push(Monitor {
                index: out.len(),
                device: dev,
                x: r.left,
                y: r.top,
                w: r.right - r.left,
                h: r.bottom - r.top,
                primary: info.monitorInfo.dwFlags & 1 == 1,
                scale: dx as f64 / 96.0,
                work: (wa.left, wa.top, wa.right - wa.left, wa.bottom - wa.top),
            });
        }
        TRUE
    }
    let mut v: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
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

/// Visible, non-cloaked, titled top-level windows of other processes, top-most first.
pub fn windows() -> Vec<WinInfo> {
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        let out = unsafe { &mut *(lp.0 as *mut Vec<WinInfo>) };
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return TRUE;
            }
            if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
                if !owner.0.is_null() {
                    return TRUE;
                }
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW.0 != 0 {
                return TRUE;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == GetCurrentProcessId() {
                return TRUE;
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut _ as *mut c_void,
                4,
            );
            if cloaked != 0 {
                return TRUE;
            }
            let len = GetWindowTextLengthW(hwnd);
            if len == 0 {
                return TRUE;
            }
            let mut buf = vec![0u16; len as usize + 1];
            let n = GetWindowTextW(hwnd, &mut buf);
            let title = String::from_utf16_lossy(&buf[..n as usize]);
            let mut r = RECT::default();
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut r as *mut _ as *mut c_void,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_err()
            {
                return TRUE;
            }
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            if w < 40 || h < 40 {
                return TRUE;
            }
            out.push(WinInfo { hwnd: hwnd.0 as isize, title, x: r.left, y: r.top, w, h });
        }
        TRUE
    }
    let mut v: Vec<WinInfo> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// Current bounds of a window (physical px, virtual desktop), if it still exists.
pub fn window_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    let mut r = RECT::default();
    unsafe {
        DwmGetWindowAttribute(
            HWND(hwnd as *mut c_void),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .ok()?;
    }
    Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
}

/// Hide (or re-show) a window from screen capture (Desktop Duplication + Windows Graphics
/// Capture). NOTE: remote-desktop / streaming tools (Parsec, RDP, AnyDesk…) use the same
/// capture APIs, so a hidden window is invisible to a remote viewer too.
pub fn set_capture_hidden(hwnd: isize, hidden: bool) {
    unsafe {
        let _ = SetWindowDisplayAffinity(
            HWND(hwnd as *mut c_void),
            if hidden { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE },
        );
    }
}

/// Is this desktop being viewed remotely? Returns the tool's name if one is detected.
/// Checks for an RDP session, then for running remote-desktop / game-streaming hosts.
pub fn remote_viewer() -> Option<String> {
    if unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0 {
        return Some("Remote Desktop".into());
    }
    let out = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    let list = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
    const HOSTS: [(&str, &str); 9] = [
        ("\"parsecd.exe\"", "Parsec"),
        ("\"anydesk.exe\"", "AnyDesk"),
        ("\"remoting_host.exe\"", "Chrome Remote Desktop"),
        ("\"teamviewer.exe\"", "TeamViewer"),
        ("\"rustdesk.exe\"", "RustDesk"),
        ("\"sunshine.exe\"", "Sunshine"),
        ("\"winvnc.exe\"", "VNC"),
        ("\"tvnserver.exe\"", "VNC"),
        ("\"srservice.exe\"", "Splashtop"),
    ];
    HOSTS.iter().find(|(exe, _)| list.contains(exe)).map(|(_, n)| n.to_string())
}

const CF_HDROP: u32 = 15;
const CF_DIB: u32 = 8;

fn set_clipboard(format: u32, bytes: &[u8]) -> Result<(), String> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.to_string())?;
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            return Err("GlobalLock failed".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(h);
        // Retry: another app may briefly hold the clipboard
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        if !opened {
            return Err("Clipboard is busy".into());
        }
        let _ = EmptyClipboard();
        let r = SetClipboardData(format, Some(HANDLE(h.0)));
        let _ = CloseClipboard();
        r.map(|_| ()).map_err(|e| e.to_string())
    }
}

/// Put a file on the clipboard (CF_HDROP) so Ctrl+V in Explorer / Discord / Slack attaches it.
pub fn copy_file_to_clipboard(path: &str) -> Result<(), String> {
    // DROPFILES { pFiles: u32, pt: POINT(8), fNC: BOOL(4), fWide: BOOL(4) } = 20 bytes
    let mut buf: Vec<u8> = Vec::new();
    buf.extend_from_slice(&20u32.to_le_bytes());
    buf.extend_from_slice(&[0u8; 8]);
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&1u32.to_le_bytes());
    for u in path.encode_utf16().chain([0u16, 0u16]) {
        buf.extend_from_slice(&u.to_le_bytes());
    }
    set_clipboard(CF_HDROP, &buf)
}

/// Put a BGRA image on the clipboard as CF_DIB (bottom-up, 32bpp).
pub fn copy_bgra_to_clipboard(w: u32, h: u32, bgra: &[u8]) -> Result<(), String> {
    let stride = (w * 4) as usize;
    let mut buf = Vec::with_capacity(40 + bgra.len());
    // BITMAPINFOHEADER
    buf.extend_from_slice(&40u32.to_le_bytes());
    buf.extend_from_slice(&(w as i32).to_le_bytes());
    buf.extend_from_slice(&(h as i32).to_le_bytes()); // positive = bottom-up
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&32u16.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    buf.extend_from_slice(&(bgra.len() as u32).to_le_bytes());
    buf.extend_from_slice(&[0u8; 16]);
    for row in (0..h as usize).rev() {
        let line = &bgra[row * stride..(row + 1) * stride];
        // Force opaque alpha (some apps treat 0 alpha as transparent)
        for px in line.chunks_exact(4) {
            buf.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
    }
    set_clipboard(CF_DIB, &buf)
}

/// All coordinates in NEONCAP are physical pixels: opt in to per-monitor DPI awareness v2.
pub fn dpi_aware() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Bring a topmost window to the top of the topmost band without activating it.
pub fn raise_topmost(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    };
    unsafe {
        let _ = SetWindowPos(
            HWND(hwnd as *mut c_void),
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// Grab a region (physical px, monitor-relative) as BGRA.
pub fn capture_region_bgra(m: &Monitor, x: i32, y: i32, w: i32, h: i32) -> Result<(u32, u32, Vec<u8>), String> {
    let xm = xcap::Monitor::all()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|x| x.name().map(|n| n.eq_ignore_ascii_case(&m.device)).unwrap_or(false))
        .ok_or("display not found")?;
    let img = xm.capture_region(x as u32, y as u32, w as u32, h as u32).map_err(|e| e.to_string())?;
    let (iw, ih) = (img.width(), img.height());
    let mut bgra = img.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Ok((iw, ih, bgra))
}
