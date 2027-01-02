# Klopping

![Klopping — Instant-replay game clipper for Windows](.github/assets/banner.png)

Instant-replay game clipper for Windows. Klopping keeps the last few seconds to 30
minutes of gameplay in memory and writes a clip to disk the moment you press the hotkey
(default `Alt+F10`), without re-encoding.

## Features

- **Auto fullscreen game capture.** Follows whichever fullscreen or borderless game has
  focus, and falls back to the desktop when you Alt-Tab. It uses DXGI Desktop Duplication,
  with Windows Graphics Capture as a fallback.
- **Safe with anti-cheat.** Klopping only uses read-only Windows capture APIs and never
  injects anything into a game process.
- **Hardware encoding.** H.264, HEVC or AV1 on the GPU, with presets from 720p to 4K at
  30–144 fps. NVIDIA GPUs encode H.264 and HEVC directly through NVENC; everything else
  goes through Media Foundation (NVENC / AMF / QuickSync). AV1 needs an NVIDIA RTX 40,
  AMD RX 7000 or Intel Arc GPU (or newer) and uses about 30% less bitrate for the same
  quality. Settings only offers codecs your GPU can encode.
- **Quality levels.** Compact, Balanced (default), High and Max set the bitrate to match your
  resolution and framerate, or type in your own.
- **Multi-track audio.** Track 1 is a mix of every source, so browsers, Discord and phones
  play everything. With two or more sources, each one also gets its own track for video
  editors.
- **MP4, MKV or MOV output.** Clips are written in a single pass straight from the replay
  buffer. MP4 and MOV files are fast-start, so they play while still downloading.
- **Long buffers without the RAM.** Buffers that would pass 2 GB (or any buffer, if you
  choose Disk) keep their video in temporary files that Windows pages in and out as
  needed, instead of holding gigabytes in memory.
- **Record only in game.** With auto fullscreen capture, Klopping can stop capturing and
  encoding while no game is focused. The buffer keeps your game footage and carries on
  seamlessly when you return.
- **Clip library.** Cached JPEG thumbnails (hover to preview), real clip durations, game
  names in file names, and lossless keyframe-aligned trimming.
- **Find and keep clips.** Search, filter by game, sort, rename and favorite clips. Favorites are
  never removed by the storage limit. Deleted clips go to the Recycle Bin and can be undone.
- **Share copies.** Make a smaller MP4 of a clip or selection that fits a 10, 50 or 500 MB limit.
- **Quality of life.** Arm on launch, start with Windows (minimized to the tray), a save
  sound, an in-game HUD toast, an optional storage limit that deletes the oldest clips,
  and a disk-space check before every save.
- **Memory display.** Settings estimates how big the replay buffer will get and where it
  will live (RAM or disk), and the dock shows its current and full size while recording.
- **Signed auto-updates.** Release builds check for updates at launch and every 12 hours,
  and a popup offers any new version. Updates install from there or from Settings ›
  Updates after verifying their signature.

## Requirements

- Windows 10 1903 or later (Windows 11 recommended)
- A GPU with a hardware H.264/HEVC (or AV1) encoder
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
| `crates/klopping-encoder` | NVENC and Media Foundation encoders, GOP-chunked replay buffer (RAM or disk), single-pass MP4/MOV/MKV muxers, clip reader, trimmer and thumbnails |
| `crates/klopping-overlay` | Native in-game HUD toast window |
| `src-tauri` | Tauri app: pipeline threads, commands, tray, hotkey, Windows integrations |
| `src` | React UI |

## Releases

Pushing a version tag (for example `v0.3.0`, matching `version` in
`src-tauri/tauri.conf.json`) runs `.github/workflows/release.yml`, which builds the
installers and signed updater files and attaches them to a **draft** GitHub release.
Installed copies only see the update once you publish the draft.

One-time setup:

1. Generate an updater signing key on your own machine. Keep the private key and its
   password out of the repository:

   ```powershell
   npx tauri signer generate -w "$env:USERPROFILE\.tauri\klopping.key"
   ```

2. In the GitHub repository, under Settings › Secrets and variables › Actions, add:
   - secret `TAURI_SIGNING_PRIVATE_KEY`: the contents of `klopping.key`
   - secret `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: its password
   - variable `TAURI_UPDATER_PUBKEY`: the contents of `klopping.key.pub`
3. Optional, to stop the Windows SmartScreen warning: add a code-signing certificate as
   secret `WINDOWS_CERTIFICATE` (the `.pfx` file, base64-encoded) and
   `WINDOWS_CERTIFICATE_PASSWORD`. Without it, installers are unsigned but updates are
   still signature-checked.

If you lose the private key, installed copies can no longer verify new updates, so back
it up.

Local and CI development builds have no updater configuration; their Updates section says
updates are not set up.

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

Copyright (c) 2026 Pikajuna

Klopping is free software under the [GNU General Public License, version 3](LICENSE). You can
use, change and share it, but if you distribute Klopping or a modified version, you must make
its source code available under the same license. It comes with no warranty.

Versions up to and including 0.5.3 were released under the MIT license.
