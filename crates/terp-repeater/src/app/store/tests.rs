mod coredump;
mod flash;
mod posts;
mod proven;

use super::{old::options, *};
use crate::app::{
    official::{littlefs1, spiffs},
    settings_block,
};
use flash::{Flash, PAGE};
use littlefs_rust::Filesystem;
use std::string::String;
extern crate std;

/// As on the nRF boards: the old pages, followed by the spare slot.
const PAGES: usize = 7;
const SPARE: u32 = (PAGES * PAGE) as u32;
/// As on the ESP32 boards, somewhere in the flash.
const PARTITION: u32 = PAGE as u32;
const BLOCKS: usize = 64;
/// Where the official firmware has its files on them, after the partition.
const OFFICIAL: usize = (1 + BLOCKS) * PAGE;
const OFFICIAL_LEN: usize = 8 * PAGE;
/// Written by the official code, see `its_nrf_files_are_found` and
/// `its_esp32_files_are_found`.
const NRF_IMAGE: &[u8] = include_bytes!("../../../tests/official-nrf.img");
const ESP_IMAGE: &[u8] = include_bytes!("../../../tests/official-esp.img");

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Nrf,
    Esp,
    /// An ESP32 board with the official partition table.
    Dump,
}

impl Kind {
    fn blank(self) -> Flash {
        Flash::new(match self {
            Kind::Nrf => (PAGES + 2) * PAGE,
            Kind::Esp | Kind::Dump => OFFICIAL + OFFICIAL_LEN,
        })
    }

    fn store(self, flash: &Flash) -> SettingsStore<Flash> {
        let official = Some((OFFICIAL as u32, OFFICIAL_LEN as u32));
        match self {
            Kind::Nrf => SettingsStore::nrf(flash.clone(), SPARE, 0, PAGES),
            Kind::Esp => SettingsStore::esp(flash.clone(), PARTITION, Some(BLOCKS), official),
            Kind::Dump => SettingsStore::esp(flash.clone(), PARTITION, None, official),
        }
    }

    fn open(self, flash: &Flash) -> SettingsStore<Flash> {
        let mut store = self.store(flash);
        store.open().unwrap();
        store
    }
}

fn read(store: &mut SettingsStore<Flash>) -> Result<Vec<u8>, Error> {
    let mut buffer = [0; slots::MAX_LEN];
    let len = store.read(APP_CONFIG_KEY, &mut buffer)?;
    Ok(buffer[..len].to_vec())
}

fn save(store: &mut SettingsStore<Flash>, data: &[u8]) -> Result<(), Error> {
    store.write_atomic(APP_CONFIG_KEY, data)
}

fn settings(seed: usize, len: usize) -> Vec<u8> {
    (0..len).map(|at| (seed * 31 + at) as u8).collect()
}

fn text(config: Vec<u8>) -> String {
    String::from_utf8(config).unwrap()
}

#[test]
fn saving_never_runs_out_of_room() {
    let flash = Kind::Nrf.blank();
    let mut store = Kind::Nrf.open(&flash);
    assert_eq!(read(&mut store), Err(Error::NotFound));
    for count in 0..5000 {
        let data = settings(count, 1 + count * 1237 % slots::MAX_LEN);
        save(&mut store, &data).unwrap();
        assert_eq!(read(&mut store).unwrap(), data, "{count}");
    }
    assert_eq!(
        read(&mut Kind::Nrf.open(&flash)).unwrap(),
        settings(4999, 1 + 4999 * 1237 % 4096)
    );
}

#[test]
fn only_the_settings_file_is_kept() {
    let mut store = Kind::Nrf.open(&Kind::Nrf.blank());
    assert_eq!(store.write_atomic("other", b"x"), Err(Error::InvalidKey));
    assert_eq!(store.read("other", &mut []), Err(Error::InvalidKey));
    let too_long = settings(0, slots::MAX_LEN + 1);
    assert_eq!(save(&mut store, &too_long), Err(Error::BufferTooSmall));
}

