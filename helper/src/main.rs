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

    print_observation(observation, json);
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
        print_observation(observation, json);
        let _ = std::io::stdout().flush();
    })
    .map_err(format_error)
}

fn print_observation(observation: Observation, json: bool) {
    match (observation, json) {
        (Observation::Battery(status), true) => println!(
            "{{\"available\":true,\"percentage\":{},\"power_code\":{}}}",
            status.percentage, status.power_code
        ),
        (Observation::Battery(status), false) => println!(
            "Battery: {}% (power state code {})",
            status.percentage, status.power_code
        ),
        (Observation::Unavailable, true) => println!("{{\"available\":false}}"),
        (Observation::Unavailable, false) => println!("Battery unavailable"),
        (
            Observation::Dpi {
                active_index,
                count,
            },
            true,
        ) => {
            println!(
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
            println!("DPI stage {} of {count}", active_index + 1)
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
