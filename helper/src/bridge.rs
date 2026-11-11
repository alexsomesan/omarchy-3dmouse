//! The Onshape bridge client (spec §4.5). The interface is UNOFFICIAL: an
//! endpoint spnav-onshape-bridge serves for its own in-page overlay. Keep all
//! knowledge of it in this module, so it can be swapped when upstream offers
//! a stable local API.
//!
//! The bridge only answers requests carrying `Origin: https://cad.onshape.com`,
//! so this module sends that header, and nothing else in the helper does. It
//! only ever makes two fixed requests: GET and POST of `/spnav/sensitivity`.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::Value;
use ureq::Agent;
use ureq::tls::{PemItem, RootCerts, TlsConfig, TlsProvider};

use crate::engine::Bridge;
use crate::protocol::{BridgeStatus, Onshape};

/// Where the bridge listens; its certificate is issued for this IP.
pub const BRIDGE_ADDR: SocketAddr =
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 51, 68, 120)), 8181);
const PATH: &str = "/spnav/sensitivity";
const ORIGIN: &str = "https://cad.onshape.com";
const TIMEOUT: Duration = Duration::from_secs(1);
/// The bridge answers with a few bytes; anything larger is not the bridge.
const MAX_BODY: u64 = 4096;
const UNIT: &str = "spnav-onshape-bridge.service";

pub struct HttpsBridge {
    addr: SocketAddr,
    /// The bridge's state dirs, in lookup order (`$XDG_STATE_HOME/…`, then
    /// `$XDG_DATA_HOME/…`): `ca.crt.pem` and `sensitivity.conf` live there.
    dirs: Vec<PathBuf>,
    unit_loaded: Box<dyn FnMut() -> bool>,
}

/// Why a request didn't produce a value.
enum Failure {
    /// Nothing usable answered: refused, timed out, not the bridge.
    Unreachable(String),
    /// TLS verification failed, or there is no usable CA to verify with.
    Cert(String),
}

impl HttpsBridge {
    pub fn new(
        addr: SocketAddr,
        dirs: Vec<PathBuf>,
        unit_loaded: Box<dyn FnMut() -> bool>,
    ) -> Self {
        HttpsBridge {
            addr,
            dirs,
            unit_loaded,
        }
    }

    /// The user's bridge: XDG dirs and the systemd user unit.
    pub fn system() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let xdg = |var: &str, default: &str| {
            std::env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(default))
                .join("spnav-onshape-bridge")
        };
        let dirs = vec![
            xdg("XDG_STATE_HOME", ".local/state"),
            xdg("XDG_DATA_HOME", ".local/share"),
        ];
        HttpsBridge::new(BRIDGE_ADDR, dirs, Box::new(unit_loaded))
    }

    fn url(&self) -> String {
        format!("https://{}{PATH}", self.addr)
    }

    /// An agent whose only trusted root is the bridge's own CA.
    fn agent(&self) -> Result<Agent, Failure> {
        let Some(ca) = self
            .dirs
            .iter()
            .map(|d| d.join("ca.crt.pem"))
            .find(|p| p.exists())
        else {
            return Err(self.no_ca("no ca.crt.pem in the bridge's state dirs"));
        };
        let pem = std::fs::read(&ca).map_err(|e| self.no_ca(&format!("{}: {e}", ca.display())))?;
        let certs: Vec<_> = ureq::tls::parse_pem(&pem)
            .filter_map(|item| match item {
                Ok(PemItem::Certificate(cert)) => Some(cert),
                _ => None,
            })
            .collect();
        if certs.is_empty() {
            return Err(self.no_ca(&format!("{}: no certificate in it", ca.display())));
        }
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::new_with_certs(&certs))
            .build();
        let config = Agent::config_builder()
            .tls_config(tls)
            .proxy(None)
            .max_redirects(0)
            .timeout_connect(Some(TIMEOUT))
            .timeout_global(Some(TIMEOUT))
            .http_status_as_error(false)
            .build();
        Ok(config.into())
    }

    /// Without a CA nothing can be verified. If something answers on the
    /// bridge's port, that's a certificate problem; if not, the bridge is
    /// down or absent.
    fn no_ca(&self, why: &str) -> Failure {
        match TcpStream::connect_timeout(&self.addr, TIMEOUT) {
            Ok(_) => Failure::Cert(why.to_string()),
            Err(e) => Failure::Unreachable(format!("{e}")),
        }
    }

    fn request(&mut self, post: Option<f64>) -> Result<f64, Failure> {
        let agent = self.agent()?;
        let url = self.url();
        let response = match post {
            None => agent.get(&url).header("Origin", ORIGIN).call(),
            Some(v) => agent
                .post(&url)
                .header("Origin", ORIGIN)
                .header("Content-Type", "application/json")
                .send(serde_json::json!({ "sensitivity": v }).to_string()),
        };
        let mut response = response.map_err(classify)?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_string()
            .map_err(classify)?;
        if status != 200 {
            return Err(Failure::Unreachable(format!(
                "bridge answered HTTP {status}"
            )));
        }
        parse_value(&body).ok_or_else(|| Failure::Unreachable("bridge sent no sensitivity".into()))
    }

    /// The state for a failed request (spec §4.5 table).
    fn status_after(&mut self, failure: Failure) -> Onshape {
        match failure {
            Failure::Cert(why) => {
                eprintln!("onshape bridge: certificate problem: {why}");
                Onshape {
                    bridge: BridgeStatus::CertError,
                    value: None,
                }
            }
            Failure::Unreachable(why) => {
                if (self.unit_loaded)() {
                    eprintln!("onshape bridge: unit installed but not answering: {why}");
                    Onshape {
                        bridge: BridgeStatus::Stopped,
                        value: self.saved_value(),
                    }
                } else {
                    Onshape {
                        bridge: BridgeStatus::Absent,
                        value: None,
                    }
                }
            }
        }
    }

    /// The last value the bridge saved, read only; never written here.
    fn saved_value(&self) -> Option<f64> {
        let path = self
            .dirs
            .iter()
            .map(|d| d.join("sensitivity.conf"))
            .find(|p| p.exists())?;
        parse_conf(&path)
    }
}

