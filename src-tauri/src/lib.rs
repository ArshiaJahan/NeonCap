// NEONCAP — free screen recorder with share-ready AV1 export.
// SPDX-License-Identifier: GPL-3.0-or-later

mod audio;
mod capture;
mod export;
mod neondock;
mod paths;
mod platform;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

pub use capture::Target;

const SIDEBAR_W: f64 = 124.0;
const SIDEBAR_H: f64 = 640.0;
const STRIP_W: f64 = 30.0;
const STRIP_H: f64 = 150.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Opts {
    pub fps: u32,
    pub sys_audio: bool,
    pub mic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Starting,
    Recording,
    Paused,
    Stopping,
}

#[derive(Serialize, Clone)]
struct UiState {
    phase: Phase,
    elapsed_ms: u64,
    target: Option<Target>,
    fps: u32,
    sys_audio: bool,
    mic: bool,
    collapsed: bool,
    last_recording: bool,
    ghost: bool,
    remote: Option<String>,
}

/// Persisted between launches (%APPDATA%\\NEONCAP\\settings.json).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Settings {
    fps: Option<u32>,
    sys_audio: Option<bool>,
    mic: Option<bool>,
    dock_right: Option<bool>,
    /// None = never chosen: decide from remote-viewer detection
    ghost: Option<bool>,
}

