use super::{
    LoopDetection,
    battery::BatteryGate,
    busy::GateSettings,
    channel_filter::{ChannelFilter, MAX_AGE_MINUTES},
    delivery::DeliverySettings,
    direct_limit::DirectLimit,
    identity::{self, Identity, PrivateKey},
    official::OfficialFiles,
    regions::{RegionError, RegionMap},
    room::RoomSettings,
    settings_block,
};
use alloc::{format, string::String, vec::Vec};
use core::fmt::{self, Write};

fn clamp_advert_interval(minutes: u32) -> u32 {
    match minutes {
        1..=59 => 60,
        _ => minutes,
    }
}

pub(super) const APP_CONFIG_KEY: &str = "app.conf";
const APP_CONFIG_TEXT_VERSION: u8 = 1;
pub(super) const APP_CONFIG_MAX_LEN: usize = 4096;
const MAX_REMOTE_PASSWORD_LEN: usize = 64;
/// What the companion app can send at login: the official firmware's buffer is
/// 16 bytes with a zero at the end, so it holds at most 15.
const MAX_SENDABLE_PASSWORD_LEN: usize = 15;
const MAX_WIFI_SSID_LEN: usize = 32;
const MIN_WIFI_PASSWORD_LEN: usize = 8;
const MAX_WIFI_PASSWORD_LEN: usize = 63;
const MAX_NODE_NAME_LEN: usize = 31;
const MAX_OWNER_INFO_LEN: usize = 119;
const UNPROVISIONED_CONFIG_TEXT: &[u8] = b"# Terp app.conf\nversion=1\n";
/// What versions before the rename to Terp wrote after `erase config`.
const OLD_UNPROVISIONED_CONFIG_TEXT: &[u8] = b"# MCRS app.conf\nversion=1\n";

fn is_unprovisioned(data: &[u8]) -> bool {
    data == UNPROVISIONED_CONFIG_TEXT || data == OLD_UNPROVISIONED_CONFIG_TEXT
}
/// Versions up to 0.1.4 did not save what had its default. These are the ones
/// that had another default then. Later versions save every setting.
const UNSAVED_DEFAULTS: &str = "radio.spreading_factor=8
radio.coding_rate=6
path.hash.mode=2
flood.advert.interval=0
";
const COORDINATE_SCALE: i32 = 1_000_000;
const MIN_LATITUDE_MICRODEGREES: i32 = -90 * COORDINATE_SCALE;
const MAX_LATITUDE_MICRODEGREES: i32 = 90 * COORDINATE_SCALE;
const MIN_LONGITUDE_MICRODEGREES: i32 = -180 * COORDINATE_SCALE;
const MAX_LONGITUDE_MICRODEGREES: i32 = 180 * COORDINATE_SCALE;

#[cfg(feature = "mqtt")]
const MAX_MQTT_VALUE_LEN: usize = 255;
#[cfg(feature = "mqtt")]
pub const MQTT_SERVER_COUNT: usize = 3;

pub struct AppConfig {
    identity: Identity,
    private_key: PrivateKey,
    identity_label: &'static str,
    latitude_microdegrees: Option<i32>,
    longitude_microdegrees: Option<i32>,
    node_name: String,
    owner_info: String,
    remote_cli_password: String,
    read_only_password: String,
    guest_password: String,
    acl: super::acl::Acl,
    ntp: String,
    wifi: WifiConfig,
    console_enabled: bool,
    gps_enabled: bool,
    radio: RadioConfig,
    regions: RegionMap,
    region_capture: bool,
    repeat_enabled: bool,
    flood_max_unscoped_hops: u8,
    flood_max_advert_hops: u8,
    advert_interval_minutes: u32,
    flood_advert_interval_hours: u32,
    sensor_interval_minutes: u32,
    lowvoltage: LowVoltageConfig,
    battery_gate: BatteryGate,
    loop_detection: LoopDetection,
    multi_acks: bool,
    advert_limit_drops: bool,
    clock_mesh: bool,
    delivery: DeliverySettings,
    tx_preamble: TxPreamble,
    channel_filter: ChannelFilter,
    direct_rate: DirectLimit,
    dc_gate: GateSettings,
    room: RoomSettings,
    path_hash_mode: u8,
    tier: u8,
    duty_cycle_percent: u8,
    #[cfg(feature = "mqtt")]
    mqtt: [MqttConfig; MQTT_SERVER_COUNT],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LowVoltageConfig {
    pub enabled: bool,
    pub sleep_mv: u16,
    pub wake_mv: u16,
    pub interval_seconds: u32,
}

impl LowVoltageConfig {
    pub fn validate(self) -> Result<(), ConfigError> {
        if self.sleep_mv == 0 || self.sleep_mv >= self.wake_mv {
            return Err(ConfigError::InvalidLowVoltageVoltage);
        }
        if !(60..=3600).contains(&self.interval_seconds) {
            return Err(ConfigError::InvalidLowVoltageInterval);
        }
        Ok(())
    }
}

pub fn parse_lowvoltage_voltage(value: &str) -> Option<u16> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || fraction.len() > 1
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let whole = whole.parse::<u16>().ok()?.checked_mul(1000)?;
    let fraction = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u16>().ok()? * 100
    };
    whole.checked_add(fraction).filter(|mv| *mv > 0)
}

#[cfg(feature = "mqtt")]
pub use super::mqtt::MqttConfig;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WifiConfig {
    ssid: String,
    password: String,
    telnet: bool,
}

impl WifiConfig {
    pub fn ssid(&self) -> &str {
        &self.ssid
    }
    pub fn password(&self) -> &str {
        &self.password
    }
    pub fn telnet(&self) -> bool {
        self.telnet
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RadioConfig {
    pub receive_frequency_hz: u32,
    pub spreading_factor: SpreadingFactor,
    pub bandwidth: Bandwidth,
    pub coding_rate: CodingRate,
    pub transmit_power_dbm: i32,
    pub rx_boost: bool,
    /// Whether the radio sleeps between listens, see `radio.rxps`.
    pub rx_sleep: bool,
    pub fem_rx_gain: bool,
    pub fem_tx_gain: bool,
}

/// A LoRa spreading factor, SF5 to SF12.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpreadingFactor {
    Sf5,
    Sf6,
    Sf7,
    Sf8,
    Sf9,
    Sf10,
    Sf11,
    Sf12,
}

impl SpreadingFactor {
    pub fn from_factor(factor: u8) -> Option<Self> {
        match factor {
            5 => Some(Self::Sf5),
            6 => Some(Self::Sf6),
            7 => Some(Self::Sf7),
            8 => Some(Self::Sf8),
            9 => Some(Self::Sf9),
            10 => Some(Self::Sf10),
            11 => Some(Self::Sf11),
            12 => Some(Self::Sf12),
            _ => None,
        }
    }

    pub const fn factor(self) -> u8 {
        match self {
            Self::Sf5 => 5,
            Self::Sf6 => 6,
            Self::Sf7 => 7,
            Self::Sf8 => 8,
            Self::Sf9 => 9,
            Self::Sf10 => 10,
            Self::Sf11 => 11,
            Self::Sf12 => 12,
        }
    }
}

/// A LoRa bandwidth. [`Bandwidth::hz`] rounds the narrow ones, such as
/// 7.8125 kHz, to 10 Hz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Bandwidth {
    Khz7_8 = 7_810,
    Khz10_4 = 10_420,
    Khz15_6 = 15_630,
    Khz20_8 = 20_830,
    Khz31_25 = 31_250,
    Khz41_7 = 41_670,
    Khz62_5 = 62_500,
    Khz125 = 125_000,
    Khz250 = 250_000,
    Khz500 = 500_000,
}

impl Bandwidth {
    const ALL: [Self; 10] = [
        Self::Khz7_8,
        Self::Khz10_4,
        Self::Khz15_6,
        Self::Khz20_8,
        Self::Khz31_25,
        Self::Khz41_7,
        Self::Khz62_5,
        Self::Khz125,
        Self::Khz250,
        Self::Khz500,
    ];

    /// The bandwidth within 1% of `hz`, so that a rounded value such as
    /// 7.8 kHz finds 7.81 kHz.
    pub fn from_hz(hz: u32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|bandwidth| hz.abs_diff(bandwidth.hz()) <= bandwidth.hz() / 100)
    }

    pub const fn hz(self) -> u32 {
        self as u32
    }
}

/// A LoRa coding rate, 4/5 to 4/8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CodingRate {
    Cr4_5 = 5,
    Cr4_6 = 6,
    Cr4_7 = 7,
    Cr4_8 = 8,
}

impl CodingRate {
    const ALL: [Self; 4] = [Self::Cr4_5, Self::Cr4_6, Self::Cr4_7, Self::Cr4_8];

    pub fn from_denominator(denominator: u8) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|cr| cr.denominator() == denominator)
    }

    pub const fn denominator(self) -> u8 {
        self as u8
    }
}

impl AppConfig {
    pub fn generated_defaults(identity_seed: [u8; 32]) -> Self {
        Self::from_stored(
            StoredAppConfig::default_with_identity_seed(identity_seed),
            "generated",
        )
    }

    pub fn load_lowvoltage<S: crate::platform::Storage>(storage: &mut S) -> LowVoltageConfig {
        let defaults = StoredAppConfig::default_with_identity_seed([0; 32]);
        Self::read_boot_config(storage, &defaults)
            .map_or(defaults.lowvoltage, |stored| stored.lowvoltage)
    }

    pub fn load_console_enabled<S: crate::platform::Storage>(storage: &mut S) -> bool {
        let defaults = StoredAppConfig::default_with_identity_seed([0; 32]);
        Self::read_boot_config(storage, &defaults)
            .map_or(defaults.console_enabled, |stored| stored.console_enabled)
    }

    /// The defaults with the identity and settings of the official firmware,
    /// and what could not be taken over. `None` if the identity can't be read.
    pub fn import_official(files: &OfficialFiles) -> Option<(Self, Vec<String>)> {
        let (public_key, private_key) = super::official::identity(files.identity)?;
        let private_key = PrivateKey::from_hex(&private_key)?;
        if Identity::from_private_key(private_key).public_key()[..] != *public_key {
            return None;
        }
        let mut config = StoredAppConfig::default_with_private_key(private_key);
        let super::official::Converted { settings, mut lost } = super::official::convert(files);
        // The lists come last, and can be longer than fits.
        let mut len = None;
        for (key, value) in settings {
            let mut line = key.clone();
            line.push('=');
            write_escaped_value(&mut line, &value);
            if ["region.", "acl.", "ro.acl."]
                .iter()
                .any(|list| key.starts_with(list))
            {
                let len = len.get_or_insert_with(|| encode_config_text(&config).len());
                *len += line.len() + 1;
                if *len > APP_CONFIG_MAX_LEN {
                    lost.push(key);
                    continue;
                }
            }
            match decode_config_text(line.as_bytes(), &config) {
                Some(next) => config = next,
                None => lost.push(key),
            }
        }
        Some((Self::from_stored(config, "official firmware"), lost))
    }

