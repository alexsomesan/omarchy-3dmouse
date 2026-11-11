import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// The SpaceMouse bar icon and its panel. The bar builds one of these per
// monitor; they all share the single helper owned by Service.qml.
Panel {
  id: root
  ipcTarget: "alex.spacemouse"

  readonly property string ownId: "alex.spacemouse"
  readonly property var service: bar && bar.shell ? bar.shell.serviceFor(ownId) : null
  readonly property var st: service && service.state ? service.state : null
  readonly property string daemon: st ? st.daemon : ""
  readonly property var values: st && st.values ? st.values : null
  readonly property var onshape: st && st.onshape ? st.onshape : ({ bridge: "absent", value: null })
  readonly property var ranges: service ? service.ranges : ({ overall: [0.1, 3.0], motion: [0.1, 4.0], onshape: [0.05, 3.0] })
  readonly property color fg: Commons.Color.foreground

  readonly property string promptPath: String(Qt.resolvedUrl("assets/agent-prompt.txt")).replace(/^file:\/\//, "")

  // The fixes run in a visible terminal, never silently. Constant strings.
  readonly property string installCommand: "omarchy-launch-floating-terminal-with-presentation 'omarchy pkg aur add spacenavd && sudo systemctl enable --now spacenavd'"
  readonly property string startCommand: "omarchy-launch-floating-terminal-with-presentation 'sudo systemctl enable --now spacenavd'"

  Commons.Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  function fmt(v) {
    return strings.t("panel.value").arg(Commons.I18n.formatNumber(Number(v), 2))
  }

  // "Saved" replaces the device name for 1.5 s after each save.
  property bool showSaved: false
  Connections {
    target: root.service
    function onSavedAtChanged() { root.showSaved = true; savedTimer.restart() }
  }
  Timer { id: savedTimer; interval: 1500; onTriggered: root.showSaved = false }

  // Count this panel as open in the service while it is (watch + liveness).
  property bool counted: false
  function syncOpen() {
    if (!service) return
    if (opened && !counted) { counted = true; service.panelOpened() }
    else if (!opened && counted) { counted = false; service.panelClosed() }
  }
  onOpenedChanged: syncOpen()
  onServiceChanged: syncOpen()
  Component.onDestruction: if (counted && service) service.panelClosed()

  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  component Label: Text {
    textFormat: Text.PlainText
    color: root.fg
    font.family: Style.font.family
    font.pixelSize: Style.font.body
    elide: Text.ElideRight
  }

  component SectionLabel: Label {
    font.pixelSize: Style.font.caption
    font.letterSpacing: 1
    font.capitalization: Font.AllUppercase
    opacity: 0.55
  }

  // One speed: label, linear slider, value.
  component SpeedRow: Item {
    id: row
    property string label
    property string motion
    property real value: 1
    property var range: [0.1, 4.0]
    property bool editable: true
    // After release, hold the released value until the next state arrives,
    // so the knob doesn't flick back while the helper applies it.
    property real held: NaN
    readonly property real shown: slider.dragging ? slider.liveValue : (isNaN(held) ? value : held)

    width: parent ? parent.width : 0
    height: Style.space(26)

    Connections {
      target: root.service
      function onStateChanged() { row.held = NaN }
    }

    Label {
      id: name
      width: parent.width * 0.44   // fits "Tilt forward/back" at 340 px
      anchors.verticalCenter: parent.verticalCenter
      text: row.label
      opacity: row.editable ? 1 : 0.5
    }
    PanelSlider {
      id: slider
      anchors.left: name.right
      anchors.right: number.left
      anchors.rightMargin: Style.space(8)
      anchors.verticalCenter: parent.verticalCenter
      bar: root.bar
      enabled: row.editable
      opacity: row.editable ? 1 : 0.4
      minimum: row.range[0]
      maximum: row.range[1]
      step: 0.01
      value: isNaN(row.held) ? row.value : row.held
      // PanelSlider applies `step` to the wheel only; drags arrive unsnapped,
      // so snap to 0.01 here (2.5043 would otherwise be saved as 2.504).
      function snap(v) { return Math.round(v * 100) / 100 }
      onMoved: function(v) { if (root.service) root.service.set(row.motion, snap(v)) }
      onReleased: function(v) {
        v = snap(v)
        row.held = v
        if (!root.service) return
        root.service.set(row.motion, v)
        root.service.commit()
      }
    }
    Label {
      id: number
      width: Style.space(44)
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      horizontalAlignment: Text.AlignRight
      text: root.fmt(row.shown)
      opacity: row.editable ? 0.8 : 0.4
    }
  }

  BarIconButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    iconComponent: Component {
      Item {
        SpaceMouseIcon {
          x: (parent.width - width) / 2
          y: (parent.height - height) / 2
          iconSize: button.iconSize
          color: root.barForeground
        }
      }
    }
    dimmed: root.daemon !== "ok"
    // Static strings only: nothing dynamic reaches this Omarchy-owned sink.
    tooltipText: root.daemon === "ok" ? strings.t("bar.ok")
               : root.daemon === "notInstalled" ? strings.t("bar.notInstalled")
               : root.daemon === "noDevice" ? strings.t("bar.noDevice")
               : root.daemon === "notRunning" ? strings.t("bar.notRunning")
               : strings.t("bar.ok")
    onPressed: function(buttonCode) { root.toggle() }
  }

  KeyboardPanel {
    id: panel
    anchorItem: button
    owner: root
    bar: root.bar
    open: root.opened
    focusTarget: panel.loadedContent
    contentWidth: panel.fittedContentWidth(Style.space(340))
    contentHeight: panel.fittedContentHeight(panel.loadedContentHeight, Style.space(640))

    content: PanelKeyCatcher {
      anchors.fill: parent
      implicitHeight: col.implicitHeight
      onCloseRequested: root.close()
      onTabRequested: function(direction) { root.switchPanel(direction) }

      Column {
        id: col
        width: parent.width
        spacing: Style.space(12)

        // ---- header ----
        Item {
          width: parent.width
          height: title.implicitHeight
          Label {
            id: title
            text: strings.t("panel.title")
            font.pixelSize: Style.font.title
            font.bold: true
          }
          Label {
            anchors.right: parent.right
            anchors.baseline: title.baseline
            width: parent.width - title.width - Style.space(12)
            horizontalAlignment: Text.AlignRight
            opacity: 0.6
            font.pixelSize: Style.font.caption
            text: root.showSaved ? strings.t("panel.saved") : (root.st && root.st.device ? root.st.device : "")
          }
        }

        // ---- helper and spacenavd problems (instead of the sliders) ----
        Column {
          visible: !root.values
          width: parent.width
          spacing: Style.space(8)
          Label {
            width: parent.width
            wrapMode: Text.Wrap
            elide: Text.ElideNone
            text: !root.service ? ""
                : root.service.failed ? strings.t(root.service.failReason === "incompatible" ? "status.incompatible" : "status.failing")
                : !root.service.helperUp || !root.st ? strings.t("status.starting")
                : root.daemon === "notInstalled" ? strings.t("status.notInstalled")
                : root.daemon === "notRunning" ? strings.t("status.notRunning")
                : ""
          }
          Button {
            visible: !!root.st && root.daemon === "notInstalled"
            text: strings.t("status.install")
            bordered: true
            foreground: root.fg
            onClicked: if (root.bar) root.bar.run(root.installCommand)
          }
          Button {
            visible: !!root.st && root.daemon === "notRunning"
            text: strings.t("status.start")
            bordered: true
            foreground: root.fg
            onClicked: if (root.bar) root.bar.run(root.startCommand)
          }
        }

        // ---- the sliders (variant A) ----
        Column {
          visible: !!root.values
          width: parent.width
          spacing: Style.space(10)

          Label {
            visible: root.daemon === "noDevice"
            width: parent.width
            wrapMode: Text.Wrap
            elide: Text.ElideNone
            opacity: 0.7
            font.pixelSize: Style.font.bodySmall
            text: strings.t("status.noDevice")
          }

          SpeedRow {
            label: strings.t("panel.overall")
            motion: "overall"
            value: root.values ? root.values.overall : 1
            range: root.ranges.overall
          }

          Repeater {
            model: [
              { title: "panel.rotate", motions: ["twist", "tiltFB", "tiltLR"] },
              { title: "panel.move", motions: ["panLR", "panUD", "zoom"] }
            ]
            Column {
              required property var modelData
              width: parent.width
              spacing: Style.space(4)
              SectionLabel { text: strings.t(modelData.title) }
              Repeater {
                model: modelData.motions
                SpeedRow {
                  required property string modelData
                  label: strings.t("motion." + modelData)
                  motion: modelData
                  value: root.values ? root.values[modelData] : 1
                  range: root.ranges.motion
                }
              }
            }
          }

          // ---- Onshape calibration ----
          Column {
            width: parent.width
            spacing: Style.space(4)
            SectionLabel { text: strings.t("onshape.section") }

            SpeedRow {
              visible: root.onshape.bridge === "ok"
              label: strings.t("onshape.label")
              motion: "onshape"
              value: root.onshape.value !== null && root.onshape.value !== undefined ? root.onshape.value : 1
              range: root.ranges.onshape
            }

            Item {
              visible: root.onshape.bridge === "stopped"
              width: parent.width
              height: Style.space(26)
              Label {
                anchors.verticalCenter: parent.verticalCenter
                width: parent.width - last.width - Style.space(8)
                opacity: 0.5
                text: strings.t("onshape.stopped")
              }
              Label {
                id: last
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                opacity: 0.4
                visible: root.onshape.value !== null && root.onshape.value !== undefined
                text: visible ? strings.t("onshape.lastValue").arg(Commons.I18n.formatNumber(Number(root.onshape.value), 2)) : ""
              }
            }

            // Absent or certificate problem: a status line; click for the prompt.
            Button {
              id: promptToggle
              property bool expanded: false
              visible: root.onshape.bridge === "absent" || root.onshape.bridge === "certError"
              leftAlign: true
              foreground: root.fg
              text: strings.t(root.onshape.bridge === "certError" ? "onshape.certError" : "onshape.absent")
              tooltipText: strings.t("onshape.tooltip")
              onClicked: expanded = !expanded
            }

            Column {
              visible: promptToggle.visible && promptToggle.expanded
              width: parent.width
              spacing: Style.space(6)

              FileView { id: promptFile; path: root.promptPath }

              Rectangle {
                width: parent.width
                height: promptText.implicitHeight + Style.space(16)
                radius: Style.space(6)
                color: "transparent"
                border.width: 1
                border.color: Qt.rgba(root.fg.r, root.fg.g, root.fg.b, 0.2)
                TextEdit {
                  id: promptText
                  x: Style.space(8)
                  y: Style.space(8)
                  width: parent.width - Style.space(16)
                  readOnly: true
                  selectByMouse: true
                  textFormat: TextEdit.PlainText
                  wrapMode: TextEdit.Wrap
                  color: root.fg
                  selectionColor: Commons.Color.accent
                  font.family: Style.font.family
                  font.pixelSize: Style.font.caption
                  text: promptFile.text()
                }
              }
              Button {
                id: copyButton
                property bool copied: false
                bordered: true
                foreground: root.fg
                text: strings.t(copied ? "onshape.copied" : "onshape.copy")
                onClicked: {
                  // A static file, passed by path: its text never reaches a shell.
                  if (root.bar) root.bar.run("wl-copy < " + Util.shellQuote(root.promptPath))
                  copied = true
                  copiedTimer.restart()
                }
                Timer { id: copiedTimer; interval: 1500; onTriggered: copyButton.copied = false }
              }
            }
          }

          Button {
            text: strings.t("panel.reset")
            bordered: true
            foreground: root.fg
            onClicked: if (root.service) root.service.reset()
          }
        }
      }
    }
  }
}
