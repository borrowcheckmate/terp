//! `terp nearby` against a simulated companion, repeaters and Bluetooth.

use super::*;

mod after;
pub(crate) mod sim;
mod status;
use sim::*;

#[test]
fn reads_and_saves_the_settings() {
    let mut r = repeater("Tower", KEY_A);
    r.settings.insert("password".into(), "hidden".into());
    let mut run = Run::new(vec![r]);
    read_only(&mut run, "Tower", "secret").unwrap();
    let text = &run.files()[0];
    assert!(
        text.starts_with("# Settings of Tower, read 2025-12-17 19:33 UTC\n# board: RAK4631\n"),
        "{text}"
    );
    assert!(text.contains(&format!("# public key: {KEY_A}\n# battery: 4012 mV\n")));
    assert!(
        text.ends_with("set name Tower\nset radio 869.618,62.5,8,8\nset tx 22\n"),
        "{text}"
    );
    assert!(!text.contains("hidden") && !(text.clone() + &run.output()).contains("secret"));
    assert_eq!(run.prompts, ["Admin password of Tower: "]);
    assert!(!run.mesh.borrow()[0].admin, "logged out");
    assert!(run.output().contains("Battery: 4012 mV"));
    let name = std::fs::read_dir(&run.out)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name();
    assert_eq!(name.to_str().unwrap(), "Tower-a1a1a1a1-20251217-193320.txt");
}

#[test]
fn copies_the_filters_and_newer_settings() {
    let mut r = repeater("Tower", KEY_A);
    for (k, v) in [
        ("dc.gate", "on"),
        ("radio.preamble", "short"),
        ("filter age", "off"),
        ("filter rate", "02 auto"),
        ("filter watch", "Public,#a,#b"),
        ("filter block", "#c,#d"),
    ] {
        r.settings.insert(k.into(), v.into());
    }
    let mut run = Run::new(vec![r]);
    read_only(&mut run, "Tower", "secret").unwrap();
    let text = &run.files()[0];
    for line in [
        "set dc.gate on",
        "set radio.preamble short",
        "filter age off",
        "filter rate 02 auto",
        "filter watch add #a",
        "filter watch add #b",
        "filter block remove Public",
        "filter block add #c",
        "filter block add #d",
    ] {
        assert!(text.lines().any(|l| l == line), "{line}");
    }
    assert!(!text.contains("filter watch add Public"));
}

#[test]
fn every_setting_of_the_firmware_is_known() {
    // Fails when cli.rs gains a `get` key that is neither copied nor left out on purpose.
    let source = include_str!("../../../terp-repeater/src/app/cli.rs");
    let body = source
        .split("async fn handle_get_command")
        .nth(1)
        .unwrap()
        .split("async fn handle_set_command")
        .next()
        .unwrap();
    let mut keys = Vec::new();
    for line in body.lines() {
        let quoted = |rest: &str| {
            rest.strip_prefix('"')
                .and_then(|r| r.split('"').next())
                .map(str::to_owned)
        };
        if let Some(key) = line
            .strip_prefix("        ")
            .filter(|l| !l.starts_with(' '))
            .and_then(quoted)
        {
            let after = &line[8 + key.len() + 2..];
            if after.starts_with(" =>") || after.starts_with(" if ") {
                keys.push(key);
            }
        } else if let Some(key) = line
            .strip_prefix("                ")
            .filter(|l| !l.starts_with(' '))
            .and_then(quoted)
            && line.contains("=> format!")
        {
            keys.push(format!("wifi.{key}"));
        }
    }
    assert!(keys.len() > 30, "found the keys: {keys:?}");
    let unknown: Vec<&String> = keys
        .iter()
        .filter(|k| !SETTINGS.contains(&k.as_str()) && !NOT_COPIED.contains(&k.as_str()))
        .collect();
    assert!(
        unknown.is_empty(),
        "teach nearby.rs these settings: {unknown:?}"
    );
}

#[test]
fn finds_a_repeater_by_the_start_of_its_key() {
    let mut run = Run::new(vec![repeater("Tower", KEY_A), repeater("Other", KEY_B)]);
    read_only(&mut run, "B2B2b2", "secret").unwrap();
    assert!(run.output().contains("Found Other (b2b2b2b2b2b2)"));
}