    /// Puts the settings of the image's `block` on top of these, see
    /// [`settings_block`]. Changes nothing if it says what is wrong.
    pub fn apply_settings_block(&mut self, block: &[u8]) -> Result<(), &'static str> {
        if let Some(stored) = StoredAppConfig::from_app_config(self).with_settings_block(block)? {
            *self = Self::from_stored(stored, self.identity_label);
        }
        Ok(())
    }

    fn read_boot_config<S: crate::platform::Storage>(
        storage: &mut S,
        defaults: &StoredAppConfig,
    ) -> Option<StoredAppConfig> {
        let mut buffer = [0u8; APP_CONFIG_MAX_LEN];
        let saved = storage
            .read(APP_CONFIG_KEY, &mut buffer)
            .ok()
            .and_then(|len| buffer.get(..len));
        match saved {
            Some(data) if !is_unprovisioned(data) => decode_config_text(data, defaults),
            _ => defaults
                .with_settings_block(&storage.settings_block())
                .ok()
                .flatten(),
        }
    }

    pub fn load_or_create<S>(storage: &mut S, defaults: Self) -> Self
    where
        S: crate::platform::Storage,
    {
        let default_identity_label = defaults.identity_label;
        let default_stored = StoredAppConfig::from_app_config(&defaults);

        let block = storage.settings_block();
        // Said at every start, whether or not there are saved settings.
        if let Err(reason) = default_stored.with_settings_block(&block) {
            settings_block::report(reason);
        }

        let (stored, identity_label) = match load_config_file(storage, &default_stored, &block) {
            Some((stored, needs_rewrite)) => {
                if needs_rewrite {
                    let _ = write_config_file(storage, &stored);
                }
                (stored, "storage")
            }
            None => {
                let usual = default_stored
                    .apply_profile_text(super::NEW_REPEATER_CONFIG)
                    .unwrap_or_else(|| default_stored.clone());
                let base = if settings_block::brings_regions(&block) {
                    &default_stored
                } else {
                    &usual
                };
                let filled = base.with_settings_block(&block).ok().flatten();
                let new = filled.unwrap_or(usual);
                let _ = write_config_file(storage, &new);
                (new, default_identity_label)
            }
        };

        Self::from_stored(stored, identity_label)
    }

    fn from_stored(stored: StoredAppConfig, identity_label: &'static str) -> Self {
        Self {
            identity: Identity::from_private_key(stored.private_key),
            private_key: stored.private_key,
            identity_label,
            latitude_microdegrees: stored.latitude_microdegrees,
            longitude_microdegrees: stored.longitude_microdegrees,
            node_name: stored.node_name,
            owner_info: stored.owner_info,
            remote_cli_password: stored.remote_cli_password,
            read_only_password: stored.read_only_password,
            guest_password: stored.guest_password,
            acl: stored.acl,
            ntp: stored.ntp,
            wifi: stored.wifi,
            console_enabled: stored.console_enabled,
            gps_enabled: stored.gps_enabled,
            radio: stored.radio,
            regions: stored.regions,
            region_capture: stored.region_capture,
            repeat_enabled: stored.repeat_enabled,
            flood_max_unscoped_hops: stored.flood_max_unscoped_hops,
            flood_max_advert_hops: stored.flood_max_advert_hops,
            advert_interval_minutes: stored.advert_interval_minutes,
            flood_advert_interval_hours: stored.flood_advert_interval_hours,
            sensor_interval_minutes: stored.sensor_interval_minutes,
            lowvoltage: stored.lowvoltage,
            battery_gate: stored.battery_gate,
            loop_detection: stored.loop_detection,
            multi_acks: stored.multi_acks,
            advert_limit_drops: stored.advert_limit_drops,
            clock_mesh: stored.clock_mesh,
            delivery: stored.delivery,
            tx_preamble: stored.tx_preamble,
            channel_filter: stored.channel_filter,
            direct_rate: stored.direct_rate,
            dc_gate: stored.dc_gate,
            room: stored.room,
            path_hash_mode: stored.path_hash_mode,
            tier: stored.tier,
            duty_cycle_percent: stored.duty_cycle_percent,
            #[cfg(feature = "mqtt")]
            mqtt: stored.mqtt,
        }
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn identity_label(&self) -> &'static str {
        self.identity_label
    }

    pub fn private_key(&self) -> &PrivateKey {
        &self.private_key
    }

    pub fn latitude_microdegrees(&self) -> Option<i32> {
        self.latitude_microdegrees
    }

    pub fn longitude_microdegrees(&self) -> Option<i32> {
        self.longitude_microdegrees
    }

    pub fn location(&self) -> Option<(i32, i32)> {
        Some((self.latitude_microdegrees?, self.longitude_microdegrees?))
    }

    pub fn node_name(&self) -> &str {
        &self.node_name
    }

    pub fn owner_info(&self) -> &str {
        &self.owner_info
    }

    pub fn set_owner_info(&mut self, value: &str) {
        self.owner_info = fit_owner_info(value);
    }

    pub fn remote_cli_password(&self) -> &str {
        &self.remote_cli_password
    }

    /// Empty when nobody can log in with it.
    pub fn read_only_password(&self) -> &str {
        &self.read_only_password
    }

    /// Empty when guests need none.
    pub fn guest_password(&self) -> &str {
        &self.guest_password
    }

    pub fn ntp(&self) -> &str {
        &self.ntp
    }

    pub fn set_ntp(&mut self, value: &str) -> Result<(), ConfigError> {
        validate_ntp_host(value)?;
        self.ntp = value.into();
        Ok(())
    }

    pub fn wifi(&self) -> &WifiConfig {
        &self.wifi
    }

    pub fn set_wifi_ssid(&mut self, value: &str) -> Result<(), ConfigError> {
        if value.len() > MAX_WIFI_SSID_LEN {
            return Err(ConfigError::InvalidWifiConfig);
        }
        self.wifi.ssid = value.into();
        Ok(())
    }

    pub fn set_wifi_password(&mut self, value: &str) -> Result<(), ConfigError> {
        if !(value.is_empty()
            || (MIN_WIFI_PASSWORD_LEN..=MAX_WIFI_PASSWORD_LEN).contains(&value.len()))
        {
            return Err(ConfigError::InvalidWifiConfig);
        }
        self.wifi.password = value.into();
        Ok(())
    }

    pub fn set_wifi_telnet(&mut self, enabled: bool) {
        self.wifi.telnet = enabled;
    }

    pub fn console_enabled(&self) -> bool {
        self.console_enabled
    }

    pub fn set_console_enabled(&mut self, enabled: bool) {
        self.console_enabled = enabled;
    }

    /// Whether the GPS receiver runs; off unless the owner turns it on.
    pub fn gps_enabled(&self) -> bool {
        self.gps_enabled
    }

    pub fn set_gps_enabled(&mut self, enabled: bool) {
        self.gps_enabled = enabled;
    }

    #[cfg(feature = "mqtt")]
    pub fn mqtt(&self, index: usize) -> Option<&MqttConfig> {
        self.mqtt.get(index)
    }

    #[cfg(feature = "mqtt")]
    pub fn set_mqtt_value(
        &mut self,
        index: usize,
        key: &str,
        value: &str,
    ) -> Result<(), ConfigError> {
        if value.len() > MAX_MQTT_VALUE_LEN {
            return Err(ConfigError::InvalidMqttConfig);
        }
        let mqtt = self
            .mqtt
            .get_mut(index)
            .ok_or(ConfigError::InvalidMqttConfig)?;
        match key {
            "host" => {
                if !value.is_empty()
                    && super::mqtt::transport::Endpoint::parse(value, mqtt.port).is_err()
                {
                    return Err(ConfigError::InvalidMqttConfig);
                }
                mqtt.host = value.into();
            }
            "port" => mqtt.port = value.parse().map_err(|_| ConfigError::InvalidMqttConfig)?,
            "username" => mqtt.username = value.into(),
            "password" => mqtt.password = value.into(),
            "auth" => {
                mqtt.auth =
                    super::mqtt::AuthMode::parse(value).ok_or(ConfigError::InvalidMqttConfig)?
            }
            "auth.audience" | "audience" => mqtt.auth_audience = value.into(),
            "topic.root" => mqtt.topic_root = value.into(),
            "iata" => mqtt.iata = value.into(),
            _ => return Err(ConfigError::InvalidMqttConfig),
        }
        Ok(())
    }

    pub fn acl(&self) -> &super::acl::Acl {
        &self.acl
    }

    pub fn set_acl(&mut self, key: &str, role: &str) -> Result<(), ConfigError> {
        let previous = self.acl.clone();
        self.acl
            .set(key, role)
            .map_err(|_| ConfigError::InvalidAcl)?;
        if encode_config_text(&StoredAppConfig::from_app_config(self)).len() > APP_CONFIG_MAX_LEN {
            self.acl = previous;
            return Err(ConfigError::InvalidAcl);
        }
        Ok(())
    }

    pub fn reapply_profile(&mut self) -> Result<(), ConfigError> {
        if !cfg!(terp_profile) {
            return Err(ConfigError::NoProfile);
        }
        let current = StoredAppConfig::from_app_config(self);
        let updated = current
            .apply_profile_text(super::PROFILE_CONFIG)
            .ok_or(ConfigError::CannotReapplyProfile)?;
        if encode_config_text(&updated).len() > APP_CONFIG_MAX_LEN {
            return Err(ConfigError::CannotReapplyProfile);
        }
        *self = Self::from_stored(updated, self.identity_label);
        Ok(())
    }

    pub fn unset(&mut self, setting: &str) -> Result<(), ConfigError> {
        if let Some(key) = setting.strip_prefix("acl ") {
            return self.set_acl(key.trim(), "unset");
        }
        let defaults = Self::from_stored(
            StoredAppConfig::default_with_private_key(self.private_key),
            "generated",
        );
        #[cfg(feature = "mqtt")]
        if let Some(setting) = setting.strip_prefix("mqtt.") {
            let (number, field) = setting
                .split_once('.')
                .map_or((setting, None), |(number, field)| (number, Some(field)));
            let index = number
                .parse::<usize>()
                .ok()
                .and_then(|number| number.checked_sub(1))
                .filter(|index| *index < MQTT_SERVER_COUNT)
                .ok_or(ConfigError::UnknownSetting)?;
            let mqtt = &mut self.mqtt[index];
            let default = &defaults.mqtt[index];
            match field {
                None => *mqtt = default.clone(),
                Some("host") => mqtt.host = default.host.clone(),
                Some("port") => mqtt.port = default.port,
                Some("username") => mqtt.username = default.username.clone(),
                Some("password") => mqtt.password = default.password.clone(),
                Some("auth") => mqtt.auth = default.auth,
                Some("auth.audience" | "audience") => {
                    mqtt.auth_audience = default.auth_audience.clone()
                }
                Some("topic.root") => mqtt.topic_root = default.topic_root.clone(),
                Some("iata") => mqtt.iata = default.iata.clone(),
                Some(_) => return Err(ConfigError::UnknownSetting),
            }
            return Ok(());
        }
        match setting {
            "name" => self.node_name = defaults.node_name,
            "owner.info" => self.owner_info = defaults.owner_info,
            "password" => self.remote_cli_password = defaults.remote_cli_password,
            "ro.password" => self.read_only_password = defaults.read_only_password,
            "guest.password" => self.guest_password = defaults.guest_password,
            "lat" => self.latitude_microdegrees = defaults.latitude_microdegrees,
            "lon" => self.longitude_microdegrees = defaults.longitude_microdegrees,
            "ntp" => self.ntp = defaults.ntp,
            "acl" => self.acl = defaults.acl,
            "region.default" => {
                let name = defaults.regions.default_region().map(|region| region.name);
                self.set_default_region(name.as_deref())?;
            }
            "region.capture" => self.region_capture = defaults.region_capture,
            "wifi.ssid" => self.wifi.ssid = defaults.wifi.ssid,
            "wifi.pass" => self.wifi.password = defaults.wifi.password,
            "wifi.telnet" => self.wifi.telnet = defaults.wifi.telnet,
            "usb.console" => self.console_enabled = defaults.console_enabled,
            "gps" => self.gps_enabled = defaults.gps_enabled,
            "radio" => self.radio = defaults.radio,
            "radio.rxgain" => self.radio.rx_boost = defaults.radio.rx_boost,
            "radio.rxps" => self.radio.rx_sleep = defaults.radio.rx_sleep,
            "radio.fem.rxgain" => self.radio.fem_rx_gain = defaults.radio.fem_rx_gain,
            "radio.fem.txgain" => self.radio.fem_tx_gain = defaults.radio.fem_tx_gain,
            "freq" => self.radio.receive_frequency_hz = defaults.radio.receive_frequency_hz,
            "tx" => self.radio.transmit_power_dbm = defaults.radio.transmit_power_dbm,
            "dutycycle" => self.duty_cycle_percent = defaults.duty_cycle_percent,
            "flood.max.unscoped" => self.flood_max_unscoped_hops = defaults.flood_max_unscoped_hops,
            "flood.max.advert" => self.flood_max_advert_hops = defaults.flood_max_advert_hops,
            "repeat" => self.repeat_enabled = defaults.repeat_enabled,
            "bat.gate" => self.battery_gate.on = defaults.battery_gate.on,
            "bat.gate.cut" | "bat.gate.resume" => {
                let mut next = self.battery_gate;
                match setting {
                    "bat.gate.cut" => next.cut_mv = defaults.battery_gate.cut_mv,
                    _ => next.resume_mv = defaults.battery_gate.resume_mv,
                }
                self.set_battery_gate(next)?;
            }
            "lowvoltage.enabled" => self.lowvoltage.enabled = defaults.lowvoltage.enabled,
            "lowvoltage.sleep" | "lowvoltage.wake" | "lowvoltage.interval" => {
                let mut next = self.lowvoltage;
                match setting {
                    "lowvoltage.sleep" => next.sleep_mv = defaults.lowvoltage.sleep_mv,
                    "lowvoltage.wake" => next.wake_mv = defaults.lowvoltage.wake_mv,
                    _ => next.interval_seconds = defaults.lowvoltage.interval_seconds,
                }
                next.validate()?;
                self.lowvoltage = next;
            }
            "sensor.interval" => self.sensor_interval_minutes = defaults.sensor_interval_minutes,
            "advert.interval" => self.advert_interval_minutes = defaults.advert_interval_minutes,
            "flood.advert.interval" => {
                self.flood_advert_interval_hours = defaults.flood_advert_interval_hours
            }
            "loop.detect" => self.loop_detection = defaults.loop_detection,
            "multi.acks" => self.multi_acks = defaults.multi_acks,
            "advert.limit" => self.advert_limit_drops = defaults.advert_limit_drops,
            "clock.mesh" => self.clock_mesh = defaults.clock_mesh,
            "direct.resend" => self.delivery.resend = defaults.delivery.resend,
            "flood.resend" => self.delivery.resend_floods = defaults.delivery.resend_floods,
            "flood.skip" => self.delivery.skip = defaults.delivery.skip,
            "radio.preamble" => self.tx_preamble = defaults.tx_preamble,
            "filter.malformed" => self.channel_filter.malformed = defaults.channel_filter.malformed,
            "filter.age" => self.channel_filter.age_minutes = defaults.channel_filter.age_minutes,
            "filter.watch" => {
                let list = defaults.channel_filter.watch_list();
                // Valid, as it was stored.
                let _ = self.channel_filter.set_watch_list(&list);
            }
            "filter.block" => {
                let list = defaults.channel_filter.block_list();
                let _ = self.channel_filter.set_block_list(&list);
            }
            "filter.rate" => self.direct_rate = defaults.direct_rate,
            "dc.gate" => self.dc_gate.on = defaults.dc_gate.on,
            "dc.gate.thresh" => self.dc_gate.threshold = defaults.dc_gate.threshold,
            "dc.gate.hyst" => self.dc_gate.hysteresis = defaults.dc_gate.hysteresis,
            "room" | "room.name" | "room.password" | "room.read.only" => {
                let default = defaults.room.get(setting).unwrap_or_default();
                // Valid, as it was stored.
                let _ = self.room.set(setting, default);
            }
            "path.hash.mode" => self.path_hash_mode = defaults.path_hash_mode,
            "tier" => self.tier = defaults.tier,
            _ => return Err(ConfigError::UnknownSetting),
        }
        Ok(())
    }

    pub fn radio(&self) -> RadioConfig {
        self.radio
    }

    pub fn set_rx_sleep(&mut self, on: bool) {
        self.radio.rx_sleep = on;
    }

    pub fn set_rx_boost(&mut self, enabled: bool) {
        self.radio.rx_boost = enabled;
    }

    pub fn regions(&self) -> &RegionMap {
        &self.regions
    }

    pub fn repeat_enabled(&self) -> bool {
        self.repeat_enabled
    }

    pub fn set_repeat_enabled(&mut self, enabled: bool) {
        self.repeat_enabled = enabled;
    }

    pub fn region_capture(&self) -> bool {
        self.region_capture
    }

    pub fn flood_max_unscoped_hops(&self) -> u8 {
        self.flood_max_unscoped_hops
    }

    pub fn flood_max_advert_hops(&self) -> u8 {
        self.flood_max_advert_hops
    }

    pub fn advert_interval_minutes(&self) -> u32 {
        self.advert_interval_minutes
    }

    pub fn set_advert_interval_minutes(&mut self, minutes: u32) {
        self.advert_interval_minutes = clamp_advert_interval(minutes);
    }

    pub fn flood_advert_interval_hours(&self) -> u32 {
        self.flood_advert_interval_hours
    }

    pub fn set_flood_advert_interval_hours(&mut self, hours: u32) {
        self.flood_advert_interval_hours = hours;
    }

    pub fn lowvoltage(&self) -> LowVoltageConfig {
        self.lowvoltage
    }

    pub fn battery_gate(&self) -> BatteryGate {
        self.battery_gate
    }

    pub fn set_battery_gate(&mut self, gate: BatteryGate) -> Result<(), ConfigError> {
        if !gate.is_valid() {
            return Err(ConfigError::InvalidBatteryGate);
        }
        self.battery_gate = gate;
        Ok(())
    }

    pub fn set_lowvoltage_value(&mut self, key: &str, value: &str) -> Result<(), ConfigError> {
        let mut next = self.lowvoltage;
        match key {
            "lowvoltage.enabled" => {
                next.enabled = value
                    .parse()
                    .map_err(|_| ConfigError::InvalidLowVoltageEnabled)?
            }
            "lowvoltage.sleep" => {
                next.sleep_mv =
                    parse_lowvoltage_voltage(value).ok_or(ConfigError::InvalidLowVoltageVoltage)?
            }
            "lowvoltage.wake" => {
                next.wake_mv =
                    parse_lowvoltage_voltage(value).ok_or(ConfigError::InvalidLowVoltageVoltage)?
            }
            "lowvoltage.interval" => {
                next.interval_seconds = value
                    .parse()
                    .map_err(|_| ConfigError::InvalidLowVoltageInterval)?
            }
            _ => return Err(ConfigError::UnknownSetting),
        }
        next.validate()?;
        self.lowvoltage = next;
        Ok(())
    }

    pub fn sensor_interval_minutes(&self) -> u32 {
        self.sensor_interval_minutes
    }

    pub fn set_sensor_interval_minutes(&mut self, minutes: u32) {
        self.sensor_interval_minutes = minutes;
    }

    pub fn path_hash_mode(&self) -> u8 {
        self.path_hash_mode
    }

    pub fn tier(&self) -> u8 {
        self.tier
    }

    pub fn set_tier(&mut self, tier: u8) -> Result<(), ConfigError> {
        if tier > 10 {
            return Err(ConfigError::InvalidTier);
        }
        self.tier = tier;
        Ok(())
    }

    pub fn multi_acks(&self) -> bool {
        self.multi_acks
    }

    pub fn set_multi_acks(&mut self, enabled: bool) {
        self.multi_acks = enabled;
    }

    /// Whether the advert limit drops what it refuses, or only counts it.
    /// Whether the clock may take its time from the mesh.
    pub fn clock_mesh(&self) -> bool {
        self.clock_mesh
    }

    pub fn set_clock_mesh(&mut self, on: bool) {
        self.clock_mesh = on;
    }

    pub fn advert_limit_drops(&self) -> bool {
        self.advert_limit_drops
    }

    pub fn set_advert_limit_drops(&mut self, drops: bool) {
        self.advert_limit_drops = drops;
    }

    /// `radio.preamble`: how long a preamble this repeater sends.
    pub fn tx_preamble(&self) -> TxPreamble {
        self.tx_preamble
    }

    pub fn set_tx_preamble(&mut self, mode: TxPreamble) {
        self.tx_preamble = mode;
    }

    /// The check of group texts on channels whose key is public.
    pub fn channel_filter(&self) -> &ChannelFilter {
        &self.channel_filter
    }

    pub fn channel_filter_mut(&mut self) -> &mut ChannelFilter {
        &mut self.channel_filter
    }

    /// How many flooded direct messages are passed on.
    pub fn direct_rate(&self) -> DirectLimit {
        self.direct_rate
    }

    pub fn set_direct_rate(&mut self, rate: DirectLimit) {
        self.direct_rate = rate;
    }

    /// The companions that direct messages are kept for.
    /// The room server on this board.
    pub fn room(&self) -> &RoomSettings {
        &self.room
    }

    pub fn room_mut(&mut self) -> &mut RoomSettings {
        &mut self.room
    }

    /// `direct.resend`, `flood.resend` and `flood.skip`.
    pub fn delivery(&self) -> DeliverySettings {
        self.delivery
    }

    pub fn delivery_mut(&mut self) -> &mut DeliverySettings {
        &mut self.delivery
    }

    /// `dc.gate`, and when the repeater counts as busy.
    pub fn dc_gate(&self) -> GateSettings {
        self.dc_gate
    }

    pub fn dc_gate_mut(&mut self) -> &mut GateSettings {
        &mut self.dc_gate
    }

    pub fn loop_detection(&self) -> LoopDetection {
        self.loop_detection
    }

    pub fn set_loop_detection(&mut self, mode: LoopDetection) {
        self.loop_detection = mode;
    }

    pub fn duty_cycle_percent(&self) -> u8 {
        self.duty_cycle_percent
    }

    pub fn set_node_name(&mut self, node_name: &str) -> Result<(), ConfigError> {
        self.node_name = fit_node_name(node_name)?;
        Ok(())
    }

    pub fn set_remote_cli_password(&mut self, password: &str) -> Result<(), ConfigError> {
        if password.len() > MAX_SENDABLE_PASSWORD_LEN {
            return Err(ConfigError::InvalidPassword);
        }
        let password = fit_password(password);
        if password == self.read_only_password || password == self.guest_password {
            return Err(ConfigError::SamePassword);
        }
        self.remote_cli_password = password;
        Ok(())
    }

    /// An empty one ends logins with it.
    pub fn set_read_only_password(&mut self, password: &str) -> Result<(), ConfigError> {
        if password.len() > MAX_SENDABLE_PASSWORD_LEN {
            return Err(ConfigError::InvalidPassword);
        }
        if password == self.remote_cli_password
            || (!password.is_empty() && password == self.guest_password)
        {
            return Err(ConfigError::SamePassword);
        }
        self.read_only_password = password.into();
        Ok(())
    }

    /// An empty one lets guests in without.
    pub fn set_guest_password(&mut self, password: &str) -> Result<(), ConfigError> {
        if password.len() > MAX_SENDABLE_PASSWORD_LEN {
            return Err(ConfigError::InvalidPassword);
        }
        if password == self.remote_cli_password
            || (!password.is_empty() && password == self.read_only_password)
        {
            return Err(ConfigError::SamePassword);
        }
        self.guest_password = password.into();
        Ok(())
    }

    pub fn set_private_key(&mut self, private_key: PrivateKey) {
        self.private_key = private_key;
    }

    pub fn set_latitude_microdegrees(
        &mut self,
        latitude_microdegrees: Option<i32>,
    ) -> Result<(), ConfigError> {
        if let Some(latitude) = latitude_microdegrees {
            validate_latitude(latitude)?;
        }
        self.latitude_microdegrees = latitude_microdegrees;
        Ok(())
    }

    pub fn set_longitude_microdegrees(
        &mut self,
        longitude_microdegrees: Option<i32>,
    ) -> Result<(), ConfigError> {
        if let Some(longitude) = longitude_microdegrees {
            validate_longitude(longitude)?;
        }
        self.longitude_microdegrees = longitude_microdegrees;
        Ok(())
    }

    pub fn set_radio(&mut self, radio: RadioConfig) -> Result<(), ConfigError> {
        radio.validate()?;
        self.radio = radio;
        Ok(())
    }

    pub fn set_transmit_power_dbm(&mut self, transmit_power_dbm: i32) -> Result<(), ConfigError> {
        self.set_radio(RadioConfig {
            transmit_power_dbm,
            ..self.radio
        })
    }

    pub fn set_duty_cycle_percent(&mut self, percent: u8) -> Result<(), ConfigError> {
        if !(1..=100).contains(&percent) {
            return Err(ConfigError::InvalidDutyCycle);
        }
        self.duty_cycle_percent = percent;
        Ok(())
    }

    pub fn put_region(&mut self, name: &str) -> Result<(), ConfigError> {
        Ok(self.regions.put_region(name)?)
    }

    pub fn remove_region(&mut self, name: &str) -> Result<(), ConfigError> {
        let defaults = StoredAppConfig::default_with_private_key(self.private_key);
        if let Some(region) = defaults.regions.find_by_name_prefix(name)
            && !region.is_wildcard()
            && region.display_name() == name.strip_prefix('#').unwrap_or(name)
        {
            return Err(ConfigError::InheritedRegion);
        }
        Ok(self.regions.remove_region(name)?)
    }

    pub fn set_region_flood_allowed(
        &mut self,
        name: &str,
        allowed: bool,
    ) -> Result<(), ConfigError> {
        Ok(self.regions.set_flood_allowed(name, allowed)?)
    }

    pub fn set_default_region(&mut self, name: Option<&str>) -> Result<(), ConfigError> {
        if let Some(name) = name
            && name != "*"
            && self.regions.find_by_name_prefix(name).is_none()
        {
            self.regions.put_region(name)?;
        }
        Ok(self.regions.set_default(name)?)
    }

    pub fn set_region_capture(&mut self, enabled: bool) -> Result<(), ConfigError> {
        self.region_capture = enabled;
        Ok(())
    }

    pub fn set_flood_max_unscoped_hops(&mut self, hops: u8) -> Result<(), ConfigError> {
        validate_flood_max_hops(hops)?;
        self.flood_max_unscoped_hops = hops;
        Ok(())
    }

    pub fn set_flood_max_advert_hops(&mut self, hops: u8) -> Result<(), ConfigError> {
        validate_flood_max_hops(hops)?;
        self.flood_max_advert_hops = hops;
        Ok(())
    }

    pub fn set_path_hash_mode(&mut self, mode: u8) -> Result<(), ConfigError> {
        validate_path_hash_mode(mode)?;
        self.path_hash_mode = mode;
        Ok(())
    }

    pub fn export_config(&self, redact_secrets: bool) -> String {
        String::from_utf8(encode_full_config_text_redacted(
            &StoredAppConfig::from_app_config(self),
            redact_secrets,
        ))
        .expect("UTF-8 config")
    }

    pub fn export_config_delta(&self) -> String {
        let config = StoredAppConfig::from_app_config(self);
        let defaults = StoredAppConfig::default_with_private_key(self.private_key);
        String::from_utf8(encode_config_delta(&config, &defaults)).expect("UTF-8 config")
    }

    pub fn save<S>(&self, storage: &mut S) -> Result<(), crate::platform::storage::Error>
    where
        S: crate::platform::Storage,
    {
        write_config_file(storage, &StoredAppConfig::from_app_config(self))
    }

    pub fn save_unprovisioned<S>(storage: &mut S) -> Result<(), crate::platform::storage::Error>
    where
        S: crate::platform::Storage,
    {
        storage.write_atomic(APP_CONFIG_KEY, UNPROVISIONED_CONFIG_TEXT)
    }

    pub fn write_effective_config(&self, out: &mut String) {
        out.push_str(&self.export_config(true));
    }
}

