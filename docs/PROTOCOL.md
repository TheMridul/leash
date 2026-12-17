# daWg Slay 50: protocol notes from the Windows app

Static analysis of `daWg-Slay-50.exe` 1.0.1.3, the config app inside the
official installer `daWg-Slay-50-1.0.1.3.exe` (Inno Setup 6.4, SHA-256
`a9f85838...2a7cec`). Nothing in these notes came from sending data to the
mouse. The one live check was reading the receiver's HID report descriptor
from sysfs, which is passive.

Addresses are virtual addresses in the 32-bit app (image base `0x400000`).

## What's in the installer

| File | Role |
| --- | --- |
| `daWg-Slay-50.exe` | MFC app. Does all USB I/O itself (SetupAPI + HID.DLL + `WriteFile`/`ReadFile`). |
| `MUI.dll` | Custom UI widget library (DPI slider, key map, battery widget). No I/O. |
| `config.xml` | Device list: VID/PID per mode. |
| `device/mouse.xml` | Model defaults: button layout, DPI stages, polling rate. |
| `language/*.lan` | UTF-16 string tables. Used here to name the function codes. |

No firmware image ships with this version. The upgrade URL in `mouse.xml` is
empty, so the app has nothing to flash.

## Devices

| Mode | VID:PID | Interface |
| --- | --- | --- |
| Wired | `088d:062e` | 2 |
| 2.4 GHz receiver | `089d:062f` | 2 (`llTECH Wireless-Receiver`) |

The app only opens interface 2 (one `/dev/hidrawN` node on Linux). Its
descriptor:

```
06 01 ff  09 10  a1 01  15 00 25 ff  19 01 29 08  95 20 75 08  81 02
19 01 29 08  91 02  c0
```

That's vendor page `0xFF01`, one 32-byte input report and one 32-byte output
report, with no report ID. On Linux you write 33 bytes (leading `0x00`) and
read 32.

## Transport

The I/O layer is a vendored copy of hidapi:

| Function | Address |
| --- | --- |
| `hid_write` | `0x44eb70` |
| `hid_read_timeout` | `0x44ec50` |
| Request/reply | `0x44cab0` |
| Status query | `0x44c9a0` |
| Background reader | `0x44cb90` |

### Request frame (33 bytes as written)

| Offset | Meaning |
| --- | --- |
| 0 | `0x00` report ID |
| 1 | command |
| 2 | `0x00` (comes back as the status byte) |
| 3 | `0x01`, or `(seq << 4) \| total` for multi-packet macro uploads |
| 4 | payload length |
| 5..31 | payload, up to 27 bytes |
| 32 | checksum: `sum(frame[5..=31]) & 0xff` |

The checksum covers the payload only, not the header. It's computed the same
way at `0x44cad3` and `0x44c9cd`. Request/reply sends with a 20 ms gap, then
polls reads (up to 50 times with a 30 ms timeout) until the reply has
`status == 0`.

### Reply (32 bytes as read)

Same layout with the report ID dropped: `[cmd, status, x, len, data...]`. So
payload byte `n` of the request is reply byte `n + 4`. `status != 0` means
failure.

### Unsolicited input reports

Handled in `0x4379f0`.

| Byte 0 | Meaning | Fields |
| --- | --- | --- |
| `0xd1` | link state change | `[1]` 1 = mouse online, 0 = offline; `[2]` battery %; `[3]` charge state |
| `0xd2` | DPI changed on the mouse | `[1]` = `(dpi_index << 4) \| dpi_count` |

`leash watch` decodes `0xd1` passively.

## Commands

Writes are `0x0N`. Each has a matching read `0x1N` that returns the same
fields at payload offset 0, except DPI (see below). On connect the app runs
`0x30`, then `0x11` to `0x17` in order (`0x434190`).

| Cmd | Direction | Builder | What it does |
| --- | --- | --- | --- |
| `0x30` | read | `0x44c9a0` | device status |
| `0x02` / `0x12` | write / read | `0x436d30` | polling rate |
| `0x03` / `0x13` | write / read | `0x436630` | DPI stages |
| `0x04` / `0x14` | write / read | `0x436a50` | DPI stage colours |
| `0x05` / `0x15` | write / read | `0x4363e0` | lighting effect |
| `0x06` / `0x16` | write / read | `0x436e70` | lift-off distance, sensor flags |
| `0x07` / `0x17` | write / read | `0x437000` | power and debounce |
| `0x08` | write | `0x436190` | macro upload |
| `0x09` | write | `0x4357a0` | button map |
| `0x0e` | write | `0x4371f0` | payload `01`, then reads `0x15` back |
| `0x0f` | write | `0x437900` | payload `ff`: factory reset, then full re-read |
| `0x11` | read | `0x434190` | button map (6 × 3-byte slots, same encoding as `0x09`). The app sends it first in the read-all pass and ignores the reply. |