#[test]
fn two_repeaters_with_the_same_name_ask_for_the_key() {
    let mut run = Run::new(vec![repeater("Tower", KEY_A), repeater("Tower", KEY_B)]);
    assert!(
        read_only(&mut run, "Tower", "secret")
            .unwrap_err()
            .contains("2 repeaters match 'Tower': a1a1a1a1a1a1, b2b2b2b2b2b2")
    );
    assert!(run.prompts.is_empty(), "no password asked");
    read_only(&mut run, "b2b2", "secret").unwrap();
}

#[test]
fn an_unknown_repeater() {
    let mut run = Run::new(vec![repeater("Tower", KEY_A)]);
    assert!(
        read_only(&mut run, "Bridge", "secret")
            .unwrap_err()
            .contains("No repeater 'Bridge'")
    );
}

#[test]
fn a_wrong_or_empty_password_saves_nothing() {
    let mut run = Run::new(vec![repeater("Tower", KEY_A)]);
    assert!(
        read_only(&mut run, "Tower", "wrong")
            .unwrap_err()
            .contains("a wrong password gets none")
    );
    assert!(run.files().is_empty() && run.mesh.borrow()[0].commands.is_empty());
    assert!(
        !run.output()
            .replace("a wrong password", "")
            .contains("wrong")
    );
    assert!(
        read_only(&mut run, "Tower", "")
            .unwrap_err()
            .contains("without admin rights")
    );
    assert!(run.files().is_empty());
}

#[test]
fn a_repeater_that_does_not_answer() {
    let mut r = repeater("Tower", KEY_A);
    r.answers = false;
    let mut run = Run::new(vec![r]);
    assert!(
        read_only(&mut run, "Tower", "secret")
            .unwrap_err()
            .contains("No answer to the login")
    );
    assert!(run.files().is_empty());
}

#[test]
fn asks_again_and_takes_no_late_answer_for_another() {
    let mut run = Run::new(vec![repeater("Tower", KEY_A)]);
    read_only(&mut run, "Tower", "secret").unwrap();
    let mut late = repeater("Tower", KEY_A);
    late.late_every = Some(30);
    let mut slow = Run::new(vec![late]);
    read_only(&mut slow, "Tower", "secret").unwrap();
    let asked = |run: &Run| run.mesh.borrow()[0].commands.len();
    assert!(asked(&slow) >= asked(&run) + 2, "some were asked again");
    assert_eq!(slow.files(), run.files());
}

#[test]
fn a_lost_connection_saves_nothing_halfway() {
    let mut run = Run::new(vec![repeater("Tower", KEY_A)]);
    let error = run
        .tool("Tower", "secret", None, &mut Bluetooth::default(), |sim| {
            sim.drop_after = Some(20)
        })
        .unwrap_err();
    assert!(
        error.contains("Lost the connection to the companion"),
        "{error}"
    );
    assert!(run.files().is_empty());
}

#[test]
fn commands_are_newer_than_a_login_from_a_clock_ahead() {
    let mut run = Run::new(vec![repeater("Tower", KEY_A)]);
    run.tool("Tower", "secret", None, &mut Bluetooth::default(), |sim| {
        sim.clock_ahead = 3600
    })
    .unwrap();
}

#[test]
fn another_public_key_is_refused() {
    let mut r = repeater("Tower", KEY_A);
    r.claims = Some(KEY_B.into());
    let mut run = Run::new(vec![r]);
    assert!(
        read_only(&mut run, "Tower", "secret")
            .unwrap_err()
            .contains("another public key")
    );
    assert!(run.files().is_empty());
}

fn updating(ota: &str, version: &str) -> (Run, Bluetooth) {
    let mut r = repeater("Tower", KEY_A);
    r.ota = Some(ota.into());
    r.version = version.into();
    let air = Bluetooth {
        version: "Terp 0.3.3+f271fdf1".into(),
        ..Default::default()
    };
    (Run::new(vec![r]), air)
}

const FILE: &str = "terp-rak4631-f271fdf1-dfu-ota.zip";

#[test]
fn updates_a_terp_repeater_and_checks_it() {
    let (mut run, mut air) = updating("OTA: rebooting into the bootloader", "Terp 0.3.2+1b6d5c0c");
    // One that the old firmware didn't have.
    air.changes = vec![("filter block", "Public")];
    run.tool("Tower", "secret", Some(FILE), &mut air, |_| {})
        .unwrap();
    assert!(run.output().contains("New: filter block Public"));
    assert_eq!(air.calls, ["ready", "install 1000 None"]);
    assert!(
        run.mesh.borrow()[0]
            .commands
            .contains(&"ota start".to_owned())
    );
    assert!(
        run.output()
            .contains("Same public key and settings as before.")
    );
    assert_eq!(run.prompts.len(), 1, "the password is asked once");
    // An older one, which doesn't tell its bootloader.
    assert!(run.output().contains("Warning: the bootloader"));
}