/// Formats `value / scale` with a fixed number of decimal digits, e.g.
/// `format_scaled(869_618_000, 1_000_000, 3)` -> `"869.618"`.
pub(crate) fn format_scaled(value: u32, scale: u32, decimals: usize) -> String {
    let whole = value / scale;
    let mut fraction = value % scale;
    let mut divisor = scale / 10;
    let mut output = format!("{}.", whole);

    for _ in 0..decimals {
        let digit = fraction.checked_div(divisor).unwrap_or(0);
        output.push((b'0' + digit as u8) as char);
        if divisor != 0 {
            fraction %= divisor;
            divisor /= 10;
        }
    }

    output
}

/// Preamble symbols of `radio.preamble short`: what the official firmware sent
/// at every spreading factor until MeshCore #1954, and above the chip's default of 12.
pub const SHORT_PREAMBLE: u16 = 16;

/// `radio.preamble`: how long a preamble this repeater sends. Experimental:
/// never run on a board, and official nodes might miss shorter preambles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TxPreamble {
    /// As the official firmware: [`RadioConfig::preamble_length`].
    #[default]
    Official,
    /// [`SHORT_PREAMBLE`] symbols.
    Short,
    /// Short while the repeater is busy, as `dc.gate.thresh` decides.
    Busy,
}

impl TxPreamble {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "official" => Some(Self::Official),
            "short" => Some(Self::Short),
            "busy" => Some(Self::Busy),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Official => "official",
            Self::Short => "short",
            Self::Busy => "busy",
        }
    }
}

impl RadioConfig {
    /// Preamble symbols before every packet, as many as the official firmware
    /// uses. Radios send and expect this many, and the airtime includes them.
    pub fn preamble_length(self) -> u16 {
        if self.spreading_factor.factor() <= 8 {
            32
        } else {
            16
        }
    }

    /// Canonical `MHz,kHz,SF,CR`, as used by the CLI `radio` reply and the
    /// `radio` field of an MQTT status message.
    ///
    /// CoreScope canonicalises exactly this shape (`dbschema.CanonicalRadio`);
    /// any other spelling is stored verbatim and cannot key its per-setting
    /// radio history.
    pub fn radio_string(&self) -> String {
        format!(
            "{},{},{},{}",
            format_scaled(self.receive_frequency_hz, 1_000_000, 3),
            format_scaled(self.bandwidth.hz(), 1_000, 3),
            self.spreading_factor.factor(),
            self.coding_rate.denominator()
        )
    }

    pub fn packet_airtime_ms(self, payload_len: usize) -> u32 {
        self.airtime_with_preamble_ms(payload_len, self.preamble_length())
    }

    /// The airtime of a packet sent with `preamble` symbols.
    pub fn airtime_with_preamble_ms(self, payload_len: usize, preamble: u16) -> u32 {
        let symbol_time_us = self.symbol_time_us();
        let low_data_rate_optimize = symbol_time_us >= 16_000;
        let payload_symbols = payload_symbol_count(
            payload_len,
            self.spreading_factor,
            self.coding_rate,
            low_data_rate_optimize,
        );
        let preamble_symbols_quarters = u64::from(preamble) * 4 + 17;
        let preamble_us = div_ceil_u64(symbol_time_us * preamble_symbols_quarters, 4);
        let payload_us = payload_symbols as u64 * symbol_time_us;

        div_ceil_u64(preamble_us.saturating_add(payload_us), 1_000).min(u32::MAX as u64) as u32
    }

    pub fn symbol_time_ms(self) -> u32 {
        div_ceil_u64(self.symbol_time_us(), 1_000).min(u32::MAX as u64) as u32
    }

    fn symbol_time_us(self) -> u64 {
        let chips_per_symbol = 1u64 << self.spreading_factor.factor();
        div_ceil_u64(chips_per_symbol * 1_000_000, self.bandwidth.hz() as u64)
    }

    pub fn validate(self) -> Result<(), ConfigError> {
        if !(150_000_000..=2_500_000_000).contains(&self.receive_frequency_hz) {
            return Err(ConfigError::InvalidFrequency);
        }
        if !(-9..=22).contains(&self.transmit_power_dbm) {
            return Err(ConfigError::InvalidTransmitPower);
        }
        Ok(())
    }
}

fn payload_symbol_count(
    payload_len: usize,
    spreading_factor: SpreadingFactor,
    coding_rate: CodingRate,
    low_data_rate_optimize: bool,
) -> u32 {
    let sf = spreading_factor.factor() as i32;
    let crc_on = 1;
    let implicit_header = 0;
    let de = i32::from(low_data_rate_optimize);
    let numerator = 8 * payload_len as i32 - 4 * sf + 28 + 16 * crc_on - 20 * implicit_header;
    let denominator = 4 * (sf - 2 * de);
    let coded_symbols = if numerator <= 0 {
        0
    } else {
        ((numerator + denominator - 1) / denominator) as u32 * coding_rate.denominator() as u32
    };

    8 + coded_symbols
}

fn div_ceil_u64(numerator: u64, denominator: u64) -> u64 {
    numerator / denominator + u64::from(!numerator.is_multiple_of(denominator))
}

fn generated_node_name(private_key: PrivateKey) -> String {
    let identity = Identity::from_private_key(private_key);
    let mut node_name = String::from("Repeater-");
    for byte in &identity.public_key()[..3] {
        push_hex_byte(&mut node_name, *byte);
    }
    node_name
}

#[derive(Clone)]
struct StoredAppConfig {
    tier: u8,
    private_key: PrivateKey,
    latitude_microdegrees: Option<i32>,
    longitude_microdegrees: Option<i32>,
    node_name: String,
    owner_info: String,
    remote_cli_password: String,
    read_only_password: String,
    guest_password: String,
    acl: super::acl::Acl,
    ntp: String,
    wifi: WifiConfig,
    console_enabled: bool,
    gps_enabled: bool,
    radio: RadioConfig,
    regions: RegionMap,
    region_capture: bool,
    repeat_enabled: bool,
    flood_max_unscoped_hops: u8,
    flood_max_advert_hops: u8,
    advert_interval_minutes: u32,
    flood_advert_interval_hours: u32,
    sensor_interval_minutes: u32,
    lowvoltage: LowVoltageConfig,
    battery_gate: BatteryGate,
    loop_detection: LoopDetection,
    multi_acks: bool,
    advert_limit_drops: bool,
    clock_mesh: bool,
    delivery: DeliverySettings,
    tx_preamble: TxPreamble,
    channel_filter: ChannelFilter,
    direct_rate: DirectLimit,
    dc_gate: GateSettings,
    room: RoomSettings,
    path_hash_mode: u8,
    duty_cycle_percent: u8,
    #[cfg(feature = "mqtt")]
    mqtt: [MqttConfig; MQTT_SERVER_COUNT],
}

impl StoredAppConfig {
    fn default_with_identity_seed(identity_seed: [u8; 32]) -> Self {
        Self::default_with_private_key(PrivateKey::Seed(identity_seed))
    }

    fn default_with_private_key(private_key: PrivateKey) -> Self {
        Self::with_defaults_text(private_key, super::PROFILE_CONFIG)
            .expect("invalid embedded defaults or profile")
    }

    fn with_defaults_text(private_key: PrivateKey, overlay: &str) -> Option<Self> {
        // Only device-specific values are generated here. Fixed defaults live
        // in profiles/defaults.conf; the placeholder values below are parser
        // initialization.
        let empty = Self {
            tier: 0,
            private_key,
            latitude_microdegrees: None,
            longitude_microdegrees: None,
            node_name: fit_node_name(&generated_node_name(private_key))
                .unwrap_or_else(|_| String::from("Repeater")),
            owner_info: String::new(),
            remote_cli_password: String::new(),
            read_only_password: String::new(),
            guest_password: String::new(),
            acl: super::acl::Acl::default(),
            ntp: String::new(),
            wifi: WifiConfig::default(),
            console_enabled: true,
            gps_enabled: false,
            radio: RadioConfig {
                receive_frequency_hz: 0,
                spreading_factor: SpreadingFactor::Sf5,
                bandwidth: Bandwidth::Khz7_8,
                coding_rate: CodingRate::Cr4_5,
                transmit_power_dbm: 0,
                rx_boost: true,
                rx_sleep: false,
                fem_rx_gain: true,
                fem_tx_gain: true,
            },
            regions: RegionMap::new(),
            region_capture: false,
            repeat_enabled: false,
            flood_max_unscoped_hops: 0,
            flood_max_advert_hops: 0,
            advert_interval_minutes: 0,
            flood_advert_interval_hours: 0,
            sensor_interval_minutes: 1,
            lowvoltage: LowVoltageConfig {
                enabled: false,
                sleep_mv: 3000,
                wake_mv: 3300,
                interval_seconds: 300,
            },
            loop_detection: LoopDetection::default(),
            multi_acks: false,
            advert_limit_drops: true,
            battery_gate: BatteryGate::default(),
            clock_mesh: true,
            delivery: DeliverySettings::default(),
            tx_preamble: TxPreamble::Official,
            channel_filter: ChannelFilter::new(false, 0),
            direct_rate: DirectLimit::Auto,
            dc_gate: GateSettings::default(),
            room: RoomSettings::default(),
            path_hash_mode: 0,
            duty_cycle_percent: 0,
            #[cfg(feature = "mqtt")]
            mqtt: core::array::from_fn(|_| MqttConfig::default()),
        };
        let defaults = decode_config_layer(
            include_bytes!("../../../../profiles/defaults.conf"),
            &empty,
            ConfigSource::Defaults,
        )?;
        defaults.apply_profile_text(overlay)
    }

    fn apply_profile_text(&self, overlay: &str) -> Option<Self> {
        decode_config_layer(overlay.as_bytes(), self, ConfigSource::Profile)
    }

    /// These settings with those of the image's block on top, `None` if it is
    /// empty, or what is wrong with it.
    fn with_settings_block(&self, block: &[u8]) -> Result<Option<Self>, &'static str> {
        let text = settings_block::text(block)?;
        if text.is_empty() {
            return Ok(None);
        }
        let config = self
            .apply_profile_text(text)
            .ok_or("a setting is wrong or unknown")?;
        if encode_config_text(&config).len() > APP_CONFIG_MAX_LEN {
            return Err("its settings are too long to save");
        }
        Ok(Some(config))
    }

    fn from_app_config(config: &AppConfig) -> Self {
        Self {
            tier: config.tier,
            private_key: config.private_key,
            latitude_microdegrees: config.latitude_microdegrees,
            longitude_microdegrees: config.longitude_microdegrees,
            node_name: fit_node_name(config.node_name())
                .unwrap_or_else(|_| String::from("Repeater")),
            owner_info: String::from(config.owner_info()),
            remote_cli_password: fit_password(config.remote_cli_password()),
            read_only_password: config.read_only_password.clone(),
            guest_password: config.guest_password.clone(),
            acl: config.acl.clone(),
            ntp: config.ntp.clone(),
            wifi: config.wifi.clone(),
            console_enabled: config.console_enabled,
            gps_enabled: config.gps_enabled,
            radio: config.radio,
            regions: config.regions.clone(),
            region_capture: config.region_capture,
            repeat_enabled: config.repeat_enabled,
            flood_max_unscoped_hops: config.flood_max_unscoped_hops,
            flood_max_advert_hops: config.flood_max_advert_hops,
            advert_interval_minutes: config.advert_interval_minutes,
            flood_advert_interval_hours: config.flood_advert_interval_hours,
            sensor_interval_minutes: config.sensor_interval_minutes,
            lowvoltage: config.lowvoltage,
            battery_gate: config.battery_gate,
            loop_detection: config.loop_detection,
            multi_acks: config.multi_acks,
            advert_limit_drops: config.advert_limit_drops,
            clock_mesh: config.clock_mesh,
            delivery: config.delivery,
            tx_preamble: config.tx_preamble,
            channel_filter: config.channel_filter.clone(),
            direct_rate: config.direct_rate,
            dc_gate: config.dc_gate,
            room: config.room.clone(),
            path_hash_mode: config.path_hash_mode,
            duty_cycle_percent: config.duty_cycle_percent,
            #[cfg(feature = "mqtt")]
            mqtt: config.mqtt.clone(),
        }
    }
}

fn load_config_file<S>(
    storage: &mut S,
    defaults: &StoredAppConfig,
    block: &[u8],
) -> Option<(StoredAppConfig, bool)>
where
    S: crate::platform::Storage,
{
    let mut buffer = [0u8; APP_CONFIG_MAX_LEN];
    let len = storage.read(APP_CONFIG_KEY, &mut buffer).ok()?;
    let data = buffer.get(..len)?;

    // `erase config` leaves no settings, so the image's block applies again.
    let base = if is_unprovisioned(data) {
        defaults.with_settings_block(block).ok().flatten()
    } else {
        defaults.apply_profile_text(UNSAVED_DEFAULTS)
    };
    let config = decode_config_text(data, base.as_ref().unwrap_or(defaults))?;
    let encoded = encode_config_text(&config);
    Some((config, data != encoded.as_slice()))
}