fn load_settings() -> Settings {
    std::fs::read_to_string(paths::settings_file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_settings() {
    let s = {
        let g = st().lock();
        Settings {
            fps: Some(g.opts.fps),
            sys_audio: Some(g.opts.sys_audio),
            mic: Some(g.opts.mic),
            dock_right: Some(g.dock_right),
            ghost: g.ghost_chosen.then_some(g.ghost),
        }
    };
    if let Ok(t) = serde_json::to_string_pretty(&s) {
        let _ = std::fs::write(paths::settings_file(), t);
    }
}

pub struct Inner {
    phase: Phase,
    target: Option<Target>,
    opts: Opts,
    collapsed: bool,
    dock_right: bool,
    recorder: Option<capture::Recorder>,
    run_started: Option<Instant>,
    elapsed_before: Duration,
    last_master: Option<capture::Master>,
    pub export: export::ExportState,
    /// Hide NEONCAP's windows from screen capture (and therefore from remote viewers)
    ghost: bool,
    ghost_chosen: bool,
    remote: Option<String>,
    /// selection overlays are open
    selecting: bool,
}

static STATE: std::sync::OnceLock<Mutex<Inner>> = std::sync::OnceLock::new();

/// Global app state (one per process).
pub fn st() -> &'static Mutex<Inner> {
    STATE.get().expect("state initialised")
}

impl Inner {
    fn elapsed(&self) -> Duration {
        self.elapsed_before + self.run_started.map(|t| t.elapsed()).unwrap_or_default()
    }
    fn ui(&self) -> UiState {
        UiState {
            phase: self.phase,
            elapsed_ms: self.elapsed().as_millis() as u64,
            target: self.target.clone(),
            fps: self.opts.fps,
            sys_audio: self.opts.sys_audio,
            mic: self.opts.mic,
            collapsed: self.collapsed,
            last_recording: self.last_master.is_some(),
            ghost: self.ghost,
            remote: self.remote.clone(),
        }
    }
}

fn emit_state(app: &AppHandle) {
    let st = st().lock().ui();
    let _ = app.emit("state", st);
}

pub fn toast(app: &AppHandle, msg: impl Into<String>, err: bool) {
    #[derive(Serialize, Clone)]
    struct T {
        msg: String,
        err: bool,
    }
    let _ = app.emit_to("main", "toast", T { msg: msg.into(), err });
}

// ───────────────────────── window helpers ─────────────────────────

/// Apply the current ghost setting to one window.
fn exclude(w: &WebviewWindow) {
    // Debug/screenshot aid: keep NEONCAP's own windows visible to capture tools.
    let hidden = st().lock().ghost && std::env::var_os("NEONCAP_SHOW_IN_CAPTURE").is_none();
    #[cfg(windows)]
    if let Ok(h) = w.hwnd() {
        platform::set_capture_hidden(h.0 as isize, hidden);
    }
    #[cfg(target_os = "macos")]
    if let Ok(ns) = w.ns_window() {
        // AppKit calls must happen on the main thread.
        let ns = ns as isize;
        let _ = w.run_on_main_thread(move || platform::set_capture_hidden(ns, hidden));
    }
}

#[tauri::command(async)]
fn set_ghost(app: AppHandle, on: bool) {
    {
        let mut g = st().lock();
        g.ghost = on;
        g.ghost_chosen = true;
    }
    for (_, w) in app.webview_windows() {
        exclude(&w);
    }
    save_settings();
    emit_state(&app);
    let remote = st().lock().remote.clone();
    let msg = match (on, remote) {
        (true, Some(r)) => format!("Ghost ON · hidden from recordings AND from {r}"),
        (true, None) => "Ghost ON · NEONCAP won't appear in recordings".to_string(),
        (false, _) => "Ghost OFF · NEONCAP is visible (and may show in full-screen recordings)".to_string(),
    };
    toast(&app, msg, false);
}

fn monitors() -> Vec<platform::Monitor> {
    platform::monitors()
}

/// Place the sidebar against the left/right edge of the monitor it is on.
fn dock_sidebar(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    let (collapsed, right) = {
        let s = st().lock();
        (s.collapsed, s.dock_right)
    };
    // the monitor under the window's centre; the main monitor if it's off every screen
    let pos = w.outer_position().unwrap_or_default();
    let size = w.outer_size().unwrap_or_default();
    let (cx, cy) = (pos.x + size.width as i32 / 2, pos.y + size.height as i32 / 2);
    let mons = monitors();
    let mon = mons
        .iter()
        .find(|m| cx >= m.x && cx < m.x + m.w && cy >= m.y && cy < m.y + m.h)
        .or_else(|| mons.iter().find(|m| m.primary))
        .or(mons.first());
    let Some(m) = mon else { return };
    let (wx, wy, ww, wh) = m.work;
    let (lw, lh) = if collapsed { (STRIP_W, STRIP_H) } else { (SIDEBAR_W, SIDEBAR_H) };
    let pw = (lw * m.scale).round() as i32;
    let ph = ((lh * m.scale).round() as i32).min(wh);
    // NeonDock: on the right, sit in the bottom-right corner just above the taskbar, stacked with
    // the other Neon corner panels (e.g. NEONREMEMBER's clock), whichever opened first at the bottom.
    // On the left: centred on the edge, inside any Neon panels already there.
    let mon = [m.x, m.y, m.w, m.h];
    let work = [wx, wy, ww, wh];
    let (x, y, ph) = if right {
        neondock::set_mode(neondock::Kind::Edge, Some(neondock::Edge::Corner), false);
        // the sidebar may get shorter to stay stacked with the others (its contents zoom to fit)
        let min_h = if collapsed { ph } else { (420.0 * m.scale) as i32 };
        let [x, y, h] = neondock::corner_slot(mon, work, pw, ph, min_h);
        (x, y, h)
    } else {
        neondock::set_mode(neondock::Kind::Edge, Some(neondock::Edge::Left), false);
        (wx + neondock::offset(neondock::Edge::Left, mon, work), wy + (wh - ph) / 2, ph)
    };
    // Only touches the window if something changed (set_position fires Moved → snap loop), and
    // always keeps it fully inside the work area.
    neondock::put(&w, [x, y, pw, ph], work);
}

/// Live command from NEONTOOLS' Arrange tab: `{"dock_right": bool}`.
fn dock_command(app: &AppHandle, set: &serde_json::Value) {
    if let Some(right) = set["dock_right"].as_bool() {
        st().lock().dock_right = right;
        save_settings();
        emit_state(app);
    }
}

fn close_overlays(app: &AppHandle, keep: Option<&str>) {
    for (label, w) in app.webview_windows() {
        if label.starts_with("overlay-") && Some(label.as_str()) != keep {
            let _ = w.close();
        }
    }
}

fn open_overlay(app: &AppHandle, m: &platform::Monitor, mode: &str, rect: Option<(i32, i32, i32, i32)>) -> tauri::Result<WebviewWindow> {
    // A fresh label every time: closing the previous overlay finishes asynchronously, and reusing
    // its label meant the new one (e.g. the frame shown after locking an area) failed to open.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let prefix = format!("overlay-{}-", m.index);
    for (l, w) in app.webview_windows() {
        if l.starts_with(&prefix) {
            let _ = w.destroy();
        }
    }
    let label = format!("{prefix}{}", SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let mut url = format!(
        "overlay.html?mon={}&mode={}&scale={}&mx={}&my={}&mw={}&mh={}&mname={}",
        m.index,
        mode,
        m.scale,
        m.x,
        m.y,
        m.w,
        m.h,
        urlenc(&format!("Display {}{}", m.index + 1, if m.primary { " (main)" } else { "" }))
    );
    if let Some((x, y, w, h)) = rect {
        url.push_str(&format!("&rx={x}&ry={y}&rw={w}&rh={h}"));
    }
    let w = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
        .title("NEONCAP overlay")
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .visible(false)
        .focused(mode != "show")
        .build()?;
    let _ = w.set_position(PhysicalPosition::new(m.x, m.y));
    let _ = w.set_size(PhysicalSize::new(m.w as u32, m.h as u32));
    exclude(&w);
    if mode == "show" {
        let _ = w.set_ignore_cursor_events(true);
    }
    let _ = w.show();
    if mode != "show" {
        let _ = w.set_focus();
    }
    Ok(w)
}

fn urlenc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Re-show the wireframe for the current target (click-through).
fn show_target_frame(app: &AppHandle) {
    let t = {
        let mut g = st().lock();
        g.selecting = false;
        g.target.clone()
    };
    close_overlays(app, None);
    if let Some(t) = t {
        if let Some(m) = monitors().into_iter().find(|m| m.index == t.monitor) {
            if let Err(e) = open_overlay(app, &m, "show", Some((t.x, t.y, t.w, t.h))) {
                eprintln!("frame overlay failed: {e}");
            }
        }
    }
    raise_sidebar(app);
}

// ───────────────────────── commands ─────────────────────────

#[tauri::command(async)]
fn get_state(_app: AppHandle) -> UiState {
    st().lock().ui()
}

#[tauri::command(async)]
fn set_options(app: AppHandle, opts: Opts) {
    {
        let mut s = st().lock();
        if s.phase != Phase::Idle {
            return;
        }
        s.opts = Opts { fps: if opts.fps >= 60 { 60 } else { 30 }, ..opts };
    }
    save_settings();
    emit_state(&app);
}

#[tauri::command(async)]
fn set_collapsed(app: AppHandle, collapsed: bool) {
    st().lock().collapsed = collapsed;
    dock_sidebar(&app);
    emit_state(&app);
}

#[tauri::command(async)]
fn snap_sidebar(app: AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    let pos = w.outer_position().unwrap_or_default();
    let size = w.outer_size().unwrap_or_default();
    let cx = pos.x + size.width as i32 / 2;
    let cy = pos.y + size.height as i32 / 2;
    if let Some(m) = monitors().into_iter().find(|m| cx >= m.x && cx < m.x + m.w && cy >= m.y && cy < m.y + m.h) {
        st().lock().dock_right = cx > m.x + m.w / 2;
        save_settings();
    }
    dock_sidebar(&app);
}

#[tauri::command(async)]
fn begin_select(app: AppHandle, mode: String) -> Result<(), String> {
    let (phase, selecting, prev) = {
        let g = st().lock();
        (g.phase, g.selecting, g.target.clone())
    };
    if phase != Phase::Idle {
        return Err("Busy recording".into());
    }
    // Pressing a source button again while picking = cancel.
    if selecting {
        show_target_frame(&app);
        return Ok(());
    }
    close_overlays(&app, None);
    st().lock().selecting = true;
    for m in monitors() {
        let rect = match (&prev, mode.as_str()) {
            (Some(t), "region") if t.monitor == m.index && t.kind == "region" => Some((t.x, t.y, t.w, t.h)),
            _ => None,
        };
        if let Err(e) = open_overlay(&app, &m, &mode, rect) {
            show_target_frame(&app);
            return Err(e.to_string());
        }
    }
    raise_sidebar(&app);
    Ok(())
}

/// Keep the sidebar above full-screen overlays so its buttons stay clickable.
fn raise_sidebar(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        #[cfg(windows)]
        if let Ok(h) = w.hwnd() {
            platform::raise_topmost(h.0 as isize);
        }
        #[cfg(not(windows))]
        {
            // Re-asserting always-on-top re-orders the window above later topmost windows.
            let _ = w.set_always_on_top(false);
            let _ = w.set_always_on_top(true);
        }
    }
}

#[tauri::command(async)]
fn list_windows() -> Vec<platform::WinInfo> {
    platform::windows()
}

#[tauri::command(async)]
fn set_target(app: AppHandle, target: Target) {
    st().lock().target = Some(target);
    show_target_frame(&app);
    emit_state(&app);
}

#[tauri::command(async)]
fn cancel_select(app: AppHandle) {
    show_target_frame(&app);
}

#[tauri::command(async)]
fn toggle_record(app: AppHandle) -> Result<(), String> {
    let phase = st().lock().phase;
    match phase {
        Phase::Idle => start_recording(app),
        Phase::Recording | Phase::Paused => stop_recording(app),
        _ => Ok(()),
    }
}

#[tauri::command(async)]
fn start_recording(app: AppHandle) -> Result<(), String> {
    let (target, opts) = {
        let mut s = st().lock();
        if s.phase != Phase::Idle {
            return Ok(());
        }
        let Some(t) = s.target.clone() else {
            drop(s);
            toast(&app, "Pick an area, window or screen first", true);
            let _ = begin_select(app.clone(), "region".into());
            return Ok(());
        };
        s.phase = Phase::Starting;
        (t, s.opts.clone())
    };
    emit_state(&app);
    let app2 = app.clone();
    std::thread::spawn(move || {
        // Window mode: re-read the window's current rect so a moved window is still framed.
        let target = refresh_window_target(&app2, target);
        let res = capture::Recorder::start(&target, &opts);
        let mut s = st().lock();
        match res {
            Ok(mut rec) => {
                let warnings = std::mem::take(&mut rec.warnings);
                if !warnings.is_empty() {
                    let a3 = app2.clone();
                    std::thread::spawn(move || toast(&a3, warnings.join(" · "), true));
                }
                s.recorder = Some(rec);
                s.phase = Phase::Recording;
                s.run_started = Some(Instant::now());
                s.elapsed_before = Duration::ZERO;
                s.target = Some(target);
                drop(s);
                show_target_frame(&app2);
            }
            Err(e) => {
                s.phase = Phase::Idle;
                drop(s);
                toast(&app2, format!("Could not start: {e}"), true);
            }
        }
        emit_state(&app2);
    });
    Ok(())
}

fn refresh_window_target(_app: &AppHandle, t: Target) -> Target {
    if t.kind != "window" || t.hwnd == 0 {
        return t;
    }
    let Some((x, y, w, h)) = platform::window_rect(t.hwnd) else { return t };
    let Some(m) = monitors().into_iter().find(|m| m.index == t.monitor) else { return t };
    let x0 = (x - m.x).max(0);
    let y0 = (y - m.y).max(0);
    let x1 = (x - m.x + w).min(m.w);
    let y1 = (y - m.y + h).min(m.h);
    let (nw, nh) = ((x1 - x0) / 2 * 2, (y1 - y0) / 2 * 2);
    if nw < 16 || nh < 16 {
        return t;
    }
    let nt = Target { x: x0, y: y0, w: nw, h: nh, ..t };
    st().lock().target = Some(nt.clone());
    nt
}

#[tauri::command(async)]
fn toggle_pause(app: AppHandle) -> Result<(), String> {
    let mut g = st().lock();
    let s = &mut *g;
    match s.phase {
        Phase::Recording => {
            if let Some(r) = s.recorder.as_mut() {
                r.pause().map_err(|e| e.to_string())?;
            }
            s.elapsed_before += s.run_started.take().map(|t| t.elapsed()).unwrap_or_default();
            s.phase = Phase::Paused;
        }
        Phase::Paused => {
            if let Some(r) = s.recorder.as_mut() {
                r.resume().map_err(|e| e.to_string())?;
            }
            s.run_started = Some(Instant::now());
            s.phase = Phase::Recording;
        }
        _ => return Ok(()),
    }
    drop(g);
    emit_state(&app);
    Ok(())
}

#[tauri::command(async)]
fn stop_recording(app: AppHandle) -> Result<(), String> {
    let rec = {
        let mut g = st().lock();
        let s = &mut *g;
        if !matches!(s.phase, Phase::Recording | Phase::Paused) {
            return Ok(());
        }
        s.phase = Phase::Stopping;
        s.elapsed_before += s.run_started.take().map(|t| t.elapsed()).unwrap_or_default();
        s.recorder.take()
    };
    emit_state(&app);
    let app2 = app.clone();
    std::thread::spawn(move || {
        let res = rec.map(|r| r.stop()).unwrap_or_else(|| Err("not recording".into()));
        {
            let mut s = st().lock();
            s.phase = Phase::Idle;
            s.elapsed_before = Duration::ZERO;
        }
        show_target_frame(&app2);
        match res {
            Ok(master) => {
                st().lock().last_master = Some(master.clone());
                emit_state(&app2);
                open_export_window(&app2);
                export::start(&app2, master, export::ExportOpts::default());
            }
            Err(e) => {
                emit_state(&app2);
                toast(&app2, format!("Recording failed: {e}"), true);
            }
        }
    });
    Ok(())
}

#[tauri::command(async)]
fn screenshot(app: AppHandle) -> Result<(), String> {
    let Some(t) = st().lock().target.clone() else {
        toast(&app, "Pick an area, window or screen first", true);
        return Ok(());
    };
    let app2 = app.clone();
    std::thread::spawn(move || {
        let t = refresh_window_target(&app2, t);
        match capture::screenshot(&t) {
            Ok(path) => toast(
                &app2,
                format!("Saved + copied · {}", path.file_name().unwrap_or_default().to_string_lossy()),
                false,
            ),
            Err(e) => toast(&app2, format!("Screenshot failed: {e}"), true),
        }
    });
    Ok(())
}

#[tauri::command(async)]
fn open_folder() {
    let _ = open_path(&paths::videos_dir().to_string_lossy());
}

fn open_path(p: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        std::process::Command::new("explorer").arg(p).spawn().map(|_| ())
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" })
            .arg(p)
            .spawn()
            .map(|_| ())
    }
}

