# Third-Party Notices

TeleFiles' own source code is released under the [MIT License](LICENSE).

## Reference Projects & Format Compatibility

### Teldra
TeleFiles is an independent, Rust-native reimplementation inspired by the feature
set, workflows, and documentation of [Teldra](https://github.com/brunoricardobento/Teldra)
(MIT License, Copyright (c) 2026 Bruno Bento). No Node.js runtime or Teldra source
files are copied verbatim into TeleFiles; protocols, encryption test vectors,
and behavioral contracts are reimplemented in Rust.

### Xerife TeleDisco
Teldra itself descended from **Xerife TeleDisco 0.9.2** by Xerife Tech
(MIT License). In accordance with Teldra's third-party notices:

> Portions Copyright (c) Xerife Tech (Xerife TeleDisco 0.9.2, MIT)

### TeleDrive (Compatible Format)
TeleFiles reads and writes the file manifest, folder-state, and encryption
formats used by [TeleDrive](https://github.com/Mahmud0808/TeleDrive)
(Apache License 2.0). The compatible implementation in TeleFiles is written
from scratch in Rust.

## Optional External Tools (Not Bundled in Source)

Users may optionally install or package the following external programs, which
TeleFiles invokes only as separate child processes when present:

| Tool | License | Purpose | Source |
|---|---|---|---|
| rclone | MIT | System drive mounting (FUSE3 / macFUSE / WinFsp) | https://github.com/rclone/rclone |
| WinFsp (Windows only) | GPLv3 with FLOSS exception | Virtual filesystem driver required by rclone on Windows | https://github.com/winfsp/winfsp |
| FFmpeg / ffprobe | LGPL/GPL (depends on build) | Optional video frame thumbnails, subtitle stream probing, transcoding | https://ffmpeg.org/ |
| VLC | GPLv2+ | Optional external media player | https://www.videolan.org/vlc/ |

Any binary distribution that bundles WinFsp or GPL FFmpeg builds must include
the corresponding full license texts and source-availability notices.

## Rust Crates

TeleFiles depends on open-source Rust crates including:
- `iced` (MIT) — Native Rust desktop UI toolkit
- `tokio`, `futures`, `async-trait` (MIT / Apache-2.0)
- `grammers-client`, `grammers-mtsender`, `grammers-session`, `grammers-tl-types` (MIT OR Apache-2.0)
- `reqwest`, `rustls` (MIT OR Apache-2.0 / ISC)
- `aes`, `aes-gcm`, `ctr`, `pbkdf2`, `hmac`, `sha2`, `sha1`, `p256`, `zeroize`, `subtle` (MIT OR Apache-2.0)
- `rusqlite` (MIT) with bundled SQLite (Public Domain)
- `keyring` (MIT OR Apache-2.0), `rfd` (MIT)
- `image`, `zip`, `quick-xml`, `serde`, `serde_json`, `encoding_rs` (MIT / Apache-2.0 / BSD-3-Clause)

Exact resolved versions and licenses are tracked in `Cargo.lock`.

## Trademarks

Telegram is a trademark of Telegram FZ-LLC. Google Drive is a trademark of
Google LLC. TeleDrive is a third-party project. TeleFiles is an independent
open-source project and is not affiliated with, sponsored by, or endorsed by
Telegram, Google, Teldra, or TeleDrive.
