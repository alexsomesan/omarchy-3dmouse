# Setting up SpaceMouse for Omarchy

This guide takes an Omarchy machine from nothing to a working SpaceMouse
applet: the 3D mouse daemon, the build tooling, the applet itself and,
optionally, Onshape support. A person can follow it step by step, and so can
an AI agent; the rules an agent must keep are in
[For AI agents](#for-ai-agents).

Every step has the same parts: **Why**, **Do**, **Configure**, **Check** and
**Undo**. Don't go on to the next step until **Check** passes.

## What you need

| # | Dependency | Required | What it's for | How the applet finds it |
|---|---|---|---|---|
| 1 | A 3D mouse supported by spacenavd | yes | the device | through spacenavd |
| 2 | **spacenavd** (AUR) | yes | owns the device; holds and saves the speeds | the socket `/run/spnav.sock` (or `$SPNAV_SOCKET`, or a `socket =` line in `/etc/spnavrc`); the binary `/usr/bin/spacenavd` or `spacenavd` on `PATH` |
| 3 | **Docker**, usable without sudo | yes, to build | builds the Rust helper in a container (no Rust toolchain on the host) | `scripts/build.sh` runs `docker run` |
| 4 | Omarchy with its shell | yes | runs the plugin | `omarchy plugin`, `omarchy bar`, `omarchy-shell` |
| 5 | **spnav-onshape-bridge** (built from source) | optional | Onshape in Chrome; the applet's Onshape calibration slider | the systemd user unit `spnav-onshape-bridge.service`, the CA `~/.local/state/spnav-onshape-bridge/ca.crt.pem` (or under `~/.local/share/`), and `https://127.51.68.120:8181` |

Only the device SpaceNavigator `046d:c626` has been tested. Other devices that
spacenavd supports should work.

## Step 1: Check the device

**Why.** Everything else is wasted if the kernel doesn't see the mouse.

**Do.** Plug it in, then:

```bash
lsusb | grep -i 3dconnexion
ls -l /dev/input/by-id/ | grep -i 3dconnexion
```

**Check.** `lsusb` lists the device, e.g.
`ID 046d:c626 Logitech, Inc. 3Dconnexion Space Navigator 3D Mouse`, and
there is an `...-event-if00` entry under `/dev/input/by-id/`.

You don't need a udev rule or any group membership: spacenavd runs as root
and opens the device itself.

## Step 2: Install and start spacenavd

**Why.** The applet changes speeds by talking to spacenavd over its socket.
Without spacenavd running, the icon is dimmed and the panel shows only the fix.

**Do.**

```bash
omarchy pkg aur add spacenavd
sudo systemctl enable --now spacenavd
```

(These are the same commands the panel's **Install spacenavd** and **Start
spacenavd** buttons run in a terminal.)

**Configure.**

- spacenavd is a **system** service (`/usr/lib/systemd/system/spacenavd.service`),
  not a user service. It must be **enabled** so it starts at boot, not just
  started.
- Its settings live in **`/etc/spnavrc`**, owned by root. You don't need to
  create or edit it: the applet asks spacenavd to write it, about 1 s after
  you release a slider. If you want a backup before the first save:
  `sudo cp /etc/spnavrc /etc/spnavrc.orig` (only if the file exists).
- Leave `grab = true` (the default) so no other program reads the device
  directly.
- The applet changes only the speed settings (`sensitivity`,
  `sensitivity-translation-x/y/z`, `sensitivity-rotation-x/y/z`). Dead zones,
  axis inversion, `swap-yz` and button maps are left alone, including by
  **Reset to defaults**. If you set `swap-yz = true`, the applet still puts
  each speed on the right slider.
- Leave the socket at its default (`/run/spnav.sock`). If you move it with a
  `socket =` line in `/etc/spnavrc`, the applet follows that line.

**Check.**

```bash
systemctl is-enabled spacenavd    # enabled
systemctl is-active spacenavd     # active
ls -l /run/spnav.sock             # srwxrwxrwx ... root root
```

Whether spacenavd sees the device is checked in step 4, once the helper is
built.

**Undo.** `sudo systemctl disable --now spacenavd`, then
`omarchy pkg drop spacenavd`. `/etc/spnavrc` stays; delete it by hand if you
want spacenavd's defaults back.

## Step 3: Make Docker usable without sudo

**Why.** `scripts/build.sh` builds the helper with
`docker run ... rust:1.99.1-slim` as your own user, so the build files belong
to you. That needs Docker running and your user in the `docker` group.

**Do.**

```bash
omarchy pkg add docker
sudo systemctl enable --now docker.socket
omarchy-setup-security-sudoless-docker
```

Then **log out and back in** (or reboot) so the new group membership takes
effect.

**Configure.** Read the warning `omarchy-setup-security-sudoless-docker`
prints before you accept. Being in the `docker` group is the same as having
passwordless root, which is why Omarchy doesn't do it by default.
You only need this to build. You can remove it again once the applet is
installed (see **Undo**) and add it back when you rebuild.

**Check.**

```bash
id -nG | tr ' ' '\n' | grep -x docker   # docker
docker run --rm hello-world             # no sudo, no permission error
```

**Undo.** `omarchy-remove-security-sudoless-docker`. To remove Docker
completely: `sudo systemctl disable --now docker.socket docker.service`, then
`omarchy pkg drop docker`.

## Step 4: Install the applet

**Why.** This builds the helper and installs the plugin with the helper in its
`bin/` folder.

**Do.**

```bash
git clone https://github.com/alexsomesan/omarchy-3dmouse.git
cd omarchy-3dmouse
scripts/install-dev.sh
```

The script:

1. builds the helper in the container (`scripts/build.sh`; the first run
   downloads the Rust image and crates, which takes a few minutes);
2. copies `plugin/` (a real copy, not a symlink, since Omarchy rejects plugin
   folders that contain symlinks) to
   `~/.config/omarchy/plugins/alex.spacemouse/`, with the helper at
   `bin/omarchy-3dmouse`;
3. runs `omarchy plugin validate` on it;
4. puts the icon in the bar's `right` section (`omarchy bar put` leaves the
   icon alone if you've already moved it);
5. restarts the shell.

**Configure.** Nothing. The helper reads no configuration file of its own.
The plugin runs it from its `bin/` folder, or uses `/usr/bin/omarchy-3dmouse`
if that folder has no helper.

**Check.**

```bash
~/.config/omarchy/plugins/alex.spacemouse/bin/omarchy-3dmouse get
pgrep -c omarchy-3dmouse                                            # 1
```

`get` prints one line of JSON and exits with 0. In it, `"daemon":"ok"` and
a `"device"` name mean spacenavd is running and sees the 3D mouse.
`"daemon":"noDevice"` means spacenavd runs but sees no device (go back to
step 1). `"onshape":{"bridge":"absent",...}` is expected until step 5.

The SpaceMouse icon is in the bar, not dimmed. Click it, drag **Twist**,
release: the panel header shows "Saved", and `/etc/spnavrc` has a new
`sensitivity-rotation-y` line.

**Undo.** `scripts/uninstall-dev.sh` (the same as
`omarchy plugin remove alex.spacemouse --yes`). Your speeds stay in
`/etc/spnavrc`.

## Step 5 (optional): Onshape support

Do this step only if you use Onshape. Without it, the applet works for every
other app, and the Onshape section of the panel says "Onshape support isn't
set up". That's expected.

Onshape in the browser expects 3Dconnexion's own web service on the local
machine. **spnav-onshape-bridge** stands in for it and feeds it from
spacenavd. It isn't in the Arch repos or the AUR, so you build its Arch
package from source.

### 5a: Build and install the bridge

**Do.** Read the project's `README.md` and `packaging/arch/PKGBUILD` before
you build. Then:

```bash
omarchy pkg add base-devel git libspnav openssl libx11
git clone https://github.com/Pace17881/spnav-onshape-bridge.git
cd spnav-onshape-bridge/packaging/arch
makepkg -si    # builds the latest release tag, runs its tests, installs with pacman
```

**Check.** `pacman -Q spnav-onshape-bridge` shows a version (0.2.0 or later),
and `systemctl --user cat spnav-onshape-bridge` shows the unit.

### 5b: Start it as a user service

**Do.**

```bash
systemctl --user enable --now spnav-onshape-bridge
```

**Configure.**

- This is a **user** service. Don't use `sudo` and don't run it as a
  system service: the applet looks for it with `systemctl --user` and reads its
  certificate from your home directory.
- On first start it creates a local certificate authority (CA) in
  `~/.local/state/spnav-onshape-bridge/` (`ca.crt.pem`, plus its keys).
  Keep it there. If you run the bridge by hand in a terminal instead, it uses
  `~/.local/share/spnav-onshape-bridge/`. The applet checks both, in that
  order.
- It listens on `127.51.68.120:8181`, a local-only address. Don't change
  `--host` or `--port`: Onshape and the applet expect exactly that address.
- Its own speed (the applet's **Onshape calibration**) is stored in
  `~/.local/state/spnav-onshape-bridge/sensitivity.conf`. Values range from
  0.01 to 10 and the default is 0.35. Set it from the applet, not by editing
  the file.

**Check.**

```bash
systemctl --user is-enabled spnav-onshape-bridge   # enabled
systemctl --user is-active spnav-onshape-bridge    # active
ls ~/.local/state/spnav-onshape-bridge/ca.crt.pem
```

### 5c: Make the browser trust the bridge

**Why.** Onshape connects to the bridge over HTTPS. The browser has to trust
the bridge's own CA, without anyone clicking through a certificate warning.

**Do.**

```bash
/usr/share/spnav-onshape-bridge/nss-trust-install.sh
```

**Configure.**

- The script needs `certutil` (package `nss`, installed on Omarchy).
- It imports the CA as a trusted CA (`C,,`) into Chrome/Chromium's database
  `~/.pki/nssdb` (creating it if needed) and into every Firefox profile.
- Run it **after** 5b. It fails if the CA doesn't exist yet. It is safe to
  run again.
- **Fully quit** the browser afterwards (all windows), then start it again.

**Check.**

```bash
spnav-onshape-bridge --doctor     # every line OK, ends "Everything checked out."
curl -sS --cacert ~/.local/state/spnav-onshape-bridge/ca.crt.pem \
  -H 'Origin: https://cad.onshape.com' \
  https://127.51.68.120:8181/spnav/sensitivity   # prints {"sensitivity": 0.35} or your value
```

### 5d: Check it in Onshape

**Do.** Open an Onshape document in Chrome. If Chrome asks to allow
**local network access**, click **Allow**. Move the 3D mouse.

Only if the model doesn't move: open `chrome://extensions`, turn on
**Developer mode**, click **Load unpacked** and choose
`/usr/share/spnav-onshape-bridge/browser-extension`. Then reload the Onshape
tab. (On Firefox, install
`/usr/share/spnav-onshape-bridge/browser-extension/onshape-3d-mouse-linux.user.js`
in a userscript manager such as Tampermonkey.)

**Check.** The model moves in Onshape. In the SpaceMouse panel the
**Onshape calibration** slider can be changed, and the change shows in
Onshape as you drag.

**Undo (all of step 5).**

```bash
systemctl --user disable --now spnav-onshape-bridge
certutil -D -n "spnav-onshape-bridge local CA" -d sql:$HOME/.pki/nssdb
sudo pacman -R spnav-onshape-bridge
rm -rf ~/.local/state/spnav-onshape-bridge ~/.local/share/spnav-onshape-bridge
```

Remove the unpacked extension from `chrome://extensions` if you loaded it.

## Troubleshooting: what the applet tells you

| The applet shows | Cause | Fix |
|---|---|---|
| Icon dimmed, "spacenavd isn't installed" | no `spacenavd` binary | step 2 (or the panel's **Install spacenavd** button) |
| Icon dimmed, "spacenavd isn't running" | installed, but no one is listening on the socket | `sudo systemctl enable --now spacenavd` (or the panel's **Start spacenavd** button) |
| "No 3D mouse connected" | spacenavd runs but sees no device | step 1; replug it. The sliders still work and apply when the device is back |
| "Onshape support isn't set up" | no `spnav-onshape-bridge` user unit | step 5, or ignore if you don't use Onshape |
| "Onshape bridge isn't running" | the unit exists but doesn't answer | `systemctl --user restart spnav-onshape-bridge`; `journalctl --user -u spnav-onshape-bridge` |
| "Onshape bridge certificate problem" | `ca.crt.pem` missing, unreadable or not the one the bridge uses | restart the bridge (it recreates the CA), then run step 5c again |
| "SpaceMouse helper keeps failing — see the shell log." | the helper crashed five times | look for lines starting `spacemouse helper:` in the shell log; rerun `scripts/install-dev.sh` |
| `scripts/build.sh`: `permission denied ... docker.sock` | you aren't in the `docker` group, or haven't logged in again since joining | step 3 |
| Changes made in QML don't show up | Omarchy keeps serving the old plugin | `omarchy restart shell` |

The helper works on its own too, which helps narrow things down:
`omarchy-3dmouse get` exits with **0** (ok), **2** (spacenavd unavailable)
or **3** (bridge unavailable).

## For AI agents

If you are an agent carrying out this guide for a user:

1. **Work through the steps in order** and run each step's **Check** before
   going on. Stop and report if a check fails twice; don't improvise around
   it.
2. **Ask the user before every `sudo` command** and before
   `omarchy-setup-security-sudoless-docker`. Tell them what the command does.
   For the Docker group, repeat its warning that the group is equivalent to
   root. Commands that need a password must run in a terminal the user can
   see.
3. **Ask whether they use Onshape** before step 5, and skip it if they don't.
4. **Read before you build:** show the user anything in the bridge's
   `PKGBUILD` or `README.md` that looks unsafe before you run `makepkg`.
5. **Don't edit `/etc/spnavrc`** or change spacenavd's settings by any other
   route. The applet manages the speeds; other settings are the user's.
   Don't run `spnavd_ctl` reset commands.
6. **Don't touch `/usr/share/omarchy/`**. The plugin lives only in
   `~/.config/omarchy/plugins/alex.spacemouse/`.
7. **Don't move the bridge** off `127.51.68.120:8181`, don't run it as root,
   and don't copy or share its CA keys.
8. Finish by **listing every change you made** (packages, services, groups,
   files) with the matching **Undo** commands from this guide.
