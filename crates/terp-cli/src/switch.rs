//! From the official firmware to Terp, over USB: a backup first, then the
//! firmware, then a comparison. Terp takes over the key and the settings by
//! itself at its first start.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::commands::Outcome;
use crate::console::Console;
use crate::install::{open, say};
use crate::nearby::{fits, is_ours};
use crate::new_board::{put, wait_for};
use crate::setup::Board;

/// What every official repeater answers, as in `tools/migrate-repeater.html`.
const CORE: [&str; 11] = [
    "prv.key",
    "public.key",
    "name",
    "radio",
    "tx",
    "lat",
    "lon",
    "repeat",
    "advert.interval",
    "flood.advert.interval",
    "af",
];
/// What only some answer. Terp has the first six too.
const MORE: [&str; 27] = [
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
    "cad",
    "radio.rxgain",
    "allow.read.only",
    "guest.password",
    "flood.max",
    "bridge.type",
    "bridge.enabled",
    "bridge.delay",
    "bridge.source",
    "bridge.baud",
    "bridge.channel",
    "bridge.secret",
    "adc.multiplier",
    "wifi.ssid",
    "wifi.pass",
];
/// Answers of more than one value: the command, and its name in the backup.
const LISTS: [(&str, &str); 4] = [
    ("get acl", "acl"),
    ("region", "region"),
    ("region default", "region default"),
    ("region home", "region home"),
];

/// What a repeater answered under the official firmware, the key included.
pub struct Backup {
    firmware: String,
    values: Vec<(&'static str, String)>,
    lists: Vec<(&'static str, String)>,
}

/// Reads all of it. Refuses Terp, and anything but a repeater.
fn read<P: Read + Write>(console: &mut Console<P>) -> Result<Backup, String> {
    let fail = |e: crate::console::Error| e.to_string();
    let firmware = console.command("ver").map_err(fail)?;
    if is_ours(&firmware) {
        return Err("This repeater has Terp already. Update it instead.".into());
    }
    let mut values = Vec::new();
    for key in CORE.into_iter().chain(MORE) {
        match console.get(key).map_err(fail)? {
            Some(value) => values.push((key, value)),
            None if CORE.contains(&key) => {
                return Err(format!(
                    "This isn't the official repeater firmware: it has no {key}."
                ));
            }
            None => {}
        }
    }
    for (key, length) in [("prv.key", 128), ("public.key", 64)] {
        let sound = |v: &str| v.len() == length && v.bytes().all(|b| b.is_ascii_hexdigit());
        if !values.iter().any(|(k, v)| *k == key && sound(v)) {
            return Err(format!(
                "The repeater gave no sound {key}, so there is no backup."
            ));
        }
    }
    let mut lists = Vec::new();
    for (command, name) in LISTS {
        lists.push((name, console.command(command).map_err(fail)?));
    }
    Ok(Backup {
        firmware,
        values,
        lists,
    })
}

impl Backup {
    /// The start of the public key, to tell files apart.
    fn id(&self) -> &str {
        self.values
            .iter()
            .find(|(key, _)| *key == "public.key")
            .map_or("", |(_, v)| &v[..8])
    }

    /// As the migration page reads it.
    fn json(&self) -> String {
        let object = |pairs: &[(&'static str, String)]| {
            let pairs: Vec<_> = pairs
                .iter()
                .map(|(k, v)| format!("    {}: {}", quote(k), quote(v)))
                .collect();
            format!("{{\n{}\n  }}", pairs.join(",\n"))
        };
        format!(
            "{{\n  \"format\": \"meshcore-to-mcrs\",\n  \"version\": 1,\n  \"firmware\": {},\n  \"values\": {},\n  \"raw\": {}\n}}\n",
            quote(&self.firmware),
            object(&self.values),
            object(&self.lists)
        )
    }

    /// Writes it to a new file in `folder` that only the owner can read.
    fn save(&self, folder: &Path) -> Result<PathBuf, String> {
        for number in 1..100 {
            let more = if number == 1 {
                String::new()
            } else {
                format!("-{number}")
            };
            let path = folder.join(format!("terp-backup-{}{more}.json", self.id()));
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let written = options.open(&path).and_then(|mut file| {
                file.write_all(self.json().as_bytes())?;
                file.sync_all()
            });
            match written {
                Ok(()) => return Ok(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("Can't write the backup {}: {e}", path.display())),
            }
        }
        Err(format!(
            "There are too many backups in {}.",
            folder.display()
        ))
    }

    /// The settings that the repeater answers differently now, with both values
    /// unless they are secret. One it doesn't answer isn't a difference: Terp
    /// doesn't have all of them.
    fn differing<P: Read + Write>(
        &self,
        console: &mut Console<P>,
    ) -> Result<Vec<(&'static str, String)>, String> {
        let mut found = Vec::new();
        for (key, before) in &self.values {
            let now = console.get(key).map_err(|e| e.to_string())?;
            if let Some(now) = now.filter(|now| !same(key, before, now)) {
                let secret = ["key", "pass", "secret"].iter().any(|s| key.contains(s));
                found.push((
                    *key,
                    if secret {
                        (*key).to_owned()
                    } else {
                        format!("{key} (was {before}, now {now})")
                    },
                ));
            }
        }
        Ok(found)
    }
}

fn quote(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out += &format!("\\u{:04x}", u32::from(c)),
            c => out.push(c),
        }
    }
    out + "\""
}

/// Whether two answers mean the same: 869.618 and 869.618000 do.
pub(crate) fn same(key: &str, a: &str, b: &str) -> bool {
    if key.ends_with(".key") {
        return a.eq_ignore_ascii_case(b);
    }
    let numbers = |text: &str| {
        text.split(',')
            .map(|n| n.trim().parse::<f64>().ok())
            .collect::<Option<Vec<_>>>()
    };
    // `on` and `true` are the same, and no path is longer than 63 repeaters.
    let word = |text: &str| match (key, text) {
        ("radio.rxgain", "true" | "1") => "on".to_owned(),
        ("radio.rxgain", "false" | "0") => "off".to_owned(),
        ("flood.max.unscoped" | "flood.max.advert", "64") => "63".to_owned(),
        // No location there.
        ("lat" | "lon", "<null>") => "0".to_owned(),
        // `10.0% (auto)` there.
        ("dutycycle", _) => text.split('%').next().unwrap_or(text).to_owned(),
        _ => text.to_owned(),
    };
    let (a, b) = (&word(a), &word(b));
    match (numbers(a), numbers(b)) {
        // The official firmware rounds the frequency to kHz, and keeps a
        // location in 32 bits, which is about a metre off.
        (Some(a), Some(b)) => {
            let near = match key {
                "radio" => 0.0011,
                "lat" | "lon" => 0.000_01,
                _ => 0.000_001_1,
            };
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < near)
        }
        _ => a == b,
    }
}

