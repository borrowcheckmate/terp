//! `terp`: manage a Terp or MeshCore repeater on a USB cable.

use std::io::IsTerminal;
use std::path::Path;
use std::process::ExitCode;

use terp_cli::commands::{Outcome, USAGE, run};
use terp_cli::firmware;
use terp_cli::install::{self, ports};
use terp_cli::setup::BOARDS;
use terp_cli::switch;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let port = match args.iter().position(|a| a == "--port") {
        Some(i) if i + 1 < args.len() => {
            let port = args.remove(i + 1);
            args.remove(i);
            Some(port)
        }
        Some(_) => return fail("--port needs a port, such as --port /dev/cu.usbmodem101"),
        None => None,
    };
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    match args.first().map(String::as_str) {
        None if terminal && port.is_none() => return tui(&[]),
        Some("tui") => return tui(&args[1..]),
        None | Some("help" | "--help" | "-h") => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some("ports") => {
            for port in ports() {
                println!("{port}");
            }
            return ExitCode::SUCCESS;
        }
        Some("firmware") => {
            return match keep_firmware() {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(&e),
            };
        }
        Some("nearby") => {
            return match terp_cli::nearby::command::main(&args[1..]) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(&e),
            };
        }
        Some("update") if args.iter().any(|a| a == "--bluetooth") => {
            args.retain(|a| a != "--bluetooth");
            // Without a cable the board must wait already, after `ota start` from the app.
            let port = port.or_else(|| match ports().as_slice() {
                [one] => Some(one.clone()),
                _ => None,
            });
            return finish(file(&args[1..]).and_then(|file| {
                install::over_bluetooth(port.as_deref(), file, &mut std::io::stdout())
            }));
        }
        _ => {}
    }
    let port = match port {
        Some(port) => port,
        None => match ports().as_slice() {
            [one] => one.clone(),
            [] => return fail("No repeater found on USB. Connect one, or name it with --port."),
            many => {
                return fail(&format!(
                    "More than one USB port: {}. Pick one with --port.",
                    many.join(", ")
                ));
            }
        },
    };
    if args[0] == "switch" {
        return finish(switch(&port, &args[1..]));
    }
    if args[0] == "update" {
        return finish(
            file(&args[1..])
                .and_then(|file| install::over_usb(&port, file, &mut std::io::stdout())),
        );
    }
    let mut console = match install::open(&port) {
        Ok(console) => console,
        Err(e) => return fail(&e),
    };
    match run(
        &mut console,
        &args,
        &mut std::io::stdin().lock(),
        &mut std::io::stdout(),
    ) {
        Ok(Outcome::Done) => ExitCode::SUCCESS,
        Ok(Outcome::Refused) => ExitCode::from(1),
        Err(e) => fail(&e),
    }
}

fn tui(args: &[String]) -> ExitCode {
    match terp_cli::tui::main(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e),
    }
}

/// The file after `terp update`, if any.
fn file(args: &[String]) -> Result<Option<&Path>, String> {
    match args {
        [] => Ok(None),
        [file] => Ok(Some(Path::new(file))),
        _ => Err("Usage: terp update [--bluetooth] [<file>-dfu-ota.zip]".into()),
    }
}

/// `terp switch <board> [<file>]`: from the official firmware to Terp.
fn switch(port: &str, args: &[String]) -> Result<Outcome, String> {
    let ids: Vec<&str> = BOARDS.iter().map(|b| b.id).collect();
    let usage = format!("Usage: terp switch <{}> [<file>]", ids.join("|"));
    let (id, rest) = args.split_first().ok_or(&usage)?;
    let board = BOARDS.iter().find(|b| b.id == id).ok_or(&usage)?;
    let file = match rest {
        [] => None,
        [file] => Some(Path::new(file)),
        _ => return Err(usage),
    };
    switch::switch(port, board, file, &switch::home()?, &mut std::io::stdout())
}

/// The exit code: 1 when the board was refused or changed, 2 on an error.
fn finish(result: Result<Outcome, String>) -> ExitCode {
    match result {
        Ok(Outcome::Done) => ExitCode::SUCCESS,
        Ok(Outcome::Refused) => ExitCode::from(1),
        Err(e) => fail(&e),
    }
}

/// `terp firmware`: download what is new, and list what is there.
fn keep_firmware() -> Result<(), String> {
    let folder = firmware::folder()?;
    let result = firmware::download(&folder, &firmware::curl);
    let kept = firmware::kept(&folder);
    if let Err(error) = result {
        if kept.is_empty() {
            return Err(format!("Can't download the firmware. {error}"));
        }
        println!("Can't download everything, so some may not be the newest. {error}");
    }
    println!("In {}:", folder.display());
    for name in kept {
        println!("  {name}");
    }
    Ok(())
}

fn fail(message: &str) -> ExitCode {
    eprintln!("terp: {message}");
    ExitCode::from(2)
}
