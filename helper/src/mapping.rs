//! Motion name ⇄ spacenavd per-axis slot (spec §3.1). The only place that
//! knows axis numbers. spacenavd applies per-axis speed after its own Y/Z
//! swap, so with `swap-yz` on, TY/TZ and RY/RZ trade meanings.

use crate::protocol::{Motion, Values};

/// The `SCFG/GCFG_SENS_AXIS` index (TX TY TZ RX RY RZ) that scales a motion,
/// or `None` for controls that aren't a spacenavd axis.
pub fn slot(motion: Motion, swap_yz: bool) -> Option<usize> {
    let unswapped = match motion {
        Motion::PanLR => 0,
        Motion::PanUD => 1,
        Motion::Zoom => 2,
        Motion::TiltFB => 3,
        Motion::Twist => 4,
        Motion::TiltLR => 5,
        Motion::Overall | Motion::Onshape => return None,
    };
    Some(if swap_yz {
        [0, 2, 1, 3, 5, 4][unswapped]
    } else {
        unswapped
    })
}

/// Names spacenavd's global and per-axis speeds by motion.
pub fn values(overall: f32, axes: [f32; 6], swap_yz: bool) -> Values {
    let at = |m| axes[slot(m, swap_yz).expect("axis motion")];
    Values {
        overall,
        twist: at(Motion::Twist),
        tilt_fb: at(Motion::TiltFB),
        tilt_lr: at(Motion::TiltLR),
        pan_lr: at(Motion::PanLR),
        pan_ud: at(Motion::PanUD),
        zoom: at(Motion::Zoom),
    }
}
