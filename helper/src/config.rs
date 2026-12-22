//! `get` and `set` commands for the mouse's settings.

use std::path::Path;

use crate::device::{Error as DeviceError, Session};
use crate::settings::{self as proto, BUTTONS, Dpi, Error as ProtoError, Rgb, STAGES, Slot};

pub const BUTTON_NAMES: [&str; BUTTONS] = [
    "left",
    "right",
    "middle",
    "side-back",
    "side-forward",
    "top",
];

pub enum Error {
    Device(DeviceError),
    Protocol(ProtoError),
    Usage(String),
    Asleep,
    Unverified(&'static str),
}

impl From<DeviceError> for Error {
    fn from(value: DeviceError) -> Self {
        Self::Device(value)
    }
}

impl From<ProtoError> for Error {
    fn from(value: ProtoError) -> Self {
        match value {
            ProtoError::Reply {
                cmd: proto::CMD_STATUS,
                status: 2,
            } => Self::Asleep,
            other => Self::Protocol(other),
        }
    }
}

struct Status {
    model: String,
    battery: u8,
    charging: bool,
}

pub struct Settings {
    status: Status,
    rate: u32,
    dpi: Dpi,
    colors: [Rgb; STAGES],
    buttons: [Slot; BUTTONS],
}

fn read(session: &mut Session, cmd: u8) -> Result<Vec<u8>, Error> {
    let reply = session.transact(&proto::read_frame(cmd))?;
    Ok(proto::reply_data(cmd, &reply)?.to_vec())
}

fn write(session: &mut Session, frame: &proto::Frame) -> Result<(), Error> {
    let reply = session.transact(frame)?;
    proto::reply_data(frame[0], &reply)?;
    Ok(())
}

fn read_status(session: &mut Session) -> Result<Status, Error> {
    let data = read(session, proto::CMD_STATUS)?;
    if data[10] != 1 {
        return Err(Error::Asleep);
    }
    Ok(Status {
        model: data[0..4]
            .iter()
            .filter(|b| b.is_ascii_alphanumeric())
            .map(|b| *b as char)
            .collect(),
        battery: data[9].min(100),
        charging: data[8] != 0,
    })
}

pub fn read_all(session: &mut Session) -> Result<Settings, Error> {
    let status = read_status(session)?;
    let rate = proto::decode_rate(&read(session, proto::CMD_READ_RATE)?)?;
    let dpi = proto::decode_dpi(&read(session, proto::CMD_READ_DPI)?);
    let colors = proto::decode_colors(&read(session, proto::CMD_READ_COLORS)?);
    let buttons = proto::decode_buttons(&read(session, proto::CMD_READ_BUTTONS)?);
    Ok(Settings {
        status,
        rate,
        dpi,
        colors,
        buttons,
    })
}

pub fn to_json(settings: &Settings) -> String {
    let list = |items: Vec<String>| format!("[{}]", items.join(","));
    let stages = list(settings.dpi.stages.iter().map(u32::to_string).collect());
    let colors = list(
        settings
            .colors
            .iter()
            .map(|[r, g, b]| format!("\"#{r:02x}{g:02x}{b:02x}\""))
            .collect(),
    );
    let buttons = list(
        settings
            .buttons
            .iter()
            .zip(BUTTON_NAMES)
            .map(|(slot, name)| {
                format!(
                    "{{\"button\":\"{name}\",\"action\":\"{}\"}}",
                    proto::describe_slot(*slot)
                )
            })
            .collect(),
    );
    format!(
        "{{\"awake\":true,\"model\":\"{}\",\"battery\":{},\"charging\":{},\"rate\":{},\
\"dpi\":{{\"active\":{},\"count\":{},\"stages\":{}}},\"colors\":{},\"buttons\":{}}}",
        settings.status.model,
        settings.status.battery,
        settings.status.charging,
        settings.rate,
        settings.dpi.active + 1,
        settings.dpi.count,
        stages,
        colors,
        buttons
    )
}

pub fn to_text(settings: &Settings) -> String {
    let mut out = format!(
        "Model {}  battery {}%{}\nPolling rate {} Hz\nDPI stages ({} enabled, stage {} active):\n",
        settings.status.model,
        settings.status.battery,
        if settings.status.charging {
            " (charging)"
        } else {
            ""
        },
        settings.rate,
        settings.dpi.count,
        settings.dpi.active + 1
    );
    for (index, (dpi, [r, g, b])) in settings.dpi.stages.iter().zip(settings.colors).enumerate() {
        out += &format!("  {}  {:>5}  #{r:02x}{g:02x}{b:02x}\n", index + 1, dpi);
    }
    out += "Buttons:\n";
    for (slot, name) in settings.buttons.iter().zip(BUTTON_NAMES) {
        out += &format!("  {name:<13} {}\n", proto::describe_slot(*slot));
    }
    out
}

fn parse_number<T: std::str::FromStr>(text: &str, what: &str) -> Result<T, Error> {
    text.parse()
        .map_err(|_| Error::Usage(format!("{what} must be a number, not {text}")))
}

fn parse_stage(text: &str) -> Result<usize, Error> {
    let stage: usize = parse_number(text, "stage")?;
    if !(1..=STAGES).contains(&stage) {
        return Err(Error::Usage(format!("stage must be 1-6, not {stage}")));
    }
    Ok(stage - 1)
}

fn parse_button(text: &str) -> Result<usize, Error> {
    BUTTON_NAMES
        .iter()
        .position(|name| *name == text)
        .ok_or_else(|| {
            Error::Usage(format!(
                "button must be one of {}, not {text}",
                BUTTON_NAMES.join(", ")
            ))
        })
}

fn parse_color(text: &str) -> Result<Rgb, Error> {
    let hex = text.strip_prefix('#').unwrap_or(text);
    let value = (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
        .ok_or_else(|| Error::Usage(format!("colour must look like #ff8800, not {text}")))?;
    Ok([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}

/// Runs `set <what> ...`: reads the current value, changes it, writes it back
/// and reads it again to confirm the mouse kept it.
pub fn set(path: &Path, args: &[String]) -> Result<(), Error> {
    let usage = || Error::Usage("see `leash --help` for the set commands".to_owned());
    let what = args.first().ok_or_else(usage)?.as_str();
    let mut session = Session::open(path)?;
    read_status(&mut session)?;
    match (what, &args[1..]) {
        ("rate", [hz]) => {
            let hz: u32 = parse_number(hz, "rate")?;
            write(&mut session, &proto::rate_frame(hz)?)?;
            let now = proto::decode_rate(&read(&mut session, proto::CMD_READ_RATE)?)?;
            (now == hz)
                .then_some(())
                .ok_or(Error::Unverified("polling rate"))
        }
        ("dpi", [stage, value]) => {
            let mut dpi = proto::decode_dpi(&read(&mut session, proto::CMD_READ_DPI)?);
            dpi.stages[parse_stage(stage)?] = proto::snap_dpi(parse_number(value, "DPI")?);
            write_dpi(&mut session, &dpi)
        }
        ("dpi-active", [stage]) => {
            let mut dpi = proto::decode_dpi(&read(&mut session, proto::CMD_READ_DPI)?);
            dpi.active = parse_stage(stage)? as u8;
            write_dpi(&mut session, &dpi)
        }
        ("dpi-count", [count]) => {
            let mut dpi = proto::decode_dpi(&read(&mut session, proto::CMD_READ_DPI)?);
            dpi.count = parse_number(count, "stage count")?;
            dpi.active = dpi.active.min(dpi.count.saturating_sub(1));
            write_dpi(&mut session, &dpi)
        }
        ("color", [stage, color]) => {
            let mut colors = proto::decode_colors(&read(&mut session, proto::CMD_READ_COLORS)?);
            colors[parse_stage(stage)?] = parse_color(color)?;
            write(&mut session, &proto::colors_frame(&colors))?;
            let now = proto::decode_colors(&read(&mut session, proto::CMD_READ_COLORS)?);
            (now == colors)
                .then_some(())
                .ok_or(Error::Unverified("colours"))
        }
        ("button", [button, action]) => {
            let mut slots = proto::decode_buttons(&read(&mut session, proto::CMD_READ_BUTTONS)?);
            slots[parse_button(button)?] = proto::parse_action(action)?;
            write(&mut session, &proto::buttons_frame(&slots))?;
            let now = proto::decode_buttons(&read(&mut session, proto::CMD_READ_BUTTONS)?);
            (now == slots)
                .then_some(())
                .ok_or(Error::Unverified("buttons"))
        }
        ("macro", [button, rest @ ..]) if !rest.is_empty() => {
            let index = parse_button(button)?;
            let steps = macro_steps(rest)?;
            let mut slots = proto::decode_buttons(&read(&mut session, proto::CMD_READ_BUTTONS)?);
            for frame in proto::macro_frames(index as u8, &steps)? {
                write(&mut session, &frame)?;
            }
            slots[index] = proto::macro_slot(index as u8);
            write(&mut session, &proto::buttons_frame(&slots))?;
            let now = proto::decode_buttons(&read(&mut session, proto::CMD_READ_BUTTONS)?);
            (now == slots)
                .then_some(())
                .ok_or(Error::Unverified("buttons"))
        }
        _ => Err(usage()),
    }
}

/// Turns `a b delay=120 c` into key presses; `delay=` sets the gap (ms)
/// after each following key down and key up, 30 ms until changed.
fn macro_steps(tokens: &[String]) -> Result<Vec<(proto::MacroEvent, u16)>, Error> {
    let mut delay = 30u16;
    let mut steps = Vec::new();
    for token in tokens {
        if let Some(ms) = token.strip_prefix("delay=") {
            delay = parse_number(ms, "delay")?;
            if !(1..=10_000).contains(&delay) {
                return Err(Error::Usage(format!(
                    "delay must be 1-10000 ms, not {delay}"
                )));
            }
            continue;
        }
        let usage = proto::parse_macro_key(token)?;
        steps.push((proto::MacroEvent::KeyDown(usage), delay));
        steps.push((proto::MacroEvent::KeyUp(usage), delay));
    }
    if steps.is_empty() {
        return Err(Error::Usage("a macro needs at least one key".to_owned()));
    }
    Ok(steps)
}

fn write_dpi(session: &mut Session, dpi: &Dpi) -> Result<(), Error> {
    write(session, &proto::dpi_frame(dpi)?)?;
    let now = proto::decode_dpi(&read(session, proto::CMD_READ_DPI)?);
    (now == *dpi).then_some(()).ok_or(Error::Unverified("DPI"))
}

pub fn get(path: &Path) -> Result<Settings, Error> {
    let mut session = Session::open(path)?;
    read_all(&mut session)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::MacroEvent::{KeyDown, KeyUp};

    fn tokens(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn macro_tokens_become_presses_with_delays() {
        let steps = macro_steps(&tokens("a delay=100 b")).ok().unwrap();
        assert_eq!(
            steps,
            vec![
                (KeyDown(0x04), 30),
                (KeyUp(0x04), 30),
                (KeyDown(0x05), 100),
                (KeyUp(0x05), 100)
            ]
        );
    }

    #[test]
    fn macro_tokens_reject_modifiers_and_bad_delays() {
        for bad in ["ctrl", "a delay=0", "delay=50", "a delay=x", "a+b"] {
            assert!(macro_steps(&tokens(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn custom_shortcuts_parse_and_name_back() {
        for chord in [
            "key:ctrl+shift+t",
            "key:super+f5",
            "key:alt+tab",
            "key:f13",
            "key:ctrl+alt+delete",
        ] {
            let slot = proto::parse_action(chord).unwrap();
            assert_eq!(proto::describe_slot(slot), chord);
        }
        assert_eq!(
            proto::parse_action("key:SHIFT+A").unwrap(),
            [0x80, 0x02, 0x04]
        );
    }

    #[test]
    fn colors_require_six_hex_digits_with_at_most_one_hash() {
        for valid in ["#01FFaa", "01ffaa"] {
            assert_eq!(parse_color(valid).ok(), Some([1, 255, 170]));
        }
        for invalid in [
            "+12345", "#+12345", "##ff8800", "fff", "#0123456", "#ffzz00",
        ] {
            assert!(
                matches!(parse_color(invalid), Err(Error::Usage(_))),
                "{invalid}"
            );
        }
    }
}
