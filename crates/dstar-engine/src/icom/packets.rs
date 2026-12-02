//! Byte layouts for the Icom network protocol.
//!
//! Every packet starts with the same 16 bytes, all little-endian:
//! `len u32, type u16, seq u16, sentid u32, rcvdid u32`. Offsets and
//! constants below follow wfview's `packettypes.h` (GPLv3).

pub const CONTROL_SIZE: usize = 0x10;
pub const PING_SIZE: usize = 0x15;
pub const OPENCLOSE_SIZE: usize = 0x16;
pub const TOKEN_SIZE: usize = 0x40;
pub const STATUS_SIZE: usize = 0x50;
pub const LOGIN_RESPONSE_SIZE: usize = 0x60;
pub const LOGIN_SIZE: usize = 0x80;
pub const CONNINFO_SIZE: usize = 0x90;
pub const CAPABILITIES_SIZE: usize = 0x42;
pub const RADIO_CAP_SIZE: usize = 0x66;
pub const CIV_HEADER_SIZE: usize = 0x15;

// Control packet types.
pub const T_IDLE: u16 = 0x00;
pub const T_RETRANSMIT: u16 = 0x01;
pub const T_ARE_YOU_THERE: u16 = 0x03;
pub const T_I_AM_HERE: u16 = 0x04;
pub const T_DISCONNECT: u16 = 0x05;
pub const T_ARE_YOU_READY: u16 = 0x06; // same value is "I am ready" from the radio
pub const T_PING: u16 = 0x07;

// Token request types.
pub const TOKEN_REMOVE: u8 = 0x01;
pub const TOKEN_CONFIRM: u8 = 0x02;
pub const TOKEN_RENEW: u8 = 0x05;

/// Error code in a login response for a bad user name or password.
pub const LOGIN_BAD_CREDENTIALS: u32 = 0xFEFF_FFFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    pub len: u32,
    pub typ: u16,
    pub seq: u16,
    pub sent_id: u32,
    pub rcvd_id: u32,
}

pub fn head(b: &[u8]) -> Option<Head> {
    if b.len() < CONTROL_SIZE {
        return None;
    }
    Some(Head {
        len: le32(b, 0),
        typ: le16(b, 4),
        seq: le16(b, 6),
        sent_id: le32(b, 8),
        rcvd_id: le32(b, 12),
    })
}

pub fn new_packet(size: usize, typ: u16, seq: u16, my_id: u32, remote_id: u32) -> Vec<u8> {
    let mut p = vec![0u8; size];
    p[0..4].copy_from_slice(&(size as u32).to_le_bytes());
    p[4..6].copy_from_slice(&typ.to_le_bytes());
    p[6..8].copy_from_slice(&seq.to_le_bytes());
    p[8..12].copy_from_slice(&my_id.to_le_bytes());
    p[12..16].copy_from_slice(&remote_id.to_le_bytes());
    p
}

pub fn set_seq(p: &mut [u8], seq: u16) {
    p[6..8].copy_from_slice(&seq.to_le_bytes());
}

pub fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
pub fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
pub fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}
pub fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Reads a NUL-terminated string from a fixed-width field.
pub fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().to_string()
}

/// Icom's user name and password obfuscation (a substitution table).
pub fn passcode(input: &str) -> Vec<u8> {
    const SEQ: [u8; 128] = {
        let mut t = [0u8; 128];
        let vals: [u8; 95] = [
            0x47, 0x5d, 0x4c, 0x42, 0x66, 0x20, 0x23, 0x46, 0x4e, 0x57, 0x45, 0x3d, 0x67, 0x76,
            0x60, 0x41, 0x62, 0x39, 0x59, 0x2d, 0x68, 0x7e, 0x7c, 0x65, 0x7d, 0x49, 0x29, 0x72,
            0x73, 0x78, 0x21, 0x6e, 0x5a, 0x5e, 0x4a, 0x3e, 0x71, 0x2c, 0x2a, 0x54, 0x3c, 0x3a,
            0x63, 0x4f, 0x43, 0x75, 0x27, 0x79, 0x5b, 0x35, 0x70, 0x48, 0x6b, 0x56, 0x6f, 0x34,
            0x32, 0x6c, 0x30, 0x61, 0x6d, 0x7b, 0x2f, 0x4b, 0x64, 0x38, 0x2b, 0x2e, 0x50, 0x40,
            0x3f, 0x55, 0x33, 0x37, 0x25, 0x77, 0x24, 0x26, 0x74, 0x6a, 0x28, 0x53, 0x4d, 0x69,
            0x22, 0x5c, 0x44, 0x31, 0x36, 0x58, 0x3b, 0x7a, 0x51, 0x5f, 0x52,
        ];
        let mut i = 0;
        while i < 95 {
            t[32 + i] = vals[i];
            i += 1;
        }
        t
    };
    input
        .bytes()
        .take(16)
        .enumerate()
        .map(|(i, c)| {
            let mut p = c as usize + i;
            if p > 126 {
                p = 32 + p % 127;
            }
            SEQ.get(p).copied().unwrap_or(0)
        })
        .collect()
}

