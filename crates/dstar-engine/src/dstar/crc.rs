//! CRC-CCITT as used by the 41-byte D-STAR radio header.

/// Reflected CRC-CCITT (poly 0x8408, init 0xFFFF, inverted), as in the
/// JARL D-STAR spec. Returns the value; it is stored low byte first.
pub fn crc_ccitt(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0x8408;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x25_check_value() {
        // CRC-16/X-25 (same parameters) check value for "123456789".
        assert_eq!(crc_ccitt(b"123456789"), 0x906E);
    }
}
