//! This computer's Bluetooth: the bootloader of a board after `ota start`, the
//! official firmware's hand-over to it, and a companion radio.
//!
//! The Adafruit bootloader, and its OTAFIX version, advertises as `AdaDFU` at
//! the board's address plus one in the last byte, or at the address itself
//! when the official firmware handed over to it. After a lost connection it
//! advertises again, and without a working application it stays in update mode.

use std::future::Future;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use btleplug::api::{
    Central, Characteristic, Manager as _, Peripheral as _, ScanFilter, WriteType,
};
use btleplug::platform::{Adapter, Manager, Peripheral};
use futures::StreamExt;
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::ble_dfu::{self, CONTROL_POINT, Link, PACKET, SERVICE, TRIES};
use crate::companion::Transport;
use crate::nearby::{Air, WAITING};

const SCAN: Duration = Duration::from_secs(5);
const SCANS: usize = 12;
/// Far longer than a device that is still there needs for anything.
const LIMIT: Duration = Duration::from_secs(30);
/// What btleplug gives for every device on macOS, which shows no addresses.
const NO_ADDRESS: &str = "00:00:00:00:00:00";
/// What makes the official firmware restart into its bootloader.
const START_APPLICATION: [u8; 2] = [0x01, 0x04];
/// The Nordic UART service of the companion firmware, and its two characteristics.
const UART: &str = "6e400001-b5a3-f393-e0a9-e50e24dcca9e";
const UART_RX: &str = "6e400002-b5a3-f393-e0a9-e50e24dcca9e";
const UART_TX: &str = "6e400003-b5a3-f393-e0a9-e50e24dcca9e";

/// Whether an advert is a bootloader waiting for an update: by its name, or
/// its DFU service. The official firmware, after its `start ota`, has that
/// service too but calls itself `<board>_OTA`.
pub fn is_bootloader(name: &str, has_service: bool) -> bool {
    let name = name.to_uppercase();
    name.contains("DFU") || (has_service && !is_hand_over(&name))
}

/// The official firmware after `start ota`: its DFU service, as `<board>_OTA`.
pub fn is_hand_over(name: &str) -> bool {
    name.to_uppercase().ends_with("_OTA")
}

