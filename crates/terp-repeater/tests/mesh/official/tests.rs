//! Checks that the official repeater behaves in the simulator, and compares it
//! with ours. `cargo xtask compare-official` runs these.
use crate::{
    all_linked, group_text, hops, only_its_regions_are_repeated,
    sim::{
        Firmware, Mesh,
        official::{files_after, new_prefs, put_esp_file, write_nrf_file},
    },
};
use embedded_storage::nor_flash::{ErrorType, NorFlash, ReadNorFlash};
use terp_protocol::{ControlMessage, Payload};
use terp_repeater::{
    app::{
        config::AppConfig,
        discovery::discover_neighbours_request,
        official::{OfficialFiles, littlefs1, spiffs},
    },
    platform::storage,
};

const MIXES: [&[Firmware]; 2] = [&[Firmware::Official], &[Firmware::Ours, Firmware::Official]];

#[test]
fn floods_cross_a_line_once() {
    for firmware in MIXES {
        let nodes: Vec<_> = firmware.iter().copied().cycle().take(3).collect();
        let mut mesh = Mesh::running(&nodes, &[(3, 0), (0, 1), (1, 2)], 1);
        mesh.inject(&group_text(7));
        mesh.run_ms(60_000);
        for node in 0..3 {
            let sent = mesh.sent_by(node);
            assert_eq!(sent.len(), 1, "{firmware:?} node {node}");
            assert_eq!(hops(&sent[0]), node + 1);
        }
    }
}

#[test]
fn regions_work_on_both() {
    only_its_regions_are_repeated(&[Firmware::OfficialDutch]);
    only_its_regions_are_repeated(&[Firmware::OursDutch, Firmware::OfficialDutch]);
    only_its_regions_are_repeated(&[Firmware::OfficialDutch, Firmware::OursDutch]);
}

#[test]
fn its_dutch_setup_is_ours() {
    let commands: Vec<_> = include_str!("dutch.txt").lines().collect();
    let files = files_after([7; 32], &commands, &FILES[..3]);
    let files = OfficialFiles {
        identity: &files[0],
        prefs: &files[1],
        regions: &files[2],
        ..Default::default()
    };
    let text = AppConfig::import_official(&files)
        .unwrap()
        .0
        .export_config(false);
    let ours = [
        include_str!("../../../../../profiles/defaults.conf"),
        include_str!("../../../../../profiles/new-repeater.conf"),
    ];
    let mesh_settings = [
        "radio.duty_cycle_percent=",
        "flood.",
        "advert.",
        "path.",
        "loop.",
        "multi.",
        "region.",
    ];
    for line in ours.iter().flat_map(|file| file.lines()) {
        // Capture is off on both, and it has no setting for it.
        if line != "region.capture=false" && mesh_settings.iter().any(|key| line.starts_with(key)) {
            assert!(
                text.lines().any(|found| found == line),
                "{line} not in\n{text}"
            );
        }
    }
}

#[test]
fn firmwares_accept_each_others_adverts() {
    for nodes in [
        [Firmware::Official, Firmware::Ours],
        [Firmware::Ours, Firmware::Official],
    ] {
        let mut mesh = Mesh::running(&nodes, &[(0, 1)], 1);
        mesh.type_line(0, "advert");
        mesh.run_ms(60_000);
        assert_eq!(mesh.sent_by(1).len(), 1, "{nodes:?}");
    }
}

#[test]
fn discovery_is_answered() {
    let mut mesh = Mesh::running(&[Firmware::Official], &[(0, 1)], 1);
    mesh.inject(&discover_neighbours_request(1).unwrap());
    mesh.run_ms(60_000);
    let sent = mesh.sent_by(0);
    assert!(
        matches!(&sent[..], [reply] if matches!(
            &reply.payload,
            Payload::Control(control)
                if matches!(control.message(), Ok(ControlMessage::DiscoverResponse { .. }))
        )),
        "{sent:?}"
    );
}

