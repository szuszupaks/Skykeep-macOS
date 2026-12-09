//! A backup's speed limit: the bytes it writes, held to an average of so many megabytes a second.
//!
//! A backup to a NAS over the network, left at full speed, fills the link and keeps the NAS's
//! disks busy for hours. With a limit, every file the backup writes spends from a bucket that
//! fills at the limit's rate (and holds at most one second of it); a write the bucket can't
//! cover waits until it can. Photos spend as their bytes arrive, iCloud Drive's files once each
//! is whole, so a single large file may arrive faster but the average holds.
//!
//! One limit for the whole process: the backup is one backup, whichever passes run.

use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Bucket {
    /// Bytes a second; 0 is no limit.
    rate: u64,
    /// What may be written now without waiting. Negative: owed, waited out by the writer.
    tokens: f64,
    filled: Instant,
}

static BUCKET: Mutex<Option<Bucket>> = Mutex::new(None);

const MB: u64 = 1024 * 1024;

/// The limit, in megabytes a second; 0 takes it away.
pub fn set_limit(mb_per_second: u32) {
    let rate = u64::from(mb_per_second) * MB;
    let mut bucket = BUCKET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *bucket = (rate > 0).then(|| Bucket {
        rate,
        tokens: rate as f64,
        filled: Instant::now(),
    });
}

/// The limit now, in megabytes a second; 0 is none.
pub fn limit() -> u32 {
    BUCKET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map_or(0, |b| u32::try_from(b.rate / MB).unwrap_or(u32::MAX))
}

/// How long a write of `bytes` must wait to keep to the limit, counting it as written.
fn owe(bytes: u64, now: Instant) -> Duration {
    let mut guard = BUCKET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(b) = guard.as_mut() else {
        return Duration::ZERO;
    };
    let rate = b.rate as f64;
    let elapsed = now.saturating_duration_since(b.filled).as_secs_f64();
    b.tokens = (b.tokens + elapsed * rate).min(rate);
    b.filled = now;
    b.tokens -= bytes as f64;
    if b.tokens >= 0.0 {
        Duration::ZERO
    } else {
        Duration::from_secs_f64(-b.tokens / rate)
    }
}

/// `bytes` were written: wait as long as the limit asks. No limit, no wait.
pub async fn spend(bytes: u64) {
    let wait = owe(bytes, Instant::now());
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests share the one bucket, so they run as one.
    #[test]
    fn the_bucket_holds_the_average_and_no_limit_never_waits() {
        set_limit(0);
        assert_eq!(limit(), 0);
        assert_eq!(
            owe(10 * 1024 * MB, Instant::now()),
            Duration::ZERO,
            "no limit"
        );

        set_limit(60);
        assert_eq!(limit(), 60);
        let t0 = Instant::now();
        // A second's worth goes at once (the bucket starts full)…
        assert_eq!(owe(60 * MB, t0), Duration::ZERO);
        // …the next second's worth waits a second…
        let wait = owe(60 * MB, t0);
        assert!((wait.as_secs_f64() - 1.0).abs() < 0.01, "{wait:?}");
        // …and 600 MB more, written at once, owes ten more seconds.
        let wait = owe(600 * MB, t0);
        assert!((wait.as_secs_f64() - 11.0).abs() < 0.01, "{wait:?}");
        // Time passing pays it off: twelve seconds on, nothing is owed for a small write.
        assert_eq!(owe(1, t0 + Duration::from_secs(12)), Duration::ZERO);
        // An idle hour does not build up more than a second of credit.
        let later = t0 + Duration::from_secs(3600);
        assert_eq!(owe(60 * MB, later), Duration::ZERO);
        assert!(owe(60 * MB, later) > Duration::from_millis(990));

        set_limit(0);
    }
}
