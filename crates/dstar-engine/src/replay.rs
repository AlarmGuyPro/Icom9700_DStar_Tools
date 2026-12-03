//! Test transmissions: keeps the last transmission heard from the
//! reflector and the last one from the radio, and plays one back to the
//! radio on demand ("Play last again"), or the radio's own straight after
//! it ends ("Echo test", a local parrot).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::dstar::dsvt::DsvtVoice;
use crate::dstar::header::Header;
use crate::playout::Playout;

/// Longest recording kept: 3 minutes of 20 ms frames.
const MAX_FRAMES: usize = 9_000;
const FRAME: Duration = Duration::from_millis(20);
/// Pause between the end of your transmission and the echo.
pub const ECHO_DELAY: Duration = Duration::from_millis(1_500);

#[derive(Clone)]
pub struct Recording {
    pub header: Header,
    pub frames: Vec<DsvtVoice>,
}

#[derive(Default)]
struct Rec {
    stream_id: u16,
    header: Option<Header>,
    frames: Vec<DsvtVoice>,
}

impl Rec {
    fn header(&mut self, stream_id: u16, h: &Header) {
        if self.stream_id != stream_id || self.header.is_none() {
            *self = Rec {
                stream_id,
                header: Some(h.clone()),
                frames: Vec::new(),
            };
        }
    }
    fn voice(&mut self, v: &DsvtVoice) -> Option<Recording> {
        if v.stream_id != self.stream_id || self.header.is_none() {
            return None;
        }
        if self.frames.len() < MAX_FRAMES {
            self.frames.push(v.clone());
        }
        if v.last {
            return self.take();
        }
        None
    }
    fn take(&mut self) -> Option<Recording> {
        let header = self.header.take()?;
        let frames = std::mem::take(&mut self.frames);
        (frames.len() > 5).then_some(Recording { header, frames })
    }
}

struct Playing {
    stream_id: u16,
    frames: VecDeque<DsvtVoice>,
    next: Instant,
}

#[derive(Default)]
pub struct Replay {
    reflector: Rec,
    radio: Rec,
    pub last_reflector: Option<Recording>,
    pub last_radio: Option<Recording>,
    pub echo: bool,
    pending: Option<(Recording, Instant)>,
    playing: Option<Playing>,
    next_id: u16,
}

impl Replay {
    pub fn reflector_header(&mut self, stream_id: u16, h: &Header) {
        self.reflector.header(stream_id, h);
    }
    pub fn reflector_voice(&mut self, v: &DsvtVoice) {
        if let Some(r) = self.reflector.voice(v) {
            self.last_reflector = Some(r);
        }
    }
    /// A reflector stream ended without an end frame we saw.
    pub fn reflector_end(&mut self, stream_id: u16) {
        if self.reflector.stream_id == stream_id {
            if let Some(r) = self.reflector.take() {
                self.last_reflector = Some(r);
            }
        }
    }
    pub fn radio_header(&mut self, stream_id: u16, h: &Header) {
        self.radio.header(stream_id, h);
    }
    pub fn radio_voice(&mut self, v: &DsvtVoice, now: Instant) {
        if let Some(r) = self.radio.voice(v) {
            self.radio_done(r, now);
        }
    }
    pub fn radio_end(&mut self, stream_id: u16, now: Instant) {
        if self.radio.stream_id == stream_id {
            if let Some(r) = self.radio.take() {
                self.radio_done(r, now);
            }
        }
    }
    fn radio_done(&mut self, r: Recording, now: Instant) {
        if self.echo {
            self.pending = Some((r.clone(), now + ECHO_DELAY));
        }
        self.last_radio = Some(r);
    }

    /// Plays a recording to the radio from now.
    pub fn play(&mut self, r: Recording, now: Instant) {
        self.pending = Some((r, now));
    }

    pub fn is_playing(&self) -> bool {
        self.playing.is_some() || self.pending.is_some()
    }

    /// Feeds the playout one frame per 20 ms. Call often.
    pub fn pace(&mut self, playout: &mut Playout, now: Instant) {
        if let Some((_, at)) = &self.pending {
            if *at <= now && self.playing.is_none() {
                let (r, _) = self.pending.take().unwrap();
                // Our own stream ids, well away from real ones.
                self.next_id = self.next_id.wrapping_add(1);
                let stream_id = 0xEC00 | (self.next_id & 0xFF);
                playout.header(stream_id, &r.header, now);
                let mut frames: VecDeque<DsvtVoice> = r
                    .frames
                    .into_iter()
                    .map(|mut f| {
                        f.stream_id = stream_id;
                        f.last = false;
                        f
                    })
                    .collect();
                if let Some(f) = frames.back_mut() {
                    f.last = true;
                }
                self.playing = Some(Playing {
                    stream_id,
                    frames,
                    next: now,
                });
            }
        }
        let Some(p) = &mut self.playing else { return };
        while p.next <= now {
            match p.frames.pop_front() {
                Some(f) => {
                    debug_assert_eq!(f.stream_id, p.stream_id);
                    playout.voice(f, now);
                    p.next += FRAME;
                }
                None => {
                    self.playing = None;
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Callsign;

    fn hdr() -> Header {
        Header {
            flags: [0; 3],
            rpt2: Callsign::new("REF001 C"),
            rpt1: Callsign::new("M9KKB  D"),
            ur: Callsign::new("CQCQCQ"),
            my: Callsign::new("M9KKB"),
            suffix: *b"5200",
        }
    }
    fn v(id: u16, seq: u8, last: bool) -> DsvtVoice {
        DsvtVoice {
            stream_id: id,
            seq,
            last,
            ambe: [0; 9],
            slow_data: [0; 3],
        }
    }

    #[test]
    fn records_and_replays_all_frames() {
        let mut r = Replay::default();
        r.reflector_header(7, &hdr());
        for i in 0..50u8 {
            r.reflector_voice(&v(7, i % 21, i == 49));
        }
        let rec = r.last_reflector.clone().unwrap();
        assert_eq!(rec.frames.len(), 50);
        let mut p = Playout::new();
        let t0 = Instant::now();
        r.play(rec, t0);
        let mut sent = 0;
        let mut t = t0;
        for _ in 0..400 {
            r.pace(&mut p, t);
            sent += p.poll(t).iter().filter(|pkt| pkt.len() == 27).count();
            t += Duration::from_millis(5);
        }
        assert!(!r.is_playing());
        assert_eq!(p.stats.played, 50);
        assert_eq!(sent, 50);
    }

    #[test]
    fn echo_waits_then_plays() {
        let mut r = Replay {
            echo: true,
            ..Default::default()
        };
        let t0 = Instant::now();
        r.radio_header(9, &hdr());
        for i in 0..30u8 {
            r.radio_voice(&v(9, i % 21, false), t0);
        }
        r.radio_end(9, t0);
        assert!(r.is_playing());
        let mut p = Playout::new();
        r.pace(&mut p, t0 + Duration::from_millis(100));
        assert!(!p.is_playing());
        r.pace(&mut p, t0 + ECHO_DELAY);
        assert!(p.is_playing());
    }
}
