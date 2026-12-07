//! Follows D-STAR voice streams (by stream id) through a sequence of DSVT
//! packets: when they start, who is talking, their text message, when they
//! end, and how healthy they were.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::dstar::slowdata::SlowDataDecoder;
use crate::dstar::{Dsvt, Header};
use crate::health::{StreamHealth, StreamHealthSummary};

/// A stream with no frames for this long is treated as over.
pub const STREAM_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone)]
pub enum StreamEvent {
    Start {
        stream_id: u16,
        header: Option<Header>,
        crc_ok: bool,
    },
    /// The stream's text message, once all of it has arrived.
    Text { stream_id: u16, text: String },
    /// Where the station is, from the GPS data in its transmission.
    Position {
        stream_id: u16,
        position: crate::geo::Position,
    },
    End {
        stream_id: u16,
        header: Option<Header>,
        text: Option<String>,
        summary: StreamHealthSummary,
        timed_out: bool,
    },
}

struct Active {
    header: Option<Header>,
    text_sent: Option<String>,
    position_sent: Option<crate::geo::Position>,
    health: StreamHealth,
    slow: SlowDataDecoder,
}

#[derive(Default)]
pub struct StreamTracker {
    active: HashMap<u16, Active>,
}

impl StreamTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    pub fn on_packet(&mut self, pkt: &Dsvt, now: Instant) -> Vec<StreamEvent> {
        let mut events = vec![];
        let id = pkt.stream_id();
        self.active.entry(id).or_insert_with(|| {
            let (header, crc_ok) = match pkt {
                Dsvt::Header { header, crc_ok, .. } => (Some(header.clone()), *crc_ok),
                Dsvt::Voice { .. } => (None, false),
            };
            events.push(StreamEvent::Start {
                stream_id: id,
                header: header.clone(),
                crc_ok,
            });
            Active {
                header,
                text_sent: None,
                position_sent: None,
                health: StreamHealth::new(now),
                slow: SlowDataDecoder::new(),
            }
        });
        let a = self.active.get_mut(&id).expect("inserted above");
        match pkt {
            Dsvt::Header { header, .. } => {
                a.health.on_header();
                if a.header.is_none() {
                    a.header = Some(header.clone());
                }
            }
            Dsvt::Voice { voice, .. } => {
                a.health.on_voice(voice.seq, voice.last, now);
                a.slow.push(voice.seq, &voice.slow_data);
                if let Some(t) = a.slow.text() {
                    if a.text_sent.as_deref() != Some(t.as_str()) {
                        a.text_sent = Some(t.clone());
                        events.push(StreamEvent::Text {
                            stream_id: id,
                            text: t,
                        });
                    }
                }
                if let Some(p) = a.slow.position() {
                    if a.position_sent != Some(p) {
                        a.position_sent = Some(p);
                        events.push(StreamEvent::Position {
                            stream_id: id,
                            position: p,
                        });
                    }
                }
                if voice.last {
                    let a = self.active.remove(&id).expect("present");
                    events.push(end(id, a, false));
                }
            }
        }
        events
    }

    /// Ends streams that have gone quiet.
    pub fn tick(&mut self, now: Instant) -> Vec<StreamEvent> {
        let stale: Vec<u16> = self
            .active
            .iter()
            .filter(|(_, a)| a.health.idle_for(now) > STREAM_TIMEOUT)
            .map(|(id, _)| *id)
            .collect();
        stale
            .into_iter()
            .filter_map(|id| self.active.remove(&id).map(|a| end(id, a, true)))
            .collect()
    }
}

fn end(stream_id: u16, a: Active, timed_out: bool) -> StreamEvent {
    StreamEvent::End {
        stream_id,
        header: a.header,
        text: a.slow.text(),
        summary: a.health.summary(),
        timed_out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dstar::{DsvtVoice, AMBE_SILENCE};
    use crate::Callsign;

    #[test]
    fn start_to_end() {
        let t0 = Instant::now();
        let mut tr = StreamTracker::new();
        let header = Header {
            flags: [0; 3],
            rpt2: Callsign::new("XRF030 C"),
            rpt1: Callsign::new("XRF030 G"),
            ur: Callsign::CQCQCQ,
            my: Callsign::new("N0CALL"),
            suffix: *b"    ",
        };
        let ev = tr.on_packet(
            &Dsvt::Header {
                stream_id: 5,
                band: [0; 3],
                header,
                crc_ok: true,
            },
            t0,
        );
        assert!(matches!(
            ev[0],
            StreamEvent::Start {
                stream_id: 5,
                crc_ok: true,
                ..
            }
        ));
        for i in 0..10u8 {
            let v = DsvtVoice {
                stream_id: 5,
                seq: i,
                last: i == 9,
                ambe: AMBE_SILENCE,
                slow_data: [0; 3],
            };
            let ev = tr.on_packet(
                &Dsvt::Voice {
                    band: [0; 3],
                    voice: v,
                },
                t0 + Duration::from_millis(20 * i as u64),
            );
            if i == 9 {
                match &ev[0] {
                    StreamEvent::End {
                        summary, timed_out, ..
                    } => {
                        assert_eq!(summary.frames_received, 10);
                        assert!(!timed_out);
                    }
                    other => panic!("{other:?}"),
                }
            }
        }
        assert_eq!(tr.active_count(), 0);
    }

    #[test]
    fn times_out_quiet_stream() {
        let t0 = Instant::now();
        let mut tr = StreamTracker::new();
        let v = DsvtVoice {
            stream_id: 9,
            seq: 0,
            last: false,
            ambe: AMBE_SILENCE,
            slow_data: [0; 3],
        };
        tr.on_packet(
            &Dsvt::Voice {
                band: [0; 3],
                voice: v,
            },
            t0,
        );
        assert!(tr.tick(t0 + Duration::from_millis(500)).is_empty());
        let ev = tr.tick(t0 + Duration::from_secs(2));
        assert!(matches!(
            ev[0],
            StreamEvent::End {
                timed_out: true,
                ..
            }
        ));
    }
}