### `0x30` status

Reply bytes (read buffer, no report ID):

| Byte | Meaning | Live value |
| --- | --- | --- |
| 4..7 | ASCII model code | `M152` |
| 8..9 | u16 LE, stored as a version field (`+0x87b`) | `01 23` |
| 10 | sensor ID | `0x11`, the value the app hardcodes |
| 11 | max polling rate flag: `0x10` = 2 kHz, `0x20` = 4 kHz, `0x40` = 8 kHz, else 1 kHz | `0xaa`, so the app offers up to 1 kHz |
| 12 | charge state | `0x00` |
| 13 | battery % | `0x3c` = 60 |
| 14 | 1 if the mouse is reachable through the receiver | `0x01` |

Byte 13 is the percentage, not byte 12. At `0x4345cb` the app pushes byte 12
first and byte 13 last, so byte 13 becomes `SetBatteryInfo`'s first argument.
That's the same slot that receives the percentage from a `0xd1` event.

While the mouse is asleep, every query (this one included) returns
`<cmd> 02` with an empty payload.

### `0x02` polling rate

`len=1`, payload `[rate]`.

| Rate | Code |
| --- | --- |
| 125 Hz | `0x08` |
| 250 Hz | `0x04` |
| 500 Hz | `0x02` |
| 1000 Hz | `0x01` |
| 2000 Hz | `0x10` |
| 4000 Hz | `0x20` |
| 8000 Hz | `0x40` |

The UI (`0x41eb95`) offers 2K, 4K and 8K only when status byte 11 says the
mouse supports them.

### `0x03` DPI stages

Write, `len` byte `0x26`:

```
payload[0]      0x00
payload[1]      (dpi_index << 4) | dpi_count
payload[2+4k]   stage k X, u16 LE   (k = 0..5)
payload[4+4k]   stage k Y, u16 LE   (same value as X)
```

The `0x13` read is one byte shorter at the front: `data[0]` is
`(index << 4) | count`, and stage `k` X sits at `data[1+4k]`. The app reads
stage 0 from the Y slot and the others from X. The values are the same, so it
makes no difference.

The app hardcodes the sensor ID to `0x11` for this model (`0x434292`) and
clamps DPI to 50..12000. Sensor `0x11` encodes DPI like this (`0x41f540`):

| DPI | Register value |
| --- | --- |
| ≤ 10000 | `dpi / 50` |
| 10001..12999 | `200 + (dpi - 10000) / 100` |
| ≥ 13000 | `221 + (dpi - 13000) / 1000` |

So 800 → 16, 1600 → 32, 3200 → 64, 6400 → 128, 12000 → 220.

Confirmed live. The `0x13` reply was:

```
25 | 10 00 10 00 | 20 00 20 00 | 40 00 40 00 | 80 00 80 00 | dc 00 dc 00 | dc 00 dc 00
```

That's 5 stages with stage index 2 active, and values 800, 1600, 3200, 6400,
12000, 12000.

`mouse.xml` defaults: 5 stages (800, 1600, 3200, 6400, 12000), stage 1 active.

### `0x04` DPI stage colours

`len=0x12`. Six stages, 3 bytes each, as `R, G, B`. The stored value is a
`COLORREF`, and the bytes are its low, middle and high bytes.

Defaults from `mouse.xml`: red, green, blue, magenta, yellow, yellow.

### `0x05` lighting

Payload `[mode, (a << 4) | b, ...]`. The `0x15` read returns the same two
bytes, and the app splits the second into two settings, probably brightness
and speed. The rest depends on mode:

| Mode | `len` | Extra bytes |
| --- | --- | --- |
| 0, 4, 5 | 2 | none |
| 1 | 3 | none |
| 2 | `0x18` | `07`, then 7 × RGB |
| 3 | 5 | 1 × RGB |

`mouse.xml` sets `<menu light="0"/>`, so the app hides the lighting tab for
this model. That's why I couldn't tie mode numbers to the UI names (flowing,
breathing, constant, neon, colourful waves, off).

### `0x06` lift-off and sensor flags

`len=5`:

| Payload | Meaning |
| --- | --- |
| `[0]` | `liftoff_height` (UI: low 1 mm / high 2 mm) |
| `[1]` | 1 if `sensor_flag & 8` |
| `[2]` | 1 if `sensor_flag & 4` |

The UI labels these flags as ripple control, angle snap and motion sync. I
didn't pin down which bit is which.

