//! CI-V frames: `FE FE <to> <from> <cmd> [sub] [data...] FD`.
//!
//! Only the commands the app needs are decoded here. Command numbers are
//! from the IC-9700 CI-V reference and wfview's `IC-9700.rig`.

pub const PREAMBLE: u8 = 0xFE;
pub const END: u8 = 0xFD;
/// Our controller address on the CI-V bus.
pub const CONTROLLER: u8 = 0xE0;
/// The IC-9700's default CI-V address.
pub const IC9700_DEFAULT: u8 = 0xA2;

pub const CMD_READ_FREQ: u8 = 0x03;
pub const CMD_READ_MODE: u8 = 0x04;
pub const CMD_SET_MODE: u8 = 0x06;
pub const CMD_LEVEL_METER: u8 = 0x15;
pub const CMD_TRANSCEIVER_ID: [u8; 2] = [0x19, 0x00];
pub const CMD_TX_STATUS: [u8; 2] = [0x1C, 0x00];
pub const CMD_S_METER: [u8; 2] = [0x15, 0x02];
pub const REPLY_OK: u8 = 0xFB;
pub const REPLY_NG: u8 = 0xFA;

pub const MODE_DV: u8 = 0x17;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub to: u8,
    pub from: u8,
    /// Command byte followed by any sub-command and data.
    pub body: Vec<u8>,
}

pub fn encode(to: u8, from: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.extend_from_slice(&[PREAMBLE, PREAMBLE, to, from]);
    out.extend_from_slice(body);
    out.push(END);
    out
}

/// Splits a byte stream into CI-V frames, skipping anything malformed.
pub fn split_frames(data: &[u8]) -> Vec<Frame> {
    let mut frames = Vec::new();
    let mut i = 0;
    while i + 1 < data.len() {
        if data[i] == PREAMBLE && data[i + 1] == PREAMBLE {
            let mut start = i + 2;
            while start < data.len() && data[start] == PREAMBLE {
                start += 1;
            }
            match data[start..].iter().position(|&b| b == END) {
                Some(rel) if rel >= 3 => {
                    let f = &data[start..start + rel];
                    frames.push(Frame {
                        to: f[0],
                        from: f[1],
                        body: f[2..].to_vec(),
                    });
                    i = start + rel + 1;
                }
                Some(rel) => i = start + rel + 1,
                None => break,
            }
        } else {
            i += 1;
        }
    }
    frames
}

/// BCD, least significant byte first (CI-V frequency format), to Hz.
pub fn bcd_le_to_u64(b: &[u8]) -> u64 {
    let mut v = 0u64;
    for &byte in b.iter().rev() {
        v = v * 100 + ((byte >> 4) as u64) * 10 + (byte & 0x0F) as u64;
    }
    v
}

/// BCD, most significant byte first (CI-V level format).
pub fn bcd_be_to_u32(b: &[u8]) -> u32 {
    b.iter().fold(0u32, |v, &byte| {
        v * 100 + ((byte >> 4) as u32) * 10 + (byte & 0x0F) as u32
    })
}

pub fn mode_name(mode: u8) -> &'static str {
    match mode {
        0x00 => "LSB",
        0x01 => "USB",
        0x02 => "AM",
        0x03 => "CW",
        0x04 => "RTTY",
        0x05 => "FM",
        0x07 => "CW-R",
        0x08 => "RTTY-R",
        0x17 => "DV",
        0x22 => "DD",
        _ => "unknown",
    }
}

/// What a reply from the radio means, for the commands we use.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    Ok,
    Ng,
    FrequencyHz(u64),
    Mode { mode: u8, filter: Option<u8> },
    TransceiverId(u8),
    Transmitting(bool),
    SMeter(u32),
    Other(Vec<u8>),
}

pub fn interpret(body: &[u8]) -> Reply {
    match body {
        [REPLY_OK] => Reply::Ok,
        [REPLY_NG] => Reply::Ng,
        // 0x00 is the unsolicited "frequency changed" broadcast, 0x03 the read reply.
        [0x00 | 0x03, rest @ ..] if rest.len() >= 5 => {
            Reply::FrequencyHz(bcd_le_to_u64(&rest[..5]))
        }
        [0x01 | 0x04, mode, rest @ ..] => Reply::Mode {
            mode: *mode,
            filter: rest.first().copied(),
        },
        [0x19, 0x00, id] => Reply::TransceiverId(*id),
        [0x1C, 0x00, tx] => Reply::Transmitting(*tx != 0),
        [0x15, 0x02, a, b] => Reply::SMeter(bcd_be_to_u32(&[*a, *b])),
        _ => Reply::Other(body.to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequency_reply() {
        // 145.670.000 MHz, as in the CI-V manual's BCD layout.
        let raw = [
            0xFE, 0xFE, 0xE0, 0xA2, 0x03, 0x00, 0x00, 0x67, 0x45, 0x01, 0xFD,
        ];
        let frames = split_frames(&raw);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].from, 0xA2);
        assert_eq!(interpret(&frames[0].body), Reply::FrequencyHz(145_670_000));
    }

    #[test]
    fn several_frames_and_noise() {
        let mut raw = vec![0x00, 0x12];
        raw.extend(encode(0xE0, 0xA2, &[0x04, 0x17, 0x01]));
        raw.extend(encode(0xE0, 0xA2, &[0xFB]));
        raw.extend(encode(0xE0, 0xA2, &[0x15, 0x02, 0x01, 0x20]));
        let replies: Vec<Reply> = split_frames(&raw)
            .iter()
            .map(|f| interpret(&f.body))
            .collect();
        assert_eq!(
            replies,
            vec![
                Reply::Mode {
                    mode: MODE_DV,
                    filter: Some(1)
                },
                Reply::Ok,
                Reply::SMeter(120)
            ]
        );
    }

    #[test]
    fn encode_layout() {
        assert_eq!(
            encode(IC9700_DEFAULT, CONTROLLER, &[CMD_READ_FREQ]),
            vec![0xFE, 0xFE, 0xA2, 0xE0, 0x03, 0xFD]
        );
    }
}
