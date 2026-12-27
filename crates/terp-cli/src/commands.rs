//! The commands of `terp`, on a console that is already open.

use std::io::{BufRead, Read, Write};

use crate::console::{Console, Error, takes_port_away};
use crate::settings::{FIELDS, Level, checks, set_command};

/// What `terp help` prints.
pub const USAGE: &str = "\
Manage a Terp or MeshCore repeater on a USB cable.

Usage: terp [--port <port>] <command>

Commands:
  tui [--firmware <file>-dfu-ota.zip]
                        Update a repeater over the air, one screen at a time.
                        `terp` alone opens it in a terminal
  ports                 List the USB ports that may be a repeater
  status                Firmware, key, self-test and status. Fails if a self-test part failed
  settings              The most used settings
  get <key>             One setting, such as `get name`
  set <key> <value>     Change a setting, such as `set repeat off`
  run <command>         Any console command, such as `run neighbours`
  console               Type commands one by one; an empty line or Ctrl-D ends
  firmware              Download the newest firmware for all boards, to update
                        later without internet, and say where it is
  update [<file>]       Install a -dfu-ota.zip on an nRF board, and check that
                        its key and settings stayed. Without a file, the newest
  update --bluetooth [<file>]
                        The same over Bluetooth. Without a USB cable, name the
                        file and first send `ota start` from the MeshCore app
  switch <board> [<file>]
                        From the official firmware to Terp: save a backup with
                        the key, install Terp, and compare. For Heltec boards too
  nearby <repeater> [--ble [name] | --serial <port> | --tcp <host:port>]
         [--status [--details] | --out <folder> --firmware <file>-dfu-ota.zip]
                        Log in on a repeater over the mesh through a companion
                        radio (over Bluetooth by default), and save its
                        settings as `set` commands. With --firmware, then
                        update an nRF repeater over Bluetooth and check it.
                        With --status, only show its statistics, and with
                        --details also what helps to find a fault

Without --port, terp uses the only USB port there is.
";

/// How a command ended, for the exit status.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// It did what was asked.
    Done,
    /// The repeater answered, but not what was hoped: a self-test part
    /// failed, a setting has no value, or a change was refused.
    Refused,
}

