mod config;
mod device;
mod domain;
mod protocol;
mod settings;

use std::env;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use device::Error;
use domain::Observation;

enum Command {
    Listen,
    Watch,
    Get,
    Set,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, message)) => {
            eprintln!("leash: {message}");
            ExitCode::from(code)
        }
    }
}

fn run() -> Result<(), (u8, String)> {
    let mut args = env::args_os().skip(1);
    let command = match args
        .next()
        .and_then(|arg| arg.into_string().ok())
        .as_deref()
    {
        Some("listen") => Command::Listen,
        Some("watch") => Command::Watch,
        Some("get") => Command::Get,
        Some("set") => Command::Set,
        Some("--help") | Some("-h") | None => {
            print_help();
            return Ok(());
        }
        Some(other) => return Err((64, format!("unknown command: {other}"))),
    };

    let mut json = false;
    let mut device_path: Option<PathBuf> = None;
    let mut positional = Vec::new();
    while let Some(arg) = args.next() {
        match arg.to_string_lossy().as_ref() {
            "--json" => json = true,
            "--device" => {
                device_path = Some(
                    args.next()
                        .map(PathBuf::from)
                        .ok_or_else(|| (64, "--device requires a path".to_owned()))?,
                );
            }
            other if other.starts_with("--") => {
                return Err((64, format!("unknown option: {other}")));
            }
            other => positional.push(other.to_owned()),
        }
    }
    if !positional.is_empty() && !matches!(command, Command::Set) {
        return Err((64, format!("unexpected argument: {}", positional[0])));
    }

    let path = device::discover(device_path.as_deref()).map_err(format_error)?;
    let observation = match command {
        Command::Listen => device::listen(&path, Duration::from_secs(15)),
        Command::Watch => return watch(&path, json),
        Command::Get => {
            match config::get(&path) {
                Ok(settings) if json => println!("{}", config::to_json(&settings)),
                Ok(settings) => print!("{}", config::to_text(&settings)),
                Err(config::Error::Asleep) if json => println!("{{\"awake\":false}}"),
                Err(error) => return Err(format_config_error(error)),
            }
            return Ok(());
        }
        Command::Set => return config::set(&path, &positional).map_err(format_config_error),
    }
    .map_err(format_error)?;

    println!("{}", observation_line(observation, json));
    Ok(())
}

fn print_help() {
    println!(
        "leash: battery and settings for the daWg Slay 50\n\n\
Usage:\n  leash listen [--json] [--device /dev/hidrawN]\n  \
leash watch  [--json] [--device /dev/hidrawN]\n  \
leash get    [--json] [--device /dev/hidrawN]\n  \
leash set rate 125|250|500|1000\n  \
leash set dpi <stage 1-6> <50-12000>\n  \
leash set dpi-active <stage>\n  \
leash set dpi-count <1-6>\n  \
leash set color <stage> <#rrggbb>\n  \
leash set button <button> <action>\n  \
leash set macro <button> [delay=ms] <key>...\n\n\
Buttons: left, right, middle, side-back, side-forward, top.\n\
Actions: left, right, middle, back, forward, dpi-loop, volume-up, volume-down,\n\
mute, play-pause, next, previous, stop, player, brightness-up, brightness-down,\n\
calculator, my-computer, browser, mail, key:<mods+key> (e.g. key:ctrl+c).\n\n\
listen and watch open the device read-only and never transmit. get only sends\n\
the official app's read queries. set sends only frames confirmed against a\n\
capture of the official app, then reads the setting back to check it."
    );
}

fn watch(path: &std::path::Path, json: bool) -> Result<(), (u8, String)> {
    device::watch(path, |observation| {
        println!("{}", observation_line(observation, json));
        let _ = std::io::stdout().flush();
    })
    .map_err(format_error)
}

