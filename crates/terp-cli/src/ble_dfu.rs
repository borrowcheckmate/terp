//! Nordic's legacy DFU over Bluetooth, which the OTAFIX bootloader of nRF
//! boards takes after `ota start`. Ported from `nrf_ota` 0.6.0 (Apache-2.0,
//! https://github.com/OpenDisplay-org/nrf-ota).

use std::time::Duration;

/// The service the bootloader advertises.
pub const SERVICE: &str = "00001530-1212-efde-1523-785feabcd123";
/// Commands go here, and answers come back as notifications.
pub const CONTROL_POINT: &str = "00001531-1212-efde-1523-785feabcd123";
/// Sizes, the init packet and the firmware go here, without answers.
pub const PACKET: &str = "00001532-1212-efde-1523-785feabcd123";

const START_DFU: u8 = 0x01;
const INIT_PARAMS: u8 = 0x02;
const RECEIVE_FIRMWARE: u8 = 0x03;
const VALIDATE: u8 = 0x04;
const ACTIVATE_AND_RESET: u8 = 0x05;
const RESET: u8 = 0x06;
const RECEIPT_REQUEST: u8 = 0x08;
const RESPONSE: u8 = 0x10;
const RECEIPT: u8 = 0x11;
const SUCCESS: u8 = 0x01;
/// The answer to a start after a transfer that broke off.
const INVALID_STATE: u8 = 0x02;
const APPLICATION: u8 = 0x04;
const CHUNK: usize = 20;
const WAIT: Duration = Duration::from_secs(30);
/// How often to try a transfer. After one that broke off, the next try only
/// restarts the bootloader.
pub const TRIES: usize = 5;

/// Packets between receipts. macOS loses writes without answer above 8.
pub const RECEIPT_EVERY: u16 = if cfg!(target_os = "macos") { 8 } else { 10 };

/// A connection to the bootloader's DFU service.
pub trait Link {
    /// Writes to the control point, and waits until the bootloader took it.
    fn control(&mut self, data: &[u8]) -> Result<(), String>;
    /// Writes to the packet characteristic, without waiting for an answer.
    fn packet(&mut self, data: &[u8]) -> Result<(), String>;
    /// The next notification of the control point, `None` after `within`.
    fn notification(&mut self, within: Duration) -> Option<Vec<u8>>;
    /// Waits, so the bootloader keeps up where it gives no answer.
    fn pause(&mut self, time: Duration);
}

fn answer(link: &mut impl Link, what: &str) -> Result<Vec<u8>, String> {
    link.notification(WAIT)
        .ok_or_else(|| format!("The bootloader didn't answer {what}."))
}

fn accepted(link: &mut impl Link, what: &str) -> Result<(), String> {
    let got = answer(link, what)?;
    match got.get(2) {
        Some(&SUCCESS | &INVALID_STATE) => Ok(()),
        _ => Err(format!("The bootloader refused {what}: {got:02x?}")),
    }
}

