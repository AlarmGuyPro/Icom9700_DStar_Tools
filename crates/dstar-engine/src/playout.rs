//! Re-paces one reflector stream for the radio.
//!
//! Frames arrive from the internet in bursts: 5 to 20 ms of jitter and
//! gaps of 50 to 100 ms or more are normal. Passed straight through, the
//! radio's small buffer runs dry and the audio breaks up. This holds a
//! short buffer (`PREFILL`) and hands out exactly one frame every 20 ms,
//! by frame number:
//!
//! * a frame that is lost (later ones have arrived) is replaced by AMBE
//!   silence, with the right sync or filler slow data, so the radio's
//!   frame counter and superframe sync stay intact;
//! * if nothing newer has arrived yet, playback waits a frame instead, so
//!   a sender whose clock runs slow doesn't cause a steady trickle of
//!   silence and dropped frames;
//! * a frame that arrives after its slot has passed is dropped;
//! * if the stream stops without an end frame, an end frame is sent after
//!   `STALL_END`, so the radio stops receiving cleanly;
//! * if the buffer grows too deep (after a long stall), playback skips
//!   ahead so the delay doesn't keep growing.
//!
//! Sans-IO: feed it with [`Playout::header`] and [`Playout::voice`], call
//! [`Playout::poll`] every few milliseconds and send what it returns.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::dstar::{Dsvt, DsvtVoice, Header, FRAMES_PER_SUPERFRAME, SYNC_SLOW_DATA};

pub const FRAME: Duration = Duration::from_millis(20);
/// Delay added before the first frame plays.
pub const PREFILL: Duration = Duration::from_millis(120);
const PREFILL_FRAMES: u64 = PREFILL.as_millis() as u64 / 20;
/// After this long with nothing to play and nothing arriving, end the stream.
pub const STALL_END: Duration = Duration::from_millis(400);
/// Most frames (1 s) to hold ahead of the play position before skipping
/// ahead. Keeping audio matters more than a little extra delay, which
/// resets with every new transmission.
pub const MAX_DEPTH: u64 = 50;

/// AMBE for silence.
pub const AMBE_SILENCE: [u8; 9] = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];
/// Slow-data filler (0x66 0x66 0x66, scrambled).
pub const SLOW_FILLER: [u8; 3] = [0x16, 0x29, 0xF5];

#[derive(Debug, Default, Clone, Copy, PartialEq, serde::Serialize)]
pub struct PlayoutStats {
    pub played: u64,
    pub filled: u64,
    pub late: u64,
    pub skipped: u64,
    /// Streams that arrived while another was playing.
    pub waited: u64,
    /// Times playback waited 20 ms for a frame that was on its way.
    pub stretched: u64,
}

struct Active {
    stream_id: u16,
    /// Time frame index `base` is due.
    start: Instant,
    base: u64,
    /// Index of the next frame to play.
    next: u64,
    /// Index of the newest frame received (to place the next counter).
    newest: Option<u64>,
    last_rx: Instant,
    buf: BTreeMap<u64, DsvtVoice>,
    ended: bool,
    /// Playback paused because nothing arrived; refill before resuming.
    holding: bool,
}

#[derive(Default)]
pub struct Playout {
    cur: Option<Active>,
    last_header: Option<(u16, Header)>,
    /// Streams that sent their end frame (late strays are dropped).
    ended_streams: std::collections::HashSet<u16>,
    out: Vec<Vec<u8>>,
    pub stats: PlayoutStats,
}

impl Playout {
    pub fn new() -> Self {
        Self::default()
    }

    /// A stream header. Sent at once (5 times, as xlxd does for G3).
    ///
    /// While another stream is still arriving, the new one waits, as on a
    /// repeater: first come, first served. Reflectors often send the same
    /// transmission twice a few milliseconds apart (by two routes), and
    /// cutting into a stream the radio is receiving makes it think a
    /// second station is calling it, so it beeps and tries to answer.
    /// The waiting stream joins (header and all) if it is still going
    /// when this one ends.
    pub fn header(&mut self, stream_id: u16, header: &Header, now: Instant) {
        if self.cur.as_ref().is_some_and(|a| a.stream_id == stream_id) {
            return;
        }
        if self
            .cur
            .as_ref()
            .is_some_and(|a| !a.ended && now.duration_since(a.last_rx) < STALL_END)
        {
            self.last_header = Some((stream_id, header.clone()));
            self.stats.waited += 1;
            return;
        }
        self.finish();
        self.last_header = Some((stream_id, header.clone()));
        let pkt = Dsvt::header_packet(stream_id, header);
        for _ in 0..5 {
            self.out.push(pkt.clone());
        }
        self.cur = Some(Active::new(stream_id, now));
    }

