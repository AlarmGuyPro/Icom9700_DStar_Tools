//! The part every Icom UDP stream (control, CI-V, audio) has in common:
//! the "are you there" handshake, pings, idle keepalives, sequence numbers
//! and answering the radio's retransmit requests.
//!
//! This is written sans-IO: feed it datagrams and clock ticks, and it hands
//! back datagrams to send. The async drivers in [`super::radio`] own the
//! sockets.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::packets::*;

const ARE_YOU_THERE_PERIOD: Duration = Duration::from_millis(500);
const PING_PERIOD: Duration = Duration::from_millis(500);
const IDLE_PERIOD: Duration = Duration::from_millis(100);
const TX_BUFFER: usize = 500;

/// What a datagram meant, after the common handling.
#[derive(Debug, PartialEq, Eq)]
pub enum Common {
    /// Fully handled here (ping, retransmit request, idle).
    Handled,
    /// The radio answered our "are you there".
    IAmHere,
    /// The radio answered our "are you ready".
    IAmReady,
    /// The radio closed this stream.
    Disconnected,
    /// Stream-specific payload for the caller.
    Payload,
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct StreamStats {
    pub datagrams_in: u64,
    pub datagrams_out: u64,
    pub retransmits_requested_by_radio: u64,
    pub retransmits_not_found: u64,
    pub radio_pings: u64,
    pub ping_rtt_ms: Option<u64>,
    pub rx_seq_gaps: u64,
}

pub struct StreamCore {
    pub name: &'static str,
    pub my_id: u32,
    pub remote_id: u32,
    pub here: bool,
    pub stats: StreamStats,
    send_seq: u16,
    tx_buf: VecDeque<(u16, Vec<u8>)>,
    ping_seq: u16,
    ping_sent_at: Option<Instant>,
    last_ayt: Option<Instant>,
    last_ping: Option<Instant>,
    last_tracked: Instant,
    last_rx_seq: Option<u16>,
    epoch: Instant,
}

impl StreamCore {
    /// `local_ip` and `local_port` form our id, as wfview does.
    pub fn new(name: &'static str, local_ip: [u8; 4], local_port: u16, now: Instant) -> Self {
        let my_id = (local_ip[2] as u32) << 24 | (local_ip[3] as u32) << 16 | local_port as u32;
        Self {
            name,
            my_id,
            remote_id: 0,
            here: false,
            stats: StreamStats::default(),
            // Tracked packets start at 1, as in wfview. The IC-9700 treats a
            // tracked packet with seq 0 as a wrap-around and never answers it
            // (seen on a real radio: login sent as seq 0 got no reply).
            send_seq: 1,
            tx_buf: VecDeque::new(),
            ping_seq: 0,
            ping_sent_at: None,
            last_ayt: None,
            last_ping: None,
            last_tracked: now,
            last_rx_seq: None,
            epoch: now,
        }
    }

    /// A control packet that is not tracked for retransmission.
    pub fn control(&self, typ: u16, seq: u16) -> Vec<u8> {
        new_packet(CONTROL_SIZE, typ, seq, self.my_id, self.remote_id)
    }

    /// An empty packet of `size` bytes with our ids filled in, for the caller to fill.
    pub fn blank(&self, size: usize) -> Vec<u8> {
        new_packet(size, 0, 0, self.my_id, self.remote_id)
    }

    /// Stamps a packet with the next sequence number and keeps a copy in
    /// case the radio asks for it again.
    pub fn track(&mut self, mut pkt: Vec<u8>, now: Instant) -> Vec<u8> {
        set_seq(&mut pkt, self.send_seq);
        if self.send_seq == 0 {
            self.tx_buf.clear();
        }
        if self.tx_buf.len() >= TX_BUFFER {
            self.tx_buf.pop_front();
        }
        self.tx_buf.push_back((self.send_seq, pkt.clone()));
        self.send_seq = self.send_seq.wrapping_add(1);
        self.last_tracked = now;
        self.stats.datagrams_out += 1;
        pkt
    }

    fn resend(&mut self, seq: u16, out: &mut Vec<Vec<u8>>) {
        self.stats.retransmits_requested_by_radio += 1;
        match self.tx_buf.iter().find(|(s, _)| *s == seq) {
            Some((_, p)) => out.push(p.clone()),
            None => {
                self.stats.retransmits_not_found += 1;
                // Fill the hole with an idle so the radio stops asking.
                out.push(self.control(T_IDLE, seq));
            }
        }
    }