fn write_config_file<S>(
    storage: &mut S,
    config: &StoredAppConfig,
) -> Result<(), crate::platform::storage::Error>
where
    S: crate::platform::Storage,
{
    let data = encode_config_text(config);
    if data.len() > APP_CONFIG_MAX_LEN {
        return Err(crate::platform::storage::Error::BufferTooSmall);
    }
    storage.write_atomic(APP_CONFIG_KEY, &data)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigSource {
    Defaults,
    Profile,
    Storage,
}

fn decode_config_text(data: &[u8], defaults: &StoredAppConfig) -> Option<StoredAppConfig> {
    decode_config_layer(data, defaults, ConfigSource::Storage)
}

fn decode_config_layer(
    data: &[u8],
    defaults: &StoredAppConfig,
    source: ConfigSource,
) -> Option<StoredAppConfig> {
    let strict = source != ConfigSource::Storage;
    if strict && data.len() > APP_CONFIG_MAX_LEN {
        return None;
    }
    let text = core::str::from_utf8(data).ok()?;
    let mut config = defaults.clone();
    let mut saw_node_name = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let (key, value) = line.split_once('=')?;
        let key = key.trim();
        let value = unescape_value(value.trim()).ok()?;

        match key {
            "version" => {
                let version = value.parse::<u8>().ok()?;
                if strict && version != APP_CONFIG_TEXT_VERSION {
                    return None;
                }
            }
            "identity.seed" | "identity.expanded" => {
                if strict {
                    return None;
                }
                let private_key = PrivateKey::from_hex(&value)?;
                if private_key.config_key() != key {
                    return None;
                }
                config.private_key = private_key;
            }
            "identity.lat" => {
                config.latitude_microdegrees = parse_optional_coordinate(
                    &value,
                    MIN_LATITUDE_MICRODEGREES,
                    MAX_LATITUDE_MICRODEGREES,
                )?;
            }
            "identity.lon" => {
                config.longitude_microdegrees = parse_optional_coordinate(
                    &value,
                    MIN_LONGITUDE_MICRODEGREES,
                    MAX_LONGITUDE_MICRODEGREES,
                )?;
            }
            "owner.info" => config.owner_info = fit_owner_info(&value),
            "node.name" => {
                config.node_name = fit_node_name(&value).ok()?;
                saw_node_name = true;
            }
            "remote.password" => {
                config.remote_cli_password = fit_password(&value);
            }
            "ro.password" if value.len() <= MAX_SENDABLE_PASSWORD_LEN => {
                config.read_only_password = value;
            }
            "guest.password" if value.len() <= MAX_SENDABLE_PASSWORD_LEN => {
                config.guest_password = value;
            }
            "ntp" => {
                validate_ntp_host(&value).ok()?;
                config.ntp = value;
            }
            "wifi.ssid" => config.wifi.ssid = value,
            "wifi.pass" => config.wifi.password = value,
            "wifi.telnet" => config.wifi.telnet = parse_bool(&value)?,
            "usb.console" => config.console_enabled = parse_bool(&value)?,
            "gps" => config.gps_enabled = parse_bool(&value)?,
            // The base file contains optional MQTT settings for all builds.
            #[cfg(not(feature = "mqtt"))]
            key if key.starts_with("mqtt.") && source == ConfigSource::Defaults => {}
            #[cfg(feature = "mqtt")]
            key if key.starts_with("mqtt.") => {
                let (server, field) = parse_mqtt_key(key)?;
                let mqtt = config.mqtt.get_mut(server)?;
                match field {
                    "host" => mqtt.host = value,
                    "port" => mqtt.port = value.parse().ok()?,
                    "username" => mqtt.username = value,
                    "password" => mqtt.password = value,
                    "auth" => mqtt.auth = super::mqtt::AuthMode::parse(&value)?,
                    "auth.audience" | "audience" => mqtt.auth_audience = value,
                    "topic.root" => mqtt.topic_root = value,
                    "iata" => mqtt.iata = value,
                    _ if strict => return None,
                    _ => {}
                }
            }
            "radio.frequency_hz" => {
                config.radio.receive_frequency_hz = value.parse::<u32>().ok()?;
            }
            "radio.bandwidth_hz" => {
                config.radio.bandwidth = Bandwidth::from_hz(value.parse().ok()?)?;
            }
            "radio.spreading_factor" => {
                config.radio.spreading_factor = SpreadingFactor::from_factor(value.parse().ok()?)?;
            }
            "radio.coding_rate" | "radio.coding_rate_denominator" => {
                config.radio.coding_rate = CodingRate::from_denominator(value.parse().ok()?)?;
            }
            "radio.rxgain" => config.radio.rx_boost = value.parse::<bool>().ok()?,
            "radio.rxps" => config.radio.rx_sleep = parse_on_off(&value)?,
            "radio.fem.rxgain" => config.radio.fem_rx_gain = value.parse::<bool>().ok()?,
            "radio.fem.txgain" => config.radio.fem_tx_gain = value.parse::<bool>().ok()?,
            "radio.tx_power_dbm" => {
                config.radio.transmit_power_dbm = value.parse::<i32>().ok()?;
            }
            "radio.duty_cycle_percent" => {
                config.duty_cycle_percent = value.parse::<u8>().ok()?;
            }
            "region.default" => {
                config.regions.set_default_from_config(&value).ok()?;
            }
            "repeat" => {
                config.repeat_enabled = parse_repeat(&value)?;
            }
            "region.capture" => {
                config.region_capture = parse_bool(&value)?;
            }
            "flood.max.unscoped" => {
                config.flood_max_unscoped_hops = parse_flood_max_hops(&value)?;
            }
            "flood.max.advert" => {
                config.flood_max_advert_hops = parse_flood_max_hops(&value)?;
            }
            "advert.interval" => {
                config.advert_interval_minutes = clamp_advert_interval(value.parse::<u32>().ok()?);
            }
            "flood.advert.interval" => {
                config.flood_advert_interval_hours = value.parse::<u32>().ok()?;
            }
            "lowvoltage.enabled" => config.lowvoltage.enabled = value.parse().ok()?,
            "lowvoltage.sleep" => config.lowvoltage.sleep_mv = parse_lowvoltage_voltage(&value)?,
            "lowvoltage.wake" => config.lowvoltage.wake_mv = parse_lowvoltage_voltage(&value)?,
            "lowvoltage.interval" => config.lowvoltage.interval_seconds = value.parse().ok()?,
            "sensor.interval" => {
                config.sensor_interval_minutes = value.parse::<u32>().ok()?;
            }
            "path.hash.mode" => {
                config.path_hash_mode = parse_path_hash_mode(&value)?;
            }
            "tier" => {
                config.tier = value.parse::<u8>().ok().filter(|tier| *tier <= 10)?;
            }
            "multi.acks" => {
                config.multi_acks = match value.as_str() {
                    "0" => false,
                    "1" => true,
                    _ => return None,
                };
            }
            "clock.mesh" => config.clock_mesh = parse_on_off(&value)?,
            "bat.gate" => config.battery_gate.on = parse_on_off(&value)?,
            "bat.gate.cut" => config.battery_gate.cut_mv = value.parse().ok()?,
            "bat.gate.resume" => config.battery_gate.resume_mv = value.parse().ok()?,
            "direct.resend" => config.delivery.resend = parse_on_off(&value)?,
            "flood.resend" => config.delivery.resend_floods = parse_on_off(&value)?,
            "flood.skip" => config.delivery.skip = parse_on_off(&value)?,
            "advert.limit" => {
                config.advert_limit_drops = parse_advert_limit(&value)?;
            }
            "radio.preamble" => config.tx_preamble = TxPreamble::parse(&value)?,
            "filter.malformed" => config.channel_filter.malformed = parse_on_off(&value)?,
            "filter.age" => config.channel_filter.age_minutes = parse_filter_age(&value)?,
            "filter.watch" => config.channel_filter.set_watch_list(&value).ok()?,
            "filter.block" => config.channel_filter.set_block_list(&value).ok()?,
            "filter.rate" => config.direct_rate = DirectLimit::parse(&value)?,
            "dc.gate" => config.dc_gate.on = parse_on_off(&value)?,
            "dc.gate.thresh" => config.dc_gate.threshold = GateSettings::parse_threshold(&value)?,
            "dc.gate.hyst" => config.dc_gate.hysteresis = GateSettings::parse_hysteresis(&value)?,
            "room" | "room.name" | "room.password" | "room.read.only" => {
                config.room.set(key, &value)?;
            }
            "loop.detect" => {
                config.loop_detection = LoopDetection::parse(&value)?;
            }
            key if key.starts_with("acl.") || key.starts_with("ro.acl.") => {
                config.acl.set(key.rsplit('.').next()?, &value).ok()?;
            }
            key if key.starts_with("region.") => {
                let name = key.strip_prefix("region.")?;
                let allowed = parse_bool(&value)?;
                config.regions.set_region_from_config(name, allowed).ok()?;
            }
            _ if strict => return None,
            _ => {}
        }
    }

    if !saw_node_name
        && config.private_key != defaults.private_key
        && defaults.node_name == generated_node_name(defaults.private_key)
    {
        config.node_name = fit_node_name(&generated_node_name(config.private_key)).ok()?;
    }
    config.lowvoltage.validate().ok()?;
    if !config.battery_gate.is_valid() {
        return None;
    }
    config.radio.validate().ok()?;
    if !(1..=100).contains(&config.duty_cycle_percent) {
        return None;
    }
    validate_flood_max_hops(config.flood_max_unscoped_hops).ok()?;
    validate_flood_max_hops(config.flood_max_advert_hops).ok()?;
    validate_path_hash_mode(config.path_hash_mode).ok()?;
    validate_wifi_config(&config.wifi).ok()?;
    #[cfg(feature = "mqtt")]
    for mqtt in &config.mqtt {
        if !mqtt.host.is_empty()
            && super::mqtt::transport::Endpoint::parse(&mqtt.host, mqtt.port).is_err()
        {
            return None;
        }
        if [
            &mqtt.host,
            &mqtt.username,
            &mqtt.password,
            &mqtt.auth_audience,
            &mqtt.topic_root,
            &mqtt.iata,
        ]
        .iter()
        .any(|value| value.len() > MAX_MQTT_VALUE_LEN)
        {
            return None;
        }
    }
    Some(config)
}

fn validate_ntp_host(host: &str) -> Result<(), ConfigError> {
    if host.is_empty()
        || host.len() > 253
        || !host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(ConfigError::InvalidNtpHost);
    }
    Ok(())
}

fn validate_wifi_config(wifi: &WifiConfig) -> Result<(), ConfigError> {
    if wifi.ssid.len() > MAX_WIFI_SSID_LEN
        || !(wifi.password.is_empty()
            || (MIN_WIFI_PASSWORD_LEN..=MAX_WIFI_PASSWORD_LEN).contains(&wifi.password.len()))
    {
        return Err(ConfigError::InvalidWifiConfig);
    }
    Ok(())
}

fn encode_config_text(config: &StoredAppConfig) -> Vec<u8> {
    encode_full_config_text_redacted(config, false)
}

fn encode_config_delta(config: &StoredAppConfig, defaults: &StoredAppConfig) -> Vec<u8> {
    let mut out = String::new();
    let _ = writeln!(&mut out, "# Terp app.conf");
    let _ = writeln!(&mut out, "version={}", APP_CONFIG_TEXT_VERSION);

    config.acl.write_overrides(&defaults.acl, &mut out);

    // Delta exports omit the device identity and redact changed secrets.
    if config.latitude_microdegrees != defaults.latitude_microdegrees {
        out.push_str("identity.lat=");
        write_optional_coordinate(&mut out, config.latitude_microdegrees);
        out.push('\n');
    }

    if config.longitude_microdegrees != defaults.longitude_microdegrees {
        out.push_str("identity.lon=");
        write_optional_coordinate(&mut out, config.longitude_microdegrees);
        out.push('\n');
    }

    if config.node_name != defaults.node_name {
        out.push_str("node.name=");
        write_escaped_value(&mut out, &config.node_name);
        out.push('\n');
    }

    if config.owner_info != defaults.owner_info {
        out.push_str("owner.info=");
        write_escaped_value(&mut out, &config.owner_info);
        out.push('\n');
    }

    if config.remote_cli_password != defaults.remote_cli_password {
        out.push_str("remote.password=");
        out.push_str("<redacted>");
        out.push('\n');
    }
    if config.read_only_password != defaults.read_only_password {
        write_password(&mut out, "ro", &config.read_only_password, true);
    }
    if config.guest_password != defaults.guest_password {
        write_password(&mut out, "guest", &config.guest_password, true);
    }

    if config.ntp != defaults.ntp {
        let _ = writeln!(&mut out, "ntp={}", config.ntp);
    }

    if config.wifi.ssid != defaults.wifi.ssid {
        out.push_str("wifi.ssid=");
        write_escaped_value(&mut out, &config.wifi.ssid);
        out.push('\n');
    }
    if config.wifi.password != defaults.wifi.password {
        out.push_str("wifi.pass=");
        if !config.wifi.password.is_empty() {
            out.push_str("<redacted>");
        } else {
            write_escaped_value(&mut out, &config.wifi.password);
        }
        out.push('\n');
    }
    if config.wifi.telnet != defaults.wifi.telnet {
        let _ = writeln!(&mut out, "wifi.telnet={}", bool_text(config.wifi.telnet));
    }
    if config.console_enabled != defaults.console_enabled {
        let _ = writeln!(
            &mut out,
            "usb.console={}",
            bool_text(config.console_enabled)
        );
    }
    if config.gps_enabled != defaults.gps_enabled {
        let _ = writeln!(&mut out, "gps={}", bool_text(config.gps_enabled));
    }

    if config.radio.receive_frequency_hz != defaults.radio.receive_frequency_hz {
        let _ = writeln!(
            &mut out,
            "radio.frequency_hz={}",
            config.radio.receive_frequency_hz
        );
    }
    if config.radio.bandwidth != defaults.radio.bandwidth {
        let _ = writeln!(
            &mut out,
            "radio.bandwidth_hz={}",
            config.radio.bandwidth.hz()
        );
    }
    if config.radio.spreading_factor != defaults.radio.spreading_factor {
        let _ = writeln!(
            &mut out,
            "radio.spreading_factor={}",
            config.radio.spreading_factor.factor()
        );
    }
    if config.radio.coding_rate != defaults.radio.coding_rate {
        let _ = writeln!(
            &mut out,
            "radio.coding_rate={}",
            config.radio.coding_rate.denominator()
        );
    }
    if config.radio.rx_sleep != defaults.radio.rx_sleep {
        let _ = writeln!(&mut out, "radio.rxps={}", on_off(config.radio.rx_sleep));
    }
    if config.radio.rx_boost != defaults.radio.rx_boost {
        let _ = writeln!(&mut out, "radio.rxgain={}", config.radio.rx_boost);
    }
    if config.radio.fem_rx_gain != defaults.radio.fem_rx_gain {
        let _ = writeln!(&mut out, "radio.fem.rxgain={}", config.radio.fem_rx_gain);
    }
    if config.radio.fem_tx_gain != defaults.radio.fem_tx_gain {
        let _ = writeln!(&mut out, "radio.fem.txgain={}", config.radio.fem_tx_gain);
    }
    if config.radio.transmit_power_dbm != defaults.radio.transmit_power_dbm {
        let _ = writeln!(
            &mut out,
            "radio.tx_power_dbm={}",
            config.radio.transmit_power_dbm
        );
    }
    if config.duty_cycle_percent != defaults.duty_cycle_percent {
        let _ = writeln!(
            &mut out,
            "radio.duty_cycle_percent={}",
            config.duty_cycle_percent
        );
    }
    config
        .regions
        .write_config_lines_changed(&defaults.regions, &mut out);
    if config.repeat_enabled != defaults.repeat_enabled {
        let _ = writeln!(&mut out, "repeat={}", repeat_text(config.repeat_enabled));
    }
    if config.region_capture != defaults.region_capture {
        let _ = writeln!(
            &mut out,
            "region.capture={}",
            bool_text(config.region_capture)
        );
    }
    if config.flood_max_unscoped_hops != defaults.flood_max_unscoped_hops {
        let _ = writeln!(
            &mut out,
            "flood.max.unscoped={}",
            config.flood_max_unscoped_hops
        );
    }
    if config.flood_max_advert_hops != defaults.flood_max_advert_hops {
        let _ = writeln!(
            &mut out,
            "flood.max.advert={}",
            config.flood_max_advert_hops
        );
    }
    if config.advert_interval_minutes != defaults.advert_interval_minutes {
        let _ = writeln!(
            &mut out,
            "advert.interval={}",
            config.advert_interval_minutes
        );
    }
    if config.flood_advert_interval_hours != defaults.flood_advert_interval_hours {
        let _ = writeln!(
            &mut out,
            "flood.advert.interval={}",
            config.flood_advert_interval_hours
        );
    }
    if config.lowvoltage.enabled != defaults.lowvoltage.enabled {
        let _ = writeln!(&mut out, "lowvoltage.enabled={}", config.lowvoltage.enabled);
    }
    for (key, mv, default_mv) in [
        (
            "lowvoltage.sleep",
            config.lowvoltage.sleep_mv,
            defaults.lowvoltage.sleep_mv,
        ),
        (
            "lowvoltage.wake",
            config.lowvoltage.wake_mv,
            defaults.lowvoltage.wake_mv,
        ),
    ] {
        if mv != default_mv {
            let _ = writeln!(&mut out, "{key}={}.{}", mv / 1000, mv % 1000 / 100);
        }
    }
    if config.lowvoltage.interval_seconds != defaults.lowvoltage.interval_seconds {
        let _ = writeln!(
            &mut out,
            "lowvoltage.interval={}",
            config.lowvoltage.interval_seconds
        );
    }
    if config.sensor_interval_minutes != defaults.sensor_interval_minutes {
        let _ = writeln!(
            &mut out,
            "sensor.interval={}",
            config.sensor_interval_minutes
        );
    }
    if config.path_hash_mode != defaults.path_hash_mode {
        let _ = writeln!(&mut out, "path.hash.mode={}", config.path_hash_mode);
    }
    if config.tier != defaults.tier {
        let _ = writeln!(&mut out, "tier={}", config.tier);
    }
    if config.multi_acks != defaults.multi_acks {
        let _ = writeln!(&mut out, "multi.acks={}", u8::from(config.multi_acks));
    }
    if config.advert_limit_drops != defaults.advert_limit_drops {
        let _ = writeln!(
            &mut out,
            "advert.limit={}",
            advert_limit_text(config.advert_limit_drops)
        );
    }
    if config.tx_preamble != defaults.tx_preamble {
        let _ = writeln!(&mut out, "radio.preamble={}", config.tx_preamble.as_str());
    }
    let (filter, default_filter) = (&config.channel_filter, &defaults.channel_filter);
    if filter.malformed != default_filter.malformed {
        let _ = writeln!(&mut out, "filter.malformed={}", on_off(filter.malformed));
    }
    if filter.age_minutes != default_filter.age_minutes {
        let _ = writeln!(
            &mut out,
            "filter.age={}",
            filter_age_text(filter.age_minutes)
        );
    }
    if filter.watch_list() != default_filter.watch_list() {
        let _ = writeln!(&mut out, "filter.watch={}", filter.watch_list());
    }
    if filter.block_list() != default_filter.block_list() {
        let _ = writeln!(&mut out, "filter.block={}", filter.block_list());
    }
    if config.direct_rate != defaults.direct_rate {
        let _ = writeln!(&mut out, "filter.rate={}", config.direct_rate.text());
    }
    let (gate, default_gate) = (config.battery_gate, defaults.battery_gate);
    if gate.on != default_gate.on {
        let _ = writeln!(&mut out, "bat.gate={}", on_off(gate.on));
    }
    if gate.cut_mv != default_gate.cut_mv {
        let _ = writeln!(&mut out, "bat.gate.cut={}", gate.cut_mv);
    }
    if gate.resume_mv != default_gate.resume_mv {
        let _ = writeln!(&mut out, "bat.gate.resume={}", gate.resume_mv);
    }
    if config.clock_mesh != defaults.clock_mesh {
        let _ = writeln!(&mut out, "clock.mesh={}", on_off(config.clock_mesh));
    }
    if config.delivery.resend != defaults.delivery.resend {
        let _ = writeln!(&mut out, "direct.resend={}", on_off(config.delivery.resend));
    }
    if config.delivery.resend_floods != defaults.delivery.resend_floods {
        let _ = writeln!(
            &mut out,
            "flood.resend={}",
            on_off(config.delivery.resend_floods)
        );
    }
    if config.delivery.skip != defaults.delivery.skip {
        let _ = writeln!(&mut out, "flood.skip={}", on_off(config.delivery.skip));
    }
    let (gate, default_gate) = (config.dc_gate, defaults.dc_gate);
    if gate.on != default_gate.on {
        let _ = writeln!(&mut out, "dc.gate={}", on_off(gate.on));
    }
    if gate.threshold != default_gate.threshold {
        let _ = writeln!(&mut out, "dc.gate.thresh={}", gate.threshold);
    }
    if gate.hysteresis != default_gate.hysteresis {
        let _ = writeln!(&mut out, "dc.gate.hyst={}", gate.hysteresis);
    }
    config.room.write(Some(&defaults.room), true, &mut out);
    if config.loop_detection != defaults.loop_detection {
        let _ = writeln!(&mut out, "loop.detect={}", config.loop_detection.as_str());
    }
    #[cfg(feature = "mqtt")]
    for (index, mqtt) in config.mqtt.iter().enumerate() {
        write_mqtt_config(&mut out, index, mqtt, Some(&defaults.mqtt[index]), true);
    }

    out.into_bytes()
}