/// One radio entry in the capabilities packet.
#[derive(Debug, Clone)]
pub struct RadioCap {
    /// The 16-byte id block (a GUID, or a MAC address when `common_cap` is 0x8010).
    pub guid: [u8; 16],
    pub common_cap: u16,
    pub mac: [u8; 6],
    pub name: String,
    pub audio: String,
    pub civ_addr: u8,
    pub rx_sample: u16,
    pub tx_sample: u16,
    pub baud_rate: u32,
}

impl RadioCap {
    pub fn parse(b: &[u8]) -> Option<RadioCap> {
        if b.len() < RADIO_CAP_SIZE {
            return None;
        }
        let mut guid = [0u8; 16];
        guid.copy_from_slice(&b[0..16]);
        let mut mac = [0u8; 6];
        mac.copy_from_slice(&b[0x0a..0x10]);
        Some(RadioCap {
            guid,
            common_cap: le16(b, 0x07),
            mac,
            name: cstr(&b[0x10..0x30]),
            audio: cstr(&b[0x30..0x50]),
            civ_addr: b[0x52],
            rx_sample: le16(b, 0x53),
            tx_sample: le16(b, 0x55),
            baud_rate: be32(b, 0x5a),
        })
    }

    pub fn uses_mac(&self) -> bool {
        self.common_cap == 0x8010
    }

    /// Writes this radio's id block into a conninfo-style packet at 0x20.
    pub fn write_id(&self, p: &mut [u8]) {
        if self.uses_mac() {
            p[0x27..0x29].copy_from_slice(&0x8010u16.to_le_bytes());
            p[0x2a..0x30].copy_from_slice(&self.mac);
        } else {
            p[0x20..0x30].copy_from_slice(&self.guid);
        }
    }
}

pub fn parse_capabilities(b: &[u8]) -> Option<Vec<RadioCap>> {
    if b.len() <= CAPABILITIES_SIZE || (b.len() - CAPABILITIES_SIZE) % RADIO_CAP_SIZE != 0 {
        return None;
    }
    Some(
        b[CAPABILITIES_SIZE..]
            .chunks(RADIO_CAP_SIZE)
            .filter_map(RadioCap::parse)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_layout() {
        let p = new_packet(CONTROL_SIZE, T_ARE_YOU_THERE, 0, 0x0102_0304, 0);
        assert_eq!(
            p,
            vec![0x10, 0, 0, 0, 0x03, 0, 0, 0, 0x04, 0x03, 0x02, 0x01, 0, 0, 0, 0]
        );
        let h = head(&p).unwrap();
        assert_eq!(h.typ, T_ARE_YOU_THERE);
        assert_eq!(h.sent_id, 0x0102_0304);
    }

    #[test]
    fn passcode_matches_wfview_table() {
        // 'a' (0x61) at position 0 maps to table[0x61].
        assert_eq!(passcode("a"), vec![0x38]);
        // Position shifts the lookup: "aa" -> table[0x61], table[0x62].
        assert_eq!(passcode("aa"), vec![0x38, 0x2b]);
        // Only the first 16 characters are used.
        assert_eq!(passcode("abcdefghijklmnopqrstuvwxyz").len(), 16);
    }

    #[test]
    fn capabilities_round_trip() {
        let mut pkt = vec![0u8; CAPABILITIES_SIZE + RADIO_CAP_SIZE];
        let r = &mut pkt[CAPABILITIES_SIZE..];
        r[0x07..0x09].copy_from_slice(&0x8010u16.to_le_bytes());
        r[0x0a..0x10].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        r[0x10..0x17].copy_from_slice(b"IC-9700");
        r[0x52] = 0xA2;
        let caps = parse_capabilities(&pkt).unwrap();
        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].name, "IC-9700");
        assert_eq!(caps[0].civ_addr, 0xA2);
        assert!(caps[0].uses_mac());
        let mut conn = vec![0u8; CONNINFO_SIZE];
        caps[0].write_id(&mut conn);
        assert_eq!(&conn[0x27..0x29], &[0x10, 0x80]);
        assert_eq!(&conn[0x2a..0x30], &[1, 2, 3, 4, 5, 6]);
    }
}
