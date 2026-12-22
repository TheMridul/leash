//! Settings protocol for the receiver's vendor interface.
//!
//! Every write this module can build was captured from the official Windows
//! app (see docs/PROTOCOL.md). Commands the app never sends
//! for this model (lighting, lift-off, power, factory reset) are deliberately
//! not representable here.

use crate::domain::{STAGES, dpi_selection};

pub const REPORT_LEN: usize = 32;
const DATA_LEN: usize = 27;

pub const CMD_STATUS: u8 = 0x30;
pub const CMD_READ_BUTTONS: u8 = 0x11;
pub const CMD_READ_RATE: u8 = 0x12;
pub const CMD_READ_DPI: u8 = 0x13;
pub const CMD_READ_COLORS: u8 = 0x14;
const CMD_WRITE_RATE: u8 = 0x02;
const CMD_WRITE_DPI: u8 = 0x03;
const CMD_WRITE_COLORS: u8 = 0x04;
const CMD_WRITE_MACRO: u8 = 0x08;
const CMD_WRITE_BUTTONS: u8 = 0x09;

pub const BUTTONS: usize = 6;
pub const DPI_MIN: u32 = 50;
pub const DPI_MAX: u32 = 12000;

/// A frame as it goes on the wire, without the hidraw report-ID byte.
pub type Frame = [u8; REPORT_LEN];

/// The fixed data area of a complete reply, including padding.
pub type Payload = [u8; DATA_LEN];

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    Reply { cmd: u8, status: u8 },
    Malformed(&'static str),
    Invalid(String),
}

fn checksum(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte))
}

fn write_frame(cmd: u8, seq: u8, len: u8, data: &[u8]) -> Frame {
    assert!(data.len() <= DATA_LEN);
    let mut frame = [0u8; REPORT_LEN];
    frame[0] = cmd;
    frame[2] = seq;
    frame[3] = len;
    frame[4..4 + data.len()].copy_from_slice(data);
    frame[REPORT_LEN - 1] = checksum(&frame[4..REPORT_LEN - 1]);
    frame
}

/// The query the app sends for every read: the command byte, then zeros.
pub fn read_frame(cmd: u8) -> Frame {
    let mut frame = [0u8; REPORT_LEN];
    frame[0] = cmd;
    frame
}

/// Checks a reply to `cmd` and returns its data bytes.
pub fn reply_data(cmd: u8, reply: &[u8]) -> Result<Payload, Error> {
    if reply.len() != REPORT_LEN || reply[0] != cmd {
        return Err(Error::Malformed("reply does not match the command"));
    }
    if reply[1] != 0 {
        return Err(Error::Reply {
            cmd,
            status: reply[1],
        });
    }
    let mut data = [0; DATA_LEN];
    data.copy_from_slice(&reply[4..REPORT_LEN - 1]);
    Ok(data)
}

// ---- polling rate -------------------------------------------------------

const RATES: [(u32, u8); 4] = [(125, 0x08), (250, 0x04), (500, 0x02), (1000, 0x01)];

pub fn rate_frame(hz: u32) -> Result<Frame, Error> {
    let code = RATES
        .iter()
        .find(|(rate, _)| *rate == hz)
        .map(|(_, code)| *code)
        .ok_or_else(|| {
            Error::Invalid(format!(
                "polling rate must be 125, 250, 500 or 1000, not {hz}"
            ))
        })?;
    Ok(write_frame(CMD_WRITE_RATE, 1, 1, &[code]))
}

pub fn decode_rate(data: &Payload) -> Result<u32, Error> {
    RATES
        .iter()
        .find(|(_, code)| *code == data[0])
        .map(|(rate, _)| *rate)
        .ok_or(Error::Malformed("unknown polling rate code"))
}

// ---- DPI ----------------------------------------------------------------

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Dpi {
    /// Zero-based active stage.
    pub active: u8,
    /// Number of stages the DPI button cycles through (1..=6).
    pub count: u8,
    pub stages: [u32; STAGES],
}

