//! The stdin reader thread (spec §4.1): one command per line, bounded at
//! 64 KiB, parsed here and handed to the main loop over a channel.

use std::io::{BufRead, ErrorKind};
use std::sync::mpsc::Sender;
use std::thread;

use crate::protocol::{Command, MAX_LINE, parse_command};

/// What the reader hands the main loop.
pub enum Input {
    Command(Command),
    /// A line that isn't a valid command; answered with an `error`.
    Bad(String),
    /// stdin is closed: the shell is gone. Flush and exit.
    Eof,
}

pub fn spawn(tx: Sender<Input>) {
    thread::spawn(move || {
        let stdin = std::io::stdin();
        read(stdin.lock(), |input| tx.send(input).is_ok());
    });
}

/// Reads lines until EOF (or `deliver` returns false), never holding more
/// than `MAX_LINE` bytes of one line in memory.
pub fn read<R: BufRead>(mut reader: R, mut deliver: impl FnMut(Input) -> bool) {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        if chunk.is_empty() {
            break;
        }
        let (part, newline) = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => (&chunk[..i], Some(i + 1)),
            None => (chunk, None),
        };
        if !too_long {
            if line.len() + part.len() > MAX_LINE {
                too_long = true;
                line.clear();
            } else {
                line.extend_from_slice(part);
            }
        }
        let used = newline.unwrap_or(chunk.len());
        reader.consume(used);
        if newline.is_some() {
            let input = if too_long {
                Input::Bad(format!("command line longer than {MAX_LINE} bytes"))
            } else {
                parse(&line)
            };
            line.clear();
            too_long = false;
            if !deliver(input) {
                return;
            }
        }
    }
    deliver(Input::Eof);
}

fn parse(line: &[u8]) -> Input {
    let Ok(text) = std::str::from_utf8(line) else {
        return Input::Bad("command line is not UTF-8".into());
    };
    let text = text.trim_end_matches('\r');
    match parse_command(text) {
        Ok(cmd) => Input::Command(cmd),
        Err(msg) => Input::Bad(msg),
    }
}
