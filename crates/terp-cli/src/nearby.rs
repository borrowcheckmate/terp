//! `terp nearby`: reads a repeater over the mesh through a companion radio,
//! saves its settings, and with a firmware updates an nRF board over this
//! computer's Bluetooth, then checks that it came back the same.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use crate::companion::{Companion, Contact, REPEATER, Transport};

/// Settings that both firmwares may know. Secrets are left out: they would
/// end up in a file on this computer.
pub const SETTINGS: [&str; 57] = [
    "name",
    "radio",
    "tx",
    "lat",
    "lon",
    "repeat",
    "advert.interval",
    "flood.advert.interval",
    "af",
    "owner.info",
    "flood.max.unscoped",
    "flood.max.advert",
    "path.hash.mode",
    "multi.acks",
    "loop.detect",
    "dutycycle",
    "rxdelay",
    "txdelay",
    "direct.txdelay",
    "agc.reset.interval",
    "int.thresh",
    "radio.rxgain",
    "radio.rxps",
    "allow.read.only",
    "flood.max",
    "bridge.type",
    "bridge.enabled",
    "bridge.delay",
    "bridge.source",
    "bridge.baud",
    "bridge.channel",
    "adc.multiplier",
    "wifi.ssid",
    "wifi.telnet",
    "usb.console",
    "bat.gate",
    "bat.gate.cut",
    "bat.gate.resume",
    "lowvoltage.enabled",
    "lowvoltage.sleep",
    "lowvoltage.wake",
    "lowvoltage.interval",
    "sensor.interval",
    "tier",
    "dc.gate",
    "dc.gate.thresh",
    "dc.gate.hyst",
    "room",
    "room.name",
    "room.read.only",
    "advert.limit",
    "clock.mesh",
    "direct.resend",
    "flood.resend",
    "flood.skip",
    "radio.preamble",
    "ntp",
];
/// `get` keys deliberately not copied: secrets, what `radio` already holds,
/// and read-only status. A test checks cli.rs against both lists.
pub const NOT_COPIED: [&str; 11] = [
    "public.key",
    "prv.key",
    "password",
    "ro.password",
    "wifi.pass",
    "freq",
    "status",
    "bat.gate.status",
    "dc.gate.status",
    "room.password",
    "room.status",
];
/// Read with `filter …`, written back as `filter …` lines.
const FILTERS: [&str; 3] = ["malformed", "age", "rate"];
/// Below this the board could die halfway, and a half update needs a visit.
const MIN_BATTERY_MV: u16 = 3600;
/// The bootloader that keeps waiting after a failed transfer from `ota start`.
const SAFE_BOOTLOADER: &str = "OTAFIX";
const LOGINS: usize = 6;
/// How often one question goes out at most, as the mesh loses some.
const ASKS: usize = 4;

/// After `ota start`: Terp has restarted into the bootloader, the official
/// firmware waits for a connection until it restarts.
pub const WAITING: &str = "The repeater may wait for its firmware: run `terp update --bluetooth` with the file near it, or install it over USB.";

/// The questions of one reading: `board`, `ver`, the key, the settings and
/// filters, and the battery.
const QUESTIONS: usize = SETTINGS.len() + FILTERS.len() + 5;

/// This computer's Bluetooth, as the update needs it.
pub trait Air {
    /// Fails when Bluetooth doesn't work, or another board already waits for
    /// an update, which could be taken for ours.
    fn ready(&mut self) -> Result<(), String>;
    /// Asks the official firmware, after `start ota`, to restart into its bootloader.
    fn hand_over(&mut self, mac: Option<&str>, say: &mut dyn FnMut(&str)) -> Result<(), String>;
    /// Sends the firmware to the bootloader, trying again after a failed
    /// transfer. `sent` hears the bytes sent and all of them.
    fn install(
        &mut self,
        bin: &[u8],
        dat: &[u8],
        mac: Option<&str>,
        say: &mut dyn FnMut(&str),
        sent: &mut dyn FnMut(usize, usize),
    ) -> Result<(), String>;
    /// Waits, before logging in again.
    fn pause(&mut self, time: Duration);
}

/// What `terp nearby` was asked.
pub struct Request<'a> {
    /// The name of the repeater, or the start of its public key.
    pub repeater: &'a str,
    /// The folder for the settings file.
    pub out: &'a Path,
    /// A `-dfu-ota.zip` to install.
    pub firmware: Option<Firmware>,
}

