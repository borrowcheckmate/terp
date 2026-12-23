//! What file names and answers say: the board, the commit, the firmware,
//! and the Bluetooth address.

use std::path::Path;

/// The answers of `board` on Terp and on the official firmware, by the board
/// names in the published file names.
pub const NRF_BOARDS: [(&str, &[&str]); 4] = [
    ("rak4631", &["RAK4631", "RAK 4631"]),
    (
        "solar-p1",
        &["SenseCAP Solar Node P1", "Seeed SenseCap Solar"],
    ),
    ("xiao-nrf52840", &["XIAO nRF52840", "Seeed Xiao-nrf52"]),
    ("heltec-t096", &["Heltec T096"]),
];

const ESP_BOARDS: [&str; 3] = ["heltec-v3", "heltec-v4", "heltec-wsl3"];

/// The board a file is for, by its name.
pub fn board_of(file: &str) -> Option<&'static str> {
    let file = file.to_lowercase();
    NRF_BOARDS
        .iter()
        .map(|b| b.0)
        .chain(ESP_BOARDS)
        .find(|b| file.contains(b))
}

/// The commit in the name of a published file, which `ver` also shows.
pub fn commit_of(file: &str) -> Option<&str> {
    file.split('-')
        .map(|part| part.strip_prefix('g').unwrap_or(part))
        .find(|part| {
            part.len() == 8
                && part
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
}

/// Whether a repeater that answers `board` with `answer` is `board`.
pub fn fits(board: &str, answer: &str) -> bool {
    let plain = |text: &str| {
        text.to_lowercase()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
    };
    NRF_BOARDS
        .iter()
        .any(|(name, answers)| *name == board && answers.iter().any(|a| plain(a) == plain(answer)))
}

/// Whether `ver` names this firmware, as Terp or by its old name MCRS.
pub fn is_ours(version: &str) -> bool {
    version.contains("Terp") || version.contains("MCRS")
}

/// The Bluetooth address in an answer to `start ota`, as the official firmware gives it.
pub fn mac_of(reply: &str) -> Option<String> {
    let upper = reply.to_uppercase();
    upper
        .as_bytes()
        .windows(17)
        .find(|w| {
            w.iter().enumerate().all(|(i, b)| {
                if i % 3 == 2 {
                    *b == b':'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
        })
        .map(|w| String::from_utf8_lossy(w).into_owned())
}

/// The board of a DFU package, or an error when it is damaged or not for an nRF board.
pub(super) fn check_file(file: &str, bin: &[u8], dat: &[u8]) -> Result<&'static str, String> {
    let name = Path::new(file)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(file);
    let board = board_of(name).ok_or(format!("The name {name} doesn't say which board it is for. Keep the name the file was downloaded with."))?;
    if ESP_BOARDS.contains(&board) {
        return Err(format!(
            "{name} is for a Heltec board, which updates over Wi-Fi. This updates nRF boards over Bluetooth."
        ));
    }
    // The CRC itself was checked when the package was read.
    if bin.len() > 0xED000 - 0x27000 || dat.len() < 14 {
        return Err(format!("{name} is larger than an application may be."));
    }
    Ok(board)
}
