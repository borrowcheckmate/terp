//! `terp`: manage a Terp or MeshCore repeater on a USB cable.

use std::process::ExitCode;
use std::time::Duration;

use terp_cli::commands::{Outcome, USAGE, run};
use terp_cli::console::Console;
use terp_cli::{ble_dfu, bluetooth, firmware, package, update};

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
    match args.first().map(String::as_str) {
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
            return finish(over_bluetooth(port.as_deref(), &args[1..]));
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
    if args[0] == "update" {
        return finish(install(&port, &args[1..]));
    }
    let serial = match serialport::new(&port, 115_200)
        .timeout(Duration::from_millis(100))
        .dtr_on_open(true)
        .open()
    {
        Ok(serial) => serial,
        Err(e) => return fail(&format!("Can't open {port}: {e}")),
    };
    // The repeater may restart its console when the port opens.
    std::thread::sleep(Duration::from_millis(1500));
    let mut console = Console::new(serial, Duration::from_secs(10));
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

fn open(port: &str) -> Result<Console<Box<dyn serialport::SerialPort>>, String> {
    let serial = serialport::new(port, 115_200)
        .timeout(Duration::from_millis(100))
        .dtr_on_open(true)
        .open()
        .map_err(|e| format!("Can't open {port}: {e}"))?;
    // The repeater may restart its console when the port opens.
    std::thread::sleep(Duration::from_millis(1500));
    Ok(Console::new(serial, Duration::from_secs(10)))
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

/// The package in the named file, or without one the newest for the board on
/// `console`. Refuses a file for another board.
fn read_package(
    args: &[String],
    console: Option<&mut Console<Box<dyn serialport::SerialPort>>>,
) -> Result<package::Package, String> {
    let board = match console {
        Some(console) => Some(console.command("board").map_err(|e| e.to_string())?),
        None => None,
    };
    let file = match (args, &board) {
        ([file], _) => file.into(),
        ([], Some(board)) => {
            let say = &mut |text: &str| println!("{text}");
            firmware::update_for(board, &firmware::folder()?, &firmware::curl, say)?
        }
        ([], None) => {
            return Err(
                "Name the file: without a USB cable terp can't ask which board it is.".into(),
            );
        }
        _ => return Err("Usage: terp update [--bluetooth] [<file>-dfu-ota.zip]".into()),
    };
    let name = file.display().to_string();
    if let Some(board) = &board {
        firmware::check_board(&name, board)?;
    }
    println!("File:    {name}");
    let zip = std::fs::read(&file).map_err(|e| format!("Can't read {name}: {e}"))?;
    package::read(&zip)
}

/// `terp update [<file>]`: read, restart into update mode, send, check.
fn install(port: &str, args: &[String]) -> Result<Outcome, String> {
    let mut console = open(port)?;
    let package = read_package(args, Some(&mut console))?;
    let before = update::snapshot(&mut console)?;
    // Closed before the restart: a port that vanishes while open can crash macOS.
    drop(console);
    println!("Now:     {}", before.version);
    println!("Restarting into update mode.");
    update::touch(port);
    let boot = update::wait_for_port(ports, Duration::from_secs(15))?;
    print!("Sending {} bytes: ", package.bin.len());
    update::send(&boot, &package, &mut std::io::stdout())?;
    println!("Sent. Waiting for the repeater to start.");
    check_after(before)
}

/// `terp update --bluetooth [<file>]`. With a cable, `ota start` goes over it,
/// and the key and settings are checked; without, the board must wait.
fn over_bluetooth(port: Option<&str>, args: &[String]) -> Result<Outcome, String> {
    let mut console = port.map(open).transpose()?;
    let package = read_package(args, console.as_mut())?;
    let before = match console {
        Some(mut console) => {
            let before = update::snapshot(&mut console)?;
            println!("Now:     {}", before.version);
            let answer = console.last("ota start").map_err(|e| e.to_string())?;
            println!(
                "ota start: {}",
                if answer.is_empty() {
                    "(restarted)"
                } else {
                    &answer
                }
            );
            // The board restarts into its Bluetooth bootloader after the console is closed.
            drop(console);
            Some(before)
        }
        None => {
            println!(
                "No repeater on USB: looking for one that waits, after `ota start` from the MeshCore app."
            );
            None
        }
    };
    let mut attempt = 1;
    loop {
        let mut say = |text: &str| println!("{text}");
        let result = bluetooth::connect(&mut say).and_then(|mut link| {
            let mut shown = usize::MAX;
            print!("Sending {} bytes: ", package.bin.len());
            let sent = ble_dfu::send(&mut link, &package.bin, &package.dat, &mut |done, all| {
                if done * 10 / all != shown {
                    shown = done * 10 / all;
                    print!("{}% ", shown * 10);
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                }
            });
            println!();
            sent
        });
        match result {
            Ok(()) => break,
            Err(e) if attempt < 3 => {
                println!("{e} Trying again.");
                attempt += 1;
                std::thread::sleep(Duration::from_secs(1));
            }
            Err(e) => {
                return Err(format!(
                    "{e} The board waits for its firmware; run this again."
                ));
            }
        }
    }
    println!("Sent. Waiting for the repeater to start.");
    match before {
        Some(before) => check_after(before),
        None => Ok(Outcome::Done),
    }
}

/// Waits for the repeater on USB and compares it with `before`.
fn check_after(before: update::Snapshot) -> Result<Outcome, String> {
    let back = update::wait_for_port(ports, Duration::from_secs(30))?;
    // Its console takes a moment longer than its port.
    std::thread::sleep(Duration::from_secs(2));
    let after = update::snapshot(&mut open(&back)?)
        .map_err(|e| format!("{e} If the board is still in update mode, run the update again."))?;
    println!("Now:     {}", after.version);
    let changed = update::differences(&before, &after);
    if changed.is_empty() {
        println!(
            "The key and all {} settings are as before.",
            after.settings.len()
        );
        return Ok(Outcome::Done);
    }
    for line in changed {
        println!("{line}");
    }
    Ok(Outcome::Refused)
}

fn fail(message: &str) -> ExitCode {
    eprintln!("terp: {message}");
    ExitCode::from(2)
}

/// The ports that look like a repeater on USB.
fn ports() -> Vec<String> {
    let mut found: Vec<String> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| matches!(p.port_type, serialport::SerialPortType::UsbPort(_)))
        .map(|p| p.port_name)
        // On macOS each port is there twice; the tty one waits for a modem line.
        .filter(|name| !name.starts_with("/dev/tty."))
        .collect();
    found.sort();
    found
}
