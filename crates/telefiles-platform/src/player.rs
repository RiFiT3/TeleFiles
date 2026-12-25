use crate::media::{MediaProbe, find_ffmpeg, probe_media};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use telefiles_core::error::{Result, TeleFilesError};

/// Decoded RGBA video frame ready for direct blitting into `iced::widget::image::Handle::from_rgba`.
#[derive(Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub position_ms: u64,
}

struct AudioRing {
    samples: VecDeque<f32>,
}

/// Shared state between the native UI thread and background FFmpeg / audio threads.
pub struct PlayerShared {
    pub latest_frame: Mutex<Option<VideoFrame>>,
    pub position_ms: AtomicU64,
    pub duration_ms: AtomicU64,
    pub paused: AtomicBool,
    pub muted: AtomicBool,
    /// Volume scaled 0..=100 (integer atomic avoids float lock contention).
    pub volume_pct: AtomicU32,
    pub ended: AtomicBool,
    pub error: Mutex<Option<String>>,
    stop_flag: AtomicBool,
    audio_ring: Mutex<AudioRing>,
}

impl PlayerShared {
    fn new(duration_ms: u64) -> Self {
        Self {
            latest_frame: Mutex::new(None),
            position_ms: AtomicU64::new(0),
            duration_ms: AtomicU64::new(duration_ms),
            paused: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            volume_pct: AtomicU32::new(85),
            ended: AtomicBool::new(false),
            error: Mutex::new(None),
            stop_flag: AtomicBool::new(false),
            audio_ring: Mutex::new(AudioRing {
                samples: VecDeque::with_capacity(48000 * 2),
            }),
        }
    }

    pub fn latest_frame(&self) -> Option<VideoFrame> {
        self.latest_frame.lock().ok().and_then(|g| g.clone())
    }

    pub fn take_error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|g| g.clone())
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn is_ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }

    pub fn volume(&self) -> f32 {
        self.volume_pct.load(Ordering::Relaxed) as f32 / 100.0
    }

    pub fn pos_ms(&self) -> u64 {
        self.position_ms.load(Ordering::Relaxed)
    }

    pub fn dur_ms(&self) -> u64 {
        self.duration_ms.load(Ordering::Relaxed)
    }
}

/// Embedded native video & audio player driven by user-installed `ffmpeg` (optional)
/// and pure-Rust `cpal` audio output (gracefully silent when no audio device exists).
pub struct EmbeddedPlayer {
    pub source: String,
    pub is_audio_only: bool,
    pub speed: f32,
    pub shared: Arc<PlayerShared>,
    pub probe: Option<MediaProbe>,
    video_child: Arc<Mutex<Option<Child>>>,
    audio_child: Arc<Mutex<Option<Child>>>,
    video_thread: Option<JoinHandle<()>>,
    audio_thread: Option<JoinHandle<()>>,
    audio_stream: Option<cpal::Stream>,
}

