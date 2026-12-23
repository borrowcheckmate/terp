//! Settings that earlier versions saved must survive an update. The files in
//! `old-settings/` were written by those versions, except that of 0.1.0, which
//! follows its source. Versions that are not here wrote the same as the one before.

use std::collections::BTreeMap;

use terp_repeater::{
    app::config::AppConfig,
    platform::{Storage, storage},
};

/// Every version up to 0.1.4 left out what had its default, with these values.
const UNSAVED: [(&str, &str); 4] = [
    ("flood.advert.interval", "0"),
    ("path.hash.mode", "2"),
    ("radio.coding_rate", "6"),
    ("radio.spreading_factor", "8"),
];

struct Disk(Vec<u8>);

impl Storage for Disk {
    fn read(&mut self, _: &str, buffer: &mut [u8]) -> Result<usize, storage::Error> {
        buffer[..self.0.len()].copy_from_slice(&self.0);
        Ok(self.0.len())
    }

    fn write_atomic(&mut self, _: &str, data: &[u8]) -> Result<(), storage::Error> {
        self.0 = data.to_vec();
        Ok(())
    }
}

fn defaults() -> AppConfig {
    AppConfig::generated_defaults([9; 32])
}

fn settings(text: &str) -> BTreeMap<&str, &str> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| cfg!(feature = "mqtt") || !key.starts_with("mqtt."))
        .collect()
}

/// Saved by a version that has them.
#[test]
fn the_read_only_role_is_kept() {
    let key = "ab".repeat(32);
    let mut config = defaults();
    config.set_read_only_password("kijker").unwrap();
    config.set_acl(&key, "read-only").unwrap();
    let old = config.export_config(false);
    assert!(old.contains("ro.password=kijker\n"));
    assert!(old.contains(&format!("ro.acl.{key}=read-only\n")));
    // An older version would refuse all settings over this.
    assert!(!old.contains(&format!("\nacl.{key}")));
    assert_kept(&old);
    assert!(!config.export_config(true).contains("kijker"));
}

/// The old settings, and for those that did not exist yet our defaults.
fn assert_kept(old: &str) {
    let ours = defaults().export_config(false);
    let mut expected = settings(&ours);
    expected.remove("identity.seed");
    expected.remove("identity.expanded");
    // Made from the identity when the old version did not save one.
    expected.remove("node.name");
    expected.extend(UNSAVED);
    assert_eq!(
        expected["ro.password"], "",
        "no default that lets someone in"
    );
    expected.extend(settings(old));

    let mut disk = Disk(old.as_bytes().to_vec());
    for start in ["first", "second"] {
        let after = AppConfig::load_or_create(&mut disk, defaults()).export_config(false);
        let mut after = settings(&after);
        if !expected.contains_key("node.name") {
            assert_eq!(after.remove("node.name"), Some("Repeater-ea4a6c"));
        }
        assert_eq!(after, expected, "after the {start} start");
    }
}

macro_rules! kept {
    ($($name:ident: $file:literal,)*) => {$(
        #[test]
        fn $name() {
            assert_kept(include_str!(concat!("old-settings/", $file, ".conf")));
        }
    )*};
}

kept! {
    v0_1_0: "v0.1.0",
    v0_1_4: "v0.1.4",
    v0_1_4_unchanged: "v0.1.4-unchanged",
    v0_1_5: "v0.1.5",
    v0_1_5_unchanged: "v0.1.5-unchanged",
    v0_3_0: "v0.3.0",
    v0_3_0_unchanged: "v0.3.0-unchanged",
    v0_3_2: "v0.3.2",
    v0_3_2_unchanged: "v0.3.2-unchanged",
}