    pub fn voice(&mut self, v: DsvtVoice, now: Instant) {
        match &self.cur {
            Some(a) if a.stream_id == v.stream_id => {}
            Some(a) if !a.ended => return, // another stream is playing
            _ => {
                if self.ended_streams.contains(&v.stream_id) {
                    return; // already got its end frame
                }
                // A stream we ended after a stall that has resumed, or one
                // joined without a header: (re)send its header if known.
                self.finish();
                if let Some((id, h)) = &self.last_header {
                    if *id == v.stream_id {
                        let pkt = Dsvt::header_packet(*id, h);
                        for _ in 0..5 {
                            self.out.push(pkt.clone());
                        }
                    }
                }
                self.cur = Some(Active::new(v.stream_id, now));
            }
        }
        let a = self.cur.as_mut().unwrap();
        a.last_rx = now;
        let idx = a.place(v.seq);
        if a.newest.is_none() || a.holding {
            // First frame, or resuming after a pause: start (again) from
            // this frame, with a fresh buffer's worth of delay.
            a.holding = false;
            if a.newest.is_none() || idx > a.next {
                a.next = idx;
            }
            a.retime(now + PREFILL);
        }
        if a.newest.is_none_or(|n| idx > n) {
            a.newest = Some(idx);
        }
        if idx < a.next {
            self.stats.late += 1;
            return;
        }
        a.buf.insert(idx, v);
        // Too deep: skip ahead so the delay stays bounded.
        let newest = a.newest.unwrap_or(idx);
        if newest >= a.next + MAX_DEPTH {
            let new_next = newest + 1 - PREFILL_FRAMES;
            self.stats.skipped += new_next - a.next;
            a.buf = a.buf.split_off(&new_next);
            a.next = new_next;
            a.retime(now);
        }
    }

    /// Packets to send to the radio now.
    pub fn poll(&mut self, now: Instant) -> Vec<Vec<u8>> {
        let mut real_end = false;
        if let Some(a) = &mut self.cur {
            while !a.ended && a.due(a.next) <= now {
                let seq = (a.next % FRAMES_PER_SUPERFRAME as u64) as u8;
                let frame = match a.buf.remove(&a.next) {
                    Some(v) => {
                        self.stats.played += 1;
                        real_end = v.last;
                        v
                    }
                    None if a.buf.is_empty() && now.duration_since(a.last_rx) >= STALL_END => {
                        // The stream stopped without an end frame.
                        let mut v = filler(a.stream_id, seq);
                        v.last = true;
                        v
                    }
                    None if a.buf.is_empty() && now.duration_since(a.last_rx) > PREFILL => {
                        // Nothing arriving: hold the slot open without
                        // drifting, and wait to see whether it resumes.
                        a.start += FRAME;
                        a.holding = true;
                        break;
                    }
                    None if a.buf.is_empty() => {
                        // Still arriving, just not this frame yet: the
                        // sender's clock runs a little slow, or this one is
                        // a few ms late. Wait one frame rather than play
                        // silence and then throw the real frame away.
                        a.start += FRAME;
                        self.stats.stretched += 1;
                        break;
                    }
                    None => {
                        self.stats.filled += 1;
                        filler(a.stream_id, seq)
                    }
                };
                let mut frame = frame;
                frame.seq = seq;
                if frame.last {
                    a.ended = true;
                }
                self.out.push(Dsvt::voice_packet(&frame));
                a.next += 1;
            }
            if a.ended {
                if real_end {
                    self.ended_streams.insert(a.stream_id);
                }
                self.cur = None;
            }
        }
        std::mem::take(&mut self.out)
    }

    /// Ends the current stream at once with an end frame.
    fn finish(&mut self) {
        if let Some(a) = self.cur.take() {
            if !a.ended {
                let seq = (a.next % FRAMES_PER_SUPERFRAME as u64) as u8;
                let mut v = filler(a.stream_id, seq);
                v.last = true;
                self.out.push(Dsvt::voice_packet(&v));
            }
        }
    }

    pub fn is_playing(&self) -> bool {
        self.cur.is_some()
    }
}

impl Active {
    fn new(stream_id: u16, now: Instant) -> Self {
        Self {
            stream_id,
            start: now + PREFILL,
            base: 0,
            next: 0,
            newest: None,
            last_rx: now,
            buf: BTreeMap::new(),
            ended: false,
            holding: false,
        }
    }

    /// Makes the next frame due at `at`.
    fn retime(&mut self, at: Instant) {
        self.start = at;
        self.base = self.next;
    }

    fn due(&self, idx: u64) -> Instant {
        self.start + FRAME * (idx.saturating_sub(self.base) as u32)
    }