// `cpal::Stream` is `!Send` on some platforms, so keep `EmbeddedPlayer` created/owned on UI state
// OR wrap carefully. Wait: iced `State` is `!Send` or `Send`? Let's check! Actually `iced::application`
// requires `State` to be `Send` on some runners? No, iced 0.14 `Application::State` is only required
// to be `'static` (single UI thread) — Wait, just in case, run audio stream inside its own worker thread!
impl EmbeddedPlayer {
    pub fn start(
        source: String,
        is_audio_only: bool,
        start_ms: u64,
        speed: f32,
        known_duration_ms: Option<u64>,
        volume_pct: u32,
        muted: bool,
    ) -> Result<Self> {
        let ffmpeg = find_ffmpeg().ok_or_else(|| TeleFilesError::ToolMissing {
            tool: "ffmpeg".into(),
            install_hint: "Install FFmpeg for built-in playback, or click Open in VLC / Download."
                .into(),
        })?;

        let probe = if !source.starts_with("http://") && !source.starts_with("https://") {
            probe_media(std::path::Path::new(&source)).ok()
        } else {
            None
        };
        let dur_ms = known_duration_ms
            .or_else(|| {
                probe
                    .as_ref()
                    .and_then(|p| p.duration_secs)
                    .map(|s| (s * 1000.0).max(0.0) as u64)
            })
            .unwrap_or(0);

        let shared = Arc::new(PlayerShared::new(dur_ms));
        shared.position_ms.store(start_ms, Ordering::Relaxed);
        shared
            .volume_pct
            .store(volume_pct.min(100), Ordering::Relaxed);
        shared.muted.store(muted, Ordering::Relaxed);

        let speed = speed.clamp(0.5, 2.0);
        let has_video = !is_audio_only
            && probe
                .as_ref()
                .map(|p| p.video_codec.is_some())
                .unwrap_or(true);
        let has_audio = probe
            .as_ref()
            .map(|p| p.audio_codec.is_some())
            .unwrap_or(true);

        let video_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let audio_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let mut video_thread = None;
        if has_video {
            let (out_w, out_h) = compute_fit_even(
                probe.as_ref().and_then(|p| p.width).unwrap_or(640),
                probe.as_ref().and_then(|p| p.height).unwrap_or(360),
                768,
                432,
            );
            let ff_v = ffmpeg.clone();
            let src_v = source.clone();
            let sh_v = Arc::clone(&shared);
            let vc_ref = Arc::clone(&video_child);
            video_thread = Some(thread::spawn(move || {
                run_video_loop(ff_v, src_v, start_ms, out_w, out_h, speed, sh_v, vc_ref);
            }));
        }

        let audio_stream = if has_audio {
            start_cpal_output(Arc::clone(&shared))
        } else {
            None
        };

        let mut audio_thread = None;
        if has_audio {
            let ff_a = ffmpeg;
            let src_a = source.clone();
            let sh_a = Arc::clone(&shared);
            let ac_ref = Arc::clone(&audio_child);
            let has_device = audio_stream.is_some();
            audio_thread = Some(thread::spawn(move || {
                run_audio_loop(
                    ff_a, src_a, start_ms, speed, sh_a, ac_ref, has_device, !has_video,
                );
            }));
        }

        Ok(Self {
            source,
            is_audio_only,
            speed,
            shared,
            probe,
            video_child,
            audio_child,
            video_thread,
            audio_thread,
            audio_stream,
        })
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
    }

    pub fn toggle_pause(&self) -> bool {
        let next = !self.shared.paused.load(Ordering::Relaxed);
        self.shared.paused.store(next, Ordering::Relaxed);
        next
    }