#[tauri::command(async)]
fn reveal_file(path: String) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(format!("/select,{path}")).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").args(["-R", &path]).spawn();
    }
}

#[tauri::command(async)]
fn open_file(path: String) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", &path])
            .creation_flags(0x0800_0000)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = open_path(&path);
    }
}

#[tauri::command(async)]
fn copy_file(path: String) -> Result<(), String> {
    platform::copy_file_to_clipboard(&path)
}

fn open_export_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("export") {
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let Ok(w) = WebviewWindowBuilder::new(app, "export", WebviewUrl::App("export.html".into()))
        .title("NEONCAP · Export")
        .inner_size(560.0, 470.0)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .resizable(false)
        .center()
        .build()
    else {
        return;
    };
    exclude(&w);
}

#[tauri::command(async)]
fn show_export(app: AppHandle) {
    open_export_window(&app);
}

#[tauri::command(async)]
fn close_export(app: AppHandle) {
    if let Some(w) = app.get_webview_window("export") {
        let _ = w.close();
    }
}

#[tauri::command(async)]
fn get_export_state(_app: AppHandle) -> export::ExportState {
    let s = st().lock();
    let mut e = s.export.clone();
    e.has_source = s.last_master.is_some();
    if e.duration_s.is_none() {
        e.duration_s = s.last_master.as_ref().map(|m| m.duration_s);
    }
    e
}