#[test]
fn a_busy_channel_is_waited_for() {
    for seed in 0..50 {
        let mut mesh = Mesh::running(&[Firmware::Official], &[(0, 1)], seed);
        mesh.inject(&group_text(1));
        mesh.run_ms(401);
        // Keeps the channel busy for longer than the random delay lasts.
        for id in 2..7 {
            mesh.inject(&group_text(id));
            mesh.run_ms(400);
        }
        mesh.run_ms(60_000);
        let sent = mesh.world.sent.borrow();
        let sent = &sent[mesh.started..];
        let first = sent.iter().find(|packet| packet.from == 0).unwrap();
        let talking = sent.iter().any(|packet| {
            packet.from == 1 && packet.start + 50 < first.start && packet.end > first.start
        });
        assert!(!talking, "seed {seed}");
    }
}

#[test]
fn a_dense_mesh_repeats_once() {
    for seed in 0..20 {
        let mut mesh = Mesh::running(&[Firmware::Official; 6], &all_linked(6), seed);
        mesh.inject(&group_text(7));
        mesh.run_ms(120_000);
        let sent: Vec<_> = (0..6).map(|node| mesh.sent_by(node).len()).collect();
        assert!(sent.iter().all(|&count| count <= 1), "{sent:?}");
        assert!(sent.iter().sum::<usize>() >= 5, "seed {seed}: {sent:?}");
    }
}

const FILES: [&str; 4] = [
    "/identity/_main.id",
    "/prefs.json",
    "/regions2",
    "/s_contacts",
];

#[test]
fn its_files_become_our_settings() {
    let admin = "ab".repeat(32);
    let reader = "cd".repeat(32);
    let writer = "ef".repeat(32);
    let files = files_after(
        [7; 32],
        &[
            "set name Dak \u{2192} \"Noord\"",
            "password geheim=1",
            "set ro.password kijk=2",
            "set guest.password gast=3",
            "set owner.info Me|and \\you",
            "set radio 869.525,250,11,6",
            "set tx 20",
            "set lat 52.123456",
            "set lon -4.5",
            "set repeat off",
            "set dutycycle 25",
            "set flood.max.unscoped 12",
            "set path.hash.mode 1",
            "set multi.acks 1",
            "set loop.detect strict",
            "set advert.interval 120",
            "set flood.advert.interval 12",
            "region put nl",
            "region put be",
            "region denyf be",
            "region default nl",
            "region denyf *",
            "region save",
            &format!("setperm {admin} 3"),
            &format!("setperm {reader} 1"),
            &format!("setperm {writer} 2"),
        ],
        &FILES,
    );
    let [identity, prefs, regions, contacts] = &files[..] else {
        panic!()
    };
    let files = OfficialFiles {
        identity,
        prefs,
        regions,
        contacts,
        ..Default::default()
    };
    let (config, lost) = AppConfig::import_official(&files).unwrap();
    assert_eq!(
        config.identity().public_key(),
        AppConfig::generated_defaults([7; 32])
            .identity()
            .public_key()
    );
    let text = config.export_config(false);
    for line in [
        "node.name=Dak \u{2192} \"Noord\"",
        "remote.password=geheim=1",
        "ro.password=kijk=2",
        "guest.password=gast=3",
        "owner.info=Me\\nand \\\\you",
        "radio.frequency_hz=869525000",
        "radio.bandwidth_hz=250000",
        "radio.spreading_factor=11",
        "radio.coding_rate=6",
        "radio.tx_power_dbm=20",
        "identity.lat=52.123456",
        "identity.lon=-4.500000",
        "repeat=off",
        "radio.duty_cycle_percent=25",
        "flood.max.unscoped=12",
        "path.hash.mode=1",
        "multi.acks=1",
        "loop.detect=strict",
        "advert.interval=120",
        "flood.advert.interval=12",
        "region.default=nl",
        "region.nl=true",
        "region.be=false",
        "region.*=false",
        &format!("acl.{admin}=admin"),
        &format!("ro.acl.{reader}=read-only"),
        &format!("ro.acl.{writer}=read-only"),
    ] {
        assert!(
            text.lines().any(|found| found == line),
            "{line} not in\n{text}"
        );
    }
    assert!(lost.is_empty(), "{lost:?}");
}

