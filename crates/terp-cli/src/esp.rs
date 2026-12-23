//! Writing the flash of a Heltec board over USB, with Espressif's own library.

use std::io::Write;
use std::time::Duration;

use espflash::connection::{Connection, ResetAfterOperation, ResetBeforeOperation};
use espflash::flasher::Flasher;
use espflash::target::{Chip, ProgressCallbacks};
use serialport::{SerialPortType, UsbPortInfo};

use crate::install::{say, show};

/// Where the settings start (`crates/terp-esp32/partitions.csv`), and those
/// of the official firmware. A write must stay in front.
const IMAGE_END: usize = 0x62_0000;
const DOWNLOAD_MODE: &str = "Hold the PRG button (also called BOOT or USER), press RST once, \
    let go of PRG, and try again.";

/// Writes a `-merged.bin` to the start of the flash, compares it, and restarts
/// the board. Refuses another chip or size of flash before it writes.
pub fn write(port: &str, image: &[u8], flash_mb: u32, out: &mut dyn Write) -> Result<(), String> {
    if image.len() > IMAGE_END {
        return Err("This file is so large that it would overwrite the settings.".into());
    }
    let serial = serialport::new(port, 115_200)
        .timeout(Duration::from_secs(3))
        .open_native()
        .map_err(|e| format!("Can't open {port}: {e}"))?;
    let (after, before) = (
        ResetAfterOperation::HardReset,
        ResetBeforeOperation::DefaultReset,
    );
    let connection = Connection::new(serial, usb_info(port), after, before, 115_200);
    let mut flasher = Flasher::connect(
        connection,
        true,
        true,
        false,
        Some(Chip::Esp32s3),
        Some(460_800),
    )
    .map_err(|e| {
        format!("The board didn't answer as an ESP32-S3: {e}. Nothing was written. {DOWNLOAD_MODE}")
    })?;
    let found = flasher.flash_detect().ok().flatten().ok_or(format!(
        "Can't read the size of the board's flash. Nothing was written. {DOWNLOAD_MODE}"
    ))?;
    if found.size() != flash_mb << 20 {
        return Err(format!(
            "This board has {} MB of flash, and the chosen one {flash_mb} MB. Nothing was written. Choose your own board.",
            found.size() >> 20
        ));
    }
    show!(out, "Writing {} bytes: ", image.len());
    let mut progress = Progress {
        out,
        total: 1,
        shown: 0,
    };
    let result = flasher.write_bin_to_flash(0, image, &mut progress);
    say!(out, "");
    result.map_err(|e| {
        format!("Writing broke off: {e}. The board can be brought back: try again. If it doesn't answer: {DOWNLOAD_MODE}")
    })?;
    // The port closes right after this.
    if flasher.connection().reset().is_err() {
        say!(out, "Written. Press RST on the board to start it.");
    }
    Ok(())
}

/// What the library picks its way to restart a board by.
fn usb_info(port: &str) -> UsbPortInfo {
    let ports = serialport::available_ports().unwrap_or_default();
    let info = ports
        .into_iter()
        .find(|p| p.port_name == port)
        .map(|p| p.port_type);
    match info {
        Some(SerialPortType::UsbPort(info)) => info,
        _ => UsbPortInfo {
            vid: 0,
            pid: 0,
            serial_number: None,
            manufacturer: None,
            product: None,
        },
    }
}

struct Progress<'a> {
    out: &'a mut dyn Write,
    total: usize,
    shown: usize,
}

impl ProgressCallbacks for Progress<'_> {
    fn init(&mut self, _addr: u32, total: usize) {
        self.total = total.max(1);
    }
    fn update(&mut self, current: usize) {
        let tenths = current * 10 / self.total;
        if tenths > self.shown {
            self.shown = tenths;
            show!(self.out, "{}% ", tenths * 10);
        }
    }
    fn verifying(&mut self) {
        show!(self.out, "Checking. ");
    }
    fn finish(&mut self, _skipped: bool) {}
}