#[tauri::command(async)]
fn start_export(app: AppHandle, opts: export::ExportOpts) -> Result<(), String> {
    let master = st().lock().last_master.clone().ok_or("Nothing recorded yet")?;
    export::start(&app, master, opts);
    Ok(())
}

#[tauri::command(async)]
fn cancel_export(app: AppHandle) {
    export::cancel(&app);
}

#[tauri::command(async)]
fn quit_app(app: AppHandle) {
    let rec = st().lock().recorder.take();
    if let Some(r) = rec {
        let _ = r.stop();
    }
    export::cancel(&app);
    neondock::shutdown();
    app.exit(0);
}

// ───────────────────────── setup ─────────────────────────

fn hotkeys(app: &AppHandle) {
    let cs = Modifiers::CONTROL | Modifiers::SHIFT;
    let rec = Shortcut::new(Some(cs), Code::KeyR);
    let pause = Shortcut::new(Some(cs), Code::KeyP);
    let shot = Shortcut::new(Some(cs), Code::KeyS);
    let gs = app.global_shortcut();
    for (sc, name) in [(rec, "Ctrl+Shift+R"), (pause, "Ctrl+Shift+P"), (shot, "Ctrl+Shift+S")] {
        let r = gs.on_shortcut(sc, move |app, s, ev| {
            if ev.state != ShortcutState::Pressed {
                return;
            }
            let app = app.clone();
            let s = *s;
            // Shortcut callbacks run on the UI thread; window creation there would deadlock.
            std::thread::spawn(move || {
                if s == rec {
                    let _ = toggle_record(app);
                } else if s == pause {
                    let _ = toggle_pause(app);
                } else if s == shot {
                    let _ = screenshot(app);
                }
            });
        });
        if r.is_err() {
            eprintln!("hotkey {name} is taken by another app");
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    platform::dpi_aware();
    let saved = load_settings();
    let remote = platform::remote_viewer();
    // Hiding from capture also hides NEONCAP from remote viewers (Parsec, RDP, …):
    // unless the user chose otherwise, stay visible when someone may be viewing remotely.
    let ghost = saved.ghost.unwrap_or(remote.is_none());
    let _ = STATE.set(Mutex::new(Inner {
        phase: Phase::Idle,
        target: None,
        opts: Opts {
            fps: saved.fps.unwrap_or(60),
            sys_audio: saved.sys_audio.unwrap_or(true),
            mic: saved.mic.unwrap_or(false),
        },
        collapsed: false,
        dock_right: saved.dock_right.unwrap_or(true),
        ghost,
        ghost_chosen: saved.ghost.is_some(),
        remote: remote.clone(),
        selecting: false,
        recorder: None,
        run_started: None,
        elapsed_before: Duration::ZERO,
        last_master: None,
        export: export::ExportState::default(),
    }));

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let h = app.handle().clone();
            if let Some(w) = app.get_webview_window("main") {
                exclude(&w);
                let side = if st().lock().dock_right { neondock::Edge::Corner } else { neondock::Edge::Left };
                neondock::start(&h, "neoncap", "main", neondock::Kind::Edge, Some(side), Some(dock_sidebar));
                neondock::on_command(dock_command);
                dock_sidebar(&h);
                let _ = w.show();
                // Snap back to the nearest edge shortly after the user stops dragging.
                let h2 = h.clone();
                let generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
                w.on_window_event(move |ev| {
                    if let WindowEvent::Moved(_) = ev {
                        let my = generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                        let (h3, g) = (h2.clone(), generation.clone());
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(450));
                            if g.load(std::sync::atomic::Ordering::SeqCst) == my {
                                snap_sidebar(h3);
                            }
                        });
                    }
                });
            }
            hotkeys(&h);
            capture::warm_up();
            let (remote_now, ghost_now) = {
                let g = st().lock();
                (g.remote.clone(), g.ghost)
            };
            if let (Some(r), false) = (remote_now, ghost_now) {
                let h3 = h.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(1500));
                    toast(&h3, format!("{r} detected · staying visible. Tap GHOST to hide NEONCAP from recordings."), false);
                });
            }
            match std::env::var("NEONCAP_DEMO").as_deref() {
                Ok("area") => {
                    // Reproduce a user clicking AREA in the sidebar (real IPC path), then cancel.
                    let h4 = h.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(2));
                        if let Some(w) = h4.get_webview_window("main") {
                            let _ = w.eval("document.getElementById('src-region').click()");
                        }
                        std::thread::sleep(Duration::from_millis(1500));
                        let n = h4.webview_windows().keys().filter(|k| k.starts_with("overlay-")).count();
                        let vis = h4.webview_windows().iter().filter(|(k, w)| k.starts_with("overlay-") && w.is_visible().unwrap_or(false)).count();
                        println!("AREA-TEST overlays={n} visible={vis}");
                        if let Some(w) = h4.get_webview_window("main") {
                            let _ = w.eval("document.getElementById('src-region').click()");
                        }
                        std::thread::sleep(Duration::from_millis(800));
                        let left = h4.webview_windows().keys().filter(|k| k.starts_with("overlay-")).count();
                        let alive = h4.get_webview_window("main").map(|w| w.is_visible().unwrap_or(false)).unwrap_or(false);
                        println!("AREA-TEST after-second-click overlays={left} sidebar_visible={alive}");
                        h4.exit(0);
                    });
                }
                Ok("export-folder") => {
                    // Click the export panel's Folder button through the real webview/IPC path.
                    let h4 = h.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(2));
                        open_export_window(&h4);
                        std::thread::sleep(Duration::from_secs(2));
                        if let Some(w) = h4.get_webview_window("export") {
                            let _ = w.eval("document.getElementById('open-folder').click()");
                        }
                        std::thread::sleep(Duration::from_secs(3));
                        println!("EXPORT-FOLDER-TEST clicked");
                        h4.exit(0);
                    });
                }
                Ok(_) => demo(h.clone()),
                Err(_) => {}
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            set_options,
            set_collapsed,
            snap_sidebar,
            begin_select,
            list_windows,
            set_target,
            cancel_select,
            toggle_record,
            start_recording,
            toggle_pause,
            stop_recording,
            screenshot,
            open_folder,
            reveal_file,
            open_file,
            copy_file,
            show_export,
            close_export,
            get_export_state,
            start_export,
            cancel_export,
            quit_app,
            set_ghost,
        ])
        .run(tauri::generate_context!())
        .expect("error while running NEONCAP");
}

