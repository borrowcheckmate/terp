//! The settings of a new repeater, from an owner's answers, as the setup page
//! makes them (`tools/setup.mjs`). Both are checked against the same files in
//! `terp-repeater/tests/setup-page/`.

/// A board that Terp runs on.
#[derive(Debug, PartialEq)]
pub struct Board {
    /// Its name in file names.
    pub id: &'static str,
    /// What the owner sees.
    pub name: &'static str,
    /// What its amplifier adds to the radio chip's power, in dB.
    pub amplifier_db: i32,
    /// Made to run on a battery and a panel.
    pub solar: bool,
    /// The size of the flash of an ESP32 board, in MB. `None` for an nRF board.
    pub esp_flash_mb: Option<u32>,
}

const fn nrf(id: &'static str, name: &'static str) -> Board {
    Board {
        id,
        name,
        amplifier_db: 0,
        solar: false,
        esp_flash_mb: None,
    }
}

const fn esp(id: &'static str, name: &'static str, flash_mb: u32) -> Board {
    Board {
        id,
        name,
        amplifier_db: 0,
        solar: false,
        esp_flash_mb: Some(flash_mb),
    }
}

/// All boards, as in `tools/install.mjs`.
pub const BOARDS: [Board; 7] = [
    nrf("rak4631", "RAK4631"),
    Board {
        solar: true,
        ..nrf("solar-p1", "Solar P1 or P1 Pro")
    },
    nrf("xiao-nrf52840", "XIAO nRF52840"),
    Board {
        amplifier_db: 13,
        ..nrf("heltec-t096", "Heltec T096")
    },
    esp("heltec-v3", "Heltec V3", 8),
    Board {
        amplifier_db: 12,
        ..esp("heltec-v4", "Heltec V4", 16)
    },
    esp("heltec-wsl3", "Heltec WSL3", 8),
];

/// The highest power the radio chip sends, and that leaves a board with an
/// amplifier: above it, the gain isn't known.
const MAX_DBM: i32 = 22;

/// Whose radio settings and regions a repeater gets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Country {
    Netherlands,
    UnitedKingdom,
}

/// What an owner fills in.
#[derive(Clone, Debug)]
pub struct Answers {
    pub board: &'static Board,
    pub country: Country,
    pub name: String,
    pub password: String,
    /// Both empty, or both in degrees.
    pub lat: String,
    pub lon: String,
    /// What leaves the board, in dBm.
    pub power: String,
    pub low_voltage: bool,
    /// More regions to pass on, with commas or spaces between them.
    pub regions: String,
    /// Only for an ESP32 board; empty for none.
    pub wifi_name: String,
    pub wifi_password: String,
}

impl Answers {
    /// The usual answers for `board`.
    pub fn new(board: &'static Board) -> Self {
        Self {
            board,
            country: Country::Netherlands,
            name: String::new(),
            password: String::new(),
            lat: String::new(),
            lon: String::new(),
            power: MAX_DBM.to_string(),
            low_voltage: board.solar,
            regions: String::new(),
            wifi_name: String::new(),
            wifi_password: String::new(),
        }
    }

