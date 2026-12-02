//! The 41-byte D-STAR radio header.

use super::crc::crc_ccitt;
use crate::Callsign;

pub const HEADER_LEN: usize = 41;

/// D-STAR radio header: three flag bytes, four callsign fields, the
/// 4-character MY suffix and a CRC.
///
/// Field order on the wire is RPT2 (destination repeater), RPT1
/// (departure repeater), UR, MY.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub flags: [u8; 3],
    pub rpt2: Callsign,
    pub rpt1: Callsign,
    pub ur: Callsign,
    pub my: Callsign,
    pub suffix: [u8; 4],
}

impl Header {
    /// Parses a header. Returns it with a flag that says whether the CRC matched.
    pub fn parse(b: &[u8]) -> Option<(Header, bool)> {
        if b.len() < HEADER_LEN {
            return None;
        }
        let h = Header {
            flags: [b[0], b[1], b[2]],
            rpt2: Callsign::from_slice(&b[3..11]),
            rpt1: Callsign::from_slice(&b[11..19]),
            ur: Callsign::from_slice(&b[19..27]),
            my: Callsign::from_slice(&b[27..35]),
            suffix: [b[35], b[36], b[37], b[38]],
        };
        let crc = u16::from_le_bytes([b[39], b[40]]);
        let ok = crc == crc_ccitt(&b[..39]);
        Some((h, ok))
    }

    /// Encodes the header with a freshly computed CRC.
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..3].copy_from_slice(&self.flags);
        out[3..11].copy_from_slice(&self.rpt2.0);
        out[11..19].copy_from_slice(&self.rpt1.0);
        out[19..27].copy_from_slice(&self.ur.0);
        out[27..35].copy_from_slice(&self.my.0);
        out[35..39].copy_from_slice(&self.suffix);
        let crc = crc_ccitt(&out[..39]).to_le_bytes();
        out[39] = crc[0];
        out[40] = crc[1];
        out
    }

    pub fn suffix_str(&self) -> String {
        String::from_utf8_lossy(&self.suffix).trim_end().to_string()
    }
}

impl std::fmt::Display for Header {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "MY={}/{} UR={} RPT1={} RPT2={} flags={:02X}{:02X}{:02X}",
            self.my,
            self.suffix_str(),
            self.ur,
            self.rpt1,
            self.rpt2,
            self.flags[0],
            self.flags[1],
            self.flags[2]
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_crc() {
        let h = Header {
            flags: [0, 0, 0],
            rpt2: Callsign::new("XRF030 C"),
            rpt1: Callsign::new("KQ4WLR B"),
            ur: Callsign::CQCQCQ,
            my: Callsign::new("KQ4WLR"),
            suffix: *b"9700",
        };
        let bytes = h.encode();
        let (back, ok) = Header::parse(&bytes).unwrap();
        assert!(ok);
        assert_eq!(back, h);

        let mut bad = bytes;
        bad[30] ^= 0x01;
        assert!(!Header::parse(&bad).unwrap().1);
    }
}