#[test]
fn a_power_cut_during_a_save_leaves_the_old_or_the_new_settings() {
    for kind in [Kind::Nrf, Kind::Esp, Kind::Dump] {
        // With empty slots, and with all of them in use.
        for saves in [0, 1, 2, 4, 5] {
            let flash = kind.blank();
            let mut store = kind.open(&flash);
            for count in 0..saves {
                save(&mut store, &settings(count, 100 + count)).unwrap();
            }
            let old = (saves > 0).then(|| settings(saves - 1, 99 + saves));
            let new = settings(99, 3001);
            flash.every_power_cut(|cut| {
                let done = save(&mut kind.open(&cut), &new).is_ok();
                cut.restore_power();
                let mut store = kind.open(&cut);
                let found = read(&mut store).ok();
                assert!(
                    found == old || found.as_ref() == Some(&new),
                    "{kind:?} {saves}"
                );
                for count in 0..3 {
                    save(&mut store, &settings(count, 50)).unwrap();
                    assert_eq!(read(&mut kind.open(&cut)).unwrap(), settings(count, 50));
                }
                done
            });
        }
    }
}

#[test]
fn a_flash_that_does_not_write_is_an_error() {
    for kind in [Kind::Nrf, Kind::Esp, Kind::Dump] {
        let flash = kind.blank();
        let mut store = kind.open(&flash);
        save(&mut store, b"node.name=Old").unwrap();
        for _ in 0..4 {
            flash.stop_writing(true);
            assert_eq!(save(&mut store, b"node.name=New"), Err(Error::Corrupt));
            assert_eq!(read(&mut store).unwrap(), b"node.name=Old");
            flash.stop_writing(false);
            save(&mut store, b"node.name=Old").unwrap();
        }
    }
}

#[test]
fn damaged_slots_do_not_panic() {
    let flash = Kind::Nrf.blank();
    let mut store = Kind::Nrf.open(&flash);
    save(&mut store, b"node.name=Old").unwrap();
    save(&mut store, b"node.name=New").unwrap();
    let whole = flash.copy();
    // Every byte of the headers and settings.
    for slot in [0, slots::SLOT_LEN as usize] {
        for at in slot..slot + 32 {
            for value in [0, 0xff, whole.byte(at) ^ 1] {
                let damaged = whole.copy();
                damaged.set(at, value);
                let found = read(&mut Kind::Nrf.store(&damaged)).unwrap();
                assert!(found == b"node.name=Old" || found == b"node.name=New");
            }
        }
    }
    // Noise all over.
    let mut noise = 1u32;
    for _ in 0..200 {
        let damaged = whole.copy();
        for _ in 0..20 {
            noise = noise.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
            let at = (noise >> 8) as usize % (2 * slots::SLOT_LEN as usize);
            damaged.set(if noise & 1 == 0 { at % 24 } else { at }, noise as u8);
        }
        let _ = read(&mut Kind::Nrf.store(&damaged));
    }
}

/// Cuts the power at every moment of the first start, and again during the
/// second. The settings must be taken over, and the spare slot left erased.
fn takes_over(kind: Kind, before: &Flash, expected: &[u8]) {
    let check = |flash: &Flash| {
        let mut store = kind.open(flash);
        assert_eq!(read(&mut store).unwrap(), expected);
        // They are in a slot now.
        assert!(store.scan().unwrap().1.is_some());
        match kind {
            // The private key is not left behind.
            Kind::Nrf => assert!(flash.is_erased(SPARE as usize, slots::SLOT_LEN as usize)),
            // The official firmware still finds its files.
            Kind::Esp | Kind::Dump => assert_eq!(
                flash.range(OFFICIAL, OFFICIAL_LEN),
                before.range(OFFICIAL, OFFICIAL_LEN)
            ),
        }
    };
    // Recovery firmware and boot settings read without writing.
    let flash = before.copy();
    assert_eq!(read(&mut kind.store(&flash)).unwrap(), expected);
    assert_eq!(save(&mut kind.store(&flash), b""), Err(Error::NotAvailable));
    assert!(flash.same(before));

    before.every_power_cut(|first| {
        let done = kind.store(&first).open().is_ok();
        first.restore_power();
        assert_eq!(read(&mut kind.store(&first)).unwrap(), expected);
        first.every_power_cut(|second| {
            let done = kind.store(&second).open().is_ok();
            second.restore_power();
            check(&second);
            done
        });
        done
    });
}

