//! D-STAR slow data: the 3 bytes carried in each voice frame.
//!
//! Frame 0 of each superframe carries the sync pattern. The other frames
//! are scrambled and pair up into 6-byte blocks whose first byte says what
//! the block holds. Type 0x4n is the 20-character text message, sent in four
//! 5-character pieces (n = 0..3).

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
    half: Option<[u8; 3]>,
    text: [u8; 20],
    have: [bool; 4],
}

impl SlowDataDecoder {
    pub fn new() -> Self {
        Self {
            half: None,
            text: [b' '; 20],
            have: [false; 4],
        }
    }

    /// Feeds one frame's slow data along with its frame counter.
    pub fn push(&mut self, seq: u8, data: &[u8; 3]) {
        if seq == 0 || *data == SYNC_SLOW_DATA {
            self.half = None;
            return;
        }
        let d = descramble(data);
        match self.half.take() {
            None => self.half = Some(d),
            Some(first) => {
                let block = [first[0], first[1], first[2], d[0], d[1], d[2]];
                if block[0] & 0xF0 == 0x40 {
                    let idx = (block[0] & 0x0F) as usize;
                    if idx < 4 {
                        self.text[idx * 5..idx * 5 + 5].copy_from_slice(&block[1..6]);
                        self.have[idx] = true;
                    }
                }
            }
        }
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
}