/// Sends the firmware and its init packet, and starts it. `progress` hears
/// the bytes sent and the total.
pub fn send(
    link: &mut impl Link,
    bin: &[u8],
    init: &[u8],
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), String> {
    link.control(&[START_DFU, APPLICATION])?;
    let mut sizes = vec![0u8; 8];
    sizes.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    link.packet(&sizes)?;
    let got = answer(link, "the start")?;
    if got.get(2) == Some(&INVALID_STATE) {
        // It would add this firmware to what it has of the last one. That one
        // erased the application, so it comes back in update mode.
        let _ = link.control(&[RESET]);
        link.pause(Duration::from_secs(3));
        return Err("The bootloader had part of an earlier transfer, and restarts.".into());
    }
    if got.get(2) != Some(&SUCCESS) {
        return Err(format!("The bootloader refused the start: {got:02x?}"));
    }

    link.control(&[INIT_PARAMS, 0])?;
    link.pause(Duration::from_millis(50));
    for (i, chunk) in init.chunks(CHUNK).enumerate() {
        if i > 0 {
            link.pause(Duration::from_millis(20));
        }
        link.packet(chunk)?;
    }
    link.pause(Duration::from_millis(50));
    link.control(&[INIT_PARAMS, 1])?;
    accepted(link, "the init packet")?;

    let every = RECEIPT_EVERY.to_le_bytes();
    link.control(&[RECEIPT_REQUEST, every[0], every[1]])?;
    link.control(&[RECEIVE_FIRMWARE])?;
    let mut sent = 0;
    for (i, chunk) in bin.chunks(CHUNK).enumerate() {
        link.packet(chunk)?;
        sent += chunk.len();
        if sent < bin.len() && (i + 1) % usize::from(RECEIPT_EVERY) == 0 {
            let receipt = answer(link, "a part of the firmware")?;
            if receipt.first() == Some(&RECEIPT) && receipt.len() >= 5 {
                let got =
                    u32::from_le_bytes([receipt[1], receipt[2], receipt[3], receipt[4]]) as usize;
                if got != sent {
                    // Writes without answer that are lost can't be sent again.
                    return Err(format!(
                        "The bootloader got {got} of {sent} bytes. Send it again."
                    ));
                }
            }
        }
        progress(sent, bin.len());
    }
    let mut done = answer(link, "the end of the firmware")?;
    if done.first() == Some(&RECEIPT) {
        done = answer(link, "the end of the firmware")?;
    }
    if done.get(..2) != Some(&[RESPONSE, RECEIVE_FIRMWARE])
        || !matches!(done.get(2), Some(&SUCCESS | &INVALID_STATE))
    {
        return Err(format!("The bootloader refused the firmware: {done:02x?}"));
    }

    link.control(&[VALIDATE])?;
    let checked = answer(link, "the check")?;
    if checked.get(2) != Some(&SUCCESS) {
        return Err(format!(
            "The firmware arrived incomplete or damaged ({checked:02x?}). Send it again."
        ));
    }
    // The bootloader restarts at once, which may cut off this write's answer.
    let _ = link.control(&[ACTIVATE_AND_RESET]);
    link.pause(Duration::from_secs(1));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dfu::crc16;
    use std::collections::VecDeque;

    /// A bootloader as `dfu_transport_ble.c` of the Nordic SDK 11 behaves for an
    /// application. `lose` drops that firmware packet, counted from 0.
    #[derive(Default)]
    struct Bootloader {
        size: usize,
        init: Vec<u8>,
        image: Vec<u8>,
        state: u8,
        every: usize,
        count: usize,
        notes: VecDeque<Vec<u8>>,
        lose: Option<usize>,
        started: bool,
        silent: bool,
        /// The connection breaks at that firmware packet.
        breaks: Option<usize>,
    }

    impl Link for Bootloader {
        fn control(&mut self, data: &[u8]) -> Result<(), String> {
            match data {
                [RESET] => *self = Self::default(),
                [START_DFU, APPLICATION] => self.state = START_DFU,
                [INIT_PARAMS, 0] => self.state = INIT_PARAMS,
                [INIT_PARAMS, 1] => self.notes.push_back(vec![RESPONSE, INIT_PARAMS, SUCCESS]),
                [RECEIPT_REQUEST, a, b] => self.every = usize::from(u16::from_le_bytes([*a, *b])),
                [RECEIVE_FIRMWARE] => self.state = RECEIVE_FIRMWARE,
                [VALIDATE] => {
                    let crc = u16::from_le_bytes([
                        self.init[self.init.len() - 2],
                        self.init[self.init.len() - 1],
                    ]);
                    let ok = self.image.len() == self.size && crc16(&self.image) == crc;
                    self.notes.push_back(vec![
                        RESPONSE,
                        VALIDATE,
                        if ok { SUCCESS } else { INVALID_STATE },
                    ]);
                }
                [ACTIVATE_AND_RESET] => self.started = true,
                other => return Err(format!("unexpected {other:02x?}")),
            }
            Ok(())
        }

        fn packet(&mut self, data: &[u8]) -> Result<(), String> {
            match self.state {
                START_DFU if self.size > 0 => {
                    self.notes
                        .push_back(vec![RESPONSE, START_DFU, INVALID_STATE]);
                }
                START_DFU => {
                    self.size = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
                    self.notes.push_back(vec![RESPONSE, START_DFU, SUCCESS]);
                }
                INIT_PARAMS => self.init.extend_from_slice(data),
                RECEIVE_FIRMWARE => {
                    self.count += 1;
                    if self.breaks == Some(self.count - 1) {
                        self.notes.clear();
                        return Err("Lost the connection.".into());
                    }
                    if self.lose != Some(self.count - 1) {
                        self.image.extend_from_slice(data);
                    }
                    if self.count.is_multiple_of(self.every) {
                        let mut r = vec![RECEIPT];
                        r.extend_from_slice(&(self.image.len() as u32).to_le_bytes());
                        self.notes.push_back(r);
                    }
                    if self.image.len() == self.size {
                        self.notes
                            .push_back(vec![RESPONSE, RECEIVE_FIRMWARE, SUCCESS]);
                    }
                }
                _ => return Err("packet before a command".into()),
            }
            Ok(())
        }

        fn notification(&mut self, _: Duration) -> Option<Vec<u8>> {
            if self.silent {
                None
            } else {
                self.notes.pop_front()
            }
        }

        fn pause(&mut self, _: Duration) {}
    }

    fn package(len: usize) -> (Vec<u8>, Vec<u8>) {
        let bin: Vec<u8> = (0..len).map(|i| (i * 13 % 256) as u8).collect();
        let mut init = vec![
            0x52, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1, 0, 0xfe, 0xff,
        ];
        init.extend_from_slice(&crc16(&bin).to_le_bytes());
        (bin, init)
    }

    #[test]
    fn the_firmware_arrives_whole_and_is_started() {
        for len in [20 * 8, 5000, 20 * 8 * 3 + 7] {
            let (bin, init) = package(len);
            let mut boot = Bootloader::default();
            send(&mut boot, &bin, &init, &mut |_, _| {}).unwrap();
            assert_eq!(boot.image, bin, "{len} bytes");
            assert_eq!(boot.init, init);
            assert!(boot.started);
        }
    }

    #[test]
    fn a_lost_packet_stops_before_the_firmware_is_started() {
        let (bin, init) = package(5000);
        let mut boot = Bootloader {
            lose: Some(3),
            ..Default::default()
        };
        let error = send(&mut boot, &bin, &init, &mut |_, _| {}).unwrap_err();
        let sent = CHUNK * usize::from(RECEIPT_EVERY);
        assert!(error.contains(&format!("of {sent} bytes")), "{error}");
        assert!(!boot.started);
    }

    #[test]
    fn a_transfer_that_broke_off_can_be_sent_again() {
        let (bin, init) = package(5000);
        let mut boot = Bootloader {
            breaks: Some(100),
            ..Default::default()
        };
        let mut again = || send(&mut boot, &bin, &init, &mut |_, _| {});
        assert!(again().unwrap_err().contains("Lost"));
        assert!(again().unwrap_err().contains("restarts"));
        again().unwrap();
        assert_eq!(boot.image, bin);
        assert!(boot.started);
    }

    #[test]
    fn a_silent_bootloader_is_reported() {
        let (bin, init) = package(100);
        let mut boot = Bootloader {
            silent: true,
            ..Default::default()
        };
        assert!(
            send(&mut boot, &bin, &init, &mut |_, _| {})
                .unwrap_err()
                .contains("didn't answer the start")
        );
    }
}
