use std::process::{Command, Output};

fn leash(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_leash"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn help_and_empty_invocations_do_not_need_a_receiver() {
    let help = leash(&["--help"]);
    assert!(help.status.success());
    assert!(help.stderr.is_empty());
    assert!(String::from_utf8_lossy(&help.stdout).contains("leash set macro"));
    for args in [&[][..], &["-h"]] {
        let output = leash(args);
        assert!(output.status.success());
        assert_eq!(output.stdout, help.stdout);
    }
}

#[test]
fn bad_arguments_exit_before_device_access() {
    for (args, message) in [
        (&["bogus"][..], "unknown command: bogus"),
        (&["get", "--device"], "--device requires a path"),
        (&["listen", "--unknown"], "unknown option: --unknown"),
        (&["watch", "extra"], "unexpected argument: extra"),
    ] {
        let output = leash(args);
        assert_eq!(output.status.code(), Some(64));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            format!("leash: {message}\n")
        );
    }
}

#[test]
fn explicit_non_device_is_refused_for_reads_and_writes() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("hidraw7");
    std::fs::write(&path, "keep").unwrap();
    for args in [
        &["get", "--json"][..],
        &["set", "rate", "500"],
        &["listen"],
        &["watch"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_leash"))
            .args(args)
            .arg("--device")
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains("refusing to use"));
        assert!(output.stdout.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep");
    }
}
