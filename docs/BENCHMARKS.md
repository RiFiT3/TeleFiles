# TeleFiles vs Teldra Benchmarks

All numbers below were measured directly on the same headless Linux machine without altering Teldra's source code.

## Test Environment

| Property | Value |
|---|---|
| OS / Kernel | Ubuntu 24.04 (`Linux 6.18.65 x86_64 GNU/Linux`) |
| CPU | 4× Intel(R) Xeon(R) CPU @ 2.00 GHz |
| RAM | 15 GiB total (8.0 GiB swap) |
| Rust Toolchain | `rustc 1.100.0` (`profile.release`: `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, `panic = "abort"`) |
| Node.js Runtime | `v22.23.5` (running Teldra `01_Atual` after `npm ci`) |
| Display Server | Headless `Xvfb :98` (`1280×840×24`) for TeleFiles native GUI window |

## Head-to-Head Summary

| Metric | TeleFiles (Rust + Iced 0.14 `tiny-skia`) | Original Teldra (`server.js --fake`) | Comparison |
|---|---|---|---|
| **Startup (window mapped / server ready)** | **76.5 ms** warm (**63.38 ms** first state; **248.8 ms** first cold run) | **741.9 ms** (first run: 785.9 ms) | **3.0×–9.7× faster** |
| **Idle RSS (resident memory)** | **26,168 kB** (25.6 MiB, **includes full native GUI**) | **100,044 kB** (97.7 MiB, **Node.js server only**) | **3.82× less RAM** |
| **Peak HWM (high-water mark)** | **26,356 kB** (25.7 MiB) | **100,044 kB** (97.7 MiB) | **3.80× lower peak** |
| **Idle CPU (2 s sampling window)** | **0.00%** | **0.00%** | Equal |
| **10,000-file index insert** | **52.84 ms** | **61.22 ms** | **1.16× faster** |
| **500-item folder listing** | **0.366 ms** | **0.307 ms** | ~Equal (sub-ms) |
| **10,000-file substring search** | **4.298 ms** | **4.414 ms** | ~Equal (1.03× faster) |
| **10,000-file stats scan** | **0.349 ms** | **0.994 ms** | **2.85× faster** |
| **32 MiB `TDE1` AES-256-GCM encrypt** | **387.4 MB/s** (`82.61 ms`) | **224.2 MB/s** (`142.71 ms`) | **1.73× faster** |
| **32 MiB `TDE1` AES-256-GCM decrypt** | **419.3 MB/s** (`76.32 ms`) | **307.7 MB/s** (`103.99 ms`) | **1.36× faster** |
| **Standalone release binary size** | **25.3 MiB** (`26,544,672 bytes`, zero external runtime) | Requires Node.js + `node_modules` + Chromium/Edge | Self-contained |

> [!NOTE]
> **Measurement caveat:** The Teldra RSS/HWM and startup figures above measure **only Teldra's local Node.js backend (`node server.js serve --fake --porta 0`)** without launching the Chromium/Edge/Chrome `--app` browser window Teldra normally opens for its UI. In real desktop use, Teldra's total memory includes both Node.js and browser renderer/GPU processes, whereas TeleFiles' **25.6 MiB RSS** already includes the complete native GUI window, SVG icons, font rasterizer, SQLite WAL index engine, and Tokio runtime.

## Methodology

1. **Process startup & idle usage**:
   - **TeleFiles**: Launched `target/release/telefiles --bench-boot` against an empty temp `TELEFILES_DATA_DIR` on `Xvfb :98`, measured time until `TELEFILES_FIRST_STATE_MS` and until X11 mapped the `TeleFiles` window (`Xlib`), waited 2.0 s, read `VmRSS` / `VmHWM` from `/proc/<pid>/status`, and sampled `/proc/<pid>/stat` user+sys ticks across 2.0 s.
   - **Teldra**: Launched `node server.js serve --fake --porta 0` inside `/tmp/teldra-ref/01_Atual` with an empty temp `TELDRA_DATA`, measured time until stdout printed the listening `127.0.0.1` URL, waited 2.0 s, and read `VmRSS`, `VmHWM`, and 2.0 s CPU ticks identically.
2. **Core index & `TDE1` encryption throughput**:
   - **TeleFiles**: `cargo test --release -p telefiles-core --test perf_bench -- --nocapture` (`PERF_BENCH_INDEX` and `PERF_BENCH_TDE1`).
   - **Teldra**: Ran equivalent micro-benchmarks against Teldra's `src/index-store.js` and `src/cifra.js` in Node.js `v22.23.5` (32 MiB buffer encrypted and decrypted in 1 MiB `TDE1` AES-256-GCM chunks). Post-workload Node.js RSS reached `141,744 kB` (~138.4 MiB).
3. **Cross-runtime interoperability**:
   - Teldra's `src/cifra.js` generated a `TDE1` encrypted file payload, `tde1:` caption, and `TDKB v2` drive backup fixture; TeleFiles verified byte-exact decryption in `cargo test -p telefiles-core --test teldra_interop`.
4. **Honesty disclaimer**:
   - These measurements come from a single headless Linux x86_64 VM. Actual numbers vary with CPU architecture, OS window compositor, disk speed, display HiDPI scale, and live cloud network latency. No universal cross-hardware claims are implied.

## v0.2.0 Re-Verification (Same Linux Host, `Xvfb :97`)

Measured on `target/release/telefiles` (`v0.2.0`, adding embedded `ffmpeg` + `cpal` video/audio player, Chromecast/DLNA casting, HTTP/MTProto loopback proxy bridge, PKCE loopback OAuth, and SHA-256 `rclone` installer):

| Metric | TeleFiles v0.2.0 (measured) |
|---|---|
| `TELEFILES_FIRST_STATE_MS` (4 runs) | **47.80–52.89 ms** |
| X11 window mapped (`xdotool search`) | **19.2–21.3 ms** |
| Idle RSS (2 s after launch) | **26.8–27.3 MiB** (`27,400–27,988 kB`) |
| Idle CPU (2 s window) | **0.00%** |
| Release binary size (`strip = "symbols"`) | **27.0 MiB** (`28,332,576 bytes`) |
| Debian package size (`.deb`) | **9.3 MiB** (`9,704,228 bytes`) |

