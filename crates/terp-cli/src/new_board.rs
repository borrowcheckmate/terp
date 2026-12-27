//! Installing Terp on a new board on a USB cable, with an owner's settings
//! filled in.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use serialport::SerialPortType;

use crate::commands::Outcome;
use crate::install::{Usb, open, others, ports, say, show};
use crate::setup::{Answers, Board};
use crate::{esp, firmware, nearby, package, settings_block, update};

/// The boards that may be behind a USB vendor and product number, as
/// `USB_BOARDS` in `tools/install.mjs`, and whether it is in update mode.
/// Empty for another kind of device or an unknown one.
fn boards_behind(vid: u16, pid: u16) -> (&'static [&'static str], bool) {
    const RAK_OR_T096: &[&str] = &["rak4631", "heltec-t096"];
    const T096: &[&str] = &["heltec-t096"];
    const SEEED: &[&str] = &["solar-p1", "xiao-nrf52840"];
    match (vid, pid) {
        (0x239a, 0x0029 | 0x002a) => (RAK_OR_T096, true),
        (0x239a, 0x8029 | 0x802a) => (RAK_OR_T096, false),
        (0x239a, 0x0071) => (T096, true),
        (0x239a, 0x8071) => (T096, false),
        (0x2886, 0x0044 | 0x0045) => (SEEED, true),
        // Terp on a Solar P1 has the number of its bootloader.
        (0x2886, 0x0059 | 0x8044 | 0x8045) => (SEEED, false),
        _ => (&[], false),
    }
}

/// The boards that may be on `port`, and whether it is in update mode.
fn on_port(port: &str) -> (&'static [&'static str], bool) {
    let found = serialport::available_ports().unwrap_or_default();
    let ids = found
        .into_iter()
        .find(|p| p.port_name == port)
        .and_then(|p| match p.port_type {
            SerialPortType::UsbPort(usb) => Some((usb.vid, usb.pid)),
            _ => None,
        });
    ids.map_or((&[][..], false), |(vid, pid)| boards_behind(vid, pid))
}

/// The boards that may be on `port`, when that is in update mode.
pub(crate) fn waiting(port: &str) -> Option<&'static [&'static str]> {
    let (boards, waiting) = on_port(port);
    waiting.then_some(boards)
}

/// Whether `port` is in update mode already, or that it is of another board.
fn check_port(port: &str, board: &Board) -> Result<bool, String> {
    let (boards, waiting) = on_port(port);
    if !boards.is_empty() && !boards.contains(&board.id) {
        return Err(format!(
            "The board on {port} is a {}, not a {}. Nothing was written.",
            boards.join(" or "),
            board.name
        ));
    }
    Ok(waiting)
}

/// Refuses a file that isn't for a first installation of `board`.
fn check_file(name: &str, board: &Board) -> Result<(), String> {
    let end = end_for(board);
    if name.ends_with(end) && nearby::board_of(name) == Some(board.id) {
        return Ok(());
    }
    Err(format!(
        "A {} needs the file terp-{}-…{end}, with the name it was downloaded with.",
        board.name, board.id
    ))
}

fn end_for(board: &Board) -> &'static str {
    match board.esp_flash_mb {
        Some(_) => firmware::MERGED,
        None => firmware::PACKAGE,
    }
}