/// Headless engine check: `neoncap --selftest` records ~2 s, pauses, records ~2 s more,
/// stops and prints the master file info. Exercises capture, audio, segments and stitching.
pub fn selftest() {
    platform::dpi_aware();
    let mons = platform::monitors();
    println!("monitors: {mons:#?}");
    let m = mons.iter().find(|m| m.primary).or(mons.first()).expect("no monitor");
    let full = std::env::var_os("NEONCAP_SELFTEST_FULL").is_some();
    let t = if full {
        Target { kind: "screen".into(), monitor: m.index, x: 0, y: 0, w: m.w / 2 * 2, h: m.h / 2 * 2, label: "selftest".into(), hwnd: 0 }
    } else {
        Target { kind: "region".into(), monitor: m.index, x: 100, y: 100, w: 1280, h: 720, label: "selftest".into(), hwnd: 0 }
    };
    let o = Opts { fps: 60, sys_audio: true, mic: true };
    let t0 = Instant::now();
    let mut r = match capture::Recorder::start(&t, &o) {
        Ok(r) => r,
        Err(e) => { println!("START FAILED: {e}"); return; }
    };
    println!("started in {:?}", t0.elapsed());
    if full {
        std::thread::sleep(Duration::from_secs(8));
    }
    std::thread::sleep(Duration::from_secs(2));
    r.pause().unwrap();
    println!("paused");
    std::thread::sleep(Duration::from_secs(1));
    r.resume().unwrap();
    println!("resumed");
    std::thread::sleep(Duration::from_secs(2));
    let t1 = Instant::now();
    let mst = match r.stop() {
        Ok(mst) => { println!("MASTER OK in {:?}: {mst:#?}", t1.elapsed()); mst }
        Err(e) => { println!("STOP FAILED: {e}"); return; }
    };
    for (preset, fit) in [("av1", None), ("av1_fast", None), ("h264", None), ("av1", Some(0.15)), ("h264", Some(0.15))] {
        let o = export::ExportOpts { preset: preset.into(), target_mb: fit, trim_in: Some(0.5), trim_out: Some(4.0) };
        match export::run_headless(&mst, &o) {
            Ok((p, s, b)) => println!("EXPORT {preset} fit={fit:?}: {:.1}s  {} bytes  {}", s, b, p.display()),
            Err(e) => println!("EXPORT {preset} fit={fit:?} FAILED: {e}"),
        }
    }
    match capture::screenshot(&t) {
        Ok(p) => println!("SCREENSHOT OK: {}", p.display()),
        Err(e) => println!("SCREENSHOT FAILED: {e}"),
    }
}