    /// The settings text for the image, or the first thing that is wrong.
    pub fn settings(&self) -> Result<String, String> {
        let mut lines = vec![("version".to_owned(), "1".to_owned())];
        let mut add = |key: &str, value: &str| lines.push((key.to_owned(), value.to_owned()));
        for (key, value) in self.country.settings() {
            add(key, value);
        }

        let name = self.name.trim();
        if name.is_empty() {
            return Err("Give the repeater a name.".into());
        }
        if name.contains(['[', ']', '\\', ':', ',', '?', '*']) {
            return Err("A name may not hold [ ] \\ : , ? or *.".into());
        }
        add("node.name", one_line("The name", name, 31)?);
        if self.password.is_empty() || self.password == "meshcore" {
            return Err("Choose a password of your own. Everyone knows \"meshcore\".".into());
        }
        // The firmware takes more, but the MeshCore app sends only 15.
        add(
            "remote.password",
            one_line("The password", &self.password, 15)?,
        );

        if !(self.lat.trim().is_empty() && self.lon.trim().is_empty()) {
            add("identity.lat", &degrees(&self.lat, 90.0)?);
            add("identity.lon", &degrees(&self.lon, 180.0)?);
        }
        add(
            "lowvoltage.enabled",
            if self.low_voltage { "true" } else { "false" },
        );

        if self.board.esp_flash_mb.is_some()
            && !(self.wifi_name.is_empty() && self.wifi_password.is_empty())
        {
            if self.wifi_name.is_empty() {
                return Err("Give the name of the Wi-Fi network too.".into());
            }
            add(
                "wifi.ssid",
                one_line("The Wi-Fi name", &self.wifi_name, 32)?,
            );
            let password = one_line("The Wi-Fi password", &self.wifi_password, 63)?;
            if (1..8).contains(&password.len()) {
                return Err("A Wi-Fi password has at least 8 characters.".into());
            }
            add("wifi.pass", password);
        }

        let gain = self.board.amplifier_db;
        let least = if gain > 0 { gain } else { -9 };
        let power = self.power.trim().parse().ok();
        let power: i32 = power
            .filter(|p| (least..=MAX_DBM).contains(p))
            .ok_or(format!(
                "The power is a whole number from {least} to {MAX_DBM} dBm."
            ))?;
        add("radio.tx_power_dbm", &(power - gain).to_string());

        let (default, mut regions): (Vec<_>, Vec<_>) = self
            .country
            .regions()
            .partition(|(key, _)| *key == "region.default");
        let more = regions_in(&self.regions)?;
        regions.extend(more.iter().map(|key| (key.as_str(), "true")));
        // Before the default, so that the firmware finds the exact name.
        let mut seen = Vec::new();
        for (key, value) in regions {
            if !seen.contains(&key) {
                seen.push(key);
                add(key, value);
            }
        }
        // One of them is `region.*`, which takes no place.
        if seen.len() > 32 + 1 {
            return Err("A repeater holds at most 32 regions.".into());
        }
        for (key, value) in default {
            add(key, value);
        }
        let line =
            |(key, value): (String, String)| format!("{key}={}\n", value.replace('\\', "\\\\"));
        Ok(lines.into_iter().map(line).collect())
    }
}

const DEFAULTS: &str = include_str!("../../../profiles/defaults.conf");
const NEW_REPEATER: &str = include_str!("../../../profiles/new-repeater.conf");
const UK: &str = include_str!("../../../profiles/uk.conf");

fn profile(text: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| *key != "version")
}

impl Country {
    /// What the United Kingdom sets differently, with this country's values.
    fn settings(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        profile(UK).map(move |(key, uk)| match self {
            Self::UnitedKingdom => (key, uk),
            Self::Netherlands => (
                key,
                profile(DEFAULTS)
                    .find(|(k, _)| *k == key)
                    .map_or(uk, |(_, v)| v),
            ),
        })
    }

    fn regions(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        // As "Another country or mesh" in CONFIG.md: pass on everything.
        const ALL: &str = "region.*=true\nregion.default=<null>";
        profile(match self {
            Self::Netherlands => NEW_REPEATER,
            Self::UnitedKingdom => ALL,
        })
    }
}

/// `value` if it is one line without spaces around it and fits.
fn one_line<'a>(what: &str, value: &'a str, limit: usize) -> Result<&'a str, String> {
    if value != value.trim() || value.chars().any(char::is_control) {
        return Err(format!("{what} may not start or end with a space."));
    }
    if value.len() > limit {
        return Err(format!(
            "{what} is too long: {} of at most {limit}. Letters with accents and emoji count for more than one.",
            value.len()
        ));
    }
    Ok(value)
}

fn degrees(value: &str, limit: f64) -> Result<String, String> {
    let value = value.trim().replace(',', ".");
    let plain = value
        .bytes()
        .all(|b| b.is_ascii_digit() || b"+-.".contains(&b));
    match value.parse::<f64>() {
        Ok(number) if plain && value.len() <= 20 && number.abs() <= limit => Ok(value),
        _ => Err(
            "Fill in the latitude and longitude in degrees, such as 52.1, or leave both empty."
                .into(),
        ),
    }
}

