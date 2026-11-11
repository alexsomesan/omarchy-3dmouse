//! Seam 1: the JSON-lines protocol between the helper and the plugin service
//! (spec §3). Lines in, commands out; messages in, lines out.

use omarchy_3dmouse::protocol::{Command, Motion, parse_command};

#[test]
fn parses_every_command_in_the_spec() {
    assert_eq!(parse_command(r#"{"op":"get"}"#), Ok(Command::Get));
    assert_eq!(
        parse_command(r#"{"op":"set","motion":"twist","value":3.0}"#),
        Ok(Command::Set {
            motion: Motion::Twist,
            value: 3.0
        })
    );
    assert_eq!(parse_command(r#"{"op":"commit"}"#), Ok(Command::Commit));
    assert_eq!(parse_command(r#"{"op":"reset"}"#), Ok(Command::Reset));
    assert_eq!(
        parse_command(r#"{"op":"watch","on":true}"#),
        Ok(Command::Watch { on: true })
    );
    assert_eq!(
        parse_command(r#"{"op":"watch","on":false}"#),
        Ok(Command::Watch { on: false })
    );
    assert_eq!(
        parse_command(r#"{"op":"ping","id":17}"#),
        Ok(Command::Ping { id: 17 })
    );
}

#[test]
fn every_motion_name_in_the_vocabulary_is_accepted() {
    let names = [
        ("overall", Motion::Overall),
        ("twist", Motion::Twist),
        ("tiltFB", Motion::TiltFB),
        ("tiltLR", Motion::TiltLR),
        ("panLR", Motion::PanLR),
        ("panUD", Motion::PanUD),
        ("zoom", Motion::Zoom),
        ("onshape", Motion::Onshape),
    ];
    for (name, motion) in names {
        let line = format!(r#"{{"op":"set","motion":"{name}","value":1.5}}"#);
        assert_eq!(
            parse_command(&line),
            Ok(Command::Set { motion, value: 1.5 }),
            "{name}"
        );
    }
}

#[test]
fn rejects_bad_input_with_a_short_message() {
    let bad = [
        r#"{"op":"fly"}"#,                                 // unknown op
        r#"{"op":"set","motion":"roll","value":1}"#,       // unknown motion
        r#"{"op":"set","motion":"twist","value":"fast"}"#, // non-number
        r#"{"op":"set","motion":"twist","value":1e999}"#,  // non-finite
        r#"{"op":"set","motion":"twist"}"#,                // missing value
        r#"{"op":"watch"}"#,                               // missing flag
        r#"[1,2]"#,                                        // not an object
        r#""get""#,                                        // not an object
        r#"{"op":"get""#,                                  // not JSON
        "",                                                // empty
    ];
    for line in bad {
        let err = parse_command(line).expect_err(line);
        assert!(!err.is_empty() && err.len() <= 200, "{line}: {err}");
    }
}

#[test]
fn rejects_lines_longer_than_64_kib() {
    let pad = "x".repeat(64 * 1024);
    let line = format!(r#"{{"op":"get","pad":"{pad}"}}"#);
    assert!(parse_command(&line).is_err());
}

// ---- messages (spec §3.4) ----

use omarchy_3dmouse::protocol::{
    BridgeStatus, DaemonStatus, Message, Onshape, State, Values, clamp,
};
use serde_json::{Value, json};

fn as_json(msg: &Message) -> Value {
    let line = msg.to_line();
    assert!(!line.contains('\n'), "one message per line: {line}");
    serde_json::from_str(&line).unwrap()
}

#[test]
fn hello_announces_protocol_1_and_the_ranges() {
    assert_eq!(
        as_json(&Message::hello()),
        json!({"type":"hello","protocol":1,"version":"0.1.0",
               "ranges":{"overall":[0.1,3.0],"motion":[0.1,4.0],"onshape":[0.05,3.0]}})
    );
}

fn spec_state() -> State {
    State {
        daemon: DaemonStatus::Ok,
        device: Some("3Dconnexion SpaceNavigator".into()),
        swap_yz: false,
        values: Some(Values {
            overall: 0.1,
            twist: 3.0,
            tilt_fb: 1.33,
            tilt_lr: 1.33,
            pan_lr: 0.45,
            pan_ud: 0.45,
            zoom: 1.0,
        }),
        onshape: Onshape {
            bridge: BridgeStatus::Ok,
            value: Some(0.1),
        },
    }
}

#[test]
fn state_is_the_full_snapshot_from_the_spec() {
    assert_eq!(
        as_json(&Message::State(spec_state())),
        json!({"type":"state","daemon":"ok","device":"3Dconnexion SpaceNavigator","swapYZ":false,
               "values":{"overall":0.1,"twist":3.0,"tiltFB":1.33,"tiltLR":1.33,
                         "panLR":0.45,"panUD":0.45,"zoom":1.0},
               "onshape":{"bridge":"ok","value":0.1}})
    );
}

#[test]
fn absent_parts_of_the_state_are_null() {
    let state = State {
        daemon: DaemonStatus::NotInstalled,
        device: None,
        swap_yz: false,
        values: None,
        onshape: Onshape {
            bridge: BridgeStatus::CertError,
            value: None,
        },
    };
    let v = as_json(&Message::State(state));
    assert_eq!(v["daemon"], "notInstalled");
    assert_eq!(v["device"], Value::Null);
    assert_eq!(v["values"], Value::Null);
    assert_eq!(v["onshape"], json!({"bridge":"certError","value":null}));
    for (status, name) in [
        (DaemonStatus::NoDevice, "noDevice"),
        (DaemonStatus::NotRunning, "notRunning"),
    ] {
        let mut s = spec_state();
        s.daemon = status;
        assert_eq!(as_json(&Message::State(s))["daemon"], name);
    }
    for (status, name) in [
        (BridgeStatus::Stopped, "stopped"),
        (BridgeStatus::Absent, "absent"),
    ] {
        let mut s = spec_state();
        s.onshape.bridge = status;
        assert_eq!(as_json(&Message::State(s))["onshape"]["bridge"], name);
    }
}

#[test]
fn small_messages_match_the_spec() {
    assert_eq!(as_json(&Message::Saved), json!({"type":"saved"}));
    assert_eq!(
        as_json(&Message::Pong { id: 17 }),
        json!({"type":"pong","id":17})
    );
    assert_eq!(
        as_json(&Message::error("spacenavd refused the save")),
        json!({"type":"error","message":"spacenavd refused the save"})
    );
}

#[test]
fn error_messages_are_cut_to_200_bytes() {
    let v = as_json(&Message::error(&"é".repeat(300)));
    assert!(v["message"].as_str().unwrap().len() <= 200);
}

#[test]
fn every_message_round_trips_through_json() {
    let all = [
        Message::hello(),
        Message::State(spec_state()),
        Message::Saved,
        Message::error("boom"),
        Message::Pong { id: 3 },
    ];
    for msg in all {
        let back: Message = serde_json::from_str(&msg.to_line()).unwrap();
        assert_eq!(back, msg);
    }
}

#[test]
fn values_are_clamped_to_the_spec_ranges() {
    assert_eq!(clamp(Motion::Overall, 0.0), 0.1);
    assert_eq!(clamp(Motion::Overall, 9.0), 3.0);
    assert_eq!(clamp(Motion::Overall, 1.7), 1.7);
    for m in Motion::AXES {
        assert_eq!(clamp(m, -5.0), 0.1, "{m:?}");
        assert_eq!(clamp(m, 4.5), 4.0, "{m:?}");
        assert_eq!(clamp(m, 2.5), 2.5, "{m:?}");
    }
    assert_eq!(clamp(Motion::Onshape, 0.01), 0.05);
    assert_eq!(clamp(Motion::Onshape, 10.0), 3.0);
}