/// An old filesystem, saved to as earlier versions did.
struct Old(Flash);

impl Old {
    fn new(kind: Kind) -> Self {
        let flash = kind.blank();
        Filesystem::format_device_with_options(&mut Self::device(kind, &flash), options()).unwrap();
        Self(flash)
    }

    fn device(kind: Kind, flash: &Flash) -> flash::Blocks {
        match kind {
            Kind::Nrf => flash.device(0, PAGES),
            Kind::Esp | Kind::Dump => flash.device(PARTITION, BLOCKS),
        }
    }

    fn save(kind: Kind, flash: &Flash, data: &[u8]) -> littlefs_rust::Result<()> {
        let device = Self::device(kind, flash);
        let mut files = Filesystem::mount_device_mut_with_options(device, options())?;
        files.write_file(".pending", data)?;
        files.sync()?;
        files.rename_file(".pending", APP_CONFIG_KEY)?;
        files.sync()
    }
}

fn saved(kind: Kind, saves: usize, len: usize) -> Flash {
    let flash = Old::new(kind).0;
    for count in 0..saves {
        Old::save(kind, &flash, &settings(count, len)).unwrap();
    }
    flash
}

#[test]
fn takes_over_the_official_settings() {
    let flash = Kind::Nrf.blank();
    flash.fill(0, NRF_IMAGE);
    let expected = read(&mut Kind::Nrf.store(&flash)).unwrap();
    let config = text(expected.clone());
    for line in ["node.name=Dak", "region.default=nl-3", "region.nl-19=true"] {
        assert!(config.lines().any(|found| found == line), "{config}");
    }
    // Those of a new repeater are not added.
    assert!(!config.contains("region.bx="), "{config}");
    takes_over(Kind::Nrf, &flash, &expected);
}

#[test]
fn takes_over_the_official_settings_on_esp32() {
    let nrf = Kind::Nrf.blank();
    nrf.fill(0, NRF_IMAGE);
    let nrf = text(read(&mut Kind::Nrf.store(&nrf)).unwrap());
    let key = |config: &str| {
        let line = config.lines().find(|line| line.starts_with("identity."));
        line.map(String::from).unwrap()
    };

    // Without and with a filesystem of ours that has no settings.
    for flash in [Kind::Esp.blank(), Old::new(Kind::Esp).0] {
        flash.fill(OFFICIAL, ESP_IMAGE);
        let expected = read(&mut Kind::Esp.store(&flash)).unwrap();
        let config = text(expected.clone());
        for line in ["node.name=Dak", "region.default=nl-3", "region.nl-19=true"] {
            assert!(config.lines().any(|found| found == line), "{config}");
        }
        // Both images were made with the same key.
        assert_eq!(key(&config), key(&nrf));
        takes_over(Kind::Esp, &flash, &expected);
    }
}

#[test]
fn our_own_settings_on_esp32_are_not_replaced_by_the_official_ones() {
    let flash = saved(Kind::Esp, 1, 100);
    flash.fill(OFFICIAL, ESP_IMAGE);
    takes_over(Kind::Esp, &flash, &settings(0, 100));

    let flash = Kind::Esp.blank();
    save(&mut Kind::Esp.open(&flash), b"node.name=New").unwrap();
    flash.fill(OFFICIAL, ESP_IMAGE);
    assert_eq!(read(&mut Kind::Esp.open(&flash)).unwrap(), b"node.name=New");
}

