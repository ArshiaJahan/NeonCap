<p align="center">
  <img src="art/logo_wordmark.png" alt="NEONCAP" width="560" />
</p>

<p align="center"><b>Free, open-source screen recorder that makes small files you can share without losing quality.</b><br/>
Windows and macOS (Apple Silicon). Linux next.</p>

<p align="center"><img src="art/splash.png" alt="" width="820" /></p>

---

## Quick start

1. **Download** from [Releases](../../releases/latest):
   - **Windows:** run `NEONCAP_<version>_x64-setup.exe`.
   - **macOS:** open `NEONCAP_<version>_aarch64.dmg` and drag NEONCAP to Applications. Then follow the [macOS setup](#macos-setup) steps below.

   NEONCAP appears as a glowing sidebar in the bottom-right corner, right above the taskbar. Drag it to the left edge if you prefer it there.
2. **Pick what to record.** Press **AREA** and draw a box, **WIN** and click a window, or **SCRN** for a whole display.
3. **Choose audio** with **SYS** (what you hear) and/or **MIC** (your voice).
4. **Press the magenta button** to record. Press it again (or **STOP**) when you're done.
5. **Share.** The export panel pops up with a small AV1 file. Press **COPY FILE** and paste it into Discord, Slack or email.

### The sidebar

<p align="center"><img src="docs/img/quickstart-sidebar.png" alt="Sidebar with every button labelled" width="900" /></p>

| Button | What it does |
|---|---|
| **›** (next to the logo) | Collapses NEONCAP to a thin neon strip on the screen edge; click the strip to bring it back. Drag the logo to dock it on the other side. |
| **AREA** | Draw a capture box (see below). Pressing it again cancels. |
| **WIN** | Click any window to record it. |
| **SCRN** | Record a whole display. |
| Target readout | Shows what will be recorded, for example `Display 1 · 1920×1080`. |
| **SYS** / **MIC** | Record system audio and/or your microphone. Both are mixed into one track in the shared file. |
| **30 / 60 FPS** | Frame rate. 60 for smooth motion, 30 for the smallest files. |
| **● Record** | Start recording. Press it again to stop and export. <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>R</kbd> |
| Timer | Recording time, with paused time excluded. The status line shows **ARMED**, **REC** or **PAUSED**. |
| **PAUSE** | Pause or resume. Paused time is left out of the video. <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd> |
| **STOP** | Finish and export. |
| **SHOT** | Screenshot of the target. Saves a PNG to `Pictures\NEONCAP` and copies it to the clipboard. <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> |
| **FILES** | Opens `Videos\NEONCAP`. |
| **LAST** | Reopens the export panel for your last recording. |
| **GHOST** | Hides NEONCAP from recordings. Remote-desktop tools such as Parsec, RDP and AnyDesk use the same capture method, so leave GHOST **off** when you're controlling the PC remotely or you won't be able to see NEONCAP. NEONCAP switches it off automatically when it detects one of those tools. |
| **QUIT** | Closes NEONCAP. |

### Picking the capture area

<p align="center"><img src="docs/img/quickstart-area.png" alt="Region selector over a desktop with several windows open" width="900" /></p>
<p align="center"><sub>The desktop and app windows shown are a mock-up generated with Codex.</sub></p>

- **Drag** anywhere to draw the box, then drag its edges, corners or middle to adjust it.
- Snap to **720p / 1080p / 1:1 / 9:16** with the dropdown, then press **LOCK** or <kbd>Enter</kbd>.
- Cancel with <kbd>Esc</kbd>, a right-click, the **CANCEL** button, or by pressing AREA again.
- After you lock it, a dashed wireframe marks the area. It turns **magenta** while recording and **amber** while paused. The frame sits just outside the captured area, so it never appears in your video.

### The export panel

<p align="center"><img src="docs/img/quickstart-export.png" alt="Export panel" width="980" /></p>

When you stop recording, NEONCAP turns its near-lossless master into a small MP4 and shows:

- **COPY FILE** puts the file on the clipboard, ready to paste into a chat or email.
- **SHOW IN FOLDER** (opens Explorer or Finder with the file selected) and **PLAY**.
- **FOLDER** (top right, always visible) opens your recordings folder at any time, even while an export is running.
- **RE-EXPORT…** opens the options:
  - **TRIM** the start and end with the magenta handles.
  - **PRESET:**
    - **AV1 · Quality** (default, smallest file).
    - **AV1 · Fast** (GPU, near-instant).
    - **H.264 · Compatible** (plays everywhere, including WhatsApp, X and older iPhones and Macs).
  - **FIT UNDER SIZE:** 10 MB (Discord), 25 MB (email), 50 MB or a custom size.

### macOS setup

1. **FFmpeg:** install it once with [Homebrew](https://brew.sh) by running `brew install ffmpeg`. NEONCAP finds it automatically.
2. **Permissions:** on first record, allow NEONCAP under System Settings › Privacy & Security › **Screen Recording** and **Microphone**, then restart NEONCAP.
3. **System audio (optional):** macOS has no built-in way to record what you hear. Install the free BlackHole driver with `brew install blackhole-2ch`. Then, in **Audio MIDI Setup**, create a *Multi-Output Device* that combines your speakers and BlackHole, and set it as your sound output. NEONCAP records BlackHole when **SYS** is on.
4. **Hotkeys:** <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>R</kbd> / <kbd>P</kbd> / <kbd>S</kbd>, the same as on Windows.
5. **AV1 · Fast:** Macs have no hardware AV1 encoder, so this preset uses a fast SVT-AV1 setting.

---

## Works with the other Neon apps

The NeonTools apps can see each other's windows and arrange themselves so they never overlap. Nothing needs setting up.

- **NEONREMEMBER** and **NEONCAP** sit in the **bottom-right corner, right above the taskbar**, stacked on top of each other. Whichever you opened first sits at the bottom. Close one and the others slide down. If the screen is too short for both, the newer one gets a little shorter, or moves into a second column.
- **NEONCLIPBOARD** docks to its edge right beside that corner stack.
- **Big windows** (NEONTASKS, NEONWORKSPACE, NEONDISK) keep out of the space those panels use. The maximize button fills only the free area, and a window that had to shrink grows back when a panel closes. Drop one next to another Neon window and it snaps alongside.
- If you have Windows' **Text size** setting enlarged, the narrow panels zoom their contents to fit instead of cutting text off.

<p align="center"><img src="docs/img/neon-docking.png" alt="Neon apps docked together: corner stack, clipboard beside it, big window making room" width="980" /></p>

## Why the files are small

NEONCAP records a near-lossless HEVC master on your GPU, then re-encodes it with **SVT-AV1** using screen-content tools and a long keyframe interval. On a test clip of code, UI and motion, that came out **about 54% smaller than H.264 at the same quality**. Audio is AAC so the file plays in every app. Measured settings, size-targeting maths and the AV1 compatibility table are in [docs/COMPRESSION.md](docs/COMPRESSION.md).

## How it works

| Stage | Technology |
|---|---|
| UI | Tauri v2 (Rust + HTML/CSS) |
| Video capture (Windows) | FFmpeg `ddagrab` (Desktop Duplication). The encoder is chosen automatically: NVENC zero-copy, then NVENC, Intel QSV, AMD AMF, and finally x264 |
| Video capture (macOS) | FFmpeg `avfoundation` screen capture → VideoToolbox HEVC (x264 fallback) |
| Audio capture (Windows) | WASAPI loopback (system audio) and microphone, timestamped against the system clock (A/V offset measured at about 9 ms) |
| Audio capture (macOS) | The microphone shares the video's capture clock; system audio comes through the BlackHole loopback driver |
| Master | Near-lossless HEVC in MKV, so a crash doesn't lose the recording. System audio and microphone are kept as separate FLAC tracks |
| Export | SVT-AV1, NVENC AV1 or x264, with AAC, in an MP4 with `+faststart` |

## Build from source (Windows)

You need Rust (stable), Node 18+, Visual Studio Build Tools (C++) and WebView2 (preinstalled on Windows 11).

```powershell
npm install
./scripts/fetch-ffmpeg.ps1      # puts a GPL ffmpeg build in src-tauri/binaries
npm run tauri dev               # run
npm run tauri build             # installer → src-tauri/target/release/bundle/nsis
```

Developer helpers:
- `neoncap.exe --selftest` records a short region with a pause, builds the master and exports every preset.
- `NEONCAP_SHOW_IN_CAPTURE=1` keeps NEONCAP visible to screen capture, which is useful for screenshots.

Settings are saved to `%APPDATA%\NEONCAP\settings.json`.

### Releasing a new version
Push a `vX.Y.Z` tag. The **Release** GitHub Action builds the Windows `.exe` and the macOS `.dmg` and attaches both to the release. Version bumps and macOS signing setup are covered in [docs/RELEASING.md](docs/RELEASING.md).

## Roadmap
- Linux (PipeWire portal capture)
- Native macOS system audio via ScreenCaptureKit (no BlackHole needed)
- Window capture that follows a window while it moves or is covered (Windows Graphics Capture)
- Separate volume sliders for the microphone and system audio
- A smaller custom FFmpeg build for the installer

## License
GPL-3.0-or-later. NEONCAP bundles a GPL build of FFmpeg (with x264 and SVT-AV1). The art was generated locally with ComfyUI.
