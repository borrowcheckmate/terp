//! Reads the files of the official MeshCore repeater, so that a repeater keeps
//! its identity and settings when it switches to this firmware.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt::Write;

use super::{cli::parse_decimal_scaled, regions::is_name_char};

pub mod littlefs1;
pub mod spiffs;

/// The contents of its files, empty when missing.
#[derive(Clone, Copy, Default)]
pub struct OfficialFiles<'a> {
    /// `_main.id`, in `/identity` except on nRF boards.
    pub identity: &'a [u8],
    /// `prefs.json`, since version 1.17.
    pub prefs: &'a [u8],
    /// `com_prefs`, which it only reads when there is no `prefs.json`.
    pub old_prefs: &'a [u8],
    /// `regions2`
    pub regions: &'a [u8],
    /// `s_contacts`
    pub contacts: &'a [u8],
}

const PUBLIC_KEY_LEN: usize = 32;
const IDENTITY_LEN: usize = PUBLIC_KEY_LEN + 64;
const REGIONS_HEADER_LEN: usize = 10;
const REGION_LEN: usize = 164;
const CONTACT_LEN: usize = 136;

/// Our settings as keys and values of the config file, and what can't be taken
/// over.
#[derive(Default)]
pub(super) struct Converted {
    pub settings: Vec<(String, String)>,
    pub lost: Vec<String>,
}

impl Converted {
    fn set(&mut self, key: &str, value: impl ToString) {
        self.settings.push((key.to_string(), value.to_string()));
    }

    fn lose(&mut self, what: &str) {
        self.lost.push(what.to_string());
    }
}

/// The public key and the private key, as hexadecimal.
pub(super) fn identity(file: &[u8]) -> Option<(&[u8], String)> {
    let (public, private) = file.get(..IDENTITY_LEN)?.split_at(PUBLIC_KEY_LEN);
    Some((public, hex(private)))
}

pub(super) fn convert(files: &OfficialFiles) -> Converted {
    let mut out = Converted::default();
    let mut prefs = Vec::new();
    if files.prefs.is_empty() {
        read_old_prefs(files.old_prefs, &mut prefs);
    } else if read_prefs(files.prefs, &mut prefs).is_none() {
        // It also uses what comes before the damage.
        out.lose("part of the settings, because prefs.json is damaged");
    }
    convert_prefs(&prefs, &mut out);
    convert_regions(files.regions, &mut out);
    convert_contacts(files.contacts, &mut out);
    out
}

type Prefs = Vec<(String, String)>;