/// What a repeater answered.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    /// Its name, from the contact.
    pub name: String,
    /// `board`, `ver`, the public key and the battery, in that order.
    pub details: Vec<(&'static str, String)>,
    /// The settings and filters, as `set` and `filter` keys.
    pub settings: BTreeMap<String, String>,
}

impl Reading {
    pub(crate) fn detail(&self, key: &str) -> &str {
        self.details
            .iter()
            .find(|(k, _)| *k == key)
            .map_or("", |(_, v)| v)
    }
}

/// The repeater whose name is `wanted`, or whose public key starts with it.
pub fn find<'c>(contacts: &'c [Contact], wanted: &str) -> Result<&'c Contact, String> {
    let wanted = wanted.trim();
    let key =
        (wanted.len() >= 2 && wanted.len() <= 64 && wanted.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| wanted.to_lowercase());
    let found: Vec<&Contact> = contacts
        .iter()
        .filter(|c| {
            c.kind == REPEATER
                && (c.name == wanted || key.as_ref().is_some_and(|k| c.hex().starts_with(k)))
        })
        .collect();
    match found.as_slice() {
        [] => Err(format!(
            "No repeater '{wanted}' among the companion's contacts. Wait for its advert, or add it in the app."
        )),
        [one] => Ok(one),
        many => {
            let keys: Vec<String> = many.iter().map(|c| c.hex()[..12].to_owned()).collect();
            Err(format!(
                "{} repeaters match '{wanted}': {}. Give the start of the public key instead.",
                many.len(),
                keys.join(", ")
            ))
        }
    }
}

/// A repeater that let us in, kept to ask it more.
pub struct Login {
    contact: Contact,
    /// Of the last command.
    timestamp: u32,
    /// The same once one was sent, and otherwise zero.
    sent: u32,
    /// Numbers the questions. The repeater puts it in front of its answer.
    question: u8,
    /// What `ver` answered, once [`status`] asked.
    version: Option<String>,
}

/// The questions on one login, and who follows them.
struct Session<'a, T> {
    companion: &'a mut Companion<T>,
    login: &'a mut Login,
    say: &'a mut dyn FnMut(&str),
    screen: &'a mut dyn Screen,
    /// The questions asked so far and in all, for the screen.
    asked: usize,
    questions: usize,
}

