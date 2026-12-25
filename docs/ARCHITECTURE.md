# TeleFiles Architecture

TeleFiles is a 4-crate Rust workspace with strict separation between domain logic, storage providers, OS/process integration, and native GUI rendering.

```mermaid
flowchart TD
    UI["telefiles-app (Iced 0.14 + tiny-skia)"]
    CORE["telefiles-core (domain, crypto, index, sync, i18n)"]
    PROV["telefiles-providers (Telegram MTProto, Google Drive API v3, OAuth loopback, Proxy bridge, WebDAV & StreamServer)"]
    PLAT["telefiles-platform (rclone mounts, tool downloader, ffmpeg player/converter, CastV2/DLNA, previews, autostart)"]

    UI --> CORE
    UI --> PROV
    UI --> PLAT
    PROV --> CORE
    PLAT --> CORE
```

## Key Design Decisions

### Why Iced 0.14 (`tiny-skia`)?
- **Pure Rust & MIT license**: Matches TeleFiles' MIT license without copyleft or commercial royalty-free clauses.
- **No browser/WebView/Node.js**: Renders directly into an OS native window over X11/Wayland (Linux), AppKit (macOS), or Win32 (Windows).
- **Fast startup & low RAM**: Disabling `wgpu` in favor of `tiny-skia` avoids heavy Vulkan/Metal/DirectX shader compilation and GPU driver allocations at startup, keeping cold startup well under a second and idle memory tiny.
- **Built-in features**: Native SVG vector icons, image thumbnails, QR code login widget, file drag-and-drop events, crisp text shaping, and Tokio async integration.
- **Trade-off**: Iced 0.14 does not yet expose full native AccessKit screen-reader trees out of the box. TeleFiles mitigates this with high-contrast palettes, clear labels, and keyboard navigation, and documents this limitation openly.

### Startup & Resource Discipline
1. Acquire single-instance lock (`telefiles.lock`) with PID + cmdline check.
2. Clean orphan temp files without touching dirty uploads or offline copies.
3. Load `config.json` and compact WAL SQLite cache (`index.sqlite`) locally.
4. Show the interactive native window immediately — zero cloud network calls block first paint.
5. Background tasks run on Tokio (`spawn_blocking` for filesystem/process probing) with bounded concurrency and explicit cancellation tokens.

### Data Compatibility & Safety
- **TeleDrive format**: `td1:` v1/v2 manifests, 512 MiB splitting above 2000 MiB, `teledrive.folders.json` CRDT merge (`ca` clock + tombstones), `TDFS` sealed folder state, internal file protection.
- **Encryption**: `TDE1` v1 1 MiB AES-256-GCM chunks, `tde1:` / `tdk1:` captions, `TDKB` v1/v2 key backups (PBKDF2-HMAC-SHA256, 310,000 iterations), Crockford Base32 recovery codes, P-256 ECDH device-to-device key transfer.
- **Atomic writes**: Configs, session data, keyrings, offline marks, transfer history, and sync state use sibling temp file + `fsync` + atomic `rename`, with `0600` permissions on Unix for secrets.
- **Non-destructive migration**: Importing from Teldra reads Teldra data strictly read-only, backs up existing TeleFiles files to `backups/pre-migration-<ts>/`, skips collisions, and supports rollback.
