//! Fixed-width D-STAR callsigns.

use std::fmt;

/// An 8-byte, space-padded D-STAR callsign field.
///
/// The eighth byte is the module letter (for example `KQ4WLR B`) or a
/// role letter such as `G` for a gateway.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Callsign(pub [u8; 8]);

impl Callsign {
    pub const BLANK: Callsign = Callsign(*b"        ");
    pub const CQCQCQ: Callsign = Callsign(*b"CQCQCQ  ");

    /// Builds a field from text, upper-casing and padding or truncating to 8.
    pub fn new(text: &str) -> Self {
        let mut out = [b' '; 8];
        for (slot, b) in out.iter_mut().zip(text.bytes()) {
            *slot = b.to_ascii_uppercase();
        }
        Callsign(out)
    }

    /// Builds a field from a base callsign (up to 7 chars) and a module letter.
    pub fn with_module(base: &str, module: char) -> Self {
        let mut c = Callsign::new(base);
        for b in c.0[base.len().min(7)..7].iter_mut() {
            *b = b' ';
        }
        c.0[7] = module.to_ascii_uppercase() as u8;
        c
    }

    pub fn from_slice(bytes: &[u8]) -> Self {
        let mut out = [b' '; 8];
        let n = bytes.len().min(8);
        out[..n].copy_from_slice(&bytes[..n]);
        Callsign(out)
    }

    /// The first seven characters without trailing spaces.
    pub fn base(&self) -> String {
        String::from_utf8_lossy(&self.0[..7]).trim_end().to_string()
    }

    /// The eighth character (module or role letter).
    pub fn module(&self) -> char {
        self.0[7] as char
    }

    pub fn is_blank(&self) -> bool {
        self.0.iter().all(|&b| b == b' ' || b == 0)
    }
}

impl fmt::Display for Callsign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for &b in &self.0 {
            let c = if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '.'
            };
            write!(f, "{c}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Callsign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{self}\"")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pads_and_uppercases() {
        assert_eq!(Callsign::new("kq4wlr").0, *b"KQ4WLR  ");
        assert_eq!(Callsign::with_module("XRF030", 'c').0, *b"XRF030 C");
        assert_eq!(Callsign::with_module("KQ4WLR", 'B').base(), "KQ4WLR");
        assert_eq!(Callsign::with_module("KQ4WLR", 'B').module(), 'B');
    }
}
