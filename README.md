<p align="center">
  <img src="assets/icons/telefiles-128.png" width="88" alt="TeleFiles icon" />
</p>

<h1 align="center">TeleFiles</h1>

<p align="center">
  Fast, lightweight, native <strong>Rust</strong> desktop client for managing Telegram-backed files and Google Drive.<br />
  No Electron · No WebView · No browser engine · No Node.js runtime.
</p>

---

> **Independence notice:** TeleFiles is an independent open-source project built in Rust. It is **not** an official Telegram app and is not affiliated with, sponsored by, or endorsed by Telegram FZ-LLC, Google LLC, Teldra, or TeleDrive.

## Overview

TeleFiles is a cross-platform desktop file manager inspired by [Teldra](https://github.com/brunoricardobento/Teldra), re-architected from scratch in Rust with the native **Iced 0.14** (`tiny-skia`) UI toolkit. It opens its usable window before touching the network, keeps idle RAM near **26 MiB** (including the full GUI), remains responsive during transfers, and preserves wire- and disk-format compatibility with **TeleDrive** and **Teldra** data.

Supported desktop platforms: **Linux**, **macOS**, and **Windows** (x86_64 and ARM64).

## Screenshots

| File Browser (Light) | Thumbnails Grid |
|---|---|
| ![TeleFiles File Browser Light](docs/screenshots/01-browser-light.png) | ![TeleFiles Thumbnails Grid](docs/screenshots/02-thumbnails-light.png) |

| File Browser (Dark) | Transfer History |
|---|---|
| ![TeleFiles File Browser Dark](docs/screenshots/03-browser-dark.png) | ![TeleFiles Transfer History](docs/screenshots/04-transfers-history.png) |

| Folder Sync & Preview | Encryption & Key Transfer |
|---|---|
| ![TeleFiles Folder Sync](docs/screenshots/05-folder-sync.png) | ![TeleFiles Encryption](docs/screenshots/06-encryption.png) |

| Accounts Setup | Cache & Offline Controls |
|---|---|
| ![TeleFiles Accounts](docs/screenshots/07-settings-accounts.png) | ![TeleFiles Cache](docs/screenshots/08-settings-cache.png) |

| Telegram Proxy | About, Diagnostics & Caveats |
|---|---|
| ![TeleFiles Proxy](docs/screenshots/09-settings-proxy.png) | ![TeleFiles About](docs/screenshots/10-settings-about.png) |

## Performance vs Original Teldra

Measured on the same Linux x86_64 host (`4× Intel Xeon @ 2.00 GHz`, `15 GiB RAM`, `rustc 1.100.0`, `node v22.23.5`). Full methodology and caveats are in [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

| Metric | TeleFiles (Release, native GUI) | Teldra (`server.js --fake`, Node.js only\*) | Result |
|---|---:|---:|---:|
| Startup (window mapped / server ready) | **76.5 ms** warm (248.8 ms first cold) | **741.9 ms** | **3.0×–9.7× faster** |
| Idle RSS | **26,168 kB** (25.6 MiB) | **100,044 kB** (97.7 MiB) | **3.82× less RAM** |
| Peak HWM | **26,356 kB** (25.7 MiB) | **100,044 kB** (97.7 MiB) | **3.80× lower peak** |
| Idle CPU | **0.00%** | **0.00%** | Equal |
| 10,000-file index insert | **52.84 ms** | **61.22 ms** | **1.16× faster** |
| 10,000-file stats scan | **0.349 ms** | **0.994 ms** | **2.85× faster** |
| 32 MiB `TDE1` encrypt | **387.4 MB/s** (`82.61 ms`) | **224.2 MB/s** (`142.71 ms`) | **1.73× faster** |
| 32 MiB `TDE1` decrypt | **419.3 MB/s** (`76.32 ms`) | **307.7 MB/s** (`103.99 ms`) | **1.36× faster** |

\*Teldra's figure excludes the Chromium/Edge `--app` browser window it opens for its UI, which adds additional renderer and GPU memory on top of Node.js. TeleFiles' 25.6 MiB already includes its native window. Numbers reflect this single test machine and will vary by OS, hardware, and network conditions.

## Why Iced 0.14 (`tiny-skia`)?

Before writing the app, we evaluated native Rust UI toolkits for file browsing, drag-and-drop, dialogs, accessibility, QR login, and resource usage:

- **Iced 0.14 (`tiny-skia` CPU renderer)**: Pure **MIT** license (matches TeleFiles), native X11/Wayland/AppKit/Win32 windows, built-in SVG icons, image rendering, QR code widget, `FileDropped` drag-and-drop events, crisp text shaping, and Tokio async tasks. Skipping `wgpu` avoids heavy GPU driver startup and keeps idle memory around 26 MiB.
- **Slint**: Capable, but carries GPLv3 / commercial licensing considerations unless using the royalty-free clause, and lacks a built-in pure-Rust QR widget matching Iced's Tokio integration out of the box.
- **Electron / Tauri / WebView**: Rejected explicitly — TeleFiles ships zero browser engine, WebView, or localhost-served UI.
- **Known toolkit trade-off**: Iced 0.14 does not yet provide full native AccessKit screen-reader trees out of the box. TeleFiles mitigates this with clear labels, keyboard navigation, and high-contrast light/dark palettes.

## Features & Teldra Parity Status

| Capability | Status | Details |
|---|---|---|
| Telegram-backed drives (`grammers` native MTProto) | **Implemented** | QR login, phone + SMS/app code, 2FA, private channel discovery & creation, incremental `iter_messages` sync |
| TeleDrive format compatibility | **Implemented** | `td1:` v1/v2 manifests, 512 MiB splitting above 2000 MiB, `teledrive.folders.json` CRDT merge (`ca` clocks + tombstones), `TDFS` sealed folders, protected internal files |
| `TDE1` Encryption & Key Management | **Implemented** | 1 MiB AES-256-GCM chunks, `tde1:`/`tdk1:` captions, `TDKB` v1/v2 PBKDF2-310k `.keybackup` export/import, optional per-drive keys, key rotation (retired keys kept), Crockford Base32 recovery codes, P-256 ECDH device-to-device key request/transfer |
| Batch encrypt/decrypt job engine (`CipherJob`) | **Core Implemented** | `cifra-tarefas.json` pause/resume/cancel engine tested in `telefiles-core`; GUI trigger not yet exposed |
| Google Drive (API v3) | **Implemented** | OAuth2 PKCE flow, `rclone.conf` import (AES-256-CTR token reveal), full scan + `changes.list` delta sync, 8 MiB resumable uploads, HTTP `Range` downloads, Google Docs/Sheets/Slides export & shortcuts, star/trash/restore |
| File browser, search, sort, views | **Implemented** | Details / Thumbnails / Icons views, instant local SQLite search, breadcrumbs, Back/Up history, inspector panel, light & dark themes, 8 languages (`en`, `pt`, `pt-BR`, `es`, `it`, `id`, `ru`, `zh`) |
| Transfers, conflicts, history & restart recovery | **Implemented** | Bounded queue, cancel/retry, conflict dialog (Replace / Keep Both / Skip), Teldra-compatible `historico-transferencias.json` & pending queue snapshot |
| Cache controls & offline files | **Implemented** | Separate read-cache vs protected dirty uploads, orphan temp cleanup, thumbnail cap, offline mark inheritance/rename tracking (`offline.json`) |
| Folder synchronization | **Implemented** | `Update` (never delete) and `Mirror` modes, exclusion globs, DVD directory awareness, mandatory preview plan + >10% deletion safety confirmation |
| System-drive mounting (`rclone` + WebDAV bridge) | **External-tool-assisted** | Authenticated `127.0.0.1:0` loopback WebDAV bridge with constant-time token + managed `rclone mount` (FUSE3 / macFUSE / WinFsp), orphan mount cleanup (`montagens-rclone.json`), dirty-upload protection. Requires user-installed `rclone` and platform FUSE/WinFsp driver |
| Previews & subtitles | **Implemented / External-tool** | Pure-Rust `.docx`/`.xlsx`/`.pptx` text extraction, image thumbnails, `.srt`/`.vtt`/`.ass`/`.ssa`/`.sub`/`.sbv` parser (UTF-8/UTF-16/Win-1252, rejects binary VobSub) with in-app WebVTT preview. Video thumbnails require `ffmpeg`/`ffprobe` |
| Media playback & casting | **External-tool / Unsupported** | Launches external **VLC** or OS default handler. No embedded video/audio decoder and no Chromecast/DLNA TV casting |
| Telegram proxies | **Partial** | `tg://proxy`, `tg://socks`, and `https://t.me/...` link parsing & validation (rejects fake-TLS `ee...` secrets). **SOCKS5** is wired directly into `grammers-mtsender`; HTTP/MTProto connect paths are validated only and return a clear error when dialed |
| Non-destructive Teldra migration | **Implemented** | Reads Teldra data directory read-only, creates `backups/pre-migration-<ts>/` before writing, skips collisions, supports rollback |
| Autostart & single-instance lock | **Implemented** | PID + cmdline lock (`telefiles.lock`); Linux `.desktop`, macOS `LaunchAgent` plist, Windows Startup `.cmd` |
| Live per-byte upload/download progress bars | **Deferred** | Transfers track start/finish/retry/cancel states and persist queue snapshots; streaming byte-level progress events are not yet piped into Iced's UI loop |
| Google OAuth loopback redirect listener | **Deferred** | Uses paste-code (`urn:ietf:wg:oauth:2.0:oob`) flow; local `127.0.0.1` callback listener is planned for clients where Google restricts `oob` |

## Installation & Building

### Prerequisites

- **Rust** `1.88+` (tested with `rustc 1.100.0`, edition `2024`)
- No `libdbus-1-dev` or `libgtk-3-dev` required on Linux (`keyring 4` uses pure-Rust `zbus`; `rfd 0.18` uses pure-Rust XDG Portal / Wayland).
- **Optional external tools**:
  - `rclone` + `fuse3` (Linux) / `macFUSE` (macOS) / `WinFsp` (Windows) for system-drive mounting
  - `ffmpeg` / `ffprobe` for video frame thumbnails and probing
  - `vlc` for external media playback

### Build from Source

```bash
git clone https://github.com/RiFiT3/TeleFiles.git
cd TeleFiles

# Run tests (unit, integration, perf bench, live crypto checks)
cargo test --workspace

# Build optimized native binary
cargo build --release --bin telefiles
./target/release/telefiles
```

### Packaging

- **Linux (`.deb`)**:
  ```bash
  ./packaging/linux/build-deb.sh
  # Outputs target/debian/telefiles_0.1.0_amd64.deb
  ```
- **macOS**: Bundle metadata template in [packaging/macos/Info.plist](packaging/macos/Info.plist) and icon in `assets/icons/telefiles.icns`.
- **Windows**: Inno Setup script in [packaging/windows/telefiles.iss](packaging/windows/telefiles.iss) and icon in `assets/icons/telefiles.ico` (embedded automatically by `crates/telefiles-app/build.rs`).

## First-Run Setup

### Telegram Drives

1. Create your own `api_id` and `api_hash` at [https://my.telegram.org](https://my.telegram.org). TeleFiles ships with **no embedded API credentials**.
2. Open **Settings → Accounts**, enter `api_id` and `api_hash`, and click **Connect**.
3. Sign in via **QR Code** (recommended) or **Phone + Code (+ 2FA password if enabled)**.
4. Click **Discover Drives** to detect existing private TeleDrive/Teldra channels, or **New Drive Channel** to create one.

### Google Drive

1. Create a Desktop OAuth Client ID and Secret in Google Cloud Console (enable **Google Drive API**).
2. Enter them under **Settings → Accounts → Google Drive** and click **Save Keys**.
3. Click **Start OAuth Login**, authorize in your browser, and paste the returned code — **or** click **Import rclone.conf…** to reuse an existing rclone Drive remote.

### Migrating from Teldra

Open **Settings → General → Import Existing Teldra Data**. TeleFiles detects standard OS Teldra directories, reads them strictly **read-only**, backs up existing TeleFiles files under `backups/pre-migration-<timestamp>/`, skips colliding files, and offers one-click **Rollback Last Migration**.

## Privacy & Security

- **Local-only secrets**: API hashes, OAuth secrets, and refresh tokens are stored via `keyring 4` (Linux Secret Service over `zbus`, macOS Keychain, Windows Credential Manager) with a `0600` local file fallback when no OS keyring daemon is available.
- **No telemetry & no hardcoded keys**: TeleFiles sends traffic only to endpoints you configure (Telegram MTProto, Google Drive API, optional user-configured proxy).
- **Zero secret logging**: Tokens, hashes, keys, passphrases, and file contents are never written to logs.
- **Encryption**: Byte-compatible with TeleDrive/Teldra `TDE1` (AES-256-GCM in 1 MiB chunks) and `TDKB` v1/v2 key backups (PBKDF2-HMAC-SHA256, 310,000 iterations).
- **Loopback WebDAV bridge**: Binds exclusively to `127.0.0.1:0` with a random per-mount bearer token verified in constant time (`subtle`).
- **Atomic persistence**: Configs, session files, keyrings, offline marks, history, and sync state are written via temp file + `fsync` + atomic rename (`0600`/`0700` permissions on Unix).

## Backup Caveats & Limitations

- **Telegram is not a standalone backup.** Deleting the private channel, clearing its messages, or losing access to your Telegram account permanently deletes your stored files.
- **Lost encryption keys cannot be recovered.** Always export `.keybackup` files or store your 24-character recovery code safely offline.
- **Avoid running live databases, VM disks, or Git repositories directly inside mounted network drives.**
- **Proxy scope:** Only Telegram traffic uses the configured proxy, and only SOCKS5 is currently wired directly into `grammers-mtsender`.

## Troubleshooting

- **App says another instance is running**: Close the existing TeleFiles window. If it crashed previously, TeleFiles automatically detects stale PIDs via `telefiles.lock` and reclaims the lock.
- **`rclone` / mount error**: Install `rclone` plus `fuse3` (Linux), `macFUSE` (macOS), or `WinFsp` (Windows). Use **Settings → Mounts → Clean Up Orphan Mounts** to clear stale `ENOTCONN` mounts after crashes.
- **No video thumbnails or playback**: Install `ffmpeg`/`ffprobe` and `vlc` (or set a custom VLC path under **Settings → General**).
- **Linux keyring unavailable (headless/minimal WMs)**: TeleFiles transparently falls back to `0600` local storage and displays `Keys: Local 0600` in the sidebar footer.

## Architecture & Tests

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the 4-crate workspace layout (`telefiles-core`, `telefiles-providers`, `telefiles-platform`, `telefiles-app`), startup flow, and safety invariants.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

The suite covers encryption vectors (verified against official TeleDrive/Teldra test vectors and live Teldra JS payloads), `TDKB v2`, P-256 ECDH key transfer, `td1:`/`TDFS` CRDT merges, SQLite index & path validation, config corruption backup, Teldra migration & rollback, proxy parsing (including fake-TLS rejection), rate limiting, subtitle decoding (Windows-1252/UTF-16/ASS/VobSub rejection), sync planning, `CipherJob` state transitions, `LoopbackWebDav`, Google Drive delta sync/range/resumable uploads against a mock HTTP server, rclone token obscure/reveal, Office document text extraction, and thumbnail generation.

## License & Third-Party Notices

TeleFiles is licensed under the [MIT License](LICENSE). See [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) for attribution to Teldra, Xerife TeleDisco, TeleDrive (compatible format), optional external tools, and Rust crate dependencies.