/// Runs one command. `args` is what came after the options.
pub fn run<P: Read + Write>(
    console: &mut Console<P>,
    args: &[String],
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<Outcome, String> {
    let (command, rest) = args.split_first().ok_or("No command. See `terp help`.")?;
    let fail = |e: Error| e.to_string();
    let write =
        |out: &mut dyn Write, text: &str| writeln!(out, "{text}").map_err(|e| e.to_string());
    match command.as_str() {
        "status" => {
            write(
                out,
                &format!("Firmware:   {}", console.command("ver").map_err(fail)?),
            )?;
            write(
                out,
                &format!(
                    "Public key: {}",
                    console.get("public.key").map_err(fail)?.unwrap_or_default()
                ),
            )?;
            write(out, "")?;
            let tests = checks(&console.command("selftest").map_err(fail)?);
            for check in &tests {
                let word = match check.level {
                    Level::Ok => "ok  ",
                    Level::Warn => "warn",
                    Level::Fail => "FAIL",
                };
                write(out, &format!("{word} {:<9} {}", check.part, check.detail))?;
            }
            write(out, "")?;
            write(out, &console.command("status").map_err(fail)?)?;
            let failed = tests.iter().any(|c| c.level == Level::Fail);
            Ok(if failed {
                Outcome::Refused
            } else {
                Outcome::Done
            })
        }
        "settings" => {
            for field in FIELDS {
                let value = console.get(field.key).map_err(fail)?;
                let shown = value.as_deref().unwrap_or("(not on this firmware)");
                write(out, &format!("{:<22} {shown}", field.key))?;
            }
            Ok(Outcome::Done)
        }
        "get" => {
            let [key] = rest else {
                return Err("Usage: terp get <key>".into());
            };
            match console.get(key).map_err(fail)? {
                Some(value) => write(out, &value).map(|()| Outcome::Done),
                None => {
                    write(out, &console.command(&format!("get {key}")).map_err(fail)?)?;
                    Ok(Outcome::Refused)
                }
            }
        }
        "set" => {
            let Some((key, value)) = rest.split_first() else {
                return Err("Usage: terp set <key> <value>".into());
            };
            let value = value.join(" ");
            let line = match FIELDS.iter().find(|f| f.key == key) {
                Some(field) => set_command(field, &value).map_err(|why| format!("{key}: {why}"))?,
                None => format!("set {key} {value}"),
            };
            answered(console.command(&line).map_err(fail)?, out)
        }
        "run" => {
            if rest.is_empty() {
                return Err("Usage: terp run <command>".into());
            }
            let line = rest.join(" ");
            let answer = if takes_port_away(&line) {
                console.last(&line)
            } else {
                console.command(&line)
            };
            write(out, &answer.map_err(fail)?)?;
            Ok(Outcome::Done)
        }
        "console" => {
            let mut line = String::new();
            loop {
                write!(out, "> ")
                    .and_then(|()| out.flush())
                    .map_err(|e| e.to_string())?;
                line.clear();
                if input.read_line(&mut line).map_err(|e| e.to_string())? == 0
                    || line.trim().is_empty()
                {
                    return Ok(Outcome::Done);
                }
                if takes_port_away(&line) {
                    let text = console.last(line.trim()).map_err(fail)?;
                    write(out, &text)?;
                    return Ok(Outcome::Done);
                }
                match console.command(line.trim()) {
                    Ok(text) => write(out, &text)?,
                    // A bad line is the owner's to fix; a lost port ends the session.
                    Err(Error::BadCommand) => write(out, &Error::BadCommand.to_string())?,
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
        other => Err(format!("Unknown command `{other}`. See `terp help`.")),
    }
}

/// Prints the answer to a change, which should start with OK.
fn answered(text: String, out: &mut impl Write) -> Result<Outcome, String> {
    writeln!(out, "{text}").map_err(|e| e.to_string())?;
    Ok(if text.trim_start().starts_with("OK") {
        Outcome::Done
    } else {
        Outcome::Refused
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::tests::Fake;
    use std::time::Duration;

    fn board(cmd: &str) -> String {
        match cmd {
            "ver" => "Terp 0.3.2+test".into(),
            "get name" => "> NL-TEST-01".into(),
            "get repeat" => "> on".into(),
            "selftest" => "radio: OK started\r\nheard: WARN nothing yet".into(),
            "status" => "Battery: 4150mV".into(),
            "set repeat off" => "OK".into(),
            "set tx 99" => "Error: out of range".into(),
            "neighbours" => "(none)".into(),
            c if c.starts_with("get ") => "Error: unknown".into(),
            _ => "Unknown command".into(),
        }
    }

    fn terp(
        args: &str,
        typed: &str,
        answers: fn(&str) -> String,
    ) -> (Result<Outcome, String>, String) {
        let mut console = Console::new(Fake::new(answers, false), Duration::from_secs(2));
        let args: Vec<String> = args.split_whitespace().map(str::to_owned).collect();
        let mut out = Vec::new();
        let result = run(&mut console, &args, &mut typed.as_bytes(), &mut out);
        (result, String::from_utf8(out).unwrap())
    }

    #[test]
    fn status_shows_the_self_test_and_passes_without_failures() {
        let (result, out) = terp("status", "", board);
        assert_eq!(result, Ok(Outcome::Done));
        assert!(out.contains("Firmware:   Terp 0.3.2+test"));
        assert!(out.contains("ok   radio     started"));
        assert!(out.contains("warn heard     nothing yet"));
        assert!(out.contains("Battery: 4150mV"));
    }

    #[test]
    fn status_fails_when_a_part_failed() {
        let broken = |c: &str| {
            if c == "selftest" {
                "storage: FAIL no settings".into()
            } else {
                board(c)
            }
        };
        assert_eq!(terp("status", "", broken).0, Ok(Outcome::Refused));
    }

    #[test]
    fn settings_lists_values_and_what_the_firmware_lacks() {
        let (_, out) = terp("settings", "", board);
        assert!(out.contains("name                   NL-TEST-01"));
        assert!(out.contains("tx                     (not on this firmware)"));
    }

    #[test]
    fn get_prints_only_the_value() {
        assert_eq!(
            terp("get name", "", board),
            (Ok(Outcome::Done), "NL-TEST-01\n".into())
        );
        assert_eq!(terp("get nothing", "", board).0, Ok(Outcome::Refused));
    }

    #[test]
    fn set_checks_known_settings_and_reports_a_refusal() {
        assert_eq!(
            terp("set repeat off", "", board),
            (Ok(Outcome::Done), "OK\n".into())
        );
        assert!(
            terp("set repeat maybe", "", board)
                .0
                .unwrap_err()
                .contains("Not one of the choices")
        );
        assert_eq!(terp("set tx 99", "", board).0, Ok(Outcome::Refused));
    }

    #[test]
    fn console_runs_lines_until_an_empty_one() {
        let (result, out) = terp("console", "neighbours\nget name\n\nstatus\n", board);
        assert_eq!(result, Ok(Outcome::Done));
        assert!(out.contains("(none)") && out.contains("> NL-TEST-01"));
        assert!(!out.contains("Battery"), "stops at the empty line");
    }

    #[test]
    fn wrong_use_says_how() {
        assert!(terp("", "", board).0.is_err());
        assert!(terp("get", "", board).0.unwrap_err().contains("Usage"));
        assert!(
            terp("fly", "", board)
                .0
                .unwrap_err()
                .contains("Unknown command")
        );
    }
}
