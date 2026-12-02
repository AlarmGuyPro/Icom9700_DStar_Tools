//! `DSVT` packets: the UDP framing for D-STAR used both by the radio's
//! Terminal Mode (G3) stream and by DExtra reflectors.
//!
//! Layout (from xlxd and ircDDBGateway):
//!
//! ```text
//! 0..4   "DSVT"
//! 4      0x10 header, 0x20 voice
//! 5..8   0x00 0x00 0x00
//! 8      0x20
//! 9..12  band bytes (0x00 0x01 0x02 typical)
//! 12..14 stream id, low byte first
//! 14     0x80 for a header; frame counter 0..20 for voice, 0x40 bit set on the last frame
//! 15..   41-byte radio header (56 bytes total) or 9 AMBE + 3 slow data (27 bytes total)
//! ```

use super::header::{Header, HEADER_LEN};
use super::{AMBE_LEN, SLOW_DATA_LEN};

pub const DSVT_HEADER_PACKET_LEN: usize = 15 + HEADER_LEN; // 56
pub const DSVT_VOICE_PACKET_LEN: usize = 15 + AMBE_LEN + SLOW_DATA_LEN; // 27

const DEFAULT_BAND: [u8; 3] = [0x00, 0x01, 0x02];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DsvtVoice {
    pub stream_id: u16,
    /// Frame counter, 0 to 20.
    pub seq: u8,
    pub last: bool,
    pub ambe: [u8; AMBE_LEN],
    pub slow_data: [u8; SLOW_DATA_LEN],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dsvt {
    Header {
        stream_id: u16,
        band: [u8; 3],
        header: Header,
        crc_ok: bool,
    },
    Voice {
        band: [u8; 3],
        voice: DsvtVoice,
    },
}

impl Dsvt {
    pub fn stream_id(&self) -> u16 {
        match self {
            Dsvt::Header { stream_id, .. } => *stream_id,
            Dsvt::Voice { voice, .. } => voice.stream_id,
        }
    }

    pub fn parse(b: &[u8]) -> Option<Dsvt> {
        if b.len() < 15 || &b[0..4] != b"DSVT" {
            return None;
        }
        let band = [b[9], b[10], b[11]];
        let stream_id = u16::from_le_bytes([b[12], b[13]]);
        match (b[4], b.len()) {
            (0x10, DSVT_HEADER_PACKET_LEN) => {
                let (header, crc_ok) = Header::parse(&b[15..])?;
                Some(Dsvt::Header {
                    stream_id,
                    band,
                    header,
                    crc_ok,
                })
            }
            // DPlus sends the last frame as a 30-byte packet (an end
            // pattern plus padding), so accept anything at least this long.
            (0x20, n) if n >= DSVT_VOICE_PACKET_LEN => {
                let mut ambe = [0u8; AMBE_LEN];
                ambe.copy_from_slice(&b[15..24]);
                let mut slow_data = [0u8; SLOW_DATA_LEN];
                slow_data.copy_from_slice(&b[24..27]);
                Some(Dsvt::Voice {
                    band,
                    voice: DsvtVoice {
                        stream_id,
                        seq: b[14] & 0x1F,
                        last: b[14] & 0x40 != 0,
                        ambe,
                        slow_data,
                    },
                })
            }
            _ => None,
        }
    }

    pub fn header_packet(stream_id: u16, header: &Header) -> Vec<u8> {
        let mut out = prefix(0x10, stream_id, 0x80);
        out.extend_from_slice(&header.encode());
        out
    }

    pub fn voice_packet(v: &DsvtVoice) -> Vec<u8> {
        let ctl = (v.seq % super::FRAMES_PER_SUPERFRAME) | if v.last { 0x40 } else { 0 };
        let mut out = prefix(0x20, v.stream_id, ctl);
        out.extend_from_slice(&v.ambe);
        out.extend_from_slice(&v.slow_data);
        out
    }
}

fn prefix(kind: u8, stream_id: u16, ctl: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(DSVT_HEADER_PACKET_LEN);
    out.extend_from_slice(b"DSVT");
    out.extend_from_slice(&[kind, 0, 0, 0, 0x20]);
    out.extend_from_slice(&DEFAULT_BAND);
    out.extend_from_slice(&stream_id.to_le_bytes());
    out.push(ctl);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Callsign;

    #[test]
    fn header_round_trip() {
        let h = Header {
            flags: [0, 0, 0],
            rpt2: Callsign::new("XRF030 C"),
            rpt1: Callsign::new("XRF030 G"),
            ur: Callsign::CQCQCQ,
            my: Callsign::new("KQ4WLR"),
            suffix: *b"    ",
        };
        let pkt = Dsvt::header_packet(0xBEEF, &h);
        assert_eq!(pkt.len(), 56);
        assert_eq!(&pkt[12..14], &[0xEF, 0xBE]);
        match Dsvt::parse(&pkt).unwrap() {
            Dsvt::Header {
                stream_id,
                header,
                crc_ok,
                ..
            } => {
                assert_eq!(stream_id, 0xBEEF);
                assert_eq!(header, h);
                assert!(crc_ok);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn voice_round_trip_and_last_flag() {
        let v = DsvtVoice {
            stream_id: 7,
            seq: 20,
            last: true,
            ambe: crate::dstar::AMBE_SILENCE,
            slow_data: [1, 2, 3],
        };
        let pkt = Dsvt::voice_packet(&v);
        assert_eq!(pkt.len(), 27);
        assert_eq!(pkt[14], 20 | 0x40);
        assert_eq!(
            Dsvt::parse(&pkt),
            Some(Dsvt::Voice {
                band: [0, 1, 2],
                voice: v
            })
        );
    }

    #[test]
    fn rejects_other_sizes() {
        assert!(Dsvt::parse(b"DSVT").is_none());
        assert!(Dsvt::parse(&[0u8; 27]).is_none());
        assert!(Dsvt::parse(b"PING").is_none());
    }
}
