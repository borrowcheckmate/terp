//! Puts settings into a finished firmware image, as `tools/firmware-settings.mjs`
//! does. `terp-repeater/src/app/settings_block.rs` describes the block.

use sha2::{Digest, Sha256};

use crate::dfu::crc16;
use crate::package::{Package, crc32};

const MARKER: &[u8; 16] = b"MCRS\xf1SETTINGS\x8b\x2e\xd4";
const VERSION: u32 = 1;
const HEADER: usize = 28;
const CAPACITY: usize = 4096;
const DAMAGED: &str = "The image is damaged: it is cut off or its checksum is wrong.";

/// Where the ESP32's partition table starts, and how long it can be.
const TABLE: std::ops::Range<usize> = 0x8000..0x8c00;

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// Writes `text` into the one settings block of `data`. Returns where the
/// block is.
fn fill(data: &mut [u8], text: &str) -> Result<usize, String> {
    if text.len() > CAPACITY {
        return Err(format!(
            "The settings are {} bytes; at most {CAPACITY} fit.",
            text.len()
        ));
    }
    let mut found = data
        .windows(MARKER.len())
        .enumerate()
        .filter(|(_, w)| w == MARKER);
    let at = match (found.next(), found.next()) {
        (Some((at, _)), None) => at,
        (None, _) => {
            return Err("This image has no settings block. It may be too old or not Terp.".into());
        }
        _ => return Err("This image has more than one settings block.".into()),
    };
    if word(data, at + 16) != Some(VERSION) {
        return Err("This image has a settings format that this program doesn't know.".into());
    }
    let block = data.get_mut(at..at + HEADER + CAPACITY).ok_or(DAMAGED)?;
    block[20..24].copy_from_slice(&(text.len() as u32).to_le_bytes());
    block[24..28].copy_from_slice(&crc32(text.as_bytes()).to_le_bytes());
    // Zeros first: a longer old text may have held a password.
    block[HEADER..].fill(0);
    block[HEADER..HEADER + text.len()].copy_from_slice(text.as_bytes());
    Ok(at)
}

/// Fills in the settings of an nRF package.
pub fn fill_package(package: &mut Package, text: &str) -> Result<(), String> {
    fill(&mut package.bin, text)?;
    // Reading the package has checked that its init packet ends in the CRC.
    let crc_at = package.dat.len() - 2;
    package.dat[crc_at..].copy_from_slice(&crc16(&package.bin).to_le_bytes());
    Ok(())
}

/// Fills in the settings of a `-merged.bin` for an ESP32-S3.
pub fn fill_merged(image: &mut [u8], text: &str) -> Result<(), String> {
    let mut apps = Vec::new();
    for entry in image.get(TABLE).ok_or(DAMAGED)?.as_chunks::<32>().0 {
        if entry[..2] != [0xaa, 0x50] {
            break;
        }
        let start = word(entry, 4).ok_or(DAMAGED)? as usize;
        // Type 0 is an app. The merged image only holds the one it starts.
        if entry[2] == 0 && start < image.len() {
            apps.push(App::read(image, start).ok_or(DAMAGED)?);
        }
    }
    let at = fill(image, text)?;
    let app = apps
        .iter()
        .find(|app| {
            app.segments
                .iter()
                .any(|s| s.contains(&at) && at + HEADER + CAPACITY <= s.end)
        })
        .ok_or("The settings block is not inside the app of this image.")?;
    image[app.end - 33] = app.checksum(image);
    let hash = Sha256::digest(&image[app.start..app.end - 32]);
    image[app.end - 32..app.end].copy_from_slice(&hash);
    Ok(())
}

/// An app in an ESP32-S3 image. Its checksum and SHA-256 are its last 33 bytes.
struct App {
    start: usize,
    end: usize,
    segments: Vec<std::ops::Range<usize>>,
}

impl App {
    /// `None` if it is damaged, for another chip or has no SHA-256.
    fn read(file: &[u8], start: usize) -> Option<Self> {
        let header = file.get(start..start + 24)?;
        if header[0] != 0xe9 || header[12..14] != [9, 0] || header[23] != 1 {
            return None;
        }
        let mut at = start + 24;
        let mut segments = Vec::new();
        for _ in 0..header[1] {
            let end = (at + 8).checked_add(word(file, at + 4)? as usize)?;
            file.get(at + 8..end)?;
            segments.push(at + 8..end);
            at = end;
        }
        // The checksum is the last byte of the 16 that follow the segments.
        let end = start + ((at - start) / 16 + 1) * 16 + 32;
        let app = Self {
            start,
            end,
            segments,
        };
        let hash = file.get(end - 32..end)?;
        let sound = file[end - 33] == app.checksum(file)
            && Sha256::digest(&file[start..end - 32]).as_slice() == hash;
        sound.then_some(app)
    }

