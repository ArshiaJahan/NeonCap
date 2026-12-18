//! macOS recording engine: ffmpeg avfoundation → VideoToolbox HEVC master segments.
//!
//! - Video: "Capture screen N" cropped to the target region, cursor included.
//! - Microphone: captured by the same avfoundation input as the video, so it shares the
//!   video's clock (no manual A/V alignment needed).
//! - System audio: macOS has no built-in loopback; if the free BlackHole driver is installed
//!   it is recorded as a second avfoundation input.
//! - Pause = close the segment; resume = open a new one; stop = stream-copy concat into one MKV
//!   with the same track layout as Windows (video, [System audio], [Microphone]).

use super::{cmd, probe_duration, tail, Master, Target};
use crate::{paths, platform, Opts};
use parking_lot::Mutex;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const PERMISSION_HINT: &str = "Allow NEONCAP in System Settings › Privacy & Security › Screen Recording (and Microphone), then restart it.";

// ───────────────────────── device discovery ─────────────────────────

#[derive(Debug, Clone, Default)]
struct Devices {
    /// (index, name)
    video: Vec<(u32, String)>,
    audio: Vec<(u32, String)>,
}

fn list_devices() -> Result<Devices, String> {
    let out = cmd(paths::ffmpeg())
        .args(["-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""])
        .stdin(Stdio::null())
        .output()
        .map_err(|_| ffmpeg_missing())?;
    let text = String::from_utf8_lossy(&out.stderr);
    let mut d = Devices::default();
    let mut audio = false;
    for line in text.lines() {
        if line.contains("AVFoundation video devices") {
            audio = false;
            continue;
        }
        if line.contains("AVFoundation audio devices") {
            audio = true;
            continue;
        }
        // "[AVFoundation indev @ 0x…] [3] Capture screen 0"
        let Some(rest) = line.rsplit_once("] [").map(|(_, r)| r) else { continue };
        let Some((idx, name)) = rest.split_once("] ") else { continue };
        let Ok(i) = idx.parse::<u32>() else { continue };
        if audio { d.audio.push((i, name.trim().to_string())) } else { d.video.push((i, name.trim().to_string())) }
    }
    Ok(d)
}

fn ffmpeg_missing() -> String {
    "FFmpeg not found. Install it with Homebrew:  brew install ffmpeg  (then restart NEONCAP)".into()
}

fn is_loopback(name: &str) -> bool {
    name.to_ascii_lowercase().contains("blackhole")
}

impl Devices {
    fn screen(&self, monitor: usize) -> Option<u32> {
        let want = format!("Capture screen {monitor}");
        self.video.iter().find(|(_, n)| *n == want).map(|(i, _)| *i)
    }
    /// Default microphone: the first real input (skip loopback / virtual meeting devices).
    fn mic(&self) -> Option<u32> {
        let virt = ["blackhole", "zoomaudio", "teams", "loopback", "soundflower"];
        self.audio
            .iter()
            .find(|(_, n)| !virt.iter().any(|v| n.to_ascii_lowercase().replace(' ', "").contains(v)))
            .map(|(i, _)| *i)
    }
    fn loopback(&self) -> Option<u32> {
        self.audio.iter().find(|(_, n)| is_loopback(n)).map(|(i, _)| *i)
    }
}

// ───────────────────────── encoder selection ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
enum Enc {
    /// Apple Silicon / T2 media engine
    HevcVt,
    H264Vt,
    X264,
}

const ENC_ORDER: [Enc; 3] = [Enc::HevcVt, Enc::H264Vt, Enc::X264];

fn enc_cache() -> &'static Mutex<Option<Enc>> {
    static C: OnceLock<Mutex<Option<Enc>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(None))
}

struct Plan<'a> {
    screen: u32,
    mic: Option<u32>,
    sys: Option<u32>,
    t: &'a Target,
    fps: u32,
}

