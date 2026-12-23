//! The settings the app shows, and the self-test it reads.

/// How a setting is edited.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Free text.
    Text,
    /// One of these values.
    Choice(&'static [&'static str]),
}

/// One setting: read with `get <key>`, changed with `set <key> <value>`.
#[derive(Debug)]
pub struct Field {
    /// Its name in the console.
    pub key: &'static str,
    /// What the owner sees.
    pub label: &'static str,
    /// How it is edited.
    pub kind: Kind,
}

const ON_OFF: &[&str] = &["on", "off"];

/// The settings an owner changes most, in the order of CONFIG.md.
pub const FIELDS: &[Field] = &[
    Field {
        key: "name",
        label: "Name",
        kind: Kind::Text,
    },
    Field {
        key: "repeat",
        label: "Pass on messages",
        kind: Kind::Choice(ON_OFF),
    },
    Field {
        key: "radio",
        label: "Radio (MHz, kHz, SF, CR)",
        kind: Kind::Text,
    },
    Field {
        key: "tx",
        label: "Transmit power (dBm)",
        kind: Kind::Text,
    },
    Field {
        key: "lat",
        label: "Latitude",
        kind: Kind::Text,
    },
    Field {
        key: "lon",
        label: "Longitude",
        kind: Kind::Text,
    },
    Field {
        key: "advert.interval",
        label: "Advert to neighbours (minutes, 0 = never)",
        kind: Kind::Text,
    },
    Field {
        key: "flood.advert.interval",
        label: "Advert to the mesh (hours, 0 = never)",
        kind: Kind::Text,
    },
    Field {
        key: "owner.info",
        label: "Owner info",
        kind: Kind::Text,
    },
    Field {
        key: "lowvoltage.enabled",
        label: "Low-voltage protection",
        kind: Kind::Choice(&["true", "false"]),
    },
    Field {
        key: "dc.gate",
        label: "Busy gate",
        kind: Kind::Choice(ON_OFF),
    },
];

/// How a self-test line turned out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

/// One line of `selftest`, such as `radio: OK started, 0 failed starts`.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub part: String,
    pub level: Level,
    pub detail: String,
}

/// The lines of a `selftest` answer that have a result. Others are left out.
pub fn checks(answer: &str) -> Vec<Check> {
    answer
        .lines()
        .filter_map(|line| {
            let (part, rest) = line.split_once(": ")?;
            let (word, detail) = rest.split_once(' ').unwrap_or((rest, ""));
            let level = match word {
                "OK" => Level::Ok,
                "WARN" => Level::Warn,
                "FAIL" => Level::Fail,
                _ => return None,
            };
            Some(Check {
                part: part.trim().to_owned(),
                level,
                detail: detail.to_owned(),
            })
        })
        .collect()
}

/// The `set` command for a new value, or why it can't be sent.
pub fn set_command(field: &Field, value: &str) -> Result<String, &'static str> {
    let value = value.trim();
    if let Kind::Choice(choices) = field.kind
        && !choices.contains(&value)
    {
        return Err("Not one of the choices");
    }
    let command = format!("set {} {value}", field.key);
    crate::console::check(&command).map_err(|_| "Too long, or has a line break")?;
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selftest_lines_are_read_and_others_left_out() {
        let answer = "selftest\nradio: OK started, 0 failed starts\nheard: WARN nothing yet\nstorage: FAIL no settings\nsome other line";
        let got = checks(answer);
        assert_eq!(got.len(), 3);
        assert_eq!(
            got[0],
            Check {
                part: "radio".into(),
                level: Level::Ok,
                detail: "started, 0 failed starts".into()
            }
        );
        assert_eq!(got[1].level, Level::Warn);
        assert_eq!(got[2].level, Level::Fail);
    }

    #[test]
    fn set_checks_choices_and_length() {
        let repeat = FIELDS.iter().find(|f| f.key == "repeat").unwrap();
        assert_eq!(set_command(repeat, " off ").unwrap(), "set repeat off");
        assert!(set_command(repeat, "maybe").is_err());
        let name = &FIELDS[0];
        // Clearing a text, such as the owner info, is the firmware's to allow.
        assert_eq!(set_command(name, " ").unwrap(), "set name ");
        assert!(set_command(repeat, "").is_err());
        assert!(set_command(name, &"x".repeat(200)).is_err());
    }

    #[test]
    fn every_field_has_a_get_the_firmware_knows() {
        // The keys `get` answers in crates/terp-repeater/src/app/cli.rs.
        let source = include_str!("../../terp-repeater/src/app/cli.rs");
        for field in FIELDS {
            assert!(
                source.contains(&format!("\"{}\"", field.key)),
                "{}",
                field.key
            );
        }
    }
}