    fn checksum(&self, file: &[u8]) -> u8 {
        let bytes = self.segments.iter().flat_map(|s| &file[s.clone()]);
        bytes.fold(0xef, |sum, byte| sum ^ byte)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block() -> Vec<u8> {
        let mut block = MARKER.to_vec();
        block.extend(VERSION.to_le_bytes());
        block.resize(HEADER + CAPACITY, 0);
        block
    }

    fn text_in(data: &[u8]) -> &[u8] {
        let at = data.windows(16).position(|w| w == MARKER).unwrap();
        let len = word(data, at + 20).unwrap() as usize;
        let text = &data[at + HEADER..at + HEADER + len];
        assert_eq!(word(data, at + 24), Some(crc32(text)));
        assert!(
            data[at + HEADER + len..at + HEADER + CAPACITY]
                .iter()
                .all(|b| *b == 0)
        );
        text
    }

    /// A merged image with one app, whose second segment holds the block.
    fn merged() -> Vec<u8> {
        let mut image = vec![0xff; 0x10000];
        let mut entry = [0; 32];
        entry[..4].copy_from_slice(&[0xaa, 0x50, 0, 0x10]);
        entry[4..8].copy_from_slice(&0x10000u32.to_le_bytes());
        image[0x8000..0x8020].copy_from_slice(&entry);
        let mut header = [0; 24];
        (header[0], header[1], header[12], header[23]) = (0xe9, 2, 9, 1);
        image.extend(header);
        let (first, second) = (vec![7; 20], [vec![1; 40], block(), vec![2; 4]].concat());
        for data in [&first, &second] {
            image.extend(0u32.to_le_bytes());
            image.extend((data.len() as u32).to_le_bytes());
            image.extend(data);
        }
        image.resize(image.len().next_multiple_of(16), 0);
        if (24 + 16 + first.len() + second.len()).is_multiple_of(16) {
            image.resize(image.len() + 16, 0);
        }
        let sum = first.iter().chain(&second).fold(0xef, |sum, b| sum ^ b);
        *image.last_mut().unwrap() = sum;
        let hash = Sha256::digest(&image[0x10000..]);
        image.extend(hash);
        image
    }

    #[test]
    fn a_package_keeps_a_right_crc_and_nothing_of_an_older_text() {
        let bin = [vec![1; 8], block(), vec![2; 8]].concat();
        let dat = [vec![0; 12], crc16(&bin).to_le_bytes().to_vec()].concat();
        let mut package = Package { bin, dat };
        fill_package(&mut package, "version=1\nremote.password=secret\n").unwrap();
        fill_package(&mut package, "version=1\n").unwrap();
        assert_eq!(text_in(&package.bin), b"version=1\n");
        assert_eq!(package.dat[12..], crc16(&package.bin).to_le_bytes());
    }

    #[test]
    fn a_merged_image_stays_sound() {
        let mut image = merged();
        fill_merged(&mut image, "version=1\n").unwrap();
        assert_eq!(text_in(&image), b"version=1\n");
        assert!(App::read(&image, 0x10000).is_some());
    }

    #[test]
    fn anything_else_is_refused() {
        let text = "version=1\n";
        let mut damaged = merged();
        *damaged.last_mut().unwrap() ^= 1;
        assert!(fill_merged(&mut damaged, text).is_err());
        let mut cut = merged();
        cut.truncate(0x10100);
        assert!(fill_merged(&mut cut, text).is_err());
        assert!(fill_merged(&mut [0; 100], text).is_err());
        assert!(fill_merged(&mut merged(), &"x".repeat(CAPACITY + 1)).is_err());

        assert!(
            fill(&mut [0; 100], text)
                .unwrap_err()
                .contains("no settings block")
        );
        assert!(fill(&mut [block(), block()].concat(), text).is_err());
        assert!(fill(&mut block()[..200], text).is_err());
        let mut newer = block();
        newer[16] = 2;
        assert!(fill(&mut newer, text).is_err());
    }
}