fn args(enc: Enc, p: &Plan, out: &Path, frames: Option<u32>) -> Vec<String> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    let mut a = s(&["-hide_banner", "-y"]);
    // Input 0: screen (+ microphone on the same clock)
    let audio0 = p.mic.map(|m| m.to_string()).unwrap_or_else(|| "none".into());
    a.extend(s(&["-thread_queue_size", "1024", "-f", "avfoundation", "-capture_cursor", "1", "-pixel_format", "nv12"]));
    a.extend(["-framerate".into(), p.fps.to_string(), "-i".into(), format!("{}:{}", p.screen, audio0)]);
    // Input 1: BlackHole loopback for system audio
    if let Some(sx) = p.sys {
        a.extend(s(&["-thread_queue_size", "1024", "-f", "avfoundation"]));
        a.extend(["-i".into(), format!(":{sx}")]);
    }
    let t = p.t;
    let pix = if enc == Enc::X264 { ",format=yuv420p" } else { "" };
    a.extend([
        "-filter_complex".into(),
        format!("[0:v]crop={}:{}:{}:{},fps={}{pix}[v]", t.w, t.h, t.x, t.y, p.fps),
        "-map".into(),
        "[v]".into(),
    ]);
    // Track order matches Windows masters: System audio first, then Microphone
    if frames.is_none() {
        if p.sys.is_some() {
            a.extend(s(&["-map", "1:a"]));
        }
        if p.mic.is_some() {
            a.extend(s(&["-map", "0:a"]));
        }
    }
    a.extend(match enc {
        Enc::HevcVt => s(&["-c:v", "hevc_videotoolbox", "-q:v", "75", "-realtime", "1", "-tag:v", "hvc1"]),
        Enc::H264Vt => s(&["-c:v", "h264_videotoolbox", "-q:v", "75", "-realtime", "1"]),
        Enc::X264 => s(&["-c:v", "libx264", "-preset", "ultrafast", "-crf", "15", "-tune", "zerolatency"]),
    });
    a.extend(["-g".into(), (p.fps * 2).to_string()]);
    if frames.is_none() && (p.sys.is_some() || p.mic.is_some()) {
        a.extend(s(&["-c:a", "flac", "-ar", "48000", "-ac", "2"]));
    }
    if let Some(n) = frames {
        a.extend(["-frames:v".into(), n.to_string()]);
    }
    a.extend(["-f".into(), "matroska".into(), out.to_string_lossy().into_owned()]);
    a
}

/// How long one encoder probe may run before we give up on it. Three frames of a 256×256
/// capture is a fraction of a second's work, so anything approaching this means no frames
/// are coming at all.
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

fn probe_encoder(screen: u32, t: &Target) -> Result<Enc, String> {
    if let Some(e) = *enc_cache().lock() {
        return Ok(e);
    }
    let tmp = std::env::temp_dir().join(format!("neoncap_probe_{}.mkv", std::process::id()));
    let pt = Target { x: 0, y: 0, w: t.w.min(256) / 2 * 2, h: t.h.min(256) / 2 * 2, ..t.clone() };
    let plan = Plan { screen, mic: None, sys: None, t: &pt, fps: 30 };
    let mut last_err = String::new();
    for enc in ENC_ORDER {
        let mut child = cmd(paths::ffmpeg())
            .args(args(enc, &plan, &tmp, Some(3)))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| ffmpeg_missing())?;
        // Drain stderr on its own thread: a pipe that fills up would block ffmpeg itself.
        let errbuf = Arc::new(Mutex::new(String::new()));
        let drain = child.stderr.take().map(|mut es| {
            let buf = errbuf.clone();
            std::thread::spawn(move || {
                use std::io::Read;
                let mut s = String::new();
                let _ = es.read_to_string(&mut s);
                *buf.lock() = s;
            })
        });
        // Without Screen Recording permission avfoundation delivers no frames AND never exits,
        // so waiting on the child (as `.output()` does) would hang this thread for good and
        // leak the ffmpeg process. Wait against a deadline and kill it instead.
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
                _ => break None,
            }
        };
        let Some(st) = status else {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = drain {
                let _ = h.join();
            }
            let _ = std::fs::remove_file(&tmp);
            // A timeout is the permission, not the encoder, so the other encoders would only
            // stall the same way: report it now rather than after three more timeouts.
            return Err(format!("screen capture timed out: macOS sent no frames in {}s.\n{PERMISSION_HINT}", PROBE_TIMEOUT.as_secs()));
        };
        if let Some(h) = drain {
            let _ = h.join();
        }
        if st.success() && tmp.metadata().map(|m| m.len() > 0).unwrap_or(false) {
            let _ = std::fs::remove_file(&tmp);
            *enc_cache().lock() = Some(enc);
            return Ok(enc);
        }
        last_err = tail(errbuf.lock().as_str(), 3);
    }
    let _ = std::fs::remove_file(&tmp);
    Err(format!("screen capture failed: {last_err}\n{PERMISSION_HINT}"))
}

/// Probe once at startup: this also triggers macOS's Screen Recording permission prompt early.
pub fn warm_up() {
    std::thread::spawn(|| {
        if let Ok(d) = list_devices() {
            if let Some(m) = platform::monitors().into_iter().find(|m| m.primary) {
                if let Some(screen) = d.screen(m.index) {
                    let t = Target { kind: "screen".into(), monitor: m.index, x: 0, y: 0, w: 256, h: 256, label: String::new(), hwnd: 0 };
                    // The sidebar shows this hint when recording is actually attempted; log it
                    // here too so a missing permission is visible without having to hit Record.
                    if let Err(e) = probe_encoder(screen, &t) {
                        eprintln!("NEONCAP warm-up: {e}");
                    }
                }
            }
        }
    });
}

// ───────────────────────── recorder ─────────────────────────

struct Running {
    child: Child,
    path: PathBuf,
    log: Arc<Mutex<Vec<String>>>,
}

pub struct Recorder {
    dir: PathBuf,
    stem: String,
    target: Target,
    fps: u32,
    screen: u32,
    mic: Option<u32>,
    sys: Option<u32>,
    enc: Enc,
    segs: Vec<PathBuf>,
    cur: Option<Running>,
    pub warnings: Vec<String>,
}

