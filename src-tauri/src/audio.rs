//! WASAPI capture of system audio (loopback) and microphone to float WAV.
//! Gaps (loopback sends no packets while nothing plays) are zero-filled from packet
//! QPC timestamps, so file position always equals wall-clock time since `start_qpc`.

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread::JoinHandle;
    use wasapi::*;
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

    pub const RATE: u64 = 48_000;

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Source {
        System,
        Mic,
    }

    pub fn qpc_100ns() -> u64 {
        let (mut c, mut f) = (0i64, 0i64);
        unsafe {
            let _ = QueryPerformanceCounter(&mut c);
            let _ = QueryPerformanceFrequency(&mut f);
        }
        (c as u128 * 10_000_000 / f.max(1) as u128) as u64
    }

    pub struct AudioRec {
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<Result<u64, String>>>,
        /// QPC (100 ns) of sample 0 in the WAV
        pub start_qpc: u64,
        pub path: PathBuf,
    }

    impl AudioRec {
        pub fn start(src: Source, path: PathBuf) -> Result<AudioRec, String> {
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, rx) = mpsc::channel::<Result<u64, String>>();
            let stop2 = stop.clone();
            let p2 = path.clone();
            let handle = std::thread::Builder::new()
                .name(format!("audio-{src:?}"))
                .spawn(move || run(src, p2, stop2, tx))
                .map_err(|e| e.to_string())?;
            match rx.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(Ok(start_qpc)) => Ok(AudioRec { stop, handle: Some(handle), start_qpc, path }),
                Ok(Err(e)) => {
                    let _ = handle.join();
                    Err(e)
                }
                Err(_) => {
                    stop.store(true, Ordering::SeqCst);
                    Err(format!("{src:?} audio device did not start"))
                }
            }
        }

        /// Stop, pad to "now", finalize. Returns frames written.
        pub fn stop(mut self) -> Result<u64, String> {
            self.stop.store(true, Ordering::SeqCst);
            match self.handle.take() {
                Some(h) => h.join().map_err(|_| "audio thread panicked".to_string())?,
                None => Ok(0),
            }
        }
    }

    impl Drop for AudioRec {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
        }
    }

    fn run(
        src: Source,
        path: PathBuf,
        stop: Arc<AtomicBool>,
        ready: mpsc::Sender<Result<u64, String>>,
    ) -> Result<u64, String> {
        let setup = || -> Result<_, Box<dyn std::error::Error>> {
            let _ = initialize_mta();
            let dir = match src {
                Source::System => Direction::Render,
                Source::Mic => Direction::Capture,
            };
            let dev = DeviceEnumerator::new()?.get_default_device(dir)?;
            let mut client = dev.get_iaudioclient()?;
            let fmt = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None);
            let (def_period, _) = client.get_device_period()?;
            let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: def_period };
            // Capture direction on a render endpoint => loopback
            client.initialize_client(&fmt, Direction::Capture, mode, None)?;
            let ev = client.set_get_eventhandle()?;
            let cap = client.get_audiocaptureclient()?;
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: RATE as u32,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let wav = hound::WavWriter::create(&path, spec)?;
            Ok((client, ev, cap, wav))
        };
        let (client, ev, cap, mut wav) = match setup() {
            Ok(v) => v,
            Err(e) => {
                let msg = format!("{} unavailable: {e}", if src == Source::Mic { "Microphone" } else { "System audio" });
                let _ = ready.send(Err(msg.clone()));
                return Err(msg);
            }
        };
        const BPF: usize = 8; // 2ch * f32
        let mut buf = vec![0u8; BPF * RATE as usize];
        let mut written: u64 = 0;
        let start_qpc = qpc_100ns();
        if let Err(e) = client.start_stream() {
            let _ = ready.send(Err(e.to_string()));
            return Err(e.to_string());
        }
        let _ = ready.send(Ok(start_qpc));
        let to_frame = |ts: u64| (ts.saturating_sub(start_qpc) as u128 * RATE as u128 / 10_000_000) as u64;
        let pad = |wav: &mut hound::WavWriter<_>, written: &mut u64, upto: u64| -> Result<(), String> {
            while *written < upto {
                wav.write_sample(0f32).map_err(|e| e.to_string())?;
                wav.write_sample(0f32).map_err(|e| e.to_string())?;
                *written += 1;
            }
            Ok(())
        };
        let mut result = Ok(());
        'outer: while !stop.load(Ordering::SeqCst) {
            let _ = ev.wait_for_event(20);
            loop {
                let n = match cap.get_next_packet_size() {
                    Ok(n) => n.unwrap_or(0),
                    Err(e) => {
                        result = Err(e.to_string());
                        break 'outer;
                    }
                };
                if n == 0 {
                    break;
                }
                let (frames, info) = match cap.read_from_device(&mut buf) {
                    Ok(v) => v,
                    Err(e) => {
                        result = Err(e.to_string());
                        break 'outer;
                    }
                };
                if frames == 0 {
                    break;
                }
                let pos = to_frame(info.timestamp);
                if pos > written + RATE / 200 {
                    pad(&mut wav, &mut written, pos)?;
                }
                let silent = info.flags.silent;
                for s in buf[..frames as usize * BPF].chunks_exact(4) {
                    let v = if silent { 0.0 } else { f32::from_le_bytes([s[0], s[1], s[2], s[3]]) };
                    wav.write_sample(v).map_err(|e| e.to_string())?;
                }
                written += frames as u64;
            }
        }
        let _ = client.stop_stream();
        let end = to_frame(qpc_100ns());
        pad(&mut wav, &mut written, end)?;
        wav.finalize().map_err(|e| e.to_string())?;
        result.map(|_| written)
    }
}