/// Sensor 0x11 register value, as the app computes it (0x41f540).
fn dpi_to_register(dpi: u32) -> u16 {
    let value = if dpi <= 10_000 {
        dpi / 50
    } else if dpi < 13_000 {
        200 + (dpi - 10_000) / 100
    } else {
        221 + (dpi - 13_000) / 1000
    };
    value as u16
}

fn register_to_dpi(register: u16) -> u32 {
    let register = u32::from(register);
    if register <= 200 {
        register * 50
    } else if register <= 220 {
        10_000 + (register - 200) * 100
    } else {
        13_000 + (register - 221) * 1000
    }
}

/// Rounds a requested DPI to a value the sensor can hold.
pub fn snap_dpi(dpi: u32) -> u32 {
    register_to_dpi(dpi_to_register(dpi.clamp(DPI_MIN, DPI_MAX)))
}

impl Dpi {
    pub fn validate(&self) -> Result<(), Error> {
        if !(1..=STAGES as u8).contains(&self.count) {
            return Err(Error::Invalid(format!(
                "stage count must be 1-6, not {}",
                self.count
            )));
        }
        if self.active >= self.count {
            return Err(Error::Invalid(format!(
                "active stage {} is outside the {} enabled stages",
                self.active + 1,
                self.count
            )));
        }
        for dpi in self.stages {
            if !(DPI_MIN..=DPI_MAX).contains(&dpi) {
                return Err(Error::Invalid(format!(
                    "DPI must be {DPI_MIN}-{DPI_MAX}, not {dpi}"
                )));
            }
        }
        Ok(())
    }
}

pub fn dpi_frame(dpi: &Dpi) -> Result<Frame, Error> {
    dpi.validate()?;
    let mut data = [0u8; 2 + 4 * STAGES];
    data[1] = (dpi.active << 4) | dpi.count;
    for (index, value) in dpi.stages.iter().enumerate() {
        let [lo, hi] = dpi_to_register(*value).to_le_bytes();
        data[2 + 4 * index..6 + 4 * index].copy_from_slice(&[lo, hi, lo, hi]);
    }
    // The app sends len 0x26 here, not the real length. Copy it exactly.
    Ok(write_frame(CMD_WRITE_DPI, 1, 0x26, &data))
}

pub fn decode_dpi(data: &Payload) -> Result<Dpi, Error> {
    let (active, count) =
        dpi_selection(data[0]).ok_or(Error::Malformed("invalid DPI stage selection"))?;
    let mut stages = [0u32; STAGES];
    for (index, stage) in stages.iter_mut().enumerate() {
        let at = 1 + 4 * index;
        *stage = register_to_dpi(u16::from_le_bytes([data[at], data[at + 1]]));
    }
    Ok(Dpi {
        active,
        count,
        stages,
    })
}

// ---- DPI stage colours ---------------------------------------------------

pub type Rgb = [u8; 3];

pub fn colors_frame(colors: &[Rgb; STAGES]) -> Frame {
    let mut data = [0u8; 3 * STAGES];
    for (index, rgb) in colors.iter().enumerate() {
        data[3 * index..3 * index + 3].copy_from_slice(rgb);
    }
    write_frame(CMD_WRITE_COLORS, 1, 0x12, &data)
}

pub fn decode_colors(data: &Payload) -> [Rgb; STAGES] {
    let mut colors = [[0u8; 3]; STAGES];
    for (index, rgb) in colors.iter_mut().enumerate() {
        rgb.copy_from_slice(&data[3 * index..3 * index + 3]);
    }
    colors
}

// ---- buttons --------------------------------------------------------------

pub type Slot = [u8; 3];

#[cfg(test)]
pub const DEFAULT_BUTTONS: [Slot; BUTTONS] = [
    [0x20, 0x01, 0x00],
    [0x20, 0x02, 0x00],
    [0x20, 0x04, 0x00],
    [0x20, 0x08, 0x00],
    [0x20, 0x10, 0x00],
    [0x50, 0x01, 0x00],
];

const MOUSE_ACTIONS: [(&str, u8); 5] = [
    ("left", 0x01),
    ("right", 0x02),
    ("middle", 0x04),
    ("back", 0x08),
    ("forward", 0x10),
];

