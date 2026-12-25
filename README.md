<p align="center">
  <img src="assets/icons/telefiles-128.png" width="96" alt="TeleFiles logo" />
</p>

<h1 align="center">TeleFiles</h1>

<p align="center">
  Fast, native <strong>Rust</strong> desktop client for Telegram-backed files and Google Drive.<br />
  Real thumbnails · Photo &amp; video previews · TeleDrive-compatible encryption · Low memory footprint.
</p>

<p align="center">
  <a href="https://github.com/RiFiT3/TeleFiles/releases"><img src="https://img.shields.io/github/v/release/RiFiT3/TeleFiles?include_prereleases&style=flat-square&color=1B6EF3" alt="Latest Release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-green?style=flat-square" alt="MIT License" /></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-lightgrey?style=flat-square" alt="Platforms" />
</p>

---

> **TeleFiles** is an independent open-source app built in Rust. It is **not** an official Telegram app and is not affiliated with, sponsored by, or endorsed by Telegram FZ-LLC, Google LLC, Teldra, or TeleDrive.

- **Telegram drives** in the TeleDrive format (multiple channels, real subfolders, files over 2 GB split into 512 MB parts).
- **Google Drive** in real time via API v3 delta sync, with Google Docs/Sheets/Slides shortcuts and `rclone.conf` import.
- **Encryption** compatible with TeleDrive and Teldra (`TDE1` 1 MiB AES-256-GCM chunks, `TDKB` backups, optional per-drive keys, batch encrypt job).
- **Rich thumbnails & previews** straight from the cloud: photos (EXIF & resized), video frames (`ffmpeg`), album covers (ID3v2/FLAC), Office embedded thumbnails, text/subtitle page previews, inline text editor, and lightbox preview.
- **Folder sync** between your PC and any drive (`Update` or `Mirror`) with a full preview before anything changes.
- **Cross-drive copy** between Telegram and Google Drive inside the same window.
- **Lightweight native desktop app:** opens in under 100 ms warm and uses ~27 MiB idle RAM with zero browser engine or Node.js runtime.

## If you use rclone to sync Drive

On Linux and desktop systems, the usual advice is to sync Drive with `rclone sync` or `rclone bisync`. It works, but rclone is a transfer tool, not a drive client, and anyone working on several computers ends up hitting these problems:

- **Syncing is a command you have to remember.** Between runs your computers drift apart, and the longer it has been, the riskier the next run gets.
- **`sync` deletes by design.** Run from a laptop that was off for weeks, it deletes from Drive everything that laptop does not have.
- **There is no referee.** With several places writing, the last command to run wins.
- **Conflicts get postponed.** `bisync` leaves `file.docx.conflict1`, then `.conflict2.conflict1` piling up for months.
- **State breaks mid-run.** Closing the lid or losing the network forces a `--resync`, which is exactly where files get lost.
- **Required flags discovered after the damage**, such as `--drive-skip-gdocs` and `--tpslimit`.
- **A full copy on every computer**, even if you only open a handful of files a month.

### What changes with TeleFiles

| With `rclone sync` / `bisync` | With TeleFiles |
|---|---|
| Syncing is a command you have to run | Edits and uploads stream to the drive asynchronously |
| `sync` deletes whatever the source lacks | Folder sync always previews every planned upload and deletion first (plus >10% deletion guard) |
| `.conflict1`, `.conflict2.conflict1` piling up | Conflict dialog lets you Replace, Keep Both, or Skip before overwriting |
| Listings that corrupt after crashes | Compact SQLite WAL index rebuilds cleanly from the provider |
| Drive flags to discover by trial and error | Handled automatically: Google Docs shortcuts, delta sync, and API rate limiting |
| No sign of what is still uploading | Active transfer queue, live progress bars, history, and recovery after restart |
| A full copy on every computer | Browse everything locally; download or pin offline only what you need |

## TeleFiles and the alternatives

| | Google Drive for desktop | rclone mount / ocamlfuse | GNOME/KDE online accounts | Teldra | **TeleFiles** |
|---|---|---|---|---|---|
| Linux | No | Yes | Yes | Yes | **Yes** |
| macOS | Yes | Yes | No | No | **Yes** |
| Windows | Yes | Yes | No | Yes | **Yes** |
| Desktop GUI, no CLI required | Yes | No | Yes | Yes | **Yes** |
| Telegram as a drive | No | No | No | Yes | **Yes** |
| Photo, video & doc thumbnails | No | No | No | Yes | **Yes** |
| Native binary (no browser/Node.js) | Yes (closed) | Yes (CLI) | Yes | No (Node + Chromium) | **Yes (Rust)** |
| Free and open source | Closed | Yes | Yes | Yes (MIT) | **Yes (MIT)** |