impl<T: Transport> Session<'_, T> {
    /// Reads what waits in the companion, so an old answer isn't taken for a new one.
    fn drain(&mut self) -> Result<(), String> {
        while let Some(text) = self.companion.next_message()? {
            self.note(&text.text);
        }
        Ok(())
    }

    fn note(&mut self, text: &str) {
        // The tool takes these from the companion, so the app won't show them.
        if !text.is_empty() {
            (self.say)(&format!("Received meanwhile: {text}"));
        }
    }

    fn log_in(&mut self, password: &str) -> Result<(), String> {
        match self.companion.login(&self.login.contact, password)? {
            None => return Err("No answer to the login: a wrong password gets none, or the repeater is out of reach.".into()),
            Some(false) => return Err("Logged in without admin rights: wrong password.".into()),
            Some(true) => {}
        }
        self.login.sent = 0;
        // A command needs a newer timestamp than the login, which the companion's clock gave.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as u32);
        self.login.timestamp = now.max(self.companion.time()?);
        Ok(())
    }

    /// Sends a CLI command until the repeater answers it. Only for commands
    /// that change nothing.
    fn ask(&mut self, command: &str) -> Result<String, String> {
        self.try_ask(command)?
            .ok_or_else(|| format!("No answer to '{command}'."))
    }

    /// [`Session::ask`], for a question that may stay without answer.
    fn try_ask(&mut self, command: &str) -> Result<Option<String>, String> {
        self.count()?;
        self.login.question = self.login.question.wrapping_add(1);
        for _ in 0..ASKS {
            if let Some(answer) = self.ask_once(command)? {
                return Ok(Some(answer));
            }
        }
        Ok(None)
    }

    /// Tells the screen how far the reading is, unless it asks to stop.
    fn count(&mut self) -> Result<(), String> {
        self.asked += 1;
        self.go_on()
    }

    /// The same, without one question more.
    fn go_on(&mut self) -> Result<(), String> {
        let progress = Progress::Question(self.asked.min(self.questions), self.questions);
        if self.screen.progress(progress) {
            Ok(())
        } else {
            Err("Stopped.".into())
        }
    }

    /// Sends a CLI command and returns the answer to this question. One that
    /// comes late, to an earlier question, isn't taken for it.
    fn ask_once(&mut self, command: &str) -> Result<Option<String>, String> {
        self.login.timestamp += 1;
        self.login.sent = self.login.timestamp;
        let number = format!("{:02x}|", self.login.question);
        let wait = self.companion.command(
            &self.login.contact,
            self.login.timestamp,
            &format!("{number}{command}"),
        )?;
        let deadline = std::time::Instant::now() + wait;
        let prefix: [u8; 6] = self.login.contact.key[..6].try_into().unwrap();
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            match self.companion.next_message()? {
                // In slices, in case the push came before this listens.
                None => self
                    .companion
                    .wait_for_message(left.min(Duration::from_secs(1)))?,
                Some(text) if text.from == prefix => {
                    if let Some(answer) = text.text.strip_prefix(&number) {
                        return Ok(Some(answer.trim().to_owned()));
                    }
                }
                Some(text) => self.note(&text.text),
            }
        }
    }

    fn value(&mut self, command: &str) -> Result<Option<String>, String> {
        Ok(self
            .ask(command)?
            .strip_prefix("> ")
            .map(|v| v.trim().to_owned()))
    }

    fn filters(&mut self, settings: &mut BTreeMap<String, String>) -> Result<(), String> {
        for name in FILTERS {
            if let Some(value) = self.value(&format!("filter {name}"))? {
                settings.insert(format!("filter {name}"), value);
            }
        }
        if let Some(watched) = self.value("filter watch")? {
            // Public is always watched; the rest is shown as a comma list.
            let list: Vec<&str> = watched
                .split(',')
                .filter(|c| !c.is_empty() && *c != "Public")
                .collect();
            settings.insert("filter watch".into(), list.join(","));
        }
        Ok(())
    }

    fn read(&mut self) -> Result<Reading, String> {
        let board = self.ask("board")?;
        let mut version = self.ask("ver")?;
        // Until December 2026 Terp called itself the official firmware over the
        // mesh. Only Terp has this setting.
        if !is_ours(&version) && self.value("get firmware.ident")?.is_some() {
            version += " (Terp)";
        }
        let key = self
            .ask("get public.key")?
            .trim_start_matches("> ")
            .to_lowercase();
        if key != self.login.contact.hex() {
            return Err(
                "The repeater answers with another public key than its contact has.".into(),
            );
        }
        let mut settings = BTreeMap::new();
        for key in SETTINGS {
            if let Some(value) = self.value(&format!("get {key}"))? {
                settings.insert(key.to_owned(), value);
            }
        }
        // Other firmware answers `filter` with text that can't be written back.
        if is_ours(&version) {
            self.filters(&mut settings)?;
        } else {
            // Not asked, so the screen still ends at the last question.
            self.asked += FILTERS.len() + 1;
        }
        let stats = self.stats()?;
        let battery = u16::from_le_bytes([stats[0], stats[1]]);
        let details = vec![
            ("board", board),
            ("version", version),
            ("public key", key),
            ("battery", format!("{battery} mV")),
        ];
        Ok(Reading {
            name: self.login.contact.name.clone(),
            details,
            settings,
        })
    }

    /// The answer to the status request, asked again like a question.
    fn stats(&mut self) -> Result<Vec<u8>, String> {
        self.count()?;
        let mut stats = None;
        for _ in 0..ASKS {
            stats = self.companion.status(&self.login.contact)?;
            if stats.is_some() {
                break;
            }
        }
        // Commands after a request have to be newer than it.
        self.follow_the_companion()?;
        stats.ok_or_else(|| "No answer to the status request.".into())
    }

    /// Commands get timestamps no older than a request, and no newer than a
    /// later login: both are stamped by the companion's clock. Never older than
    /// one already sent. A companion may keep the timestamp a command comes
    /// with, and Terp has one newest timestamp for commands and requests.
    fn follow_the_companion(&mut self) -> Result<(), String> {
        self.login.timestamp = self.companion.time()?.max(self.login.sent);
        Ok(())
    }

    /// Refuses another board or an almost empty battery, and otherwise sends
    /// `ota start`, unless the screen says no. Returns the Bluetooth address
    /// the repeater answers with, or `None` when nothing was sent.
    fn start_update(
        &mut self,
        board: &str,
        file: &str,
        reading: &Reading,
        air: &mut dyn Air,
    ) -> Result<Option<Option<String>>, String> {
        if !fits(board, reading.detail("board")) {
            return Err(format!(
                "The file is for {board}, and this repeater is a {}.",
                reading.detail("board")
            ));
        }
        let battery: u16 = reading
            .detail("battery")
            .split(' ')
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if battery == 0 {
            (self.say)("The repeater doesn't measure its battery.");
        } else if battery < MIN_BATTERY_MV {
            return Err(format!(
                "The battery is almost empty ({battery} mV). Update when it is above {MIN_BATTERY_MV} mV."
            ));
        }
        let ours = is_ours(reading.detail("version"));
        // Terp doesn't know its bootloader.
        let loader = if ours {
            String::new()
        } else {
            self.ask("get bootloader.ver")?
        };
        if !loader.to_uppercase().contains(SAFE_BOOTLOADER) {
            (self.say)(&format!(
                "Warning: the bootloader is not known to be {SAFE_BOOTLOADER}. Others may not wait again after a failed transfer, and then the board needs a USB cable."
            ));
        }
        if !self.screen.confirm(reading, file) {
            return Ok(None);
        }
        air.ready()?;
        let command = if ours { "ota start" } else { "start ota" };
        self.login.question = self.login.question.wrapping_add(1);
        let reply = self
            .ask_once(command)
            .map_err(|e| format!("{e} {WAITING}"))?;
        // Not asked again, as it may have worked. No other board waited, so one
        // that does now is ours.
        let Some(reply) = reply else {
            (self.say)(&format!(
                "No answer to '{command}'. Looking for the repeater over Bluetooth."
            ));
            return Ok(Some(None));
        };
        if !reply.starts_with(if ours {
            "OTA: rebooting into the bootloader"
        } else {
            "OK"
        }) {
            return Err(format!("The repeater refused '{command}': {reply}"));
        }
        (self.say)(&format!("Sent '{command}'."));
        Ok(Some(mac_of(&reply)))
    }
}

