# How NEONCAP keeps files small without visible quality loss

NEONCAP compresses in two stages:

1. **Record a near-lossless master.** The GPU encodes HEVC at a constant QP of 16 into a crash-safe MKV. The CPU stays almost idle, about 11% of one core at 1080p60. Pause splits the recording into segments.
2. **Export the share file.** After recording, a slow, high-efficiency encoder squeezes the master into a small MP4. Encoders work best when they have time and can look ahead, which a live encoder can't do.

## Presets (measured on a 20 s 1080p screen clip with code, UI, coloured text and a motion panel)

| Preset | Encoder | Size | vs H.264 | Notes |
|---|---|---|---|---|
| **AV1 · Quality** (default) | SVT-AV1, preset 4–6, CRF 34, 8-bit 4:2:0 | **3.95 MB** | **−54%** | Screen-content tools on (`scm=1`), 10 s GOP, film grain off |
| AV1 · Fast | NVENC AV1, p7, CQ 34 | 7.8 MB | −10% | Near-instant; luma sharp, chroma slightly weaker |
| H.264 · Compatible | x264 slow, CRF 20, tune=animation | 8.65 MB | — | Plays on every device and app |

All presets use AAC-LC audio (160 kbps; 96–128 kbps for fit-under-size). System audio and microphone are mixed into one track with `amix normalize=0`, so neither gets quieter, and a limiter stops clipping.

### Why these settings
- **Screen content mode (`scm`)** turns on AV1's palette and intra-block-copy tools for text and flat UI. Turning it off made files 11% bigger and visibly worse.
- **A 10-second keyframe interval** saved 15%, because screen recordings are mostly static between changes.
- **8-bit, not 10-bit.** 10-bit only helps smooth gradients. On sharp UI it was marginally worse and decodes more slowly on phones.
- **SVT preset adapts to length.** Clips up to 3 min use preset 4, up to 15 min use preset 5, and longer recordings use preset 6, so exports never take forever.
- **AAC, not Opus.** Opus in MP4 doesn't work on WhatsApp, X, iOS 16 and older, or Windows Media Player. The size difference is negligible.

## Fit under size (Discord 10 MB, email 25 MB, custom)

```
video_kbps = target_bytes × 8 × margin / duration − audio_kbps
```

| Encoder | Margin | Measured overshoot without margin |
|---|---|---|
| SVT-AV1 two-pass | 0.95 | +3.5–4% |
| x264 two-pass | 0.97 | +0.7–2.1% |
| NVENC VBR | 0.92 | +7–12% |

If the file still comes out over the target, NEONCAP re-encodes with the bitrate scaled by `target / actual × 0.98`, for up to two retries.

## Where AV1 plays (2026)

| Plays | Doesn't play: use **H.264 · Compatible** |
|---|---|
| Chrome, Edge, Firefox | WhatsApp |
| Discord desktop and web | X / Twitter (H.264 + AAC only) |
| Android 10+ | iPhone before 15 Pro, Mac before M3 |
| Windows Photos / Media Player (free AV1 extension) | Reddit (re-encodes anyway) |
| iPhone 15 Pro and later, M3 Macs and later | |

## A/V sync
- Audio is captured with WASAPI: loopback for system audio, plus the default microphone. Packets carry QPC timestamps, and silent gaps are zero-filled so the audio stays on wall-clock time.
- Video t=0 is taken from ffmpeg's `Set first pts` log line, which marks the first captured frame.
- In a flash-and-beep test, the measured offset was −9 ms mean (−25 to +2 ms), the same before and after a pause.
