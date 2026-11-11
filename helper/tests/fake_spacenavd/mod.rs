//! A minimal spacenavd for tests: a Unix socket that speaks protocol v1,
//! holds speed config, records every frame byte for byte, and can inject
//! events, refusals and EOF. (sixdof's own fake daemon is private to its
//! tests, so this one is ours; spec §8.1.)

#![allow(dead_code)]

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const TAG: i32 = 0x7faa_0000;
pub const SET_NAME: i32 = 0x1000;
pub const SET_EVMASK: i32 = 0x1003;
pub const DEV_NAME: i32 = 0x2000;
pub const DEV_PATH: i32 = 0x2001;
pub const DEV_NAXES: i32 = 0x2002;
pub const DEV_NBUTTONS: i32 = 0x2003;
pub const DEV_USBID: i32 = 0x2004;
pub const DEV_TYPE: i32 = 0x2005;
pub const SCFG_SENS: i32 = 0x3000;
pub const GCFG_SENS: i32 = 0x3001;
pub const SCFG_SENS_AXIS: i32 = 0x3002;
pub const GCFG_SENS_AXIS: i32 = 0x3003;
pub const GCFG_SWAPYZ: i32 = 0x3011;
pub const CFG_SAVE: i32 = 0x3ffe;
pub const CFG_RESTORE: i32 = 0x3fff;
pub const CFG_RESET: i32 = 0x4000;

pub const UEV_DEV: i32 = 3;
pub const UEV_CFG: i32 = 4;

/// One 32-byte frame, as raw bytes off the wire.
pub type Frame = [u8; 32];

/// Decodes a frame as eight little-endian int32 words.
pub fn words(frame: &Frame) -> [i32; 8] {
    std::array::from_fn(|i| i32::from_le_bytes(frame[i * 4..i * 4 + 4].try_into().unwrap()))
}

pub struct Config {
    pub overall: f32,
    pub axes: [f32; 6],
    pub swap_yz: bool,
    pub device: Option<String>,
    pub refuse_save: bool,
    /// Events sent just before the reply to the next request of this id.
    pub events_before: Vec<(i32, [i32; 8])>,
}

pub struct Shared {
    pub config: Config,
    /// The 4-byte handshake, as received.
    pub handshake: Vec<[u8; 4]>,
    /// Every 32-byte frame received, in order, across connections.
    pub frames: Vec<Frame>,
    pub evmask: Option<i32>,
    /// Bytes of SET_NAME payloads received.
    pub name: Vec<u8>,
    clients: Vec<UnixStream>,
}

pub struct FakeSpacenavd {
    pub path: PathBuf,
    pub shared: Arc<Mutex<Shared>>,
    _dir: TempDir,
}

/// A temporary directory removed on drop.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> TempDir {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("o3m-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

impl FakeSpacenavd {
    pub fn start() -> FakeSpacenavd {
        let dir = TempDir::new("spnav");
        let path = dir.0.join("spnav.sock");
        let shared = Arc::new(Mutex::new(Shared {
            config: Config {
                overall: 1.0,
                axes: [0.45, 0.45, 1.0, 1.33, 3.0, 1.33],
                swap_yz: false,
                device: Some("3Dconnexion SpaceNavigator".into()),
                refuse_save: false,
                events_before: Vec::new(),
            },
            handshake: Vec::new(),
            frames: Vec::new(),
            evmask: None,
            name: Vec::new(),
            clients: Vec::new(),
        }));
        let fake = FakeSpacenavd {
            path,
            shared,
            _dir: dir,
        };
        fake.listen();
        fake
    }

    /// (Re)binds the socket, as a spacenavd start does.
    pub fn listen(&self) {
        std::fs::remove_file(&self.path).ok();
        let listener = UnixListener::bind(&self.path).unwrap();
        let shared = self.shared.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let shared = shared.clone();
                shared
                    .lock()
                    .unwrap()
                    .clients
                    .push(stream.try_clone().unwrap());
                thread::spawn(move || serve(stream, shared));
            }
        });
    }

    /// Stops like spacenavd: clients get EOF and the socket file goes away.
    pub fn stop(&self) {
        for c in self.shared.lock().unwrap().clients.drain(..) {
            c.shutdown(std::net::Shutdown::Both).ok();
        }
        std::fs::remove_file(&self.path).ok();
    }

    /// Sends an event to every connected client now.
    pub fn push_event(&self, words: [i32; 8]) {
        let mut s = self.shared.lock().unwrap();
        for c in &mut s.clients {
            c.write_all(&bytes(&words)).ok();
        }
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut Shared) -> R) -> R {
        f(&mut self.shared.lock().unwrap())
    }

    /// Request ids received so far, in order, tag stripped.
    pub fn requests(&self) -> Vec<i32> {
        self.with(|s| s.frames.iter().map(|f| words(f)[0] & 0xffff).collect())
    }

    /// Waits until `pred` holds, for at most 2 s.
    pub fn wait_for(&self, pred: impl Fn(&Shared) -> bool) {
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            if pred(&self.shared.lock().unwrap()) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("fake spacenavd: condition not met within 2 s");
    }

    pub fn socket(&self) -> &Path {
        &self.path
    }
}