#[test]
fn an_unshared_location_stays_private() {
    let files = files_after(
        [7; 32],
        &["set lat 52.5", "set lon 4.5", "set advert.loc none"],
        &FILES,
    );
    let files = OfficialFiles {
        identity: &files[0],
        prefs: &files[1],
        ..Default::default()
    };
    let (config, lost) = AppConfig::import_official(&files).unwrap();
    assert!(!config.export_config(false).contains("52.5"));
    assert!(
        lost.iter().any(|lost| lost.contains("location")),
        "{lost:?}"
    );
}

/// `official-nrf.img` is for the tests that run without the official code.
#[test]
fn its_nrf_files_are_found() {
    let regions: Vec<_> = (0..20)
        .map(|index| format!("region put nl-{index}"))
        .collect();
    let mut commands = vec!["set name Dak", "region default nl-3", "region denyf *"];
    commands.splice(1..1, regions.iter().map(String::as_str));
    commands.push("region save");
    let files = files_after([7; 32], &commands, &FILES[..3]);
    let names = ["_main.id", "prefs.json", "regions2"];
    let mut disk = vec![0; 7 * 4096];
    for _ in 0..3 {
        for (name, file) in names.iter().zip(&files) {
            write_nrf_file(&mut disk, name, file);
        }
    }
    for (name, file) in names.iter().zip(&files) {
        assert_eq!(&littlefs1::read(&disk, name).unwrap(), file, "{name}");
    }
    let image = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/official-nrf.img");
    let used = disk.iter().rposition(|byte| *byte != 0xff).unwrap() + 1;
    if std::env::var_os("UPDATE_IMAGE").is_some() {
        std::fs::write(image, &disk[..used]).unwrap();
    }
    assert!(std::fs::read(image).unwrap() == disk[..used]);

    // Sizes around the ends of blocks, and more files than fit in one block.
    for round in 0..3 {
        for size in (0..40).chain(100..260).chain([1000, 4096, 9000]) {
            let file: Vec<_> = (0..size).map(|at| (at * 7 + round) as u8).collect();
            let name = format!("file{}", size % 11);
            write_nrf_file(&mut disk, &name, &file);
            assert_eq!(littlefs1::read(&disk, &name).unwrap(), file, "{size}");
        }
    }
    assert_eq!(littlefs1::read(&disk, "_main.id").unwrap(), files[0]);
    assert!(littlefs1::read(&disk, "missing").is_err());
}

/// `official-esp.img` is for the tests that run without the official code. It
/// is a partition of only eight blocks, where the boards have hundreds.
#[test]
fn its_esp32_files_are_found() {
    let regions: Vec<_> = (0..20)
        .map(|index| format!("region put nl-{index}"))
        .collect();
    let mut commands = vec!["set name Dak", "region default nl-3", "region denyf *"];
    commands.splice(1..1, regions.iter().map(String::as_str));
    commands.push("region save");
    let files = files_after([7; 32], &commands, &FILES[..3]);
    let mut disk = vec![0xff; 8 * 4096];
    let read = |disk: &[u8], name: &str| {
        spiffs::read(&mut Disk(disk.to_vec()), 0, disk.len() as u32, name)
    };
    // Often enough that it has to erase blocks, next to a file that stays.
    for round in 0..40 {
        put_esp_file(&mut disk, "/packet_log", Some(&[round; 700]), None);
        for (name, file) in FILES.iter().zip(&files) {
            put_esp_file(&mut disk, name, Some(file), None);
        }
    }
    put_esp_file(&mut disk, "/packet_log", None, None);
    for (name, file) in FILES.iter().zip(&files) {
        assert_eq!(&read(&disk, name).unwrap(), file, "{name}");
    }
    assert!(read(&disk, "/packet_log").is_err());
    let image = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/official-esp.img");
    let used = disk.iter().rposition(|byte| *byte != 0xff).unwrap() + 1;
    if std::env::var_os("UPDATE_IMAGE").is_some() {
        std::fs::write(image, &disk[..used]).unwrap();
    }
    assert!(std::fs::read(image).unwrap() == disk[..used]);

    // Sizes around the ends of pages.
    let contents = |size: usize, round: usize| -> Vec<u8> {
        (0..size).map(|at| (at * 7 + round) as u8).collect()
    };
    for round in 0..3 {
        for size in (0..40).chain(240..270).chain([501, 502, 503, 5000]) {
            let file = contents(size, round);
            let name = format!("/file{}", size % 3);
            put_esp_file(&mut disk, &name, Some(&file), None);
            assert_eq!(read(&disk, &name).unwrap(), file, "{size}");
        }
    }

    // A power cut during each write and erase of a replacement. The file then
    // has the start of the new contents, or what the old one had, and the other
    // files are whole.
    let new = contents(1500, 9);
    for round in 0..30 {
        let old = contents(1200, round);
        put_esp_file(&mut disk, "/prefs.json", Some(&old), None);
        for changes in 0.. {
            let mut cut = disk.clone();
            let done = put_esp_file(&mut cut, "/prefs.json", Some(&new), Some(changes));
            let found = read(&cut, "/prefs.json").unwrap_or_default();
            assert!(
                new.starts_with(&found) || old.starts_with(&found),
                "{round} {changes}"
            );
            assert!(!done || found == new);
            assert_eq!(
                read(&cut, "/identity/_main.id").unwrap(),
                files[0],
                "{round} {changes}"
            );
            if done {
                break;
            }
        }
        put_esp_file(&mut disk, "/packet_log", Some(&contents(900, round)), None);
    }
}