fn filled_block() -> Vec<u8> {
    settings_block::filled(b"node.name=Filled\nregion.nl-ut=true\n").unwrap()
}

#[test]
fn the_image_settings_win_from_the_official_ones() {
    for (kind, at, image) in [(Kind::Nrf, 0, NRF_IMAGE), (Kind::Esp, OFFICIAL, ESP_IMAGE)] {
        let flash = kind.blank();
        flash.fill(at, image);
        let mut store = kind.store(&flash);
        store.block = filled_block;
        store.open().unwrap();
        let config = text(read(&mut store).unwrap());
        // The official name is replaced, and its other settings stay.
        for line in ["node.name=Filled", "region.nl-ut=true", "region.nl-19=true"] {
            assert!(config.lines().any(|found| found == line), "{config}");
        }
        // Saved, so a normal image keeps them.
        assert_eq!(text(read(&mut kind.open(&flash)).unwrap()), config);
    }
}

#[test]
fn the_image_settings_do_not_replace_saved_ones() {
    for kind in [Kind::Nrf, Kind::Esp] {
        let flash = saved(kind, 1, 100);
        let mut store = kind.store(&flash);
        store.block = filled_block;
        store.open().unwrap();
        assert_eq!(read(&mut store).unwrap(), settings(0, 100));
    }
}

/// Such as beyond the end of the chip.
#[test]
fn starts_when_the_official_files_can_not_be_read() {
    let flash = Kind::Esp.blank();
    let beyond = (OFFICIAL + OFFICIAL_LEN) as u32;
    let mut store = SettingsStore::esp(flash, PARTITION, Some(BLOCKS), Some((beyond, 4096)));
    store.open().unwrap();
    assert_eq!(read(&mut store), Err(Error::NotFound));
    save(&mut store, b"node.name=New").unwrap();
}

#[test]
fn takes_over_our_old_settings_on_nrf() {
    for (saves, len) in [(1, 100), (20, 4096)] {
        let expected = settings(saves - 1, len);
        takes_over(Kind::Nrf, &saved(Kind::Nrf, saves, len), &expected);
    }
}

/// Versions before this one could lose power after writing the spare area.
#[test]
fn takes_over_what_an_earlier_takeover_left() {
    let config = b"node.name=Old";
    let mut spare = b"MCRS".to_vec();
    spare.extend_from_slice(&(config.len() as u32).to_le_bytes());
    spare.extend_from_slice(&littlefs1::crc(config).to_le_bytes());
    spare.extend_from_slice(config);
    // Before formatting finished, and after.
    for flash in [Kind::Nrf.blank(), saved(Kind::Nrf, 0, 0)] {
        flash.fill(SPARE as usize, &spare);
        takes_over(Kind::Nrf, &flash, config);
    }
    // Saved settings are not replaced.
    let flash = saved(Kind::Nrf, 1, 100);
    flash.fill(SPARE as usize, &spare);
    takes_over(Kind::Nrf, &flash, &settings(0, 100));
}

#[test]
fn takes_over_our_old_settings_on_esp32() {
    let flash = Old::new(Kind::Esp).0;
    let mut avoided = false;
    // LittleFS can't save more than 112 times.
    for count in 0..110 {
        let expected = settings(count, [100, 1000, 4096][count % 3]);
        Old::save(Kind::Esp, &flash, &expected).unwrap();
        let taken = flash.copy();
        assert_eq!(
            read(&mut Kind::Esp.open(&taken)).unwrap(),
            expected,
            "{count}"
        );
        // The first slot still has what LittleFS left there.
        let first = PARTITION + slots::SLOT_LEN;
        let later = slots::read(&mut taken.clone(), first).unwrap().is_none();
        // Cut the power after a few numbers of saves, and the first time that
        // the old file is where the first slot would go.
        if [0, 56, 109].contains(&count) || (later && !avoided) {
            takes_over(Kind::Esp, &flash, &expected);
        }
        avoided |= later;
    }
    assert!(avoided, "nothing to avoid");
}