const MEDIA_ACTIONS: [(&str, u16); 14] = [
    ("volume-up", 0xe9),
    ("volume-down", 0xea),
    ("mute", 0xe2),
    ("play-pause", 0xcd),
    ("next", 0xb5),
    ("previous", 0xb6),
    ("stop", 0xb7),
    ("player", 0x183),
    ("brightness-up", 0x6f),
    ("brightness-down", 0x70),
    ("calculator", 0x192),
    ("my-computer", 0x194),
    ("browser", 0x223),
    ("mail", 0x18a),
];

const MODIFIERS: [(&str, u8); 4] = [
    ("ctrl", 0x01),
    ("shift", 0x02),
    ("alt", 0x04),
    ("super", 0x08),
];

/// Standard HID keyboard usages for the keys a button can send.
fn key_usage(name: &str) -> Option<u8> {
    let name = name.to_ascii_lowercase();
    let bytes = name.as_bytes();
    if bytes.len() == 1 && bytes[0].is_ascii_lowercase() {
        return Some(0x04 + (bytes[0] - b'a'));
    }
    if bytes.len() == 1 && bytes[0].is_ascii_digit() {
        return Some(if bytes[0] == b'0' {
            0x27
        } else {
            0x1e + (bytes[0] - b'1')
        });
    }
    if let Some(number) = name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        return match number {
            1..=12 => Some(0x3a + number - 1),
            13..=24 => Some(0x68 + number - 13),
            _ => None,
        };
    }
    let usage = match name.as_str() {
        "enter" => 0x28,
        "escape" | "esc" => 0x29,
        "backspace" => 0x2a,
        "tab" => 0x2b,
        "space" => 0x2c,
        "minus" => 0x2d,
        "equal" => 0x2e,
        "printscreen" => 0x46,
        "insert" => 0x49,
        "home" => 0x4a,
        "pageup" => 0x4b,
        "delete" => 0x4c,
        "end" => 0x4d,
        "pagedown" => 0x4e,
        "right" => 0x4f,
        "left" => 0x50,
        "down" => 0x51,
        "up" => 0x52,
        _ => return None,
    };
    Some(usage)
}

fn key_name(usage: u8) -> Option<String> {
    let name = match usage {
        0x04..=0x1d => ((b'a' + usage - 0x04) as char).to_string(),
        0x1e..=0x26 => ((b'1' + usage - 0x1e) as char).to_string(),
        0x27 => "0".to_owned(),
        0x3a..=0x45 => format!("f{}", usage - 0x3a + 1),
        0x68..=0x73 => format!("f{}", usage - 0x68 + 13),
        _ => {
            let fixed = [
                (0x28, "enter"),
                (0x29, "escape"),
                (0x2a, "backspace"),
                (0x2b, "tab"),
                (0x2c, "space"),
                (0x2d, "minus"),
                (0x2e, "equal"),
                (0x46, "printscreen"),
                (0x49, "insert"),
                (0x4a, "home"),
                (0x4b, "pageup"),
                (0x4c, "delete"),
                (0x4d, "end"),
                (0x4e, "pagedown"),
                (0x4f, "right"),
                (0x50, "left"),
                (0x51, "down"),
                (0x52, "up"),
            ];
            return fixed
                .iter()
                .find(|(u, _)| *u == usage)
                .map(|(_, n)| (*n).to_owned());
        }
    };
    Some(name)
}

/// Parses an action such as `back`, `dpi-loop`, `volume-up` or `key:ctrl+c`.
pub fn parse_action(action: &str) -> Result<Slot, Error> {
    if let Some((_, code)) = MOUSE_ACTIONS.iter().find(|(name, _)| *name == action) {
        return Ok([0x20, *code, 0x00]);
    }
    if action == "dpi-loop" {
        return Ok([0x50, 0x01, 0x00]);
    }
    if let Some((_, usage)) = MEDIA_ACTIONS.iter().find(|(name, _)| *name == action) {
        let [lo, hi] = usage.to_le_bytes();
        return Ok([0x90, lo, hi]);
    }
    if let Some(chord) = action.strip_prefix("key:") {
        let mut mask = 0u8;
        let mut key = None;
        for part in chord.split('+') {
            if let Some((_, bit)) = MODIFIERS
                .iter()
                .find(|(name, _)| part.eq_ignore_ascii_case(name))
            {
                mask |= bit;
            } else if key.is_none() {
                key = Some(
                    key_usage(part)
                        .ok_or_else(|| Error::Invalid(format!("unknown key: {part}")))?,
                );
            } else {
                return Err(Error::Invalid(format!("more than one key in {chord}")));
            }
        }
        let key = key.ok_or_else(|| Error::Invalid(format!("no key in {chord}")))?;
        return Ok([0x80, mask, key]);
    }
    Err(Error::Invalid(format!("unknown action: {action}")))
}

