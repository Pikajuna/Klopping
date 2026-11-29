# Klopping

Instant-replay game clipper for Windows. Klopping keeps the last few seconds to 30
minutes of gameplay in memory and writes a clip to disk the moment you press the hotkey
(default `Alt+F10`), without re-encoding.

## Features

- **Auto fullscreen game capture.** Follows whichever fullscreen or borderless game has
  focus, and falls back to the desktop when you Alt-Tab. It uses DXGI Desktop Duplication,
  with Windows Graphics Capture as a fallback.
- **Safe with anti-cheat.** Klopping only uses read-only Windows capture APIs and never
  injects anything into a game process.
- **Hardware encoding.** H.264 or HEVC through Media Foundation (NVENC / AMF / QuickSync),
  with presets from 720p to 4K at 30–144 fps.
- **Multi-track audio.** Track 1 is a mix of every source, so browsers, Discord and phones
  play everything. With two or more sources, each one also gets its own track for video
  editors.
- **MP4, MKV or MOV output.** MP4 and MOV files are written fast-start, so they play
  while still downloading.
- **Clip library.** Thumbnails, real clip durations, game names in file names, and
  lossless keyframe-aligned trimming.
- **Quality of life.** Arm on launch, start with Windows (minimized to the tray), a save
  sound, an in-game HUD toast, an optional storage limit that deletes the oldest clips,
  and a disk-space check before every save.
- **Memory display.** Settings estimates how much RAM the replay buffer will use, and the
  dock shows current and full-buffer RAM while recording.

## Requirements

- Windows 10 1903 or later (Windows 11 recommended)
- A GPU with a hardware H.264/HEVC encoder
- [Rust](https://rustup.rs) (stable) and Node.js 20+
- WebView2 (preinstalled on Windows 11)

## Development

Install the frontend dependencies:

```powershell
npm install
```

Run the app in development mode with hot reload:

```powershell
npm run tauri dev
```

Build a release installer:

```powershell
npm run tauri build
```

Run the tests:

```powershell
cargo test --workspace
```

Typecheck the frontend:

```powershell
npx tsc --noEmit
```

## Project layout

| Path | What it does |
| --- | --- |
| `crates/klopping-core` | Config (with versioned migrations), clip naming and scanning, path validation, storage limit |
| `crates/klopping-capture` | D3D11 device, GPU scaler/NV12 converter, DXGI duplication, WGC, auto-fullscreen tracking |
| `crates/klopping-audio` | WASAPI device and per-process loopback capture, resampler, mixer with master track |
| `crates/klopping-encoder` | Media Foundation encoders, replay ring buffer, MP4/MOV/MKV muxers, clip reader and trimmer |
| `crates/klopping-overlay` | Native in-game HUD toast window |
| `src-tauri` | Tauri app: pipeline threads, commands, tray, hotkey, Windows integrations |
| `src` | React UI |

## Settings file

Settings are stored in `%APPDATA%\Klopping\config.json`. If the file can't be read,
Klopping backs it up as `config.json.bak-<timestamp>`, starts with defaults and shows a
notice, so your settings are never silently overwritten. Settings from older versions
are migrated automatically.

## Security

- The UI can only open, reveal, trim or delete `.mp4`, `.mkv` and `.mov` files inside your
  clips folder. Any other path is rejected by the backend.
- The webview runs under a strict Content Security Policy, and its media access is limited
  to the clips folder.

## License

[MIT](LICENSE)
