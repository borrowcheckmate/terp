//! `terp update`: an nRF board on USB, from a `-dfu-ota.zip`, with its key and
//! settings read before and checked after.

use std::io::Write;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::console::Console;
use crate::dfu::{self, Stage};
use crate::package::Package;

/// What a repeater is before and after.
#[derive(PartialEq)]
pub struct Snapshot {
    pub version: String,
    pub public_key: String,
    /// `export config`, which leaves the secrets out, as sorted lines.
    pub settings: Vec<String>,
}

/// Reads what an update must keep.
pub fn snapshot<P: std::io::Read + Write>(console: &mut Console<P>) -> Result<Snapshot, String> {
    let fail = |e: crate::console::Error| e.to_string();
    let version = console.command("ver").map_err(fail)?;
    let public_key = console.get("public.key").map_err(fail)?.unwrap_or_default();
    let mut settings: Vec<String> = console
        .command("export config")
        .map_err(fail)?
        .lines()
        .map(|l| l.trim().trim_start_matches("> ").to_owned())
        .filter(|l| l.contains('='))
        // Terp had these settings until December 2026, so an update takes them away.
        .filter(|l| !l.starts_with("firmware.ident=") && !l.starts_with("mailbox="))
        .collect();
    settings.sort();
    Ok(Snapshot {
        version,
        public_key,
        settings,
    })
}

/// What changed in settings that should not have, one line each. A setting that
/// only the newer firmware has is no change.
pub fn differences(before: &Snapshot, after: &Snapshot) -> Vec<String> {
    let mut found = Vec::new();
    if before.public_key != after.public_key {
        found.push(format!(
            "The public key changed: {} -> {}",
            before.public_key, after.public_key
        ));
    }
    for line in &before.settings {
        if !after.settings.contains(line) {
            found.push(format!("Before, not after: {line}"));
        }
    }
    for line in &after.settings {
        let key = line.split('=').next();
        let known = before
            .settings
            .iter()
            .any(|old| old.split('=').next() == key);
        if known && !before.settings.contains(line) {
            found.push(format!("After, not before: {line}"));
        }
    }
    found
}

/// Opening at 1200 baud and closing restarts a board with Terp or Adafruit's
/// Arduino core, so the official firmware too, into update mode. Closing
/// drops DTR, and the board restarts when it sees that. Dropping it while the
/// port is open instead makes the board go away under an open port, which
/// crashed macOS in its USB serial driver.
pub fn touch(port: &str) {
    let serial = serialport::new(port, 1200)
        .timeout(Duration::from_millis(100))
        .dtr_on_open(true)
        .open();
    sleep(Duration::from_millis(100));
    drop(serial);
}

/// Waits for exactly one USB port besides `others`, after the old one went away.
pub fn wait_for_port(
    others: &[String],
    ports: impl Fn() -> Vec<String>,
    within: Duration,
) -> Result<String, String> {
    // A restart takes the port away first; on macOS the new one may have its name.
    sleep(Duration::from_millis(1500));
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        let mut found = ports();
        found.retain(|port| !others.contains(port));
        if let [one] = found.as_slice() {
            // Give the new port a moment before it is opened.
            sleep(Duration::from_millis(500));
            return Ok(one.clone());
        }
        sleep(Duration::from_millis(250));
    }
    Err("No single USB port came back. Is the board in update mode?".into())
}

/// Sends the package to a board that is in update mode on `port`.
pub fn send(port: &str, package: &Package, out: &mut impl Write) -> Result<(), String> {
    let mut serial = serialport::new(port, 115_200)
        .timeout(Duration::from_millis(50))
        .dtr_on_open(true)
        .open()
        .map_err(|e| format!("Can't open the bootloader on {port}: {e}"))?;
    sleep(Duration::from_millis(100));
    let mut shown = usize::MAX;
    let result = dfu::transfer(
        &mut serial,
        &package.bin,
        &package.dat,
        Duration::from_secs(1),
        &sleep,
        &mut |done, all| {
            let percent = done * 100 / all;
            if percent / 10 != shown {
                shown = percent / 10;
                let _ = write!(out, "{percent}% ");
                let _ = out.flush();
            }
        },
    );
    let _ = writeln!(out);
    if result.is_ok() {
        // The bootloader writes the last pages and restarts; close only after that.
        sleep(dfu::activate(package.bin.len()));
    }
    result.map_err(|stage| match stage {
        Stage::Start => "The bootloader didn't answer. Nothing changed on the board.".to_owned(),
        Stage::Transfer => {
            "The transfer broke off. The bootloader waits; run the update again.".to_owned()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(key: &str, settings: &[&str]) -> Snapshot {
        Snapshot {
            version: "v".into(),
            public_key: key.into(),
            settings: settings.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn another_usb_device_is_not_taken_for_the_board() {
        let wait = |others: &[&str], ports: &[&str]| {
            let owned = |list: &[&str]| list.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
            wait_for_port(&owned(others), || owned(ports), Duration::from_millis(300))
        };
        assert_eq!(wait(&["radio"], &["board", "radio"]).unwrap(), "board");
        assert!(wait(&["radio"], &["radio"]).is_err());
        assert!(wait(&[], &["board", "radio"]).is_err());
    }

    #[test]
    fn differences_name_what_changed() {
        let before = snap("aa", &["name=A", "repeat=on"]);
        assert!(differences(&before, &snap("aa", &["name=A", "repeat=on"])).is_empty());
        let after = snap("bb", &["name=A", "repeat=off"]);
        let found = differences(&before, &after);
        assert_eq!(found.len(), 3);
        assert!(found[0].starts_with("The public key changed"));
        assert!(found.contains(&"Before, not after: repeat=on".to_owned()));
        let newer = snap("aa", &["name=A", "repeat=on", "room=off"]);
        assert!(differences(&before, &newer).is_empty());
    }
}
