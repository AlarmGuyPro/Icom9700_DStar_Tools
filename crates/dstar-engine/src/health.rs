//! Voice stream health: lost frames, duplicates and timing jitter.
//!
//! Voice frames should arrive every 20 ms with a counter that runs 0 to 20.
//! Gaps in the counter are lost frames. Jitter is the smoothed difference
//! between when a frame arrived and when it should have arrived relative to
//! the previous one (the RFC 3550 interarrival jitter estimate).

use std::time::{Duration, Instant};

use serde::Serialize;

use crate::dstar::{FRAMES_PER_SUPERFRAME, FRAME_INTERVAL_MS};

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct StreamHealthSummary {
    pub frames_received: u64,
    pub frames_lost: u64,
    pub duplicates: u64,
    pub headers_received: u64,
    pub ended_cleanly: bool,
    pub duration_ms: u64,
    /// Smoothed interarrival jitter in milliseconds.
    pub jitter_ms: f64,
    /// Largest gap seen between two frames, in milliseconds.
    pub max_gap_ms: f64,
    /// Lost frames as a percentage of frames expected.
    pub loss_percent: f64,
}

#[derive(Debug, Clone)]
pub struct StreamHealth {
    started: Instant,
    last_at: Option<Instant>,
    last_seq: Option<u8>,
    frames_received: u64,
    frames_lost: u64,
    duplicates: u64,
    headers_received: u64,
    ended_cleanly: bool,
    jitter: f64,
    max_gap: Duration,
}

impl StreamHealth {
    pub fn new(at: Instant) -> Self {
        Self {
            started: at,
            last_at: None,
            last_seq: None,
            frames_received: 0,
            frames_lost: 0,
            duplicates: 0,
            headers_received: 0,
            ended_cleanly: false,
            jitter: 0.0,
            max_gap: Duration::ZERO,
        }
    }

    pub fn on_header(&mut self) {
        self.headers_received += 1;
    }

    pub fn on_voice(&mut self, seq: u8, last: bool, at: Instant) {
        let seq = seq % FRAMES_PER_SUPERFRAME;
        if last {
            self.ended_cleanly = true;
        }
        let (Some(prev_seq), Some(prev_at)) = (self.last_seq, self.last_at) else {
            self.frames_received += 1;
            self.last_seq = Some(seq);
            self.last_at = Some(at);
            return;
        };
        if seq == prev_seq {
            self.duplicates += 1;
            return;
        }
        let advance = ((seq + FRAMES_PER_SUPERFRAME - prev_seq) % FRAMES_PER_SUPERFRAME) as u64;
        // A counter that moved back a little is a late, out-of-order frame:
        // count it as received but don't treat it as a jump forward.
        if advance > 15 {
            self.frames_received += 1;
            self.frames_lost = self.frames_lost.saturating_sub(1);
            return;
        }
        self.frames_lost += advance - 1;
        self.frames_received += 1;

        let gap = at.saturating_duration_since(prev_at);
        if gap > self.max_gap {
            self.max_gap = gap;
        }
        let expected_ms = (advance * FRAME_INTERVAL_MS) as f64;
        let d = (gap.as_secs_f64() * 1000.0 - expected_ms).abs();
        self.jitter += (d - self.jitter) / 16.0;

        self.last_seq = Some(seq);
        self.last_at = Some(at);
    }

    pub fn idle_for(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.last_at.unwrap_or(self.started))
    }

    pub fn summary(&self) -> StreamHealthSummary {
        let end = self.last_at.unwrap_or(self.started);
        let expected = self.frames_received + self.frames_lost;
        StreamHealthSummary {
            frames_received: self.frames_received,
            frames_lost: self.frames_lost,
            duplicates: self.duplicates,
            headers_received: self.headers_received,
            ended_cleanly: self.ended_cleanly,
            duration_ms: end.saturating_duration_since(self.started).as_millis() as u64,
            jitter_ms: (self.jitter * 10.0).round() / 10.0,
            max_gap_ms: (self.max_gap.as_secs_f64() * 10_000.0).round() / 10.0,
            loss_percent: if expected == 0 {
                0.0
            } else {
                ((self.frames_lost as f64 * 1000.0 / expected as f64).round()) / 10.0
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn perfect_stream() {
        let t0 = Instant::now();
        let mut h = StreamHealth::new(t0);
        h.on_header();
        for i in 0..63u64 {
            h.on_voice((i % 21) as u8, i == 62, t0 + ms(20 * i));
        }
        let s = h.summary();
        assert_eq!(s.frames_received, 63);
        assert_eq!(s.frames_lost, 0);
        assert_eq!(s.jitter_ms, 0.0);
        assert!(s.ended_cleanly);
        assert_eq!(s.duration_ms, 1240);
    }

    #[test]
    fn counts_gaps_across_wrap_and_duplicates() {
        let t0 = Instant::now();
        let mut h = StreamHealth::new(t0);
        h.on_voice(19, false, t0);
        h.on_voice(1, false, t0 + ms(60)); // 20 and 0 lost
        h.on_voice(1, false, t0 + ms(61)); // duplicate
        h.on_voice(2, false, t0 + ms(80));
        let s = h.summary();
        assert_eq!(s.frames_received, 3);
        assert_eq!(s.frames_lost, 2);
        assert_eq!(s.duplicates, 1);
        assert_eq!(s.loss_percent, 40.0);
    }

    #[test]
    fn jitter_grows_with_uneven_timing() {
        let t0 = Instant::now();
        let mut h = StreamHealth::new(t0);
        let mut t = t0;
        for i in 0..40u64 {
            t += if i % 2 == 0 { ms(10) } else { ms(30) };
            h.on_voice((i % 21) as u8, false, t);
        }
        let s = h.summary();
        assert!(s.jitter_ms > 5.0, "{s:?}");
        assert_eq!(s.max_gap_ms, 30.0);
    }
}