fn encode_full_config_text_redacted(config: &StoredAppConfig, redact_secrets: bool) -> Vec<u8> {
    let mut out = String::new();
    let _ = writeln!(&mut out, "# Terp app.conf");
    let _ = writeln!(&mut out, "version={}", APP_CONFIG_TEXT_VERSION);

    let defaults = StoredAppConfig::default_with_private_key(config.private_key);
    config.acl.write_overrides(&defaults.acl, &mut out);

    out.push_str(config.private_key.config_key());
    out.push('=');
    if redact_secrets {
        out.push_str("<redacted>");
    } else {
        for byte in config.private_key.as_bytes() {
            push_hex_byte(&mut out, *byte);
        }
    }
    out.push('\n');

    let _ = writeln!(&mut out, "ntp={}", config.ntp);
    out.push_str("wifi.ssid=");
    write_escaped_value(&mut out, &config.wifi.ssid);
    out.push('\n');
    if redact_secrets && !config.wifi.password.is_empty() {
        out.push_str("wifi.pass=<redacted>\n");
    } else {
        out.push_str("wifi.pass=");
        write_escaped_value(&mut out, &config.wifi.password);
        out.push('\n');
    }
    let _ = writeln!(&mut out, "wifi.telnet={}", bool_text(config.wifi.telnet));
    let _ = writeln!(
        &mut out,
        "usb.console={}",
        bool_text(config.console_enabled)
    );
    let _ = writeln!(&mut out, "gps={}", bool_text(config.gps_enabled));

    out.push_str("identity.lat=");
    write_optional_coordinate(&mut out, config.latitude_microdegrees);
    out.push('\n');

    out.push_str("identity.lon=");
    write_optional_coordinate(&mut out, config.longitude_microdegrees);
    out.push('\n');

    out.push_str("node.name=");
    write_escaped_value(&mut out, &config.node_name);
    out.push('\n');

    out.push_str("owner.info=");
    write_escaped_value(&mut out, &config.owner_info);
    out.push('\n');

    if redact_secrets {
        out.push_str("remote.password=<redacted>");
    } else {
        out.push_str("remote.password=");
        write_escaped_value(&mut out, &config.remote_cli_password);
    }
    out.push('\n');
    write_password(&mut out, "ro", &config.read_only_password, redact_secrets);
    write_password(&mut out, "guest", &config.guest_password, redact_secrets);

    let _ = writeln!(
        &mut out,
        "radio.frequency_hz={}",
        config.radio.receive_frequency_hz
    );
    let _ = writeln!(
        &mut out,
        "radio.bandwidth_hz={}",
        config.radio.bandwidth.hz()
    );
    let _ = writeln!(
        &mut out,
        "radio.spreading_factor={}",
        config.radio.spreading_factor.factor()
    );
    let _ = writeln!(
        &mut out,
        "radio.coding_rate={}",
        config.radio.coding_rate.denominator()
    );
    let _ = writeln!(&mut out, "radio.rxgain={}", config.radio.rx_boost);
    let _ = writeln!(&mut out, "radio.rxps={}", on_off(config.radio.rx_sleep));
    let _ = writeln!(&mut out, "radio.fem.rxgain={}", config.radio.fem_rx_gain);
    let _ = writeln!(&mut out, "radio.fem.txgain={}", config.radio.fem_tx_gain);
    let _ = writeln!(
        &mut out,
        "radio.tx_power_dbm={}",
        config.radio.transmit_power_dbm
    );
    let _ = writeln!(
        &mut out,
        "radio.duty_cycle_percent={}",
        config.duty_cycle_percent
    );
    config.regions.write_config_lines(&mut out);
    let _ = writeln!(&mut out, "repeat={}", repeat_text(config.repeat_enabled));
    let _ = writeln!(
        &mut out,
        "region.capture={}",
        bool_text(config.region_capture)
    );
    let _ = writeln!(
        &mut out,
        "flood.max.unscoped={}",
        config.flood_max_unscoped_hops
    );
    let _ = writeln!(
        &mut out,
        "flood.max.advert={}",
        config.flood_max_advert_hops
    );
    let _ = writeln!(
        &mut out,
        "advert.interval={}",
        config.advert_interval_minutes
    );
    let _ = writeln!(
        &mut out,
        "flood.advert.interval={}",
        config.flood_advert_interval_hours
    );
    let _ = writeln!(&mut out, "lowvoltage.enabled={}", config.lowvoltage.enabled);
    let _ = writeln!(
        &mut out,
        "lowvoltage.sleep={}.{}",
        config.lowvoltage.sleep_mv / 1000,
        config.lowvoltage.sleep_mv % 1000 / 100
    );
    let _ = writeln!(
        &mut out,
        "lowvoltage.wake={}.{}",
        config.lowvoltage.wake_mv / 1000,
        config.lowvoltage.wake_mv % 1000 / 100
    );
    let _ = writeln!(
        &mut out,
        "lowvoltage.interval={}",
        config.lowvoltage.interval_seconds
    );
    let _ = writeln!(
        &mut out,
        "sensor.interval={}",
        config.sensor_interval_minutes
    );
    let _ = writeln!(&mut out, "path.hash.mode={}", config.path_hash_mode);
    let _ = writeln!(&mut out, "tier={}", config.tier);
    let _ = writeln!(&mut out, "multi.acks={}", u8::from(config.multi_acks));
    let _ = writeln!(
        &mut out,
        "advert.limit={}",
        advert_limit_text(config.advert_limit_drops)
    );
    let _ = writeln!(&mut out, "radio.preamble={}", config.tx_preamble.as_str());
    let filter = &config.channel_filter;
    let _ = writeln!(&mut out, "filter.malformed={}", on_off(filter.malformed));
    let _ = writeln!(
        &mut out,
        "filter.age={}",
        filter_age_text(filter.age_minutes)
    );
    let _ = writeln!(&mut out, "filter.watch={}", filter.watch_list());
    let _ = writeln!(&mut out, "filter.block={}", filter.block_list());
    let _ = writeln!(&mut out, "filter.rate={}", config.direct_rate.text());
    let _ = writeln!(&mut out, "bat.gate={}", on_off(config.battery_gate.on));
    let _ = writeln!(&mut out, "bat.gate.cut={}", config.battery_gate.cut_mv);
    let _ = writeln!(
        &mut out,
        "bat.gate.resume={}",
        config.battery_gate.resume_mv
    );
    let _ = writeln!(&mut out, "clock.mesh={}", on_off(config.clock_mesh));
    let _ = writeln!(&mut out, "direct.resend={}", on_off(config.delivery.resend));
    let _ = writeln!(
        &mut out,
        "flood.resend={}",
        on_off(config.delivery.resend_floods)
    );
    let _ = writeln!(&mut out, "flood.skip={}", on_off(config.delivery.skip));
    let _ = writeln!(&mut out, "dc.gate={}", on_off(config.dc_gate.on));
    let _ = writeln!(&mut out, "dc.gate.thresh={}", config.dc_gate.threshold);
    let _ = writeln!(&mut out, "dc.gate.hyst={}", config.dc_gate.hysteresis);
    config.room.write(None, redact_secrets, &mut out);
    let _ = writeln!(&mut out, "loop.detect={}", config.loop_detection.as_str());
    #[cfg(feature = "mqtt")]
    for (index, mqtt) in config.mqtt.iter().enumerate() {
        write_mqtt_config(&mut out, index, mqtt, None, redact_secrets);
    }

    out.into_bytes()
}

#[cfg(feature = "mqtt")]
fn parse_mqtt_key(key: &str) -> Option<(usize, &str)> {
    let key = key.strip_prefix("mqtt.")?;
    let (number, field) = key.split_once('.')?;
    let index = number.parse::<usize>().ok()?.checked_sub(1)?;
    (index < MQTT_SERVER_COUNT).then_some((index, field))
}

#[cfg(feature = "mqtt")]
fn write_mqtt_config(
    out: &mut String,
    index: usize,
    mqtt: &MqttConfig,
    defaults: Option<&MqttConfig>,
    redact: bool,
) {
    let prefix = index + 1;
    let values = [
        (
            "host",
            mqtt.host.as_str(),
            defaults.map(|d| d.host.as_str()),
            false,
        ),
        (
            "username",
            mqtt.username.as_str(),
            defaults.map(|d| d.username.as_str()),
            false,
        ),
        (
            "password",
            mqtt.password.as_str(),
            defaults.map(|d| d.password.as_str()),
            true,
        ),
        (
            "auth",
            mqtt.auth.as_str(),
            defaults.map(|d| d.auth.as_str()),
            false,
        ),
        (
            "auth.audience",
            mqtt.auth_audience.as_str(),
            defaults.map(|d| d.auth_audience.as_str()),
            false,
        ),
        (
            "topic.root",
            mqtt.topic_root.as_str(),
            defaults.map(|d| d.topic_root.as_str()),
            false,
        ),
        (
            "iata",
            mqtt.iata.as_str(),
            defaults.map(|d| d.iata.as_str()),
            false,
        ),
    ];
    for (key, value, default, secret) in values {
        if default == Some(value) {
            continue;
        }
        let _ = write!(out, "mqtt.{prefix}.{key}=");
        if redact && secret && !value.is_empty() {
            out.push_str("<redacted>");
        } else {
            write_escaped_value(out, value);
        }
        out.push('\n');
    }
    if defaults.is_none_or(|default| default.port != mqtt.port) {
        let _ = writeln!(out, "mqtt.{prefix}.port={}", mqtt.port);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    CannotReapplyProfile,
    NoProfile,
    UnknownSetting,
    InvalidName,
    InvalidPassword,
    SamePassword,
    InvalidRoomSetting,
    InvalidAcl,
    InvalidLatitude,
    InvalidLongitude,
    InvalidFrequency,
    InvalidTransmitPower,
    InvalidDutyCycle,
    InvalidFloodMaxHops,
    InvalidPathHashMode,
    InvalidTier,
    InvalidBatteryGate,
    InvalidLowVoltageEnabled,
    InvalidLowVoltageVoltage,
    InvalidLowVoltageInterval,
    InvalidNtpHost,
    InvalidWifiConfig,
    #[cfg(feature = "mqtt")]
    InvalidMqttConfig,
    InheritedRegion,
    Region(RegionError),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::NoProfile => f.write_str("no profile selected; config unchanged"),
            ConfigError::CannotReapplyProfile => {
                f.write_str("cannot reapply profile: invalid merged config or config full")
            }
            ConfigError::UnknownSetting => f.write_str("unknown setting"),
            ConfigError::InvalidAcl => f.write_str("invalid ACL rule or config full"),
            ConfigError::InvalidName => f.write_str("invalid name"),
            ConfigError::InvalidRoomSetting => f.write_str(
                "expected room on|off, room.name, room.password (at most 15 bytes) or room.read.only on|off",
            ),
            ConfigError::InvalidPassword => {
                f.write_str("password too long (the app sends at most 15 bytes)")
            }
            ConfigError::SamePassword => {
                f.write_str("the admin and read-only passwords must differ")
            }
            ConfigError::InvalidLatitude => f.write_str("invalid latitude"),
            ConfigError::InvalidLongitude => f.write_str("invalid longitude"),
            ConfigError::InvalidFrequency => f.write_str("invalid frequency"),
            ConfigError::InvalidTransmitPower => f.write_str("invalid transmit power"),
            ConfigError::InvalidDutyCycle => f.write_str("invalid duty cycle"),
            ConfigError::InvalidFloodMaxHops => f.write_str("invalid flood max hops"),
            ConfigError::InvalidPathHashMode => f.write_str("invalid path hash mode"),
            ConfigError::InvalidBatteryGate => f.write_str("expected bat.gate on|off, or bat.gate.cut below bat.gate.resume, both 2000 to 30000 mV"),
            ConfigError::InvalidLowVoltageEnabled => f.write_str("invalid lowvoltage.enabled (expected true or false)"),
            ConfigError::InvalidLowVoltageVoltage => f.write_str("invalid lowvoltage voltage (positive volts with at most one decimal place required; sleep must be lower than wake)"),
            ConfigError::InvalidLowVoltageInterval => f.write_str("invalid lowvoltage interval (expected 60..3600 whole seconds)"),
            ConfigError::InvalidTier => f.write_str("invalid tier (expected 0..10)"),
            ConfigError::InvalidNtpHost => f.write_str("invalid NTP host"),
            ConfigError::InvalidWifiConfig => f.write_str("invalid Wi-Fi setting"),
            #[cfg(feature = "mqtt")]
            ConfigError::InvalidMqttConfig => f.write_str("invalid MQTT setting"),
            ConfigError::InheritedRegion => {
                f.write_str("inherited region cannot be removed; use region denyf")
            }
            ConfigError::Region(error) => write!(f, "region: {}", error),
        }
    }
}

impl From<RegionError> for ConfigError {
    fn from(error: RegionError) -> Self {
        Self::Region(error)
    }
}

pub(super) fn fit_node_name(input: &str) -> Result<String, ConfigError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(ConfigError::InvalidName);
    }

    let mut output = String::new();
    for character in input.chars() {
        if matches!(character, '[' | ']' | '\\' | ':' | ',' | '?' | '*') {
            return Err(ConfigError::InvalidName);
        }
        if output.len() + character.len_utf8() > MAX_NODE_NAME_LEN {
            break;
        }
        output.push(character);
    }

    if output.is_empty() {
        Err(ConfigError::InvalidName)
    } else {
        Ok(output)
    }
}

fn fit_owner_info(input: &str) -> String {
    let mut output = String::new();
    for character in input.chars() {
        if character == '\0' || output.len() + character.len_utf8() > MAX_OWNER_INFO_LEN {
            break;
        }
        output.push(if character == '|' { '\n' } else { character });
    }
    output
}

fn fit_password(input: &str) -> String {
    let mut output = String::new();

    for character in input.chars() {
        if output.len() + character.len_utf8() > MAX_REMOTE_PASSWORD_LEN {
            break;
        }
        output.push(character);
    }

    if output.is_empty() {
        output.push_str(identity::REMOTE_CLI_PASSWORD);
    }

    output
}

fn write_password(out: &mut String, role: &str, password: &str, redact: bool) {
    let _ = write!(out, "{role}.password=");
    if redact && !password.is_empty() {
        out.push_str("<redacted>");
    } else {
        write_escaped_value(out, password);
    }
    out.push('\n');
}

fn write_escaped_value(out: &mut String, value: &str) {
    for character in value.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(character),
        }
    }
}