#[test]
fn a_terp_repeater_that_tells_its_bootloader_gets_no_warning() {
    let (mut run, mut air) = updating("OTA: rebooting into the bootloader", "Terp 0.1.0+1b6d5c0c");
    run.mesh.borrow_mut()[0]
        .settings
        .insert("bootloader.ver".into(), "0.9.2-OTAFIX2.2".into());
    run.tool("Tower", "secret", Some(FILE), &mut air, |_| {})
        .unwrap();
    assert!(!run.output().contains("Warning: the bootloader"));
}

/// As Terp did over the mesh until December 2026.
#[test]
fn updates_a_terp_repeater_that_reports_as_official() {
    const HIDDEN: &str = "v1.19.0-a292187 (Build: 03-Dec-2026)";
    let (mut run, mut air) = updating("OTA: rebooting into the bootloader", HIDDEN);
    run.mesh.borrow_mut()[0]
        .settings
        .insert("firmware.ident".into(), "official".into());
    run.tool("Tower", "secret", Some(FILE), &mut air, |_| {})
        .unwrap();
    assert_eq!(air.calls, ["ready", "install 1000 None"]);
    assert!(
        run.mesh.borrow()[0]
            .commands
            .contains(&"ota start".to_owned())
    );
    assert!(run.output().contains("(Terp) -> Terp 0.3.3+f271fdf1"));
    assert!(
        run.output()
            .contains("Same public key and settings as before.")
    );
}

#[test]
fn updates_an_official_repeater_through_its_hand_over() {
    let (mut run, mut air) = updating(
        "OK - mac: AA:BB:CC:DD:EE:01",
        "v1.19.0-a292187 (Build: 03-Dec-2026)",
    );
    run.mesh.borrow_mut()[0].board = "RAK 4631".into();
    run.mesh.borrow_mut()[0]
        .settings
        .insert("bootloader.ver".into(), "0.9.2-OTAFIX2.2".into());
    run.tool("Tower", "secret", Some(FILE), &mut air, |_| {})
        .unwrap();
    assert_eq!(
        air.calls,
        [
            "ready",
            "hand over Some(\"AA:BB:CC:DD:EE:01\")",
            "install 1000 Some(\"AA:BB:CC:DD:EE:01\")"
        ]
    );
    assert!(
        run.mesh.borrow()[0]
            .commands
            .contains(&"start ota".to_owned())
    );
    assert!(!run.output().contains("Warning: the bootloader"));
}

/// The answers of a RAK4631 before and after its update from Dutch MeshCore.
fn from_dutch_meshcore(tx: &'static str) -> (Result<(), String>, Run) {
    let (mut run, mut air) = updating(
        "OK - mac: AA:BB:CC:DD:EE:01",
        "v1.19.0.1-dutchmeshcore.nl-0ecf6d4",
    );
    for (key, value) in [
        ("radio", "869.6179809,62.5,7,5"),
        ("radio.rxgain", "on"),
        ("flood.max.unscoped", "64"),
        ("dutycycle", "10.0% (auto)"),
        ("rxdelay", "0.0"),
        ("dc.gate", "off"),
        ("dc.gate.thresh", "5"),
        ("filter age", "Filter: message age limit off"),
    ] {
        run.mesh.borrow_mut()[0]
            .settings
            .insert(key.into(), value.into());
    }
    air.changes = vec![
        ("radio", "869.618,62.500,7,5"),
        ("radio.rxgain", "true"),
        ("flood.max.unscoped", "63"),
        ("dutycycle", "10"),
        ("dc.gate.thresh", "8"),
        ("filter age", "off"),
        ("tier", "0"),
        ("tx", tx),
    ];
    (
        run.tool("Tower", "secret", Some(FILE), &mut air, |_| {}),
        run,
    )
}

#[test]
fn another_firmware_writes_the_same_settings_its_own_way() {
    let (result, run) = from_dutch_meshcore("22");
    result.unwrap();
    assert!(run.output().contains("the same settings where both"));
    assert!(!run.files()[0].contains("Filter:"));
    let (result, run) = from_dutch_meshcore("14");
    assert!(result.unwrap_err().starts_with("1 settings differ"));
    assert!(run.output().contains("tx: 22 -> 14"));
}