### `0x07` power and debounce

`len=4`, payload in this order:

1. `sleep_light`: sleep timeout, default 5
2. `move_wakeup`: wake on move
3. `move_closelight`: lights off while moving
4. `button_respondtime`: debounce

### `0x09` button map

`len=0x0f`, then 3 bytes per button, indexed by `key_value` from `mouse.xml`.

| `key_value` | Button | Default |
| --- | --- | --- |
| 0 | left | left click |
| 1 | right | right click |
| 2 | middle | middle click |
| 3 | side | back |
| 4 | side | forward |
| 5 | top | DPI loop |

The app starts from a default table at `0x435a8f`:

```
20 01 00 | 20 02 00 | 20 04 00 | 20 08 00 | 20 10 00 | 50 01 00
```

How each slot is encoded:

| Byte 0 | Function | Bytes 1, 2 |
| --- | --- | --- |
| `0x20` | mouse button | `01` left, `02` right, `04` middle, `08` back, `10` forward; `20 00 f5` / `20 00 f6` for the two extra wheel actions; `20 ff` for value 8 |
| `0x40` | fire key / burst | `[value, count]`; double-click is `40 32 03` |
| `0x50` | DPI | `01` = DPI loop (the mouse's default and the app's default table agree); `02` and `03` are DPI+ and DPI-, order unconfirmed |
| `0x60` | other | `60 00 00` disables the key; `60 04` and `60 01` are two more toggles (likely lighting on/off and polling-rate switch) |
| `0x80` | keyboard | `[modifier mask, HID usage]`. A bare modifier key uses `[usage, 0]`. |
| `0x90` | consumer usage | u16 LE usage (table below) |
| `0xa0` | macro | `[key_index \| mode, count]`. Mode: `0x10` = loop until released or any click, `0x40` = until another press, `0x20` = repeat `count` times. |

Consumer usages under `0x90`:

| Function | Usage |
| --- | --- |
| Player | `0x183` |
| Play/pause | `0xcd` |
| Stop | `0xb7` |
| Previous | `0xb6` |
| Next | `0xb5` |
| Volume + | `0xe9` |
| Volume - | `0xea` |
| Mute | `0xe2` |
| Brightness + | `0x6f` |
| Brightness - | `0x70` |
| Calculator | `0x192` |
| My Computer | `0x194` |
| Website | `0x223` |
| Mail | `0x18a` |

The "system shortcut" entries are sent as keyboard chords (`0x80`):

| Shortcut | Slot |
| --- | --- |
| Win+D | `80 08 07` |
| Win+Tab | `80 08 2b` |
| Ctrl+C | `80 01 06` |
| Ctrl+V | `80 01 19` |
| Ctrl+X | `80 01 1b` |

### `0x08` macro upload

Built by `0x41e020`. The payload is `[key_index]` followed by 4-byte events:

```
[type, delay_lo, delay_hi, code]
```

| Type | Event |
| --- | --- |
| `0x10` / `0x90` | mouse button down / up (`code` = button) |
| `0x20` / `0xa0` | modifier down / up (`code` = HID usage) |
| `0x30` / `0xb0` | key down / up (`code` = HID usage) |

The delay is the total of any delay events after this event, in ms, with a
minimum of 1. The UI caps a macro at 200 events.

The payload (`4 * events + 1` bytes) is split into 27-byte packets. Byte 3 of
each frame is `(seq << 4) | total`, and `len` is 27 except on the last packet.
A macro with 6 or fewer events fits in one packet, with byte 3 = `0x01`.

### `52 52 <key> 00`

`0x436380`. This 65-byte frame has a non-zero first byte and no checksum. The
receiver has no report ID `0x52` and only 33-byte output reports, so the write
can't succeed as written. It looks like leftover code for another model.

## Not covered

- Exact meanings of the `0x05` mode numbers and nibbles, and of the
  `sensor_flag` bits. Pinning these down needs a capture from the Windows app,
  or a careful read of the UI handlers.
- Firmware update. This build has no update code path wired to a URL, and I
  didn't trace one.
- The reply layouts above come from how the app parses them, not from captured
  traffic.

## Tools used

I unpacked the installer with a small Python reader for Inno's LZMA blocks.
The analyzed binaries are the copies in
files unpacked from the official installer. I checked them against this
installer's payload: the text files and images match directly, and
`daWg-Slay-50.exe` (SHA-256 `c81ecf4f...347179`) and `MUI.dll` match after
undoing Inno's E8/E9 call-address transform. Disassembly used capstone 5.0.7
in a scratch venv.

## Live read-only probe, 2026-12-17 IST