/// Refuses a repeater that calls itself another board than the chosen one.
fn check_answer(answer: &str, board: &Board) -> Result<(), String> {
    let answer = answer.trim().trim_start_matches("> ");
    let right = match board.id {
        // A WSL3 calls itself a V3 there.
        "heltec-v3" | "heltec-wsl3" => answer == "Heltec V3",
        "heltec-v4" => [
            "Heltec V4 OLED",
            "Heltec V4 TFT",
            "Heltec V4.3 OLED",
            "Heltec V4.3 TFT",
        ]
        .contains(&answer),
        id => fits(id, answer),
    };
    if right {
        return Ok(());
    }
    Err(format!(
        "This repeater calls itself {answer}, which is no {}. Nothing was changed.",
        board.name
    ))
}

/// The user's own folder, where a backup is easy to find.
pub fn home() -> Result<PathBuf, String> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or(format!(
            "Can't find a folder for the backup: {name} is not set."
        ))
}

/// Puts Terp on the repeater with the official firmware on `port`, after
/// saving a backup in `folder`, and compares it afterwards.
pub fn switch(
    port: &str,
    board: &Board,
    file: Option<&Path>,
    folder: &Path,
    out: &mut dyn Write,
) -> Result<Outcome, String> {
    let mut console = open(port)?;
    check_answer(&console.command("board").map_err(|e| e.to_string())?, board)?;
    say!(out, "Reading the key and the settings.");
    let backup = read(&mut console)?;
    drop(console);
    let path = backup.save(folder)?;
    say!(out, "Backup:  {}", path.display());
    say!(
        out,
        "It holds the private key of the repeater. Keep it, and show it to nobody."
    );
    put(port, board, file, None, out)?;
    let (mut console, _) = wait_for(port, Duration::from_secs(40))?;
    report(&backup.differing(&mut console)?, out)
}

fn report(differing: &[(&str, String)], out: &mut dyn Write) -> Result<Outcome, String> {
    if differing.iter().any(|(key, _)| key.ends_with(".key")) {
        return Err(
            "Terp runs, but with another key, so the mesh sees a new repeater. \
            Put the backup back with the migration page on the website."
                .into(),
        );
    }
    if differing.is_empty() {
        say!(
            out,
            "Terp runs, with the same key and settings. Check the regions and admins yourself."
        );
        return Ok(Outcome::Done);
    }
    say!(
        out,
        "Terp runs, with the same key. These settings are not the same: {}.",
        differing
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(Outcome::Refused)
}

#[cfg(test)]
mod tests;