    /// Turns a 0..20 frame counter into a running frame index, choosing the
    /// index nearest the newest one seen.
    fn place(&self, seq: u8) -> u64 {
        let n = FRAMES_PER_SUPERFRAME as u64;
        let seq = seq as u64 % n;
        let Some(newest) = self.newest else {
            // First voice frame: line it up with the play position.
            let base = self.next - self.next % n;
            let idx = base + seq;
            return if idx < self.next { idx + n } else { idx };
        };
        let base = newest - newest % n;
        [base.wrapping_sub(n), base, base + n]
            .into_iter()
            .filter(|b| *b <= u64::MAX - n)
            .map(|b| b + seq)
            .min_by_key(|i| i.abs_diff(newest))
            .unwrap()
    }
}

fn filler(stream_id: u16, seq: u8) -> DsvtVoice {
    DsvtVoice {
        stream_id,
        seq,
        last: false,
        ambe: AMBE_SILENCE,
        slow_data: if seq == 0 {
            SYNC_SLOW_DATA
        } else {
            SLOW_FILLER
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(seq: u8, last: bool) -> DsvtVoice {
        DsvtVoice {
            stream_id: 7,
            seq,
            last,
            ambe: [seq; 9],
            slow_data: if seq == 0 { SYNC_SLOW_DATA } else { [1, 2, 3] },
        }
    }

    fn played(pkts: &[Vec<u8>]) -> Vec<(u8, u8, bool)> {
        pkts.iter()
            .filter_map(|p| match Dsvt::parse(p)? {
                Dsvt::Voice { voice, .. } => Some((voice.seq, voice.ambe[0], voice.last)),
                _ => None,
            })
            .collect()
    }

    fn header() -> Header {
        Header::parse(&{
            let h = Header {
                flags: [0; 3],
                rpt2: crate::Callsign::new("REF030 C"),
                rpt1: crate::Callsign::new("ZL1ECG B"),
                ur: crate::Callsign::new("CQCQCQ"),
                my: crate::Callsign::new("ZL1ECG"),
                suffix: *b"9700",
            };
            h.encode()
        })
        .unwrap()
        .0
    }

    #[test]
    fn evens_out_bursts_and_fills_gaps() {
        let t0 = Instant::now();
        let mut p = Playout::new();
        p.header(7, &header(), t0);
        let mut out = p.poll(t0);
        assert_eq!(out.len(), 5, "header sent five times at once");
        // Frames 0..4 arrive in one burst, frame 5 is lost, 6..9 arrive late
        // but in time for their slots.
        for s in 0..5 {
            p.voice(v(s, false), t0);
        }
        for s in 6..10 {
            p.voice(v(s, false), t0 + Duration::from_millis(150));
        }
        p.voice(v(10, true), t0 + Duration::from_millis(200));
        let mut t = t0;
        while t < t0 + Duration::from_millis(400) {
            t += Duration::from_millis(5);
            out.extend(p.poll(t));
        }
        let got = played(&out);
        let seqs: Vec<u8> = got.iter().map(|g| g.0).collect();
        assert_eq!(seqs, (0..=10).collect::<Vec<u8>>());
        assert_eq!(got[5].1, AMBE_SILENCE[0], "lost frame filled with silence");
        assert!(got[10].2, "end frame passed on");
        assert_eq!(p.stats.filled, 1);
        assert!(!p.is_playing());
    }

    #[test]
    fn plays_one_frame_every_20_ms() {
        let t0 = Instant::now();
        let mut p = Playout::new();
        p.header(7, &header(), t0);
        p.poll(t0);
        for s in 0..20 {
            p.voice(v(s, false), t0);
        }
        let mut times = vec![];
        let mut t = t0;
        while t < t0 + Duration::from_millis(500) {
            t += Duration::from_millis(1);
            for _ in played(&p.poll(t)) {
                times.push(t.duration_since(t0).as_millis());
            }
        }
        assert_eq!(times[0], PREFILL.as_millis());
        for w in times.windows(2).take(18) {
            assert_eq!(w[1] - w[0], 20);
        }
    }

    #[test]
    fn ends_a_stream_that_stops_without_an_end_frame() {
        let t0 = Instant::now();
        let mut p = Playout::new();
        p.header(7, &header(), t0);
        for s in 0..3 {
            p.voice(v(s, false), t0);
        }
        let mut out = vec![];
        let mut t = t0;
        while t < t0 + Duration::from_secs(2) {
            t += Duration::from_millis(5);
            out.extend(p.poll(t));
        }
        let got = played(&out);
        assert!(got.last().unwrap().2, "an end frame was sent");
        assert!(got.len() < 12, "no long run of silence: {}", got.len());
        assert!(!p.is_playing());
    }

    #[test]
    fn counter_wraps_across_superframes() {
        let t0 = Instant::now();
        let mut p = Playout::new();
        p.header(7, &header(), t0);
        let mut out = vec![];
        let mut t = t0;
        for i in 0..50u64 {
            p.voice(v((i % 21) as u8, i == 49), t);
            t += FRAME;
            out.extend(p.poll(t));
        }
        while t < t0 + Duration::from_secs(2) {
            t += Duration::from_millis(5);
            out.extend(p.poll(t));
        }
        let got = played(&out);
        assert_eq!(got.len(), 50);
        assert_eq!(p.stats.filled, 0);
        assert!(got[49].2);
    }

    #[test]
    fn new_header_ends_a_stream_that_went_quiet() {
        let t0 = Instant::now();
        let mut p = Playout::new();
        p.header(7, &header(), t0);
        p.voice(v(0, false), t0);
        p.poll(t0 + Duration::from_millis(100));
        let later = t0 + STALL_END + Duration::from_millis(10);
        p.header(8, &header(), later);
        let out = p.poll(later);
        assert!(out
            .iter()
            .any(|b| matches!(Dsvt::parse(b), Some(Dsvt::Header { .. }))));
    }

    fn voice_ids(out: &[Vec<u8>]) -> Vec<u16> {
        out.iter()
            .filter_map(|b| match Dsvt::parse(b) {
                Some(Dsvt::Voice { voice, .. }) => Some(voice.stream_id),
                _ => None,
            })
            .collect()
    }

    fn vs(id: u16, seq: u8, last: bool) -> DsvtVoice {
        let mut x = v(seq, last);
        x.stream_id = id;
        x
    }

    #[test]
    fn a_sender_with_a_slow_clock_plays_without_gaps() {
        // 300 frames arriving every 21 ms instead of 20: 300 ms of drift.
        let t0 = Instant::now();
        let mut p = Playout::new();
        p.header(7, &header(), t0);
        let mut out = vec![];
        let mut t = t0;
        let mut next_rx = t0;
        let mut i = 0u32;
        while t < t0 + Duration::from_secs(8) {
            while i < 300 && next_rx <= t {
                p.voice(v((i % 21) as u8, i == 299), next_rx);
                i += 1;
                next_rx += Duration::from_millis(21);
            }
            out.extend(p.poll(t));
            t += Duration::from_millis(5);
        }
        let got = played(&out);
        assert_eq!(got.len(), 300);
        assert_eq!(p.stats.filled, 0, "no silence put in");
        assert_eq!(p.stats.late, 0, "no real frame thrown away");
        assert!(got[299].2);
    }

    #[test]
    fn a_second_stream_waits_for_the_first() {
        let t0 = Instant::now();
        let mut p = Playout::new();
        let mut out = vec![];
        let mut t = t0;
        p.header(7, &header(), t);
        // Stream 8 (the same talk by another route) starts 40 ms later.
        for i in 0..30u8 {
            p.voice(vs(7, i % 21, i == 29), t);
            if i == 2 {
                p.header(8, &header(), t);
            }
            if i >= 2 {
                p.voice(vs(8, (i - 2) % 21, false), t);
            }
            out.extend(p.poll(t));
            t += FRAME;
        }
        while t < t0 + Duration::from_secs(1) {
            t += Duration::from_millis(5);
            out.extend(p.poll(t));
        }
        let headers = out
            .iter()
            .filter(|b| matches!(Dsvt::parse(b), Some(Dsvt::Header { .. })))
            .count();
        assert_eq!(
            headers, 5,
            "only the first stream's header reached the radio"
        );
        let ids = voice_ids(&out);
        assert!(ids.iter().all(|i| *i == 7));
        assert_eq!(ids.len(), 30);
        assert_eq!(p.stats.waited, 1);
    }

    #[test]
    fn a_waiting_stream_joins_when_the_first_ends() {
        let t0 = Instant::now();
        let mut p = Playout::new();
        let mut out = vec![];
        let mut t = t0;
        p.header(7, &header(), t);
        p.voice(vs(7, 0, false), t);
        p.header(8, &header(), t);
        p.voice(vs(7, 1, true), t);
        out.extend(p.poll(t));
        for i in 0..40u8 {
            t += FRAME;
            p.voice(vs(8, i % 21, i == 39), t);
            out.extend(p.poll(t));
        }
        while t < t0 + Duration::from_secs(2) {
            t += Duration::from_millis(5);
            out.extend(p.poll(t));
        }
        let ids = voice_ids(&out);
        assert!(
            ids.contains(&8),
            "the second talker is heard after the first"
        );
        assert!(ids.last() == Some(&8));
    }
}
