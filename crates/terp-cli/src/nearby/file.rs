//! The file the settings are saved in.

use std::path::{Path, PathBuf};

use super::Reading;

/// A time in UTC, for the file name and for its first line.
pub struct Stamp {
    /// As `20261219-134500`.
    pub file: String,
    /// As `2026-12-19 13:45`.
    pub text: String,
}

impl Stamp {
    /// The time `seconds` after 1970.
    pub fn at(seconds: u64) -> Self {
        // Days to a civil date, after Howard Hinnant's `civil_from_days`.
        let (days, rest) = ((seconds / 86_400) as i64 + 719_468, seconds % 86_400);
        let era = days.div_euclid(146_097);
        let doe = days - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        let (h, m, s) = (rest / 3600, rest / 60 % 60, rest % 60);
        Self {
            file: format!("{year}{month:02}{day:02}-{h:02}{m:02}{s:02}"),
            text: format!("{year}-{month:02}-{day:02} {h:02}:{m:02}"),
        }
    }

    /// Now.
    pub fn now() -> Self {
        Self::at(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        )
    }
}

/// Writes the settings as `set` commands, which the console and the setup
/// page take back. Never overwrites a file.
pub fn save(folder: &Path, reading: &Reading, now: &Stamp) -> Result<PathBuf, String> {
    let safe: String = reading
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_.-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_matches(|c| c == '.' || c == '_');
    let safe = if safe.is_empty() { "repeater" } else { safe };
    let key = reading.detail("public key");
    let path = folder.join(format!(
        "{safe}-{}-{}.txt",
        &key[..8.min(key.len())],
        now.file
    ));
    let mut lines = vec![format!(
        "# Settings of {}, read {} UTC",
        reading.name, now.text
    )];
    lines.extend(reading.details.iter().map(|(k, v)| format!("# {k}: {v}")));
    for (key, value) in &reading.settings {
        if key == "filter watch" {
            lines.extend(
                value
                    .split(',')
                    .filter(|n| !n.is_empty())
                    .map(|n| format!("filter watch add {n}")),
            );
        } else if key == "filter block" {
            // Public is blocked on a new repeater.
            if !value.split(',').any(|n| n == "Public") {
                lines.push("filter block remove Public".into());
            }
            lines.extend(
                value
                    .split(',')
                    .filter(|n| *n != "none")
                    .map(|n| format!("filter block add {n}")),
            );
        } else if key.starts_with("filter ") {
            lines.push(format!("{key} {value}"));
        } else {
            lines.push(format!("set {key} {value}"));
        }
    }
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("Can't write {}: {e}", path.display()))?;
    file.write_all((lines.join("\n") + "\n").as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(path)
}