fn is_mac(address: &str) -> bool {
    let bytes = address.as_bytes();
    address != NO_ADDRESS
        && bytes.len() == 17
        && bytes.iter().enumerate().all(|(i, b)| {
            if i % 3 == 2 {
                *b == b':'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

/// The addresses where the board at `mac` advertises its bootloader.
fn near(mac: &str) -> [String; 2] {
    let last = u8::from_str_radix(&mac[15..], 16)
        .unwrap_or(0)
        .wrapping_add(1);
    [
        mac.to_uppercase(),
        format!("{}{last:02X}", mac[..15].to_uppercase()),
    ]
}

/// Which of the `addresses` waiting is our board: `None` while none waits.
/// Fails when it can't tell, as on macOS with two boards.
pub fn pick(addresses: &[String], mac: Option<&str>) -> Result<Option<usize>, String> {
    let mut waiting: Vec<usize> = (0..addresses.len()).collect();
    if let Some(mac) = mac.filter(|m| is_mac(m))
        && !waiting.is_empty()
        && addresses.iter().all(|a| is_mac(a))
    {
        let near = near(mac);
        waiting.retain(|&i| near.contains(&addresses[i].to_uppercase()));
    }
    match waiting.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(*one)),
        many => Err(format!(
            "{} boards wait for an update over Bluetooth, and this computer can't tell which one is ours, so it sends nothing. {WAITING}",
            many.len()
        )),
    }
}

/// Whether there is a companion radio. Fails with their names when there are more.
fn only(names: &[&str]) -> Result<bool, String> {
    match names {
        [] => Ok(false),
        [_] => Ok(true),
        many => Err(format!(
            "More than one companion radio is near: {}. Choose one with --ble <name>.",
            many.join(", ")
        )),
    }
}

fn uuid(text: &str) -> Uuid {
    Uuid::from_str(text).expect("a valid UUID")
}

fn bt(e: btleplug::Error) -> String {
    format!("Bluetooth: {e}")
}

/// Runs `what`, for at most `limit`: when the connection breaks, it may never end.
fn within<T>(
    runtime: &Runtime,
    limit: Duration,
    what: impl Future<Output = btleplug::Result<T>>,
) -> Result<T, String> {
    runtime
        .block_on(async { tokio::time::timeout(limit, what).await })
        .map_err(|_| "Bluetooth: the connection broke.".to_owned())?
        .map_err(bt)
}

/// A device seen in a scan.
pub struct Advert {
    device: Peripheral,
    address: String,
    /// The name it advertises, which may be empty.
    pub name: String,
    services: Vec<Uuid>,
}

/// This computer's Bluetooth adapter.
#[derive(Clone)]
pub struct Radio {
    runtime: Rc<Runtime>,
    adapter: Adapter,
}

impl Radio {
    /// The first adapter.
    pub fn new() -> Result<Self, String> {
        let runtime = Rc::new(Runtime::new().map_err(|e| e.to_string())?);
        let adapter = runtime.block_on(async {
            let manager = Manager::new().await.map_err(bt)?;
            manager
                .adapters()
                .await
                .map_err(bt)?
                .into_iter()
                .next()
                .ok_or_else(|| "This computer has no Bluetooth.".to_owned())
        })?;
        Ok(Self { runtime, adapter })
    }

    /// What advertises within `time`.
    fn scan(&self, time: Duration) -> Result<Vec<Advert>, String> {
        self.runtime.block_on(async {
            self.adapter
                .start_scan(ScanFilter::default())
                .await
                .map_err(bt)?;
            tokio::time::sleep(time).await;
            let mut found = Vec::new();
            for device in self.adapter.peripherals().await.map_err(bt)? {
                if let Ok(Some(about)) = device.properties().await {
                    let name = about.local_name.unwrap_or_default();
                    found.push(Advert {
                        address: device.address().to_string(),
                        device,
                        name,
                        services: about.services,
                    });
                }
            }
            Ok(found)
        })
    }

    /// The one device for which `wanted` holds, within a minute.
    fn find(
        &self,
        wanted: impl Fn(&Advert) -> bool,
        mac: Option<&str>,
        what: &str,
    ) -> Result<Advert, String> {
        for _ in 0..SCANS {
            let mut adverts: Vec<Advert> =
                self.scan(SCAN)?.into_iter().filter(|a| wanted(a)).collect();
            let addresses: Vec<String> = adverts.iter().map(|a| a.address.clone()).collect();
            if let Some(at) = pick(&addresses, mac)? {
                let _ = self.runtime.block_on(self.adapter.stop_scan());
                return Ok(adverts.swap_remove(at));
            }
        }
        Err(format!("Found no {what} over Bluetooth. {WAITING}"))
    }

    fn connect(&self, device: &Peripheral) -> Result<(), String> {
        within(&self.runtime, LIMIT, async {
            device.connect().await?;
            device.discover_services().await
        })
    }

    /// Subscribes to `id` and passes its notifications on.
    fn listen(
        &self,
        device: &Peripheral,
        id: &str,
    ) -> Result<(Characteristic, Receiver<Vec<u8>>), String> {
        let wanted = device
            .characteristics()
            .into_iter()
            .find(|c| c.uuid == uuid(id))
            .ok_or("The device lacks the service it advertises.")?;
        within(&self.runtime, LIMIT, async {
            device.subscribe(&wanted).await?;
            let mut stream = device.notifications().await?;
            let (tell, notes) = channel();
            let id = wanted.uuid;
            tokio::spawn(async move {
                while let Some(note) = stream.next().await {
                    if note.uuid == id && tell.send(note.value).is_err() {
                        break;
                    }
                }
            });
            Ok((wanted.clone(), notes))
        })
    }

    fn bootloader(
        &self,
        mac: Option<&str>,
        say: &mut dyn FnMut(&str),
    ) -> Result<Bootloader, String> {
        let service = uuid(SERVICE);
        let advert = self.find(
            |a| is_bootloader(&a.name, a.services.contains(&service)),
            mac,
            "board waiting for an update",
        )?;
        say(&format!(
            "Found {}.",
            if advert.name.is_empty() {
                "a bootloader"
            } else {
                &advert.name
            }
        ));
        self.connect(&advert.device)?;
        let (control, notes) = self.listen(&advert.device, CONTROL_POINT)?;
        let packet = advert
            .device
            .characteristics()
            .into_iter()
            .find(|c| c.uuid == uuid(PACKET))
            .ok_or("The board has no DFU service.")?;
        Ok(Bootloader {
            runtime: self.runtime.clone(),
            device: advert.device,
            control,
            packet,
            notes,
        })
    }

    /// The companion radios that advertise now.
    pub fn companions(&self) -> Result<Vec<Advert>, String> {
        let service = uuid(UART);
        let mut found = self.scan(SCAN)?;
        let _ = self.runtime.block_on(self.adapter.stop_scan());
        found.retain(|a| a.services.contains(&service));
        Ok(found)
    }

    /// Connects to a companion radio: the one nearby, or the one with `name`.
    pub fn companion(&self, name: Option<&str>) -> Result<CompanionLink, String> {
        for _ in 0..SCANS {
            let mut found = self.companions()?;
            found.retain(|a| name.is_none_or(|n| a.name == n || a.address == n));
            let names: Vec<&str> = found.iter().map(|a| a.name.as_str()).collect();
            if only(&names)? {
                return self.link(&found[0]);
            }
        }
        Err("Found no companion radio over Bluetooth. Turn it on, bring it near, and disconnect the MeshCore app.".into())
    }

    /// Connects to a companion radio that was found.
    pub fn link(&self, advert: &Advert) -> Result<CompanionLink, String> {
        let (rx, notes) = self.uart(&advert.device)?;
        Ok(CompanionLink {
            radio: self.clone(),
            device: advert.device.clone(),
            rx,
            notes,
        })
    }

    /// Connects to a companion: where to write to it, and what it notifies.
    fn uart(&self, device: &Peripheral) -> Result<(Characteristic, Receiver<Vec<u8>>), String> {
        self.connect(device)?;
        let (_, notes) = self.listen(device, UART_TX)?;
        let rx = device
            .characteristics()
            .into_iter()
            .find(|c| c.uuid == uuid(UART_RX))
            .ok_or("The companion has no UART service.")?;
        Ok((rx, notes))
    }
}

/// Finds the one bootloader nearby and connects to it. The official firmware,
/// when it waits after `start ota`, is first asked for its bootloader.
pub fn connect(say: &mut dyn FnMut(&str)) -> Result<Bootloader, String> {
    let mut radio = Radio::new()?;
    let service = uuid(SERVICE);
    let near = radio.scan(SCAN)?;
    if near.iter().any(|a| is_hand_over(&a.name))
        && !near
            .iter()
            .any(|a| is_bootloader(&a.name, a.services.contains(&service)))
    {
        radio.hand_over(None, say)?;
    }
    radio.bootloader(None, say)
}

/// A connection to a bootloader, as [`Link`] wants it.
pub struct Bootloader {
    runtime: Rc<Runtime>,
    device: Peripheral,
    control: Characteristic,
    packet: Characteristic,
    notes: Receiver<Vec<u8>>,
}

impl Link for Bootloader {
    fn control(&mut self, data: &[u8]) -> Result<(), String> {
        let write = self
            .device
            .write(&self.control, data, WriteType::WithResponse);
        within(&self.runtime, LIMIT, write)
    }

    fn packet(&mut self, data: &[u8]) -> Result<(), String> {
        let write = self
            .device
            .write(&self.packet, data, WriteType::WithoutResponse);
        within(&self.runtime, LIMIT, write)
    }

    fn notification(&mut self, within: Duration) -> Option<Vec<u8>> {
        self.notes.recv_timeout(within).ok()
    }

    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

impl Drop for Bootloader {
    fn drop(&mut self) {
        let _ = within(&self.runtime, LIMIT, self.device.disconnect());
    }
}

/// A companion over Bluetooth: one frame per write and per notification.
pub struct CompanionLink {
    radio: Radio,
    device: Peripheral,
    rx: Characteristic,
    notes: Receiver<Vec<u8>>,
}

impl Transport for CompanionLink {
    fn send(&mut self, frame: &[u8]) -> Result<(), String> {
        let write = self.device.write(&self.rx, frame, WriteType::WithResponse);
        within(&self.radio.runtime, LIMIT, write)
            .map_err(|_| "Lost the connection to the companion.".to_owned())
    }

    fn recv(&mut self, within: Duration) -> Result<Option<Vec<u8>>, String> {
        match self.notes.recv_timeout(within) {
            Ok(frame) => Ok(Some(frame)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => Err("Lost the connection to the companion.".into()),
        }
    }

    fn reconnect(&mut self) -> Result<(), String> {
        // With its receiver gone, nothing reads the old notifications.
        self.notes = channel().1;
        let _ = within(&self.radio.runtime, LIMIT, self.device.disconnect());
        // Scanned again, as Bluetooth switched off and on forgets the devices
        // until a scan finds them. Not seen, the one of before is tried.
        let id = self.device.id();
        let found = self.radio.companions()?;
        if let Some(advert) = found.into_iter().find(|a| a.device.id() == id) {
            self.device = advert.device;
        }
        (self.rx, self.notes) = self.radio.uart(&self.device)?;
        Ok(())
    }
}

impl Drop for CompanionLink {
    fn drop(&mut self) {
        let _ = within(&self.radio.runtime, LIMIT, self.device.disconnect());
    }
}

impl Air for Radio {
    fn ready(&mut self) -> Result<(), String> {
        let service = uuid(SERVICE);
        let waiting = self.scan(SCAN)?.into_iter().find(|a| {
            is_bootloader(&a.name, a.services.contains(&service)) || is_hand_over(&a.name)
        });
        match waiting {
            Some(a) => Err(format!(
                "{} nearby already waits for an update over Bluetooth, and could be taken for this one. Finish or restart it first.",
                if a.name.is_empty() {
                    "A board"
                } else {
                    &a.name
                }
            )),
            None => Ok(()),
        }
    }

    fn hand_over(&mut self, mac: Option<&str>, say: &mut dyn FnMut(&str)) -> Result<(), String> {
        let advert = self.find(
            |a| is_hand_over(&a.name),
            mac,
            "repeater waiting for an update",
        )?;
        say("Restarting it into its bootloader.");
        self.connect(&advert.device)
            .map_err(|e| format!("Can't connect to the repeater over Bluetooth: {e}"))?;
        // The restart may cut the answer off; finding the bootloader tells.
        if let Ok((control, _notes)) = self.listen(&advert.device, CONTROL_POINT) {
            let write = advert
                .device
                .write(&control, &START_APPLICATION, WriteType::WithResponse);
            let _ = within(&self.runtime, LIMIT, write);
        }
        let _ = within(&self.runtime, LIMIT, advert.device.disconnect());
        Ok(())
    }

    fn install(
        &mut self,
        bin: &[u8],
        dat: &[u8],
        mac: Option<&str>,
        say: &mut dyn FnMut(&str),
        sent: &mut dyn FnMut(usize, usize),
    ) -> Result<(), String> {
        for attempt in 1..=TRIES {
            let mut percent = 0;
            let result = self.bootloader(mac, say).and_then(|mut link| {
                say(&format!(
                    "Sending the firmware to the bootloader ({attempt} of {TRIES})."
                ));
                let mut shown = 0;
                ble_dfu::send(&mut link, bin, dat, &mut |done, all| {
                    sent(done, all);
                    percent = done * 100 / all.max(1);
                    let quarter = done * 4 / all;
                    if (1..4).contains(&quarter) && quarter != shown {
                        shown = quarter;
                        say(&format!("Sent {}%.", quarter * 25));
                    }
                })
            });
            match result {
                Ok(()) => return Ok(()),
                Err(e) => say(&format!("The transfer failed at {percent}%: {e}")),
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        Err(format!("The transfer failed {TRIES} times. {WAITING}"))
    }

    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_connection_ends_the_wait() {
        let runtime = Runtime::new().unwrap();
        let never = std::future::pending::<btleplug::Result<()>>();
        let error = within(&runtime, Duration::from_millis(10), never).unwrap_err();
        assert!(error.contains("broke"), "{error}");
    }

    #[test]
    fn bootloaders_are_told_from_the_official_firmware_waiting() {
        assert!(is_bootloader("AdaDFU", false));
        assert!(is_bootloader("", true));
        assert!(
            !is_bootloader("RAK4631_OTA", true),
            "the official firmware, before its hand-over"
        );
        assert!(is_hand_over("RAK4631_OTA"));
        assert!(!is_bootloader("NL-TEST-01", false));
    }

    #[test]
    fn two_companions_are_named() {
        assert_eq!(only(&[]), Ok(false));
        assert_eq!(only(&["MeshCore-A"]), Ok(true));
        let error = only(&["MeshCore-A", "MeshCore-B"]).unwrap_err();
        assert!(error.contains("MeshCore-A, MeshCore-B"), "{error}");
        assert!(error.contains("--ble"), "{error}");
    }

    #[test]
    fn the_bootloader_is_at_the_address_or_one_further() {
        let at = |list: &[&str], mac| {
            pick(
                &list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
                mac,
            )
        };
        let mac = Some("AA:BB:CC:DD:EE:FF");
        assert_eq!(
            at(&["11:22:33:44:55:66", "AA:BB:CC:DD:EE:00"], mac),
            Ok(Some(1)),
            "one further wraps"
        );
        assert_eq!(at(&["aa:bb:cc:dd:ee:ff"], mac), Ok(Some(0)));
        assert_eq!(
            at(&["11:22:33:44:55:66"], mac),
            Ok(None),
            "another board is not ours"
        );
        assert_eq!(at(&[], mac), Ok(None));
        assert!(at(&["A", "B"], None).unwrap_err().contains("2 boards wait"));
        assert!(
            at(&[NO_ADDRESS, NO_ADDRESS], mac).is_err(),
            "macOS shows no addresses"
        );
        assert_eq!(at(&[NO_ADDRESS], mac), Ok(Some(0)));
    }
}
