//! Seam 4: the spacenavd adapter over sixdof (spec §4.2), against a fake
//! spacenavd on a temporary Unix socket.

mod fake_spacenavd;

use std::time::Duration;

use fake_spacenavd::{FakeSpacenavd, TempDir, words};
use omarchy_3dmouse::daemon::SpnavDaemon;
use omarchy_3dmouse::engine::{Daemon, DaemonError, DaemonEvent, Snapshot};
use omarchy_3dmouse::protocol::DaemonStatus;

fn installed() -> bool {
    true
}
fn not_installed() -> bool {
    false
}

fn connected(fake: &FakeSpacenavd) -> SpnavDaemon {
    let mut d = SpnavDaemon::new(fake.socket().to_path_buf(), installed);
    d.connect().expect("connects");
    // SET_NAME has no reply, so connect returns before the fake has it.
    fake.wait_for(|s| s.name.len() >= "omarchy-3dmouse".len());
    d
}

#[test]
fn handshakes_v1_then_masks_events_to_dev_and_cfg_and_names_itself() {
    let fake = FakeSpacenavd::start();
    let _d = connected(&fake);
    fake.wait_for(|s| !s.name.is_empty());
    fake.with(|s| {
        assert_eq!(
            s.handshake,
            vec![[0x01, 0x55, 0xaa, 0x7f]],
            "int32 0x7faa5501, LE"
        );
        assert_eq!(s.evmask, Some(0x0c), "DEV|CFG only: no motion or buttons");
        assert_eq!(String::from_utf8_lossy(&s.name), "omarchy-3dmouse");
    });
}

#[test]
fn frames_are_32_byte_little_endian_with_the_tag_and_f32_bits() {
    let fake = FakeSpacenavd::start();
    let mut d = connected(&fake);
    fake.with(|s| s.frames.clear());
    d.set_axes([0.45, 0.45, 1.0001, 1.33, 2.5, 1.33]).unwrap();
    let frame = fake.with(|s| s.frames[0]);
    assert_eq!(
        &frame[0..4],
        &[0x02, 0x30, 0xaa, 0x7f],
        "0x7faa0000 | SCFG_SENS_AXIS"
    );
    assert_eq!(&frame[4..8], &0.45f32.to_bits().to_le_bytes());
    let w = words(&frame);
    let sent: Vec<f32> = w[1..7].iter().map(|x| f32::from_bits(*x as u32)).collect();
    assert_eq!(sent, vec![0.45, 0.45, 1.0001, 1.33, 2.5, 1.33]);
    assert_eq!(w[7], 0);

    fake.with(|s| s.frames.clear());
    d.set_overall(0.1).unwrap();
    assert_eq!(fake.requests(), vec![0x3000]);
    assert_eq!(fake.with(|s| s.config.overall), 0.1);
}

#[test]
fn reads_speeds_and_swap_yz() {
    let fake = FakeSpacenavd::start();
    fake.with(|s| s.config.swap_yz = true);
    let mut d = connected(&fake);
    fake.with(|s| s.frames.clear());
    assert_eq!(
        d.read().unwrap(),
        Snapshot {
            overall: 1.0,
            axes: [0.45, 0.45, 1.0, 1.33, 3.0, 1.33],
            swap_yz: true
        }
    );
    assert_eq!(fake.requests(), vec![0x3001, 0x3003, 0x3011]);
}

#[test]
fn device_names_longer_than_one_chunk_are_reassembled() {
    let fake = FakeSpacenavd::start();
    let long = "3Dconnexion SpaceMouse Enterprise Wireless (Bluetooth)";
    fake.with(|s| s.config.device = Some(long.into()));
    let mut d = connected(&fake);
    assert_eq!(d.device_name().unwrap().as_deref(), Some(long));
}

#[test]
fn no_device_is_none_not_an_error() {
    let fake = FakeSpacenavd::start();
    fake.with(|s| s.config.device = None);
    let mut d = connected(&fake);
    assert_eq!(d.device_name().unwrap(), None);
    // Config still works without a device: it is global.
    assert!(d.read().is_ok());
}

#[test]
fn events_between_a_request_and_its_reply_are_kept() {
    let fake = FakeSpacenavd::start();
    let mut d = connected(&fake);
    fake.with(|s| {
        s.config
            .events_before
            .push((0x3001, [4, 0x3001, 0, 0, 0, 0, 0, 0])); // CFG
        s.config
            .events_before
            .push((0x3003, [3, 0, 7, 0x206, 0x046d, 0xc626, 0, 0])); // DEV add
    });
    assert_eq!(d.read().unwrap().overall, 1.0);
    let events = d.events().unwrap();
    assert!(events.contains(&DaemonEvent::Config), "{events:?}");
    assert!(events.contains(&DaemonEvent::Device), "{events:?}");
}

#[test]
fn events_arriving_on_their_own_are_drained_without_blocking() {
    let fake = FakeSpacenavd::start();
    let mut d = connected(&fake);
    assert_eq!(d.events().unwrap(), vec![]);
    fake.push_event([4, 0x3001, 0, 0, 0, 0, 0, 0]);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(d.events().unwrap(), vec![DaemonEvent::Config]);
}

#[test]
fn save_and_restore_are_separate_requests_and_refusal_is_reported() {
    let fake = FakeSpacenavd::start();
    let mut d = connected(&fake);
    fake.with(|s| s.frames.clear());
    d.save().unwrap();
    d.restore().unwrap();
    assert_eq!(fake.requests(), vec![0x3ffe, 0x3fff]);
    fake.with(|s| s.config.refuse_save = true);
    assert!(matches!(d.save(), Err(DaemonError::Refused(_))));
    assert!(!fake.requests().contains(&0x4000), "never CFG_RESET");
}

#[test]
fn status_when_connecting_fails() {
    let dir = TempDir::new("nosock");
    let missing = dir.0.join("spnav.sock");
    let mut d = SpnavDaemon::new(missing.clone(), installed);
    assert_eq!(
        d.connect(),
        Err(DaemonStatus::NotRunning),
        "ENOENT, binary present"
    );
    let mut d = SpnavDaemon::new(missing.clone(), not_installed);
    assert_eq!(
        d.connect(),
        Err(DaemonStatus::NotInstalled),
        "ENOENT, no binary"
    );

    // A stale socket after a crash: ECONNREFUSED.
    drop(std::os::unix::net::UnixListener::bind(&missing).unwrap());
    let mut d = SpnavDaemon::new(missing, installed);
    assert_eq!(d.connect(), Err(DaemonStatus::NotRunning), "ECONNREFUSED");
}

#[test]
fn eof_is_lost_and_a_fresh_connection_works_after_a_restart() {
    let fake = FakeSpacenavd::start();
    let mut d = connected(&fake);
    fake.stop();
    std::thread::sleep(Duration::from_millis(50));
    assert!(matches!(d.events(), Err(DaemonError::Lost(_))));
    d.disconnect();
    assert_eq!(d.connect(), Err(DaemonStatus::NotRunning));
    fake.listen();
    d.connect().expect("reconnects after restart");
    assert!(d.read().is_ok());
    assert_eq!(fake.with(|s| s.handshake.len()), 2, "handshake re-run");
    assert_eq!(fake.with(|s| s.evmask), Some(0x0c), "event mask re-sent");
}