/// Names a slot for display; slots this module can't build show as raw hex.
pub fn describe_slot(slot: Slot) -> String {
    match slot {
        [0x20, code, 0x00] => {
            if let Some((name, _)) = MOUSE_ACTIONS.iter().find(|(_, c)| *c == code) {
                return (*name).to_owned();
            }
        }
        [0x50, 0x01, 0x00] => return "dpi-loop".to_owned(),
        [0x90, lo, hi] => {
            let usage = u16::from_le_bytes([lo, hi]);
            if let Some((name, _)) = MEDIA_ACTIONS.iter().find(|(_, u)| *u == usage) {
                return (*name).to_owned();
            }
        }
        [0x80, mask, usage] => {
            if let Some(key) = key_name(usage) {
                let mut parts: Vec<String> = MODIFIERS
                    .iter()
                    .filter(|(_, bit)| mask & bit != 0)
                    .map(|(name, _)| (*name).to_owned())
                    .collect();
                if mask & !0x0f == 0 {
                    parts.push(key);
                    return format!("key:{}", parts.join("+"));
                }
            }
        }
        [0xa0, _, _] => return "macro".to_owned(),
        _ => {}
    }
    format!("raw:{:02x}{:02x}{:02x}", slot[0], slot[1], slot[2])
}

pub fn decode_buttons(data: &Payload) -> [Slot; BUTTONS] {
    let mut slots = [[0u8; 3]; BUTTONS];
    for (index, slot) in slots.iter_mut().enumerate() {
        slot.copy_from_slice(&data[3 * index..3 * index + 3]);
    }
    slots
}

pub fn buttons_frame(slots: &[Slot; BUTTONS]) -> Frame {
    let mut data = [0u8; 3 * BUTTONS];
    for (index, slot) in slots.iter().enumerate() {
        data[3 * index..3 * index + 3].copy_from_slice(slot);
    }
    // The app sends len 0x0f although the table is 18 bytes. Copy it exactly.
    write_frame(CMD_WRITE_BUTTONS, 1, 0x0f, &data)
}

// ---- macros ---------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacroEvent {
    KeyDown(u8),
    KeyUp(u8),
}

/// One `(event, delay after it in ms)` pair per step.
pub fn macro_frames(button: u8, steps: &[(MacroEvent, u16)]) -> Result<Vec<Frame>, Error> {
    if usize::from(button) >= BUTTONS {
        return Err(Error::Invalid(format!("button must be 0-5, not {button}")));
    }
    if steps.is_empty() || steps.len() > 200 {
        return Err(Error::Invalid("a macro needs 1-200 events".to_owned()));
    }
    let mut payload = vec![button];
    for (event, delay) in steps {
        let (kind, code) = match event {
            MacroEvent::KeyDown(usage) => (0x30, *usage),
            MacroEvent::KeyUp(usage) => (0xb0, *usage),
        };
        let [lo, hi] = (*delay).max(1).to_le_bytes();
        payload.extend_from_slice(&[kind, lo, hi, code]);
    }
    let chunks: Vec<&[u8]> = payload.chunks(DATA_LEN).collect();
    let total = chunks.len();
    if total > 15 {
        return Err(Error::Invalid("macro is too long".to_owned()));
    }
    Ok(chunks
        .iter()
        .enumerate()
        .map(|(seq, chunk)| {
            write_frame(
                CMD_WRITE_MACRO,
                ((seq as u8) << 4) | total as u8,
                chunk.len() as u8,
                chunk,
            )
        })
        .collect())
}