/// Scripted walk-through for visual testing (`NEONCAP_DEMO=1`): opens the region overlay,
/// locks a target, records ~4 s, stops (which triggers the share export window).
fn demo(app: AppHandle) {
    std::thread::spawn(move || {
        let wait = |s: f64| std::thread::sleep(Duration::from_secs_f64(s));
        let say = |m: &str| println!("[demo {:?}] {m}", std::time::SystemTime::now());
        wait(2.0);
        let m = monitors().into_iter().find(|m| m.primary).unwrap();
        let rect = (m.w / 4 / 2 * 2, m.h / 4 / 2 * 2, m.w / 2 / 2 * 2, m.h / 2 / 2 * 2);
        say("overlay-region");
        close_overlays(&app, None);
        let _ = open_overlay(&app, &m, "region", Some(rect));
        wait(5.0);
        say("lock-target");
        set_target(app.clone(), Target { kind: "region".into(), monitor: m.index, x: rect.0, y: rect.1, w: rect.2, h: rect.3, label: format!("Display {} · {}×{}", m.index + 1, rect.2, rect.3), hwnd: 0 });
        wait(3.0);
        say("record");
        let _ = start_recording(app.clone());
        wait(4.0);
        say("pause");
        let _ = toggle_pause(app.clone());
        wait(3.0);
        say("resume");
        let _ = toggle_pause(app.clone());
        wait(2.0);
        say("stop");
        let _ = stop_recording(app.clone());
        wait(12.0);
        say("re-export options");
        let _ = app.emit_to("export", "export", { let mut e = get_export_state(app.clone()); e.status = "idle".into(); e });
        wait(6.0);
        say("collapse");
        set_collapsed(app.clone(), true);
        wait(4.0);
        set_collapsed(app.clone(), false);
        say("done");
    });
}
