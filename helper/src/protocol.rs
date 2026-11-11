//! The JSON-lines protocol between the helper and the plugin service
//! (spec §3): commands on stdin, messages on stdout, one object per line.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Longest command line accepted, in bytes (spec §3.3).
pub const MAX_LINE: usize = 64 * 1024;

/// Longest `error` message sent, in bytes (spec §3.4).
const MAX_ERROR: usize = 200;

/// A control on the panel, by its protocol name (spec §3.1). The plugin never
/// sees spacenavd axis numbers; only `mapping` knows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Motion {
    Overall,
    Twist,
    TiltFB,
    TiltLR,
    PanLR,
    PanUD,
    Zoom,
    Onshape,
}

impl Motion {
    /// The six per-axis motions, in panel order.
    pub const AXES: [Motion; 6] = [
        Motion::Twist,
        Motion::TiltFB,
        Motion::TiltLR,
        Motion::PanLR,
        Motion::PanUD,
        Motion::Zoom,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Motion::Overall => "overall",
            Motion::Twist => "twist",
            Motion::TiltFB => "tiltFB",
            Motion::TiltLR => "tiltLR",
            Motion::PanLR => "panLR",
            Motion::PanUD => "panUD",
            Motion::Zoom => "zoom",
            Motion::Onshape => "onshape",
        }
    }

    pub fn from_name(name: &str) -> Option<Motion> {
        [Motion::Overall, Motion::Onshape]
            .into_iter()
            .chain(Motion::AXES)
            .find(|m| m.name() == name)
    }
}

/// A command from the service (spec §3.3).
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Get,
    Set { motion: Motion, value: f64 },
    Commit,
    Reset,
    Watch { on: bool },
    Ping { id: u64 },
}

/// Parses one command line. The error is a short message for an `error`
/// reply; bad input never ends the helper.
pub fn parse_command(line: &str) -> Result<Command, String> {
    if line.len() > MAX_LINE {
        return Err(format!("command line longer than {MAX_LINE} bytes"));
    }
    let value: Value = serde_json::from_str(line).map_err(|e| short(format!("bad JSON: {e}")))?;
    let Value::Object(obj) = value else {
        return Err("command is not a JSON object".into());
    };
    let op = obj
        .get("op")
        .and_then(Value::as_str)
        .ok_or("command has no \"op\" string")?;
    match op {
        "get" => Ok(Command::Get),
        "commit" => Ok(Command::Commit),
        "reset" => Ok(Command::Reset),
        "set" => {
            let name = obj
                .get("motion")
                .and_then(Value::as_str)
                .ok_or("set: missing \"motion\" string")?;
            let motion = Motion::from_name(name)
                .ok_or_else(|| short(format!("set: unknown motion {name:?}")))?;
            let value = number(&obj, "value")?;
            Ok(Command::Set { motion, value })
        }
        "watch" => {
            let on = obj
                .get("on")
                .and_then(Value::as_bool)
                .ok_or("watch: missing \"on\" boolean")?;
            Ok(Command::Watch { on })
        }
        "ping" => {
            let id = obj
                .get("id")
                .and_then(Value::as_u64)
                .ok_or("ping: missing integer \"id\"")?;
            Ok(Command::Ping { id })
        }
        other => Err(short(format!("unknown op {other:?}"))),
    }
}

fn number(obj: &Map<String, Value>, key: &str) -> Result<f64, String> {
    match obj.get(key).and_then(Value::as_f64) {
        Some(v) if v.is_finite() => Ok(v),
        Some(_) => Err(format!("{key} is not finite")),
        None => Err(format!("missing number {key:?}")),
    }
}

/// Cuts a message to the protocol's limit, on a character boundary.
pub fn short(mut msg: String) -> String {
    if msg.len() > MAX_ERROR {
        let mut end = MAX_ERROR;
        while !msg.is_char_boundary(end) {
            end -= 1;
        }
        msg.truncate(end);
    }
    msg
}

/// The protocol version in `hello`; the service refuses any other.
pub const PROTOCOL: u32 = 1;

/// Inclusive ranges (spec §3.2). The helper owns them and clamps to them.
pub const OVERALL_RANGE: [f64; 2] = [0.1, 3.0];
pub const MOTION_RANGE: [f64; 2] = [0.1, 4.0];
pub const ONSHAPE_RANGE: [f64; 2] = [0.05, 3.0];

/// The range a control's values are clamped to.
pub fn range(motion: Motion) -> [f64; 2] {
    match motion {
        Motion::Overall => OVERALL_RANGE,
        Motion::Onshape => ONSHAPE_RANGE,
        _ => MOTION_RANGE,
    }
}

/// Clamps a finite value into its control's range (spec §3.2: silently).
pub fn clamp(motion: Motion, value: f64) -> f64 {
    let [lo, hi] = range(motion);
    value.clamp(lo, hi)
}

/// A message to the service (spec §3.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Message {
    Hello {
        protocol: u32,
        version: String,
        ranges: Ranges,
    },
    State(State),
    Saved,
    Error {
        message: String,
    },
    Pong {
        id: u64,
    },
}

impl Message {
    pub fn hello() -> Message {
        Message::Hello {
            protocol: PROTOCOL,
            version: env!("CARGO_PKG_VERSION").to_string(),
            ranges: Ranges {
                overall: OVERALL_RANGE,
                motion: MOTION_RANGE,
                onshape: ONSHAPE_RANGE,
            },
        }
    }

    pub fn error(message: &str) -> Message {
        Message::Error {
            message: short(message.to_string()),
        }
    }

    /// The message as one JSON line, without the newline.
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).expect("messages always serialise")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ranges {
    pub overall: [f64; 2],
    pub motion: [f64; 2],
    pub onshape: [f64; 2],
}

/// A full snapshot, never a delta.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub daemon: DaemonStatus,
    pub device: Option<String>,
    #[serde(rename = "swapYZ")]
    pub swap_yz: bool,
    pub values: Option<Values>,
    pub onshape: Onshape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DaemonStatus {
    Ok,
    NoDevice,
    NotRunning,
    NotInstalled,
}

/// spacenavd's speeds by motion name, as read back (f32, like the wire).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Values {
    pub overall: f32,
    pub twist: f32,
    #[serde(rename = "tiltFB")]
    pub tilt_fb: f32,
    #[serde(rename = "tiltLR")]
    pub tilt_lr: f32,
    #[serde(rename = "panLR")]
    pub pan_lr: f32,
    #[serde(rename = "panUD")]
    pub pan_ud: f32,
    pub zoom: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Onshape {
    pub bridge: BridgeStatus,
    pub value: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BridgeStatus {
    Ok,
    Stopped,
    Absent,
    CertError,
}