/// Such a board is stuck with the settings of its 112th save.
#[test]
fn takes_over_when_the_old_filesystem_can_not_save_any_more() {
    for kind in [Kind::Nrf, Kind::Esp] {
        let flash = Old::new(kind).0;
        let mut saves = 0;
        while Old::save(kind, &flash, &settings(saves, 1000)).is_ok() {
            saves += 1;
        }
        // It keeps trying.
        for _ in 0..3 {
            assert!(Old::save(kind, &flash, &settings(saves, 1000)).is_err());
        }
        takes_over(kind, &flash, &settings(saves - 1, 1000));
    }
}

#[test]
fn takes_over_after_an_interrupted_old_save() {
    let flash = saved(Kind::Esp, 3, 1000);
    flash.every_power_cut(|cut| {
        let done = Old::save(Kind::Esp, &cut, &settings(3, 1000)).is_ok();
        cut.restore_power();
        let found = read(&mut Kind::Esp.open(&cut)).unwrap();
        assert!(found == settings(2, 1000) || found == settings(3, 1000));
        done
    });
}

#[test]
fn takes_over_the_format_before_littlefs() {
    let flash = Kind::Esp.blank();
    let config = settings(7, slots::MAX_LEN);
    let mut record = b"MCFS\x01\x08\0\0".to_vec();
    record.extend_from_slice(&(config.len() as u32).to_le_bytes());
    record.extend_from_slice(b"app.conf");
    record.extend_from_slice(&config);
    flash.fill(PARTITION as usize, &record);
    takes_over(Kind::Esp, &flash, &config);
}

#[test]
fn a_damaged_old_filesystem_is_not_overwritten() {
    let flash = saved(Kind::Esp, 1, 100);
    flash.fill(OFFICIAL, ESP_IMAGE);
    for block in 0..2 {
        // All but the magic.
        let at = PARTITION as usize + block * PAGE;
        flash.fill(at, &[0; 12]);
        flash.fill(at + 20, &[0; PAGE - 20]);
    }
    let before = flash.copy();
    let mut store = Kind::Esp.store(&flash);
    assert_eq!(store.open(), Err(Error::Corrupt));
    assert_eq!(save(&mut store, b"node.name=New"), Err(Error::NotAvailable));
    assert!(flash.same(&before));
}

#[test]
fn a_damaged_official_nrf_disk_does_not_panic() {
    for at in 0..NRF_IMAGE.len() {
        let mut image = NRF_IMAGE.to_vec();
        for value in [0, 0xff, image[at] ^ 1] {
            image[at] = value;
            for name in ["_main.id", "prefs.json", "missing"] {
                let _ = littlefs1::read(&image, name);
                let _ = littlefs1::read(&image[..at], name);
            }
        }
    }
}

#[test]
fn a_damaged_official_esp32_partition_does_not_panic() {
    let mut flash = Flash::new(OFFICIAL_LEN);
    flash.fill(0, ESP_IMAGE);
    let names = ["/identity/_main.id", "/regions2", "/missing"];
    let read_all = || {
        for name in names {
            let _ = spiffs::read(&mut flash.clone(), 0, OFFICIAL_LEN as u32, name);
        }
    };
    let image = flash.copy();
    for at in 0..ESP_IMAGE.len() {
        for value in [0, 0xff, image.byte(at) ^ 1] {
            if value != image.byte(at) {
                flash.set(at, value);
                read_all();
            }
        }
        flash.set(at, image.byte(at));
    }
    // Noise all over, and lengths that are not the partition's.
    let mut noise = 1u32;
    for round in 0..500 {
        for _ in 0..200 {
            noise = noise.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
            flash.set((noise >> 8) as usize % OFFICIAL_LEN, noise as u8);
        }
        let len = (round % 10 * PAGE) as u32;
        let _ = spiffs::read(&mut flash, 0, len, names[0]);
        for name in names {
            let _ = spiffs::read(&mut flash, 0, OFFICIAL_LEN as u32, name);
        }
    }
}
