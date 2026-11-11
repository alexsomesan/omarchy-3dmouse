//! Seam 6: the binary end to end (spec §4.1, §4.7), against the fake
//! spacenavd. The bridge is absent here: HOME points at an empty temp dir.

mod fake_spacenavd;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use fake_spacenavd::{CFG_RESTORE, CFG_SAVE, FakeSpacenavd, SCFG_SENS_AXIS, TempDir};
use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_omarchy-3dmouse");

fn command(fake_socket: &std::path::Path, home: &TempDir) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.env("SPNAV_SOCKET", fake_socket)
        .env("HOME", &home.0)
        .env_remove("XDG_STATE_HOME")
        .env_remove("XDG_DATA_HOME");
    cmd
}

struct Served {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Value>,
}

impl Served {
    fn start(fake: &FakeSpacenavd, home: &TempDir) -> Served {
        let mut child = command(fake.socket(), home)
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout: ChildStdout = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { return };
                tx.send(serde_json::from_str(&line).expect("stdout is only JSON lines"))
                    .ok();
            }
        });
        Served {
            child,
            stdin,
            lines,
        }
    }

    fn send(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    }

    fn next(&self) -> Value {
        self.lines
            .recv_timeout(Duration::from_secs(5))
            .expect("a message within 5 s")
    }

    /// The next message of a given type, skipping others.
    fn next_of(&self, kind: &str) -> Value {
        loop {
            let v = self.next();
            if v["type"] == kind {
                return v;
            }
        }
    }

    fn exits_within(&mut self, limit: Duration) -> std::process::ExitStatus {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.child.kill().ok();
        panic!("helper still running after {limit:?}");
    }
}

#[test]
fn hello_comes_first_then_state() {
    let fake = FakeSpacenavd::start();
    let home = TempDir::new("home");
    let s = Served::start(&fake, &home);
    let hello = s.next();
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["protocol"], 1);
    let state = s.next();
    assert_eq!(state["type"], "state");
    assert_eq!(state["daemon"], "ok");
    assert_eq!(state["values"]["twist"], 3.0);
    assert_eq!(state["onshape"]["bridge"], "absent");
}

#[test]
fn stdin_eof_flushes_saves_and_exits() {
    let fake = FakeSpacenavd::start();
    let home = TempDir::new("home");
    let mut s = Served::start(&fake, &home);
    s.next_of("state");
    s.send(r#"{"op":"set","motion":"twist","value":2.5}"#);
    s.send(r#"{"op":"commit"}"#);
    s.stdin = None; // EOF
    assert!(s.exits_within(Duration::from_secs(2)).success());
    let reqs = fake.requests();
    let write = reqs
        .iter()
        .rposition(|r| *r == SCFG_SENS_AXIS)
        .expect("flushed");
    let save = reqs.iter().position(|r| *r == CFG_SAVE).expect("saved");
    assert!(write < save && reqs[save + 1] == CFG_RESTORE, "{reqs:x?}");
    assert_eq!(fake.with(|s| s.config.axes[4]), 2.5);
}

#[test]
fn sigterm_flushes_and_exits_promptly() {
    let fake = FakeSpacenavd::start();
    let home = TempDir::new("home");
    let mut s = Served::start(&fake, &home);
    s.next_of("state");
    s.send(r#"{"op":"set","motion":"zoom","value":2.0}"#);
    s.send(r#"{"op":"ping","id":1}"#);
    s.next_of("pong"); // the set has been read
    let pid = s.child.id();
    Command::new("sh")
        .args(["-c", &format!("kill -TERM {pid}")])
        .status()
        .unwrap();
    assert!(s.exits_within(Duration::from_secs(2)).success());
    assert_eq!(fake.with(|s| s.config.axes[2]), 2.0);
}

#[test]
fn bad_input_gets_an_error_and_the_helper_carries_on() {
    let fake = FakeSpacenavd::start();
    let home = TempDir::new("home");
    let mut s = Served::start(&fake, &home);
    s.next_of("state");
    s.send(&format!(r#"{{"op":"get","pad":"{}"}}"#, "x".repeat(70_000)));
    assert_eq!(s.next()["type"], "error");
    s.send("[1,2,3]");
    assert_eq!(s.next()["type"], "error");
    s.send(r#"{"op":"fly"}"#);
    let err = s.next();
    assert_eq!(err["type"], "error");
    assert!(err["message"].as_str().unwrap().len() <= 200);
    s.send(r#"{"op":"ping","id":42}"#);
    assert_eq!(s.next(), serde_json::json!({"type":"pong","id":42}));
}

// ---- one-shot CLI (spec §4.7) ----

fn run(fake_socket: &std::path::Path, args: &[&str]) -> (i32, String) {
    let home = TempDir::new("home");
    let out = command(fake_socket, &home).args(args).output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
    )
}

#[test]
fn cli_get_prints_one_state() {
    let fake = FakeSpacenavd::start();
    let (code, out) = run(fake.socket(), &["get"]);
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(v["type"], "state");
    assert_eq!(out.trim().lines().count(), 1);
}

#[test]
fn cli_set_applies_and_saves() {
    let fake = FakeSpacenavd::start();
    let (code, out) = run(fake.socket(), &["set", "panLR", "0.8"]);
    assert_eq!(code, 0, "{out}");
    let v: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(v["values"]["panLR"], 0.8);
    assert!(fake.requests().contains(&CFG_SAVE));
}

#[test]
fn cli_reset_saves_without_cfg_reset() {
    let fake = FakeSpacenavd::start();
    let (code, _) = run(fake.socket(), &["reset"]);
    assert_eq!(code, 0);
    let reqs = fake.requests();
    assert!(
        reqs.contains(&CFG_SAVE) && !reqs.contains(&0x4000),
        "{reqs:x?}"
    );
}

#[test]
fn cli_exit_codes() {
    let fake = FakeSpacenavd::start();
    assert_eq!(run(fake.socket(), &[]).0, 1, "no command");
    assert_eq!(
        run(fake.socket(), &["set", "roll", "1"]).0,
        1,
        "unknown motion"
    );
    assert_eq!(
        run(fake.socket(), &["set", "twist", "fast"]).0,
        1,
        "not a number"
    );
    assert_eq!(
        run(fake.socket(), &["set", "onshape", "0.5"]).0,
        3,
        "bridge absent"
    );
    let (code, out) = run(fake.socket(), &["--version"]);
    assert_eq!((code, out.trim()), (0, "omarchy-3dmouse 0.1.0"));
    fake.stop();
    assert_eq!(run(fake.socket(), &["get"]).0, 2, "spacenavd unavailable");
    assert_eq!(run(fake.socket(), &["set", "twist", "2"]).0, 2);
}