/// Finds the repeater among the companion's contacts, and logs in on it.
pub fn login<T: Transport>(
    companion: &mut Companion<T>,
    wanted: &str,
    password: &mut dyn FnMut(&str) -> String,
    say: &mut dyn FnMut(&str),
) -> Result<Login, String> {
    let contacts = companion.contacts()?;
    let contact = find(&contacts, wanted)?.clone();
    say(&format!(
        "Found {} ({}).",
        contact.name,
        &contact.hex()[..12]
    ));
    let prompt = format!("Admin password of {}: ", contact.name);
    let mut login = Login {
        contact,
        timestamp: 0,
        sent: 0,
        question: 0,
        version: None,
    };
    let mut session = Session {
        companion,
        login: &mut login,
        say,
        screen: &mut (),
        asked: 0,
        questions: QUESTIONS,
    };
    session.drain()?;
    session.log_in(&password(&prompt))?;
    (session.say)("Logged in.");
    Ok(login)
}

/// Ends a login.
pub fn logout<T: Transport>(companion: &mut Companion<T>, login: &Login) {
    // Best effort: a lost companion can't log out either.
    let _ = companion.logout(&login.contact);
}

/// Logs in on the repeater and reads it. `then` runs before the logout.
fn read<T: Transport, R>(
    companion: &mut Companion<T>,
    wanted: &str,
    password: &mut dyn FnMut(&str) -> String,
    say: &mut dyn FnMut(&str),
    screen: &mut dyn Screen,
    then: impl FnOnce(&mut Session<T>, &Reading) -> Result<R, String>,
) -> Result<(Reading, R), String> {
    let mut login = login(companion, wanted, password, say)?;
    let mut session = Session {
        companion,
        login: &mut login,
        say,
        screen,
        asked: 0,
        questions: QUESTIONS,
    };
    let result = session
        .read()
        .and_then(|reading| then(&mut session, &reading).map(|r| (reading, r)));
    logout(companion, &login);
    result
}

/// Whether `key` changed. After another firmware only what both have counts,
/// by its meaning, as each writes values its own way.
fn differs(before: &Reading, after: &Reading, key: &str) -> bool {
    let (old, new) = (before.settings.get(key), after.settings.get(key));
    if is_ours(before.detail("version")) {
        return old != new;
    }
    // Both firmwares have their own thresholds, which do nothing while it is off.
    let gate_off = |r: &Reading| r.settings.get("dc.gate").is_some_and(|v| v == "off");
    if key.starts_with("dc.gate.") && gate_off(before) && gate_off(after) {
        return false;
    }
    old.zip(new)
        .is_some_and(|(old, new)| !crate::switch::same(key, old, new))
}

