//! Which flash an ESP32 board uses, going by its partition table. That is our
//! own table, or the official one when the firmware came in through the
//! official update page, which only replaces the app.
use super::SLOT_LEN;

/// Up to the end of the last of the four slots, after two sectors left alone.
const SLOTS_END: u32 = 5 * SLOT_LEN;

/// The type and subtype of a partition, as far as they matter here.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Data, subtype `spiffs`.
    Spiffs,
    /// Data, subtype `coredump`.
    Coredump,
    Other,
}

pub struct Partition<'a> {
    pub label: &'a str,
    pub kind: Kind,
    pub offset: u32,
    pub len: u32,
    pub read_only: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Settings {
    pub start: u32,
    /// The sectors of the partition, if an earlier version of this firmware can
    /// have kept settings there.
    pub old_blocks: Option<usize>,
    /// How many free sectors there are after the slots.
    pub free: u32,
}

/// Where to keep the settings: our partition `label` of at least `len` bytes.
/// A table without it is the official one, whose core dump partition then
/// serves. Neither firmware writes there, apart from a crash of the official.
pub fn settings(partitions: &[Partition], label: &str, len: u32) -> Option<Settings> {
    let (found, min_len, old) = match partitions.iter().find(|found| found.label == label) {
        Some(ours) => (ours, len, true),
        None => {
            let dump = partitions
                .iter()
                .find(|found| found.kind == Kind::Coredump)?;
            (dump, SLOTS_END, false)
        }
    };
    (!found.read_only && found.len >= min_len).then(|| Settings {
        start: found.offset,
        old_blocks: old.then_some((found.len / (SLOT_LEN / 2)) as usize),
        free: found.len.saturating_sub(SLOTS_END) / (SLOT_LEN / 2),
    })
}

/// Where the official firmware's files are, as start and length. `by_size` is
/// where they are with its table for this flash size. That only counts outside
/// our own partitions, where nothing of ours is.
pub fn official(partitions: &[Partition], by_size: Option<(u32, u32)>) -> Option<(u32, u32)> {
    if let Some(spiffs) = partitions.iter().find(|found| found.kind == Kind::Spiffs) {
        return Some((spiffs.offset, spiffs.len));
    }
    by_size.filter(|&(start, len)| {
        !partitions.is_empty()
            && partitions
                .iter()
                .all(|found| start + len <= found.offset || start >= found.offset + found.len)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    const fn part(label: &str, kind: Kind, offset: u32, len: u32) -> Partition<'_> {
        Partition {
            label,
            kind,
            offset,
            len,
            read_only: false,
        }
    }

    /// `crates/terp-esp32/partitions.csv`.
    fn ours() -> Vec<Partition<'static>> {
        include_str!("../../../../terp-esp32/partitions.csv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| {
                let mut fields = line.split(',').map(str::trim);
                let mut next = || fields.next().unwrap();
                let (label, _, _) = (next(), next(), next());
                let mut number = || u32::from_str_radix(&next()[2..], 16).unwrap();
                part(label, Kind::Other, number(), number())
            })
            .collect()
    }

    /// Arduino-ESP32 2.0.17's `default_8MB.csv` and `default_16MB.csv`.
    fn official_table(app: u32, spiffs: (u32, u32), dump: u32) -> [Partition<'static>; 6] {
        [
            part("nvs", Kind::Other, 0x9000, 0x5000),
            part("otadata", Kind::Other, 0xe000, 0x2000),
            part("app0", Kind::Other, 0x1_0000, app),
            part("app1", Kind::Other, 0x1_0000 + app, app),
            part("spiffs", Kind::Spiffs, spiffs.0, spiffs.1),
            part("coredump", Kind::Coredump, dump, 0x1_0000),
        ]
    }

    #[test]
    fn our_own_table() {
        let table = ours();
        assert_eq!(
            settings(&table, "meshcore", 0x4_0000),
            Some(Settings {
                start: 0x62_0000,
                old_blocks: Some(64),
                free: 54,
            })
        );
        for files in [(0x67_0000, 0x18_0000), (0xc9_0000, 0x36_0000)] {
            assert_eq!(official(&table, Some(files)), Some(files));
        }
        // Not where one of our partitions is.
        assert_eq!(official(&table, Some((0x61_0000, 0x2_0000))), None);
        assert_eq!(official(&table, None), None);
        assert_eq!(official(&[], Some((0x67_0000, 0x18_0000))), None);
    }

    #[test]
    fn the_official_tables() {
        for (app, files, dump) in [
            (0x33_0000, (0x67_0000, 0x18_0000), 0x7f_0000),
            (0x64_0000, (0xc9_0000, 0x36_0000), 0xff_0000),
        ] {
            let table = official_table(app, files, dump);
            assert_eq!(
                settings(&table, "meshcore", 0x4_0000),
                Some(Settings {
                    start: dump,
                    old_blocks: None,
                    free: 6,
                })
            );
            // From the table, whatever the size in the bootloader header says.
            for by_size in [None, Some(files), Some((0x1000, 0x1000))] {
                assert_eq!(official(&table, by_size), Some(files));
            }
        }
    }

    #[test]
    fn a_partition_that_can_not_hold_the_settings_is_not_used() {
        for (kind, label) in [(Kind::Coredump, "coredump"), (Kind::Other, "meshcore")] {
            let mut found = part(label, kind, 0x1000, SLOTS_END - 1);
            assert_eq!(settings(&[found], "meshcore", SLOTS_END), None);
            found = part(label, kind, 0x1000, SLOTS_END);
            found.read_only = true;
            assert_eq!(settings(&[found], "meshcore", SLOTS_END), None);
        }
        // Ours is too small: the core dump partition is no replacement.
        let table = [
            part("meshcore", Kind::Other, 0x1000, 0x1000),
            part("coredump", Kind::Coredump, 0x2000, 0x1_0000),
        ];
        assert_eq!(settings(&table, "meshcore", 0x4_0000), None);
        assert_eq!(settings(&[], "meshcore", 0x4_0000), None);
    }
}