## Everything it does

- **System drives (optional `rclone`):** mounts any Telegram drive or Google Drive via an authenticated `127.0.0.1` loopback WebDAV bridge (`fuse3` on Linux, `macFUSE` on macOS, `WinFsp` on Windows), with a **one-click SHA-256 verified `rclone` downloader**, cross-platform mount/PID checks, Windows free drive-letter selection, stale `ENOTCONN` cleanup, dirty-upload protection, and clear mount failure logs.
- **Telegram (TeleDrive format):** QR code, phone + SMS/app code, and 2FA login via native MTProto (`grammers`), real subfolders, files over 2 GB split into 512 MB parts, Favorites, 30-day Recycle Bin, multiple drives, and FloodWait token-bucket throttling.
- **TeleDrive-compatible encryption:** `TDE1` 1 MiB AES-256-GCM chunks, `tde1:`/`tdk1:` captions, `TDKB` v1/v2 PBKDF2-310k `.keybackup` export/import, optional per-drive keys, key rotation (keeping retired keys readable), 24-character Crockford Base32 recovery codes, P-256 ECDH device-to-device key transfer, and resumable batch encryption (`cifra-tarefas.json`).
- **Real-time Google Drive:** automatic **OAuth2 PKCE loopback sign-in** (`127.0.0.1:<port>/oauth/callback` with CSRF check + manual code fallback) or `rclone.conf` import, incremental `changes.list` delta sync, 8 MiB resumable uploads, HTTP `Range` downloads, Google Docs/Sheets/Slides export & shortcuts, and automatic `thumbnailLink` + video duration/resolution metadata.
- **Native file browser panel:** Details (with mini thumbnails), Thumbnails, and Icons views; photo thumbnails (EXIF + resized), video frame thumbnails with play overlay and duration badge, embedded MP3/FLAC album covers, Office embedded thumbnails, and text/subtitle mini-page previews.
- **Built-in video & audio player + editor:** streams local, offline, or cloud files directly inside the window (`ffmpeg` + native `cpal` audio) with Play/Pause, seek bar, `-10s`/`+10s`, speed (`0.75×`–`2×`), mute/volume, live synchronized `.srt`/`.vtt`/`.ass`/`.sub`/`.sbv` subtitles (UTF-8/UTF-16/Win-1252), album art, **Convert to MP4** (hardware H.264 auto-detect + `libx264` fallback), inline text editor with Save Back, `.docx`/`.xlsx`/`.pptx` reader, and direct **VLC** loopback streaming.
- **Chromecast & DLNA/UPnP TV casting:** pure-Rust mDNS (`_googlecast._tcp.local`), CastV2 protobuf over TLS, SSDP discovery, and UPnP SOAP `AVTransport`/`RenderingControl` backed by a scoped random-token LAN HTTP `Range` + WebVTT CORS server with Play/Pause/Seek/Volume/Mute/CC controls.
- **Drag and drop & cross-drive copy:** drag files straight into the window to upload, or copy files directly between Telegram drives and Google Drive.
- **8 languages:** English, European and Brazilian Portuguese, Spanish, Italian, Indonesian, Russian, and Simplified Chinese.
- **Folder sync, offline files & transfer history:** `Update` (never delete) and `Mirror` modes with preview, pinned offline copies that survive read-cache cleanups (`offline.json`), live progress bars, cancel/retry, and restart-safe history (`historico-transferencias.json`).
- **Telegram proxy (SOCKS5, HTTP & MTProto):** import `tg://proxy`, `tg://socks`, or `https://t.me/...` links. SOCKS5, HTTP CONNECT, and MTProto (16-byte standard and `0xdd` 17-byte padded) all connect natively via an authenticated loopback bridge, with a credential-free live **Test** probe showing status and latency. Fake-TLS `ee...` secrets are explicitly rejected.
- **Non-destructive Teldra migration:** reads existing Teldra data read-only, backs up existing TeleFiles files under `backups/pre-migration-<ts>/`, skips collisions, and supports rollback.

## Screenshots