fn observation_line(observation: Observation, json: bool) -> String {
    match (observation, json) {
        (Observation::Battery(status), true) => format!(
            "{{\"available\":true,\"percentage\":{},\"power_code\":{}}}",
            status.percentage, status.power_code
        ),
        (Observation::Battery(status), false) => format!(
            "Battery: {}% (power state code {})",
            status.percentage, status.power_code
        ),
        (Observation::Unavailable, true) => r#"{"available":false}"#.to_owned(),
        (Observation::Unavailable, false) => "Battery unavailable".to_owned(),
        (
            Observation::Dpi {
                active_index,
                count,
            },
            true,
        ) => {
            format!(
                "{{\"dpi\":{{\"active\":{},\"count\":{count}}}}}",
                active_index + 1
            )
        }
        (
            Observation::Dpi {
                active_index,
                count,
            },
            false,
        ) => {
            format!("DPI stage {} of {count}", active_index + 1)
        }
    }
}

fn format_config_error(error: config::Error) -> (u8, String) {
    match error {
        config::Error::Device(error) => format_error(error),
        config::Error::Protocol(error) => (4, format!("mouse rejected the command: {error:?}")),
        config::Error::Usage(message) => (64, message),
        config::Error::Asleep => (
            5,
            "mouse is asleep or off; move it and try again".to_owned(),
        ),
        config::Error::Unverified(what) => (6, format!("{what} did not read back as written")),
    }
}

fn format_error(error: Error) -> (u8, String) {
    match error {
        Error::NotFound => (2, "daWg Slay 50 receiver interface not found".to_owned()),
        Error::Ambiguous(paths) => (2, format!("multiple receivers found: {paths:?}")),
        Error::PermissionDenied(path) => (
            3,
            format!(
                "permission denied opening {}; run with sudo for this test or install a udev rule",
                path.display()
            ),
        ),
        Error::NotReceiver(path, reason) => {
            (2, format!("refusing to use {}: {reason}", path.display()))
        }
        Error::Timeout => (2, "timed out waiting for a battery report".to_owned()),
        Error::Io(error) => (3, error.to_string()),
        Error::Protocol(error) => (4, format!("invalid receiver report: {error:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::BatteryStatus;
    use serde_json::json;

    #[test]
    fn observation_lines_preserve_zero_charge_and_use_one_based_stages() {
        for (value, text, json) in [
            (
                Observation::Battery(BatteryStatus {
                    percentage: 0,
                    power_code: 2,
                }),
                "Battery: 0% (power state code 2)",
                json!({"available": true, "percentage": 0, "power_code": 2}),
            ),
            (
                Observation::Unavailable,
                "Battery unavailable",
                json!({"available":false}),
            ),
            (
                Observation::Dpi {
                    active_index: 5,
                    count: 6,
                },
                "DPI stage 6 of 6",
                json!({"dpi":{"active":6,"count":6}}),
            ),
        ] {
            assert_eq!(observation_line(value, false), text);
            let line = observation_line(value, true);
            assert!(!line.contains('\n'));
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&line).unwrap(),
                json
            );
        }
    }

    #[test]
    fn errors_keep_distinct_exit_codes_for_scripts() {
        use config::Error as Config;
        for (error, code) in [
            (Config::Device(Error::NotFound), 2),
            (Config::Device(Error::Timeout), 2),
            (Config::Device(Error::Ambiguous(vec![])), 2),
            (Config::Device(Error::PermissionDenied("mouse".into())), 3),
            (
                Config::Device(Error::Io(std::io::Error::other("disconnected"))),
                3,
            ),
            (
                Config::Device(Error::Protocol(protocol::DecodeError::UnknownReport)),
                4,
            ),
            (Config::Protocol(settings::Error::Malformed("bad data")), 4),
            (Config::Asleep, 5),
            (Config::Unverified("DPI"), 6),
            (Config::Usage("missing".into()), 64),
        ] {
            let (actual, message) = format_config_error(error);
            assert_eq!(actual, code, "{message}");
            assert!(!message.is_empty());
        }
    }
}
