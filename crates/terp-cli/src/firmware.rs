//! `terp firmware`: the published firmware, kept on this computer so that an
//! update also works without internet.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::nearby::{NRF_BOARDS, board_of, fits};

/// Where the website publishes the newest build, next to an `index.json`.
const SITE: &str = "https://borrowcheckmate.github.io/terp/firmware/";
/// The end of the name of a file that updates an nRF board.
pub const PACKAGE: &str = "-dfu-ota.zip";
/// The end of the name of a file for a Heltec board, with all it needs to start.
pub const MERGED: &str = "-merged.bin";

/// Downloads what a web address has. Tests use another one.
pub type Fetch<'a> = &'a dyn Fn(&str) -> Result<Vec<u8>, String>;

/// Downloads with `curl`, which macOS, Windows and nearly every Linux have.
pub fn curl(url: &str) -> Result<Vec<u8>, String> {
    let done = Command::new("curl")
        .args(["-fsSL", "--proto", "=https", "--connect-timeout", "10"])
        .args(["--max-time", "120", url])
        .output()
        .map_err(|e| format!("Can't run curl: {e}"))?;
    if done.status.success() {
        Ok(done.stdout)
    } else {
        Err(String::from_utf8_lossy(&done.stderr).trim().to_owned())
    }
}

