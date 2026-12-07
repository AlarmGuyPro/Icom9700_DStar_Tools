//! D-STAR slow data: the 3 bytes carried in each voice frame.
//!
//! Frame 0 of each superframe carries the sync pattern. The other frames
//! are scrambled and pair up into 6-byte blocks whose first byte says what
//! the block holds. Type 0x4n is the 20-character text message, sent in four
//! 5-character pieces (n = 0..3). Type 0x3n is GPS data: n bytes (1..5)
//! of NMEA sentences or a D-PRS (APRS) report, one line at a time.

use super::SYNC_SLOW_DATA;

const SCRAMBLER: [u8; 3] = [0x70, 0x4F, 0x93];

pub fn descramble(data: &[u8; 3]) -> [u8; 3] {
    [
        data[0] ^ SCRAMBLER[0],
        data[1] ^ SCRAMBLER[1],
        data[2] ^ SCRAMBLER[2],
    ]
}

/// Assembles the text message from a stream's slow data.
#[derive(Default, Debug, Clone)]
pub struct SlowDataDecoder {
    /// The first half of a block and the frame counter it came in.
    half: Option<(u8, [u8; 3])>,
    text: [u8; 20],
    have: [bool; 4],
    /// GPS data received since the last line break.
    gps_line: Vec<u8>,
    /// The latest position the GPS data reported.
    position: Option<crate::geo::Position>,
}

/// GPS lines longer than this are junk and are dropped.
const MAX_GPS_LINE: usize = 256;

impl SlowDataDecoder {
    pub fn new() -> Self {
        Self {
            half: None,
            text: [b' '; 20],
            have: [false; 4],
            gps_line: Vec::new(),
            position: None,
        }
    }

    /// Feeds one frame's slow data along with its frame counter.
    pub fn push(&mut self, seq: u8, data: &[u8; 3]) {
        if seq == 0 || *data == SYNC_SLOW_DATA {
            self.half = None;
            return;
        }
        let d = descramble(data);
        // Blocks are frames (1,2), (3,4) ... (19,20). Pair by counter, not
        // by arrival, so a lost frame drops one block instead of shifting
        // every block after it.
        if seq % 2 == 1 {
            self.half = Some((seq, d));
            return;
        }
        match self.half.take() {
            Some((s1, first)) if s1 + 1 == seq => {
                let block = [first[0], first[1], first[2], d[0], d[1], d[2]];
                if block[0] & 0xF0 == 0x40 {
                    let idx = (block[0] & 0x0F) as usize;
                    if idx < 4 {
                        self.text[idx * 5..idx * 5 + 5].copy_from_slice(&block[1..6]);
                        self.have[idx] = true;
                    }
                } else if block[0] & 0xF0 == 0x30 {
                    let n = ((block[0] & 0x0F) as usize).min(5);
                    for &b in &block[1..1 + n] {
                        self.gps_byte(b);
                    }
                }
            }
            _ => {}
        }
    }

    fn gps_byte(&mut self, b: u8) {
        if b == b'\r' || b == b'\n' {
            if !self.gps_line.is_empty() {
                let line = String::from_utf8_lossy(&self.gps_line).to_string();
                if let Some(p) = crate::geo::parse_gps_line(&line) {
                    self.position = Some(p);
                }
                self.gps_line.clear();
            }
        } else if self.gps_line.len() < MAX_GPS_LINE {
            self.gps_line.push(b);
        } else {
            self.gps_line.clear();
        }
    }

    /// The station's position, if its GPS data has reported one.
    pub fn position(&self) -> Option<crate::geo::Position> {
        self.position
    }

    /// The text message once all four pieces have arrived.
    pub fn text(&self) -> Option<String> {
        if self.have.iter().all(|&h| h) {
            Some(
                self.text
                    .iter()
                    .map(|&b| {
                        if (0x20..0x7f).contains(&b) {
                            b as char
                        } else {
                            ' '
                        }
                    })
                    .collect::<String>()
                    .trim_end()
                    .to_string(),
            )
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scramble(d: [u8; 3]) -> [u8; 3] {
        descramble(&d)
    }

    #[test]
    fn decodes_text_message() {
        let msg = b"Hello from IC-9700  ";
        let mut dec = SlowDataDecoder::new();
        let mut seq = 1u8;
        for i in 0..4 {
            let block = [
                0x40 | i as u8,
                msg[i * 5],
                msg[i * 5 + 1],
                msg[i * 5 + 2],
                msg[i * 5 + 3],
                msg[i * 5 + 4],
            ];
            dec.push(seq, &scramble([block[0], block[1], block[2]]));
            dec.push(seq + 1, &scramble([block[3], block[4], block[5]]));
            seq += 2;
        }
        assert_eq!(dec.text().as_deref(), Some("Hello from IC-9700"));
    }

    #[test]
    fn a_lost_frame_does_not_shift_later_blocks() {
        let msg = b"Tokoroa New Zealand ";
        let mut dec = SlowDataDecoder::new();
        let blocks: Vec<[u8; 6]> = (0..4)
            .map(|i| {
                let mut b = [0x40 | i as u8, 0, 0, 0, 0, 0];
                b[1..].copy_from_slice(&msg[i * 5..i * 5 + 5]);
                b
            })
            .collect();
        // First pass: the second half of block 1 (frame 4) is lost.
        for (i, b) in blocks.iter().enumerate() {
            let seq = 1 + 2 * i as u8;
            dec.push(seq, &scramble([b[0], b[1], b[2]]));
            if seq != 3 {
                dec.push(seq + 1, &scramble([b[3], b[4], b[5]]));
            }
        }
        assert_eq!(dec.text(), None);
        // The next superframe repeats the message and fills the gap.
        for (i, b) in blocks.iter().enumerate() {
            let seq = 1 + 2 * i as u8;
            dec.push(seq, &scramble([b[0], b[1], b[2]]));
            dec.push(seq + 1, &scramble([b[3], b[4], b[5]]));
        }
        assert_eq!(dec.text().as_deref(), Some("Tokoroa New Zealand"));
    }

    #[test]
    fn reads_gps_position() {
        let line = b"$$CRC6F5E,N0CALL>API970,DSTAR*:!3854.47N/07702.00W>\r";
        let mut dec = SlowDataDecoder::new();
        let mut seq = 1u8;
        for chunk in line.chunks(5) {
            let mut b = [0x30 | chunk.len() as u8, 0x66, 0x66, 0x66, 0x66, 0x66];
            b[1..1 + chunk.len()].copy_from_slice(chunk);
            if seq > 19 {
                dec.push(0, &SYNC_SLOW_DATA);
                seq = 1;
            }
            dec.push(seq, &scramble([b[0], b[1], b[2]]));
            dec.push(seq + 1, &scramble([b[3], b[4], b[5]]));
            seq += 2;
        }
        let p = dec.position().expect("position");
        assert!((p.lat - 38.9078).abs() < 1e-3 && (p.lon + 77.0333).abs() < 1e-3);
    }
}
