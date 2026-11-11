//! Seam 5: the Onshape bridge client (spec §4.5), against a fake HTTPS
//! bridge with a CA generated in the test.

mod fake_bridge;
mod fake_spacenavd;

use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;

use fake_bridge::{BRIDGE_IP, FakeBridge, Leaf, TestCa};
use fake_spacenavd::TempDir;
use omarchy_3dmouse::bridge::HttpsBridge;
use omarchy_3dmouse::engine::Bridge;
use omarchy_3dmouse::protocol::{BridgeStatus, Onshape};

/// The bridge's state dir (`$XDG_STATE_HOME/...`) and the fallback
/// (`$XDG_DATA_HOME/...`), in a temporary home.
struct Dirs {
    _tmp: TempDir,
    state: PathBuf,
    data: PathBuf,
}

fn dirs() -> Dirs {
    let tmp = TempDir::new("bridge");
    let state = tmp.0.join("state/spnav-onshape-bridge");
    let data = tmp.0.join("data/spnav-onshape-bridge");
    Dirs {
        state,
        data,
        _tmp: tmp,
    }
}

fn client(addr: SocketAddr, d: &Dirs, unit_loaded: bool) -> HttpsBridge {
    let unit: Box<dyn FnMut() -> bool> = Box::new(move || unit_loaded);
    HttpsBridge::new(addr, vec![d.state.clone(), d.data.clone()], unit)
}

/// An address on the bridge IP where nothing listens.
fn closed_port() -> SocketAddr {
    let l = TcpListener::bind((BRIDGE_IP, 0)).unwrap();
    l.local_addr().unwrap()
}

#[test]
fn reads_the_calibration_sending_onshapes_origin() {
    let ca = TestCa::new("bridge CA");
    let d = dirs();
    ca.install(&d.state);
    let fake = FakeBridge::start(&ca, Leaf::default());
    let mut b = client(fake.addr, &d, true);
    assert_eq!(
        b.read(),
        Onshape {
            bridge: BridgeStatus::Ok,
            value: Some(0.1)
        }
    );
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        (reqs[0].method.as_str(), reqs[0].path.as_str()),
        ("GET", "/spnav/sensitivity")
    );
    assert_eq!(reqs[0].header("origin"), ["https://cad.onshape.com"]);
}

#[test]
fn writes_the_calibration_as_json() {
    let ca = TestCa::new("bridge CA");
    let d = dirs();
    ca.install(&d.state);
    let fake = FakeBridge::start(&ca, Leaf::default());
    let mut b = client(fake.addr, &d, true);
    assert_eq!(
        b.write(0.75),
        Onshape {
            bridge: BridgeStatus::Ok,
            value: Some(0.75)
        }
    );
    let req = &fake.requests()[0];
    assert_eq!(req.method, "POST");
    assert_eq!(req.header("origin"), ["https://cad.onshape.com"]);
    let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body, serde_json::json!({"sensitivity": 0.75}));
}

#[test]
fn the_ca_falls_back_to_the_data_dir() {
    let ca = TestCa::new("bridge CA");
    let d = dirs();
    ca.install(&d.data);
    let fake = FakeBridge::start(&ca, Leaf::default());
    assert_eq!(client(fake.addr, &d, false).read().bridge, BridgeStatus::Ok);
}

#[test]
fn a_loaded_unit_that_doesnt_answer_is_stopped_with_the_saved_value() {
    let d = dirs();
    TestCa::new("bridge CA").install(&d.state);
    std::fs::write(d.state.join("sensitivity.conf"), "0.25\n").unwrap();
    let mut b = client(closed_port(), &d, true);
    assert_eq!(
        b.read(),
        Onshape {
            bridge: BridgeStatus::Stopped,
            value: Some(0.25)
        }
    );

    std::fs::write(d.state.join("sensitivity.conf"), "lots\n").unwrap();
    assert_eq!(
        b.read(),
        Onshape {
            bridge: BridgeStatus::Stopped,
            value: None
        }
    );
    std::fs::remove_file(d.state.join("sensitivity.conf")).unwrap();
    assert_eq!(
        b.read(),
        Onshape {
            bridge: BridgeStatus::Stopped,
            value: None
        }
    );
}

#[test]
fn no_unit_and_no_answer_is_absent() {
    let d = dirs(); // no CA, no state dir: a machine without the bridge
    let mut b = client(closed_port(), &d, false);
    assert_eq!(
        b.read(),
        Onshape {
            bridge: BridgeStatus::Absent,
            value: None
        }
    );
    assert_eq!(
        b.write(0.5),
        Onshape {
            bridge: BridgeStatus::Absent,
            value: None
        }
    );
}

#[test]
fn a_certificate_from_another_ca_is_a_cert_error() {
    let d = dirs();
    TestCa::new("someone else").install(&d.state);
    let fake = FakeBridge::start(&TestCa::new("bridge CA"), Leaf::default());
    let mut b = client(fake.addr, &d, true);
    assert_eq!(
        b.read(),
        Onshape {
            bridge: BridgeStatus::CertError,
            value: None
        }
    );
    assert!(
        fake.requests().is_empty(),
        "nothing sent over an untrusted connection"
    );
}

#[test]
fn an_expired_certificate_is_a_cert_error() {
    let ca = TestCa::new("bridge CA");
    let d = dirs();
    ca.install(&d.state);
    let fake = FakeBridge::start(
        &ca,
        Leaf {
            expired: true,
            ..Leaf::default()
        },
    );
    assert_eq!(
        client(fake.addr, &d, true).read().bridge,
        BridgeStatus::CertError
    );
}

#[test]
fn a_certificate_for_another_ip_is_rejected() {
    let ca = TestCa::new("bridge CA");
    let d = dirs();
    ca.install(&d.state);
    let other = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let fake = FakeBridge::start(
        &ca,
        Leaf {
            ip: other,
            expired: false,
        },
    );
    assert_eq!(
        client(fake.addr, &d, true).read().bridge,
        BridgeStatus::CertError
    );
    assert!(fake.requests().is_empty());
}

#[test]
fn a_missing_ca_with_a_bridge_answering_is_a_cert_error() {
    let d = dirs(); // no ca.crt.pem anywhere
    let fake = FakeBridge::start(&TestCa::new("bridge CA"), Leaf::default());
    assert_eq!(
        client(fake.addr, &d, true).read().bridge,
        BridgeStatus::CertError
    );
}

#[test]
fn an_unreadable_ca_file_is_a_cert_error() {
    let d = dirs();
    std::fs::create_dir_all(&d.state).unwrap();
    std::fs::write(d.state.join("ca.crt.pem"), "not a certificate").unwrap();
    let fake = FakeBridge::start(&TestCa::new("bridge CA"), Leaf::default());
    assert_eq!(
        client(fake.addr, &d, true).read().bridge,
        BridgeStatus::CertError
    );
}