fn bytes(words: &[i32; 8]) -> Frame {
    let mut out = [0u8; 32];
    for (i, w) in words.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

fn f(v: f32) -> i32 {
    v.to_bits() as i32
}

fn string_reply(id: i32, text: &str) -> Vec<[i32; 8]> {
    let data = text.as_bytes();
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let chunk = &data[offset..data.len().min(offset + 24)];
        let mut payload = [0u8; 24];
        payload[..chunk.len()].copy_from_slice(chunk);
        let mut w = [0i32; 8];
        w[0] = TAG | id;
        for i in 0..6 {
            w[i + 1] = i32::from_le_bytes(payload[i * 4..i * 4 + 4].try_into().unwrap());
        }
        let remaining = (data.len() - offset) as i32;
        w[7] = remaining | if offset > 0 { 0x1_0000 } else { 0 };
        out.push(w);
        offset += 24;
        if offset >= data.len() {
            return out;
        }
    }
}

fn serve(mut stream: UnixStream, shared: Arc<Mutex<Shared>>) {
    let mut hs = [0u8; 4];
    if stream.read_exact(&mut hs).is_err() {
        return;
    }
    shared.lock().unwrap().handshake.push(hs);
    let offer = i32::from_le_bytes(hs);
    let version = (offer & 0xff).min(1);
    if stream
        .write_all(&((offer & !0xff) | version).to_le_bytes())
        .is_err()
    {
        return;
    }
    loop {
        let mut frame = [0u8; 32];
        if stream.read_exact(&mut frame).is_err() {
            return;
        }
        let w = words(&frame);
        let id = w[0] & 0xffff;
        let mut s = shared.lock().unwrap();
        s.frames.push(frame);
        let mut out: Vec<[i32; 8]> = Vec::new();
        let before: Vec<_> = s
            .config
            .events_before
            .iter()
            .filter(|(i, _)| *i == id)
            .map(|(_, e)| *e)
            .collect();
        s.config.events_before.retain(|(i, _)| *i != id);
        out.extend(before);
        let mut reply = w;
        reply[7] = 0;
        if id == SET_NAME {
            let n = (w[7] & 0xffff) as usize;
            let payload: Vec<u8> = w[1..7].iter().flat_map(|x| x.to_le_bytes()).collect();
            s.name.extend_from_slice(&payload[..n.min(24)]);
            continue; // no reply, like spacenavd
        }
        if id == SET_EVMASK {
            s.evmask = Some(w[1]);
        }
        let c = &mut s.config;
        match id {
            SET_EVMASK => out.push(reply),
            DEV_NAME | DEV_PATH => match &c.device {
                Some(name) => {
                    let text = if id == DEV_NAME {
                        name.clone()
                    } else {
                        "/dev/input/event7".into()
                    };
                    out.extend(string_reply(id, &text));
                }
                None => {
                    reply[7] = -1;
                    out.push(reply);
                }
            },
            DEV_NAXES | DEV_NBUTTONS | DEV_USBID | DEV_TYPE => {
                if c.device.is_none() {
                    reply[7] = -1;
                } else {
                    reply[1] = match id {
                        DEV_NAXES => 6,
                        DEV_NBUTTONS => 2,
                        DEV_USBID => 0x046d,
                        _ => 0x206,
                    };
                    if id == DEV_USBID {
                        reply[2] = 0xc626;
                    }
                }
                out.push(reply);
            }
            GCFG_SENS => {
                reply[1] = f(c.overall);
                out.push(reply);
            }
            SCFG_SENS => {
                c.overall = f32::from_bits(w[1] as u32);
                out.push(reply);
            }
            GCFG_SENS_AXIS => {
                for i in 0..6 {
                    reply[i + 1] = f(c.axes[i]);
                }
                out.push(reply);
            }
            SCFG_SENS_AXIS => {
                for i in 0..6 {
                    c.axes[i] = f32::from_bits(w[i + 1] as u32);
                }
                out.push(reply);
            }
            GCFG_SWAPYZ => {
                reply[1] = c.swap_yz as i32;
                out.push(reply);
            }
            CFG_SAVE => {
                reply[7] = if c.refuse_save { -1 } else { 0 };
                out.push(reply);
            }
            CFG_RESTORE => out.push(reply),
            _ => {
                reply[7] = -1;
                out.push(reply);
            }
        }
        drop(s);
        for w in out {
            if stream.write_all(&bytes(&w)).is_err() {
                return;
            }
        }
    }
}