fn unescape_value(input: &str) -> Result<String, ()> {
    let mut output = String::new();
    let mut escaped = false;

    for character in input.chars() {
        if escaped {
            match character {
                '\\' => output.push('\\'),
                'n' => output.push('\n'),
                'r' => output.push('\r'),
                _ => return Err(()),
            }
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else {
            output.push(character);
        }
    }

    if escaped { Err(()) } else { Ok(output) }
}

fn push_hex_byte(out: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(HEX[(byte >> 4) as usize] as char);
    out.push(HEX[(byte & 0x0f) as usize] as char);
}

pub fn parse_repeat(input: &str) -> Option<bool> {
    match input.trim() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

pub fn repeat_text(enabled: bool) -> &'static str {
    if enabled { "on" } else { "off" }
}

fn parse_bool(input: &str) -> Option<bool> {
    match input.trim() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

pub fn parse_flood_max_hops(input: &str) -> Option<u8> {
    let hops = input.trim().parse::<u8>().ok()?;
    validate_flood_max_hops(hops).ok()?;
    Some(hops)
}

pub fn parse_advert_limit(input: &str) -> Option<bool> {
    match input {
        "drop" => Some(true),
        "count" => Some(false),
        _ => None,
    }
}

pub fn advert_limit_text(drops: bool) -> &'static str {
    if drops { "drop" } else { "count" }
}

pub fn parse_on_off(input: &str) -> Option<bool> {
    match input {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

pub fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// Minutes from 1 to a week, or `off`.
pub fn parse_filter_age(input: &str) -> Option<u16> {
    if input == "off" {
        return Some(0);
    }
    input
        .parse::<u16>()
        .ok()
        .filter(|minutes| (1..=MAX_AGE_MINUTES).contains(minutes))
}

pub fn filter_age_text(minutes: u16) -> String {
    if minutes == 0 {
        String::from("off")
    } else {
        format!("{minutes}")
    }
}

pub fn parse_path_hash_mode(input: &str) -> Option<u8> {
    let mode = input.trim().parse::<u8>().ok()?;
    validate_path_hash_mode(mode).ok()?;
    Some(mode)
}

fn bool_text(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

pub fn parse_latitude_microdegrees(input: &str) -> Option<Option<i32>> {
    parse_optional_coordinate(input, MIN_LATITUDE_MICRODEGREES, MAX_LATITUDE_MICRODEGREES)
}

pub fn parse_longitude_microdegrees(input: &str) -> Option<Option<i32>> {
    parse_optional_coordinate(
        input,
        MIN_LONGITUDE_MICRODEGREES,
        MAX_LONGITUDE_MICRODEGREES,
    )
}

fn parse_optional_coordinate(input: &str, min: i32, max: i32) -> Option<Option<i32>> {
    let input = input.trim();
    if input.is_empty() || matches!(input, "none" | "null" | "<null>") {
        return Some(None);
    }

    let value = parse_coordinate_microdegrees(input)?;
    if (min..=max).contains(&value) {
        Some(Some(value))
    } else {
        None
    }
}

fn parse_coordinate_microdegrees(input: &str) -> Option<i32> {
    let (negative, input) = match input.as_bytes().first().copied() {
        Some(b'-') => (true, &input[1..]),
        Some(b'+') => (false, &input[1..]),
        _ => (false, input),
    };
    if input.is_empty() {
        return None;
    }

    let mut whole = 0i64;
    let mut fraction = 0i64;
    let mut fraction_digits = 0usize;
    let mut seen_dot = false;
    let mut saw_digit = false;

    for byte in input.bytes() {
        match byte {
            b'0'..=b'9' if !seen_dot => {
                saw_digit = true;
                whole = whole.checked_mul(10)?.checked_add(i64::from(byte - b'0'))?;
            }
            b'0'..=b'9' => {
                saw_digit = true;
                if fraction_digits < 6 {
                    fraction = fraction
                        .checked_mul(10)?
                        .checked_add(i64::from(byte - b'0'))?;
                    fraction_digits += 1;
                }
            }
            b'.' if !seen_dot => {
                seen_dot = true;
            }
            _ => return None,
        }
    }
    if !saw_digit {
        return None;
    }

    while fraction_digits < 6 {
        fraction = fraction.checked_mul(10)?;
        fraction_digits += 1;
    }

    let value = whole
        .checked_mul(i64::from(COORDINATE_SCALE))?
        .checked_add(fraction)?;
    let value = if negative { -value } else { value };
    i32::try_from(value).ok()
}

fn validate_latitude(latitude_microdegrees: i32) -> Result<(), ConfigError> {
    if (MIN_LATITUDE_MICRODEGREES..=MAX_LATITUDE_MICRODEGREES).contains(&latitude_microdegrees) {
        Ok(())
    } else {
        Err(ConfigError::InvalidLatitude)
    }
}

fn validate_longitude(longitude_microdegrees: i32) -> Result<(), ConfigError> {
    if (MIN_LONGITUDE_MICRODEGREES..=MAX_LONGITUDE_MICRODEGREES).contains(&longitude_microdegrees) {
        Ok(())
    } else {
        Err(ConfigError::InvalidLongitude)
    }
}

fn validate_flood_max_hops(hops: u8) -> Result<(), ConfigError> {
    if hops <= 63 {
        Ok(())
    } else {
        Err(ConfigError::InvalidFloodMaxHops)
    }
}

fn validate_path_hash_mode(mode: u8) -> Result<(), ConfigError> {
    if mode <= 2 {
        Ok(())
    } else {
        Err(ConfigError::InvalidPathHashMode)
    }
}

fn write_optional_coordinate(out: &mut String, coordinate_microdegrees: Option<i32>) {
    let Some(coordinate) = coordinate_microdegrees else {
        return;
    };

    let coordinate = i64::from(coordinate);
    if coordinate < 0 {
        out.push('-');
    }
    let absolute = coordinate.abs();
    let whole = absolute / i64::from(COORDINATE_SCALE);
    let fraction = absolute % i64::from(COORDINATE_SCALE);
    let _ = write!(out, "{}.{:06}", whole, fraction);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> StoredAppConfig {
        StoredAppConfig::default_with_identity_seed([7; 32])
    }

    #[test]
    fn lowvoltage_defaults_round_trip_and_reset() {
        let image = network_defaults("");
        assert_eq!(
            image.lowvoltage,
            LowVoltageConfig {
                enabled: false,
                sleep_mv: 3000,
                wake_mv: 3300,
                interval_seconds: 300
            }
        );
        let mut app = AppConfig::from_stored(image.clone(), "test");
        app.set_lowvoltage_value("lowvoltage.enabled", "true")
            .unwrap();
        app.set_lowvoltage_value("lowvoltage.wake", "3.4").unwrap();
        app.set_lowvoltage_value("lowvoltage.sleep", "3.1").unwrap();
        app.set_lowvoltage_value("lowvoltage.interval", "3600")
            .unwrap();
        let stored = StoredAppConfig::from_app_config(&app);
        for encoded in [
            encode_config_text(&stored),
            encode_config_delta(&stored, &image),
        ] {
            assert_eq!(
                decode_config_text(&encoded, &image).unwrap().lowvoltage,
                app.lowvoltage()
            );
            let text = core::str::from_utf8(&encoded).unwrap();
            assert!(text.contains("lowvoltage.enabled=true\n"));
            assert!(text.contains("lowvoltage.sleep=3.1\n"));
            assert!(text.contains("lowvoltage.wake=3.4\n"));
            assert!(text.contains("lowvoltage.interval=3600\n"));
        }
        for key in [
            "lowvoltage.enabled",
            "lowvoltage.sleep",
            "lowvoltage.wake",
            "lowvoltage.interval",
        ] {
            app.unset(key).unwrap();
        }
        assert_eq!(app.lowvoltage(), image.lowvoltage);
        assert_eq!(
            decode_config_text(b"version=1\n", &image)
                .unwrap()
                .lowvoltage,
            image.lowvoltage
        );
    }

    #[test]
    fn lowvoltage_validation_is_atomic_and_applies_to_every_config_layer() {
        let image = network_defaults("");
        let mut app = AppConfig::from_stored(image.clone(), "test");
        for (key, value) in [
            ("lowvoltage.enabled", "1"),
            ("lowvoltage.enabled", "on"),
            ("lowvoltage.enabled", "invalid"),
            ("lowvoltage.sleep", "3.4"),
            ("lowvoltage.sleep", "3.3"),
            ("lowvoltage.wake", "3.0"),
            ("lowvoltage.wake", "2.9"),
            ("lowvoltage.sleep", "0"),
            ("lowvoltage.wake", "NaN"),
            ("lowvoltage.sleep", "3.0001"),
            ("lowvoltage.sleep", "3.01"),
            ("lowvoltage.wake", "3.31"),
            ("lowvoltage.sleep", "-1"),
            ("lowvoltage.wake", "66"),
            ("lowvoltage.interval", "59"),
            ("lowvoltage.interval", "3601"),
            ("lowvoltage.interval", "1.5"),
        ] {
            assert!(
                app.set_lowvoltage_value(key, value).is_err(),
                "{key}={value}"
            );
            assert_eq!(app.lowvoltage(), image.lowvoltage);
            let text = alloc::format!("{key}={value}\n");
            for source in [
                ConfigSource::Defaults,
                ConfigSource::Profile,
                ConfigSource::Storage,
            ] {
                assert!(
                    decode_config_layer(text.as_bytes(), &image, source).is_none(),
                    "{text}"
                );
            }
        }
        for interval in [60, 300, 3600] {
            app.set_lowvoltage_value("lowvoltage.interval", &alloc::format!("{interval}"))
                .unwrap();
        }
        for text in [
            "lowvoltage.sleep=3.4\nlowvoltage.wake=3.6\n",
            "lowvoltage.wake=3.6\nlowvoltage.sleep=3.4\n",
        ] {
            assert_eq!(
                decode_config_text(text.as_bytes(), &image)
                    .unwrap()
                    .lowvoltage
                    .sleep_mv,
                3400
            );
        }
        app.set_lowvoltage_value("lowvoltage.sleep", "2.5").unwrap();
        app.set_lowvoltage_value("lowvoltage.wake", "2.8").unwrap();
        let previous = app.lowvoltage();
        assert!(app.unset("lowvoltage.sleep").is_err());
        assert_eq!(app.lowvoltage(), previous);
    }

    #[test]
    fn disabling_lowvoltage_preserves_threshold_validation() {
        let mut app = AppConfig::generated_defaults([7; 32]);
        app.set_lowvoltage_value("lowvoltage.enabled", "false")
            .unwrap();
        let previous = app.lowvoltage();
        assert!(!previous.enabled);
        assert!(app.set_lowvoltage_value("lowvoltage.sleep", "3.3").is_err());
        assert!(
            app.set_lowvoltage_value("lowvoltage.interval", "59")
                .is_err()
        );
        assert_eq!(app.lowvoltage(), previous);
        app.set_lowvoltage_value("lowvoltage.enabled", "true")
            .unwrap();
        assert!(app.lowvoltage().enabled);
    }

    #[test]
    fn boot_lowvoltage_reads_saved_settings_without_writes() {
        struct ReadOnlyStorage;
        impl crate::platform::Storage for ReadOnlyStorage {
            fn read(
                &mut self,
                _: &str,
                buffer: &mut [u8],
            ) -> Result<usize, crate::platform::storage::Error> {
                let text = b"lowvoltage.enabled=false\nlowvoltage.sleep=3.4\nlowvoltage.wake=3.6\nlowvoltage.interval=60\n";
                buffer[..text.len()].copy_from_slice(text);
                Ok(text.len())
            }
            fn write_atomic(
                &mut self,
                _: &str,
                _: &[u8],
            ) -> Result<(), crate::platform::storage::Error> {
                panic!("recovery must not write flash")
            }
        }
        assert_eq!(
            AppConfig::load_lowvoltage(&mut ReadOnlyStorage),
            LowVoltageConfig {
                enabled: false,
                sleep_mv: 3400,
                wake_mv: 3600,
                interval_seconds: 60
            }
        );
    }

    #[test]
    fn tier_roundtrips_validates_and_unsets() {
        let mut app = AppConfig::generated_defaults([7; 32]);
        assert_eq!(app.tier(), 0);
        for tier in 0..=10 {
            app.set_tier(tier).unwrap();
            let encoded = encode_config_text(&StoredAppConfig::from_app_config(&app));
            assert_eq!(
                decode_config_text(&encoded, &defaults()).unwrap().tier,
                tier
            );
        }
        assert!(app.set_tier(11).is_err());
        assert_eq!(app.tier(), 10);
        assert!(decode_config_text(b"version=1\ntier=11\n", &defaults()).is_none());
    }

    fn network_defaults(text: &str) -> StoredAppConfig {
        StoredAppConfig::with_defaults_text(PrivateKey::Seed([7; 32]), text).unwrap()
    }

    #[test]
    fn every_profile_is_valid() {
        extern crate std;
        let profiles = concat!(env!("CARGO_MANIFEST_DIR"), "/../../profiles");
        for file in std::fs::read_dir(profiles).unwrap() {
            let path = file.unwrap().path();
            // Has MQTT settings, which not every build knows. Other tests use it.
            if path.ends_with("defaults.conf") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            StoredAppConfig::with_defaults_text(PrivateKey::Seed([1; 32]), &text)
                .unwrap_or_else(|| panic!("{}", path.display()));
        }
    }

    #[cfg(not(terp_profile))]
    #[test]
    fn only_a_new_repeater_gets_the_dutch_regions() {
        struct Disk(Option<Vec<u8>>);
        impl crate::platform::Storage for Disk {
            fn read(
                &mut self,
                _: &str,
                buffer: &mut [u8],
            ) -> Result<usize, crate::platform::storage::Error> {
                let file = self
                    .0
                    .as_ref()
                    .ok_or(crate::platform::storage::Error::NotFound)?;
                buffer[..file.len()].copy_from_slice(file);
                Ok(file.len())
            }
            fn write_atomic(
                &mut self,
                _: &str,
                data: &[u8],
            ) -> Result<(), crate::platform::storage::Error> {
                self.0 = Some(data.to_vec());
                Ok(())
            }
        }
        let start = |disk: &mut Disk| {
            AppConfig::load_or_create(disk, AppConfig::generated_defaults([7; 32]))
        };

        let mut disk = Disk(None);
        let mut config = start(&mut disk);
        assert_eq!(
            config.regions.default_region().unwrap().display_name(),
            "nl"
        );
        assert!(
            !config
                .regions
                .find_by_name_prefix("*")
                .unwrap()
                .allows_flood()
        );
        // They can be removed, and stay away.
        config.set_default_region(None).unwrap();
        config.remove_region("bx").unwrap();
        config.save(&mut disk).unwrap();
        let config = start(&mut disk);
        assert!(config.regions.default_region().is_none());
        assert!(config.regions.find_by_name_prefix("bx").is_none());
        assert!(config.regions.find_by_name_prefix("eu").is_some());

        let mut existing = Disk(Some(encode_config_text(&network_defaults(
            "radio.spreading_factor=8\n",
        ))));
        let before = existing.0.clone();
        start(&mut existing);
        assert_eq!(existing.0, before);
    }

    #[cfg(not(terp_profile))]
    #[test]
    fn reapply_profile_without_selected_profile_leaves_config_unchanged() {
        let mut config = AppConfig::generated_defaults([9; 32]);
        config.set_ntp("custom.example.org").unwrap();
        let before = config.export_config(false);
        assert_eq!(config.reapply_profile(), Err(ConfigError::NoProfile));
        assert_eq!(config.export_config(false), before);
    }

    #[cfg(terp_profile)]
    #[test]
    fn reapply_profile_preserves_identity_name_and_extra_entries() {
        let mut config = AppConfig::generated_defaults([9; 32]);
        config.set_node_name("Custom repeater").unwrap();
        config.set_ntp("custom.example.org").unwrap();
        config.put_region("custom").unwrap();
        config.set_acl(&"03".repeat(32), "admin").unwrap();
        let private_key = config.private_key;
        let label = config.identity_label;
        config.reapply_profile().unwrap();
        assert_eq!(config.private_key, private_key);
        assert_eq!(config.identity_label, label);
        assert!(config.regions.find_by_name_prefix("custom").is_some());
        assert_eq!(
            config.acl.role(&[3; 32]),
            Some(super::super::acl::Role::Admin)
        );
        let expected = decode_config_layer(
            super::super::PROFILE_CONFIG.as_bytes(),
            &decode_config_text(b"ntp=custom.example.org\n", &defaults()).unwrap(),
            ConfigSource::Profile,
        )
        .unwrap();
        // A name is only replaced if the selected profile specifies one.
        if !super::super::PROFILE_CONFIG
            .lines()
            .any(|line| line.trim().starts_with("node.name="))
        {
            assert_eq!(config.node_name, "Custom repeater");
        }
        assert_eq!(config.ntp, expected.ntp);
    }

    #[test]
    fn reapply_profile_overlays_only_profile_settings() {
        let current = decode_config_text(
            b"node.name=Custom\nntp=custom.example.org\nrepeat=off\nregion.custom=true\nregion.home=false\n",
            &network_defaults(""),
        ).unwrap();
        let updated = current
            .apply_profile_text("ntp=profile.example.org\nregion.home=true\nregion.default=home\n")
            .unwrap();
        assert_eq!(updated.ntp, "profile.example.org");
        assert!(!updated.repeat_enabled);
        assert_eq!(updated.node_name, "Custom");
        assert!(
            updated
                .regions
                .find_by_name_prefix("custom")
                .unwrap()
                .allows_flood()
        );
        assert!(
            updated
                .regions
                .find_by_name_prefix("home")
                .unwrap()
                .allows_flood()
        );
        assert_eq!(
            updated.regions.default_region().unwrap().display_name(),
            "home"
        );
        assert_eq!(updated.private_key, current.private_key);
        let saved = encode_config_text(&updated);
        let reloaded = decode_config_text(&saved, &network_defaults("")).unwrap();
        let reloaded_text = String::from_utf8(encode_config_text(&reloaded)).unwrap();
        let saved_text = String::from_utf8(saved).unwrap();
        let mut reloaded_lines: Vec<_> = reloaded_text.lines().collect();
        let mut saved_lines: Vec<_> = saved_text.lines().collect();
        reloaded_lines.sort_unstable();
        saved_lines.sort_unstable();
        assert_eq!(reloaded_lines, saved_lines);
    }

    #[test]
    fn full_config_preserves_values_and_merges_profile_collections() {
        let original = network_defaults(
            "region.default=home\nregion.home=true\nregion.*=false\nacl.0101010101010101010101010101010101010101010101010101010101010101=admin\n",
        );
        let saved = encode_config_text(&original);
        let mut updated = network_defaults(
            "node.name=Changed\nowner.info=Changed\nntp=time.example.org\nwifi.ssid=Changed\nwifi.pass=ChangedPassword\nwifi.telnet=true\nrepeat=off\nregion.default=away\nregion.away=true\nregion.*=true\nacl.0202020202020202020202020202020202020202020202020202020202020202=deny\n",
        );
        updated.multi_acks = !original.multi_acks;
        updated.flood_max_unscoped_hops = original.flood_max_unscoped_hops + 1;
        #[cfg(feature = "mqtt")]
        {
            updated.mqtt[0].host = String::from("changed.example.org");
            updated.mqtt[0].password = String::from("changed");
        }
        let loaded = decode_config_text(&saved, &updated).expect("valid config");
        let mut expected = original.clone();
        expected
            .regions
            .set_region_from_config("away", true)
            .unwrap();
        expected.acl.set(&"02".repeat(32), "deny").unwrap();
        let loaded_text = String::from_utf8(encode_config_text(&loaded)).unwrap();
        let expected_text = String::from_utf8(encode_config_text(&expected)).unwrap();
        let mut loaded_lines: Vec<_> = loaded_text.lines().collect();
        let mut expected_lines: Vec<_> = expected_text.lines().collect();
        loaded_lines.sort_unstable();
        expected_lines.sort_unstable();
        assert_eq!(loaded_lines, expected_lines);
    }

    #[test]
    fn missing_options_use_defaults_and_are_included_in_next_save() {
        let image = network_defaults("ntp=time.example.org\nwifi.ssid=Profile\n");
        let loaded = decode_config_text(b"version=1\nnode.name=Device\n", &image)
            .expect("valid sparse config");
        assert_eq!(loaded.ntp, "time.example.org");
        assert_eq!(loaded.wifi.ssid, "Profile");
        let saved = encode_config_text(&loaded);
        let text = core::str::from_utf8(&saved).unwrap();
        assert!(text.contains("ntp=time.example.org\n"));
        assert!(text.contains("wifi.ssid=Profile\n"));
        let updated = network_defaults("ntp=changed.example.org\nwifi.ssid=Changed\n");
        let reloaded = decode_config_text(&saved, &updated).unwrap();
        assert_eq!(reloaded.ntp, loaded.ntp);
        assert_eq!(reloaded.wifi.ssid, loaded.wifi.ssid);
    }

    #[test]
    fn embedded_defaults_and_selected_profile_are_valid() {
        #[cfg(terp_profile)]
        let profile = include_str!(env!("TERP_PROFILE_PATH"));
        #[cfg(not(terp_profile))]
        let profile = "";
        assert!(StoredAppConfig::with_defaults_text(PrivateKey::Seed([7; 32]), profile).is_some());
    }

    #[test]
    fn advert_interval_clamps_minutes_and_preserves_off() {
        let image = network_defaults("");
        for (minutes, expected) in [
            (0, 0),
            (1, 60),
            (59, 60),
            (60, 60),
            (61, 61),
            (u32::MAX, u32::MAX),
        ] {
            let text = alloc::format!("advert.interval={minutes}\n");
            let stored = decode_config_text(text.as_bytes(), &image).unwrap();
            assert_eq!(stored.advert_interval_minutes, expected);
            assert_eq!(network_defaults(&text).advert_interval_minutes, expected);
            let mut app = AppConfig::from_stored(image.clone(), "test");
            app.set_advert_interval_minutes(minutes);
            assert_eq!(app.advert_interval_minutes(), expected);
            let saved = encode_config_text(&StoredAppConfig::from_app_config(&app));
            assert_eq!(
                decode_config_text(&saved, &image)
                    .unwrap()
                    .advert_interval_minutes,
                expected
            );
        }
    }

    #[test]
    fn advert_interval_defaults_and_round_trip() {
        let image = network_defaults("");
        assert_eq!(image.advert_interval_minutes, 240);
        assert_eq!(
            decode_config_text(b"version=1\n", &image)
                .unwrap()
                .advert_interval_minutes,
            240
        );
        let device = decode_config_text(b"advert.interval=60\n", &image).unwrap();
        let saved = encode_config_text(&device);
        assert!(
            core::str::from_utf8(&saved)
                .unwrap()
                .contains("advert.interval=60\n")
        );
        let loaded = decode_config_text(&saved, &image).unwrap();
        assert_eq!(loaded.advert_interval_minutes, 60);
        let full = encode_full_config_text_redacted(&loaded, false);
        assert!(
            core::str::from_utf8(&full)
                .unwrap()
                .contains("advert.interval=60\n")
        );
        for value in ["-1", "1.5", "4294967296", "invalid"] {
            let text = alloc::format!("advert.interval={value}\n");
            assert!(decode_config_text(text.as_bytes(), &image).is_none());
        }
        let mut app = AppConfig::from_stored(loaded, "test");
        app.set_advert_interval_minutes(0);
        assert_eq!(app.advert_interval_minutes(), 0);
        app.unset("advert.interval").unwrap();
        assert_eq!(
            app.advert_interval_minutes(),
            defaults().advert_interval_minutes
        );
    }

    #[test]
    fn flood_advert_interval_preserves_whole_hours_and_off() {
        let image = network_defaults("");
        for (hours, expected) in [
            (0, 0),
            (1, 1),
            (59, 59),
            (60, 60),
            (61, 61),
            (u32::MAX, u32::MAX),
        ] {
            let text = alloc::format!("flood.advert.interval={hours}\n");
            let stored = decode_config_text(text.as_bytes(), &image).unwrap();
            assert_eq!(stored.flood_advert_interval_hours, expected);
            assert_eq!(
                network_defaults(&text).flood_advert_interval_hours,
                expected
            );
            let mut app = AppConfig::from_stored(image.clone(), "test");
            app.set_flood_advert_interval_hours(hours);
            assert_eq!(app.flood_advert_interval_hours(), expected);
            let saved = encode_config_text(&StoredAppConfig::from_app_config(&app));
            assert_eq!(
                decode_config_text(&saved, &image)
                    .unwrap()
                    .flood_advert_interval_hours,
                expected
            );
        }
    }

    #[test]
    fn flood_advert_interval_defaults_and_round_trip() {
        let image = network_defaults("");
        assert_eq!(image.flood_advert_interval_hours, 47);
        assert_eq!(
            decode_config_text(b"version=1\n", &image)
                .unwrap()
                .flood_advert_interval_hours,
            47
        );
        let device = decode_config_text(b"flood.advert.interval=1\n", &image).unwrap();
        let saved = encode_config_text(&device);
        assert!(
            core::str::from_utf8(&saved)
                .unwrap()
                .contains("flood.advert.interval=1\n")
        );
        let loaded = decode_config_text(&saved, &image).unwrap();
        assert_eq!(loaded.flood_advert_interval_hours, 1);
        let full = encode_full_config_text_redacted(&loaded, false);
        assert!(
            core::str::from_utf8(&full)
                .unwrap()
                .contains("flood.advert.interval=1\n")
        );
        for value in ["-1", "1.5", "4294967296", "invalid"] {
            let text = alloc::format!("flood.advert.interval={value}\n");
            assert!(decode_config_text(text.as_bytes(), &image).is_none());
        }
        let mut app = AppConfig::from_stored(loaded, "test");
        app.set_flood_advert_interval_hours(0);
        assert_eq!(app.flood_advert_interval_hours(), 0);
        app.unset("flood.advert.interval").unwrap();
        assert_eq!(
            app.flood_advert_interval_hours(),
            defaults().flood_advert_interval_hours
        );
    }

    #[test]
    fn gps_is_off_until_set_and_survives_saving() {
        let image = network_defaults("");
        assert!(!image.gps_enabled);
        let on = decode_config_text(b"gps=on\n", &image).unwrap();
        let saved = encode_config_text(&on);
        assert!(decode_config_text(&saved, &image).unwrap().gps_enabled);
    }

    #[test]
    fn sensor_interval_defaults_and_round_trip() {
        let image = network_defaults("");
        assert_eq!(image.sensor_interval_minutes, 10);
        assert_eq!(
            decode_config_text(b"version=1\n", &image)
                .unwrap()
                .sensor_interval_minutes,
            10
        );
        for minutes in [0, 1, 60, u32::MAX] {
            let text = alloc::format!("sensor.interval={minutes}\n");
            let profile = network_defaults(&text);
            assert_eq!(profile.sensor_interval_minutes, minutes);
            let stored = decode_config_text(text.as_bytes(), &image).unwrap();
            let saved = encode_config_text(&stored);
            assert_eq!(
                decode_config_text(&saved, &image)
                    .unwrap()
                    .sensor_interval_minutes,
                minutes
            );
        }
        let device = decode_config_text(b"sensor.interval=5\n", &image).unwrap();
        let saved = encode_config_text(&device);
        assert!(
            core::str::from_utf8(&saved)
                .unwrap()
                .contains("sensor.interval=5\n")
        );
        let loaded = decode_config_text(&saved, &image).unwrap();
        assert_eq!(loaded.sensor_interval_minutes, 5);
        let full = encode_full_config_text_redacted(&loaded, false);
        assert!(
            core::str::from_utf8(&full)
                .unwrap()
                .contains("sensor.interval=5\n")
        );
        for value in ["-1", "1.5", "4294967296", "invalid"] {
            let text = alloc::format!("sensor.interval={value}\n");
            assert!(decode_config_text(text.as_bytes(), &image).is_none());
        }
        let mut app = AppConfig::from_stored(loaded, "test");
        app.set_sensor_interval_minutes(0);
        assert_eq!(app.sensor_interval_minutes(), 0);
        app.unset("sensor.interval").unwrap();
        assert_eq!(
            app.sensor_interval_minutes(),
            defaults().sensor_interval_minutes
        );
    }

    #[test]
    fn repeat_defaults_round_trips_and_resets() {
        let image = network_defaults("");
        assert!(image.repeat_enabled);
        assert!(
            decode_config_text(b"version=1\n", &image)
                .unwrap()
                .repeat_enabled
        );
        for enabled in [false, true] {
            let mut app = AppConfig::from_stored(image.clone(), "test");
            app.set_repeat_enabled(enabled);
            assert_eq!(app.repeat_enabled(), enabled);
            let stored = StoredAppConfig::from_app_config(&app);
            let saved = encode_config_text(&stored);
            assert_eq!(
                decode_config_text(&saved, &image).unwrap().repeat_enabled,
                enabled
            );
            let full = encode_full_config_text_redacted(&stored, false);
            assert!(
                core::str::from_utf8(&full)
                    .unwrap()
                    .contains(&alloc::format!("repeat={}\n", repeat_text(enabled)))
            );
            app.unset("repeat").unwrap();
            assert_eq!(app.repeat_enabled(), defaults().repeat_enabled);
        }
        let disabled_image = network_defaults("repeat=off\n");
        assert!(!disabled_image.repeat_enabled);
        // A saved override must survive a change to the image default.
        let enabled = decode_config_text(b"repeat=on\n", &disabled_image).unwrap();
        let saved = encode_config_text(&enabled);
        assert!(
            decode_config_text(&saved, &disabled_image)
                .unwrap()
                .repeat_enabled
        );
        for invalid in ["", "of", "OFF", "enabled", "typo"] {
            assert_eq!(parse_repeat(invalid), None);
            let text = alloc::format!("repeat={invalid}\n");
            assert!(decode_config_text(text.as_bytes(), &image).is_none());
        }
    }

    #[test]
    fn delta_export_compares_profile_defaults_and_redacts_changed_secrets() {
        let image = network_defaults(
            "node.name=Profile repeater\nflood.max.advert=7\nremote.password=profile-secret\nwifi.pass=profile-wifi\n",
        );
        let unchanged = encode_config_delta(&image, &image);
        assert_eq!(
            core::str::from_utf8(&unchanged).unwrap(),
            "# Terp app.conf\nversion=1\n"
        );
        let device = decode_config_text(
            b"node.name=My repeater\nflood.max.advert=3\nremote.password=device-secret\nwifi.pass=device-wifi\n",
            &image,
        ).unwrap();
        let delta = encode_config_delta(&device, &image);
        let delta = core::str::from_utf8(&delta).unwrap();
        assert!(delta.contains("node.name=My repeater\n"));
        // The base default still counts as a change when the profile differs.
        assert!(delta.contains("flood.max.advert=3\n"));
        assert!(delta.contains("remote.password=<redacted>\n"));
        assert!(delta.contains("wifi.pass=<redacted>\n"));
        assert!(!delta.contains("device-secret"));
        assert!(!delta.contains("device-wifi"));
        assert!(!delta.contains("identity.seed="));
        assert!(!delta.contains("identity.expanded="));
        assert!(!delta.contains("radio.frequency_hz="));
        // Saving still preserves identity and secrets for an exact reload.
        let saved = encode_config_text(&device);
        let loaded = decode_config_text(&saved, &image).unwrap();
        assert_eq!(loaded.private_key, device.private_key);
        assert_eq!(loaded.remote_cli_password, device.remote_cli_password);
        assert_eq!(loaded.wifi.password, device.wifi.password);
    }

    #[cfg(feature = "mqtt")]
    #[test]
    fn delta_export_redacts_only_changed_mqtt_passwords() {
        let image = network_defaults("mqtt.1.password=profile-secret\n");
        let device = decode_config_text(b"mqtt.1.password=device-secret\n", &image).unwrap();
        let delta = encode_config_delta(&device, &image);
        let delta = core::str::from_utf8(&delta).unwrap();
        assert!(delta.contains("mqtt.1.password=<redacted>\n"));
        assert!(!delta.contains("device-secret"));
        assert!(!delta.contains("mqtt.2.password="));
        let cleared = decode_config_text(b"mqtt.1.password=\n", &image).unwrap();
        let delta = encode_config_delta(&cleared, &image);
        assert!(
            core::str::from_utf8(&delta)
                .unwrap()
                .contains("mqtt.1.password=\n")
        );
    }

    #[test]
    fn delta_export_tracks_changes_to_image_defaults() {
        let image = network_defaults("flood.max.unscoped=4\nflood.max.advert=2\n");
        let device =
            decode_config_text(b"flood.max.unscoped=4\nflood.max.advert=1\n", &image).unwrap();
        let saved = encode_config_delta(&device, &image);
        let text = core::str::from_utf8(&saved).unwrap();
        assert!(!text.contains("flood.max.unscoped="));
        assert!(text.contains("flood.max.advert=1"));

        let updated = network_defaults("flood.max.unscoped=3\nflood.max.advert=2\n");
        let loaded = decode_config_text(&saved, &updated).unwrap();
        assert_eq!(loaded.flood_max_unscoped_hops, 3);
        assert_eq!(loaded.flood_max_advert_hops, 1);

        let matching = network_defaults("flood.max.unscoped=3\nflood.max.advert=1\n");
        let saved = encode_config_delta(&loaded, &matching);
        assert!(!core::str::from_utf8(&saved).unwrap().contains("flood.max."));
    }

    #[test]
    fn region_delta_export_is_additive_and_omits_unchanged_values() {
        let image = network_defaults(
            "region.default=northeast\nregion.northeast=true\nregion.other=true\n",
        );
        let device =
            decode_config_text(b"region.local=true\nregion.northeast=false\n", &image).unwrap();
        let saved = encode_config_delta(&device, &image);
        let text = core::str::from_utf8(&saved).unwrap();
        assert!(text.contains("region.northeast=false\n"));
        assert!(text.contains("region.local=true\n"));
        assert!(!text.contains("region.other="));
        assert!(!text.contains("region.default="));

        let updated = network_defaults(
            "region.default=northeast\nregion.northeast=true\nregion.other=false\nregion.new=true\n",
        );
        let loaded = decode_config_text(&saved, &updated).unwrap();
        let allowed = |name| {
            loaded
                .regions
                .find_by_name_prefix(name)
                .map(|region| region.allows_flood())
        };
        assert_eq!(allowed("northeast"), Some(false));
        assert_eq!(allowed("local"), Some(true));
        assert_eq!(allowed("other"), Some(false));
        assert_eq!(allowed("new"), Some(true));
        assert_eq!(
            loaded.regions.default_region().unwrap().display_name(),
            "northeast"
        );
    }

    #[test]
    fn profile_parser_rejects_invalid_settings_and_device_keys() {
        for text in [
            String::from("typo=1"),
            String::from("radio.spreading_factor=99"),
            String::from("region.northeast=invalid"),
            alloc::format!("identity.seed={}", "00".repeat(32)),
        ] {
            assert!(
                StoredAppConfig::with_defaults_text(PrivateKey::Seed([7; 32]), &text).is_none()
            );
        }
    }

    #[test]
    fn lora_settings_accept_only_supported_values() {
        for factor in 0..=u8::MAX {
            assert_eq!(
                SpreadingFactor::from_factor(factor).map(SpreadingFactor::factor),
                (5..=12).contains(&factor).then_some(factor)
            );
        }
        for denominator in 0..=u8::MAX {
            assert_eq!(
                CodingRate::from_denominator(denominator).map(CodingRate::denominator),
                (5..=8).contains(&denominator).then_some(denominator)
            );
        }
        for bandwidth in Bandwidth::ALL {
            assert_eq!(Bandwidth::from_hz(bandwidth.hz()), Some(bandwidth));
        }
        for (hz, bandwidth) in [
            (7_800, Bandwidth::Khz7_8),
            (10_417, Bandwidth::Khz10_4),
            (15_625, Bandwidth::Khz15_6),
            (20_800, Bandwidth::Khz20_8),
            (41_700, Bandwidth::Khz41_7),
        ] {
            assert_eq!(Bandwidth::from_hz(hz), Some(bandwidth));
        }
        for hz in [0, 7_000, 100_000, 510_000] {
            assert_eq!(Bandwidth::from_hz(hz), None);
        }
    }

    #[test]
    fn rx_gain_defaults_round_trips_and_resets() {
        let image = network_defaults("");
        assert!(image.radio.rx_boost);
        assert!(
            decode_config_text(b"version=1\n", &image)
                .unwrap()
                .radio
                .rx_boost
        );
        for enabled in [false, true] {
            let text = alloc::format!("radio.rxgain={enabled}\n");
            assert_eq!(network_defaults(&text).radio.rx_boost, enabled);
            let stored = decode_config_text(text.as_bytes(), &image).unwrap();
            let saved = encode_config_text(&stored);
            assert_eq!(
                decode_config_text(&saved, &image).unwrap().radio.rx_boost,
                enabled
            );
            let full = encode_full_config_text_redacted(&stored, false);
            assert!(core::str::from_utf8(&full).unwrap().contains(&text));
        }
        for value in ["on", "off", "1", "0", "invalid", ""] {
            let text = alloc::format!("radio.rxgain={value}\n");
            assert!(decode_config_text(text.as_bytes(), &image).is_none());
        }
        let mut app = AppConfig::from_stored(image, "test");
        app.set_rx_boost(false);
        assert!(!app.radio().rx_boost);
        let saved = encode_config_text(&StoredAppConfig::from_app_config(&app));
        assert!(
            core::str::from_utf8(&saved)
                .unwrap()
                .contains("radio.rxgain=false\n")
        );
        app.unset("radio.rxgain").unwrap();
        assert_eq!(app.radio().rx_boost, defaults().radio.rx_boost);
    }

    #[test]
    fn fem_gain_settings_round_trip_and_reset_independently() {
        let image = network_defaults("");
        assert!(image.radio.fem_rx_gain && image.radio.fem_tx_gain);

        let text = b"radio.fem.rxgain=false\nradio.fem.txgain=false\n";
        let stored = decode_config_text(text, &image).unwrap();
        let saved = encode_config_text(&stored);
        let restored = decode_config_text(&saved, &image).unwrap();
        assert_eq!(restored.radio, stored.radio);
        assert!(!restored.radio.fem_rx_gain && !restored.radio.fem_tx_gain);

        let mut app = AppConfig::from_stored(restored, "test");
        app.unset("radio.fem.rxgain").unwrap();
        assert!(app.radio().fem_rx_gain);
        assert!(!app.radio().fem_tx_gain);
        app.unset("radio.fem.txgain").unwrap();
        assert!(app.radio().fem_tx_gain);
    }

    #[test]
    fn radio_settings_load_named_bandwidths_and_reject_others() {
        let radio = RadioConfig {
            receive_frequency_hz: 869_618_000,
            spreading_factor: SpreadingFactor::Sf8,
            bandwidth: Bandwidth::Khz62_5,
            coding_rate: CodingRate::Cr4_8,
            transmit_power_dbm: 14,
            rx_boost: true,
            rx_sleep: false,
            fem_rx_gain: true,
            fem_tx_gain: true,
        };
        let image = network_defaults(include_str!("../../../../profiles/uk.conf"));
        assert_eq!(image.radio, radio);
        // A 36.25-symbol preamble and 32 payload symbols of 4.096 ms each.
        assert_eq!(radio.packet_airtime_ms(10), 280);
        // The official firmware shortens the preamble above spreading factor 8.
        let slow = RadioConfig {
            spreading_factor: SpreadingFactor::Sf9,
            ..radio
        };
        assert_eq!((radio.preamble_length(), slow.preamble_length()), (32, 16));
        // 16 symbols fewer.
        assert_eq!(radio.airtime_with_preamble_ms(10, SHORT_PREAMBLE), 215);
        assert_eq!(
            RadioConfig {
                coding_rate: CodingRate::Cr4_6,
                ..radio
            }
            .packet_airtime_ms(10),
            255
        );

        // Earlier firmware saved the bandwidth as typed, such as 7.8 kHz.
        let device = decode_config_text(b"radio.bandwidth_hz=7800\n", &image).unwrap();
        assert_eq!(device.radio.bandwidth, Bandwidth::Khz7_8);
        let saved = encode_config_text(&device);
        assert!(
            core::str::from_utf8(&saved)
                .unwrap()
                .contains("radio.bandwidth_hz=7810\n")
        );
        for text in [
            "radio.bandwidth_hz=100000\n",
            "radio.spreading_factor=13\n",
            "radio.coding_rate=4\n",
        ] {
            assert!(
                decode_config_text(text.as_bytes(), &image).is_none(),
                "{text}"
            );
        }
    }

    /// Every repeater had `firmware.ident` and `mailbox` once. Its other settings stay.
    #[test]
    fn a_saved_setting_that_is_gone_is_left_out() {
        let saved = b"version=1\nfirmware.ident=official\nmailbox=00ff\nnode.name=Tower\n";
        let config = decode_config_text(saved, &defaults()).unwrap();
        assert_eq!(config.node_name, "Tower");
        let text = encode_config_text(&config);
        let text = core::str::from_utf8(&text).unwrap();
        assert!(!text.contains("firmware.ident") && !text.contains("mailbox"));
    }

    #[test]
    fn multi_acks_defaults_persist_and_reset() {
        let mut config = AppConfig::generated_defaults([7; 32]);
        assert!(!config.multi_acks());
        assert!(
            !decode_config_text(b"version=1\n", &defaults())
                .unwrap()
                .multi_acks
        );
        config.set_multi_acks(true);
        let stored = StoredAppConfig::from_app_config(&config);
        let encoded = encode_config_text(&stored);
        let decoded = decode_config_text(&encoded, &defaults()).unwrap();
        assert!(AppConfig::from_stored(decoded, "storage").multi_acks());
        config.unset("multi.acks").unwrap();
        assert!(!config.multi_acks());
        assert!(
            core::str::from_utf8(&encode_config_text(&StoredAppConfig::from_app_config(
                &config
            )))
            .unwrap()
            .contains("multi.acks=0\n")
        );
        for invalid in ["2", "-1", "on", "true"] {
            assert!(
                decode_config_text(
                    alloc::format!("version=1\nmulti.acks={}\n", invalid).as_bytes(),
                    &defaults()
                )
                .is_none()
            );
        }
    }

    #[test]
    fn tx_preamble_defaults_persists_and_resets() {
        let mut config = AppConfig::from_stored(defaults(), "test");
        assert_eq!(config.tx_preamble(), TxPreamble::Official);
        let old = decode_config_text(b"version=1\n", &defaults()).unwrap();
        assert_eq!(old.tx_preamble, TxPreamble::Official);
        for mode in [TxPreamble::Short, TxPreamble::Busy] {
            config.set_tx_preamble(mode);
            let saved = encode_config_text(&StoredAppConfig::from_app_config(&config));
            let decoded = decode_config_text(&saved, &defaults()).unwrap();
            assert_eq!(
                AppConfig::from_stored(decoded, "storage").tx_preamble(),
                mode
            );
        }
        config.unset("radio.preamble").unwrap();
        assert_eq!(config.tx_preamble(), TxPreamble::Official);
        assert!(decode_config_text(b"version=1\nradio.preamble=8\n", &defaults()).is_none());
    }

    #[test]
    fn advert_limit_defaults_persists_and_resets() {
        let mut config = AppConfig::from_stored(defaults(), "test");
        assert!(config.advert_limit_drops());
        // Settings saved before there was one.
        let old = decode_config_text(b"version=1\n", &defaults()).unwrap();
        assert!(old.advert_limit_drops);
        config.set_advert_limit_drops(false);
        let saved = encode_config_text(&StoredAppConfig::from_app_config(&config));
        let decoded = decode_config_text(&saved, &defaults()).unwrap();
        assert!(!AppConfig::from_stored(decoded, "storage").advert_limit_drops());
        config.unset("advert.limit").unwrap();
        assert!(config.advert_limit_drops());
        assert!(decode_config_text(b"version=1\nadvert.limit=off\n", &defaults()).is_none());
    }

    #[test]
    fn channel_filter_persists_and_resets() {
        let mut config = AppConfig::from_stored(defaults(), "test");
        let filter = config.channel_filter_mut();
        filter.malformed = !filter.malformed;
        filter.age_minutes = 90;
        filter.watch("#test").unwrap();
        assert_eq!(filter.block_list(), "Public", "blocked by default");
        assert!(filter.unblock("Public"));
        let saved = encode_config_text(&StoredAppConfig::from_app_config(&config));
        let decoded = decode_config_text(&saved, &defaults()).unwrap();
        assert_eq!(
            AppConfig::from_stored(decoded, "storage").channel_filter(),
            config.channel_filter()
        );
        assert_eq!(config.direct_rate(), DirectLimit::Auto);
        config.set_direct_rate(DirectLimit::Fixed(super::super::direct_limit::DirectRate {
            limit: 3,
            seconds: 600,
        }));
        *config.dc_gate_mut() = GateSettings {
            on: !defaults().dc_gate.on,
            threshold: 9,
            hysteresis: 0,
        };
        config.set_clock_mesh(!defaults().clock_mesh);
        config.set_rx_sleep(!defaults().radio.rx_sleep);
        config
            .set_battery_gate(BatteryGate {
                on: !defaults().battery_gate.on,
                cut_mv: 3300,
                resume_mv: 3500,
            })
            .unwrap();
        *config.delivery_mut() = DeliverySettings {
            resend: !defaults().delivery.resend,
            resend_floods: !defaults().delivery.resend_floods,
            skip: !defaults().delivery.skip,
        };
        let saved = encode_config_text(&StoredAppConfig::from_app_config(&config));
        assert!(
            core::str::from_utf8(&saved)
                .unwrap()
                .contains("filter.rate=02 3 600\n")
        );
        let decoded = decode_config_text(&saved, &defaults()).unwrap();
        let stored = AppConfig::from_stored(decoded, "storage");
        assert_eq!(stored.direct_rate(), config.direct_rate());
        assert_eq!(stored.dc_gate(), config.dc_gate());
        assert_eq!(stored.delivery(), config.delivery());
        for setting in [
            "filter.malformed",
            "filter.age",
            "filter.watch",
            "filter.block",
            "filter.rate",
            "dc.gate",
            "dc.gate.thresh",
            "dc.gate.hyst",
            "radio.rxps",
            "bat.gate",
            "bat.gate.cut",
            "bat.gate.resume",
            "clock.mesh",
            "direct.resend",
            "flood.resend",
            "flood.skip",
        ] {
            config.unset(setting).unwrap();
        }
        assert_eq!(config.dc_gate(), defaults().dc_gate);
        assert_eq!(config.delivery(), defaults().delivery);
        assert_eq!(config.channel_filter(), &defaults().channel_filter);
        assert_eq!(config.direct_rate(), defaults().direct_rate);
        for bad in [
            "filter.age=0",
            "filter.age=10081",
            "filter.malformed=1",
            "filter.watch=test",
            "filter.block=test",
            "filter.rate=05 5 60",
            "filter.rate=02 5 0",
            "filter.rate=05 auto",
            "dc.gate=1",
            "radio.rxps=1",
            "bat.gate=1",
            "bat.gate.cut=1999",
            "bat.gate.cut=3600",
            "bat.gate.resume=30001",
            "clock.mesh=1",
            "direct.resend=1",
            "flood.resend=1",
            "flood.skip=yes",
            "dc.gate.thresh=0",
            "dc.gate.thresh=101",
            "dc.gate.hyst=51",
        ] {
            let text = format!("version=1\n{bad}\n");
            assert!(
                decode_config_text(text.as_bytes(), &defaults()).is_none(),
                "{bad}"
            );
        }
    }

    #[test]
    fn loop_detection_defaults_round_trips_and_resets() {
        let mut config = AppConfig::generated_defaults([7; 32]);
        assert_eq!(config.loop_detection(), LoopDetection::Minimal);
        let legacy = decode_config_text(b"version=1\n", &defaults()).unwrap();
        assert_eq!(legacy.loop_detection, LoopDetection::Minimal);
        for mode in [
            LoopDetection::Off,
            LoopDetection::Minimal,
            LoopDetection::Moderate,
            LoopDetection::Strict,
        ] {
            config.set_loop_detection(mode);
            let stored = StoredAppConfig::from_app_config(&config);
            let encoded = encode_config_text(&stored);
            let decoded = decode_config_text(&encoded, &defaults()).unwrap();
            assert_eq!(
                AppConfig::from_stored(decoded, "storage").loop_detection(),
                mode
            );
        }
        config.unset("loop.detect").unwrap();
        assert_eq!(config.loop_detection(), LoopDetection::Minimal);
        let encoded = encode_config_text(&StoredAppConfig::from_app_config(&config));
        assert!(
            core::str::from_utf8(&encoded)
                .unwrap()
                .contains("loop.detect=minimal\n")
        );
        assert!(decode_config_text(b"version=1\nloop.detect=unknown\n", &defaults()).is_none());
    }

    #[test]
    fn owner_info_round_trips_and_clears() {
        let mut config = AppConfig::generated_defaults([7; 32]);
        assert_eq!(config.owner_info(), "");
        config.set_owner_info("Alice|alice@example.org|Back\\yard");
        let stored = StoredAppConfig::from_app_config(&config);
        let encoded = encode_config_text(&stored);
        let decoded = decode_config_text(&encoded, &defaults()).unwrap();
        let reloaded = AppConfig::from_stored(decoded, "storage");
        assert_eq!(
            reloaded.owner_info(),
            "Alice\nalice@example.org\nBack\\yard"
        );
        config.unset("owner.info").unwrap();
        let encoded = encode_config_text(&StoredAppConfig::from_app_config(&config));
        assert!(
            core::str::from_utf8(&encoded)
                .unwrap()
                .contains("owner.info=\n")
        );
        assert_eq!(
            decode_config_text(&encoded, &defaults())
                .unwrap()
                .owner_info,
            ""
        );
    }

    #[test]
    fn owner_info_limits_bytes_without_splitting_utf8() {
        assert_eq!(fit_owner_info(&"x".repeat(120)).len(), 119);
        assert_eq!(fit_owner_info(&("x".repeat(118) + "é")), "x".repeat(118));
        assert_eq!(fit_owner_info(&("x".repeat(117) + "é")).len(), 119);
        assert_eq!(fit_owner_info("Alice\0ignored"), "Alice");
    }

    #[test]
    fn remote_password_is_refused_when_the_app_cannot_send_it() {
        let mut config = AppConfig::generated_defaults([7; 32]);
        // 15 bytes are accepted, whatever characters they are.
        assert!(config.set_remote_cli_password(&"x".repeat(15)).is_ok());
        assert_eq!(config.remote_cli_password(), "x".repeat(15).as_str());
        assert!(
            config
                .set_remote_cli_password(&("é".repeat(7) + "x"))
                .is_ok()
        );
        assert_eq!(config.remote_cli_password().len(), 15);
        // 16 bytes are refused and change nothing; é counts as two bytes.
        for too_long in ["x".repeat(16), "é".repeat(8), "é".repeat(7) + "xy"] {
            assert_eq!(
                config.set_remote_cli_password(&too_long),
                Err(ConfigError::InvalidPassword),
                "{too_long}"
            );
        }
        assert_eq!(config.remote_cli_password().len(), 15);
        // An empty password still falls back to the default one.
        assert!(config.set_remote_cli_password("").is_ok());
        assert_eq!(config.remote_cli_password(), identity::REMOTE_CLI_PASSWORD);
    }

    #[test]
    fn a_stored_remote_password_longer_than_15_bytes_is_kept() {
        let image = network_defaults("");
        let long = "x".repeat(40);
        let text = alloc::format!("remote.password={long}\n");
        let stored = decode_config_text(text.as_bytes(), &image).unwrap();
        assert_eq!(stored.remote_cli_password, long);
        let saved = encode_config_text(&stored);
        assert_eq!(
            decode_config_text(&saved, &image)
                .unwrap()
                .remote_cli_password,
            long
        );
    }

    #[test]
    fn ntp_override_round_trips_and_resets() {
        let mut config = AppConfig::generated_defaults([7; 32]);
        assert_eq!(config.ntp(), "pool.ntp.org");
        for host in ["time.example.net", "192.0.2.1"] {
            config.set_ntp(host).unwrap();
            let stored = StoredAppConfig::from_app_config(&config);
            let encoded = encode_config_text(&stored);
            let decoded = decode_config_text(&encoded, &defaults()).unwrap();
            assert_eq!(decoded.ntp, host);
            assert!(
                core::str::from_utf8(&encode_full_config_text_redacted(&stored, true))
                    .unwrap()
                    .contains(&alloc::format!("ntp={host}\n"))
            );
        }
        for host in [
            "",
            "time.example.net:123",
            "https://time.example.net",
            "a b",
            "a\nb",
        ] {
            assert_eq!(config.set_ntp(host), Err(ConfigError::InvalidNtpHost));
        }
        config.unset("ntp").unwrap();
        assert_eq!(config.ntp(), "pool.ntp.org");
        assert!(
            core::str::from_utf8(&encode_config_text(&StoredAppConfig::from_app_config(
                &config
            )))
            .unwrap()
            .contains("ntp=pool.ntp.org\n")
        );
    }

    #[test]
    fn wifi_config_round_trips_escaped_values() {
        let mut config = defaults();
        config.wifi.ssid = String::from("lab\\network\nwest");
        config.wifi.password = String::from("password\\with\\slashes");
        let encoded = encode_config_text(&config);
        let decoded = decode_config_text(&encoded, &defaults()).expect("valid config");
        assert_eq!(decoded.wifi, config.wifi);
    }

    #[test]
    fn wifi_password_is_redacted_from_effective_config() {
        let mut config = defaults();
        config.wifi.ssid = String::from("lab");
        config.wifi.password = String::from("supersecret");
        let rendered = encode_full_config_text_redacted(&config, true);
        let rendered = core::str::from_utf8(&rendered).expect("UTF-8 config");
        assert!(rendered.contains("wifi.pass=<redacted>"));
        assert!(!rendered.contains("supersecret"));
    }

    #[test]
    fn empty_wifi_password_round_trips() {
        let mut config = defaults();
        config.wifi.ssid = String::from("open-network");
        let encoded = encode_config_text(&config);
        let decoded = decode_config_text(&encoded, &defaults()).expect("valid config");
        assert_eq!(decoded.wifi.password(), "");
    }

    #[test]
    fn local_console_defaults_on_and_preserves_saved_override() {
        let defaults = defaults();
        let legacy = decode_config_text(b"version=1\n", &defaults).unwrap();
        assert!(legacy.console_enabled);

        let mut config = AppConfig::generated_defaults([7; 32]);
        config.set_console_enabled(false);
        let encoded = encode_config_text(&StoredAppConfig::from_app_config(&config));
        assert!(
            !decode_config_text(&encoded, &defaults)
                .unwrap()
                .console_enabled
        );

        config.unset("usb.console").unwrap();
        assert!(config.console_enabled());
    }

    #[test]
    fn wifi_telnet_round_trips() {
        let mut config = defaults();
        config.wifi.telnet = true;
        let encoded = encode_config_text(&config);
        let decoded = decode_config_text(&encoded, &defaults()).expect("valid config");
        assert!(decoded.wifi.telnet());
    }

    #[test]
    fn unset_restores_and_persists_default() {
        let mut config = AppConfig::generated_defaults([7; 32]);
        config.set_wifi_telnet(true);
        config.unset("wifi.telnet").expect("known setting");

        assert!(!config.wifi().telnet());
        let stored = StoredAppConfig::from_app_config(&config);
        let rendered = encode_config_text(&stored);
        let rendered = core::str::from_utf8(&rendered).expect("UTF-8 config");
        assert!(rendered.contains("wifi.telnet=false\n"));
    }

    #[test]
    fn wifi_lengths_are_validated() {
        let mut config = AppConfig::generated_defaults([9; 32]);
        assert!(config.set_wifi_ssid(&"x".repeat(MAX_WIFI_SSID_LEN)).is_ok());
        assert!(
            config
                .set_wifi_ssid(&"x".repeat(MAX_WIFI_SSID_LEN + 1))
                .is_err()
        );
        assert!(config.set_wifi_password("").is_ok());
        assert!(config.set_wifi_password("12345678").is_ok());
        assert!(config.set_wifi_password("short").is_err());
        assert!(
            config
                .set_wifi_password(&"x".repeat(MAX_WIFI_PASSWORD_LEN + 1))
                .is_err()
        );
    }

    #[cfg(feature = "mqtt")]
    #[test]
    fn unset_mqtt_server_restores_all_defaults() {
        let mut config = AppConfig::generated_defaults([11; 32]);
        config.set_mqtt_value(0, "host", "broker.example").unwrap();
        config.set_mqtt_value(0, "port", "2883").unwrap();
        config.set_mqtt_value(0, "password", "secret").unwrap();

        config.unset("mqtt.1").expect("known MQTT server");

        assert_eq!(
            config.mqtt(0),
            AppConfig::generated_defaults([11; 32]).mqtt(0)
        );
        assert!(config.unset("mqtt.0").is_err());
        assert!(config.unset("mqtt.4").is_err());
    }
    fn expanded_key() -> PrivateKey {
        PrivateKey::from_hex("28ad39fefd7fa3e200a9c626eef599e61a2d055c48a8288a4e7e4c4bca3928789c7d6db3506d65dbac7c052aaee4857425210c9bc54030c826e54055983452a5").unwrap()
    }

    #[test]
    fn private_key_formats_round_trip_and_redact() {
        for key in [PrivateKey::Seed([7; 32]), expanded_key()] {
            let stored = StoredAppConfig::default_with_private_key(key);
            let encoded = encode_config_text(&stored);
            let text = core::str::from_utf8(&encoded).unwrap();
            assert!(text.contains(key.config_key()));
            let decoded = decode_config_text(&encoded, &defaults()).unwrap();
            assert_eq!(decoded.private_key, key);
            assert_eq!(decoded.node_name, stored.node_name);
            let redacted = encode_full_config_text_redacted(&stored, true);
            let redacted = core::str::from_utf8(&redacted).unwrap();
            assert!(redacted.contains(&alloc::format!("{}=<redacted>", key.config_key())));
            let secret_line = text
                .lines()
                .find(|line| line.starts_with(key.config_key()))
                .unwrap();
            assert!(!redacted.contains(secret_line));
        }
    }

    #[test]
    fn importing_key_keeps_active_identity_until_reload() {
        let mut config = AppConfig::generated_defaults([9; 32]);
        let original_public = *config.identity().public_key();
        let original_signature = config.identity().sign(b"advert");
        config.set_private_key(expanded_key());
        assert_eq!(config.identity().public_key(), &original_public);
        assert_eq!(config.identity().sign(b"advert"), original_signature);
        config.unset("name").unwrap();
        assert_eq!(*config.private_key(), expanded_key());
        let encoded = encode_config_text(&StoredAppConfig::from_app_config(&config));
        let reloaded = AppConfig::from_stored(
            decode_config_text(&encoded, &defaults()).unwrap(),
            "storage",
        );
        assert_eq!(
            reloaded.identity().public_key(),
            Identity::from_private_key(expanded_key()).public_key()
        );
        assert_eq!(reloaded.node_name(), "Repeater-ea4a6c");
    }

    #[test]
    fn rejects_keys_with_wrong_config_format() {
        let expanded =
            encode_config_text(&StoredAppConfig::default_with_private_key(expanded_key()));
        let wrong = core::str::from_utf8(&expanded)
            .unwrap()
            .replace("identity.expanded=", "identity.seed=");
        assert!(decode_config_text(wrong.as_bytes(), &defaults()).is_none());
        let seed = encode_config_text(&defaults());
        let wrong = core::str::from_utf8(&seed)
            .unwrap()
            .replace("identity.seed=", "identity.expanded=");
        assert!(decode_config_text(wrong.as_bytes(), &defaults()).is_none());
    }
    #[test]
    fn replacing_private_key_only_persists_the_selected_format() {
        let mut config = AppConfig::generated_defaults([9; 32]);
        for key in [expanded_key(), PrivateKey::Seed([7; 32])] {
            config.set_private_key(key);
            let encoded = encode_config_text(&StoredAppConfig::from_app_config(&config));
            let text = core::str::from_utf8(&encoded).unwrap();
            assert_eq!(
                text.lines()
                    .filter(|line| line.starts_with("identity.seed=")
                        || line.starts_with("identity.expanded="))
                    .count(),
                1
            );
            assert_eq!(
                decode_config_text(&encoded, &defaults())
                    .unwrap()
                    .private_key,
                key
            );
        }
    }
}
