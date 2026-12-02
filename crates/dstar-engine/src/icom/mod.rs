//! The IC-9700's network control server: the UDP protocol used by RS-BA1
//! and implemented in the open by wfview and kappanhang.
//!
//! The radio listens on a control port (50001 by default). After login it
//! tells us where its CI-V port (50002) and audio port (50003) are. Each of
//! those three is a separate [`stream::StreamCore`] with its own handshake,
//! keepalives and retransmit buffer.

pub mod civ;
pub mod packets;
pub mod radio;
pub mod stream;

pub use radio::{RadioConfig, RadioEvent, RadioHandle, RadioInfo};
