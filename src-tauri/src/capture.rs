//! Recording engine (Windows): ffmpeg ddagrab → GPU HEVC master segments + WASAPI WAVs.
//! Pause = close the current segment; resume = open a new one. Stop = stitch segments into
//! one master MKV (video copy + FLAC system/mic tracks) for the share export.

use crate::audio::{self, AudioRec, Source};
use crate::{paths, win, Opts};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Target {
    /// "region" | "window" | "screen"
    pub kind: String,
    /// index into win::monitors()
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
    let mut c = Command::new(program);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

// ───────────────────────── DXGI output mapping ─────────────────────────

#[derive(Debug, Clone)]
struct DxgiOut {
    adapter: u32,
    output: u32,
    vendor: u32,
}

/// ddagrab's output_idx is per adapter; find (adapter, output) by GDI device name.
fn dxgi_output(device: &str) -> Option<DxgiOut> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    unsafe {
        let f: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut a = 0;
        while let Ok(ad) = f.EnumAdapters1(a) {
            let vendor = ad.GetDesc1().map(|d| d.VendorId).unwrap_or(0);
            let mut o = 0;
            while let Ok(out) = ad.EnumOutputs(o) {
                if let Ok(od) = out.GetDesc() {
                    let name = String::from_utf16_lossy(&od.DeviceName);
                    if name.trim_end_matches('\0').eq_ignore_ascii_case(device) {
                        return Some(DxgiOut { adapter: a, output: o, vendor });
                    }
                }
                o += 1;
            }
            a += 1;
        }
    }
    None
}

// ───────────────────────── encoder selection ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Enc {
    /// ddagrab D3D11 frames straight into NVENC (display driven by NVIDIA)
    NvencDirect,
    /// download to system memory, then NVENC (hybrid laptops: display on iGPU)
    NvencDl,
    /// zero-copy map into Intel QSV
    Qsv,
    /// download then AMD AMF
    Amf,
    /// CPU fallback
    X264,
}

const ENC_ORDER: [Enc; 5] = [Enc::NvencDirect, Enc::NvencDl, Enc::Qsv, Enc::Amf, Enc::X264];

fn enc_cache() -> &'static Mutex<HashMap<u32, Enc>> {
    static C: OnceLock<Mutex<HashMap<u32, Enc>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Full ffmpeg argv for capturing `t` with encoder `enc` into `out`.
fn video_args(enc: Enc, d: &DxgiOut, t: &Target, fps: u32, out: &Path, frames: Option<u32>) -> Vec<String> {
    // verbose: the fps filter logs "Set first pts" when the first captured frame arrives,
    // which is our A/V sync anchor (measured ~120 ms earlier than the "Output #0" header).
    let mut a: Vec<String> = vec!["-hide_banner".into(), "-v".into(), "verbose".into(), "-y".into()];
    let needs_dev = d.adapter != 0;
    if needs_dev {
        a.extend(["-init_hw_device".into(), format!("d3d11va=dx:{}", d.adapter), "-filter_hw_device".into(), "dx".into()]);
    }
    let grab = format!(
        "ddagrab=output_idx={}:framerate={}:offset_x={}:offset_y={}:video_size={}x{}:draw_mouse=1",
        d.output, fps, t.x, t.y, t.w, t.h
    );
    // fps=N after the grab: ddagrab alone only emits frames on screen updates (~52 fps measured);
    // the fps filter duplicates frames to a steady cadence.
    let chain = match enc {
        Enc::NvencDirect => format!("{grab},fps={fps}"),
        Enc::NvencDl if needs_dev => format!("{grab},hwdownload,format=bgra,fps={fps},hwupload_cuda"),
        Enc::NvencDl | Enc::Amf => format!("{grab},hwdownload,format=bgra,fps={fps}"),
        Enc::Qsv => format!("{grab},fps={fps},hwmap=derive_device=qsv,format=qsv"),
        Enc::X264 => format!("{grab},hwdownload,format=bgra,fps={fps},format=yuv420p"),
    };
    a.extend(["-filter_complex".into(), format!("{chain}[v]"), "-map".into(), "[v]".into()]);
    // Near-lossless master. Bitrate is irrelevant here; the export pass does the squeezing.
    let gop = (fps * 2).to_string();
    let enc_args: Vec<&str> = match enc {
        Enc::NvencDirect | Enc::NvencDl => vec![
            "-c:v", "hevc_nvenc", "-preset", "p4", "-tune", "hq", "-rc", "constqp", "-qp", "16", "-bf", "0",
        ],
        Enc::Qsv => vec!["-c:v", "hevc_qsv", "-preset", "faster", "-global_quality", "18"],
        Enc::Amf => vec!["-c:v", "hevc_amf", "-quality", "speed", "-rc", "cqp", "-qp_i", "17", "-qp_p", "17"],
        Enc::X264 => vec!["-c:v", "libx264", "-preset", "ultrafast", "-crf", "15", "-tune", "zerolatency"],
    };
    a.extend(enc_args.into_iter().map(String::from));
    a.extend(["-g".into(), gop]);
    if let Some(n) = frames {
        a.extend(["-frames:v".into(), n.to_string()]);
    }
    a.extend(["-f".into(), "matroska".into(), out.to_string_lossy().into_owned()]);
    a
}

