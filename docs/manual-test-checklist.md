# Manual test checklist (real device)

Run with the SpaceNavigator plugged in, the plugin installed
(`scripts/install-dev.sh`) and a terminal following spacenavd's log:

```bash
tail -f /var/log/spnavd.log
```

Before starting, note `/etc/spnavrc` (`cat /etc/spnavrc`) so it can be
compared and restored.

## Behaviour scenarios (spec §6)

1. [ ] **Drag twist from 3.0 to 2.5 and release.** About 5 `SCFG_SENS_AXIS`
   in the log during the drag; 1 s after release, one `CFG_SAVE` then
   `CFG_RESTORE`; the header shows "Saved" for 1.5 s.
   `/etc/spnavrc` has `sensitivity-rotation-y = 2.500`.
2. [ ] **Drag zoom to exactly ×1.00.** After the save, `/etc/spnavrc` has no
   stale `sensitivity-translation-z` line from an earlier value: it reads
   `sensitivity-translation-z = 1.000` (1.0001 written as `%.3f`) or no line,
   and `omarchy-3dmouse get` shows zoom ≈ 1.0.
3. [ ] **Reset to defaults.** All seven show ×1.00; one save in the log; dead
   zones, button maps and other settings in `/etc/spnavrc` are unchanged
   (diff against the copy noted above); no `CFG_RESET` in the log.
4. [ ] **`sudo systemctl restart spacenavd` with the panel open.** The icon
   dims and the panel shows "spacenavd isn't running" within about 1 s, then
   recovers within 10 s with the values from `/etc/spnavrc`.
5. [ ] **`sudo systemctl stop spacenavd`, then remove the spacenavd
   package.** "isn't running" → "isn't installed". Each button opens a
   terminal with exactly:
   - Start: `sudo systemctl enable --now spacenavd`
   - Install: `omarchy pkg aur add spacenavd && sudo systemctl enable --now spacenavd`
6. [ ] **Unplug the device.** "No 3D mouse connected — changes apply when one
   is plugged in.", the icon dims, the sliders still work. Replug: the device
   name is back within about 2 s.
7. [ ] **Edit with another client** (`omarchy-3dmouse set panLR 0.8`) with
   the panel open: the panel updates within 2 s. With the panel closed: no
   requests in the log until it opens.
8. [ ] **Onshape.** A drag sends at most one POST per 120 ms (bridge journal:
   `journalctl --user -fu spnav-onshape-bridge`).
   - [ ] `systemctl --user stop spnav-onshape-bridge` → "Onshape bridge isn't
     running" with the last value.
   - [ ] Bridge uninstalled → "Onshape support isn't set up"; hover shows the
     tooltip; click shows the prompt; Copy puts it on the clipboard and shows
     "Copied".
   - [ ] CA path pointing at a wrong file (`XDG_STATE_HOME` for the shell, or
     move `ca.crt.pem` aside temporarily) → "Onshape bridge certificate
     problem".
9. [ ] **Kill the helper.** `pkill -STOP omarchy-3dmouse` with the panel
   open: restarted within about 7–9 s (ping every 5 s, 2 s pong timeout,
   SIGKILL 1 s later). After `pkill -CONT omarchy-3dmouse`,
   `pgrep -c omarchy-3dmouse` = 1. `pkill -KILL omarchy-3dmouse` five times in
   a row (waiting for each restart) → "SpaceMouse helper keeps failing — see
   the shell log." Opening the panel again tries once more.
10. [ ] **`omarchy restart shell`.** Afterwards `pgrep -c omarchy-3dmouse` = 1
    and the old helper has exited.
11. [ ] **Two monitors.** Opening the panel on both doesn't start a second
    helper; closing one keeps polling on (log still shows a poll every 2 s).

## Also (spec §8.2)

- [ ] **Axis mapping.** Each slider changes only its labelled motion in a host
  app (Onshape, or `spnavcfg`'s test view). Set each one in turn to ×0.10 and
  check that only that motion slows down.
- [ ] **Axis mapping with `swap-yz = true`.** Add `swap-yz = true` to
  `/etc/spnavrc`, `sudo systemctl restart spacenavd`, repeat the check above
  (pan up/down, zoom, twist and tilt left/right are the ones that move to
  other slots). Restore `/etc/spnavrc` afterwards and restart spacenavd.
- [ ] **Visual.** Light and dark themes; the panel on each monitor; the icon
  legible at bar size and the dimmed state visible.
- [ ] **Quiet log.** `/var/log/spnavd.log` stays quiet while the panel is
  closed.

## Afterwards

- [ ] `/etc/spnavrc` holds the tuning you want (restore from the copy if not).
