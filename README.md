# SpaceMouse for Omarchy

An Omarchy bar applet for tuning your 3D mouse live:

- **Overall speed** and six **motion speeds** (twist, tilt forward/back, tilt
  left/right, pan left/right, pan up/down, zoom). These are spacenavd's global
  settings, so they apply to every app.
- **Onshape calibration**, when [spnav-onshape-bridge](https://github.com/Pace17881/spnav-onshape-bridge)
  is installed.

Changes apply as you drag and are saved to `/etc/spnavrc` a second after you
let go ("Saved" shows briefly in the panel header).

It has two parts:

- `plugin/`: the Omarchy plugin (QML): a bar icon, a panel, and a service
  that runs the helper.
- `helper/`: `omarchy-3dmouse`, a small Rust program that speaks spacenavd's
  binary protocol and the bridge's HTTPS endpoint, and talks to the plugin in
  JSON lines over stdin/stdout.

## Requirements

Full, step-by-step setup instructions, for people and AI agents alike, are in
[docs/SETUP.md](docs/SETUP.md).

- Omarchy with its shell (Quickshell).
- [spacenavd](https://github.com/FreeSpacenav/spacenavd), installed and
  running. The panel offers to install or start it, in a visible terminal.
- Optional: spnav-onshape-bridge, for the Onshape calibration slider. The
  applet never installs or configures it; if it's missing, the panel offers a
  prompt you can give an AI agent to set it up.
- Docker, to build the helper (no Rust toolchain needed on the host).

## Install (developer install, v1)

```bash
scripts/install-dev.sh
```

This builds the helper in a container (`scripts/build.sh`), copies `plugin/`
to `~/.config/omarchy/plugins/alex.spacemouse/` with the helper in its `bin/`,
validates it, puts the icon in the bar's right section (`omarchy bar put`
leaves a widget you've moved alone) and restarts the shell.

## Removal

```bash
scripts/uninstall-dev.sh        # = omarchy plugin remove alex.spacemouse --yes
```

That removes the bar entry and the plugin folder. Your speeds stay in
`/etc/spnavrc`; spacenavd and the Onshape bridge are untouched.

## The helper CLI

The helper also works on its own, for debugging and scripts:

```bash
omarchy-3dmouse get                    # print the current state as JSON
omarchy-3dmouse set panLR 0.8          # apply and save one value
omarchy-3dmouse set onshape 0.3        # Onshape calibration
omarchy-3dmouse reset                  # the seven speeds back to 1.0, saved
omarchy-3dmouse --version
```

Motions: `overall twist tiltFB tiltLR panLR panUD zoom onshape`. Exit codes:
0 ok, 1 usage error, 2 spacenavd unavailable, 3 bridge unavailable.

## How it behaves

- A drag costs about 10 spacenavd requests a second (writes are coalesced for
  100 ms), and a save happens 1 s after release. spacenavd logs every
  request to `/var/log/spnavd.log`.
- While the panel is closed the helper sends spacenavd nothing (except when
  the device's own buttons or a hotplug announce a change). While it's open,
  the helper polls every 2 s so edits made elsewhere show up.
- Reset uses ordinary set requests and a save, never spacenavd's `CFG_RESET`,
  so dead zones, button maps and other settings in `/etc/spnavrc` are kept.
- Saves work around two spacenavd bugs: a per-axis speed of exactly 1.0 is
  sent as 1.0001, and every save is followed by a reload (`CFG_RESTORE`).
- The Onshape calibration uses the bridge's own `/spnav/sensitivity`
  endpoint, which is **unofficial**: it exists for the bridge's in-page
  overlay. The helper trusts only the bridge's own CA, verifies its IP, and
  sends `Origin: https://cad.onshape.com` as the overlay does.

## Development

```bash
scripts/test.sh                 # cargo test, in the same container
scripts/build.sh                # release build -> helper/target/release/
```

- The Rust image is pinned in `scripts/build.sh` (`rust:1.99.1-slim`); that
  version is the MSRV. `Cargo.lock` is committed; builds use `--locked`.
- Test seams: `protocol` (JSON lines), `mapping` (motion ⇄ axis slot),
  `engine` (all timing, with fakes and a manual clock), `daemon` (against a
  fake spacenavd on a temporary socket), `bridge` (against a fake HTTPS
  bridge with a test CA) and `serve` (the binary end to end).
- **Run `omarchy restart shell` after every QML change.** After a failed QML
  compile, or when a working widget changes, Omarchy's hot reload and
  `rescanPlugins` keep serving the old version.
- The helper writes diagnostics to stderr; the service forwards them to the
  shell log, prefixed `spacemouse helper:`.
- No symlinks inside `plugin/`: Omarchy refuses plugin folders that contain
  them. `plugin/bin/` is filled at install time and is gitignored.
- The manual test checklist is in `docs/manual-test-checklist.md`.

## Licence

GPL-3.0-or-later. See `LICENSE`.