fn probe_encoder(d: &DxgiOut, t: &Target) -> Result<Enc, String> {
    if let Some(e) = enc_cache().lock().get(&d.adapter) {
        return Ok(*e);
    }
    let tmp = std::env::temp_dir().join(format!("neoncap_probe_{}.mkv", std::process::id()));
    // Probe on a small region of the same output to stay quick
    let pt = Target { x: 0, y: 0, w: t.w.min(256) / 2 * 2, h: t.h.min(256) / 2 * 2, ..t.clone() };
    let mut last_err = String::new();
    for enc in ENC_ORDER {
        if enc == Enc::NvencDirect && d.vendor != 0x10DE {
            continue; // only when NVIDIA owns the display
        }
        let out = cmd(paths::ffmpeg())
            .args(video_args(enc, d, &pt, 30, &tmp, Some(3)))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output();
        match out {
            Ok(o) if o.status.success() && tmp.metadata().map(|m| m.len() > 0).unwrap_or(false) => {
                let _ = std::fs::remove_file(&tmp);
                enc_cache().lock().insert(d.adapter, enc);
                return Ok(enc);
            }
            Ok(o) => last_err = tail(&String::from_utf8_lossy(&o.stderr), 4),
            Err(e) => {
                return Err(format!("ffmpeg not found ({e}). Put ffmpeg.exe next to NEONCAP or on PATH."));
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(format!("no working video encoder: {last_err}"))
}

/// Warm the encoder cache for the primary display so the first Record is instant.
pub fn warm_up() {
    std::thread::spawn(|| {
        if let Some(m) = win::monitors().into_iter().find(|m| m.primary) {
            if let Some(d) = dxgi_output(&m.device) {
                let t = Target { kind: "screen".into(), monitor: m.index, x: 0, y: 0, w: 256, h: 256, label: String::new(), hwnd: 0 };
                let _ = probe_encoder(&d, &t);
            }
        }
    });
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

// ───────────────────────── segments ─────────────────────────

struct Running {
    child: Child,
    video: PathBuf,
    sys: Option<AudioRec>,
    mic: Option<AudioRec>,
    video_qpc: Arc<AtomicU64>,
    log: Arc<Mutex<Vec<String>>>,
}

struct Seg {
    video: PathBuf,
    video_qpc: u64,
    sys: Option<(PathBuf, u64)>,
    mic: Option<(PathBuf, u64)>,
}

pub struct Recorder {
    dir: PathBuf,
    stem: String,
    target: Target,
    fps: u32,
    want_sys: bool,
    want_mic: bool,
    dxgi: DxgiOut,
    enc: Enc,
    segs: Vec<Seg>,
    cur: Option<Running>,
}

impl Recorder {
    pub fn start(t: &Target, o: &Opts) -> Result<Recorder, String> {
        let mons = win::monitors();
        let m = mons.iter().find(|m| m.index == t.monitor).ok_or("display not found")?;
        let dxgi = dxgi_output(&m.device).ok_or_else(|| format!("{} is not available for capture", m.device))?;
        let enc = probe_encoder(&dxgi, t)?;
        let stem = format!("NEONCAP_{}", paths::stamp());
        let dir = paths::masters_dir().join(&stem);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut r = Recorder {
            dir,
            stem,
            target: t.clone(),
            fps: o.fps,
            want_sys: o.sys_audio,
            want_mic: o.mic,
            dxgi,
            enc,
            segs: vec![],
            cur: None,
        };
        r.open_segment()?;
        Ok(r)
    }

    fn open_segment(&mut self) -> Result<(), String> {
        let n = self.segs.len();
        let video = self.dir.join(format!("seg{n:03}.mkv"));
        // Audio first: it is quick to start and its WAV is padded/trimmed to the video clock.
        let sys = if self.want_sys { AudioRec::start(Source::System, self.dir.join(format!("seg{n:03}_sys.wav"))).ok() } else { None };
        let mic = if self.want_mic { AudioRec::start(Source::Mic, self.dir.join(format!("seg{n:03}_mic.wav"))).ok() } else { None };

        let mut child = cmd(paths::ffmpeg())
            .args(video_args(self.enc, &self.dxgi, &self.target, self.fps, &video, None))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not run ffmpeg: {e}"))?;
        let video_qpc = Arc::new(AtomicU64::new(0));
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        {
            let stderr = child.stderr.take().unwrap();
            let (q, l) = (video_qpc.clone(), log.clone());
            std::thread::spawn(move || {
                // ffmpeg writes progress with \r; split on both.
                let mut rd = BufReader::new(stderr);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match rd.read_until(b'\r', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            for line in String::from_utf8_lossy(&buf).split('\n') {
                                let line = line.trim();
                                if line.is_empty() {
                                    continue;
                                }
                                // First captured frame reached the fps filter = video t=0.
                                // Fallbacks in case a future ffmpeg changes that log line.
                                if q.load(Ordering::SeqCst) == 0
                                    && (line.contains("Set first pts") || line.starts_with("Output #0") || line.starts_with("frame="))
                                {
                                    q.store(audio::qpc_100ns(), Ordering::SeqCst);
                                }
                                let mut l = l.lock();
                                l.push(line.to_string());
                                if l.len() > 60 {
                                    l.remove(0);
                                }
                            }
                        }
                    }
                }
            });
        }
        // Wait for the first frame (or failure)
        let t0 = Instant::now();
        loop {
            if video_qpc.load(Ordering::SeqCst) != 0 {
                break;
            }
            if let Ok(Some(st)) = child.try_wait() {
                let msg = tail(&log.lock().join("\n"), 5);
                if let Some(a) = sys { let _ = a.stop(); }
                if let Some(a) = mic { let _ = a.stop(); }
                return Err(format!("ffmpeg exited ({st}): {msg}"));
            }
            if t0.elapsed() > Duration::from_secs(10) {
                let _ = child.kill();
                return Err("capture did not start within 10 s".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.cur = Some(Running { child, video, sys, mic, video_qpc, log });
        Ok(())
    }

    fn close_segment(&mut self) -> Result<(), String> {
        let Some(mut r) = self.cur.take() else { return Ok(()) };
        if let Some(mut si) = r.child.stdin.take() {
            let _ = si.write_all(b"q");
            let _ = si.flush();
        }
        let t0 = Instant::now();
        let status = loop {
            if let Ok(Some(st)) = r.child.try_wait() {
                break Some(st);
            }
            if t0.elapsed() > Duration::from_secs(8) {
                let _ = r.child.kill();
                break None;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let sys = r.sys.take().and_then(|a| {
            let (p, q) = (a.path.clone(), a.start_qpc);
            a.stop().ok().map(|_| (p, q))
        });
        let mic = r.mic.take().and_then(|a| {
            let (p, q) = (a.path.clone(), a.start_qpc);
            a.stop().ok().map(|_| (p, q))
        });
        if status.is_none() {
            let msg = tail(&r.log.lock().join("\n"), 4);
            if !r.video.exists() {
                return Err(format!("capture failed: {msg}"));
            }
        }
        self.segs.push(Seg { video: r.video, video_qpc: r.video_qpc.load(Ordering::SeqCst), sys, mic });
        Ok(())
    }

    pub fn pause(&mut self) -> Result<(), String> {
        self.close_segment()
    }

    pub fn resume(&mut self) -> Result<(), String> {
        if self.cur.is_none() {
            self.open_segment()?;
        }
        Ok(())
    }

    /// Finish recording and build the master file.
    pub fn stop(mut self) -> Result<Master, String> {
        self.close_segment()?;
        if self.segs.is_empty() {
            return Err("nothing was recorded".into());
        }
        build_master(&self)
    }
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

fn build_master(r: &Recorder) -> Result<Master, String> {
    let durs: Vec<f64> = r.segs.iter().map(|s| probe_duration(&s.video)).collect();
    let total: f64 = durs.iter().sum();
    if total <= 0.05 {
        return Err("recording is empty".into());
    }
    let list = r.dir.join("segments.txt");
    let mut txt = String::new();
    for s in &r.segs {
        txt.push_str(&format!("file '{}'\n", s.video.to_string_lossy().replace('\\', "/").replace('\'', "'\\''")));
    }
    std::fs::write(&list, txt).map_err(|e| e.to_string())?;

    let has_sys = r.segs.iter().any(|s| s.sys.is_some());
    let has_mic = r.segs.iter().any(|s| s.mic.is_some());

    let mut args: Vec<String> = vec!["-hide_banner".into(), "-y".into(), "-f".into(), "concat".into(), "-safe".into(), "0".into(), "-i".into(), list.to_string_lossy().into_owned()];
    let mut filters: Vec<String> = vec![];
    let mut maps: Vec<String> = vec!["-map".into(), "0:v".into()];
    let mut input_idx = 1;
    for (track, want) in [("sys", has_sys), ("mic", has_mic)] {
        if !want {
            continue;
        }
        let mut parts = vec![];
        for (i, s) in r.segs.iter().enumerate() {
            let label = format!("{track}{i}");
            let src = if track == "sys" { &s.sys } else { &s.mic };
            match src {
                Some((wav, aq)) => {
                    args.extend(["-i".into(), wav.to_string_lossy().into_owned()]);
                    // >0: audio began before the first video frame → skip that much audio
                    let off = (s.video_qpc as f64 - *aq as f64) / 1e7;
                    let pre = if off < 0.0 { format!("adelay={}:all=1,", (-off * 1000.0).round() as i64) } else { String::new() };
                    filters.push(format!(
                        "[{input_idx}:a]{pre}atrim=start={:.4}:duration={:.4},asetpts=PTS-STARTPTS,apad=whole_dur={:.4}[{label}]",
                        off.max(0.0),
                        durs[i],
                        durs[i]
                    ));
                    input_idx += 1;
                }
                None => filters.push(format!("aevalsrc=0|0:s=48000:d={:.4}[{label}]", durs[i])),
            }
            parts.push(format!("[{label}]"));
        }
        filters.push(format!("{}concat=n={}:v=0:a=1[{track}]", parts.join(""), parts.len()));
        maps.extend(["-map".into(), format!("[{track}]")]);
    }
    if !filters.is_empty() {
        args.extend(["-filter_complex".into(), filters.join(";")]);
    }
    args.extend(maps);
    args.extend(["-c:v".into(), "copy".into()]);
    if has_sys || has_mic {
        args.extend(["-c:a".into(), "flac".into()]);
        let mut ti = 0;
        if has_sys {
            args.extend([format!("-metadata:s:a:{ti}"), "title=System audio".into()]);
            ti += 1;
        }
        if has_mic {
            args.extend([format!("-metadata:s:a:{ti}"), "title=Microphone".into()]);
        }
    }
    let master = paths::masters_dir().join(format!("{}.mkv", r.stem));
    args.push(master.to_string_lossy().into_owned());
    let out = cmd(paths::ffmpeg()).args(&args).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("could not assemble master: {}", tail(&String::from_utf8_lossy(&out.stderr), 5)));
    }
    let _ = std::fs::remove_dir_all(&r.dir);
    Ok(Master {
        size_bytes: master.metadata().map(|m| m.len()).unwrap_or(0),
        duration_s: probe_duration(&master).max(total),
        path: master,
        width: r.target.w,
        height: r.target.h,
        fps: r.fps,
        has_sys,
        has_mic,
        stem: r.stem.clone(),
    })
}

// ───────────────────────── screenshots ─────────────────────────

pub fn screenshot(t: &Target) -> Result<PathBuf, String> {
    let mons = win::monitors();
    let m = mons.iter().find(|m| m.index == t.monitor).ok_or("display not found")?;
    let xm = xcap::Monitor::all()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|x| x.name().map(|n| n.eq_ignore_ascii_case(&m.device)).unwrap_or(false))
        .ok_or("display not found")?;
    let img = xm
        .capture_region(t.x as u32, t.y as u32, t.w as u32, t.h as u32)
        .map_err(|e| e.to_string())?;
    let path = paths::pictures_dir().join(format!("NEONCAP_{}.png", paths::stamp()));
    let (w, h) = (img.width(), img.height());
    let mut bgra = img.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    // Save PNG (convert back to RGBA view for the encoder)
    let mut rgba = bgra.clone();
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    image::save_buffer(&path, &rgba, w, h, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())?;
    win::copy_bgra_to_clipboard(w, h, &bgra)?;
    Ok(path)
}
