//! Seam 2: motion name ⇄ spacenavd slot (spec §3.1).

use omarchy_3dmouse::mapping::{slot, values};
use omarchy_3dmouse::protocol::{Motion, Values};

// TX TY TZ RX RY RZ = 0..5
#[test]
fn slots_with_swap_yz_off() {
    assert_eq!(slot(Motion::Twist, false), Some(4));
    assert_eq!(slot(Motion::TiltFB, false), Some(3));
    assert_eq!(slot(Motion::TiltLR, false), Some(5));
    assert_eq!(slot(Motion::PanLR, false), Some(0));
    assert_eq!(slot(Motion::PanUD, false), Some(1));
    assert_eq!(slot(Motion::Zoom, false), Some(2));
}

#[test]
fn slots_with_swap_yz_on() {
    assert_eq!(slot(Motion::Twist, true), Some(5));
    assert_eq!(slot(Motion::TiltFB, true), Some(3));
    assert_eq!(slot(Motion::TiltLR, true), Some(4));
    assert_eq!(slot(Motion::PanLR, true), Some(0));
    assert_eq!(slot(Motion::PanUD, true), Some(2));
    assert_eq!(slot(Motion::Zoom, true), Some(1));
}

#[test]
fn overall_and_onshape_have_no_axis_slot() {
    for swap in [false, true] {
        assert_eq!(slot(Motion::Overall, swap), None);
        assert_eq!(slot(Motion::Onshape, swap), None);
    }
}

#[test]
fn values_name_this_machines_tuning() {
    // /etc/spnavrc on the dev machine: pan 0.45, zoom 1, tilt 1.33, twist 3.
    let axes = [0.45, 0.45, 1.0, 1.33, 3.0, 1.33];
    assert_eq!(
        values(1.0, axes, false),
        Values {
            overall: 1.0,
            twist: 3.0,
            tilt_fb: 1.33,
            tilt_lr: 1.33,
            pan_lr: 0.45,
            pan_ud: 0.45,
            zoom: 1.0
        }
    );
    // Same slots read with swap-yz on: TY/TZ and RY/RZ change meaning.
    let v = values(1.0, [0.1, 0.2, 0.3, 0.4, 0.5, 0.6], true);
    assert_eq!((v.pan_lr, v.zoom, v.pan_ud), (0.1, 0.2, 0.3));
    assert_eq!((v.tilt_fb, v.tilt_lr, v.twist), (0.4, 0.5, 0.6));
}