impl Bridge for HttpsBridge {
    fn read(&mut self) -> Onshape {
        match self.request(None) {
            Ok(value) => Onshape {
                bridge: BridgeStatus::Ok,
                value: Some(value),
            },
            Err(failure) => self.status_after(failure),
        }
    }

    fn write(&mut self, value: f64) -> Onshape {
        match self.request(Some(value)) {
            Ok(value) => Onshape {
                bridge: BridgeStatus::Ok,
                value: Some(value),
            },
            Err(failure) => self.status_after(failure),
        }
    }
}

/// A TLS failure is a certificate problem; anything else means nothing
/// usable answered.
fn classify(err: ureq::Error) -> Failure {
    let tls = match &err {
        ureq::Error::Rustls(_) | ureq::Error::Tls(_) => true,
        ureq::Error::Io(e) => e.kind() == ErrorKind::InvalidData,
        _ => false,
    };
    if tls {
        Failure::Cert(err.to_string())
    } else {
        Failure::Unreachable(err.to_string())
    }
}

/// `{"sensitivity": N}` with N finite and within what the bridge accepts.
fn parse_value(body: &str) -> Option<f64> {
    let v: Value = serde_json::from_str(body).ok()?;
    v.get("sensitivity")?
        .as_f64()
        .filter(|n| n.is_finite() && (0.01..=10.0).contains(n))
}

/// `sensitivity.conf` holds one `%g` number; validated like the bridge does.
fn parse_conf(path: &Path) -> Option<f64> {
    let text = std::fs::read_to_string(path).ok()?;
    let n: f64 = text.lines().next()?.trim().parse().ok()?;
    (n.is_finite() && (0.01..=10.0).contains(&n)).then_some(n)
}

/// `systemctl --user show -p LoadState,ActiveState`, parsed: the unit is
/// installed unless `LoadState=not-found` (or systemctl can't say).
fn unit_loaded() -> bool {
    let output = Command::new("systemctl")
        .args(["--user", "show", "-p", "LoadState,ActiveState", UNIT])
        .output();
    let Ok(output) = output else { return false };
    let text = String::from_utf8_lossy(&output.stdout);
    let load = text
        .lines()
        .find_map(|l| l.strip_prefix("LoadState="))
        .unwrap_or("not-found");
    let active = text
        .lines()
        .find_map(|l| l.strip_prefix("ActiveState="))
        .unwrap_or("?");
    eprintln!("onshape bridge: unit LoadState={load} ActiveState={active}");
    load != "not-found"
}
