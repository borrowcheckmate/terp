use super::*;
use crate::console::tests::Fake;
use crate::setup::BOARDS;

fn console(answers: fn(&str) -> String) -> Console<Fake> {
    Console::new(Fake::new(answers, true), Duration::from_secs(2))
}

fn official(command: &str) -> String {
    let value = match command {
        "ver" => return "v1.19.0-a292187 (Build: 1 Dec 2026)".into(),
        "region" => return "* F\n nl F".into(),
        "get prv.key" => "0f".repeat(64),
        // The fake answers this one itself, to every command.
        "get name" => r#"Say "hi""#.into(),
        "get radio" => "869.618,62.5,7,5".into(),
        "get tx" => "22".into(),
        "get lat" | "get lon" => "0.0".into(),
        "get repeat" => "on".into(),
        "get advert.interval" => "0".into(),
        "get flood.advert.interval" => "47".into(),
        "get af" => "9.0".into(),
        "get guest.password" => "geheim".into(),
        _ => return "??".into(),
    };
    format!("> {value}")
}

fn terp(command: &str) -> String {
    match command {
        "get radio" => "> 869.618000,62.500,7,5".into(),
        "get advert.interval" => "> 60".into(),
        "get guest.password" => "Error: unknown".into(),
        "get prv.key" => format!("> {}", "0F".repeat(64)),
        _ => official(command),
    }
}

#[test]
fn a_backup_has_the_key_settings_and_lists() {
    let backup = read(&mut console(official)).unwrap();
    let json = backup.json();
    for part in [
        r#""format": "meshcore-to-mcrs""#,
        r#""version": 1,"#,
        r#""name": "Say \"hi\"""#,
        r#""region": "* F\u000a nl F""#,
        r#""guest.password": "geheim""#,
    ] {
        assert!(json.contains(part), "{part} in {json}");
    }
    assert!(!json.contains("wifi.ssid"));
}

#[test]
fn terp_another_program_or_a_bad_key_has_no_backup() {
    let refused = |answers| read(&mut console(answers)).err().unwrap();
    assert!(
        refused(|c| if c == "ver" {
            "Terp 0.3.2".into()
        } else {
            official(c)
        })
        .contains("already")
    );
    assert!(
        refused(|c| if c == "get repeat" {
            "??".into()
        } else {
            official(c)
        })
        .contains("no repeat")
    );
    assert!(
        refused(|c| if c == "get prv.key" {
            "> 0f".into()
        } else {
            official(c)
        })
        .contains("prv.key")
    );
}

#[test]
fn only_real_differences_are_named() {
    let backup = read(&mut console(official)).unwrap();
    assert!(backup.differing(&mut console(official)).unwrap().is_empty());
    assert_eq!(
        backup.differing(&mut console(terp)).unwrap(),
        [(
            "advert.interval",
            "advert.interval (was 0, now 60)".to_owned()
        )]
    );
    let mut out = Vec::new();
    assert_eq!(report(&[], &mut out), Ok(Outcome::Done));
    assert_eq!(
        report(&[("af", "af (was 1, now 2)".into())], &mut out),
        Ok(Outcome::Refused)
    );
    assert!(report(&[("public.key", String::new())], &mut out).is_err());
    assert!(
        String::from_utf8(out)
            .unwrap()
            .contains("not the same: af (was 1")
    );
}

#[test]
fn values_as_a_real_rak4631_gave_them_are_the_same() {
    assert!(same("lat", "52.0999984", "52.100000"));
    assert!(!same("lat", "52.0999984", "52.100100"));
    assert!(same("lat", "0.0", "<null>"));
    assert!(!same("lon", "5.1", "<null>"));
    assert!(same("radio.rxgain", "on", "true"));
    assert!(!same("radio.rxgain", "off", "true"));
    assert!(same("flood.max.unscoped", "64", "63"));
    assert!(!same("flood.max.unscoped", "8", "63"));
    assert!(!same("dutycycle", "50.0%", "10"));
    assert!(same("dutycycle", "10.0% (auto)", "10"));
}

#[test]
fn a_backup_never_replaces_another() {
    let folder = std::env::temp_dir().join(format!("terp-{}-backup", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let backup = read(&mut console(official)).unwrap();
    assert!(backup.save(&folder).is_err(), "there is no such folder");
    std::fs::create_dir(&folder).unwrap();
    let paths = [backup.save(&folder).unwrap(), backup.save(&folder).unwrap()];
    assert_ne!(paths[0], paths[1]);
    for path in &paths {
        assert_eq!(std::fs::read_to_string(path).unwrap(), backup.json());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_chosen_board_must_fit_what_the_repeater_says() {
    let fits = |id: &str, answer: &str| {
        check_answer(answer, BOARDS.iter().find(|b| b.id == id).unwrap()).is_ok()
    };
    assert!(fits("rak4631", "RAK 4631"));
    assert!(!fits("rak4631", "Heltec V3"));
    assert!(fits("heltec-v3", "Heltec V3") && fits("heltec-wsl3", "Heltec V3"));
    assert!(fits("heltec-v4", "Heltec V4.3 OLED"));
    assert!(!fits("heltec-v4", "Heltec V4 R8 OLED") && !fits("heltec-v4", "Heltec V3"));
}