/// Installs the named file, or the newest, on the board on `port`, and checks
/// that it starts with the settings of `answers`.
pub fn install(
    port: &str,
    answers: &Answers,
    file: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, String> {
    let settings = answers.settings()?;
    put(port, answers.board, file, Some(&settings), out)?;
    let (_, has) = wait_for(port, Duration::from_secs(40))?;
    let given = answers.name.trim();
    if has == given {
        say!(out, "Terp runs, with the name {given}.");
        return Ok(Outcome::Done);
    }
    // Saved settings win from those in the image.
    say!(
        out,
        "Terp runs, but this board had saved settings, which it keeps. Its name is {has}. Read the repeater to change them."
    );
    Ok(Outcome::Refused)
}

/// Writes the named file, or the newest, to the board on `port`, with
/// `settings` filled in if there are any.
pub(crate) fn put(
    port: &str,
    board: &Board,
    file: Option<&Path>,
    settings: Option<&str>,
    mut out: &mut dyn Write,
) -> Result<(), String> {
    let waiting = check_port(port, board)?;
    let file = match file {
        Some(file) => file.to_owned(),
        None => {
            let mut say = |text: &str| say!(out, "{text}");
            let folder = firmware::folder()?;
            firmware::newest(board.id, end_for(board), &folder, &firmware::curl, &mut say)?
        }
    };
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    check_file(name, board)?;
    say!(out, "File:    {}", file.display());
    let mut bytes = std::fs::read(&file).map_err(|e| format!("Can't read {name}: {e}"))?;

    if let Some(flash_mb) = board.esp_flash_mb {
        // Without settings this still checks the image.
        settings_block::fill_merged(&mut bytes, settings.unwrap_or_default())?;
        esp::write(port, &bytes, flash_mb, out)?;
    } else {
        let mut package = package::read(&bytes)?;
        settings_block::fill_package(&mut package, settings.unwrap_or_default())?;
        let boot = if waiting {
            port.to_owned()
        } else {
            say!(out, "Restarting into update mode.");
            let others = others(Some(port));
            update::touch(port);
            update::wait_for_port(&others, ports, Duration::from_secs(15))?
        };
        show!(out, "Sending {} bytes: ", package.bin.len());
        update::send(&boot, &package, &mut out).map_err(|e| {
            format!("{e} To start update mode by hand, press reset twice, quickly.")
        })?;
    }
    say!(out, "Waiting for the repeater to start.");
    Ok(())
}

/// The console and name of the repeater that starts on `port`, or on the only
/// port when that one is gone.
pub(crate) fn wait_for(port: &str, within: Duration) -> Result<(Usb, String), String> {
    let deadline = Instant::now() + within;
    loop {
        std::thread::sleep(Duration::from_secs(3));
        let found = ports();
        let port = match found.as_slice() {
            [one] => one,
            _ => port,
        };
        if let Ok(mut console) = open(port)
            && let Ok(Some(name)) = console.get("name")
        {
            return Ok((console, name));
        }
        if Instant::now() >= deadline {
            return Err(
                "The firmware was written, but the repeater doesn't answer on USB. \
                Unplug it, plug it in again and read it."
                    .into(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::BOARDS;

    fn board(id: &str) -> &'static Board {
        BOARDS.iter().find(|b| b.id == id).unwrap()
    }

    #[test]
    fn only_the_file_for_a_first_installation_of_the_board_is_taken() {
        let rak = board("rak4631");
        assert!(check_file("terp-rak4631-aa-dfu-ota.zip", rak).is_ok());
        assert!(check_file("terp-rak4631-aa.uf2", rak).is_err());
        assert!(check_file("terp-solar-p1-aa-dfu-ota.zip", rak).is_err());
        assert!(check_file("mine-dfu-ota.zip", rak).is_err());
        let v3 = board("heltec-v3");
        assert!(check_file("terp-heltec-v3-aa-merged.bin", v3).is_ok());
        assert!(check_file("terp-heltec-v3-aa-upgrade.bin", v3).is_err());
        assert!(check_file("terp-heltec-v4-aa-merged.bin", v3).is_err());
    }

    #[test]
    fn known_usb_numbers_name_boards_that_exist() {
        for (vid, pid) in [
            (0x239a, 0x0029),
            (0x239a, 0x8071),
            (0x2886, 0x0059),
            (0x2886, 0x0044),
        ] {
            let (boards, _) = boards_behind(vid, pid);
            assert!(!boards.is_empty());
            assert!(boards.iter().all(|b| board(b).esp_flash_mb.is_none()));
        }
        // A serial chip as many boards have it.
        assert!(boards_behind(0x10c4, 0xea60).0.is_empty());
    }

    #[test]
    fn wrong_answers_stop_before_anything_else() {
        let mut out = Vec::new();
        let answers = Answers::new(board("rak4631"));
        assert!(
            install("/dev/none", &answers, None, &mut out)
                .unwrap_err()
                .contains("name")
        );
        assert!(out.is_empty());
    }
}