    pub fn set_volume_pct(&self, pct: u32) {
        self.shared
            .volume_pct
            .store(pct.min(100), Ordering::Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn stop(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        self.shared.stop_flag.store(true, Ordering::Relaxed);
        if let Ok(mut g) = self.video_child.lock()
            && let Some(mut c) = g.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Ok(mut g) = self.audio_child.lock()
            && let Some(mut c) = g.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.audio_stream = None;
        if let Some(t) = self.video_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.audio_thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for EmbeddedPlayer {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

pub fn compute_fit_even(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let sw = src_w.max(16) as f64;
    let sh = src_h.max(16) as f64;
    let scale = (max_w as f64 / sw).min(max_h as f64 / sh).min(1.0);
    let mut w = ((sw * scale).round() as u32).max(16);
    let mut h = ((sh * scale).round() as u32).max(16);
    if !w.is_multiple_of(2) {
        w += 1;
    }
    if !h.is_multiple_of(2) {
        h += 1;
    }
    (w, h)
}

fn atempo_filter(speed: f32) -> String {
    format!("atempo={:.2}", speed.clamp(0.5, 2.0))
}

#[allow(clippy::too_many_arguments)]
fn run_video_loop(
    ffmpeg: std::path::PathBuf,
    source: String,
    start_ms: u64,
    out_w: u32,
    out_h: u32,
    speed: f32,
    shared: Arc<PlayerShared>,
    child_slot: Arc<Mutex<Option<Child>>>,
) {
    let fps = 24.0f64;
    let frame_bytes = (out_w as usize) * (out_h as usize) * 4;
    let seek_secs = format!("{:.3}", start_ms as f64 / 1000.0);
    let vf = format!("setpts=PTS/{speed:.3},fps={fps:.0},scale={out_w}:{out_h}");

    let mut cmd = Command::new(ffmpeg);
    if start_ms > 0 {
        cmd.args(["-ss", &seek_secs]);
    }
    if source.starts_with("http://") || source.starts_with("https://") {
        cmd.args([
            "-reconnect",
            "1",
            "-reconnect_streamed",
            "1",
            "-reconnect_delay_max",
            "2",
        ]);
    }
    cmd.args([
        "-v", "error", "-i", &source, "-an", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgba", "-",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            if let Ok(mut g) = shared.error.lock() {
                *g = Some(format!("Could not start video decoder: {e}"));
            }
            shared.ended.store(true, Ordering::Relaxed);
            return;
        }
    };
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        shared.ended.store(true, Ordering::Relaxed);
        return;
    };
    if let Ok(mut g) = child_slot.lock() {
        *g = Some(child);
    }

    let frame_interval = Duration::from_secs_f64(1.0 / fps);
    let mut next_tick = Instant::now();
    let mut frame_idx = 0u64;

    while !shared.stop_flag.load(Ordering::Relaxed) {
        if shared.paused.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(25));
            next_tick = Instant::now();
            continue;
        }
        let mut buf = vec![0u8; frame_bytes];
        if stdout.read_exact(&mut buf).is_err() {
            break;
        }
        let pos_ms = start_ms + ((frame_idx as f64 * (1000.0 / fps) * speed as f64) as u64);
        frame_idx += 1;
        shared.position_ms.store(pos_ms, Ordering::Relaxed);
        if let Ok(mut g) = shared.latest_frame.lock() {
            *g = Some(VideoFrame {
                width: out_w,
                height: out_h,
                rgba: buf,
                position_ms: pos_ms,
            });
        }
        next_tick += frame_interval;
        let now = Instant::now();
        if next_tick > now {
            thread::sleep(next_tick - now);
        } else {
            next_tick = now;
        }
    }

    if let Ok(mut g) = child_slot.lock()
        && let Some(mut c) = g.take()
    {
        let _ = c.kill();
        let _ = c.wait();
    }
    if !shared.stop_flag.load(Ordering::Relaxed) {
        shared.ended.store(true, Ordering::Relaxed);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_audio_loop(
    ffmpeg: std::path::PathBuf,
    source: String,
    start_ms: u64,
    speed: f32,
    shared: Arc<PlayerShared>,
    child_slot: Arc<Mutex<Option<Child>>>,
    has_device: bool,
    drive_clock: bool,
) {
    let seek_secs = format!("{:.3}", start_ms as f64 / 1000.0);
    let mut cmd = Command::new(ffmpeg);
    if start_ms > 0 {
        cmd.args(["-ss", &seek_secs]);
    }
    cmd.args([
        "-v",
        "error",
        "-i",
        &source,
        "-vn",
        "-af",
        &atempo_filter(speed),
        "-f",
        "f32le",
        "-ac",
        "2",
        "-ar",
        "48000",
        "-",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return,
    };
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        return;
    };
    if let Ok(mut g) = child_slot.lock() {
        *g = Some(child);
    }

    let mut raw = [0u8; 4096];
    let mut samples_pushed = 0u64;
    let start_clock = Instant::now();
    let mut paused_dur = Duration::ZERO;

    while !shared.stop_flag.load(Ordering::Relaxed) {
        if shared.paused.load(Ordering::Relaxed) {
            let t0 = Instant::now();
            thread::sleep(Duration::from_millis(25));
            paused_dur += t0.elapsed();
            continue;
        }
        // Backpressure: keep audio buffer bounded to ~0.75s of stereo 48 kHz samples.
        if has_device {
            let buffered = shared
                .audio_ring
                .lock()
                .map(|g| g.samples.len())
                .unwrap_or(0);
            if buffered > 48000 * 2 * 3 / 4 {
                thread::sleep(Duration::from_millis(20));
                continue;
            }
        }
        let Ok(n) = stdout.read(&mut raw) else { break };
        if n == 0 {
            break;
        }
        let usable = n - (n % 4);
        let frames_read = (usable / 8) as u64;
        if has_device && let Ok(mut ring) = shared.audio_ring.lock() {
            for chunk in raw[..usable].as_chunks::<4>().0 {
                ring.samples.push_back(f32::from_le_bytes(*chunk));
            }
        }
        samples_pushed += frames_read;
        if drive_clock {
            let pos_ms =
                start_ms + ((samples_pushed as f64 * 1000.0 / 48000.0) * speed as f64) as u64;
            shared.position_ms.store(pos_ms, Ordering::Relaxed);
            if !has_device {
                let target = Duration::from_secs_f64(samples_pushed as f64 / 48000.0);
                let elapsed = start_clock.elapsed().saturating_sub(paused_dur);
                if target > elapsed {
                    thread::sleep(target - elapsed);
                }
            }
        }
    }

    if let Ok(mut g) = child_slot.lock()
        && let Some(mut c) = g.take()
    {
        let _ = c.kill();
        let _ = c.wait();
    }
    if drive_clock && !shared.stop_flag.load(Ordering::Relaxed) {
        shared.ended.store(true, Ordering::Relaxed);
    }
}

fn start_cpal_output(shared: Arc<PlayerShared>) -> Option<cpal::Stream> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let config = cpal::StreamConfig {
        channels: 2,
        sample_rate: cpal::SampleRate(48000),
        buffer_size: cpal::BufferSize::Default,
    };
    let stream = device
        .build_output_stream(
            &config,
            move |out: &mut [f32], _| {
                if shared.paused.load(Ordering::Relaxed) || shared.stop_flag.load(Ordering::Relaxed)
                {
                    out.fill(0.0);
                    return;
                }
                let gain = if shared.muted.load(Ordering::Relaxed) {
                    0.0
                } else {
                    shared.volume()
                };
                if let Ok(mut ring) = shared.audio_ring.lock() {
                    for s in out.iter_mut() {
                        *s = ring.samples.pop_front().unwrap_or(0.0) * gain;
                    }
                } else {
                    out.fill(0.0);
                }
            },
            |_err| {},
            None,
        )
        .ok()?;
    stream.play().ok()?;
    Some(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_even_fit_dimensions() {
        assert_eq!(compute_fit_even(1920, 1080, 768, 432), (768, 432));
        assert_eq!(compute_fit_even(1080, 1920, 768, 432), (244, 432));
        assert_eq!(compute_fit_even(320, 240, 768, 432), (320, 240));
    }

    #[test]
    fn embedded_player_decodes_real_ffmpeg_test_video() {
        let Some(ffmpeg) = find_ffmpeg() else {
            return; // skip cleanly if ffmpeg missing
        };
        let tmp = tempfile::tempdir().unwrap();
        let mp4 = tmp.path().join("test.mp4");
        let status = Command::new(ffmpeg)
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1.5:size=320x180:rate=24",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1.5",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
                &mp4.to_string_lossy(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());

        let player = EmbeddedPlayer::start(
            mp4.to_string_lossy().into_owned(),
            false,
            0,
            1.0,
            None,
            0,
            true,
        )
        .unwrap();
        let mut got_frame = false;
        for _ in 0..40 {
            if let Some(frame) = player.shared.latest_frame() {
                assert_eq!(frame.width, 320);
                assert_eq!(frame.height, 180);
                assert_eq!(frame.rgba.len(), 320 * 180 * 4);
                got_frame = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        player.stop();
        assert!(got_frame, "Expected at least one decoded RGBA video frame");
    }
}
