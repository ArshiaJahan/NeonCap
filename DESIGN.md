# NEONCAP — design decisions (locked 2026-12-09)

Free, open-source screen recorder. Windows first, then Linux and macOS.

## Stack
- Tauri v2 with a Rust backend and an HTML/CSS/JS UI.
- License: GPL-3.0.
- FFmpeg (GPL build) is bundled with the app.

## Capture (Windows v1)
- Sources: a region inside a single monitor, a picked window, or a full monitor.
- Video encoder: GPU (NVENC, falling back to QSV, AMF, then x264).
- Intermediate: a near-lossless HEVC MKV, which is crash-safe.
- Audio: system loopback and microphone are captured separately in the intermediate.
- Frame rate: 30 or 60 fps, set by a toggle on the sidebar.
- Cursor: captured by default.
- Pause and resume: recording is split into segments, which are concatenated on export.

## Export ("easy to share without losing quality")
- On Stop, the default export starts automatically: AV1 (SVT-AV1) in an MP4 with one mixed Opus audio track.
- The "Fast" toggle uses av1_nvenc. The "Max compatibility" preset is H.264 + AAC MP4.
- After export: show the file size, Open folder, Copy file, and Re-export…
- Re-export offers trim (in/out), preset choice, and fit-under-size (Discord 10 MB, email 25 MB, custom), done with two-pass bitrate math.

## UI
- Always-on-top sidebar, docked to the left or right screen edge.
- The sidebar collapses to a thin neon strip and is excluded from capture (WDA_EXCLUDEFROMCAPTURE).
- Controls: record, stop, pause, system-audio tick, mic tick, region select, window pick, screenshot, 30/60 toggle.
- Region selector: a neon wireframe box. It stays visible while recording but is excluded from the video.
- Screenshot: a PNG saved to Pictures\NEONCAP and also copied to the clipboard.
- Videos are saved to Videos\NEONCAP.
- Global hotkeys (configurable):
  - Ctrl+Shift+R: record/stop
  - Ctrl+Shift+P: pause
  - Ctrl+Shift+S: screenshot
- Theme: futuristic techno/industrial. Electric cyan #00F0FF borders, hot magenta for recording/alert states, gunmetal and carbon panels, neon glow.

## Art
- Made with ComfyUI via C:\comfykit.
- Ming 0.2 design: app icon and logo.
- FLUX 3 Klein: textures and splash art.
- BiRefNet: cutouts.

## Process
- No git commits or pushes until the user asks and names the repo.
