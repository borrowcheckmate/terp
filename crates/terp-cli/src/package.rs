//! The firmware and init packet in a `-dfu-ota.zip`, as `adafruit-nrfutil
//! dfu genpkg` makes it and `tools/firmware-settings.mjs` reads it: three
//! entries, stored without compression.

use crate::dfu::crc16;

/// An application for the bootloader.
#[derive(Debug)]
pub struct Package {
    pub bin: Vec<u8>,
    pub dat: Vec<u8>,
}

const NOT_OURS: &str = "This is not a DFU package as this project makes them (a -dfu-ota.zip).";

/// Reads a package and checks that its parts and the firmware's CRC are right.
pub fn read(zip: &[u8]) -> Result<Package, String> {
    let entries = entries(zip).ok_or(NOT_OURS)?;
    let find = |end: &str| {
        entries
            .iter()
            .find(|(name, _)| name.ends_with(end))
            .map(|(_, d)| d.clone())
    };
    let (manifest, bin, dat) = match (find("manifest.json"), find(".bin"), find(".dat")) {
        (Some(m), Some(b), Some(d)) if entries.len() == 3 => (m, b, d),
        _ => return Err(NOT_OURS.into()),
    };
    if !String::from_utf8_lossy(&manifest).contains("\"application\"") {
        return Err(NOT_OURS.into());
    }
    // The init packet: 8 bytes of versions, the SoftDevices, and the CRC-16.
    let softdevices = dat
        .get(8..10)
        .map(|n| usize::from(u16::from_le_bytes([n[0], n[1]])));
    if dat.len() < 12 || Some(dat.len()) != softdevices.map(|n| 12 + 2 * n) {
        return Err(NOT_OURS.into());
    }
    let crc = u16::from_le_bytes([dat[dat.len() - 2], dat[dat.len() - 1]]);
    if crc != crc16(&bin) {
        return Err("The package is damaged: the firmware doesn't match its CRC.".into());
    }
    Ok(Package { bin, dat })
}

pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// The names and data of a zip without compression, from its central
/// directory, each checked against its CRC. `None` when it is anything else.
fn entries(zip: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let u16_at = |at: usize| {
        zip.get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let u32_at = |at: usize| {
        zip.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let tail = zip.len().checked_sub(22)?;
    if u32_at(tail)? != 0x0605_4b50 {
        return None;
    }
    let count = usize::from(u16_at(tail + 10)?);
    let mut central = u32_at(tail + 16)? as usize;
    let mut found = Vec::with_capacity(count.min(8));
    for _ in 0..count {
        if u32_at(central)? != 0x0201_4b50 || u16_at(central + 10)? != 0 {
            return None;
        }
        let crc = u32_at(central + 16)?;
        let size = u32_at(central + 20)? as usize;
        let name_len = usize::from(u16_at(central + 28)?);
        let skip = usize::from(u16_at(central + 30)?) + usize::from(u16_at(central + 32)?);
        let local = u32_at(central + 42)? as usize;
        let name =
            String::from_utf8(zip.get(central + 46..central + 46 + name_len)?.to_vec()).ok()?;
        if u32_at(local)? != 0x0403_4b50 {
            return None;
        }
        let start =
            local + 30 + usize::from(u16_at(local + 26)?) + usize::from(u16_at(local + 28)?);
        let data = zip.get(start..start.checked_add(size)?)?.to_vec();
        if crc32(&data) != crc {
            return None;
        }
        found.push((name, data));
        central += 46 + name_len + skip;
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zip without compression, as `zip -0` writes one.
    fn stored(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = Vec::new();
        let mut directory = Vec::new();
        for (name, data) in files {
            let offset = zip.len() as u32;
            let crc = crc32(data).to_le_bytes();
            let size = (data.len() as u32).to_le_bytes();
            let name_len = (name.len() as u16).to_le_bytes();
            zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            zip.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            zip.extend_from_slice(&crc);
            zip.extend_from_slice(&size);
            zip.extend_from_slice(&size);
            zip.extend_from_slice(&name_len);
            zip.extend_from_slice(&[0, 0]);
            zip.extend_from_slice(name.as_bytes());
            zip.extend_from_slice(data);
            directory.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            directory.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            directory.extend_from_slice(&crc);
            directory.extend_from_slice(&size);
            directory.extend_from_slice(&size);
            directory.extend_from_slice(&name_len);
            directory.extend_from_slice(&[0; 12]);
            directory.extend_from_slice(&offset.to_le_bytes());
            directory.extend_from_slice(name.as_bytes());
        }
        let start = zip.len() as u32;
        let count = (files.len() as u16).to_le_bytes();
        zip.extend_from_slice(&directory);
        zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        zip.extend_from_slice(&[0, 0, 0, 0]);
        zip.extend_from_slice(&count);
        zip.extend_from_slice(&count);
        zip.extend_from_slice(&(directory.len() as u32).to_le_bytes());
        zip.extend_from_slice(&start.to_le_bytes());
        zip.extend_from_slice(&[0, 0]);
        zip
    }

    fn dat_for(bin: &[u8]) -> Vec<u8> {
        let mut dat = vec![
            0x52, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1, 0, 0xfe, 0xff,
        ];
        dat.extend_from_slice(&crc16(bin).to_le_bytes());
        dat
    }

    const MANIFEST: &[u8] = br#"{"manifest": {"application": {"bin_file": "app.bin", "dat_file": "app.dat"}, "dfu_version": 0.5}}"#;

    #[test]
    fn a_package_gives_its_firmware_and_init_packet() {
        let bin = vec![1u8, 2, 3, 4, 5];
        let dat = dat_for(&bin);
        let zip = stored(&[
            ("app.bin", &bin),
            ("app.dat", &dat),
            ("manifest.json", MANIFEST),
        ]);
        let package = read(&zip).unwrap();
        assert_eq!((package.bin, package.dat), (bin, dat));
    }

    #[test]
    fn a_damaged_or_other_file_is_refused() {
        let bin = vec![1u8, 2, 3, 4, 5];
        let wrong = dat_for(&[9]);
        let zip = stored(&[
            ("app.bin", &bin),
            ("app.dat", &wrong),
            ("manifest.json", MANIFEST),
        ]);
        assert!(read(&zip).unwrap_err().contains("damaged"));
        let mut zip = stored(&[
            ("app.bin", &bin),
            ("app.dat", &dat_for(&bin)),
            ("manifest.json", MANIFEST),
        ]);
        zip[40] ^= 0xff;
        assert!(read(&zip).is_err(), "a byte changed in an entry");
        assert!(read(b"not a zip at all, but long enough to have a tail").is_err());
        assert!(read(&stored(&[("app.bin", &bin)])).is_err());
    }

    #[test]
    fn crcs_match_known_values() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        // CRC-16/CCITT-FALSE, which crc16_compute of the Nordic SDK is too.
        assert_eq!(crc16(b"123456789"), 0x29b1);
    }
}
