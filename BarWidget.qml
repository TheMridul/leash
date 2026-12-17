import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui

BarWidget {
  id: root
  moduleName: "io.github.themridul.leash"

  // ---- battery (passive watcher) -----------------------------------------

  property bool available: false
  property int percentage: -1
  property int powerCode: -1
  property string statusText: strings.t("status.waiting")

  readonly property string home: Quickshell.env("HOME")
  readonly property string watcherPath: home + "/.local/bin/leash-watch"
  readonly property string toolPath: home + "/.local/bin/leash"
  readonly property bool critical: available && percentage <= 15
  readonly property string label: available ? percentage + "%" : "—"
  readonly property string tooltip: available
    ? strings.t("tooltip.battery").arg(percentage)
    : statusText

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  function acceptUpdate(line) {
    var update
    try {
      update = JSON.parse(String(line || "").trim())
    } catch (error) {
      return
    }

    // The DPI button on the mouse changed the active stage.
    if (update.dpi && config) {
      var active = Number(update.dpi.active)
      var count = Number(update.dpi.count)
      if (active >= 1 && count >= 1 && active <= count && count <= 6) {
        var next = JSON.parse(JSON.stringify(config))
        next.dpi.active = active
        next.dpi.count = count
        config = next
      }
      return
    }

    if (update.available === true) {
      var nextPercentage = Number(update.percentage)
      if (!isFinite(nextPercentage) || nextPercentage < 0 || nextPercentage > 100) return
      available = true
      percentage = Math.round(nextPercentage)
      powerCode = Number(update.power_code)
      statusText = strings.t("status.received")
      return
    }

    if (update.available === false) {
      available = false
      percentage = -1
      powerCode = -1
      statusText = strings.t("status.unavailable")
    }
  }

  // "onlyBelow": N shows the widget only while the mouse battery is at or
  // under N percent (or unknown is hidden). Unset keeps it always visible.
  readonly property int onlyBelow: Number(setting("onlyBelow", -1))
  visible: onlyBelow < 0 || (available && percentage <= onlyBelow)
  implicitWidth: visible ? button.implicitWidth : 0
  implicitHeight: button.implicitHeight

  Process {
    id: watcher
    running: true
    command: [root.watcherPath]
    onExited: function(exitCode) {
      root.available = false
      root.statusText = exitCode === 3
        ? strings.t("status.permission")
        : (exitCode === 127 ? strings.t("status.noHelper") : strings.t("status.waitingReceiver"))
      restartTimer.restart()
    }
    stdout: SplitParser {
      onRead: function(line) { root.acceptUpdate(line) }
    }
  }

  Timer {
    id: restartTimer
    interval: 3000
    repeat: false
    onTriggered: if (!watcher.running) watcher.running = true
  }

  // ---- settings (leash get / set) --------------------------------

  property bool popupOpen: false
  function close() { popupOpen = false }

  // "idle" before the first read, then "loading", "ready", "asleep" or "error".
  property string phase: "idle"
  property string errorText: ""
  property var config: null
  property var queue: []
  readonly property bool busy: phase === "loading" || tool.running

  function validConfig(value) {
    return value && value.awake === true
      && [125, 250, 500, 1000].indexOf(value.rate) >= 0
      && value.dpi && Array.isArray(value.dpi.stages) && value.dpi.stages.length === 6
      && Array.isArray(value.colors) && value.colors.length === 6
      && Array.isArray(value.buttons) && value.buttons.length === 6
  }

  function refresh() {
    queue = []
    runTool(["get", "--json"])
  }

  // Each change is one `set` call; a `get` follows the last one so the card
  // always shows what the mouse actually kept.
  function apply(args) {
    notice = ""
    var next = queue.slice()
    next.push(["set"].concat(args))
    queue = next
    if (!tool.running) pump()
  }

  function pump() {
    if (queue.length > 0) {
      var next = queue.slice()
      var args = next.shift()
      queue = next
      runTool(args)
    } else {
      runTool(["get", "--json"])
    }
  }

  function runTool(args) {
    tool.args = args
    tool.output = ""
    tool.errors = ""
    if (args[0] === "get" && !validConfig(config)) phase = "loading"
    tool.command = [root.toolPath].concat(args)
    tool.running = true
  }

  function finishTool(exitCode) {
    if (tool.args[0] === "get") {
      var parsed = null
      try { parsed = JSON.parse(tool.output.trim()) } catch (error) {}
      if (parsed && parsed.awake === false) {
        phase = "asleep"
      } else if (validConfig(parsed)) {
        config = parsed
        phase = "ready"
        available = true
        percentage = Math.max(0, Math.min(100, Number(parsed.battery)))
      } else {
        phase = "error"
        errorText = tool.errors.trim() || strings.t("error.read")
      }
      return
    }
    if (exitCode === 5) {
      queue = []
      phase = "asleep"
      return
    }
    if (exitCode !== 0) {
      queue = []
      errorText = tool.errors.trim() || strings.t("error.write")
      phase = "error"
    }
    pump()
  }

  Process {
    id: tool
    property var args: []
    property string output: ""
    property string errors: ""
    stdout: SplitParser { onRead: function(line) { tool.output += line + "\n" } }
    stderr: SplitParser { onRead: function(line) { tool.errors += line + "\n" } }
    onExited: function(exitCode) { root.finishTool(exitCode) }
  }

  onPopupOpenChanged: if (popupOpen && !tool.running) refresh()

  // omarchy-shell io.github.themridul.leash toggle (or open / close), e.g. for a keybinding.
  ShellIpc {
    target: root.moduleName

    function open() { root.popupOpen = true }
    function close() { root.popupOpen = false }
    function toggle() { root.popupOpen = !root.popupOpen }
  }

  // DPI fields send their value once typing pauses, not on every step.
  property var pendingDpi: ({})
  function queueDpi(stage, value) {
    var next = Object.assign({}, pendingDpi)
    next[stage] = value
    pendingDpi = next
    dpiDebounce.restart()
  }
  Timer {
    id: dpiDebounce
    interval: 700
    onTriggered: {
      var pending = root.pendingDpi
      root.pendingDpi = ({})
      for (var stage in pending) root.apply(["dpi", String(Number(stage) + 1), String(pending[stage])])
    }
  }

  readonly property var rateOptions: ["125", "250", "500", "1000"]
  readonly property var colorOptions: [
    { value: "#ff0000", label: strings.t("color.red") },
    { value: "#ff8000", label: strings.t("color.orange") },
    { value: "#ffff00", label: strings.t("color.yellow") },
    { value: "#00ff00", label: strings.t("color.green") },
    { value: "#00ffff", label: strings.t("color.cyan") },
    { value: "#0000ff", label: strings.t("color.blue") },
    { value: "#ff00ff", label: strings.t("color.magenta") },
    { value: "#ffffff", label: strings.t("color.white") }
  ]
  readonly property var buttonActions: [
    "left", "right", "middle", "back", "forward", "dpi-loop",
    "volume-up", "volume-down", "mute", "play-pause", "next", "previous", "stop",
    "key:ctrl+c", "key:ctrl+v", "key:ctrl+x", "key:ctrl+z", "key:ctrl+shift+z",
    "key:ctrl+t", "key:ctrl+w", "key:super+tab", "key:printscreen",
    "brightness-up", "brightness-down", "calculator", "browser", "mail"
  ]

  function actionLabel(action) {
    var key = "action." + action
    var text = strings.t(key)
    if (text !== key) return text
    if (action.indexOf("key:") === 0) {
      return action.substring(4).split("+").map(function(part) {
        return part.length === 1 ? part.toUpperCase() : part.charAt(0).toUpperCase() + part.substring(1)
      }).join("+")
    }
    return action
  }

  function actionOptions(current) {
    var list = buttonActions.slice()
    if (current && list.indexOf(current) < 0) list.unshift(current)
    var options = list.map(function(action) { return { value: action, label: actionLabel(action) } })
    options.push({ value: "custom", label: strings.t("action.custom") })
    return options
  }

  // Which button is showing the custom-shortcut field, if any.
  property string customButton: ""
  // Inline message for input the card refused before sending anything.
  property string notice: ""

  function applyShortcut(button, text) {
    var chord = String(text || "").trim().toLowerCase().replace(/\s+/g, "")
    if (!/^[a-z0-9]+(\+[a-z0-9]+){0,4}$/.test(chord)) {
      notice = strings.t("error.shortcut")
      return
    }
    customButton = ""
    apply(["button", button, "key:" + chord])
  }

  readonly property var macroButtons: ["side-back", "side-forward", "top", "middle", "right"]
  property string macroButton: "side-forward"

  function applyMacro(text) {
    var tokens = String(text || "").trim().toLowerCase().split(/\s+/).filter(function(t) { return t !== "" })
    var valid = tokens.length > 0 && tokens.length <= 100 && tokens.every(function(t) {
      return /^[a-z0-9]{1,12}$/.test(t) || /^delay=[0-9]{1,5}$/.test(t)
    })
    if (!valid) {
      notice = strings.t("error.macro")
      return
    }
    apply(["macro", macroButton].concat(tokens))
  }

  function colorOptionsFor(current) {
    var known = colorOptions.some(function(option) { return option.value === current })
    return known ? colorOptions : [{ value: current, label: current }].concat(colorOptions)
  }

  BarIconButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: "󰍽"
    fontFamily: "JetBrainsMono Nerd Font Mono"
    labelText: root.vertical ? "" : root.label
    active: root.critical
    dimmed: !root.available
    interactive: true
    pressable: true
    tooltipText: root.popupOpen ? "" : root.tooltip
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.LeftButton) root.popupOpen = !root.popupOpen
    }
  }

  component Label: Text {
    textFormat: Text.PlainText
    color: Commons.Color.popups.text
    font.family: Style.font.family
    font.pixelSize: Style.font.body
    elide: Text.ElideRight
  }

  component Caption: Label {
    opacity: 0.65
    font.pixelSize: Style.font.bodySmall
  }

  PopupCard {
    id: popup
    anchorItem: root
    bar: root.bar
    owner: root
    open: root.popupOpen
    contentWidth: popup.fittedContentWidth(Style.space(360))
    contentHeight: popup.fittedContentHeight(column.implicitHeight, Style.space(640))

    Flickable {
      anchors.fill: parent
      contentHeight: column.implicitHeight
      clip: true
      boundsBehavior: Flickable.StopAtBounds

      Column {
        id: column
        width: parent.width
        spacing: Style.space(10)

        Item {
          width: parent.width
          height: title.implicitHeight

          Label {
            id: title
            anchors.left: parent.left
            text: "daWg Slay 50"
            font.pixelSize: Style.font.subtitle
            font.bold: true
          }
          Label {
            anchors.right: parent.right
            anchors.baseline: title.baseline
            text: root.busy ? strings.t("card.saving") : (root.available ? strings.t("card.battery").arg(root.percentage) : "")
            opacity: 0.75
          }
        }

        Caption {
          width: parent.width
          visible: root.phase === "loading" || root.phase === "idle"
          text: strings.t("card.reading")
        }

        Column {
          width: parent.width
          spacing: Style.space(8)
          visible: root.phase === "asleep" || root.phase === "error"

          Label {
            width: parent.width
            wrapMode: Text.Wrap
            text: root.phase === "asleep" ? strings.t("card.asleep") : root.errorText
          }
          Button {
            text: strings.t("card.retry")
            bordered: true
            onClicked: root.refresh()
          }
        }

        Column {
          width: parent.width
          spacing: Style.space(10)
          visible: root.config !== null && (root.phase === "ready" || root.phase === "loading")
          enabled: !root.busy
          opacity: root.busy ? 0.6 : 1

          Label {
            width: parent.width
            visible: root.notice !== ""
            wrapMode: Text.Wrap
            color: Commons.Color.urgent
            text: root.notice
          }

          PanelSectionHeader { text: strings.t("section.rate") }

          ButtonGroup {
            options: root.rateOptions.map(function(rate) { return { value: rate, label: rate + " Hz" } })
            value: root.config ? String(root.config.rate) : ""
            fontSize: Style.font.bodySmall
            onChanged: function(value) { root.apply(["rate", value]) }
          }

          PanelSectionHeader { text: strings.t("section.dpi") }

          Row {
            spacing: Style.space(8)
            Caption { anchors.verticalCenter: parent.verticalCenter; text: strings.t("dpi.count") }
            ButtonGroup {
              options: ["1", "2", "3", "4", "5", "6"]
              value: root.config ? String(root.config.dpi.count) : ""
              fontSize: Style.font.bodySmall
              onChanged: function(value) { root.apply(["dpi-count", value]) }
            }
          }

          Repeater {
            model: root.config ? root.config.dpi.count : 0

            Row {
              id: stageRow
              required property int index
              readonly property bool isActive: root.config !== null && root.config.dpi.active === index + 1
              spacing: Style.space(8)

              Button {
                anchors.verticalCenter: parent.verticalCenter
                text: String(stageRow.index + 1)
                selected: stageRow.isActive
                bordered: true
                tooltipText: strings.t("dpi.activate")
                onClicked: if (!stageRow.isActive) root.apply(["dpi-active", String(stageRow.index + 1)])
              }

              NumberField {
                anchors.verticalCenter: parent.verticalCenter
                from: 50
                to: 12000
                stepSize: 50
                value: root.config ? root.config.dpi.stages[stageRow.index] : 800
                onModified: function(value) { root.queueDpi(stageRow.index, value) }
              }

              Rectangle {
                anchors.verticalCenter: parent.verticalCenter
                width: Style.space(14)
                height: width
                radius: width / 2
                color: root.config ? root.config.colors[stageRow.index] : "transparent"
                border.width: 1
                border.color: Commons.Color.popups.border
              }

              Dropdown {
                id: colorDropdown
                anchors.verticalCenter: parent.verticalCenter
                width: Style.space(110)
                showLabel: false
                rowHeight: Style.space(26)
                popupRowHeight: Style.space(26)
                options: root.colorOptionsFor(root.config ? root.config.colors[stageRow.index] : "")
                onChanged: function(value) { root.apply(["color", String(stageRow.index + 1), value]) }
                Binding {
                  target: colorDropdown
                  property: "value"
                  value: root.config ? root.config.colors[stageRow.index] : ""
                }
              }
            }
          }

          PanelSectionHeader { text: strings.t("section.buttons") }

          Repeater {
            model: root.config ? root.config.buttons : []

            Column {
              id: buttonRow
              required property var modelData
              readonly property bool locked: modelData.button === "left"
              width: column.width
              spacing: Style.space(6)

              Item {
                width: parent.width
                height: actionDropdown.implicitHeight

                Label {
                  anchors.left: parent.left
                  anchors.verticalCenter: parent.verticalCenter
                  width: parent.width * 0.42
                  text: strings.t("button." + buttonRow.modelData.button)
                }

                Dropdown {
                  id: actionDropdown
                  anchors.right: parent.right
                  anchors.verticalCenter: parent.verticalCenter
                  width: parent.width * 0.56
                  enabled: !buttonRow.locked
                  showLabel: false
                  rowHeight: Style.space(26)
                  popupRowHeight: Style.space(26)
                  options: root.actionOptions(buttonRow.modelData.action)
                  onChanged: function(value) {
                    if (value === "custom") {
                      root.customButton = buttonRow.modelData.button
                    } else if (value !== buttonRow.modelData.action) {
                      root.customButton = ""
                      root.apply(["button", buttonRow.modelData.button, value])
                    }
                  }
                  Binding {
                    target: actionDropdown
                    property: "value"
                    value: root.customButton === buttonRow.modelData.button ? "custom" : buttonRow.modelData.action
                  }
                }
              }

              Row {
                visible: root.customButton === buttonRow.modelData.button
                spacing: Style.space(8)
                anchors.right: parent.right

                TextField {
                  id: shortcutField
                  width: Style.space(150)
                  placeholderText: strings.t("custom.placeholder")
                  font.pixelSize: Style.font.bodySmall
                  onAccepted: root.applyShortcut(buttonRow.modelData.button, text)
                }
                Button {
                  text: strings.t("custom.apply")
                  bordered: true
                  onClicked: root.applyShortcut(buttonRow.modelData.button, shortcutField.text)
                }
              }
            }
          }

          Caption {
            width: parent.width
            wrapMode: Text.Wrap
            text: strings.t("button.leftLocked")
          }

          PanelSectionHeader { text: strings.t("section.macro") }

          Row {
            spacing: Style.space(8)
            Caption { anchors.verticalCenter: parent.verticalCenter; text: strings.t("macro.button") }
            Dropdown {
              id: macroTarget
              width: Style.space(170)
              showLabel: false
              rowHeight: Style.space(26)
              popupRowHeight: Style.space(26)
              options: root.macroButtons.map(function(b) { return { value: b, label: strings.t("button." + b) } })
              onChanged: function(value) { root.macroButton = value }
              Binding { target: macroTarget; property: "value"; value: root.macroButton }
            }
          }

          Row {
            spacing: Style.space(8)
            TextField {
              id: macroField
              width: column.width - macroSave.width - Style.space(8)
              placeholderText: strings.t("macro.placeholder")
              font.pixelSize: Style.font.bodySmall
              onAccepted: root.applyMacro(text)
            }
            Button {
              id: macroSave
              text: strings.t("macro.save")
              bordered: true
              onClicked: root.applyMacro(macroField.text)
            }
          }

          Caption {
            width: parent.width
            wrapMode: Text.Wrap
            text: strings.t("macro.help")
          }

          Caption {
            width: parent.width
            wrapMode: Text.Wrap
            text: strings.t("card.note")
          }
        }
      }
    }
  }
}
