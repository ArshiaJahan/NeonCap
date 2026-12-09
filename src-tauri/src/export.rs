//! Share export: master MKV → small MP4 (AV1 by default), with trim and fit-under-size.

use crate::capture::{cmd, probe_duration, Master};
use crate::paths;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportOpts {
    /// "av1" | "av1_fast" | "h264"
    pub preset: String,
    pub target_mb: Option<f64>,
    pub trim_in: Option<f64>,
    pub trim_out: Option<f64>,
}

impl Default for ExportOpts {
    fn default() -> Self {
        ExportOpts { preset: "av1".into(), target_mb: None, trim_in: None, trim_out: None }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ExportState {
    /// idle | running | done | error
    pub status: String,
    pub preset: String,
    pub target_mb: Option<f64>,
    pub pass: Option<u32>,
    pub percent: f64,
    pub speed: Option<f64>,
    pub eta_s: Option<f64>,
    pub out_path: Option<String>,
    pub preview_path: Option<String>,
    pub size_bytes: u64,
    pub src_bytes: u64,
    pub duration_s: Option<f64>,
    pub out_duration_s: Option<f64>,
    pub width: i32,
    pub height: i32,
    pub fps: u32,
    pub encode_s: Option<f64>,
    pub error: Option<String>,
    pub has_source: bool,
}

struct Job {
    child: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<AtomicBool>,
}

fn job() -> &'static Mutex<Option<Job>> {
    static J: OnceLock<Mutex<Option<Job>>> = OnceLock::new();
    J.get_or_init(|| Mutex::new(None))
}

pub fn cancel(_app: &AppHandle) {
    if let Some(j) = job().lock().take() {
        j.cancelled.store(true, Ordering::SeqCst);
        if let Some(c) = j.child.lock().as_mut() {
            let _ = c.kill();
        }
    }
}

fn publish(app: Option<&AppHandle>, f: impl FnOnce(&mut ExportState)) {
    let Some(app) = app else { return };
    let st = {
        let mut s = crate::st().lock();
        f(&mut s.export);
        s.export.has_source = s.last_master.is_some();
        s.export.clone()
    };
    let _ = app.emit("export", st);
}

// ───────────────────────── encoder settings ─────────────────────────

/// Audio for the shared file: one AAC-LC track (system + mic mixed). AAC rather than
/// Opus because WhatsApp, X, older iOS and Windows Media Player only promise AAC in MP4.
fn audio_args(kbps: u32) -> Vec<String> {
    vec!["-c:a".into(), "aac".into(), "-b:a".into(), format!("{kbps}k"), "-ar".into(), "48000".into(), "-ac".into(), "2".into()]
}

/// How much of the size budget to hand the encoder: measured overshoot per encoder.
fn fit_margin(preset: &str) -> f64 {
    match preset {
        "h264" => 0.97,
        "av1_fast" if cfg!(target_os = "macos") => 0.95,
        "av1_fast" => 0.92,
        _ => 0.95,
    }
}

/// Video codec args. `kbps` = Some(bitrate) for fit-under-size, else constant quality.
/// Settings come from measured tests on screen content (see docs/COMPRESSION.md).
fn video_args(preset: &str, fps: u32, dur: f64, kbps: Option<u32>, pass: Option<(u32, &Path)>) -> Vec<String> {
    let g = (fps * 10).to_string(); // 10 s GOP: screen content is mostly static (-15% size)
    let mut a: Vec<String> = vec![];
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let pass_args = |a: &mut Vec<String>| {
        if let Some((p, log)) = pass {
            a.extend(["-pass".into(), p.to_string(), "-passlogfile".into(), log.to_string_lossy().into_owned()]);
        }
    };
    // macOS has no hardware AV1 encoder: "AV1 · Fast" = SVT-AV1 at a fast preset.
    let preset = if cfg!(target_os = "macos") && preset == "av1_fast" { "av1_svt_fast" } else { preset };
    match preset {
        "av1_svt_fast" => {
            a.extend(s(&["-c:v", "libsvtav1", "-preset", "10", "-pix_fmt", "yuv420p"]));
            match kbps {
                Some(k) => {
                    a.extend(["-b:v".into(), format!("{k}k")]);
                    pass_args(&mut a);
                }
                None => a.extend(s(&["-crf", "36"])),
            }
            a.extend(s(&["-svtav1-params", "tune=0:scm=1:film-grain=0"]));
        }
        "av1_fast" => {
            a.extend(s(&["-pix_fmt", "yuv420p", "-c:v", "av1_nvenc", "-preset", "p7", "-tune", "hq", "-multipass", "fullres",
                "-rc-lookahead", "32", "-spatial-aq", "1", "-temporal-aq", "1", "-rc", "vbr"]));
            match kbps {
                Some(k) => a.extend(["-b:v".into(), format!("{k}k"), "-maxrate".into(), format!("{}k", k * 3 / 2), "-bufsize".into(), format!("{}k", k * 2)]),
                None => a.extend(s(&["-cq", "34", "-b:v", "0"])),
            }
        }
        "h264" => {
            // tune=animation measured best for text/UI (stillimage was worse on luma)
            a.extend(s(&["-c:v", "libx264", "-preset", "slow", "-tune", "animation", "-profile:v", "high", "-pix_fmt", "yuv420p"]));
            match kbps {
                Some(k) => {
                    a.extend(["-b:v".into(), format!("{k}k")]);
                    pass_args(&mut a);
                }
                None => a.extend(s(&["-crf", "20"])),
            }
        }
        _ => {
            // SVT-AV1, 8-bit 4:2:0 (plays everywhere AV1 does), screen-content mode on.
            // Slower preset for short clips where it is cheap; faster for long recordings.
            let sp = if dur <= 180.0 { "4" } else if dur <= 900.0 { "5" } else { "6" };
            a.extend(s(&["-c:v", "libsvtav1", "-preset", sp, "-pix_fmt", "yuv420p"]));
            match kbps {
                Some(k) => {
                    a.extend(["-b:v".into(), format!("{k}k")]);
                    pass_args(&mut a);
                }
                None => a.extend(s(&["-crf", "34"])),
            }
            a.extend(s(&["-svtav1-params", "tune=0:scm=1:film-grain=0"]));
        }
    }
    a.extend(["-g".into(), g]);
    a
}

// ───────────────────────── run ─────────────────────────

pub fn start(app: &AppHandle, m: Master, o: ExportOpts) {
    cancel(app);
    let child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let cancelled = Arc::new(AtomicBool::new(false));
    *job().lock() = Some(Job { child: child.clone(), cancelled: cancelled.clone() });

    publish(Some(app), |e| {
        *e = ExportState {
            status: "running".into(),
            preset: o.preset.clone(),
            target_mb: o.target_mb,
            duration_s: Some(m.duration_s),
            src_bytes: m.size_bytes,
            width: m.width,
            height: m.height,
            fps: m.fps,
            preview_path: e.preview_path.clone(),
            ..Default::default()
        };
    });

    let app = app.clone();
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let res = run(Some(&app), &m, &o, &child, &cancelled);
        if cancelled.load(Ordering::SeqCst) {
            publish(Some(&app), |e| {
                e.status = if e.out_path.is_some() { "done".into() } else { "idle".into() };
            });
            return;
        }
        match res {
            Ok((path, out_dur)) => {
                let size = path.metadata().map(|x| x.len()).unwrap_or(0);
                let p = path.to_string_lossy().into_owned();
                publish(Some(&app), |e| {
                    e.status = "done".into();
                    e.percent = 100.0;
                    e.size_bytes = size;
                    e.out_path = Some(p.clone());
                    e.preview_path = Some(p.clone());
                    e.out_duration_s = Some(out_dur);
                    e.encode_s = Some(t0.elapsed().as_secs_f64());
                });
            }
            Err(err) => publish(Some(&app), |e| {
                e.status = "error".into();
                e.error = Some(err);
            }),
        }
    });
}