#[test]
fn updates_a_repeater_whose_answer_to_ota_start_is_lost() {
    let (mut run, mut air) = updating("OTA: rebooting into the bootloader", "Terp 0.3.2+1b6d5c0c");
    run.mesh.borrow_mut()[0].loses_ota = true;
    run.tool("Tower", "secret", Some(FILE), &mut air, |_| {})
        .unwrap();
    assert!(run.output().contains("No answer to 'ota start'"));
    let sent = run.mesh.borrow()[0]
        .commands
        .iter()
        .filter(|c| *c == "ota start")
        .count();
    assert_eq!(sent, 1);
}

#[test]
fn the_update_stops_before_ota_start() {
    type Setup = fn(&mut Repeater, &mut Bluetooth);
    let cases: [(&str, &str, Setup); 5] = [
        (
            "terp-solar-p1-gf271fdf1-dfu-ota.zip",
            "The file is for solar-p1, and this repeater is a RAK4631.",
            |_, _| {},
        ),
        (
            "terp-heltec-v3-gf271fdf1-dfu-ota.zip",
            "is for a Heltec board",
            |_, _| {},
        ),
        ("firmware.zip", "doesn't say which board", |_, _| {}),
        (FILE, "The battery is almost empty (3500 mV)", |r, _| {
            r.battery_mv = 3500
        }),
        (FILE, "already waits for an update", |_, air| {
            air.busy = true
        }),
    ];
    for (file, words, setup) in cases {
        let (mut run, mut air) =
            updating("OTA: rebooting into the bootloader", "Terp 0.3.2+1b6d5c0c");
        setup(&mut run.mesh.borrow_mut()[0], &mut air);
        let error = run
            .tool("Tower", "secret", Some(file), &mut air, |_| {})
            .unwrap_err();
        assert!(error.contains(words), "{file}: {error}");
        assert!(
            !run.mesh.borrow()[0]
                .commands
                .contains(&"ota start".to_owned()),
            "{file}"
        );
        assert!(!air.calls.iter().any(|c| c.starts_with("install")));
    }
}

#[test]
fn a_repeater_that_comes_back_different_is_reported() {
    let (mut run, mut air) = updating("OTA: rebooting into the bootloader", "Terp 0.3.2+1b6d5c0c");
    air.changes = vec![("tx", "20")];
    assert!(
        run.tool("Tower", "secret", Some(FILE), &mut air, |_| {})
            .unwrap_err()
            .contains("1 settings differ")
    );
    assert!(run.output().contains("tx: 22 -> 20"));

    let (mut run, mut air) = updating("OTA: rebooting into the bootloader", "Terp 0.3.2+1b6d5c0c");
    air.version = "Terp 0.3.2+1b6d5c0c".into();
    assert!(
        run.tool("Tower", "secret", Some(FILE), &mut air, |_| {})
            .unwrap_err()
            .contains("not the new firmware (f271fdf1)")
    );

    let (mut run, mut air) = updating("OTA: rebooting into the bootloader", "Terp 0.3.2+1b6d5c0c");
    air.new_key = true;
    assert!(
        run.tool("Tower", "secret", Some(FILE), &mut air, |_| {})
            .unwrap_err()
            .contains("lost its identity")
    );
}

#[test]
fn names_and_answers() {
    assert_eq!(
        mac_of("OK - mac: aa:bb:cc:dd:ee:01").as_deref(),
        Some("AA:BB:CC:DD:EE:01")
    );
    assert_eq!(mac_of("OK"), None);
    assert_eq!(commit_of(FILE), Some("f271fdf1"));
    assert_eq!(
        commit_of("terp-xiao-nrf52840-v0.3.3-1-gf271fdf1-dfu-ota.zip"),
        Some("f271fdf1")
    );
    assert_eq!(commit_of("terp-xiao-nrf52840-v0.4.0-dfu-ota.zip"), None);
    assert_eq!(board_of("Terp-RAK4631-x.zip"), Some("rak4631"));
    assert!(
        fits("rak4631", "RAK 4631")
            && fits("solar-p1", "Seeed SenseCap Solar")
            && !fits("rak4631", "Heltec T096")
    );
    assert_eq!(
        Stamp::at(951_782_400).text,
        "2000-02-29 00:00",
        "a leap day"
    );
}