I only sent the app's own read frames, `00 <cmd> 00...`, to the receiver's interface-2 hidraw node.
No write commands were sent.

On the first try every command returned status `0x02`. With the mouse being
moved, `0x30` returned status 0 on the first poll. Then this full pass
succeeded:

```
11 00 01 12 20 01 00 20 02 00 20 04 00 80 01 19 80 01 06 50 01 00 .. d9
30 00 01 0b 4d 31 35 32 01 23 11 aa 00 3c 01 00 .. 01
12 00 01 01 01 00 .. 01
13 00 01 19 25 10 00 10 00 20 00 20 00 40 00 40 00 80 00 80 00 dc 00 dc 00 dc 00 dc 00 .. 75
14 00 01 12 ff 00 00 04 ff 00 00 00 ff ff 00 ff ff ff 00 00 ff ff .. fb
15 00 01 02 04 02 .. 06
16 00 01 05 02 00 00 00 00 .. 02
17 00 01 05 05 00 00 08 00 .. 0d
```

The last byte of each reply is `sum(reply[4..=30]) & 0xff`, the same checksum
the app puts on requests. Decoded:

| Read | Values |
| --- | --- |
| Buttons (`0x11`) | left, right, middle, then the two side buttons as Ctrl+V (`80 01 19`) and Ctrl+C (`80 01 06`), and the top button as DPI loop |
| Polling rate | 1000 Hz |
| DPI | 5 stages, index 2 active: 800 / 1600 / 3200 / 6400 / 12000 |
| Stage colours | red, green (`04 ff 00`), blue, magenta, yellow, cyan |
| Lighting | mode 4, second byte `0x02` |
| Lift-off | `2`; both sensor flags off |
| Power | sleep 5, move wake-up 0, move lights-off 0, debounce 8 |

The live replies carry one more byte than the app's write builders send:
`0x11` has `len=0x12` where the `0x09` write uses `0x0f`, and `0x17` has
`len=5` where the `0x07` write uses 4. I'd want a capture of the Windows app
writing before trusting the write `len` bytes.

## Confirmed by capturing the official app, 2026-12-17 23:34-23:39 IST

The unmodified app ran under Wine 11.23 on Linux, talking to the real
receiver, and `usbmon` recorded the traffic. The vendor-channel-only capture
is in `docs/capture-official-app.txt`.

On the wire, frames are 32 bytes with no report-ID byte. Offsets below are
wire offsets: `[cmd, 00, 01, len, data[0..27], checksum]`, and the checksum is
`sum(data) & 0xff` in the last byte. Every write was answered with
`<cmd> 00 01 <len>` (status 0).

| Write | Captured frame (data part) | Matches the binary |
| --- | --- | --- |
| Polling rate 500 / 1000 Hz | `02 00 01 01 | 02` / `01` | yes |
| DPI | `03 00 01 26 | 00 15 | 10 00 10 00 | 20 00 20 00 | 40 00 40 00 | 80 00 80 00 | dc 00 dc 00 | dc 00 dc 00` | yes, including the leading `00` and `len=0x26` |
| DPI stage 1 = 900 | stage bytes `12 00 12 00` | yes (900 / 50 = 18) |
| DPI count 4 | `00 14` | yes |
| Stage colours | `04 00 01 12 | ff 00 00 | 00 ff 00 | 00 00 ff | ff 00 ff | ff ff 00 | ff ff 00` | yes, R G B |
| Button: key `A` | slot `80 00 04` | yes |
| Button: Ctrl+C / Ctrl+V | `80 01 06` / `80 01 19` | yes |
| Button: Volume + | `90 e9 00` | yes |
| Button map | `09 00 01 0f`, then six slots (18 bytes) despite `len=0x0f` | yes |
| Macro on key 4: `A` down, 48 ms, `A` up | `08 00 01 09 | 04 | 30 30 00 04 | b0 01 00 04` | yes |
| Button slot for that macro | `a0 24 01` | yes |

"Reset DPI" sends both `0x03` (index 1, count 5, default stages) and `0x04`
(default colours).

The `0xd2` event (DPI button on the mouse) has a third byte: the current
stage's register value. For example, `d2 25 40` is stage 2 of 5 at 3200 DPI.

Not captured, because the app shows no page for them on this model: `0x05`
lighting, `0x06` lift-off and sensor flags, `0x07` sleep, wake and debounce,
and `0x0e`. They stay binary-only and shouldn't be sent.

### A trap in the official app

The app never loads the button map from the mouse (it ignores the `0x11`
reply). It sends its own stored table in full on every button change, so a
fresh install silently overwrites any custom buttons. A Linux tool should read
`0x11` first and change only the slot the user edits.
