//! Small networking helpers.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

/// Finds which local IPv4 address the OS would use to reach `peer`.
///
/// Connecting a UDP socket sends nothing; it only asks the routing table.
/// The radio needs this address because the gateway replies tell it where
/// to send its voice stream.
pub fn local_ipv4_toward(peer: Ipv4Addr) -> std::io::Result<Ipv4Addr> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    sock.connect(SocketAddr::new(IpAddr::V4(peer), 9))?;
    match sock.local_addr()?.ip() {
        IpAddr::V4(v4) => Ok(v4),
        IpAddr::V6(_) => Err(std::io::Error::other("route to the radio uses IPv6")),
    }
}