fn out_name(m: &Master, o: &ExportOpts) -> PathBuf {
    let tag = match o.preset.as_str() {
        "h264" => "_h264",
        "av1_fast" => "_fast",
        _ => "",
    };
    let fit = o
        .target_mb
        .map(|mb| if mb.fract() == 0.0 { format!("_{}MB", mb as i64) } else { format!("_{mb:.1}MB") })
        .unwrap_or_default();
    let base = paths::videos_dir();
    let mut p = base.join(format!("{}{tag}{fit}.mp4", m.stem));
    let mut i = 2;
    while p.exists() {
        p = base.join(format!("{}{tag}{fit}_{i}.mp4", m.stem));
        i += 1;
    }
    p
}

fn run(
    app: Option<&AppHandle>,
    m: &Master,
    o: &ExportOpts,
    child_slot: &Arc<Mutex<Option<Child>>>,
    cancelled: &Arc<AtomicBool>,
) -> Result<(PathBuf, f64), String> {
    let t_in = o.trim_in.unwrap_or(0.0).max(0.0);
    let t_out = o.trim_out.unwrap_or(m.duration_s).min(m.duration_s);
    let dur = (t_out - t_in).max(0.1);
    let out = out_name(m, o);
    let tmp = out.with_extension("part.mp4");

    // Input + trim (input-side seek is frame-accurate when re-encoding)
    let mut input: Vec<String> = vec!["-hide_banner".into(), "-y".into()];
    if t_in > 0.0 {
        input.extend(["-ss".into(), format!("{t_in:.3}")]);
    }
    input.extend(["-i".into(), m.path.to_string_lossy().into_owned(), "-t".into(), format!("{dur:.3}")]);

    // Audio: mix system + mic into one track without halving volume
    let mut maps: Vec<String> = vec!["-map".into(), "0:v:0".into()];
    let mut filt: Vec<String> = vec![];
    match (m.has_sys, m.has_mic) {
        (true, true) => {
            filt.extend(["-filter_complex".into(), "[0:a:0]aresample=48000,aformat=channel_layouts=stereo[s];[0:a:1]aresample=48000,aformat=channel_layouts=stereo[m];[s][m]amix=inputs=2:duration=longest:normalize=0,alimiter=limit=0.98[a]".into()]);
            maps.extend(["-map".into(), "[a]".into()]);
        }
        (true, false) | (false, true) => maps.extend(["-map".into(), "0:a:0".into()]),
        _ => {}
    }
    let has_audio = m.has_sys || m.has_mic;

    // Fit-under-size budget: total bits * margin / duration − audio
    let mut a_kbps: u32 = 160;
    let fit_kbps = o.target_mb.filter(|v| *v > 0.0).map(|mb| {
        let total_kbps = mb * 1_000_000.0 * 8.0 * fit_margin(&o.preset) / dur / 1000.0;
        a_kbps = if !has_audio { 0 } else if total_kbps - 128.0 < 1000.0 { 96 } else { 128 };
        ((total_kbps - a_kbps as f64).max(60.0)) as u32
    });
    let two_pass = fit_kbps.is_some() && (o.preset != "av1_fast" || cfg!(target_os = "macos"));
    let log = std::env::temp_dir().join(format!("neoncap_2pass_{}", std::process::id()));

    let mut attempt_kbps = fit_kbps;
    for attempt in 0..3 {
        let passes: Vec<Option<u32>> = if two_pass { vec![Some(1), Some(2)] } else { vec![None] };
        for (pi, pass) in passes.iter().enumerate() {
            if cancelled.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }
            publish(app, |e| {
                e.pass = if two_pass { Some(pi as u32 + 1) } else { None };
                e.percent = 0.0;
            });
            let mut args = input.clone();
            args.extend(filt.clone());
            args.extend(maps.clone());
            args.extend(video_args(&o.preset, m.fps, dur, attempt_kbps, pass.map(|p| (p, log.as_path()))));
            if *pass == Some(1) {
                args.extend(["-an".into(), "-f".into(), "null".into(), (if cfg!(windows) { "NUL" } else { "/dev/null" }).into()]);
            } else {
                if has_audio {
                    args.extend(audio_args(a_kbps));
                }
                args.extend(["-movflags".into(), "+faststart".into(), "-progress".into(), "pipe:1".into(), "-nostats".into()]);
                args.push(tmp.to_string_lossy().into_owned());
            }
            if *pass == Some(1) {
                args.splice(2..2, ["-progress".to_string(), "pipe:1".to_string(), "-nostats".to_string()]);
            }
            run_ffmpeg(app, &args, dur, child_slot, cancelled, two_pass, pi)?;
        }
        // Fit-under-size: verify and retry tighter if the encoder overshot
        let size = tmp.metadata().map(|x| x.len()).unwrap_or(0);
        if let (Some(mb), Some(k)) = (o.target_mb, attempt_kbps) {
            let limit = (mb * 1_000_000.0) as u64;
            if size > limit && attempt < 2 {
                let ratio = limit as f64 / size as f64;
                attempt_kbps = Some(((k as f64) * ratio * 0.98).max(40.0) as u32);
                continue;
            }
        }
        break;
    }
    for ext in ["", "-0.log", "-0.log.mbtree", ".log"] {
        let _ = std::fs::remove_file(format!("{}{}", log.to_string_lossy(), ext));
    }
    let _ = std::fs::remove_file(&out);
    std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
    let d = probe_duration(&out);
    Ok((out, if d > 0.0 { d } else { dur }))
}