| | |
|---|---|
| ![Embedded Video Player](docs/screenshots/11-video-player.png)<br><sub>Built-in video player with synced subtitles, speed, Cast &amp; MP4 convert</sub> | ![Cast to TV](docs/screenshots/12-cast-modal.png)<br><sub>Pure-Rust Chromecast (mDNS/CastV2) &amp; DLNA/UPnP discovery</sub> |
| ![Proxy Probe](docs/screenshots/13-settings-proxy.png)<br><sub>HTTP CONNECT, MTProto (dd) &amp; SOCKS5 proxies with live latency test</sub> | ![Mounts Diagnostics](docs/screenshots/14-settings-mounts.png)<br><sub>SHA-256 rclone downloader, driver checks &amp; orphan mount cleanup</sub> |
| ![Thumbnails Grid](docs/screenshots/01-thumbnails-light.png)<br><sub>Photos, video frames, album covers, Office &amp; text previews</sub> | ![Details View](docs/screenshots/02-details-light.png)<br><sub>Details view with mini thumbnails, lock badges &amp; inspector</sub> |
| ![Lightbox Preview](docs/screenshots/03-media-preview.png)<br><sub>Built-in preview lightbox with Prev/Next &amp; quick actions</sub> | ![Dark Theme](docs/screenshots/04-browser-dark.png)<br><sub>Cohesive dark mode with live preview grid</sub> |
| ![Transfers](docs/screenshots/05-transfers-history.png)<br><sub>Transfer queue, live progress bars &amp; history</sub> | ![Folder Sync](docs/screenshots/06-folder-sync.png)<br><sub>Folder sync (Update/Mirror) with preview before upload</sub> |
| ![Encryption](docs/screenshots/07-encryption.png)<br><sub>Shared key, per-drive key, batch encrypt &amp; P-256 transfer</sub> | ![Accounts](docs/screenshots/15-settings-accounts.png)<br><sub>Telegram MTProto (QR/phone/2FA) &amp; Google Drive loopback OAuth</sub> |
| ![Cache Controls](docs/screenshots/09-settings-cache.png)<br><sub>Separate read cache, protected uploads, thumbnails &amp; offline</sub> | ![About & Diagnostics](docs/screenshots/10-settings-about.png)<br><sub>Tool diagnostics, secret backend &amp; backup caveats</sub> |

## TeleFiles vs Original Teldra

