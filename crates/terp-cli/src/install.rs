//! Updating an nRF board, step by step, for the terminal and the desktop app.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use crate::commands::Outcome;
use crate::console::Console;
use crate::{ble_dfu, bluetooth, firmware, new_board, package, update};

/// A console on a USB cable.
pub type Usb = Console<Box<dyn serialport::SerialPort>>;

/// Writes a line. The update goes on when nobody can read it.
macro_rules! say {
    ($out:expr, $($text:tt)*) => {{ let _ = writeln!($out, $($text)*); }};
}
pub(crate) use say;

/// Writes without ending the line, at once.
macro_rules! show {
    ($out:expr, $($text:tt)*) => {{ let _ = write!($out, $($text)*); let _ = $out.flush(); }};
}
pub(crate) use show;

/// Opens a repeater's console.
pub fn open(port: &str) -> Result<Usb, String> {
    let serial = serialport::new(port, 115_200)
        .timeout(Duration::from_millis(100))
        .dtr_on_open(true)
        .open()
        .map_err(|e| format!("Can't open {port}: {e}"))?;
    // The repeater may restart its console when the port opens.
    std::thread::sleep(Duration::from_millis(1500));
    Ok(Console::new(serial, Duration::from_secs(10)))
}

/// The package in the named file, or without one the newest for the board on
/// `console`. Refuses a file for another board.
fn read_package(
    file: Option<&Path>,
    console: Option<&mut Usb>,
    out: &mut dyn Write,
) -> Result<package::Package, String> {
    let board = match console {
        Some(console) => Some(console.command("board").map_err(|e| e.to_string())?),
        None => None,
    };
    let file = match (file, &board) {
        (Some(file), _) => file.to_owned(),
        (None, Some(board)) => {
            let mut say = |text: &str| say!(out, "{text}");
            firmware::update_for(board, &firmware::folder()?, &firmware::curl, &mut say)?
        }
        (None, None) => {
            return Err(
                "Name the file: without a USB cable terp can't ask which board it is.".into(),
            );
        }
    };
    let name = file.display().to_string();
    if let Some(board) = &board {
        firmware::check_board(&name, board)?;
    }
    say!(out, "File:    {name}");
    let zip = std::fs::read(&file).map_err(|e| format!("Can't read {name}: {e}"))?;
    package::read(&zip)
}

/// An update of the official firmware would have no backup of the key.
fn check_ours(version: &str) -> Result<(), String> {
    if crate::nearby::is_ours(version) {
        return Ok(());
    }
    Err(
        "This repeater doesn't have Terp yet. Switch it instead (`terp switch`, or in the \
        window), which makes a backup first."
            .into(),
    )
}

/// Over USB: read, restart into update mode, send, check. To a board that is
/// in update mode already, such as after a broken-off update, it only sends.
/// Without a file it
/// takes the newest firmware for the board. Writes what happens to `out`.
pub fn over_usb(
    port: &str,
    file: Option<&Path>,
    mut out: &mut dyn Write,
) -> Result<Outcome, String> {
    if let Some(boards) = new_board::waiting(port) {
        return finish(port, boards, file, out);
    }
    let others = others(Some(port));
    let mut console = open(port)?;
    let before = update::snapshot(&mut console)?;
    check_ours(&before.version)?;
    let package = read_package(file, Some(&mut console), out)?;
    // Closed before the restart: a port that vanishes while open can crash macOS.
    drop(console);
    say!(out, "Now:     {}", before.version);
    say!(out, "Restarting into update mode.");
    update::touch(port);
    let boot = update::wait_for_port(&others, ports, Duration::from_secs(15))?;
    show!(out, "Sending {} bytes: ", package.bin.len());
    update::send(&boot, &package, &mut out)?;
    say!(out, "Sent. Waiting for the repeater to start.");
    check_after(before, &others, out)
}

/// Sends the named file to one of `boards` that waits in update mode on `port`.
fn finish(
    port: &str,
    boards: &[&str],
    file: Option<&Path>,
    mut out: &mut dyn Write,
) -> Result<Outcome, String> {
    if file.is_none() {
        return Err(
            "The board is in update mode, where it can't say which one it is. Name the file."
                .into(),
        );
    }
    let package = read_package(file, None, out)?;
    let name = file.and_then(Path::file_name).and_then(|n| n.to_str());
    if let Some(board) = name.and_then(crate::nearby::board_of)
        && !boards.contains(&board)
    {
        return Err(format!(
            "The file is for a {board}, but this board is a {}.",
            boards.join(" or ")
        ));
    }
    say!(out, "The board is in update mode already.");
    show!(out, "Sending {} bytes: ", package.bin.len());
    update::send(port, &package, &mut out)?;
    say!(
        out,
        "Sent. The repeater starts now. Its key and settings were not compared."
    );
    Ok(Outcome::Done)
}

/// Over Bluetooth. With a cable, `ota start` goes over it,
/// and the key and settings are checked; without, the board must wait.
pub fn over_bluetooth(
    port: Option<&str>,
    file: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, String> {
    let others = others(port);
    let mut console = port.map(open).transpose()?;
    let package = read_package(file, console.as_mut(), out)?;
    let before = match console {
        Some(mut console) => {
            let before = update::snapshot(&mut console)?;
            check_ours(&before.version)?;
            say!(out, "Now:     {}", before.version);
            let answer = console.last("ota start").map_err(|e| e.to_string())?;
            say!(
                out,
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
            say!(
                out,
                "No repeater on USB: looking for one that waits, after `ota start` from the MeshCore app."
            );
            None
        }
    };
    let mut attempt = 1;
    loop {
        let mut say = |text: &str| say!(out, "{text}");
        let result = bluetooth::connect(&mut say).and_then(|mut link| {
            let mut shown = usize::MAX;
            show!(out, "Sending {} bytes: ", package.bin.len());
            let sent = ble_dfu::send(&mut link, &package.bin, &package.dat, &mut |done, all| {
                if done * 10 / all != shown {
                    shown = done * 10 / all;
                    show!(out, "{}% ", shown * 10);
                }
            });
            say!(out, "");
            sent
        });
        match result {
            Ok(()) => break,
            Err(e) if attempt < ble_dfu::TRIES => {
                say!(out, "{e} Trying again.");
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
    say!(out, "Sent. Waiting for the repeater to start.");
    match before {
        Some(before) => check_after(before, &others, out),
        None => Ok(Outcome::Done),
    }
}

/// Waits for the repeater on USB and compares it with `before`.
fn check_after(
    before: update::Snapshot,
    others: &[String],
    out: &mut dyn Write,
) -> Result<Outcome, String> {
    let back = update::wait_for_port(others, ports, Duration::from_secs(30))?;
    // Its console takes a moment longer than its port.
    std::thread::sleep(Duration::from_secs(2));
    let after = update::snapshot(&mut open(&back)?)
        .map_err(|e| format!("{e} If the board is still in update mode, run the update again."))?;
    say!(out, "Now:     {}", after.version);
    let changed = update::differences(&before, &after);
    if changed.is_empty() {
        say!(
            out,
            "The key and all {} settings are as before.",
            before.settings.len()
        );
        return Ok(Outcome::Done);
    }
    for line in changed {
        say!(out, "{line}");
    }
    Ok(Outcome::Refused)
}

/// The ports besides the board's own, such as a companion radio's.
pub(crate) fn others(port: Option<&str>) -> Vec<String> {
    let mut all = ports();
    all.retain(|other| Some(other.as_str()) != port);
    all
}

/// The ports that look like a repeater on USB.
pub fn ports() -> Vec<String> {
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