fn convert_prefs(prefs: &Prefs, out: &mut Converted) {
    let get = |key: &str| {
        prefs
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    };
    let number = |key| get(key).and_then(|value| value.parse::<u32>().ok());
    let scaled = |key, scale| get(key).and_then(|value| parse_decimal_scaled(value, scale));
    let is_on = |key| number(key).is_some_and(|value| value != 0);

    for (theirs, ours) in [
        ("name", "node.name"),
        ("pass", "remote.password"),
        ("ro_pass", "ro.password"),
        ("owner", "owner.info"),
        ("f_adv_int", "flood.advert.interval"),
        ("radio.sf", "radio.spreading_factor"),
        ("radio.cr", "radio.coding_rate"),
        ("radio.tx", "radio.tx_power_dbm"),
        ("radio.hash_mode", "path.hash.mode"),
        ("radio.multi_ack", "multi.acks"),
    ] {
        if let Some(value) = get(theirs) {
            out.set(ours, value);
        }
    }
    if let Some(hz) = scaled("radio.freq", 1_000_000) {
        out.set("radio.frequency_hz", hz);
    }
    if let Some(hz) = scaled("radio.bw", 1_000) {
        out.set("radio.bandwidth_hz", hz);
    }
    for (theirs, ours) in [
        ("radio.rxgain", "radio.rxgain"),
        ("radio.fem_rxgain", "radio.fem.rxgain"),
    ] {
        if let Some(value) = number(theirs) {
            out.set(ours, value != 0);
        }
    }
    if let Some(disabled) = number("repeat.disable") {
        out.set("repeat", if disabled == 0 { "on" } else { "off" });
    }
    for (theirs, ours) in [
        ("repeat.f_max_uns", "flood.max.unscoped"),
        ("repeat.f_max_adv", "flood.max.advert"),
    ] {
        if let Some(hops) = number(theirs) {
            out.set(ours, hops.min(63));
        }
    }
    if let Some(mode) = number("repeat.loop")
        && let Some(mode) = ["off", "minimal", "moderate", "strict"].get(mode as usize)
    {
        out.set("loop.detect", mode);
    }

    // In units of 2 minutes. It has 1 until the owner changes a setting.
    if let Some(interval) = number("adv_int")
        && interval != 1
    {
        out.set("advert.interval", interval.saturating_mul(2));
    }

    // The pause after sending, relative to the time that took. Its default of
    // 1, which is 50%, is more than is allowed in much of Europe. Nobody chose
    // that, so our default stays.
    if let Some(pause) = scaled("radio.af", 10_000) {
        if pause == 10_000 {
            out.lose("the airtime limit of 50%, which is its default");
        } else {
            let total = u64::from(pause) + 10_000;
            let percent = (1_000_000 + total / 2) / total;
            out.set("radio.duty_cycle_percent", percent.clamp(1, 100));
        }
    }

    // We always advertise a stored location.
    if get("lat").is_some_and(|lat| lat != "0") || get("lon").is_some_and(|lon| lon != "0") {
        if get("gps.adv_loc").is_none_or(|policy| policy == "2") {
            out.set("identity.lat", get("lat").unwrap_or("0"));
            out.set("identity.lon", get("lon").unwrap_or("0"));
        } else {
            out.lose("the location, because it was not shared");
        }
    }

    if get("guest").is_some_and(|password| !password.is_empty()) {
        out.lose("the guest password");
    }
    if number("repeat.f_max").is_some_and(|hops| hops < 63) {
        out.lose("the hop limit for messages with a region");
    }
    if is_on("gps.en") {
        out.set("gps", "on");
        out.lose("the GPS period, and a GPS other than a RAK12500 on a RAK4631");
    }
    if is_on("power.pwr_sav_en") {
        out.lose("power saving");
    }
}