/// The folder of this computer for files that can be downloaded again.
pub fn folder() -> Result<PathBuf, String> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    let home = |rest| var("HOME").map(|home| Path::new(&home).join(rest));
    let base = if cfg!(windows) {
        var("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home("Library/Caches")
    } else {
        var("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| home(".cache"))
    };
    Ok(base
        .ok_or("Can't find a folder to keep the firmware in: HOME is not set.")?
        .join("terp"))
}

/// The names in the website's `index.json`:
/// `{ "version": "…", "files": ["…"] }`. Only plain names of our own files, so
/// that none can lead to another folder.
fn names(index: &str) -> Vec<&str> {
    index
        .split('"')
        .filter(|name| {
            name.starts_with("terp-")
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
        .collect()
}

/// What a file is, whatever its version: its board and the end of its name.
fn kind(name: &str) -> Option<(&'static str, &'static str)> {
    let end = [PACKAGE, ".uf2", MERGED, "-upgrade.bin"]
        .into_iter()
        .find(|end| name.ends_with(end))?;
    Some((board_of(name)?, end))
}

/// The files kept in `folder`, sorted by name.
pub fn kept(folder: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| kind(name).is_some())
        .collect();
    found.sort();
    found
}

/// Downloads `name` unless it is there, and then removes older versions of it.
fn keep(folder: &Path, name: &str, fetch: Fetch) -> Result<PathBuf, String> {
    let path = folder.join(name);
    if !path.exists() {
        let bytes = fetch(&format!("{SITE}{name}"))?;
        let fail = |e: std::io::Error| format!("Can't write {}: {e}", path.display());
        std::fs::create_dir_all(folder).map_err(fail)?;
        // Under another name first: half a file never looks like a whole one.
        let part = folder.join("download.part");
        std::fs::write(&part, bytes).map_err(fail)?;
        std::fs::rename(&part, &path).map_err(fail)?;
    }
    for old in kept(folder) {
        if old != name && kind(&old) == kind(name) {
            let _ = std::fs::remove_file(folder.join(old));
        }
    }
    Ok(path)
}

/// Downloads every published file that isn't there yet. Returns how many
/// files the website has.
pub fn download(folder: &Path, fetch: Fetch) -> Result<usize, String> {
    let index = fetch(&format!("{SITE}index.json"))?;
    let index = String::from_utf8_lossy(&index);
    let names: Vec<&str> = names(&index)
        .into_iter()
        .filter(|n| kind(n).is_some())
        .collect();
    if names.is_empty() {
        return Err("The website lists no firmware.".into());
    }
    for name in &names {
        keep(folder, name, fetch)?;
    }
    Ok(names.len())
}

/// The newest file that updates the board that answers `answer` to `board`.
pub fn update_for(
    answer: &str,
    folder: &Path,
    fetch: Fetch,
    say: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let board = nrf_board(answer).ok_or_else(|| {
        format!("There is no update over USB or Bluetooth for this board ({answer}).")
    })?;
    newest(board, PACKAGE, folder, fetch, say)
}

/// The newest file for `board` whose name ends in `end`: from the website, or
/// the kept one when that can't be reached.
pub fn newest(
    board: &'static str,
    end: &'static str,
    folder: &Path,
    fetch: Fetch,
    say: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let ours = |name: &str| kind(name) == Some((board, end));
    let online = fetch(&format!("{SITE}index.json")).and_then(|index| {
        let index = String::from_utf8_lossy(&index);
        let name = names(&index).into_iter().find(|name| ours(name));
        let name = name.ok_or("The website has no firmware for this board.")?;
        keep(folder, name, fetch)
    });
    online.or_else(|error| {
        let name = kept(folder).into_iter().find(|name| ours(name));
        let name = name.ok_or_else(|| {
            format!("Can't download the firmware, and none is kept on this computer. {error}")
        })?;
        say(&format!(
            "Can't reach the website, so this uses the kept file, which may not be the newest. {error}"
        ));
        Ok(folder.join(name))
    })
}

/// The nRF board, as in file names, that answers `answer` to `board`.
fn nrf_board(answer: &str) -> Option<&'static str> {
    let answer = answer.trim().trim_start_matches("> ");
    NRF_BOARDS
        .iter()
        .map(|(board, _)| *board)
        .find(|board| fits(board, answer))
}

/// Refuses a file whose name says another board than the connected one.
pub fn check_board(file: &str, answer: &str) -> Result<(), String> {
    let name = Path::new(file).file_name().and_then(|n| n.to_str());
    match (name.and_then(board_of), nrf_board(answer)) {
        (Some(file), Some(board)) if file != board => Err(format!(
            "The file is for a {file}, but this board is a {board}."
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const INDEX: &str = r#"{ "version": "bb", "files": ["terp-rak4631-bb-dfu-ota.zip",
        "terp-rak4631-bb.uf2", "terp-heltec-v3-bb-merged.bin", "../terp-rak4631-x-dfu-ota.zip",
        "terp-../rak4631-dfu-ota.zip", "https://x/terp-rak4631-dfu-ota.zip"] }"#;

    /// An empty folder of its own for each test, removed afterwards.
    struct Folder(PathBuf);
    impl Folder {
        fn new(test: &str) -> Self {
            let path = std::env::temp_dir().join(format!("terp-{}-{test}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
        fn put(&self, name: &str) {
            std::fs::create_dir_all(&self.0).unwrap();
            std::fs::write(self.0.join(name), "old").unwrap();
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn website(url: &str) -> Result<Vec<u8>, String> {
        match url.strip_prefix(SITE).unwrap() {
            "index.json" => Ok(INDEX.into()),
            name => Ok(name.into()),
        }
    }
    fn offline(_: &str) -> Result<Vec<u8>, String> {
        Err("no internet".into())
    }

    #[test]
    fn downloads_each_file_once_and_drops_older_ones() {
        let folder = Folder::new("once");
        folder.put("terp-rak4631-aa-dfu-ota.zip");
        folder.put("terp-heltec-t096-aa-dfu-ota.zip");
        folder.put("notes.txt");
        let asked = RefCell::new(0);
        let fetch = |url: &str| {
            *asked.borrow_mut() += 1;
            website(url)
        };
        assert_eq!(download(&folder.0, &fetch), Ok(3));
        assert_eq!(*asked.borrow(), 4);
        assert_eq!(download(&folder.0, &fetch), Ok(3));
        assert_eq!(*asked.borrow(), 5, "only the list again");
        assert_eq!(
            kept(&folder.0),
            [
                "terp-heltec-t096-aa-dfu-ota.zip",
                "terp-heltec-v3-bb-merged.bin",
                "terp-rak4631-bb-dfu-ota.zip",
                "terp-rak4631-bb.uf2"
            ]
        );
        assert!(folder.0.join("notes.txt").exists());
    }

    #[test]
    fn a_failed_download_keeps_the_old_file() {
        let folder = Folder::new("failed");
        folder.put("terp-rak4631-aa-dfu-ota.zip");
        let fetch = |url: &str| {
            if url.ends_with("json") {
                website(url)
            } else {
                offline(url)
            }
        };
        assert!(download(&folder.0, &fetch).is_err());
        assert_eq!(kept(&folder.0), ["terp-rak4631-aa-dfu-ota.zip"]);
    }

    #[test]
    fn picks_the_file_of_the_connected_board() {
        let folder = Folder::new("board");
        let pick = |answer: &str, fetch: Fetch| {
            let mut said = String::new();
            let path = update_for(answer, &folder.0, fetch, &mut |text| said += text)?;
            Ok::<_, String>((path.file_name().unwrap().to_str().unwrap().to_owned(), said))
        };
        assert!(
            pick("RAK4631", &offline)
                .unwrap_err()
                .contains("none is kept")
        );
        for answer in ["RAK4631", "> RAK 4631"] {
            let (name, said) = pick(answer, &website).unwrap();
            assert_eq!(
                (name.as_str(), said.as_str()),
                ("terp-rak4631-bb-dfu-ota.zip", "")
            );
        }
        let (name, said) = pick("RAK4631", &offline).unwrap();
        assert_eq!(name, "terp-rak4631-bb-dfu-ota.zip");
        assert!(said.contains("may not be the newest"));
        assert!(
            pick("Heltec V3", &website)
                .unwrap_err()
                .contains("Heltec V3")
        );
        assert!(pick("Heltec T096", &website).is_err());
    }

    #[test]
    fn refuses_a_file_for_another_board() {
        assert!(check_board("x/terp-solar-p1-bb-dfu-ota.zip", "RAK4631").is_err());
        assert!(check_board("x/terp-rak4631-bb-dfu-ota.zip", "RAK 4631").is_ok());
        assert!(check_board("mine.zip", "RAK4631").is_ok());
        assert!(check_board("terp-rak4631-bb-dfu-ota.zip", "Something new").is_ok());
    }
}