impl Recorder {
    pub fn start(t: &Target, o: &Opts) -> Result<Recorder, String> {
        let d = list_devices()?;
        let screen = d.screen(t.monitor).ok_or_else(|| format!("display {} is not available for capture. {PERMISSION_HINT}", t.monitor + 1))?;
        let enc = probe_encoder(screen, t)?;
        let mut warnings = vec![];
        let mic = if o.mic {
            let m = d.mic();
            if m.is_none() {
                warnings.push("No microphone found".to_string());
            }
            m
        } else {
            None
        };
        let sys = if o.sys_audio {
            let s = d.loopback();
            if s.is_none() {
                warnings.push(
                    "System audio needs the free BlackHole driver on macOS (brew install blackhole-2ch). Recording without it.".to_string(),
                );
            }
            s
        } else {
            None
        };
        let stem = format!("NEONCAP_{}", paths::stamp());
        let dir = paths::masters_dir().join(&stem);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut r = Recorder { dir, stem, target: t.clone(), fps: o.fps, screen, mic, sys, enc, segs: vec![], cur: None, warnings };
        r.open_segment()?;
        Ok(r)
    }

    fn open_segment(&mut self) -> Result<(), String> {
        let path = self.dir.join(format!("seg{:03}.mkv", self.segs.len()));
        let plan = Plan { screen: self.screen, mic: self.mic, sys: self.sys, t: &self.target, fps: self.fps };
        let mut child = cmd(paths::ffmpeg())
            .args(args(self.enc, &plan, &path, None))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| ffmpeg_missing())?;
        let started = Arc::new(AtomicBool::new(false));
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        {
            let stderr = child.stderr.take().unwrap();
            let (st, l) = (started.clone(), log.clone());
            std::thread::spawn(move || {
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
                                if line.starts_with("Output #0") || line.starts_with("frame=") {
                                    st.store(true, Ordering::SeqCst);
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
        let t0 = Instant::now();
        while !started.load(Ordering::SeqCst) {
            if let Ok(Some(st)) = child.try_wait() {
                return Err(format!("ffmpeg exited ({st}): {}\n{PERMISSION_HINT}", tail(&log.lock().join("\n"), 4)));
            }
            if t0.elapsed() > Duration::from_secs(10) {
                let _ = child.kill();
                return Err(format!("capture did not start within 10 s. {PERMISSION_HINT}"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.cur = Some(Running { child, path, log });
        Ok(())
    }

    fn close_segment(&mut self) -> Result<(), String> {
        let Some(mut r) = self.cur.take() else { return Ok(()) };
        if let Some(mut si) = r.child.stdin.take() {
            let _ = si.write_all(b"q");
            let _ = si.flush();
        }
        let t0 = Instant::now();
        let ok = loop {
            if let Ok(Some(_)) = r.child.try_wait() {
                break true;
            }
            if t0.elapsed() > Duration::from_secs(8) {
                let _ = r.child.kill();
                break false;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        if !ok && !r.path.exists() {
            return Err(format!("capture failed: {}", tail(&r.log.lock().join("\n"), 4)));
        }
        self.segs.push(r.path);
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

    pub fn stop(mut self) -> Result<Master, String> {
        self.close_segment()?;
        if self.segs.is_empty() {
            return Err("nothing was recorded".into());
        }
        let total: f64 = self.segs.iter().map(|p| probe_duration(p)).sum();
        if total <= 0.05 {
            return Err("recording is empty".into());
        }
        let list = self.dir.join("segments.txt");
        let txt: String = self
            .segs
            .iter()
            .map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\'', "'\\''")))
            .collect();
        std::fs::write(&list, txt).map_err(|e| e.to_string())?;
        let master = paths::masters_dir().join(format!("{}.mkv", self.stem));
        let mut a: Vec<String> = ["-hide_banner", "-y", "-f", "concat", "-safe", "0", "-i"].iter().map(|s| s.to_string()).collect();
        a.push(list.to_string_lossy().into_owned());
        a.extend(["-map", "0", "-c", "copy"].iter().map(|s| s.to_string()));
        let mut ti = 0;
        if self.sys.is_some() {
            a.extend([format!("-metadata:s:a:{ti}"), "title=System audio".into()]);
            ti += 1;
        }
        if self.mic.is_some() {
            a.extend([format!("-metadata:s:a:{ti}"), "title=Microphone".into()]);
        }
        a.push(master.to_string_lossy().into_owned());
        let out = cmd(paths::ffmpeg()).args(&a).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("could not assemble master: {}", tail(&String::from_utf8_lossy(&out.stderr), 5)));
        }
        let _ = std::fs::remove_dir_all(&self.dir);
        Ok(Master {
            size_bytes: master.metadata().map(|m| m.len()).unwrap_or(0),
            duration_s: probe_duration(&master).max(total),
            path: master,
            width: self.target.w,
            height: self.target.h,
            fps: self.fps,
            has_sys: self.sys.is_some(),
            has_mic: self.mic.is_some(),
            stem: self.stem.clone(),
        })
    }
}
