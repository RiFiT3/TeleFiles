use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RateConfig {
    /// Minimum interval per token in milliseconds (default 50ms => 20 ops/s).
    pub interval_ms: u64,
    /// Maximum burst tokens available immediately (default 10).
    pub burst: u32,
    /// Concurrent upload/download worker count (default 4, max 16).
    pub workers: usize,
}

impl Default for RateConfig {
    fn default() -> Self {
        Self {
            interval_ms: 50,
            burst: 10,
            workers: 4,
        }
    }
}

impl RateConfig {
    pub fn normalized(self) -> Self {
        Self {
            interval_ms: self.interval_ms.clamp(5, 2000),
            burst: self.burst.clamp(1, 50),
            workers: self.workers.clamp(1, 16),
        }
    }

    /// Calculate token cost of a transfer chunk relative to 512 KiB (clamped to [0.05, 1.0]).
    pub fn chunk_weight(byte_len: usize) -> f64 {
        if byte_len == 0 {
            1.0
        } else {
            (byte_len as f64 / (512.0 * 1024.0)).clamp(0.05, 1.0)
        }
    }
}

struct BucketState {
    tokens: f64,
    last: Instant,
    paused_until: Option<Instant>,
}

/// Async token-bucket rate limiter protecting Telegram RPCs against FloodWait.
pub struct RateLimiter {
    interval_ms: f64,
    burst: f64,
    state: Mutex<BucketState>,
}

impl RateLimiter {
    pub fn new(cfg: RateConfig) -> Self {
        let cfg = cfg.normalized();
        Self {
            interval_ms: cfg.interval_ms as f64,
            burst: cfg.burst as f64,
            state: Mutex::new(BucketState {
                tokens: cfg.burst as f64,
                last: Instant::now(),
                paused_until: None,
            }),
        }
    }

    /// Pause outgoing calls for `duration` when Telegram returns FLOOD_WAIT.
    pub async fn backoff(&self, duration: Duration) {
        let until = Instant::now() + duration;
        let mut st = self.state.lock().await;
        st.paused_until = match st.paused_until {
            Some(prev) if prev > until => Some(prev),
            _ => Some(until),
        };
        st.tokens = 0.0;
    }

    /// Wait until `weight` tokens are available (weighted chunk cost in [0.05, 1.0]).
    pub async fn acquire(&self, weight: f64) {
        let cost = weight.clamp(0.05, 1.0);
        loop {
            let sleep_for = {
                let mut st = self.state.lock().await;
                let now = Instant::now();
                if let Some(until) = st.paused_until {
                    if now < until {
                        Some(until - now)
                    } else {
                        st.paused_until = None;
                        st.last = now;
                        None
                    }
                } else {
                    None
                }
                .unwrap_or_else(|| {
                    let elapsed_ms = now.duration_since(st.last).as_secs_f64() * 1000.0;
                    if elapsed_ms > 0.0 {
                        st.tokens = (st.tokens + elapsed_ms / self.interval_ms).min(self.burst);
                        st.last = now;
                    }
                    if st.tokens >= cost {
                        st.tokens -= cost;
                        Duration::ZERO
                    } else {
                        let wait_ms = ((cost - st.tokens) * self.interval_ms).ceil().max(1.0);
                        Duration::from_millis(wait_ms as u64)
                    }
                })
            };
            if sleep_for.is_zero() {
                return;
            }
            tokio::time::sleep(sleep_for).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_config_normalizes_and_weights_chunks() {
        let n = RateConfig {
            interval_ms: 1,
            burst: 999,
            workers: 0,
        }
        .normalized();
        assert_eq!(n.interval_ms, 5);
        assert_eq!(n.burst, 50);
        assert_eq!(n.workers, 1);

        assert!((RateConfig::chunk_weight(512 * 1024) - 1.0).abs() < 1e-9);
        assert!((RateConfig::chunk_weight(128 * 1024) - 0.25).abs() < 1e-9);
        assert!((RateConfig::chunk_weight(1024) - 0.05).abs() < 1e-9);
    }

    #[tokio::test]
    async fn token_bucket_enforces_spacing() {
        let limiter = RateLimiter::new(RateConfig {
            interval_ms: 20,
            burst: 2,
            workers: 2,
        });
        let start = Instant::now();
        limiter.acquire(1.0).await;
        limiter.acquire(1.0).await;
        limiter.acquire(1.0).await;
        assert!(start.elapsed() >= Duration::from_millis(18));
    }
}