/// Reads its own kind of JSON, with names without quotes. Names in a group are
/// prefixed, as in `radio.freq`. `None` if it is damaged or cut off, with the
/// values up to there in `out`.
fn read_prefs(file: &[u8], out: &mut Prefs) -> Option<()> {
    let mut bytes = file.iter().copied().peekable();
    let mut group: Option<String> = None;
    if bytes.find(|byte| !byte.is_ascii_whitespace())? != b'{' {
        return None;
    }
    loop {
        while bytes
            .next_if(|b| b.is_ascii_whitespace() || *b == b',')
            .is_some()
        {}
        if bytes.next_if_eq(&b'}').is_some() {
            if group.take().is_none() {
                return Some(());
            }
            continue;
        }
        let mut key = group
            .as_ref()
            .map_or(String::new(), |name| format!("{name}."));
        while let Some(byte) = bytes.next_if(|b| b.is_ascii_alphanumeric() || *b == b'_') {
            key.push(byte as char);
        }
        bytes.next_if_eq(&b':')?;
        while bytes.next_if(u8::is_ascii_whitespace).is_some() {}
        if bytes.next_if_eq(&b'{').is_some() {
            if group.replace(key).is_some() {
                return None;
            }
            continue;
        }
        let mut value = Vec::new();
        if bytes.next_if_eq(&b'"').is_some() {
            loop {
                value.push(match bytes.next()? {
                    b'"' => break,
                    b'\\' => match bytes.next()? {
                        b'n' => b'\n',
                        b'r' => b'\r',
                        byte => byte,
                    },
                    byte => byte,
                });
            }
        } else {
            while let Some(byte) =
                bytes.next_if(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
            {
                value.push(byte);
            }
            // Otherwise a number that is cut off looks like a shorter one.
            bytes.peek()?;
        }
        out.push((key, text(&value)));
    }
}

/// Reads the binary settings from before `prefs.json`. Older versions wrote
/// fewer of them.
fn read_old_prefs(file: &[u8], out: &mut Prefs) {
    let mut add = |key: &str, value: Option<String>| {
        if let Some(value) = value {
            out.push((key.to_string(), value));
        }
    };
    let string = |at: usize, len| file.get(at..at + len).map(text);
    let byte = |at: usize| file.get(at).map(u8::to_string);
    let float = |at: usize| {
        let bytes = file.get(at..at + 4)?.try_into().ok()?;
        Some(decimal(f32::from_le_bytes(bytes).into(), 4))
    };
    let double = |at: usize| {
        let bytes = file.get(at..at + 8)?.try_into().ok()?;
        Some(decimal(f64::from_le_bytes(bytes), 6))
    };

    add("radio.af", float(0));
    add("name", string(4, 32));
    add("lat", double(40));
    add("lon", double(48));
    add("pass", string(56, 16));
    add("radio.freq", float(72));
    add("radio.tx", file.get(76).map(|&dbm| (dbm as i8).to_string()));
    add("repeat.disable", byte(77));
    add("adv_int", byte(78));
    add("guest", string(88, 16));
    add("radio.sf", byte(112));
    add("radio.cr", byte(113));
    add("radio.multi_ack", byte(115));
    add("radio.bw", float(116));
    add("radio.hash_mode", byte(121));
    add("repeat.loop", byte(122));
    add("repeat.f_max", byte(124));
    add("f_adv_int", byte(125));
    add("power.pwr_sav_en", byte(152));
    add("gps.en", byte(156));
    add("gps.adv_loc", byte(161));
    add("owner", string(170, 120));
    add("radio.rxgain", byte(290));
    add("repeat.f_max_uns", byte(291));
    add("repeat.f_max_adv", byte(292));
    add("radio.fem_rxgain", byte(293));
}

fn convert_regions(file: &[u8], out: &mut Converted) {
    let Some((header, regions)) = file.split_at_checked(REGIONS_HEADER_LEN) else {
        return;
    };
    let allowed = |flags: u8| flags & 1 == 0;
    let default = [header[3], header[4]];
    let mut default_name = None;
    out.set("region.*", allowed(header[7]));
    for region in regions.as_chunks::<REGION_LEN>().0 {
        let name = text(&region[4..35]);
        if name.is_empty() || !name.bytes().all(is_name_char) {
            out.lose("a region with a damaged name");
            continue;
        }
        out.set(&format!("region.{name}"), allowed(region[35]));
        if default != [0, 0] && region[..2] == default {
            default_name = Some(name);
        }
    }
    if let Some(name) = default_name {
        out.set("region.default", name);
    }
}

fn convert_contacts(file: &[u8], out: &mut Converted) {
    let contacts = file.as_chunks::<CONTACT_LEN>().0;
    let with_role = |role: u8| {
        contacts
            .iter()
            .filter(move |contact| contact[32] & 3 == role)
    };
    // Admins first, as there can be more than fit.
    for contact in with_role(3) {
        out.set(&format!("acl.{}", hex(&contact[..32])), "admin");
    }
    // On a repeater, read-write gives the same rights as read-only.
    for contact in with_role(1).chain(with_role(2)) {
        out.set(&format!("ro.acl.{}", hex(&contact[..32])), "read-only");
    }
    let guests = with_role(0).count();
    if guests > 0 {
        out.lose(&format!("{guests} users who are guests"));
    }
}

/// Text up to a zero, without a character that is cut off at the end.
fn text(bytes: &[u8]) -> String {
    let bytes = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    let valid = bytes.utf8_chunks().next().map_or("", |chunk| chunk.valid());
    valid.to_string()
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Rounds without the code for printing floats, which is large.
fn decimal(value: f64, decimals: u32) -> String {
    let scale = 10i64.pow(decimals);
    let half = if value < 0.0 { -0.5 } else { 0.5 };
    let scaled = (value * scale as f64 + half) as i64;
    if scaled == 0 {
        return "0".to_string();
    }
    let sign = if scaled < 0 { "-" } else { "" };
    let (whole, fraction) = (
        scaled.unsigned_abs() / scale as u64,
        scaled.unsigned_abs() % scale as u64,
    );
    format!(
        "{sign}{whole}.{fraction:0width$}",
        width = decimals as usize
    )
}

#[cfg(test)]
mod tests {
    use super::{super::config::AppConfig, *};

    use sha2::{Digest, Sha512};

    const PREFS: &[u8] = br#"{name:"A \"b\"\n",pass:"pw",adv_int:1,f_adv_int:47,lat:0,lon:0,radio:{freq:869.6180,bw:62.5000,sf:8,cr:5,tx:-9,af:1.0000},gps:{},repeat:{disable:0,f_max_uns:64,loop:7},custom:{x:"y"}}"#;

    /// The identity file of the key that is all ones as a seed.
    fn identity_file() -> Vec<u8> {
        let config = AppConfig::generated_defaults([1; 32]);
        let mut file = config.identity().public_key().to_vec();
        let mut key = Sha512::digest([1; 32]);
        key[0] &= 0xf8;
        key[31] = key[31] & 0x3f | 0x40;
        file.extend(key);
        file
    }

    fn import(files: OfficialFiles) -> (String, Vec<String>) {
        let (config, lost) = AppConfig::import_official(&files).expect("a valid identity");
        (config.export_config(false), lost)
    }

    #[test]
    fn its_defaults_do_not_raise_our_airtime() {
        let (config, lost) = import(OfficialFiles {
            identity: &identity_file(),
            prefs: PREFS,
            ..Default::default()
        });
        for line in [
            "node.name=A \"b\"",
            "radio.frequency_hz=869618000",
            "radio.tx_power_dbm=-9",
            "radio.duty_cycle_percent=10",
            "flood.max.unscoped=63",
            "advert.interval=240",
            "loop.detect=minimal",
            "identity.lat=",
        ] {
            assert!(
                config.lines().any(|found| found == line),
                "{line} not in {config}"
            );
        }
        assert_eq!(lost, ["the airtime limit of 50%, which is its default"]);
    }

    #[test]
    fn a_damaged_identity_is_refused() {
        let file = identity_file();
        for len in 0..file.len() {
            let files = OfficialFiles {
                identity: &file[..len],
                ..Default::default()
            };
            assert!(AppConfig::import_official(&files).is_none());
        }
        for index in [0, 32, 40, 63] {
            let mut file = file.clone();
            file[index] ^= 0x10;
            let files = OfficialFiles {
                identity: &file,
                ..Default::default()
            };
            assert!(AppConfig::import_official(&files).is_none(), "byte {index}");
        }
    }

    #[test]
    fn damaged_settings_keep_the_identity() {
        let identity = identity_file();
        let (expected, _) = import(OfficialFiles {
            identity: &identity,
            ..Default::default()
        });
        let key = expected
            .lines()
            .find(|line| line.starts_with("identity.expanded"));
        assert!(key.is_some());
        let noise: Vec<u8> = (0..1000u32).map(|i| ((i * i * 31) >> 3) as u8).collect();
        for len in 1..PREFS.len() {
            let (config, lost) = import(OfficialFiles {
                identity: &identity,
                prefs: &PREFS[..len],
                old_prefs: &[],
                regions: &noise[..len],
                contacts: &noise[..len * 2],
            });
            assert!(key.is_some_and(|key| config.contains(key)));
            assert!(lost.iter().any(|lost| lost.contains("prefs.json")), "{len}");
            import(OfficialFiles {
                identity: &identity,
                old_prefs: &noise[..len],
                ..Default::default()
            });
        }
    }

    #[test]
    fn more_than_fits_is_left_out() {
        let mut contacts = Vec::new();
        for id in 0..100 {
            contacts.extend([id; 32]);
            // An admin after all the others comes first.
            contacts.push(if id < 99 { 1 } else { 3 });
            contacts.resize(contacts.len() + CONTACT_LEN - 33, 0);
        }
        let (config, lost) = import(OfficialFiles {
            identity: &identity_file(),
            prefs: PREFS,
            contacts: &contacts,
            ..Default::default()
        });
        assert!(config.len() <= 4096, "{}", config.len());
        assert!(lost.iter().any(|lost| lost.starts_with("ro.acl.")));
        assert!(config.contains(&format!("acl.{}=admin", hex(&[99; 32]))));
    }
}