fn run_ffmpeg(
    app: Option<&AppHandle>,
    args: &[String],
    dur: f64,
    child_slot: &Arc<Mutex<Option<Child>>>,
    cancelled: &Arc<AtomicBool>,
    two_pass: bool,
    pass_idx: usize,
) -> Result<(), String> {
    let mut child = cmd(paths::ffmpeg())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run ffmpeg: {e}"))?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    *child_slot.lock() = Some(child);

    let err_tail = Arc::new(Mutex::new(Vec::<String>::new()));
    let et = err_tail.clone();
    let errt = std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut v = et.lock();
            v.push(line);
            if v.len() > 40 {
                v.remove(0);
            }
        }
    });

    let started = Instant::now();
    let mut last_emit = Instant::now() - std::time::Duration::from_secs(1);
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(v) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")) {
            if let Ok(us) = v.trim().parse::<f64>() {
                let t = (us / 1e6).max(0.0);
                let frac = (t / dur).clamp(0.0, 1.0);
                let overall = if two_pass { (pass_idx as f64 + frac) / 2.0 } else { frac };
                if last_emit.elapsed().as_millis() > 200 {
                    last_emit = Instant::now();
                    let el = started.elapsed().as_secs_f64();
                    let speed = if el > 0.3 { Some(t / el) } else { None };
                    let eta = speed.filter(|s| *s > 0.0).map(|s| {
                        let left_this = (dur - t) / s;
                        left_this + if two_pass && pass_idx == 0 { dur / s } else { 0.0 }
                    });
                    publish(app, |e| {
                        e.percent = overall * 100.0;
                        e.speed = speed;
                        e.eta_s = eta;
                    });
                }
            }
        }
    }
    // Poll instead of wait() so cancel() can grab the lock and kill the process.
    let status = loop {
        let st = match child_slot.lock().as_mut() {
            Some(c) => c.try_wait(),
            None => break None,
        };
        match st {
            Ok(Some(s)) => break Some(Ok(s)),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(e) => break Some(Err(e)),
        }
    };
    let _ = errt.join();
    *child_slot.lock() = None;
    if cancelled.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    match status {
        Some(Ok(s)) if s.success() => Ok(()),
        _ => {
            let t = err_tail.lock();
            let lines: Vec<&String> = t.iter().filter(|l| !l.trim().is_empty()).collect();
            Err(lines[lines.len().saturating_sub(6)..].iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n"))
        }
    }
}

/// Blocking export without UI (used by `--selftest`). Returns (path, seconds, bytes).
pub fn run_headless(m: &Master, o: &ExportOpts) -> Result<(PathBuf, f64, u64), String> {
    let child = Arc::new(Mutex::new(None));
    let cancelled = Arc::new(AtomicBool::new(false));
    let t0 = Instant::now();
    let (p, _) = run(None, m, o, &child, &cancelled)?;
    let size = p.metadata().map(|x| x.len()).unwrap_or(0);
    Ok((p, t0.elapsed().as_secs_f64(), size))
}
