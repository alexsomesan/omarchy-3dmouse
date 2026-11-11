//! A fake spnav-onshape-bridge: HTTPS on 127.51.68.120:<random port>, with a
//! CA and leaf generated per test (rcgen). It answers `/spnav/sensitivity`
//! like the real bridge (GET/POST, Origin-gated) and records each request.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;

use rcgen::{
    BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, SanType, date_time_ymd,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

pub const BRIDGE_IP: Ipv4Addr = Ipv4Addr::new(127, 51, 68, 120);

/// A test CA: its PEM and the means to sign leaves.
pub struct TestCa {
    pub pem: String,
    issuer: Issuer<'static, KeyPair>,
    der: CertificateDer<'static>,
}

impl TestCa {
    pub fn new(name: &str) -> TestCa {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.distinguished_name.push(DnType::CommonName, name);
        let cert = params.self_signed(&key).unwrap();
        TestCa {
            pem: cert.pem(),
            der: cert.der().clone(),
            issuer: Issuer::new(params, key),
        }
    }

    /// Writes the CA as `<dir>/ca.crt.pem`, as the bridge does.
    pub fn install(&self, dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("ca.crt.pem"), &self.pem).unwrap();
    }
}

/// How the leaf certificate is made.
pub struct Leaf {
    pub ip: IpAddr,
    pub expired: bool,
}

impl Default for Leaf {
    fn default() -> Leaf {
        Leaf {
            ip: IpAddr::V4(BRIDGE_IP),
            expired: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Request {
    pub fn header(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
}

pub struct FakeBridge {
    pub addr: SocketAddr,
    pub requests: Arc<Mutex<Vec<Request>>>,
    pub value: Arc<Mutex<f64>>,
}

impl FakeBridge {
    pub fn start(ca: &TestCa, leaf: Leaf) -> FakeBridge {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.subject_alt_names = vec![SanType::IpAddress(leaf.ip)];
        params
            .distinguished_name
            .push(DnType::CommonName, "spnav-onshape-bridge");
        if leaf.expired {
            params.not_before = date_time_ymd(2020, 1, 1);
            params.not_after = date_time_ymd(2021, 1, 1);
        }
        let cert = params.signed_by(&key, &ca.issuer).unwrap();
        let chain = vec![cert.der().clone(), ca.der.clone()];
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));

        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .unwrap();
        let config = Arc::new(config);

        let listener = TcpListener::bind((BRIDGE_IP, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let value = Arc::new(Mutex::new(0.1));
        let (reqs, val) = (requests.clone(), value.clone());
        thread::spawn(move || {
            for tcp in listener.incoming() {
                let Ok(tcp) = tcp else { return };
                let conn = rustls::ServerConnection::new(config.clone()).unwrap();
                let stream = rustls::StreamOwned::new(conn, tcp);
                let (reqs, val) = (reqs.clone(), val.clone());
                thread::spawn(move || {
                    serve(stream, reqs, val);
                });
            }
        });
        FakeBridge {
            addr,
            requests,
            value,
        }
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

fn serve<S: Read + Write>(stream: S, reqs: Arc<Mutex<Vec<Request>>>, val: Arc<Mutex<f64>>) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() || line.is_empty() {
        return; // the client gave up during the handshake
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).is_err() {
            return;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let len = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0usize);
    let mut body = vec![0u8; len];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    let req = Request {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).into(),
    };
    reqs.lock().unwrap().push(req.clone());

    let origin_ok = req.header("origin") == ["https://cad.onshape.com"];
    let (status, out) = if !origin_ok {
        ("403 Forbidden", "origin not allowed".to_string())
    } else if req.path != "/spnav/sensitivity" {
        ("404 Not Found", String::new())
    } else {
        if req.method == "POST" {
            let v: serde_json::Value = serde_json::from_str(&req.body).unwrap_or_default();
            if let Some(n) = v["sensitivity"].as_f64() {
                *val.lock().unwrap() = n;
            }
        }
        (
            "200 OK",
            format!("{{\"sensitivity\": {}}}", *val.lock().unwrap()),
        )
    };
    let stream = reader.get_mut();
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
        out.len()
    );
    let _ = stream.flush();
}
