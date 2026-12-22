//! `get` and `set` commands for the mouse's settings.

use std::path::Path;

use crate::device::{Error as DeviceError, Session};
use crate::domain::STAGES;
use crate::settings::{self as proto, BUTTONS, Dpi, Error as ProtoError, Rgb, Slot};

pub const BUTTON_NAMES: [&str; BUTTONS] = [
    "left",
    "right",
    "middle",
    "side-back",
    "side-forward",
    "top",
];

#[derive(Debug)]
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

trait Exchange {
    fn transact(&mut self, frame: &proto::Frame) -> Result<proto::Frame, DeviceError>;
}

impl Exchange for Session {
    fn transact(&mut self, frame: &proto::Frame) -> Result<proto::Frame, DeviceError> {
        Session::transact(self, frame)
    }
}

fn read(session: &mut impl Exchange, cmd: u8) -> Result<proto::Payload, Error> {
    let reply = session.transact(&proto::read_frame(cmd))?;
    Ok(proto::reply_data(cmd, &reply)?)
}

fn write(session: &mut impl Exchange, frame: &proto::Frame) -> Result<(), Error> {
    let reply = session.transact(frame)?;
    proto::reply_data(frame[0], &reply)?;
    Ok(())
}

fn read_status(session: &mut impl Exchange) -> Result<Status, Error> {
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

fn read_all(session: &mut impl Exchange) -> Result<Settings, Error> {
    let status = read_status(session)?;
    let rate = proto::decode_rate(&read(session, proto::CMD_READ_RATE)?)?;
    let dpi = proto::decode_dpi(&read(session, proto::CMD_READ_DPI)?)?;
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

fn usage() -> Error {
    Error::Usage("see `leash --help` for the set commands".to_owned())
}

/// Runs `set <what> ...`: reads the current value, changes it, writes it back
/// and reads it again to confirm the mouse kept it.
pub fn set(path: &Path, args: &[String]) -> Result<(), Error> {
    let what = args.first().ok_or_else(usage)?.as_str();
    let mut session = Session::open(path)?;
    set_value(&mut session, what, &args[1..])
}

fn set_value(session: &mut impl Exchange, what: &str, args: &[String]) -> Result<(), Error> {
    read_status(session)?;
    match (what, args) {
        ("rate", [hz]) => {
            let hz: u32 = parse_number(hz, "rate")?;
            write(session, &proto::rate_frame(hz)?)?;
            let now = proto::decode_rate(&read(session, proto::CMD_READ_RATE)?)?;
            (now == hz)
                .then_some(())
                .ok_or(Error::Unverified("polling rate"))
        }
        ("dpi", [stage, value]) => {
            let mut dpi = proto::decode_dpi(&read(session, proto::CMD_READ_DPI)?)?;
            dpi.stages[parse_stage(stage)?] = proto::snap_dpi(parse_number(value, "DPI")?);
            write_dpi(session, &dpi)
        }
        ("dpi-active", [stage]) => {
            let mut dpi = proto::decode_dpi(&read(session, proto::CMD_READ_DPI)?)?;
            dpi.active = parse_stage(stage)? as u8;
            write_dpi(session, &dpi)
        }
        ("dpi-count", [count]) => {
            let mut dpi = proto::decode_dpi(&read(session, proto::CMD_READ_DPI)?)?;
            dpi.count = parse_number(count, "stage count")?;
            dpi.active = dpi.active.min(dpi.count.saturating_sub(1));
            write_dpi(session, &dpi)
        }
        ("color", [stage, color]) => {
            let mut colors = proto::decode_colors(&read(session, proto::CMD_READ_COLORS)?);
            colors[parse_stage(stage)?] = parse_color(color)?;
            write(session, &proto::colors_frame(&colors))?;
            let now = proto::decode_colors(&read(session, proto::CMD_READ_COLORS)?);
            (now == colors)
                .then_some(())
                .ok_or(Error::Unverified("colours"))
        }
        ("button", [button, action]) => {
            let mut slots = proto::decode_buttons(&read(session, proto::CMD_READ_BUTTONS)?);
            slots[parse_button(button)?] = proto::parse_action(action)?;
            write(session, &proto::buttons_frame(&slots))?;
            let now = proto::decode_buttons(&read(session, proto::CMD_READ_BUTTONS)?);
            (now == slots)
                .then_some(())
                .ok_or(Error::Unverified("buttons"))
        }
        ("macro", [button, rest @ ..]) if !rest.is_empty() => {
            let index = parse_button(button)?;
            let steps = macro_steps(rest)?;
            let mut slots = proto::decode_buttons(&read(session, proto::CMD_READ_BUTTONS)?);
            for frame in proto::macro_frames(index as u8, &steps)? {
                write(session, &frame)?;
            }
            slots[index] = proto::macro_slot(index as u8);
            write(session, &proto::buttons_frame(&slots))?;
            let now = proto::decode_buttons(&read(session, proto::CMD_READ_BUTTONS)?);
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

fn write_dpi(session: &mut impl Exchange, dpi: &Dpi) -> Result<(), Error> {
    write(session, &proto::dpi_frame(dpi)?)?;
    let now = proto::decode_dpi(&read(session, proto::CMD_READ_DPI)?)?;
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
        let steps = macro_steps(&tokens("a delay=100 b")).unwrap();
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

    use proptest::prelude::*;
    use proto::{
        CMD_READ_BUTTONS, CMD_READ_COLORS, CMD_READ_DPI, CMD_READ_RATE, CMD_STATUS,
        DEFAULT_BUTTONS, Frame, read_frame,
    };
    use std::collections::VecDeque;

    struct Receiver {
        replies: VecDeque<Frame>,
        sent: Vec<Frame>,
    }

    impl Receiver {
        fn new(replies: impl IntoIterator<Item = Frame>) -> Self {
            Self {
                replies: replies.into_iter().collect(),
                sent: Vec::new(),
            }
        }

        fn set(&mut self, command: &str) -> Result<(), Error> {
            let args = tokens(command);
            set_value(self, &args[0], &args[1..])
        }
    }

    impl Exchange for Receiver {
        fn transact(&mut self, frame: &Frame) -> Result<Frame, DeviceError> {
            self.sent.push(*frame);
            Ok(self.replies.pop_front().expect("unexpected request"))
        }
    }

    fn reply(cmd: u8, data: &[u8]) -> Frame {
        let mut frame = read_frame(cmd);
        frame[2] = 1;
        frame[3] = data.len() as u8;
        frame[4..4 + data.len()].copy_from_slice(data);
        frame
    }

    fn awake() -> Frame {
        reply(CMD_STATUS, b"M152\x01\x23\x11\xaa\x01\x3c\x01")
    }

    fn dpi_reply(dpi: &Dpi) -> Frame {
        reply(CMD_READ_DPI, &proto::dpi_frame(dpi).unwrap()[5..30])
    }

    fn stock_dpi() -> Dpi {
        Dpi {
            active: 2,
            count: 5,
            stages: [800, 1600, 3200, 6400, 12000, 12000],
        }
    }

    #[test]
    fn get_returns_the_widget_schema_and_one_based_text() {
        let mut receiver = Receiver::new([
            awake(),
            reply(CMD_READ_RATE, &[2]),
            dpi_reply(&stock_dpi()),
            reply(CMD_READ_COLORS, &[0x0a, 0x01, 0xff].repeat(6)),
            reply(CMD_READ_BUTTONS, &DEFAULT_BUTTONS.concat()),
        ]);
        let settings = read_all(&mut receiver).unwrap();
        assert_eq!(
            receiver.sent,
            [
                CMD_STATUS,
                CMD_READ_RATE,
                CMD_READ_DPI,
                CMD_READ_COLORS,
                CMD_READ_BUTTONS
            ]
            .map(read_frame)
        );
        let json: serde_json::Value = serde_json::from_str(&to_json(&settings)).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "awake": true, "model": "M152", "battery": 60, "charging": true, "rate": 500,
                "dpi": {"active": 3, "count": 5, "stages": [800, 1600, 3200, 6400, 12000, 12000]},
                "colors": vec!["#0a01ff"; 6],
                "buttons": [
                    {"button":"left", "action":"left"}, {"button":"right", "action":"right"},
                    {"button":"middle", "action":"middle"}, {"button":"side-back", "action":"back"},
                    {"button":"side-forward", "action":"forward"}, {"button":"top", "action":"dpi-loop"}
                ]
            })
        );
        let text = to_text(&settings);
        assert!(text.starts_with("Model M152  battery 60% (charging)\nPolling rate 500 Hz\nDPI stages (5 enabled, stage 3 active):\n"));
        assert!(text.contains("  3   3200  #0a01ff\n"));
        assert!(text.ends_with("  top           dpi-loop\n"));
    }

    #[test]
    fn asleep_or_rejected_status_stops_before_writes() {
        let mut asleep = read_frame(CMD_STATUS);
        asleep[1] = 2;
        for status in [asleep, read_frame(CMD_STATUS)] {
            let mut receiver = Receiver::new([status]);
            assert!(matches!(receiver.set("rate 500"), Err(Error::Asleep)));
            assert_eq!(receiver.sent, [read_frame(CMD_STATUS)]);
        }
        asleep[1] = 3;
        let mut receiver = Receiver::new([asleep]);
        assert!(matches!(
            receiver.set("rate 500"),
            Err(Error::Protocol(ProtoError::Reply { status: 3, .. }))
        ));
    }

    #[test]
    fn rate_is_verified_and_rejected_writes_stop_immediately() {
        let write = proto::rate_frame(250).unwrap();
        for code in [4, 8] {
            let mut receiver =
                Receiver::new([awake(), read_frame(2), reply(CMD_READ_RATE, &[code])]);
            let result = receiver.set("rate 250");
            if code == 4 {
                result.unwrap();
            } else {
                assert!(matches!(result, Err(Error::Unverified("polling rate"))));
            }
            assert_eq!(
                receiver.sent,
                [read_frame(CMD_STATUS), write, read_frame(CMD_READ_RATE)]
            );
        }
        let mut rejected = read_frame(2);
        rejected[1] = 2;
        let mut receiver = Receiver::new([awake(), rejected]);
        assert!(matches!(
            receiver.set("rate 250"),
            Err(Error::Protocol(ProtoError::Reply { cmd: 2, status: 2 }))
        ));
    }

    #[test]
    fn dpi_edits_preserve_other_stages_and_verify_the_result() {
        let stock = stock_dpi();
        let mut snapped = stock.clone();
        snapped.stages[1] = 1050;
        for (command, edited) in [
            ("dpi 2 1075", snapped),
            (
                "dpi-active 1",
                Dpi {
                    active: 0,
                    ..stock.clone()
                },
            ),
            (
                "dpi-count 2",
                Dpi {
                    active: 1,
                    count: 2,
                    ..stock.clone()
                },
            ),
        ] {
            let mut receiver = Receiver::new([
                awake(),
                dpi_reply(&stock),
                read_frame(3),
                dpi_reply(&edited),
            ]);
            receiver.set(command).unwrap();
            let read = read_frame(CMD_READ_DPI);
            assert_eq!(
                receiver.sent,
                [
                    read_frame(CMD_STATUS),
                    read,
                    proto::dpi_frame(&edited).unwrap(),
                    read
                ]
            );
        }
        let mut receiver =
            Receiver::new([awake(), dpi_reply(&stock), read_frame(3), dpi_reply(&stock)]);
        assert!(matches!(
            receiver.set("dpi-count 1"),
            Err(Error::Unverified("DPI"))
        ));
    }

    #[test]
    fn color_button_and_macro_edits_only_replace_the_requested_slot() {
        let colors = [[1, 2, 3]; 6];
        let mut edited = colors;
        edited[5] = [0xff, 0, 0x0a];
        let mut receiver = Receiver::new([
            awake(),
            reply(CMD_READ_COLORS, &colors.concat()),
            read_frame(4),
            reply(CMD_READ_COLORS, &edited.concat()),
        ]);
        receiver.set("color 6 #ff000a").unwrap();
        assert_eq!(receiver.sent[2], proto::colors_frame(&edited));

        let mut buttons = DEFAULT_BUTTONS;
        buttons[3] = [0x80, 1, 6];
        let mut receiver = Receiver::new([
            awake(),
            reply(CMD_READ_BUTTONS, &DEFAULT_BUTTONS.concat()),
            read_frame(9),
            reply(CMD_READ_BUTTONS, &buttons.concat()),
        ]);
        receiver.set("button side-back key:ctrl+c").unwrap();
        assert_eq!(receiver.sent[2], proto::buttons_frame(&buttons));

        let mut receiver = Receiver::new([
            awake(),
            reply(CMD_READ_BUTTONS, &buttons.concat()),
            read_frame(8),
            read_frame(8),
            read_frame(9),
            reply(CMD_READ_BUTTONS, &buttons.concat()),
        ]);
        assert!(matches!(
            receiver.set("macro top a b c d"),
            Err(Error::Unverified("buttons"))
        ));
        buttons[5] = proto::macro_slot(5);
        let steps = macro_steps(&tokens("a b c d")).unwrap();
        assert_eq!(receiver.sent[2..4], proto::macro_frames(5, &steps).unwrap());
        assert_eq!(receiver.sent[4], proto::buttons_frame(&buttons));
    }

    #[test]
    fn invalid_arguments_never_send_a_write() {
        for command in [
            "unknown",
            "rate 99",
            "rate bad",
            "dpi-count 0",
            "dpi-active 6",
            "dpi 0 800",
            "dpi 7 800",
            "color 1 red",
            "button extra left",
            "macro top delay=10001 a",
        ] {
            let current = match command.split_whitespace().next() {
                Some("color") => reply(CMD_READ_COLORS, &[0; 18]),
                Some("button") => reply(CMD_READ_BUTTONS, &DEFAULT_BUTTONS.concat()),
                _ => dpi_reply(&stock_dpi()),
            };
            let mut receiver = Receiver::new([awake(), current]);
            assert!(
                matches!(
                    receiver.set(command),
                    Err(Error::Usage(_) | Error::Protocol(ProtoError::Invalid(_)))
                ),
                "{command}"
            );
            assert!(receiver.sent.iter().all(|f| f[0] >= 0x10), "{command}");
        }
    }

    proptest! {
        #[test]
        fn status_filters_model_bytes_and_bounds_the_battery(mut frame in any::<Frame>()) {
            frame[0] = CMD_STATUS;
            frame[1] = 0;
            frame[14] = 1;
            let status = read_status(&mut Receiver::new([frame])).unwrap();
            prop_assert!(status.model.bytes().all(|b| b.is_ascii_alphanumeric()));
            prop_assert_eq!(status.battery, frame[13].min(100));
            prop_assert_eq!(status.charging, frame[12] != 0);
        }
    }

    #[test]
    fn get_rejects_impossible_stage_counts_and_active_indices() {
        for header in [0x00, 0x07, 0x55, 0xf6] {
            let mut dpi = dpi_reply(&stock_dpi());
            dpi[4] = header;
            let mut receiver = Receiver::new([
                awake(),
                reply(CMD_READ_RATE, &[1]),
                dpi,
                reply(CMD_READ_COLORS, &[0; 18]),
                reply(CMD_READ_BUTTONS, &DEFAULT_BUTTONS.concat()),
            ]);
            assert!(
                matches!(
                    read_all(&mut receiver),
                    Err(Error::Protocol(ProtoError::Malformed(_)))
                ),
                "DPI header {header:#04x}"
            );
        }
    }

    #[test]
    fn get_and_set_revalidate_paths_and_preserve_device_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hidraw7");
        assert!(matches!(
            get(&path),
            Err(Error::Device(DeviceError::NotFound))
        ));
        assert!(matches!(set(&path, &[]), Err(Error::Usage(_))));
        assert!(matches!(
            set(&path, &tokens("rate 500")),
            Err(Error::Device(DeviceError::NotFound))
        ));
    }
}
