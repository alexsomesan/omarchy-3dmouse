import QtQuick
import Quickshell
import Quickshell.Io

// The SpaceMouse service: one per shell session (kind "service"), owning the
// only omarchy-3dmouse helper. Widgets (one per monitor) reach it through
// bar.shell.serviceFor("alex.spacemouse"). All timing of writes and saves
// lives in the helper; this file only relays commands and supervises.
Item {
  id: root

  property var shell: null       // injected by the host
  property var manifest: null    // injected by the host

  // ---- exposed to widgets ----
  property bool helperUp: false
  // Last "state" message, or null. (Shadows Item.state on purpose: the
  // widgets and spec §5.2 call it `state`; nothing here uses QML States.)
  property var state: null
  property var ranges: ({ overall: [0.1, 3.0], motion: [0.1, 4.0], onshape: [0.05, 3.0] })
  property real savedAt: 0       // Date.now() of the last "saved"
  property bool failed: false
  property string failReason: "" // "incompatible" | "failing"

  function set(motion, value) { send({ op: "set", motion: motion, value: value }) }
  function commit() { send({ op: "commit" }) }
  function reset() { send({ op: "reset" }) }

  // One panel per monitor can be open: watch while at least one is.
  function panelOpened() {
    openPanels++
    if (openPanels === 1) send({ op: "watch", on: true })
    if (failed && failReason === "failing") {
      // Opening the panel resets the count and tries once more.
      failures = 0
      failed = false
      failReason = ""
      restartTimer.stop()
      helper.running = true
    }
  }
  function panelClosed() {
    openPanels = Math.max(0, openPanels - 1)
    if (openPanels === 0) send({ op: "watch", on: false })
  }

  // ---- internals ----
  property int openPanels: 0
  property int failures: 0
  property bool gotHello: false
  property bool stopping: false  // we asked the helper to stop (liveness)
  property int pingId: 0
  property int awaitedPong: -1

  readonly property int maxFailures: 5
  readonly property int maxLine: 65536
  readonly property string bundledHelper: String(Qt.resolvedUrl("bin/omarchy-3dmouse")).replace(/^file:\/\//, "")

  function send(obj) {
    if (!helper.running || !gotHello) return
    helper.write(JSON.stringify(obj) + "\n")
  }

  function fail(reason) {
    failed = true
    failReason = reason
    restartTimer.stop()
  }

  function onMessage(msg) {
    if (!gotHello) {
      if (msg.type !== "hello" || msg.protocol !== 1) {
        console.log("spacemouse: helper speaks an unknown protocol; not restarting it")
        fail("incompatible")
        helper.running = false
        return
      }
      gotHello = true
      if (msg.ranges) ranges = msg.ranges
      helperUp = true
      if (openPanels > 0) send({ op: "watch", on: true })
      return
    }
    switch (msg.type) {
    case "state":
      failures = 0
      state = msg
      break
    case "saved":
      savedAt = Date.now()
      break
    case "pong":
      if (msg.id === awaitedPong) {
        awaitedPong = -1
        pongTimeout.stop()
      }
      break
    case "error":
      console.log("spacemouse helper error:", msg.message)
      break
    default:
      break // unknown types are ignored (forward compatibility)
    }
  }

  Process {
    id: helper
    // The bundled helper if present (dev install), else the packaged one.
    // `exec` keeps the helper's PID, so signals reach it directly.
    command: ["sh", "-c", "p=\"$1\"; [ -x \"$p\" ] || p=/usr/bin/omarchy-3dmouse; exec \"$p\" serve",
              "omarchy-3dmouse", root.bundledHelper]
    running: true
    stdinEnabled: true

    onStarted: {
      root.gotHello = false
      root.stopping = false
    }

    stdout: SplitParser {
      onRead: function(line) {
        if (line.length > root.maxLine) return
        var msg
        try { msg = JSON.parse(line) } catch (e) { return }
        if (!msg || typeof msg !== "object" || Array.isArray(msg)) return
        root.onMessage(msg)
      }
    }
    stderr: SplitParser {
      onRead: function(line) { console.log("spacemouse helper:", line) }
    }

    onExited: function(exitCode, exitStatus) {
      root.helperUp = false
      root.state = null
      root.gotHello = false
      root.stopping = false
      root.awaitedPong = -1
      pongTimeout.stop()
      killTimer.stop()
      if (root.failed) return
      root.failures++
      if (root.failures >= root.maxFailures) {
        console.log("spacemouse: helper failed", root.failures, "times in a row; giving up")
        root.fail("failing")
        return
      }
      // 1 s, 2 s, 4 s … capped at 30 s.
      restartTimer.interval = Math.min(30000, 1000 * Math.pow(2, root.failures - 1))
      restartTimer.restart()
    }
  }

  Timer {
    id: restartTimer
    onTriggered: if (!root.failed) helper.running = true
  }

  // Liveness, only while a panel is open: a ping every 5 s, a pong within 2 s.
  Timer {
    interval: 5000
    repeat: true
    running: root.openPanels > 0 && root.helperUp
    onTriggered: {
      if (root.awaitedPong >= 0) return
      root.pingId++
      root.awaitedPong = root.pingId
      root.send({ op: "ping", id: root.pingId })
      pongTimeout.restart()
    }
  }
  Timer {
    id: pongTimeout
    interval: 2000
    onTriggered: {
      console.log("spacemouse: helper didn't answer a ping; restarting it")
      root.stopping = true
      helper.running = false   // SIGTERM; the exit goes through onExited
      killTimer.restart()
    }
  }
  Timer {
    id: killTimer
    interval: 1000
    onTriggered: if (root.stopping) helper.signal(9)   // still there: SIGKILL
  }

  Component.onDestruction: {
    restartTimer.stop()
    pongTimeout.stop()
    killTimer.stop()
    helper.running = false     // SIGTERM; the helper also exits on stdin EOF
  }
}
