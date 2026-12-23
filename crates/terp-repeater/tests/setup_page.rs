//! The firmware takes the settings the setup page makes. The texts in
//! `setup-page/` are kept equal to the page's by `tools/setup.test.mjs`.

use terp_repeater::app::{config::AppConfig, settings_block};

/// The settings as the firmware holds them after reading `text` from an image.
fn read(text: &str) -> Vec<String> {
    // Only the ESP32 firmware has MQTT, and only the page's texts for it use it.
    let text: String = text
        .split_inclusive('\n')
        .filter(|line| cfg!(feature = "mqtt") || !line.starts_with("mqtt."))
        .collect();
    let block = settings_block::filled(text.as_bytes()).unwrap();
    let mut config = AppConfig::generated_defaults([7; 32]);
    config.apply_settings_block(&block).unwrap();
    config
        .export_config(false)
        .lines()
        .map(String::from)
        .collect()
}

fn assert_has(config: &[String], lines: &[&str]) {
    for line in lines {
        assert!(
            config.iter().any(|found| found == line),
            "{line} is not in {config:#?}"
        );
    }
}

#[test]
fn the_netherlands() {
    let config = read(include_str!("setup-page/nl.conf"));
    assert_has(
        &config,
        &[
            "node.name=Dak",
            "remote.password=geheim123",
            "radio.spreading_factor=7",
            "radio.coding_rate=5",
            "region.default=nl",
            "region.*=false",
            "region.eu=true",
            "region.bx=true",
            "region.nl=true",
        ],
    );
}

#[test]
fn pasted_regions_and_odd_values() {
    let config = read(include_str!("setup-page/nl-pasted.conf"));
    assert_has(
        &config,
        &[
            "node.name=Dak #2 = Ω",
            r"remote.password=a=b #c \\n",
            r"wifi.ssid=Thuis \\ net=1 #",
            r"wifi.pass=wachtwoord #=\\",
            r"owner.info=Post\nUtrecht",
            "identity.lat=52.090000",
            "identity.lon=5.120000",
            "radio.tx_power_dbm=20",
            "advert.interval=180",
            "loop.detect=moderate",
            "room=on",
            "room.name=Buurt",
            "room.password=buur #1",
            "room.read.only=on",
            "region.default=nl-ut",
            "region.*=false",
            "region.nl-ut-utc=true",
        ],
    );
    assert!(!config.iter().any(|line| line.starts_with("region.bx=")));
}

#[test]
fn the_united_kingdom() {
    let config = read(include_str!("setup-page/uk.conf"));
    assert_has(
        &config,
        &[
            "radio.spreading_factor=8",
            "radio.coding_rate=8",
            "path.hash.mode=2",
            "flood.advert.interval=0",
            "region.*=true",
        ],
    );
    assert!(
        !config.iter().any(|line| {
            line.starts_with("region.default=nl") || line.starts_with("region.nl=")
        })
    );
}

#[test]
fn a_heltec_v4_with_more_settings() {
    let config = read(include_str!("setup-page/heltec-v4.conf"));
    assert_has(
        &config,
        &[
            "radio.tx_power_dbm=10",
            "radio.fem.rxgain=false",
            "wifi.telnet=true",
            r"owner.info=Jan\nUtrecht",
            "advert.interval=120",
            "flood.advert.interval=0",
            "lowvoltage.enabled=false",
        ],
    );
    #[cfg(feature = "mqtt")]
    assert_has(
        &config,
        &[
            "mqtt.1.host=mqtts://mqtt.example.org:8883",
            "mqtt.1.username=dak",
            "mqtt.1.password=a=b #c",
            "mqtt.1.iata=AMS",
        ],
    );
}

#[test]
fn the_other_devices() {
    let t096 = read(include_str!("setup-page/heltec-t096.conf"));
    assert_has(&t096, &["radio.tx_power_dbm=9", "lowvoltage.enabled=false"]);
    let solar = read(include_str!("setup-page/solar-p1.conf"));
    assert_has(
        &solar,
        &["radio.tx_power_dbm=22", "lowvoltage.enabled=true"],
    );
    let xiao = read(include_str!("setup-page/xiao-nrf52840.conf"));
    assert_has(&xiao, &["radio.tx_power_dbm=10", "radio.coding_rate=8"]);
}