/// The button slot that plays the macro once per press.
pub fn macro_slot(button: u8) -> Slot {
    [0xa0, button | 0x20, 0x01]
}

pub fn parse_macro_key(name: &str) -> Result<u8, Error> {
    key_usage(name).ok_or_else(|| Error::Invalid(format!("unknown key: {name}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Frame {
        let mut frame = [0u8; REPORT_LEN];
        for (index, byte) in frame.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[2 * index..2 * index + 2], 16).unwrap();
        }
        frame
    }

    // Frames below are copied from captures/official-app-2026-12-17.txt.

    #[test]
    fn rate_frames_match_the_official_app() {
        assert_eq!(
            rate_frame(500).unwrap(),
            hex("0200010102000000000000000000000000000000000000000000000000000002")
        );
        assert_eq!(
            rate_frame(1000).unwrap(),
            hex("0200010101000000000000000000000000000000000000000000000000000001")
        );
        assert!(rate_frame(8000).is_err());
    }

    #[test]
    fn dpi_frames_match_the_official_app() {
        let stock = Dpi {
            active: 1,
            count: 5,
            stages: [800, 1600, 3200, 6400, 12000, 12000],
        };
        assert_eq!(
            dpi_frame(&stock).unwrap(),
            hex("03000126001510001000200020004000400080008000dc00dc00dc00dc000065")
        );
        let edited = Dpi {
            active: 0,
            count: 5,
            stages: [900, 1600, 3200, 6400, 12000, 12000],
        };
        assert_eq!(
            dpi_frame(&edited).unwrap(),
            hex("03000126000512001200200020004000400080008000dc00dc00dc00dc000059")
        );
        let four = Dpi {
            active: 0,
            count: 4,
            ..edited
        };
        assert_eq!(
            dpi_frame(&four).unwrap(),
            hex("03000126000412001200200020004000400080008000dc00dc00dc00dc000058")
        );
    }

    #[test]
    fn dpi_reply_decodes() {
        let reply = hex("130001192510001000200020004000400080008000dc00dc00dc00dc00000075");
        let dpi = decode_dpi(&reply_data(CMD_READ_DPI, &reply).unwrap()).unwrap();
        assert_eq!(
            dpi,
            Dpi {
                active: 2,
                count: 5,
                stages: [800, 1600, 3200, 6400, 12000, 12000]
            }
        );
    }

    #[test]
    fn dpi_round_trips_through_the_sensor_encoding() {
        assert_eq!(snap_dpi(825), 800);
        assert_eq!(snap_dpi(10_150), 10_100);
        assert_eq!(snap_dpi(12_000), 12_000);
        assert_eq!(snap_dpi(20), 50);
        assert!(
            dpi_frame(&Dpi {
                active: 5,
                count: 5,
                stages: [800; 6]
            })
            .is_err()
        );
        assert!(
            dpi_frame(&Dpi {
                active: 0,
                count: 5,
                stages: [13_000; 6]
            })
            .is_err()
        );
    }

    #[test]
    fn color_frames_match_the_official_app() {
        let stock = [
            [0xff, 0, 0],
            [0, 0xff, 0],
            [0, 0, 0xff],
            [0xff, 0, 0xff],
            [0xff, 0xff, 0],
            [0xff, 0xff, 0],
        ];
        assert_eq!(
            colors_frame(&stock),
            hex("04000112ff000000ff000000ffff00ffffff00ffff00000000000000000000f7")
        );
        let reply = hex("14000112ff000004ff000000ffff00ffffff0000ffff000000000000000000fb");
        let colors = decode_colors(&reply_data(CMD_READ_COLORS, &reply).unwrap());
        assert_eq!(colors[1], [0x04, 0xff, 0x00]);
        assert_eq!(colors[5], [0x00, 0xff, 0xff]);
    }

    #[test]
    fn button_frames_match_the_official_app() {
        assert_eq!(
            buttons_frame(&DEFAULT_BUTTONS),
            hex("0900010f20010020020020040020080020100050010000000000000000000010")
        );
        let mut slots = DEFAULT_BUTTONS;
        slots[4] = parse_action("key:a").unwrap();
        assert_eq!(
            buttons_frame(&slots),
            hex("0900010f20010020020020040020080080000450010000000000000000000064")
        );
        slots[4] = parse_action("volume-up").unwrap();
        assert_eq!(
            buttons_frame(&slots),
            hex("0900010f20010020020020040020080090e90050010000000000000000000059")
        );
        slots[3] = parse_action("key:ctrl+v").unwrap();
        slots[4] = parse_action("key:ctrl+c").unwrap();
        assert_eq!(
            buttons_frame(&slots),
            hex("0900010f200100200200200400800119800106500100000000000000000000d9")
        );
    }

    #[test]
    fn button_reply_decodes_and_names_slots() {
        let reply = hex("11000112200100200200200400800119800106500100000000000000000000d9");
        let slots = decode_buttons(&reply_data(CMD_READ_BUTTONS, &reply).unwrap());
        let names: Vec<String> = slots.iter().map(|slot| describe_slot(*slot)).collect();
        assert_eq!(
            names,
            [
                "left",
                "right",
                "middle",
                "key:ctrl+v",
                "key:ctrl+c",
                "dpi-loop"
            ]
        );
        assert_eq!(describe_slot([0x60, 0x00, 0x00]), "raw:600000");
        assert_eq!(describe_slot([0xa0, 0x24, 0x01]), "macro");
    }

    #[test]
    fn unconfirmed_actions_are_rejected() {
        for action in [
            "dpi-up",
            "dpi-down",
            "disable",
            "key:",
            "key:ctrl",
            "key:hyper+a",
            "lighting",
        ] {
            assert!(parse_action(action).is_err(), "{action}");
        }
    }

    #[test]
    fn macro_frames_match_the_official_app() {
        let frames = macro_frames(
            4,
            &[
                (MacroEvent::KeyDown(0x04), 48),
                (MacroEvent::KeyUp(0x04), 0),
            ],
        )
        .unwrap();
        assert_eq!(
            frames,
            vec![hex(
                "080001090430300004b00100040000000000000000000000000000000000001d"
            )]
        );
        assert_eq!(macro_slot(4), [0xa0, 0x24, 0x01]);
    }

    #[test]
    fn long_macros_split_into_numbered_packets() {
        let steps: Vec<(MacroEvent, u16)> = (0..8)
            .map(|i| (MacroEvent::KeyDown(0x04 + i), 10))
            .collect();
        let frames = macro_frames(0, &steps).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[0][2], frames[0][3]), (0x02, 27));
        assert_eq!((frames[1][2], frames[1][3]), (0x12, 33 - 27));
    }

    #[test]
    fn failed_reply_is_an_error() {
        let asleep = hex("3002000000000000000000000000000000000000000000000000000000000000");
        assert_eq!(
            reply_data(CMD_STATUS, &asleep),
            Err(Error::Reply {
                cmd: 0x30,
                status: 2
            })
        );
    }

    use proptest::prelude::*;

    #[test]
    fn queries_are_zero_padded_and_reply_commands_must_match() {
        for cmd in [
            CMD_STATUS,
            CMD_READ_BUTTONS,
            CMD_READ_RATE,
            CMD_READ_DPI,
            CMD_READ_COLORS,
        ] {
            let query = read_frame(cmd);
            assert_eq!(query[0], cmd);
            assert_eq!(&query[1..], &[0; 31]);
            assert!(matches!(
                reply_data(cmd + 1, &query),
                Err(Error::Malformed(_))
            ));
        }
    }

    #[test]
    fn all_named_actions_and_supported_keys_round_trip() {
        for action in MOUSE_ACTIONS
            .iter()
            .map(|a| a.0)
            .chain(MEDIA_ACTIONS.iter().map(|a| a.0))
            .chain(["dpi-loop"])
        {
            assert_eq!(describe_slot(parse_action(action).unwrap()), action);
        }
        for usage in 0..=255 {
            if let Some(name) = key_name(usage) {
                assert_eq!(parse_macro_key(&name), Ok(usage));
                let slot = [0x80, 0x0f, usage];
                assert_eq!(parse_action(&describe_slot(slot)), Ok(slot));
            }
        }
        for bad in ["key:a+b", "key:f0", "key:f25", "key:ctrl+", "key:ctrl++a"] {
            assert!(parse_action(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn macros_must_fit_the_four_bit_packet_count() {
        let step = (MacroEvent::KeyDown(4), 1);
        assert!(macro_frames(6, &[step]).is_err());
        assert!(macro_frames(0, &[]).is_err());
        // One button byte and 101 four-byte events fill exactly 15 packets.
        let frames = macro_frames(5, &[step; 101]).unwrap();
        assert_eq!(frames.len(), 15);
        assert_eq!(frames[14][2..4], [0xef, 27]);
        assert!(macro_frames(5, &[step; 102]).is_err());
    }

    proptest! {
        #[test]
        fn replies_require_a_complete_matching_success_frame(
            cmd: u8, status: u8, mut reply in any::<Frame>(),
            bytes in prop::collection::vec(any::<u8>(), 0..70),
        ) {
            if bytes.len() != REPORT_LEN {
                prop_assert!(reply_data(cmd, &bytes).is_err());
            }
            reply[0] = cmd;
            reply[1] = status;
            if status != 0 {
                prop_assert_eq!(reply_data(cmd, &reply), Err(Error::Reply { cmd, status }));
            }
            reply[1] = 0;
            prop_assert_eq!(reply_data(cmd, &reply).unwrap(), &reply[4..31]);
            prop_assert!(reply_data(!cmd, &reply).is_err());
        }

        #[test]
        fn rate_codes_are_exact(data in any::<Payload>()) {
            match data[0] {
                1 | 2 | 4 | 8 => {
                    let hz = decode_rate(&data).unwrap();
                    prop_assert_eq!(hz, 1000 / u32::from(data[0]));
                    prop_assert_eq!(rate_frame(hz).unwrap()[4], data[0]);
                }
                _ => prop_assert!(decode_rate(&data).is_err()),
            }
        }

        #[test]
        fn arbitrary_dpi_replies_require_an_enabled_stage(data in any::<Payload>()) {
            let count = data[0] % 16;
            let index = data[0] / 16;
            let decoded = decode_dpi(&data);
            prop_assert_eq!(decoded.is_ok(), index < count && count <= 6);
            if let Ok(dpi) = decoded {
                prop_assert_eq!((dpi.active, dpi.count), (index, count));
                for (i, value) in dpi.stages.iter().enumerate() {
                    let register = u16::from_le_bytes([data[1 + 4*i], data[2 + 4*i]]);
                    prop_assert_eq!(*value, register_to_dpi(register));
                }
            }
        }

        #[test]
        fn dpi_writes_round_trip_in_read_layout(
            count in 1u8..=6, index: u8,
            requested in prop::array::uniform6(0u32..=15_000),
        ) {
            let dpi = Dpi { active: index % count, count, stages: requested.map(snap_dpi) };
            let frame = dpi_frame(&dpi).unwrap();
            // A read reply omits the reserved byte at the start of a write.
            let mut data = [0; DATA_LEN];
            data[..25].copy_from_slice(&frame[5..30]);
            prop_assert_eq!(decode_dpi(&data), Ok(dpi));
            for pair in frame[6..30].as_chunks::<4>().0 {
                prop_assert_eq!(&pair[..2], &pair[2..]);
            }
        }

        #[test]
        fn arbitrary_tables_preserve_every_slot_and_ignore_padding(data in any::<Payload>()) {
            let slots = decode_buttons(&data);
            let colors = decode_colors(&data);
            for frame in [buttons_frame(&slots), colors_frame(&colors)] {
                prop_assert_eq!(&frame[4..22], &data[..18]);
                prop_assert_eq!(&frame[22..31], &[0; 9]);
                prop_assert_eq!(frame[31], data[..18].iter().copied().map(u16::from).sum::<u16>() as u8);
            }
            for slot in slots {
                let name = describe_slot(slot);
                if name.starts_with("raw:") {
                    prop_assert_eq!(name, format!("raw:{:02x}{:02x}{:02x}", slot[0], slot[1], slot[2]));
                } else if name != "macro" {
                    prop_assert_eq!(parse_action(&name), Ok(slot));
                }
            }
        }
    }
}