/// It converts its old file to the new one, so both have to mean the same.
#[test]
fn its_old_settings_are_read_the_same() {
    let mut old = vec![0; 295];
    let mut put = |at: usize, bytes: &[u8]| old[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, &3f32.to_le_bytes());
    put(4, b"Old one");
    put(40, &(-33.868_820f64).to_le_bytes());
    put(48, &151.209_29f64.to_le_bytes());
    put(56, b"secret");
    put(72, &915.8f32.to_le_bytes());
    put(76, &[-3i8 as u8, 1, 90]);
    put(88, b"guest");
    put(112, &[10, 5, 0, 1]);
    put(116, &31.25f32.to_le_bytes());
    put(121, &[2, 3, 0, 40, 24]);
    put(161, &[2]);
    put(170, b"Line 1\nLine 2");
    put(290, &[1, 64, 7, 1, 0]);

    let identity = &files_after([7; 32], &[], &FILES)[0];
    for len in [295, 290, 170, 124] {
        let prefs = &new_prefs(&old[..len]);
        assert!(!prefs.is_empty());
        let import = |files| {
            let (config, lost) = AppConfig::import_official(&files).unwrap();
            (config.export_config(false), lost)
        };
        let from_old = import(OfficialFiles {
            identity,
            old_prefs: &old[..len],
            ..Default::default()
        });
        let from_new = import(OfficialFiles {
            identity,
            prefs,
            ..Default::default()
        });
        if len == 295 {
            assert_eq!(from_old, from_new);
            assert!(from_old.0.contains("radio.frequency_hz=915800000"));
        }
        // What an older file lacks is our default here and its default there.
        for line in [
            "node.name=Old one",
            "remote.password=secret",
            "radio.spreading_factor=10",
        ] {
            assert!(
                from_old.0.lines().any(|found| found == line),
                "{len}: {line}"
            );
        }
    }
}

/// A SPIFFS partition for the reader.
struct Disk(Vec<u8>);

impl ErrorType for Disk {
    type Error = storage::Error;
}

impl ReadNorFlash for Disk {
    const READ_SIZE: usize = 1;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), storage::Error> {
        let at = offset as usize;
        bytes.copy_from_slice(&self.0[at..at + bytes.len()]);
        Ok(())
    }

    fn capacity(&self) -> usize {
        self.0.len()
    }
}

impl NorFlash for Disk {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = 4096;

    fn erase(&mut self, _: u32, _: u32) -> Result<(), storage::Error> {
        Err(storage::Error::Io)
    }

    fn write(&mut self, _: u32, _: &[u8]) -> Result<(), storage::Error> {
        Err(storage::Error::Io)
    }
}