    /// Handles what all streams share. Anything to send goes into `out`.
    pub fn on_datagram(&mut self, d: &[u8], now: Instant, out: &mut Vec<Vec<u8>>) -> Common {
        let Some(h) = head(d) else {
            return Common::Handled;
        };
        self.stats.datagrams_in += 1;

        if h.typ == T_RETRANSMIT {
            if d.len() == CONTROL_SIZE {
                self.resend(h.seq, out);
            } else {
                for pair in d[CONTROL_SIZE..].chunks_exact(2) {
                    self.resend(u16::from_le_bytes([pair[0], pair[1]]), out);
                }
            }
            return Common::Handled;
        }

        if d.len() == PING_SIZE && h.typ == T_PING {
            if d[0x10] == 0x00 {
                // The radio pinged us: echo it back with reply = 1.
                self.stats.radio_pings += 1;
                let mut p = new_packet(PING_SIZE, T_PING, h.seq, self.my_id, self.remote_id);
                p[0x10] = 0x01;
                p[0x11..0x15].copy_from_slice(&d[0x11..0x15]);
                out.push(p);
            } else if h.seq == self.ping_seq {
                if let Some(at) = self.ping_sent_at.take() {
                    self.stats.ping_rtt_ms = Some(now.duration_since(at).as_millis() as u64);
                }
                self.ping_seq = self.ping_seq.wrapping_add(1);
            }
            return Common::Handled;
        }

        if d.len() == CONTROL_SIZE {
            match h.typ {
                T_I_AM_HERE => {
                    self.remote_id = h.sent_id;
                    self.here = true;
                    out.push(self.control(T_ARE_YOU_READY, 1));
                    return Common::IAmHere;
                }
                T_ARE_YOU_READY => {
                    self.remote_id = h.sent_id;
                    return Common::IAmReady;
                }
                T_DISCONNECT => return Common::Disconnected,
                _ => {}
            }
        }

        // Track the radio's sequence numbers so gaps show up in stats.
        if h.typ == T_IDLE && h.seq != 0 && d.len() != PING_SIZE {
            if let Some(prev) = self.last_rx_seq {
                let gap = h.seq.wrapping_sub(prev);
                if gap > 1 && gap < 1000 {
                    self.stats.rx_seq_gaps += (gap - 1) as u64;
                }
            }
            self.last_rx_seq = Some(h.seq);
        }

        if d.len() == CONTROL_SIZE {
            Common::Handled
        } else {
            Common::Payload
        }
    }

    /// Timers: "are you there" until the radio answers, then pings and idles.
    pub fn tick(&mut self, now: Instant, out: &mut Vec<Vec<u8>>) {
        if !self.here {
            if self
                .last_ayt
                .map_or(true, |t| now.duration_since(t) >= ARE_YOU_THERE_PERIOD)
            {
                self.last_ayt = Some(now);
                out.push(self.control(T_ARE_YOU_THERE, 0));
            }
            return;
        }
        if self
            .last_ping
            .map_or(true, |t| now.duration_since(t) >= PING_PERIOD)
        {
            self.last_ping = Some(now);
            self.ping_sent_at = Some(now);
            let mut p = new_packet(PING_SIZE, T_PING, self.ping_seq, self.my_id, self.remote_id);
            let t = now.duration_since(self.epoch).as_millis() as u32;
            p[0x11..0x15].copy_from_slice(&t.to_le_bytes());
            out.push(p);
        }
        if now.duration_since(self.last_tracked) >= IDLE_PERIOD {
            let idle = self.control(T_IDLE, 0);
            out.push(self.track(idle, now));
        }
    }

    pub fn disconnect_packet(&self) -> Vec<u8> {
        self.control(T_DISCONNECT, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core() -> (StreamCore, Instant) {
        let now = Instant::now();
        (StreamCore::new("test", [192, 168, 1, 20], 0x1234, now), now)
    }

    #[test]
    fn id_from_ip_and_port() {
        let (c, _) = core();
        assert_eq!(c.my_id, 0x0114_1234);
    }

    #[test]
    fn first_tracked_packet_is_seq_1() {
        let (mut c, now) = core();
        let p = c.track(c.blank(0x20), now);
        assert_eq!(head(&p).unwrap().seq, 1);
        let p = c.track(c.blank(0x20), now);
        assert_eq!(head(&p).unwrap().seq, 2);
    }

    #[test]
    fn handshake_then_keepalives() {
        let (mut c, now) = core();
        let mut out = vec![];
        c.tick(now, &mut out);
        assert_eq!(head(&out[0]).unwrap().typ, T_ARE_YOU_THERE);

        out.clear();
        let here = new_packet(CONTROL_SIZE, T_I_AM_HERE, 0, 0xAABBCCDD, c.my_id);
        assert_eq!(c.on_datagram(&here, now, &mut out), Common::IAmHere);
        assert_eq!(c.remote_id, 0xAABBCCDD);
        let ready = head(&out[0]).unwrap();
        assert_eq!(
            (ready.typ, ready.seq, ready.rcvd_id),
            (T_ARE_YOU_READY, 1, 0xAABBCCDD)
        );

        out.clear();
        c.tick(now + Duration::from_millis(150), &mut out);
        let types: Vec<u16> = out.iter().map(|p| head(p).unwrap().typ).collect();
        assert_eq!(types, vec![T_PING, T_IDLE]);
    }

    #[test]
    fn echoes_radio_ping_and_resends_on_request() {
        let (mut c, now) = core();
        let mut out = vec![];
        let mut ping = new_packet(PING_SIZE, T_PING, 9, 1, c.my_id);
        ping[0x11..0x15].copy_from_slice(&[1, 2, 3, 4]);
        c.on_datagram(&ping, now, &mut out);
        assert_eq!(out[0][0x10], 1);
        assert_eq!(&out[0][0x11..0x15], &[1, 2, 3, 4]);
        assert_eq!(head(&out[0]).unwrap().seq, 9);

        out.clear();
        let sent = c.track(c.blank(0x20), now);
        let req = new_packet(CONTROL_SIZE, T_RETRANSMIT, 1, 1, c.my_id);
        c.on_datagram(&req, now, &mut out);
        assert_eq!(out, vec![sent]);
    }
}