/// Stops unless the repeater runs the new firmware with the same settings.
fn compare(
    before: &Reading,
    after: &Reading,
    commit: Option<&str>,
    say: &mut dyn FnMut(&str),
    screen: &mut dyn Screen,
) -> Result<(), String> {
    if let Some(commit) = commit.filter(|c| !after.detail("version").contains(c)) {
        return Err(format!(
            "The repeater runs {}, not the new firmware ({commit}).",
            after.detail("version")
        ));
    }
    say(&format!(
        "Version: {} -> {}",
        before.detail("version"),
        after.detail("version")
    ));
    let version = |r: &Reading| r.detail("version").to_owned();
    screen.progress(Progress::Updated(version(before), version(after)));
    let keys: std::collections::BTreeSet<&String> = before
        .settings
        .keys()
        .chain(after.settings.keys())
        .collect();
    let changed: Vec<&&String> = keys.iter().filter(|k| differs(before, after, k)).collect();
    for key in &changed {
        let show = |r: &Reading| {
            r.settings
                .get(**key)
                .cloned()
                .unwrap_or_else(|| "(none)".into())
        };
        say(&format!("{key}: {} -> {}", show(before), show(after)));
    }
    if !changed.is_empty() {
        return Err(format!(
            "{} settings differ after the update. The file has the old ones.",
            changed.len()
        ));
    }
    say(if is_ours(before.detail("version")) {
        "Same public key and settings as before."
    } else {
        "Same public key, and the same settings where both firmwares have them."
    });
    Ok(())
}

/// Reads, saves, and with a firmware updates and checks. `now` names the file.
pub fn run<T: Transport>(
    companion: &mut Companion<T>,
    request: &Request,
    password: &mut dyn FnMut(&str) -> String,
    say: &mut dyn FnMut(&str),
    air: &mut dyn Air,
    now: &Stamp,
    screen: &mut dyn Screen,
) -> Result<(), String> {
    if let Some((file, bin, dat)) = &request.firmware {
        check_file(file, bin, dat)?;
    }
    let mut firmware = request.firmware.clone();
    // Kept for the login after the update, never saved.
    let mut asked: Option<String> = None;
    let mut ask = |prompt: &str| asked.get_or_insert_with(|| password(prompt)).clone();
    let (before, mac) = read(
        companion,
        request.repeater,
        &mut ask,
        say,
        screen,
        |session, reading| {
            for (key, value) in &reading.details {
                let mut name = key.to_string();
                name[..1].make_ascii_uppercase();
                (session.say)(&format!("{name}: {value}"));
            }
            let path = save(request.out, reading, now)?;
            (session.say)(&format!(
                "Saved {} settings in {}",
                reading.settings.len(),
                path.display()
            ));
            session.screen.progress(Progress::Saved(path));
            if firmware.is_none() {
                firmware = session
                    .screen
                    .firmware(reading.detail("board"), session.say)?;
            }
            match &firmware {
                Some((file, bin, dat)) => {
                    let board = check_file(file, bin, dat)?;
                    session.start_update(board, file, reading, air)
                }
                None => Ok(None),
            }
        },
    )?;
    let (Some(mac), Some((file, bin, dat))) = (mac, &firmware) else {
        return Ok(());
    };
    if !is_ours(before.detail("version")) {
        air.hand_over(mac.as_deref(), say)?;
    }
    air.install(bin, dat, mac.as_deref(), say, &mut |done, all| {
        screen.progress(Progress::Sent(done, all));
    })?;
    say("Installed. Waiting for the repeater to restart.");
    screen.progress(Progress::Restarting);
    let key = before.detail("public key").to_owned();
    let mut last = String::new();
    for attempt in 0..LOGINS {
        air.pause(Duration::from_secs(if attempt == 0 { 15 } else { 10 }));
        match read(companion, &key, &mut ask, say, screen, |_, _| Ok(())) {
            Ok((after, ())) => return compare(&before, &after, commit_of(file), say, screen),
            Err(e) if e.starts_with("Lost the connection") => return Err(e),
            Err(e) => last = e,
        }
    }
    let contacts = companion.contacts()?;
    if contacts
        .iter()
        .any(|c| c.kind == REPEATER && c.name == before.name && c.hex() != key)
    {
        return Err(
            "A repeater with its name came back with another public key: it lost its identity."
                .into(),
        );
    }
    Err(format!(
        "The repeater doesn't answer after the update. {last}"
    ))
}

pub mod command;
mod file;
mod names;
mod neighbours;
mod screen;
mod status;

pub use file::{Stamp, save};
use names::check_file;
pub use names::{NRF_BOARDS, board_of, commit_of, fits, is_ours, mac_of};
pub use screen::{Firmware, Progress, Screen};
pub use status::{details, status};
#[cfg(test)]
pub(crate) mod tests;