Measured on the same headless Linux x86_64 host (`4× Intel Xeon @ 2.00 GHz`, `15 GiB RAM`, `rustc 1.100.0`, `node v22.23.5`). Full methodology is in [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

| Metric | TeleFiles (native GUI) | Teldra (`server.js --fake`, Node.js only\*) | Result |
|---|---:|---:|---:|
| Startup (window mapped / server ready) | **76.5 ms** warm (248.8 ms cold) | **741.9 ms** | **3.0×–9.7× faster** |
| Idle RSS | **25.6 MiB** (`26,168 kB`) | **97.7 MiB** (`100,044 kB`) | **3.82× less RAM** |
| Idle CPU | **0.00%** | **0.00%** | Equal |
| 10,000-file index insert | **52.84 ms** | **61.22 ms** | **1.16× faster** |
| 10,000-file stats scan | **0.349 ms** | **0.994 ms** | **2.85× faster** |
| 32 MiB `TDE1` encrypt | **387.4 MB/s** (`82.61 ms`) | **224.2 MB/s** (`142.71 ms`) | **1.73× faster** |
| 32 MiB `TDE1` decrypt | **419.3 MB/s** (`76.32 ms`) | **307.7 MB/s** (`103.99 ms`) | **1.36× faster** |

\*Teldra's numbers exclude the Chromium/Edge `--app` browser window it opens for its UI. TeleFiles' 25.6 MiB already includes the complete native desktop window.

## Limitations: what to expect

TeleFiles makes Telegram look like a drive, but behind the drive there is no disk. Each file is stored as one or more messages in a private channel of your Telegram account, and the folder tree is an index kept in that same channel.

**It is not a backup on its own.**
- **Delete the channel and the drive is gone.** If the private channel, its messages, or your Telegram account are deleted, files are permanently lost.
- **Lost encryption keys cannot be recovered.** Always save `.keybackup` files or your 24-character recovery code offline.
- **Keep your originals elsewhere.** Treat TeleFiles as extra space or a second copy, never your only copy.

**It is a network drive, not an SSD.**
- **Speed is bounded by Telegram** (typically a few MB/s depending on account tier and usage) and editing a file re-uploads it.
- **Avoid live workloads on mounts:** databases, VM disks, active Git repositories, and AI model folders (Ollama / LM Studio).

**Optional tools & signing.**
- System-drive mounting uses `rclone` (one-click SHA-256 download available in **Settings → Mounts**) plus your OS mount driver (`fuse3` on Linux, `macFUSE` on macOS, `WinFsp` on Windows).
- Built-in video/audio playback, video frame thumbnails, and MP4 conversion use optional user-installed `ffmpeg` (`ffprobe` recommended). External `vlc` is optional.
- Fake-TLS MTProto proxy secrets (starting with `ee`) are rejected with a clear message.
- macOS releases are ad-hoc signed and Windows installers are unsigned unless repository code-signing secrets (`APPLE_SIGNING_IDENTITY`, `APPLE_ID`/`APPLE_APP_PASSWORD`/`APPLE_TEAM_ID`, `WINDOWS_CERT_PFX_BASE64`/`WINDOWS_CERT_PASSWORD`) are configured.

## Install

Download packages from **[Releases](https://github.com/RiFiT3/TeleFiles/releases)**:

- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt install ./telefiles_0.2.0_amd64.deb
  ```
- **Linux (Fedora / RHEL / openSUSE):**
  ```bash
  sudo dnf install ./telefiles-0.2.0-1.x86_64.rpm
  ```
- **Linux (AppImage):** download `TeleFiles-0.2.0-x86_64.AppImage`, make it executable (`chmod +x`), and run it.
- **Linux (Portable tarball):** extract `TeleFiles-0.2.0-linux-x86_64.tar.gz` and run `./telefiles`.
- **macOS (Apple Silicon & Intel):** open `TeleFiles-0.2.0-macos-arm64.dmg` (M1–M4) or `TeleFiles-0.2.0-macos-x86_64.dmg` (Intel) and drag **TeleFiles** into Applications (ad-hoc signed by default — right-click → Open on first launch if Gatekeeper prompts).
- **Windows 10/11 (x64):** run `TeleFiles-Setup-0.2.0.exe` or unzip `TeleFiles-0.2.0-windows-x64-portable.zip` (unsigned by default — click *More info → Run anyway* if SmartScreen prompts).

Optional recommended tools: `rclone` (or click **Download rclone** inside the app), `fuse3` / `macFUSE` / `WinFsp`, `ffmpeg`, and `vlc`.

### Build from source

```bash
git clone https://github.com/RiFiT3/TeleFiles.git
cd TeleFiles

cargo test --workspace
cargo build --release --bin telefiles
./target/release/telefiles
```

On Linux, install build dependencies first (`libx11-dev libxcb1-dev libfontconfig-dev libfreetype-dev libdbus-1-dev libxkbcommon-dev libasound2-dev pkg-config`).

Local packaging scripts:
- Linux `.deb`: `./packaging/linux/build-deb.sh`
- Linux `.AppImage`: `./packaging/linux/build-appimage.sh`
- macOS bundle metadata: [packaging/macos/Info.plist](packaging/macos/Info.plist)
- Windows installer: [packaging/windows/telefiles.iss](packaging/windows/telefiles.iss)
- Automated multi-OS releases (`.deb`, `.rpm`, `.AppImage`, `.tar.gz`, macOS `arm64`/`x86_64` `.dmg`/`.app.zip`, Windows `.exe`/`.zip`): [.github/workflows/release.yml](.github/workflows/release.yml)

## First run: your own credentials

TeleFiles **ships with nobody's credentials**:

- **Telegram:** create your own `api_id` and `api_hash` at [my.telegram.org](https://my.telegram.org). Enter them in **Settings → Accounts**, click **Connect**, and log in with a **QR code** or your **phone number (+ 2FA)**.
- **Google Drive:** create a Desktop OAuth Client ID and Secret in Google Cloud Console (enable **Google Drive API**), save them under **Settings → Accounts → Google Drive**, and click **Start OAuth Login** (opens your browser and completes automatically via `127.0.0.1` loopback, with a manual code fallback) — or click **Import rclone.conf…**.

Data (session, encrypted index, thumbnails, offline copies, keys, settings) lives in `~/.local/share/telefiles` on Linux, `~/Library/Application Support/telefiles` on macOS, and `%LOCALAPPDATA%\TeleFiles` on Windows. Credentials use your OS keyring with a `0600` local fallback when no keyring daemon is available.

## Origin and credits

TeleFiles is an independent Rust reimplementation inspired by **[Teldra](https://github.com/brunoricardobento/Teldra)** (MIT License, Copyright (c) 2026 Bruno Bento), which itself grew out of **Xerife TeleDisco 0.9.2** by Xerife Tech (MIT License).

It also implements the **[TeleDrive](https://github.com/Mahmud0808/TeleDrive)** manifest, folder-state, and encryption formats (Apache 2.0) from scratch in Rust so Telegram drives remain interoperable.

Technical architecture and benchmark details live in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## License

TeleFiles is released under the [MIT License](LICENSE). See [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) for attributions and licenses of optional external tools and Rust crate dependencies.
