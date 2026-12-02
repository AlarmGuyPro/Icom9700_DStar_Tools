//! Runs the radio driver against a minimal fake IC-9700 network server.
//! This checks our side of the handshake hangs together; it can't prove a
//! real radio agrees, which is what ic9700-diag is for.

use std::net::SocketAddrV4;
use std::time::Duration;

use dstar_engine::capture::Capture;
use dstar_engine::icom::civ::{self, Reply};
use dstar_engine::icom::packets::*;
use dstar_engine::icom::radio::{connect, RadioConfig, RadioEvent};
use tokio::net::UdpSocket;

const RADIO_ID: u32 = 0x5555_0001;
const TOKEN: u32 = 0x1122_3344;

fn reply(size: usize, typ: u16, to: u32) -> Vec<u8> {
    new_packet(size, typ, 0, RADIO_ID, to)
}

async fn fake_radio(control: UdpSocket, civ_sock: UdpSocket) {
    let civ_port = civ_sock.local_addr().unwrap().port();
    let mut buf = [0u8; 1024];
    let mut vbuf = [0u8; 1024];
    loop {
        tokio::select! {
            Ok((n, from)) = control.recv_from(&mut buf) => {
                let d = &buf[..n];
                let h = head(d).unwrap();
                let out: Vec<Vec<u8>> = match (n, h.typ) {
                    (CONTROL_SIZE, T_ARE_YOU_THERE) => vec![reply(CONTROL_SIZE, T_I_AM_HERE, h.sent_id)],
                    (CONTROL_SIZE, T_ARE_YOU_READY) => vec![reply(CONTROL_SIZE, T_ARE_YOU_READY, h.sent_id)],
                    (LOGIN_SIZE, _) => {
                        // A real IC-9700 ignores a tracked packet with seq 0.
                        assert_ne!(h.seq, 0, "login must not use seq 0");
                        assert_eq!(&d[0x40..0x40 + 6], passcode("morgan").as_slice());
                        assert_eq!(&d[0x50..0x50 + 6], passcode("secret").as_slice());
                        let mut r = reply(LOGIN_RESPONSE_SIZE, 0, h.sent_id);
                        r[0x1a..0x1c].copy_from_slice(&d[0x1a..0x1c]);
                        r[0x1c..0x20].copy_from_slice(&TOKEN.to_le_bytes());
                        r[0x40..0x44].copy_from_slice(b"FTTH");
                        let mut caps = reply(CAPABILITIES_SIZE + RADIO_CAP_SIZE, 0, h.sent_id);
                        let c = &mut caps[CAPABILITIES_SIZE..];
                        c[0x07..0x09].copy_from_slice(&0x8010u16.to_le_bytes());
                        c[0x0a..0x10].copy_from_slice(&[0, 0x90, 0xc7, 1, 2, 3]);
                        c[0x10..0x17].copy_from_slice(b"IC-9700");
                        c[0x52] = 0xA2;
                        vec![r, caps]
                    }
                    (TOKEN_SIZE, _) if d[0x15] == TOKEN_CONFIRM => {
                        assert_eq!(le32(d, 0x1c), TOKEN);
                        vec![reply(CONNINFO_SIZE, 0, h.sent_id)] // busy = 0
                    }
                    (CONNINFO_SIZE, _) => {
                        assert_eq!(d[0x15], 0x03);
                        assert_eq!(&d[0x2a..0x30], &[0, 0x90, 0xc7, 1, 2, 3]);
                        let mut st = reply(STATUS_SIZE, 0, h.sent_id);
                        st[0x42..0x44].copy_from_slice(&civ_port.to_be_bytes());
                        st[0x46..0x48].copy_from_slice(&50003u16.to_be_bytes());
                        vec![st]
                    }
                    _ => vec![],
                };
                for p in out { control.send_to(&p, from).await.unwrap(); }
            }
            Ok((n, from)) = civ_sock.recv_from(&mut vbuf) => {
                let d = &vbuf[..n];
                let h = head(d).unwrap();
                let civ_client_id = h.sent_id;
                let mut out = vec![];
                match (n, h.typ) {
                    (CONTROL_SIZE, T_ARE_YOU_THERE) => out.push(reply(CONTROL_SIZE, T_I_AM_HERE, h.sent_id)),
                    (CONTROL_SIZE, T_ARE_YOU_READY) => out.push(reply(CONTROL_SIZE, T_ARE_YOU_READY, h.sent_id)),
                    (OPENCLOSE_SIZE, _) if d[0x15] == 0x04 => {
                        // Data starts flowing: announce the frequency.
                        out.push(civ_packet(civ_client_id, &civ::encode(0x00, 0xA2, &[0x00, 0, 0, 0x67, 0x45, 0x01])));
                    }
                    (len, _) if len > CIV_HEADER_SIZE && d[0x10] == 0xC1 => {
                        let frames = civ::split_frames(&d[CIV_HEADER_SIZE..]);
                        assert_eq!(frames[0].to, 0xA2);
                        if frames[0].body == [civ::CMD_READ_FREQ] {
                            out.push(civ_packet(civ_client_id, &civ::encode(0xE0, 0xA2, &[0x03, 0, 0, 0x45, 0x23, 0x01])));
                        }
                    }
                    _ => {}
                }
                for p in out { civ_sock.send_to(&p, from).await.unwrap(); }
            }
        }
    }
}

fn civ_packet(to: u32, frame: &[u8]) -> Vec<u8> {
    let mut p = reply(CIV_HEADER_SIZE, 0, to);
    p[0..4].copy_from_slice(&((CIV_HEADER_SIZE + frame.len()) as u32).to_le_bytes());
    p[6] = 1;
    p[0x10] = 0xC1;
    p[0x11..0x13].copy_from_slice(&(frame.len() as u16).to_le_bytes());
    p.extend_from_slice(frame);
    p
}

#[tokio::test]
async fn logs_in_and_talks_civ() {
    let control = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let civ_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = control.local_addr().unwrap().port();
    tokio::spawn(fake_radio(control, civ_sock));

    let mut radio = connect(
        RadioConfig {
            radio: SocketAddrV4::new([127, 0, 0, 1].into(), port),
            username: "morgan".into(),
            password: "secret".into(),
            client_name: "test".into(),
            request_audio: false,
        },
        Capture::disabled(),
    )
    .await
    .unwrap();

    let mut seen = vec![];
    let mut freqs = vec![];
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = radio.events.recv().await {
            match &ev {
                RadioEvent::Reachable => seen.push("reachable"),
                RadioEvent::LoginOk { connection } => {
                    assert_eq!(connection, "FTTH");
                    seen.push("login")
                }
                RadioEvent::Info(i) => {
                    assert_eq!((i.name.as_str(), i.civ_addr), ("IC-9700", 0xA2));
                    seen.push("info")
                }
                RadioEvent::StreamPorts { .. } => seen.push("ports"),
                RadioEvent::CivReady => {
                    seen.push("civ");
                    radio.send_civ(0xA2, &[civ::CMD_READ_FREQ]).await;
                }
                RadioEvent::Civ(f) => {
                    if let Reply::FrequencyHz(hz) = civ::interpret(&f.body) {
                        freqs.push(hz);
                        if freqs.len() == 2 {
                            break;
                        }
                    }
                }
                RadioEvent::Stats { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    })
    .await;
    assert!(result.is_ok(), "timed out; got {seen:?}");
    assert_eq!(seen, vec!["reachable", "login", "info", "ports", "civ"]);
    assert_eq!(freqs, vec![145_670_000, 123_450_000]);
    radio.shutdown().await;
}