/// The settings that pass on each region in `text`.
fn regions_in(text: &str) -> Result<Vec<String>, String> {
    let names = text.split([',', ' ']).filter(|name| !name.is_empty());
    names
        .map(|name| {
            let bare = name.strip_prefix('#').unwrap_or(name);
            // The characters of `is_name_char` in the firmware.
            let fits =
                |c: char| c >= 'A' && !c.is_control() || c.is_ascii_digit() || "-$#".contains(c);
            let taken = ["", "default", "capture"].contains(&bare);
            if taken || name.len() > 30 || !name.chars().all(fits) {
                return Err(format!("{name} is not a name for a region."));
            }
            Ok(format!("region.{bare}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answers(board: &str) -> Answers {
        Answers {
            name: "Dak".into(),
            password: "geheim123".into(),
            ..Answers::new(BOARDS.iter().find(|b| b.id == board).unwrap())
        }
    }

    macro_rules! page {
        ($name:literal) => {
            include_str!(concat!(
                "../../terp-repeater/tests/setup-page/",
                $name,
                ".conf"
            ))
        };
    }

    #[test]
    fn gives_what_the_setup_page_gives() {
        // The answers are in `tools/setup.test.mjs`.
        for (board, page) in [
            ("heltec-v3", page!("nl")),
            ("solar-p1", page!("solar-p1")),
            ("heltec-t096", page!("heltec-t096")),
        ] {
            assert_eq!(answers(board).settings().unwrap(), page, "{board}");
        }
        for (board, power, page) in [
            ("rak4631", "22", page!("uk")),
            ("xiao-nrf52840", "10", page!("xiao-nrf52840")),
        ] {
            let uk = Answers {
                country: Country::UnitedKingdom,
                power: power.into(),
                ..answers(board)
            };
            assert_eq!(uk.settings().unwrap(), page, "{board}");
        }
    }

    #[test]
    fn places_wifi_and_regions_are_added() {
        let given = Answers {
            lat: "1,25".into(),
            lon: "-2.5".into(),
            password: r"a\b".into(),
            regions: "nl-ut, #nl  nl-ut".into(),
            wifi_name: "Thuis".into(),
            wifi_password: "wachtwoord".into(),
            ..answers("heltec-v4")
        };
        let text = given.settings().unwrap();
        for line in [
            "identity.lat=1.25",
            "identity.lon=-2.5",
            r"remote.password=a\\b",
            "wifi.ssid=Thuis",
            "wifi.pass=wachtwoord",
            "radio.tx_power_dbm=10",
        ] {
            assert!(text.lines().any(|l| l == line), "{line}");
        }
        assert!(
            text.ends_with(
                "region.nl=true\nregion.*=false\nregion.nl-ut=true\nregion.default=nl\n"
            )
        );
        // An nRF board has no Wi-Fi.
        let nrf = Answers {
            board: &BOARDS[0],
            ..given
        };
        assert!(!nrf.settings().unwrap().contains("wifi"));
    }

    #[test]
    fn wrong_answers_are_refused() {
        let wrong = |change: fn(&mut Answers)| {
            let mut answers = answers("heltec-v4");
            change(&mut answers);
            assert!(answers.settings().is_err(), "{answers:?}");
        };
        wrong(|a| a.name = " ".into());
        wrong(|a| a.name = "a:b".into());
        wrong(|a| a.name = "a\nradio.tx_power_dbm=22".into());
        wrong(|a| a.name = "é".repeat(16));
        wrong(|a| a.password = "meshcore".into());
        wrong(|a| a.password = "x".repeat(16));
        wrong(|a| a.password = "x ".into());
        wrong(|a| a.lat = "52".into());
        wrong(|a| (a.lat, a.lon) = ("91".into(), "1".into()));
        wrong(|a| (a.lat, a.lon) = ("NaN".into(), "1".into()));
        wrong(|a| (a.lat, a.lon) = ("1e1".into(), "1".into()));
        wrong(|a| a.power = "11".into());
        wrong(|a| a.power = "23".into());
        wrong(|a| a.regions = "nl=x".into());
        wrong(|a| a.regions = "default".into());
        wrong(|a| a.regions = (0..30).map(|i| format!("r{i} ")).collect());
        wrong(|a| a.wifi_password = "wachtwoord".into());
        wrong(|a| (a.wifi_name, a.wifi_password) = ("Thuis".into(), "kort".into()));
    }
}
