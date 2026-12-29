pub(crate) mod acl;
mod advert_limit;
pub(crate) mod battery;
mod busy;
mod channel_filter;
pub mod cli;
pub mod config;
mod crypto;
mod delivery;
mod direct_limit;
pub mod discovery;
mod forward_stats;
pub mod identity;
mod mesh_clock;

#[cfg(feature = "mqtt")]
pub mod mqtt;

mod neighbours;
pub mod official;
pub mod ota_page;
pub mod periodic;
mod protocol_log;
pub mod radio_metrics;
pub(crate) mod radio_recovery;
pub mod regions;
mod remote;
pub mod room;
pub mod settings_block;
pub mod store;
mod subscription;
pub mod telnet;
mod trace;
pub(crate) mod ui;
mod usb_test;

use alloc::{string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    fmt,
    future::{Future, poll_fn},
    pin::pin,
    sync::atomic::{AtomicI16, AtomicU8, AtomicU16, AtomicU32, Ordering},
    task::Poll,
};
use defmt::{debug, error, info, warn};
use embassy_futures::select::{Either, select};
use embassy_sync::{
    blocking_mutex::{Mutex as BlockingMutex, raw::CriticalSectionRawMutex},
    channel::Channel,
    mutex::Mutex,
    signal::Signal,
};
use embedded_hal_async::delay::DelayNs;
use terp_protocol::{
    AckPayload, HashSize, MultipartPayload, Packet, Path, Payload, PayloadKind, RoutePath,
    RouteType, SeenPacketCache,
};

#[cfg(feature = "mqtt")]
use crate::app::mqtt::MqttContext;
use crate::platform::{ChannelStatus, FemGainSupport, Platform, Storage};
use crate::watchdog::Health;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoopDetection {
    Off,
    #[default]
    Minimal,
    Moderate,
    Strict,
}

impl LoopDetection {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "minimal" => Some(Self::Minimal),
            "moderate" => Some(Self::Moderate),
            "strict" => Some(Self::Strict),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Minimal => "minimal",
            Self::Moderate => "moderate",
            Self::Strict => "strict",
        }
    }

    pub fn detects_loop(self, path: &Path, node_hash: &[u8]) -> bool {
        // Match upstream's own-prefix occurrence thresholds. Shorter prefixes
        // allow more matches in minimal/moderate mode to tolerate collisions.
        let threshold = match (self, path.hash_size()) {
            (Self::Off, _) => return false,
            (Self::Minimal, HashSize::One) => 4,
            (Self::Minimal, HashSize::Two) => 2,
            (Self::Moderate, HashSize::One) => 2,
            _ => 1,
        };
        path.hashes()
            .filter(|hash| node_hash.starts_with(hash))
            .count()
            >= threshold
    }
}

#[cfg(terp_profile)]
const PROFILE_CONFIG: &str = include_str!(env!("TERP_PROFILE_PATH"));
#[cfg(not(terp_profile))]
const PROFILE_CONFIG: &str = "";
/// Goes on top of the defaults when a repeater has no settings yet. A profile
/// brings its own regions.
#[cfg(terp_profile)]
const NEW_REPEATER_CONFIG: &str = "";
#[cfg(not(terp_profile))]
const NEW_REPEATER_CONFIG: &str = include_str!("../../../../profiles/new-repeater.conf");

const RECEIVE_BUFFER_LEN: usize = 255;
const FORWARD_BUFFER_LEN: usize = 255;
const INBOUND_QUEUE_CAPACITY: usize = 8;
const OUTBOUND_QUEUE_CAPACITY: usize = 16;
const FORWARD_DELAY_JITTER_MS: u32 = 120;
const MULTI_ACK_SPACING_MS: u32 = 300;
const OUTBOUND_MAX_ATTEMPTS: u8 = 5;
const OUTBOUND_RETRY_DELAY_MIN_MS: u32 = 50;
const OUTBOUND_RETRY_DELAY_MAX_MS: u32 = 500;
const CAD_MAX_ATTEMPTS: usize = 64;
const CAD_BUSY_BACKOFF_BASE_MS: u32 = 10;
const OUTBOUND_MAX_QUEUE_AGE_MS: u64 = 120_000;
// By then other repeaters have spread the flood, and a full queue holds up newer ones.
const FLOOD_FORWARD_MAX_QUEUE_AGE_MS: u64 = 10_000;
const CAD_BUSY_BACKOFF_SYMBOLS: u32 = 4;
const DUTY_CYCLE_WINDOW_MS: u64 = 3_600_000;
const BATTERY_LEVEL_UNKNOWN: u8 = u8::MAX;
const BATTERY_MILLIVOLTS_UNKNOWN: u16 = u16::MAX;

type AppMutex<T> = Mutex<CriticalSectionRawMutex, T>;

pub struct AppContext<P, S> {
    pub platform: P,
    config: AppMutex<config::AppConfig>,
    storage: AppMutex<S>,
    memory: crate::memory::MemoryProfile,
    neighbours: AppMutex<neighbours::NeighbourTable>,
    remote_logins: AppMutex<remote::RemoteLoginTable>,
    inbound: Channel<CriticalSectionRawMutex, RxEvent, INBOUND_QUEUE_CAPACITY>,
    outbound: SortedOutboundChannel,

    #[cfg(feature = "mqtt")]
    pub mqtt: mqtt::MqttContext,

    remote_reply_action: Cell<Option<cli::PostReplyAction>>,
    sleep_requested: Signal<CriticalSectionRawMutex, crate::SleepRequest>,
    periodic_changed: Signal<CriticalSectionRawMutex, ()>,
    lowvoltage_changed: Signal<CriticalSectionRawMutex, ()>,
    pub(crate) room: RefCell<room::Room>,
    room_changed: Signal<CriticalSectionRawMutex, ()>,
    seen_packets: RefCell<SeenPacketCache>,
    pending_forwards: RefCell<Vec<[u8; 8]>>,
    pending_discover: RefCell<Option<PendingDiscover>>,
    advert_limiter: RefCell<advert_limit::AdvertLimiter>,
    mesh_clock: RefCell<mesh_clock::MeshClock>,
    channel_refused: Cell<channel_filter::Refused>,
    direct_limiter: RefCell<direct_limit::DirectLimiter>,
    busy: RefCell<busy::Busy>,
    delivery: delivery::Delivery,
    forward_stats: forward_stats::ForwardStats,
    discover_limiter: RateLimiter,
    anonymous_limiter: RateLimiter,
    started_at_ms: u64,
    sent_direct: AtomicU32,
    sent_flood: AtomicU32,
    received_direct: AtomicU32,
    received_flood: AtomicU32,
    duplicates_direct: AtomicU32,
    duplicates_flood: AtomicU32,
    packets_received: AtomicU32,
    packets_sent: AtomicU32,
    tx_airtime_ms: AtomicU32,
    rx_airtime_ms: AtomicU32,
    packet_errors: AtomicU32,
    battery_level_percent: AtomicU8,
    battery_millivolts: AtomicU16,
    /// Whether the battery is too low to repeat, see `battery`.
    battery_holds: Cell<bool>,
    sensor_readings: RefCell<crate::platform::sensors::SensorReadings>,
    gps: Cell<Option<crate::platform::sensors::GpsStatus>>,
    last_rssi: AtomicI16,
    noise_floor_dbm: Cell<Option<i16>>,
    pub(crate) fem_gain_support: FemGainSupport,
    last_snr_quarters: AtomicI16,
    pub(crate) radio_health: radio_recovery::RadioHealth,
    trace: trace::Trace,
}

impl<P: Platform, S: Storage> AppContext<P, S> {
    pub(crate) fn new(platform: P, config: config::AppConfig, storage: S) -> Self {
        let started_at_ms = platform.now_millis();
        let memory = platform.memory_profile();
        let room = room::Room::new(config.identity());

        Self {
            platform,
            config: Mutex::new(config),
            storage: Mutex::new(storage),
            memory,
            neighbours: Mutex::new(neighbours::NeighbourTable::new(memory.max_neighbours)),
            remote_logins: Mutex::new(remote::RemoteLoginTable::new()),
            inbound: Channel::new(),
            outbound: SortedOutboundChannel::new(memory.outbound_queue_len),

            #[cfg(feature = "mqtt")]
            mqtt: MqttContext::new(),

            remote_reply_action: Cell::new(None),
            sleep_requested: Signal::new(),
            periodic_changed: Signal::new(),
            lowvoltage_changed: Signal::new(),
            room: RefCell::new(room),
            room_changed: Signal::new(),
            seen_packets: RefCell::new(SeenPacketCache::new(memory.seen_packet_cache_len)),
            pending_forwards: RefCell::new(Vec::with_capacity(
                memory.outbound_queue_len.min(OUTBOUND_QUEUE_CAPACITY),
            )),
            pending_discover: RefCell::new(None),
            advert_limiter: RefCell::new(advert_limit::AdvertLimiter::new()),
            mesh_clock: RefCell::new(mesh_clock::MeshClock::new()),
            channel_refused: Cell::new(channel_filter::Refused::default()),
            direct_limiter: RefCell::new(direct_limit::DirectLimiter::default()),
            busy: RefCell::new(busy::Busy::default()),
            delivery: delivery::Delivery::new(),
            forward_stats: forward_stats::ForwardStats::new(),
            // The same limits as the official firmware.
            discover_limiter: RateLimiter::new(4, 120_000),
            anonymous_limiter: RateLimiter::new(4, 180_000),
            started_at_ms,
            sent_direct: AtomicU32::new(0),
            sent_flood: AtomicU32::new(0),
            received_direct: AtomicU32::new(0),
            received_flood: AtomicU32::new(0),
            duplicates_direct: AtomicU32::new(0),
            duplicates_flood: AtomicU32::new(0),
            packets_received: AtomicU32::new(0),
            packets_sent: AtomicU32::new(0),
            tx_airtime_ms: AtomicU32::new(0),
            rx_airtime_ms: AtomicU32::new(0),
            packet_errors: AtomicU32::new(0),
            battery_level_percent: AtomicU8::new(BATTERY_LEVEL_UNKNOWN),
            battery_millivolts: AtomicU16::new(BATTERY_MILLIVOLTS_UNKNOWN),
            battery_holds: Cell::new(false),
            sensor_readings: RefCell::new(Default::default()),
            gps: Cell::new(None),
            last_rssi: AtomicI16::new(0),
            noise_floor_dbm: Cell::new(None),
            fem_gain_support: FemGainSupport::default(),
            last_snr_quarters: AtomicI16::new(0),
            radio_health: radio_recovery::RadioHealth::default(),
            trace: trace::Trace::default(),
        }
    }

    pub async fn with_config<R>(&self, read: impl FnOnce(&config::AppConfig) -> R) -> R {
        let config = self.config.lock().await;
        read(&config)
    }

    pub async fn with_identity<R>(&self, read: impl FnOnce(&identity::Identity) -> R) -> R {
        let config = self.config.lock().await;
        read(config.identity())
    }

    pub async fn public_key(&self) -> [u8; terp_protocol::PUB_KEY_SIZE] {
        self.with_identity(|identity| *identity.public_key()).await
    }

    pub async fn public_key_prefix<const N: usize>(&self) -> [u8; N] {
        let public_key = self.public_key().await;
        let mut prefix = [0; N];
        prefix.copy_from_slice(&public_key[..N]);
        prefix
    }

    pub async fn update_config<F>(&self, update: F) -> Result<(), ConfigUpdateError>
    where
        F: FnOnce(&mut config::AppConfig) -> Result<(), config::ConfigError>,
    {
        self.update_config_preserving_remote_session(update, None)
            .await
    }

    pub(crate) async fn update_config_preserving_remote_session<F>(
        &self,
        update: F,
        preserved_public_key: Option<[u8; terp_protocol::PUB_KEY_SIZE]>,
    ) -> Result<(), ConfigUpdateError>
    where
        F: FnOnce(&mut config::AppConfig) -> Result<(), config::ConfigError>,
    {
        let mut config = self.config.lock().await;
        let previous_acl = config.acl().clone();
        let previous_password = String::from(config.remote_cli_password());
        let previous_read_only = String::from(config.read_only_password());
        let previous_guest = String::from(config.guest_password());
        let previous_intervals = periodic::intervals(&config);
        let previous_lowvoltage = config.lowvoltage();
        let previous_battery_gate = config.battery_gate();
        let previous_gps = config.gps_enabled();
        let previous_room = config.room().clone();
        update(&mut config)?;
        let lowvoltage = config.lowvoltage();
        if lowvoltage.enabled != previous_lowvoltage.enabled
            || lowvoltage.sleep_mv != previous_lowvoltage.sleep_mv
            || lowvoltage.wake_mv != previous_lowvoltage.wake_mv
            || config.battery_gate() != previous_battery_gate
        {
            self.lowvoltage_changed.signal(());
        }
        if periodic::intervals(&config) != previous_intervals
            || config.gps_enabled() != previous_gps
        {
            self.periodic_changed.signal(());
        }
        if *config.room() != previous_room {
            self.room_changed.signal(());
        }
        if (&config.room().password, config.room().read_only)
            != (&previous_room.password, previous_room.read_only)
        {
            self.room.borrow_mut().log_out(false, None);
        }
        let mut logins = self.remote_logins.lock().await;
        if config.read_only_password() != previous_read_only {
            logins.clear(remote::RemotePrivilege::ReadOnly);
        }
        if config.guest_password() != previous_guest {
            logins.clear(remote::RemotePrivilege::Guest);
        }
        if config.remote_cli_password() != previous_password {
            logins.clear_except(preserved_public_key.as_ref());
            self.room
                .borrow_mut()
                .log_out(true, preserved_public_key.as_ref());
        } else {
            for key in previous_acl.changed_keys(config.acl()) {
                logins.remove(key);
                self.room.borrow_mut().remove(key);
            }
        }
        drop(logins);
        let mut storage = self.storage.lock().await;
        Ok(config.save(&mut *storage)?)
    }

    pub async fn reset_config(&self) -> Result<(), crate::platform::storage::Error> {
        let mut storage = self.storage.lock().await;
        config::AppConfig::save_unprovisioned(&mut *storage)?;
        storage.forget_posts()
    }

    pub async fn observe_neighbour_packet(
        &self,
        packet: &Packet,
        rssi: i16,
        snr_quarters: i16,
        now_ms: u64,
    ) {
        let node_hash = self.node_hash().await;
        self.neighbours
            .lock()
            .await
            .observe_packet(packet, rssi, snr_quarters, now_ms, &node_hash);
    }

    pub async fn observe_neighbour_public_key(
        &self,
        public_key: [u8; terp_protocol::PUB_KEY_SIZE],
        rssi: i16,
        snr_quarters: i16,
        now_ms: u64,
    ) {
        let node_hash = self.node_hash().await;
        self.neighbours.lock().await.observe_public_key(
            public_key,
            rssi,
            snr_quarters,
            now_ms,
            &node_hash,
        );
    }

    pub async fn encode_neighbours_binary_response(
        &self,
        request: &[u8],
        now_ms: u64,
        out: &mut Vec<u8>,
    ) -> bool {
        self.neighbours
            .lock()
            .await
            .encode_binary_response(request, now_ms, out)
    }

    pub async fn write_neighbours_summary(&self, output: &mut impl fmt::Write) {
        self.neighbours.lock().await.write_summary(output);
    }

    pub async fn authenticate_remote_login(
        &self,
        public_key: &[u8; terp_protocol::PUB_KEY_SIZE],
        shared_secret: &[u8; 32],
        privilege: remote::RemotePrivilege,
        last_timestamp: u32,
        now_ms: u64,
        reply_route: &remote::ReplyRoute,
    ) -> bool {
        self.remote_logins.lock().await.authenticate(
            public_key,
            shared_secret,
            privilege,
            last_timestamp,
            now_ms,
            reply_route,
        )
    }

    pub async fn remote_reply_route_for(
        &self,
        public_key: &[u8; terp_protocol::PUB_KEY_SIZE],
        now_ms: u64,
    ) -> Option<remote::ReplyRoute> {
        self.remote_logins
            .lock()
            .await
            .reply_route_for(public_key, now_ms)
    }

    pub async fn learn_remote_reply_path(
        &self,
        public_key: &[u8; terp_protocol::PUB_KEY_SIZE],
        path: &terp_protocol::Path,
        now_ms: u64,
    ) -> bool {
        self.remote_logins
            .lock()
            .await
            .learn_reply_path(public_key, path, now_ms)
    }

    pub async fn remote_privilege_for(
        &self,
        public_key: &[u8; terp_protocol::PUB_KEY_SIZE],
        now_ms: u64,
    ) -> Option<remote::RemotePrivilege> {
        self.remote_logins
            .lock()
            .await
            .privilege_for(public_key, now_ms)
    }

    pub async fn remote_sessions_matching_source_hash(
        &self,
        source_hash: u8,
        now_ms: u64,
    ) -> [Option<remote::RemoteSession>; remote::MAX_REMOTE_SESSIONS] {
        self.remote_logins
            .lock()
            .await
            .sessions_matching_source_hash(source_hash, now_ms)
    }

    pub async fn accept_newer_remote_timestamp(
        &self,
        public_key: &[u8; terp_protocol::PUB_KEY_SIZE],
        privilege: remote::RemotePrivilege,
        timestamp: u32,
        now_ms: u64,
    ) -> bool {
        self.remote_logins
            .lock()
            .await
            .accept_newer_timestamp(public_key, privilege, timestamp, now_ms)
    }

    pub async fn node_hash(&self) -> [u8; identity::NODE_HASH_SIZE] {
        self.with_identity(|identity| *identity.node_hash()).await
    }

    pub fn status(&self) -> Status {
        let uptime_millis = self
            .platform
            .now_millis()
            .saturating_sub(self.started_at_ms);
        Status {
            uptime_seconds: uptime_millis / 1000,
            uptime_millis,
            sent_direct: self.sent_direct.load(Ordering::Relaxed),
            sent_flood: self.sent_flood.load(Ordering::Relaxed),
            received_direct: self.received_direct.load(Ordering::Relaxed),
            received_flood: self.received_flood.load(Ordering::Relaxed),
            duplicates_direct: self.duplicates_direct.load(Ordering::Relaxed),
            duplicates_flood: self.duplicates_flood.load(Ordering::Relaxed),
            packets_received: self.packets_received.load(Ordering::Relaxed),
            packets_sent: self.packets_sent.load(Ordering::Relaxed),
            tx_airtime_ms: self.tx_airtime_ms.load(Ordering::Relaxed),
            rx_airtime_ms: self.rx_airtime_ms.load(Ordering::Relaxed),
            packet_errors: self.packet_errors.load(Ordering::Relaxed),
            outbound_queue_len: self.outbound.len().min(u16::MAX as usize) as u16,
            battery_level_percent: optional_battery_level(
                self.battery_level_percent.load(Ordering::Relaxed),
            ),
            battery_millivolts: optional_battery_millivolts(
                self.battery_millivolts.load(Ordering::Relaxed),
            ),
            last_rssi: self.last_rssi.load(Ordering::Relaxed),
            noise_floor_dbm: self.noise_floor_dbm.get(),
            last_snr_quarters: self.last_snr_quarters.load(Ordering::Relaxed),
        }
    }

    pub async fn outbound_region_label(&self, packet: &[u8]) -> Option<String> {
        let packet = Packet::decode(packet).ok()?;
        self.packet_region_label(&packet).await
    }

    async fn packet_region_label(&self, packet: &Packet) -> Option<String> {
        match packet.route_type {
            RouteType::TransportFlood => {
                self.with_config(|config| {
                    config
                        .regions()
                        .match_flood_region(packet)
                        .map(|region| String::from(region.display_name()))
                })
                .await
            }
            RouteType::Flood => Some(String::from("*")),
            _ => None,
        }
    }

    pub fn set_battery_millivolts(&self, battery_millivolts: Option<u16>) {
        self.battery_millivolts.store(
            battery_millivolts.unwrap_or(BATTERY_MILLIVOLTS_UNKNOWN),
            Ordering::Relaxed,
        );
    }

    pub fn set_battery_level_percent(&self, battery_level_percent: Option<u8>) {
        self.battery_level_percent.store(
            battery_level_percent
                .map(|level| level.min(100))
                .unwrap_or(BATTERY_LEVEL_UNKNOWN),
            Ordering::Relaxed,
        );
    }

    fn record_packet_received(&self, rssi: i16, snr_quarters: i16) {
        self.packets_received
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                Some(count.saturating_add(1))
            })
            .ok();
        self.last_rssi.store(rssi, Ordering::Relaxed);
        self.last_snr_quarters
            .store(snr_quarters, Ordering::Relaxed);
    }

    fn record_packet_sent(&self) {
        self.packets_sent
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                Some(count.saturating_add(1))
            })
            .ok();
    }

    /// Preamble symbols of the next transmission, as `radio.preamble` asks.
    /// Never longer than the official preamble.
    async fn tx_preamble(&self, radio: config::RadioConfig) -> u16 {
        let (mode, gate) = self
            .with_config(|config| (config.tx_preamble(), config.dc_gate()))
            .await;
        let short = match mode {
            config::TxPreamble::Official => false,
            config::TxPreamble::Short => true,
            config::TxPreamble::Busy => self.busy.borrow_mut().is_busy(
                self.platform.now_millis(),
                gate.threshold,
                gate.hysteresis,
            ),
        };
        if short {
            radio.preamble_length().min(config::SHORT_PREAMBLE)
        } else {
            radio.preamble_length()
        }
    }

    fn record_tx_airtime(&self, airtime_ms: u32) {
        let now_ms = self.platform.now_millis();
        self.busy.borrow_mut().sent(now_ms, airtime_ms);
        self.tx_airtime_ms
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |total| {
                Some(total.saturating_add(airtime_ms))
            })
            .ok();
    }

    fn record_rx_airtime(&self, airtime_ms: u32) {
        let now_ms = self.platform.now_millis();
        self.busy.borrow_mut().heard(now_ms, airtime_ms);
        self.rx_airtime_ms
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |total| {
                Some(total.saturating_add(airtime_ms))
            })
            .ok();
    }

    fn record_packet_error(&self) {
        self.packet_errors
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                Some(count.saturating_add(1))
            })
            .ok();
    }

    fn enqueue_inbound(
        &self,
        payload: &[u8],
        rssi: i16,
        snr_quarters: i16,
    ) -> Result<(), InboundError> {
        if self.inbound.len() >= self.memory.inbound_queue_len {
            return Err(InboundError::QueueFull);
        }

        let mut packet = Vec::new();
        packet.extend_from_slice(payload);
        self.inbound
            .try_send(RxEvent {
                payload: packet,
                rssi,
                snr_quarters,
                received_at_ms: self.platform.now_millis(),
            })
            .map_err(|_| InboundError::QueueFull)
    }

    async fn receive_inbound(&self) -> RxEvent {
        self.inbound.receive().await
    }

    pub fn enqueue_outbound(&self, packet: Vec<u8>) -> Result<(), OutboundError> {
        self.enqueue_outbound_after(packet, 0)
    }

    pub fn enqueue_outbound_after(
        &self,
        packet: Vec<u8>,
        delay_ms: u32,
    ) -> Result<(), OutboundError> {
        self.enqueue_outbound_item(packet, delay_ms, None, None)
    }

    fn enqueue_outbound_reply(
        &self,
        packet: Vec<u8>,
        action: Option<cli::PostReplyAction>,
    ) -> Result<(), OutboundError> {
        self.enqueue_outbound_item(packet, 0, action, None)
    }

    fn enqueue_forward(
        &self,
        packet: Vec<u8>,
        delay_ms: u32,
        signature: [u8; 8],
    ) -> Result<bool, OutboundError> {
        if !self.reserve_forward(signature)? {
            return Ok(false);
        }
        if let Err(error) = self.enqueue_outbound_item(packet, delay_ms, None, Some(signature)) {
            self.release_forward(signature, false);
            return Err(error);
        }
        Ok(true)
    }

    fn enqueue_ack_forward(
        &self,
        packet: Packet,
        signature: [u8; 8],
        delay_ms: u32,
        multi_acks: bool,
    ) -> Result<bool, OutboundError> {
        // Preserve space for the ordinary ACK. Both enqueues are synchronous:
        // no task can consume the reserved queue capacity between them.
        let extra = multi_acks && self.outbound.capacity.saturating_sub(self.outbound.len()) >= 2;
        let Ok(encoded) = packet.encode() else {
            return Ok(false);
        };
        let Payload::Ack(ack) = packet.payload else {
            return Ok(false);
        };
        let final_delay = delay_ms.saturating_add(if extra { MULTI_ACK_SPACING_MS } else { 0 });
        if !self.enqueue_forward(encoded, final_delay, signature)? {
            return Ok(false);
        }
        if extra {
            let multipart = Packet {
                payload: Payload::Multipart(MultipartPayload {
                    remaining: 1,
                    sub_type: PayloadKind::Ack,
                    sub_payload: ack.ack_hash,
                }),
                ..packet
            };
            if let Ok(packet) = multipart.encode() {
                // Only the final ACK owns the logical duplicate reservation.
                let queued = QueuedTransmit {
                    expires_at_ms: self
                        .platform
                        .now_millis()
                        .saturating_add(max_queue_age_ms(&packet, true)),
                    hops: queued_hops(&packet),
                    packet,
                    eligible_at_ms: self
                        .platform
                        .now_millis()
                        .saturating_add(u64::from(delay_ms)),
                    tx_attempts: 0,
                    cad_attempts: 0,
                    dedup_signature: None,
                    post_tx_action: None,
                    is_forward: true,
                    resend: None,
                    heard_from: Vec::new(),
                };
                if self.outbound.try_send(queued).is_err() {
                    warn!("Multi-ACK: extra copy could not be queued");
                }
            }
        }
        Ok(true)
    }

    fn enqueue_outbound_item(
        &self,
        packet: Vec<u8>,
        delay_ms: u32,
        post_tx_action: Option<cli::PostReplyAction>,
        dedup_signature: Option<[u8; 8]>,
    ) -> Result<(), OutboundError> {
        let queued = QueuedTransmit {
            expires_at_ms: self
                .platform
                .now_millis()
                .saturating_add(max_queue_age_ms(&packet, dedup_signature.is_some())),
            eligible_at_ms: self.platform.now_millis().saturating_add(delay_ms as u64),
            tx_attempts: 0,
            cad_attempts: 0,
            hops: queued_hops(&packet),
            packet,
            dedup_signature,
            post_tx_action,
            is_forward: dedup_signature.is_some(),
            resend: None,
            heard_from: Vec::new(),
        };
        self.outbound.try_send(queued)
    }

    pub(crate) fn set_remote_reply_action(&self, action: Option<cli::PostReplyAction>) {
        self.remote_reply_action.set(action);
    }

    pub(crate) fn request_sleep(&self, request: crate::SleepRequest) {
        self.sleep_requested.signal(request);
    }

    pub(crate) async fn wait_for_sleep(&self) -> crate::SleepRequest {
        self.sleep_requested.wait().await
    }

    fn is_seen_or_pending(&self, signature: [u8; 8]) -> bool {
        if self.pending_forwards.borrow().contains(&signature) {
            return true;
        }
        self.seen_packets.borrow().contains(signature)
    }

    fn reserve_forward(&self, signature: [u8; 8]) -> Result<bool, OutboundError> {
        if self.is_seen_or_pending(signature) {
            return Ok(false);
        }
        let mut pending = self.pending_forwards.borrow_mut();
        if pending.len() >= self.memory.outbound_queue_len.min(OUTBOUND_QUEUE_CAPACITY) {
            return Err(OutboundError::QueueFull);
        }
        pending.push(signature);
        Ok(true)
    }

    fn release_forward(&self, signature: [u8; 8], transmitted: bool) {
        let index = self
            .pending_forwards
            .borrow()
            .iter()
            .position(|pending| *pending == signature);
        if let Some(index) = index {
            self.pending_forwards.borrow_mut().remove(index);
        }
        if transmitted {
            self.seen_packets.borrow_mut().touch(signature);
        }
    }

    fn finish_forward(&self, signature: Option<[u8; 8]>, transmitted: bool) {
        if let Some(signature) = signature {
            self.release_forward(signature, transmitted);
        }
    }

    pub fn start_discover_neighbours(&self, tag: u32, now_ms: u64) {
        *self.pending_discover.borrow_mut() = Some(PendingDiscover {
            tag,
            expires_at_ms: now_ms.saturating_add(discovery::DISCOVER_NEIGHBOURS_TTL_MS),
        });
    }

    fn accept_discover_response(&self, tag: u32, now_ms: u64) -> bool {
        let mut pending = self.pending_discover.borrow_mut();
        let Some(discover) = *pending else {
            return false;
        };
        if now_ms > discover.expires_at_ms {
            *pending = None;
            return false;
        }
        discover.tag == tag
    }
}

#[derive(Debug)]
pub enum ConfigUpdateError {
    Invalid(config::ConfigError),
    Storage(crate::platform::storage::Error),
}

impl fmt::Display for ConfigUpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigUpdateError::Invalid(error) => write!(f, "{}", error),
            ConfigUpdateError::Storage(error) => {
                write!(f, "Storage write failed: {:?}, lost at reboot", error)
            }
        }
    }
}

impl From<config::ConfigError> for ConfigUpdateError {
    fn from(error: config::ConfigError) -> Self {
        Self::Invalid(error)
    }
}

impl From<crate::platform::storage::Error> for ConfigUpdateError {
    fn from(error: crate::platform::storage::Error) -> Self {
        Self::Storage(error)
    }
}

fn optional_battery_level(level: u8) -> Option<u8> {
    (level != BATTERY_LEVEL_UNKNOWN).then_some(level)
}

fn optional_battery_millivolts(millivolts: u16) -> Option<u16> {
    (millivolts != BATTERY_MILLIVOLTS_UNKNOWN).then_some(millivolts)
}

#[derive(Debug)]
pub enum InboundError {
    QueueFull,
}

#[derive(Debug)]
pub enum OutboundError {
    QueueFull,
}

fn increment_route_counter(route: RouteType, direct: &AtomicU32, flood: &AtomicU32) {
    // Transport routes belong to the same categories as their unscoped forms.
    let counter = if route.is_flood() { flood } else { direct };
    counter.fetch_add(1, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub uptime_seconds: u64,
    pub uptime_millis: u64,
    pub sent_direct: u32,
    pub sent_flood: u32,
    pub received_direct: u32,
    pub received_flood: u32,
    pub duplicates_direct: u32,
    pub duplicates_flood: u32,
    pub packets_received: u32,
    pub packets_sent: u32,
    pub tx_airtime_ms: u32,
    pub rx_airtime_ms: u32,
    pub packet_errors: u32,
    pub outbound_queue_len: u16,
    pub battery_level_percent: Option<u8>,
    pub battery_millivolts: Option<u16>,
    pub last_rssi: i16,
    pub noise_floor_dbm: Option<i16>,
    pub last_snr_quarters: i16,
}

#[derive(Clone, Copy)]
struct PendingDiscover {
    tag: u32,
    expires_at_ms: u64,
}

/// Allows up to `maximum` events per window, which starts at the first event.
struct RateLimiter {
    maximum: u32,
    window_ms: u64,
    window: Cell<(u64, u32)>, // start time, events allowed
}

impl RateLimiter {
    const fn new(maximum: u32, window_ms: u64) -> Self {
        Self {
            maximum,
            window_ms,
            window: Cell::new((0, 0)),
        }
    }

    fn allow(&self, now_ms: u64) -> bool {
        let (start_ms, count) = self.window.get();
        if count == 0 || now_ms.saturating_sub(start_ms) >= self.window_ms {
            self.window.set((now_ms, 1));
            return true;
        }
        if count >= self.maximum {
            return false;
        }
        self.window.set((start_ms, count + 1));
        true
    }
}

struct QueuedTransmit {
    expires_at_ms: u64,
    eligible_at_ms: u64,
    hops: usize,
    tx_attempts: u8,
    cad_attempts: usize,
    packet: Vec<u8>,
    dedup_signature: Option<[u8; 8]>,
    post_tx_action: Option<cli::PostReplyAction>,
    is_forward: bool,
    /// Set if it was sent before.
    resend: Option<delivery::Resend>,
    /// The repeaters whose copy of this flood was heard while it waits.
    heard_from: Vec<delivery::ShortHash>,
}

/// How many hops a flood has made, and 0 for any other packet.
fn queued_hops(packet: &[u8]) -> usize {
    match Packet::decode(packet) {
        Ok(Packet {
            path: RoutePath::Normal(path),
            route_type,
            ..
        }) if route_type.is_flood() => path.hop_count(),
        _ => 0,
    }
}

/// How long a packet may wait in the outbound queue.
fn max_queue_age_ms(packet: &[u8], is_forward: bool) -> u64 {
    if is_forward && Packet::decode(packet).is_ok_and(|packet| packet.route_type.is_flood()) {
        FLOOD_FORWARD_MAX_QUEUE_AGE_MS
    } else {
        OUTBOUND_MAX_QUEUE_AGE_MS
    }
}

#[derive(Clone, Copy)]
struct NextOutbound {
    expires_at_ms: u64,
    is_forward: bool,
    eligible_at_ms: u64,
    packet_len: usize,
}

struct SortedOutboundChannel {
    queue: BlockingMutex<CriticalSectionRawMutex, RefCell<Vec<QueuedTransmit>>>,
    changed: Signal<CriticalSectionRawMutex, ()>,
    capacity: usize,
    active: AtomicU8,
}

impl SortedOutboundChannel {
    fn new(configured_capacity: usize) -> Self {
        let capacity = configured_capacity.min(OUTBOUND_QUEUE_CAPACITY);
        Self {
            queue: BlockingMutex::new(RefCell::new(Vec::with_capacity(capacity))),
            changed: Signal::new(),
            capacity,
            active: AtomicU8::new(0),
        }
    }

    fn try_send(&self, queued: QueuedTransmit) -> Result<(), OutboundError> {
        self.queue.lock(|queue| {
            let mut queue = queue.borrow_mut();
            let total = queue
                .len()
                .saturating_add(self.active.load(Ordering::Relaxed) as usize);
            if total >= self.capacity {
                return Err(OutboundError::QueueFull);
            }
            let index = queue
                .iter()
                .position(|pending| queued.eligible_at_ms < pending.eligible_at_ms)
                .unwrap_or(queue.len());
            queue.insert(index, queued);
            Ok(())
        })?;
        self.changed.signal(());
        Ok(())
    }

    fn len(&self) -> usize {
        self.queue.lock(|queue| {
            queue
                .borrow()
                .len()
                .saturating_add(self.active.load(Ordering::Relaxed) as usize)
        })
    }

    fn next(&self) -> Option<NextOutbound> {
        self.queue.lock(|queue| {
            queue.borrow().first().map(|queued| NextOutbound {
                expires_at_ms: queued.expires_at_ms,
                is_forward: queued.is_forward,
                eligible_at_ms: queued.eligible_at_ms,
                packet_len: queued.packet.len(),
            })
        })
    }

    fn next_after_reset(&self) -> Option<NextOutbound> {
        self.changed.reset();
        self.next()
    }

    // Near its sender a flood still has the whole mesh to reach, so of the
    // packets that may go now the fewest hops go first, as in the official firmware.
    // Expired ones come before all, to be dropped instead of filling the queue.
    fn promote(&self, now_ms: u64) {
        self.queue.lock(|queue| {
            let mut queue = queue.borrow_mut();
            let Some(best) = queue
                .iter()
                .enumerate()
                .filter(|(_, queued)| queued.eligible_at_ms <= now_ms)
                .min_by_key(|(_, queued)| (queued.expires_at_ms > now_ms, queued.hops))
                .map(|(index, _)| index)
            else {
                return;
            };
            if best > 0 {
                let queued = queue.remove(best);
                queue.insert(0, queued);
            }
        });
    }

    fn take_first(&self) -> Option<QueuedTransmit> {
        self.queue.lock(|queue| {
            let mut queue = queue.borrow_mut();
            if queue.is_empty() {
                None
            } else {
                self.active.store(1, Ordering::Relaxed);
                Some(queue.remove(0))
            }
        })
    }

    fn retry_current<P: Platform, S: Storage>(
        &self,
        context: &AppContext<P, S>,
        mut queued: QueuedTransmit,
        retry_delay_ms: u32,
    ) -> Option<u32> {
        queued.tx_attempts = queued.tx_attempts.saturating_add(1);
        if queued.tx_attempts >= OUTBOUND_MAX_ATTEMPTS {
            return None;
        }
        queued.cad_attempts = 0;
        self.defer_current(
            queued,
            context
                .platform
                .now_millis()
                .saturating_add(u64::from(retry_delay_ms)),
        );
        Some(retry_delay_ms)
    }

    // Transfer the active slot back into the queue without releasing its
    // duplicate reservation or consuming a transmit retry.
    fn defer_current(&self, mut queued: QueuedTransmit, eligible_at_ms: u64) {
        self.queue.lock(|queue| {
            let mut queue = queue.borrow_mut();
            queued.eligible_at_ms = eligible_at_ms;
            let insert_at = queue
                .iter()
                .position(|pending| queued.eligible_at_ms < pending.eligible_at_ms)
                .unwrap_or(queue.len());
            queue.insert(insert_at, queued);
            self.active.store(0, Ordering::Relaxed);
        });
        self.changed.signal(());
    }

    /// Takes out the first packet that `wanted` accepts.
    fn remove(&self, wanted: impl FnMut(&mut QueuedTransmit) -> bool) -> Option<QueuedTransmit> {
        let removed = self.queue.lock(|queue| {
            let mut queue = queue.borrow_mut();
            let index = queue.iter_mut().position(wanted)?;
            Some(queue.remove(index))
        });
        if removed.is_some() {
            self.changed.signal(());
        }
        removed
    }

    fn complete_current(&self) {
        let previous = self.active.swap(0, Ordering::Relaxed);
        debug_assert_eq!(previous, 1, "completed without an active outbound packet");
    }

    fn wait_changed(&self) -> impl Future<Output = ()> + '_ {
        self.changed.wait()
    }
}

struct AirtimeBudget {
    available_ms: i64,
    last_update_ms: u64,
}

impl AirtimeBudget {
    fn new(now_ms: u64, duty_cycle_percent: u8) -> Self {
        Self {
            available_ms: duty_cycle_max_budget_ms(duty_cycle_percent) as i64,
            last_update_ms: now_ms,
        }
    }

    fn update(&mut self, now_ms: u64, duty_cycle_percent: u8) {
        if duty_cycle_percent >= 100 {
            self.available_ms = DUTY_CYCLE_WINDOW_MS as i64;
            self.last_update_ms = now_ms;
            return;
        }
        let max_budget_ms = duty_cycle_max_budget_ms(duty_cycle_percent) as i64;
        self.available_ms = self.available_ms.min(max_budget_ms);
        let elapsed_ms = now_ms.saturating_sub(self.last_update_ms);
        let refill_ms = elapsed_ms.saturating_mul(duty_cycle_percent.clamp(1, 100) as u64) / 100;
        if refill_ms > 0 {
            self.available_ms = self
                .available_ms
                .saturating_add(refill_ms.min(i64::MAX as u64) as i64)
                .min(max_budget_ms);
            self.last_update_ms = now_ms;
        }
    }

    fn ready_at_ms(
        &mut self,
        now_ms: u64,
        required_ms: u32,
        duty_cycle_percent: u8,
    ) -> Option<u64> {
        if duty_cycle_percent >= 100 {
            return Some(now_ms);
        }
        if u64::from(required_ms) > duty_cycle_max_budget_ms(duty_cycle_percent) {
            return None;
        }
        self.update(now_ms, duty_cycle_percent);
        let required_ms = i64::from(required_ms);
        if self.available_ms >= required_ms {
            Some(now_ms)
        } else {
            let needed_ms = required_ms.saturating_sub(self.available_ms) as u64;
            Some(now_ms.saturating_add(div_ceil_u64(
                needed_ms.saturating_mul(100),
                duty_cycle_percent.clamp(1, 100) as u64,
            )))
        }
    }

    fn record_transmit(&mut self, now_ms: u64, airtime_ms: u32, duty_cycle_percent: u8) {
        if duty_cycle_percent >= 100 {
            return;
        }
        self.update(now_ms, duty_cycle_percent);
        self.available_ms = self.available_ms.saturating_sub(i64::from(airtime_ms));
    }
}

fn duty_cycle_max_budget_ms(duty_cycle_percent: u8) -> u64 {
    DUTY_CYCLE_WINDOW_MS * duty_cycle_percent.clamp(1, 100) as u64 / 100
}

struct RxEvent {
    payload: Vec<u8>,
    rssi: i16,
    snr_quarters: i16,
    received_at_ms: u64,
}

enum RadioWait {
    Irq(Result<(), ()>),
    OutboundChanged,
    OutboundDue,
    NoiseFloorDue,
}

pub(crate) async fn radio_loop<P: Platform, S: Storage, R, D>(
    radio: &mut R,
    context: &AppContext<P, S>,
    radio_config: config::RadioConfig,
    delay: &mut D,
    health: &Health,
) -> !
where
    R: crate::platform::Radio,
    D: DelayNs,
{
    let mut receive_buffer = [0u8; RECEIVE_BUFFER_LEN];
    let duty_cycle_percent = context
        .with_config(|config| config.duty_cycle_percent())
        .await;
    let mut airtime_budget = AirtimeBudget::new(context.platform.now_millis(), duty_cycle_percent);
    let mut noise_floor = radio_metrics::NoiseFloor::new(context.platform.now_millis());
    let mut rx_errors = 0u32;

    loop {
        if rx_errors < radio_recovery::RX_ERRORS_BEFORE_REBOOT {
            health.radio_progress();
        }
        // Use the settings passed to Radio::start, even if saved settings
        // change before the next reboot.
        let wait = if let Some(until_ms) =
            transmit_eligible_outbound(radio, context, radio_config, &mut airtime_budget).await
        {
            // Leave the radio in RX. Other eligible packets must also wait
            // until the current reception ends or its deadline expires.
            let wait_ms = until_ms
                .saturating_sub(context.platform.now_millis())
                .min(u64::from(u32::MAX)) as u32;
            if wait_ms == 0 {
                RadioWait::Irq(Ok(()))
            } else {
                match select(radio.wait_for_irq(), delay.delay_ms(wait_ms)).await {
                    Either::First(result) => RadioWait::Irq(result),
                    Either::Second(()) => RadioWait::OutboundDue,
                }
            }
        } else {
            wait_for_irq_or_eligible_outbound(
                radio,
                context,
                radio_config,
                delay,
                &mut airtime_budget,
                noise_floor.next_sample_at_ms(),
            )
            .await
        };
        let received = match wait {
            RadioWait::OutboundDue => continue,
            RadioWait::OutboundChanged => continue,
            RadioWait::NoiseFloorDue => {
                // Allow RX to settle if a transmission just restarted it.
                delay.delay_ms(10).await;
                let sample = radio.sample_noise_floor().await;
                context
                    .noise_floor_dbm
                    .set(noise_floor.complete(context.platform.now_millis(), sample));
                continue;
            }
            RadioWait::Irq(Ok(())) => {
                radio
                    .read_received(&mut receive_buffer, context.platform.now_millis())
                    .await
            }
            RadioWait::Irq(Err(())) => Err(()),
        };
        if received.is_ok() {
            rx_errors = 0;
        }
        match received {
            Ok(None) => continue,
            Ok(Some(packet)) => {
                context.record_packet_received(packet.rssi, packet.snr_quarters);
                context
                    .radio_health
                    .heard_at_ms
                    .set(Some(context.platform.now_millis()));
                if packet.len > receive_buffer.len() {
                    context.record_packet_error();
                    warn!(
                        "Radio RX: packet length {} exceeds buffer {}",
                        packet.len,
                        receive_buffer.len()
                    );
                    continue;
                }
                context.record_rx_airtime(radio_config.packet_airtime_ms(packet.len));
                let payload = &receive_buffer[..packet.len];

                debug!(
                    "Radio RX: packet {} bytes, RSSI {}, SNR {}",
                    packet.len,
                    packet.rssi,
                    radio_metrics::SnrDb(packet.snr_quarters)
                );

                #[cfg(feature = "mqtt")]
                context.mqtt.report_packet(
                    mqtt::Direction::Rx,
                    payload,
                    packet.rssi,
                    packet.snr_quarters,
                );

                if context
                    .enqueue_inbound(payload, packet.rssi, packet.snr_quarters)
                    .is_err()
                {
                    context.record_packet_error();
                    error!("Radio RX: inbound queue full");
                }
            }
            Err(()) => {
                context.record_packet_error();
                error!("Radio RX: packet error");
                delay.delay_ms(1000).await;
                // Silence never resets the chip, only errors in a row.
                rx_errors = rx_errors.saturating_add(1);
                if rx_errors.is_multiple_of(radio_recovery::RX_ERRORS_BEFORE_RESET) {
                    warn!("Radio: resetting after {} receive errors", rx_errors);
                    radio_recovery::start_radio(
                        radio,
                        radio_config,
                        delay,
                        health,
                        &context.radio_health,
                    )
                    .await;
                }
            }
        }
    }
}

pub(crate) async fn handler_loop<P: Platform, S: Storage>(
    context: &AppContext<P, S>,
    health: &Health,
) -> ! {
    loop {
        if let Either::Second(event) =
            select(health.answer_handler_probe(), context.receive_inbound()).await
        {
            handle_rx_event(context, event).await;
        }
    }
}

async fn handle_rx_event<P: Platform, S: Storage>(context: &AppContext<P, S>, event: RxEvent) {
    match terp_protocol::Packet::decode(&event.payload) {
        Ok(protocol_packet) => {
            let traced = context.trace.heard(&protocol_packet, &event);
            increment_route_counter(
                protocol_packet.route_type,
                &context.received_direct,
                &context.received_flood,
            );
            let region = context.packet_region_label(&protocol_packet).await;
            protocol_log::log_packet(&protocol_packet, region.as_deref());
            let node_hash = context.node_hash().await;
            context.update_waiting(&protocol_packet, &node_hash).await;
            mesh_clock::observe(context, &protocol_packet).await;
            context
                .observe_neighbour_packet(
                    &protocol_packet,
                    event.rssi,
                    event.snr_quarters,
                    event.received_at_ms,
                )
                .await;
            // Check first: handling the packet can end the session needed to decrypt it.
            let is_final_destination = protocol_packet.route_type.is_flood()
                && cli::is_for_this_node(&protocol_packet, context).await;
            let mut response = cli::handle_remote_packet(&protocol_packet, context).await;
            let mut is_for_room = false;
            if response.is_none() && !is_final_destination {
                (is_for_room, response) = room::handle(&protocol_packet, context).await;
            }
            if let Some(response) = response {
                debug!("Remote response: queueing {} bytes", response.len());

                let action = context.remote_reply_action.take();
                let result = context.enqueue_outbound_reply(response, action);
                if result.is_err() {
                    error!("Remote response: outbound queue full");
                }
            }
            if let Some(response) = discovery::handle_control_packet(
                &protocol_packet,
                context,
                event.rssi,
                event.snr_quarters,
                event.received_at_ms,
            )
            .await
            {
                let airtime_ms = context
                    .with_config(|config| config.radio().packet_airtime_ms(response.len()))
                    .await;
                let delay_ms =
                    discovery::response_delay_ms(airtime_ms, context.platform.random_u32());
                debug!(
                    "Discovery response: queueing {} bytes, eligible in {} ms",
                    response.len(),
                    delay_ms
                );
                if context.enqueue_outbound_after(response, delay_ms).is_err() {
                    error!("Discovery response: outbound queue full");
                }
            }
            let flood = protocol_packet
                .route_type
                .is_flood()
                .then(|| protocol_packet.dedup_signature().unwrap_or_default());
            // A copy that comes back over a longer way was already passed on.
            let known = flood.is_some_and(|flood| context.is_seen_or_pending(flood));
            let verdict = if is_final_destination || is_for_room {
                trace::Verdict::ForThisNode
            } else {
                apply_repeater_rules(
                    context,
                    protocol_packet,
                    event.snr_quarters,
                    &node_hash,
                    false,
                )
                .await
            };
            if !known {
                context.forward_stats.count(verdict, flood);
            }
            context.trace.decided(traced, verdict);
        }
        Err(error) => {
            context.record_packet_error();
            error!("Protocol decode failed: {}", error);
            context.trace.undecodable(&event, error);
        }
    }
}

// Returns the RX deadline when an active reception blocks transmission.
async fn transmit_eligible_outbound<P: Platform, S: Storage, R>(
    radio: &mut R,
    context: &AppContext<P, S>,
    radio_config: config::RadioConfig,
    airtime_budget: &mut AirtimeBudget,
) -> Option<u64>
where
    R: crate::platform::Radio,
{
    let (duty_cycle_percent, repeat_enabled, delivery) = context
        .with_config(|config| {
            (
                config.duty_cycle_percent(),
                config.repeat_enabled(),
                config.delivery(),
            )
        })
        .await;
    let now_ms = context.platform.now_millis();
    context.outbound.promote(now_ms);
    let next = context.outbound.next()?;
    if now_ms >= next.expires_at_ms || (next.is_forward && !repeat_enabled) {
        if now_ms >= next.expires_at_ms {
            warn!("Outbound packet: dropped, queue lifetime exceeded");
        }
        if let Some(queued) = context.outbound.take_first() {
            context.finish_forward(queued.dedup_signature, false);
            context.outbound.complete_current();
        }
        return None;
    }
    if next.eligible_at_ms > now_ms {
        return None;
    }
    let preamble = context.tx_preamble(radio_config).await;
    let required_ms = if duty_cycle_percent >= 100 {
        0
    } else {
        radio_config.airtime_with_preamble_ms(next.packet_len, preamble)
    };
    if airtime_budget
        .ready_at_ms(now_ms, required_ms, duty_cycle_percent)
        .is_none_or(|ready_ms| ready_ms > now_ms)
    {
        return None;
    }
    let mut queued = context.outbound.take_first()?;
    let region = context.outbound_region_label(&queued.packet).await;
    let transmit_result = match radio.channel_status(context.platform.now_millis()).await {
        Ok(ChannelStatus::Clear) => radio.transmit(&queued.packet, preamble).await,
        Ok(ChannelStatus::Receiving { until_ms }) => {
            let eligible_at_ms = queued.eligible_at_ms;
            context.outbound.defer_current(queued, eligible_at_ms);
            return Some(until_ms);
        }
        Ok(ChannelStatus::Busy) if queued.cad_attempts + 1 < CAD_MAX_ATTEMPTS => {
            let airtime_ms = radio_config.packet_airtime_ms(queued.packet.len());
            let now_ms = context.platform.now_millis();
            // Only forwarded floods have hops. One with little time left in the
            // queue keeps the short wait, so that slow settings don't lose it.
            let wide = queued.hops > 0
                && queued.expires_at_ms.saturating_sub(now_ms) > 4 * u64::from(airtime_ms)
                && context.busy.borrow_mut().is_quiet(now_ms);
            let delay_ms = cad_busy_backoff_ms(
                airtime_ms,
                radio_config.symbol_time_ms(),
                context.platform.random_u32(),
                wide,
            );
            queued.cad_attempts += 1;
            context
                .outbound
                .defer_current(queued, now_ms.saturating_add(u64::from(delay_ms)));
            // The radio loop restarts RX and waits on both IRQs and the deadline.
            return None;
        }
        Ok(ChannelStatus::Busy) => {
            error!("CAD: channel stayed busy, dropping transmit");
            Err(())
        }
        Err(()) => {
            error!("CAD: failed");
            Err(())
        }
    };
    if transmit_result.is_err() {
        context.record_packet_error();
        warn!("Outbound packet: transmit failed");
        let dedup_signature = queued.dedup_signature;
        let retry_delay_ms = OUTBOUND_RETRY_DELAY_MIN_MS
            + context.platform.random_u32()
                % (OUTBOUND_RETRY_DELAY_MAX_MS - OUTBOUND_RETRY_DELAY_MIN_MS + 1);
        if let Some(retry_delay_ms) =
            context
                .outbound
                .retry_current(context, queued, retry_delay_ms)
        {
            info!("Outbound packet: retry scheduled in {} ms", retry_delay_ms);
        } else {
            context.finish_forward(dedup_signature, false);
            context.outbound.complete_current();
            error!(
                "Outbound packet: dropped after {} failed attempts",
                OUTBOUND_MAX_ATTEMPTS
            );
        }
        return None;
    }
    context.finish_forward(queued.dedup_signature, true);
    context.outbound.complete_current();
    context.record_packet_sent();
    if let Ok(packet) = Packet::decode(&queued.packet) {
        increment_route_counter(packet.route_type, &context.sent_direct, &context.sent_flood);
        // Forwards are already tracked. Record our own floods too, so that echoes
        // from neighbours are not repeated.
        if queued.dedup_signature.is_none()
            && packet.route_type.is_flood()
            && let Ok(signature) = packet.dedup_signature()
        {
            context.seen_packets.borrow_mut().touch(signature);
        }
        context.plan_resend(&queued, &packet, radio_config, delivery);
    }

    #[cfg(feature = "mqtt")]
    context
        .mqtt
        .report_packet(mqtt::Direction::Tx, &queued.packet, 0, 0);

    let airtime_ms = radio_config.airtime_with_preamble_ms(queued.packet.len(), preamble);
    context.record_tx_airtime(airtime_ms);
    airtime_budget.record_transmit(
        context.platform.now_millis(),
        airtime_ms,
        duty_cycle_percent,
    );
    if duty_cycle_percent >= 100 {
        match region {
            Some(region) => info!(
                "Outbound packet: transmitted {} bytes region={} airtime={}ms dutycycle=100% budget=unlimited",
                queued.packet.len(),
                region,
                airtime_ms
            ),
            None => info!(
                "Outbound packet: transmitted {} bytes airtime={}ms dutycycle=100% budget=unlimited",
                queued.packet.len(),
                airtime_ms
            ),
        }
    } else {
        match region {
            Some(region) => info!(
                "Outbound packet: transmitted {} bytes region={} airtime={}ms dutycycle={}% budget={}ms",
                queued.packet.len(),
                region,
                airtime_ms,
                duty_cycle_percent,
                airtime_budget.available_ms
            ),
            None => info!(
                "Outbound packet: transmitted {} bytes airtime={}ms dutycycle={}% budget={}ms",
                queued.packet.len(),
                airtime_ms,
                duty_cycle_percent,
                airtime_budget.available_ms
            ),
        }
    }
    if let Some(action) = queued.post_tx_action {
        action.execute(context);
    }
    None
}

async fn wait_for_irq_or_eligible_outbound<P: Platform, S: Storage, R, D>(
    radio: &mut R,
    context: &AppContext<P, S>,
    radio_config: config::RadioConfig,
    delay: &mut D,
    airtime_budget: &mut AirtimeBudget,
    noise_floor_at_ms: u64,
) -> RadioWait
where
    R: crate::platform::Radio,
    D: DelayNs,
{
    let duty_cycle_percent = context
        .with_config(|config| config.duty_cycle_percent())
        .await;
    let now_ms = context.platform.now_millis();
    let next = context.outbound.next_after_reset();
    let preamble = context.tx_preamble(radio_config).await;
    let budget_ready_ms = match next {
        Some(_) if duty_cycle_percent >= 100 => Some(now_ms),
        Some(queued) => airtime_budget.ready_at_ms(
            now_ms,
            radio_config.airtime_with_preamble_ms(queued.packet_len, preamble),
            duty_cycle_percent,
        ),
        None => Some(now_ms),
    };
    let Some(budget_ready_ms) = budget_ready_ms else {
        if let Some(queued) = context.outbound.take_first() {
            context.finish_forward(queued.dedup_signature, false);
            context.outbound.complete_current();
            context.record_packet_error();
            warn!(
                "Outbound packet: dropped, airtime exceeds the {}% duty-cycle budget",
                duty_cycle_percent
            );
        }
        return RadioWait::OutboundDue;
    };
    if next.is_some_and(|queued| {
        now_ms >= queued.expires_at_ms
            || (queued.eligible_at_ms <= now_ms && now_ms >= budget_ready_ms)
    }) {
        return RadioWait::OutboundDue;
    }

    if radio.start_receive().await.is_err() {
        return RadioWait::Irq(Err(()));
    }
    let mut receive = pin!(radio.wait_for_irq());
    let mut outbound_changed = pin!(context.outbound.wait_changed());

    let eligible_at_ms = next
        .map(|queued| {
            queued
                .eligible_at_ms
                .max(budget_ready_ms)
                .min(queued.expires_at_ms)
        })
        .unwrap_or(u64::MAX);

    let wait_ms = eligible_at_ms
        .min(noise_floor_at_ms)
        .saturating_sub(context.platform.now_millis())
        .min(u32::MAX as u64) as u32;
    let mut timer = pin!(delay.delay_ms(wait_ms));
    poll_fn(|cx| {
        if outbound_changed.as_mut().poll(cx).is_ready() {
            return Poll::Ready(RadioWait::OutboundChanged);
        }
        if let Poll::Ready(result) = receive.as_mut().poll(cx) {
            return Poll::Ready(RadioWait::Irq(result));
        }
        if timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(if noise_floor_at_ms < eligible_at_ms {
                RadioWait::NoiseFloorDue
            } else {
                RadioWait::OutboundDue
            });
        }
        Poll::Pending
    })
    .await
}

/// With `dry`, decides without queueing anything or changing what decides the
/// next packet; see `usb_test`.
async fn apply_repeater_rules<P: Platform, S: Storage>(
    context: &AppContext<P, S>,
    packet: Packet,
    snr_quarters: i16,
    node_hash: &[u8],
    dry: bool,
) -> trace::Verdict {
    match prepare_forward(context, packet, snr_quarters, node_hash, dry).await {
        ForwardDecision::Forward { packet, signature } => {
            queue_repeater_packet(context, packet, signature, node_hash, "forward", dry).await
        }
        ForwardDecision::Ack {
            packet,
            signature,
            wait_ms,
        } => {
            let multi_acks = context.with_config(|config| config.multi_acks()).await;
            let Ok(encoded) = packet.encode() else {
                error!("Protocol repeater: ACK encode failed");
                return trace::Verdict::Drop("encode failed");
            };
            let airtime_ms = context
                .with_config(|config| config.radio().packet_airtime_ms(encoded.len()))
                .await;
            let delay_ms =
                forwarding_delay_ms(signature, node_hash, airtime_ms).saturating_add(wait_ms);
            if dry {
                return trace::Verdict::forward_unless_seen(context, signature, delay_ms);
            }
            match context.enqueue_ack_forward(packet, signature, delay_ms, multi_acks) {
                Ok(true) => trace::Verdict::Forward { delay_ms },
                Ok(false) => {
                    context.duplicates_direct.fetch_add(1, Ordering::Relaxed);
                    trace::Verdict::Duplicate
                }
                Err(OutboundError::QueueFull) => {
                    error!("ACK forward: outbound queue full");
                    trace::Verdict::QueueFull
                }
            }
        }
        ForwardDecision::Capture { packet, signature } => {
            queue_repeater_packet(context, packet, signature, node_hash, "capture", dry).await
        }
        ForwardDecision::Drop(reason) => {
            info!("Protocol repeater: drop: {}", reason);
            trace::Verdict::Drop(reason)
        }
        ForwardDecision::DoNotForward(reason) => trace::Verdict::NotForwarded(reason),
    }
}

async fn queue_repeater_packet<P: Platform, S: Storage>(
    context: &AppContext<P, S>,
    packet: Packet,
    signature: [u8; 8],
    node_hash: &[u8],
    action: &'static str,
    dry: bool,
) -> trace::Verdict {
    let Ok(encoded) = packet.encode() else {
        error!("Protocol repeater: {} encode failed", action);
        return trace::Verdict::Drop("encode failed");
    };
    if encoded.len() > FORWARD_BUFFER_LEN {
        warn!(
            "Protocol repeater: encoded {} too long: {} bytes",
            action,
            encoded.len()
        );
        return trace::Verdict::Drop("too long to forward");
    }

    let encoded_len = encoded.len();
    let delay_ms = if packet.route_type.is_flood() {
        context
            .with_config(|config| {
                flood_forwarding_delay_ms(
                    signature,
                    node_hash,
                    config.radio().packet_airtime_ms(encoded_len),
                    config.tier(),
                )
            })
            .await
    } else {
        let airtime_ms = context
            .with_config(|config| config.radio().packet_airtime_ms(encoded_len))
            .await;
        forwarding_delay_ms(signature, node_hash, airtime_ms)
    };
    if dry {
        return trace::Verdict::forward_unless_seen(context, signature, delay_ms);
    }
    match context.enqueue_forward(encoded, delay_ms, signature) {
        Ok(true) => {}
        Ok(false) => {
            increment_route_counter(
                packet.route_type,
                &context.duplicates_direct,
                &context.duplicates_flood,
            );
            info!("Protocol repeater: drop: duplicate");
            return trace::Verdict::Duplicate;
        }
        Err(OutboundError::QueueFull) => {
            error!("Protocol repeater: outbound queue full");
            return trace::Verdict::QueueFull;
        }
    }

    info!(
        "Protocol repeater: queued {} {} bytes, eligible in {} ms",
        action, encoded_len, delay_ms
    );
    trace::Verdict::Forward { delay_ms }
}

async fn prepare_forward<P: Platform, S: Storage>(
    context: &AppContext<P, S>,
    packet: Packet,
    snr_quarters: i16,
    node_hash: &[u8],
    dry: bool,
) -> ForwardDecision {
    if !context.with_config(|config| config.repeat_enabled()).await {
        return ForwardDecision::DoNotForward("repeat off");
    }
    if context.battery_holds.get() {
        return ForwardDecision::DoNotForward("battery low");
    }
    if matches!(
        packet.payload.kind(),
        PayloadKind::Reserved(_) | PayloadKind::RawCustom
    ) {
        return ForwardDecision::Drop("unsupported payload kind");
    }

    match packet.payload.kind() {
        PayloadKind::Trace => prepare_trace_forward(packet, snr_quarters, node_hash),
        PayloadKind::Ack | PayloadKind::Multipart if packet.route_type.is_direct() => {
            prepare_direct_ack_forward(packet, node_hash)
        }
        _ if packet.route_type.is_flood() => {
            prepare_flood_forward(context, packet, node_hash, dry).await
        }
        _ if packet.route_type.is_direct() => prepare_direct_forward(packet, node_hash),
        _ => ForwardDecision::Drop("unknown route"),
    }
}

async fn prepare_flood_forward<P: Platform, S: Storage>(
    context: &AppContext<P, S>,
    mut packet: Packet,
    node_hash: &[u8],
    dry: bool,
) -> ForwardDecision {
    if !matches!(
        packet.route_type,
        RouteType::Flood | RouteType::TransportFlood
    ) {
        return ForwardDecision::Drop("not flood routed");
    }
    // Our adverts can return late or rescoped, which the duplicate cache misses.
    if let Payload::Advert(advert) = &packet.payload
        && (advert.public_key == context.public_key().await
            || advert.public_key == *context.room.borrow().identity().public_key())
    {
        return ForwardDecision::DoNotForward("own advert");
    }

    let captured = if packet.route_type == RouteType::Flood {
        match context
            .with_config(|config| {
                if !config.region_capture() {
                    return Ok(false);
                }
                if packet
                    .normal_path()
                    .is_none_or(|path| path.hop_count() != 0)
                {
                    return Ok(false);
                }
                config.regions().apply_default_scope(&mut packet)
            })
            .await
        {
            Ok(captured) => captured,
            Err(_) => return ForwardDecision::Drop("default region scope failed"),
        }
    } else {
        false
    };

    let Some((unscoped, max_unscoped_hops, max_advert_hops, loop_detection, limit_drops)) = context
        .with_config(|config| {
            config.regions().match_flood_region(&packet).map(|region| {
                (
                    region.is_wildcard(),
                    config.flood_max_unscoped_hops(),
                    config.flood_max_advert_hops(),
                    config.loop_detection(),
                    config.advert_limit_drops(),
                )
            })
        })
        .await
    else {
        return ForwardDecision::Drop("unknown or denied flood region");
    };

    let Some(path) = packet.normal_path() else {
        return ForwardDecision::Drop("flood packet without normal path");
    };
    let hop_count = path.hop_count();
    if loop_detection.detects_loop(path, node_hash) {
        return ForwardDecision::Drop("loop detected");
    }
    if packet.payload.kind() == PayloadKind::Advert && hop_count >= max_advert_hops as usize {
        return ForwardDecision::DoNotForward("advert hop limit");
    }
    if unscoped && hop_count >= max_unscoped_hops as usize {
        return ForwardDecision::DoNotForward("unscoped hop limit");
    }

    // Capture changes the flood routing namespace. Derive the signature only after
    // that transformation so scoped and unscoped copies deduplicate independently.
    let signature = match packet.dedup_signature() {
        Ok(signature) => signature,
        Err(_) => return ForwardDecision::Drop("dedup signature failed"),
    };
    let (gate, radio) = context
        .with_config(|config| (config.dc_gate(), config.radio()))
        .await;
    // Only for what is shed, as encoding allocates.
    let airtime_ms =
        |packet: &Packet| radio.packet_airtime_ms(packet.encode().map_or(0, |bytes| bytes.len()));
    let now_ms = context.platform.now_millis();
    // A copy for `dry`, as asking latches the busy state.
    let busy = if dry {
        let mut copy = context.busy.borrow().clone();
        copy.is_busy(now_ms, gate.threshold, gate.hysteresis)
    } else {
        context
            .busy
            .borrow_mut()
            .is_busy(now_ms, gate.threshold, gate.hysteresis)
    };
    if busy
        && gate.on
        && !context.is_seen_or_pending(signature)
        && !context
            .with_config(|config| busy::is_own_region(config.regions(), &packet))
            .await
    {
        if dry {
            return ForwardDecision::Drop("busy, and from another region");
        }
        let mut state = context.busy.borrow_mut();
        state.shed(now_ms, airtime_ms(&packet));
        state.gated = state.gated.saturating_add(1);
        context.seen_packets.borrow_mut().touch(signature);
        return ForwardDecision::Drop("busy, and from another region");
    }
    // Verification is slow, so leave known duplicates for the duplicate check to drop.
    let new_advert = match &packet.payload {
        Payload::Advert(advert) if !context.is_seen_or_pending(signature) => {
            let now_ms = context.platform.now_millis();
            // Asked first, so that refused copies don't cost a signature check.
            let allowed = if dry {
                context.advert_limiter.borrow().would_allow(
                    &advert.public_key,
                    advert.timestamp,
                    now_ms,
                )
            } else {
                context.advert_limiter.borrow_mut().allows(
                    &advert.public_key,
                    advert.timestamp,
                    now_ms,
                )
            };
            if !allowed && limit_drops {
                return ForwardDecision::Drop("old or too frequent advert");
            }
            if !advert.verify_signature() {
                return ForwardDecision::Drop("invalid advert signature");
            }
            // A refused advert that is repeated anyway still costs nothing, so
            // that only counting gives the numbers that dropping would.
            allowed.then_some((advert.public_key, advert.timestamp, now_ms))
        }
        _ => None,
    };
    if let Payload::GroupText(group) | Payload::GroupData(group) = &packet.payload
        && !context.is_seen_or_pending(signature)
    {
        let now_s = context.platform.now_seconds();
        let is_text = matches!(packet.payload, Payload::GroupText(_));
        let refusal = context
            .with_config(|config| {
                let filter = config.channel_filter();
                if filter.blocks(group) {
                    return Some(channel_filter::Refusal::Blocked);
                }
                is_text.then(|| filter.check(group, now_s)).flatten()
            })
            .await;
        if let Some(refusal) = refusal {
            if dry {
                return ForwardDecision::Drop(refusal.reason());
            }
            let mut refused = context.channel_refused.get();
            refused.count(refusal);
            context.channel_refused.set(refused);
            // So that its copies are dropped as duplicates, and counted once.
            context.seen_packets.borrow_mut().touch(signature);
            return ForwardDecision::Drop(refusal.reason());
        }
    }
    if let Payload::TextMessage(text) = &packet.payload
        && !context.is_seen_or_pending(signature)
    {
        let conversation = [text.destination_hash, text.source_hash];
        let limit = context.with_config(|config| config.direct_rate()).await;
        let entry = packet
            .normal_path()
            .and_then(|path| path.first_hash()?.first().copied());
        let allowed = if dry {
            let mut copy = context.direct_limiter.borrow().clone();
            copy.allows(conversation, entry, limit.rate(busy), now_ms)
        } else {
            context.direct_limiter.borrow_mut().allows(
                conversation,
                entry,
                limit.rate(busy),
                now_ms,
            )
        };
        if !allowed {
            if dry {
                return ForwardDecision::Drop(channel_filter::Refusal::Rate.reason());
            }
            if busy && limit == direct_limit::DirectLimit::Auto {
                context.busy.borrow_mut().shed(now_ms, airtime_ms(&packet));
            }
            let mut refused = context.channel_refused.get();
            refused.count(channel_filter::Refusal::Rate);
            context.channel_refused.set(refused);
            context.seen_packets.borrow_mut().touch(signature);
            return ForwardDecision::Drop(channel_filter::Refusal::Rate.reason());
        }
    }
    if packet.append_flood_hop(node_hash).is_err() {
        return ForwardDecision::DoNotForward("path full");
    }
    // Last, so that only adverts we would repeat count against their node.
    if let Some((public_key, timestamp, now_ms)) = new_advert.filter(|_| !dry) {
        context
            .advert_limiter
            .borrow_mut()
            .record(&public_key, timestamp, now_ms);
    }

    if captured {
        ForwardDecision::Capture { packet, signature }
    } else {
        ForwardDecision::Forward { packet, signature }
    }
}

fn prepare_direct_ack_forward(mut packet: Packet, node_hash: &[u8]) -> ForwardDecision {
    let (ack, wait_ms) = match &mut packet.payload {
        Payload::Ack(_) => (None, 0),
        Payload::Multipart(payload) if payload.sub_type == PayloadKind::Ack => {
            let ack = match AckPayload::decode(&payload.sub_payload) {
                Ok(ack) => ack,
                Err(_) => return ForwardDecision::Drop("invalid multipart ACK"),
            };
            let wait_ms = (u32::from(payload.remaining) + 1) * MULTI_ACK_SPACING_MS;
            // Ignore the count in duplicate detection, retaining the multipart
            // namespace until prepare_direct_forward has computed the signature.
            payload.remaining = 0;
            (Some(ack), wait_ms)
        }
        _ => return ForwardDecision::Drop("unsupported multipart subtype"),
    };
    match prepare_direct_forward(packet, node_hash) {
        ForwardDecision::Forward {
            mut packet,
            signature,
        } => {
            if let Some(ack) = ack {
                packet.payload = Payload::Ack(ack);
            }
            ForwardDecision::Ack {
                packet,
                signature,
                wait_ms,
            }
        }
        other => other,
    }
}

fn prepare_direct_forward(mut packet: Packet, node_hash: &[u8]) -> ForwardDecision {
    if !matches!(
        packet.route_type,
        RouteType::Direct | RouteType::TransportDirect
    ) {
        return ForwardDecision::Drop("not direct routed");
    }

    let Some(path) = packet.normal_path() else {
        return ForwardDecision::Drop("direct packet without normal path");
    };
    if path.hop_count() == 0 {
        return ForwardDecision::DoNotForward("path ends here");
    }

    let signature = match packet.dedup_signature() {
        Ok(signature) => signature,
        Err(_) => return ForwardDecision::Drop("dedup signature failed"),
    };
    match packet.consume_direct_hop(node_hash) {
        Ok(true) => ForwardDecision::Forward { packet, signature },
        Ok(false) => ForwardDecision::DoNotForward("not the next hop"),
        Err(_) => ForwardDecision::Drop("direct path mutation failed"),
    }
}

fn prepare_trace_forward(
    mut packet: Packet,
    snr_quarters: i16,
    node_hash: &[u8],
) -> ForwardDecision {
    if packet.route_type != RouteType::Direct {
        return ForwardDecision::Drop("trace is not direct routed");
    }
    if !matches!(&packet.path, RoutePath::Trace(_)) {
        return ForwardDecision::Drop("trace packet without trace path");
    }
    match packet.trace_is_complete() {
        Ok(true) => return ForwardDecision::DoNotForward("trace complete"),
        Ok(false) => {}
        Err(_) => return ForwardDecision::Drop("trace completion check failed"),
    }
    match packet.trace_next_hop_matches(node_hash) {
        Ok(true) => {}
        Ok(false) => return ForwardDecision::DoNotForward("not the next hop"),
        Err(_) => return ForwardDecision::Drop("trace next-hop check failed"),
    }

    let signature = match packet.dedup_signature() {
        Ok(signature) => signature,
        Err(_) => return ForwardDecision::Drop("dedup signature failed"),
    };
    if packet
        .append_trace_snr(snr_quarters.clamp(i8::MIN as i16, i8::MAX as i16) as i8)
        .is_err()
    {
        return ForwardDecision::DoNotForward("trace path full");
    }

    ForwardDecision::Forward { packet, signature }
}

fn forwarding_delay_ms(signature: [u8; 8], node_hash: &[u8], airtime_ms: u32) -> u32 {
    let window_ms = (airtime_ms / 4).max(FORWARD_DELAY_JITTER_MS);
    forwarding_jitter_seed(signature, node_hash) % (window_ms + 1)
}

fn flood_forwarding_delay_ms(
    signature: [u8; 8],
    node_hash: &[u8],
    airtime_ms: u32,
    tier: u8,
) -> u32 {
    let tier = u64::from(tier.min(10));
    let base_window_ms = u64::from((airtime_ms / 4).max(FORWARD_DELAY_JITTER_MS));
    // Wide, so that neighbours rarely send at the same time. No fixed wait
    // before it: in busy traffic that only delays the queue (issue 47).
    let valley_window_ms = base_window_ms.max(u64::from(airtime_ms) * 5 / 2);
    let window_ms = (valley_window_ms * (10 - tier) + base_window_ms * tier) / 10;
    (u64::from(forwarding_jitter_seed(signature, node_hash)) % (window_ms + 1)) as u32
}

fn forwarding_jitter_seed(signature: [u8; 8], node_hash: &[u8]) -> u32 {
    let mut seed = 0x811c_9dc5u32;
    for byte in signature.iter().chain(node_hash.iter()) {
        seed ^= u32::from(*byte);
        seed = seed.wrapping_mul(0x0100_0193);
    }
    seed
}

// `wide` keeps apart the repeaters that wait for the same transmission but don't
// hear each other. In busy traffic waiting that long costs more than it saves.
fn cad_busy_backoff_ms(airtime_ms: u32, symbol_time_ms: u32, random: u32, wide: bool) -> u32 {
    let minimum_ms =
        CAD_BUSY_BACKOFF_BASE_MS.max(symbol_time_ms.saturating_mul(CAD_BUSY_BACKOFF_SYMBOLS));
    let lower_ms = minimum_ms.max(airtime_ms / 4);
    let window_ms = minimum_ms.max(if wide {
        airtime_ms.saturating_mul(2)
    } else {
        airtime_ms / 2
    });
    let jitter_ms = ((u64::from(random) * (u64::from(window_ms) + 1)) >> 32) as u32;
    lower_ms.saturating_add(jitter_ms)
}

fn div_ceil_u64(numerator: u64, denominator: u64) -> u64 {
    numerator / denominator + u64::from(!numerator.is_multiple_of(denominator))
}

enum ForwardDecision {
    Forward {
        packet: Packet,
        signature: [u8; 8],
    },
    Capture {
        packet: Packet,
        signature: [u8; 8],
    },
    Ack {
        packet: Packet,
        signature: [u8; 8],
        wait_ms: u32,
    },
    /// Not ours to repeat, with why, for `trace`.
    DoNotForward(&'static str),
    Drop(&'static str),
}

#[cfg(test)]
mod tests {
    use super::{
        crypto::tests::{TestPlatform, login_request, ready},
        *,
    };
    use crate::platform::{NoStorage, ReceivedPacket};

    struct TestRadio;

    impl crate::platform::Radio for TestRadio {
        async fn start(&mut self, _: config::RadioConfig) -> Result<(), ()> {
            Ok(())
        }
        async fn start_receive(&mut self) -> Result<(), ()> {
            Ok(())
        }
        async fn wait_for_irq(&mut self) -> Result<(), ()> {
            Ok(())
        }
        async fn read_received(
            &mut self,
            _: &mut [u8],
            _: u64,
        ) -> Result<Option<ReceivedPacket>, ()> {
            Ok(None)
        }
        async fn channel_status(&mut self, _: u64) -> Result<ChannelStatus, ()> {
            Ok(ChannelStatus::Clear)
        }
        async fn sample_noise_floor(&mut self) -> Option<i16> {
            None
        }
        async fn transmit(&mut self, _: &[u8], _: u16) -> Result<(), ()> {
            Ok(())
        }
        async fn shutdown(&mut self) -> Result<(), ()> {
            Ok(())
        }
    }

    fn test_context() -> AppContext<TestPlatform, NoStorage> {
        let config = config::AppConfig::generated_defaults([1; 32]);
        AppContext::new(TestPlatform, config, NoStorage)
    }

    fn receive(context: &AppContext<TestPlatform, NoStorage>, packet: &Packet) {
        let event = RxEvent {
            payload: packet.encode().unwrap(),
            rssi: 0,
            snr_quarters: 0,
            received_at_ms: 100,
        };
        ready(handle_rx_event(context, event));
    }

    fn ack_packet(size: usize, len: usize, remaining: Option<u8>) -> Packet {
        let hash = alloc::vec![0x42; len];
        Packet {
            route_type: RouteType::Direct,
            transport_codes: None,
            path: RoutePath::Normal(
                Path::new(
                    HashSize::new(size).unwrap(),
                    [alloc::vec![0x11; size], alloc::vec![0x22; size]].concat(),
                )
                .unwrap(),
            ),
            payload: match remaining {
                None => Payload::Ack(AckPayload { ack_hash: hash }),
                Some(remaining) => Payload::Multipart(MultipartPayload {
                    remaining,
                    sub_type: PayloadKind::Ack,
                    sub_payload: hash,
                }),
            },
        }
    }

    #[test]
    fn direct_acks_preserve_extended_hashes_and_consume_one_hop() {
        for size in 1..=3 {
            for len in 4..=6 {
                for remaining in [None, Some(0), Some(1), Some(15)] {
                    let input = ack_packet(size, len, remaining);
                    let input = Packet::decode(&input.encode().unwrap()).unwrap();
                    let ForwardDecision::Ack {
                        packet, wait_ms, ..
                    } = prepare_direct_ack_forward(input, &[0x11; 3])
                    else {
                        panic!("ACK not forwarded")
                    };
                    assert_eq!(
                        packet.normal_path().unwrap().bytes(),
                        alloc::vec![0x22; size]
                    );
                    assert_eq!(
                        packet.payload,
                        Payload::Ack(AckPayload {
                            ack_hash: alloc::vec![0x42; len]
                        })
                    );
                    assert_eq!(wait_ms, remaining.map_or(0, |n| (u32::from(n) + 1) * 300));
                    assert_eq!(Packet::decode(&packet.encode().unwrap()).unwrap(), packet);
                }
            }
        }
    }

    #[test]
    fn multipart_ack_dedup_ignores_remaining_but_keeps_ordinary_namespace() {
        let signature = |remaining| {
            let ForwardDecision::Ack { signature, .. } =
                prepare_direct_ack_forward(ack_packet(1, 4, remaining), &[0x11])
            else {
                panic!("ACK not forwarded")
            };
            signature
        };
        assert_eq!(signature(Some(0)), signature(Some(15)));
        assert_ne!(signature(None), signature(Some(0)));
    }

    #[test]
    fn rejects_invalid_multipart_acks_and_wrong_next_hop() {
        for len in [0, 3, 7] {
            assert!(matches!(
                prepare_direct_ack_forward(ack_packet(1, len, Some(1)), &[0x11]),
                ForwardDecision::Drop(_)
            ));
        }
        assert!(!matches!(
            prepare_direct_ack_forward(ack_packet(1, 4, None), &[0x33]),
            ForwardDecision::Ack { .. }
        ));
        let mut packet = ack_packet(1, 4, Some(1));
        if let Payload::Multipart(payload) = &mut packet.payload {
            payload.sub_type = PayloadKind::Advert;
        }
        assert!(matches!(
            prepare_direct_ack_forward(packet, &[0x11]),
            ForwardDecision::Drop(_)
        ));
    }

    #[test]
    fn floods_only_adverts_with_a_valid_signature() {
        use super::crypto::tests::{TestPlatform, ready};
        let config = config::AppConfig::generated_defaults([1; 32]);
        let context = AppContext::new(TestPlatform, config, crate::platform::NoStorage);
        let sender = config::AppConfig::generated_defaults([2; 32]);
        let valid = Packet::decode(&discovery::flood_advert(&sender, 10).unwrap()).unwrap();
        let mut forged = valid.clone();
        let Payload::Advert(advert) = &mut forged.payload else {
            panic!("expected advert")
        };
        advert.timestamp += 1;
        let mut old = forged.clone();
        let Payload::Advert(advert) = &mut old.payload else {
            panic!("expected advert")
        };
        advert.timestamp -= 2;

        assert!(matches!(
            ready(prepare_forward(&context, valid, 0, &[0x11; 4], false)),
            ForwardDecision::Forward { .. }
        ));
        assert!(matches!(
            ready(prepare_forward(&context, forged, 0, &[0x11; 4], false)),
            ForwardDecision::Drop("invalid advert signature")
        ));
        // Refused before its signature, which is wrong too, is looked at.
        assert!(matches!(
            ready(prepare_forward(&context, old, 0, &[0x11; 4], false)),
            ForwardDecision::Drop("old or too frequent advert")
        ));
    }

    #[test]
    fn mode_names_and_default() {
        assert_eq!(LoopDetection::default(), LoopDetection::Minimal);
        for (name, mode) in [
            ("off", LoopDetection::Off),
            ("minimal", LoopDetection::Minimal),
            ("moderate", LoopDetection::Moderate),
            ("strict", LoopDetection::Strict),
        ] {
            assert_eq!(LoopDetection::parse(name), Some(mode));
            assert_eq!(mode.as_str(), name);
        }
        assert_eq!(LoopDetection::parse("unknown"), None);
    }

    #[test]
    fn does_not_forward_own_adverts() {
        for (seed, forwards) in [(1, 0), (2, 1)] {
            let context = test_context();
            let sender = config::AppConfig::generated_defaults([seed; 32]);
            let advert = discovery::flood_advert(&sender, 10).unwrap();
            receive(&context, &Packet::decode(&advert).unwrap());
            assert_eq!(context.pending_forwards.borrow().len(), forwards);
        }
    }

    #[test]
    fn does_not_forward_floods_for_this_node() {
        let identity =
            |seed| identity::Identity::from_private_key(identity::PrivateKey::Seed(seed));
        let sender = identity([2; 32]);
        for (server, forwards) in [([1; 32], 0), ([3; 32], 1)] {
            let context = test_context();
            let path = Path::new(HashSize::One, alloc::vec![0x42]).unwrap();
            let request = login_request(&identity(server), &sender, RouteType::Flood, path, 10);
            // The second copy is rejected as a replay, but is still ours.
            for _ in 0..2 {
                receive(&context, &request);
                assert_eq!(context.pending_forwards.borrow().len(), forwards);
            }
        }
    }

    #[test]
    fn does_not_forward_echoes_of_own_floods() {
        let context = test_context();
        let mut packet = ack_packet(1, 4, None);
        packet.route_type = RouteType::Flood;
        packet.path = RoutePath::Normal(Path::empty());
        context.enqueue_outbound(packet.encode().unwrap()).unwrap();
        ready(transmit_eligible_outbound(
            &mut TestRadio,
            &context,
            ready(context.with_config(|config| config.radio())),
            &mut AirtimeBudget::new(100, 100),
        ));
        assert_eq!(context.sent_flood.load(Ordering::Relaxed), 1);

        packet.append_flood_hop(&[0x42; 4]).unwrap();
        receive(&context, &packet);
        assert_eq!(context.pending_forwards.borrow().len(), 0);
        assert_eq!(context.duplicates_flood.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn matches_upstream_thresholds_for_every_mode_and_hash_size() {
        let node_hash = [0xf5, 0xa2, 0x19, 0x88];
        for (mode, thresholds) in [
            (LoopDetection::Off, [None, None, None]),
            (LoopDetection::Minimal, [Some(4), Some(2), Some(1)]),
            (LoopDetection::Moderate, [Some(2), Some(1), Some(1)]),
            (LoopDetection::Strict, [Some(1), Some(1), Some(1)]),
        ] {
            for (index, threshold) in thresholds.into_iter().enumerate() {
                let size = index + 1;
                for matches in 0..=5 {
                    let mut bytes = Vec::new();
                    for _ in 0..matches {
                        bytes.extend_from_slice(&node_hash[..size]);
                        bytes.extend_from_slice(&[0x42; 3][..size]);
                    }
                    let path = Path::new(HashSize::new(size).unwrap(), bytes).unwrap();
                    assert_eq!(
                        mode.detects_loop(&path, &node_hash),
                        threshold.is_some_and(|limit| matches >= limit),
                        "{mode:?}, {size}-byte IDs, {matches} matches",
                    );
                }
            }
        }
    }

    #[test]
    fn wider_hashes_distinguish_collisions_and_other_nodes_loops_are_ignored() {
        let node_hash = [0xf5, 0xa2, 0x19, 0x88];
        let path = Path::new(HashSize::Two, alloc::vec![0xf5, 0x19, 0xf5, 0x19]).unwrap();
        assert!(!LoopDetection::Strict.detects_loop(&path, &node_hash));
        let path = Path::new(HashSize::One, alloc::vec![0xf5, 0x42, 0x43]).unwrap();
        assert!(!LoopDetection::Minimal.detects_loop(&path, &node_hash));
        assert!(LoopDetection::Strict.detects_loop(&path, &node_hash));
    }

    #[test]
    fn rate_limiter_resets_after_its_window() {
        let limiter = RateLimiter::new(2, 1_000);
        assert!(limiter.allow(500));
        assert!(limiter.allow(1_499));
        assert!(!limiter.allow(1_499));
        assert!(limiter.allow(1_500));
        assert!(limiter.allow(1_500));
        assert!(!limiter.allow(2_499));
    }

    #[test]
    fn categorizes_transport_routes() {
        let direct = AtomicU32::new(0);
        let flood = AtomicU32::new(0);
        for route in [RouteType::Direct, RouteType::TransportDirect] {
            increment_route_counter(route, &direct, &flood);
        }
        assert_eq!(direct.load(Ordering::Relaxed), 2);
        assert_eq!(flood.load(Ordering::Relaxed), 0);
        for route in [RouteType::Flood, RouteType::TransportFlood] {
            increment_route_counter(route, &direct, &flood);
        }
        assert_eq!(direct.load(Ordering::Relaxed), 2);
        assert_eq!(flood.load(Ordering::Relaxed), 2);
    }

    fn queued(eligible_at_ms: u64, hops: usize) -> QueuedTransmit {
        QueuedTransmit {
            expires_at_ms: OUTBOUND_MAX_QUEUE_AGE_MS,
            eligible_at_ms,
            hops,
            tx_attempts: 0,
            cad_attempts: 0,
            packet: Vec::new(),
            dedup_signature: None,
            post_tx_action: None,
            is_forward: false,
            resend: None,
            heard_from: Vec::new(),
        }
    }

    #[test]
    fn cad_backoff_uses_full_windows_without_growth() {
        for airtime in [0u32, 1, 400, 800, u32::MAX] {
            let minimum = CAD_BUSY_BACKOFF_BASE_MS.max(5 * CAD_BUSY_BACKOFF_SYMBOLS);
            let lower = minimum.max(airtime / 4);
            let window = minimum.max(airtime / 2);
            assert_eq!(cad_busy_backoff_ms(airtime, 5, 0, false), lower);
            assert_eq!(
                cad_busy_backoff_ms(airtime, 5, u32::MAX, false),
                lower.saturating_add(window)
            );
            let midpoint = cad_busy_backoff_ms(airtime, 5, u32::MAX / 2, false);
            assert!(midpoint > lower, "randomness must span the whole window");
            assert!(midpoint < lower.saturating_add(window));
        }
        assert_eq!(cad_busy_backoff_ms(400, 5, 0, true), 100);
        assert_eq!(cad_busy_backoff_ms(400, 5, u32::MAX, true), 900);
        let _ = cad_busy_backoff_ms(u32::MAX, 5, u32::MAX, true);
        assert_eq!(cad_busy_backoff_ms(0, 5, 0, false), 20);
        assert_eq!(cad_busy_backoff_ms(0, 5, u32::MAX, false), 40);
    }

    #[test]
    fn flood_windows_are_bounded_and_node_specific() {
        for airtime in [0u32, 1, 400, 480, 484, 801, u32::MAX] {
            for tier in 0..=10 {
                let rank = u64::from(tier);
                let hilltop = u64::from((airtime / 4).max(120));
                let valley = hilltop.max(u64::from(airtime) * 5 / 2);
                let window = (valley * (10 - rank) + hilltop * rank) / 10;
                for node in 0..100u8 {
                    let delay = flood_forwarding_delay_ms([7; 8], &[node], airtime, tier);
                    assert!(u64::from(delay) <= window);
                }
            }
        }
        for node in 0..100u8 {
            let hilltop = flood_forwarding_delay_ms([7; 8], &[node], 800, 10);
            let valley = flood_forwarding_delay_ms([7; 8], &[node], 800, 0);
            assert!((0..=200).contains(&hilltop));
            assert!((0..=2000).contains(&valley));
        }
        assert_ne!(
            flood_forwarding_delay_ms([7; 8], &[1], 400, 0),
            flood_forwarding_delay_ms([7; 8], &[2], 400, 0)
        );
        assert_eq!(
            flood_forwarding_delay_ms([7; 8], &[1], 400, 255),
            flood_forwarding_delay_ms([7; 8], &[1], 400, 10)
        );
        // Neighbours of a valley spread over more than the airtime.
        let delays = (0..100u8).map(|node| flood_forwarding_delay_ms([7; 8], &[node], 800, 0));
        assert!(delays.clone().max().unwrap() - delays.min().unwrap() > 1600);
        let _ = flood_forwarding_delay_ms([7; 8], &[1], u32::MAX, 0);
    }

    #[test]
    fn direct_forwarding_jitter_scales_with_airtime() {
        for airtime in [0, 1, 400, 801, u32::MAX] {
            for node in 0..100u8 {
                let delay = forwarding_delay_ms([7; 8], &[node], airtime);
                assert!((0..=(airtime / 4).max(120)).contains(&delay));
                assert_eq!(
                    delay,
                    flood_forwarding_delay_ms([7; 8], &[node], airtime, 10)
                );
                if airtime <= 480 {
                    assert_eq!(delay, forwarding_delay_ms([7; 8], &[node], 480));
                }
                assert_eq!(delay, forwarding_delay_ms([7; 8], &[node], airtime));
            }
        }
        assert_ne!(
            forwarding_delay_ms([7; 8], &[1], 800),
            forwarding_delay_ms([7; 8], &[2], 800)
        );
    }

    #[test]
    fn airtime_budget_distinguishes_packets_that_can_refill_from_those_that_never_fit() {
        let mut budget = AirtimeBudget::new(0, 10);
        assert_eq!(budget.ready_at_ms(0, 36_001, 10), Some(0));
        assert_eq!(budget.ready_at_ms(0, 36_001, 1), None);
        budget.record_transmit(0, 2_000, 1);
        assert_eq!(budget.ready_at_ms(0, 36_000, 1), Some(200_000));
        assert_eq!(budget.ready_at_ms(200_000, 36_001, 1), None);
        assert_eq!(budget.ready_at_ms(200_000, 36_000, 1), Some(200_000));
        assert_eq!(budget.ready_at_ms(200_000, 36_001, 100), Some(200_000));
    }

    #[test]
    fn cad_deferral_preserves_packet_and_capacity_and_allows_other_traffic() {
        let channel = SortedOutboundChannel::new(2);
        let mut packet = queued(100, 0);
        packet.packet = alloc::vec![1, 2, 3];
        packet.dedup_signature = Some([7; 8]);
        packet.is_forward = true;
        packet.tx_attempts = 1;
        packet.cad_attempts = 3;
        channel.try_send(packet).unwrap();
        let current = channel.take_first().unwrap();
        // Another producer may fill the remaining slot while CAD is running.
        channel.try_send(queued(200, 0)).unwrap();
        channel.defer_current(current, 300);
        assert_eq!(channel.len(), 2);
        assert!(channel.try_send(queued(150, 0)).is_err());
        assert_eq!(channel.next().unwrap().eligible_at_ms, 200);
        channel.take_first().unwrap();
        channel.complete_current();
        let deferred = channel.take_first().unwrap();
        assert_eq!(deferred.eligible_at_ms, 300);
        assert_eq!(deferred.packet, alloc::vec![1, 2, 3]);
        assert_eq!(deferred.dedup_signature, Some([7; 8]));
        assert!(deferred.is_forward);
        assert_eq!(deferred.tx_attempts, 1);
        assert_eq!(deferred.expires_at_ms, OUTBOUND_MAX_QUEUE_AGE_MS);
        assert_eq!(deferred.cad_attempts, 3);
        channel.complete_current();
        assert_eq!(channel.len(), 0);
    }

    #[test]
    fn sorted_outbound_channel_orders_and_bounds_all_retained_packets() {
        let channel = SortedOutboundChannel::new(2);
        assert!(channel.try_send(queued(200, 0)).is_ok());
        assert!(channel.try_send(queued(100, 0)).is_ok());
        assert_eq!(channel.len(), 2);
        assert_eq!(channel.next().map(|next| next.eligible_at_ms), Some(100));
        assert!(channel.try_send(queued(50, 0)).is_err());

        let current = channel.take_first().expect("earliest packet");
        assert_eq!(current.eligible_at_ms, 100);
        assert_eq!(channel.len(), 2);
        assert!(channel.try_send(queued(50, 0)).is_err());

        channel.complete_current();
        assert_eq!(channel.len(), 1);
        assert!(channel.try_send(queued(50, 0)).is_ok());
        assert_eq!(channel.next().map(|next| next.eligible_at_ms), Some(50));
    }

    #[test]
    fn queued_hops_counts_the_hops_of_a_flood_only() {
        let mut packet = ack_packet(1, 4, None);
        packet.route_type = RouteType::Flood;
        packet.path =
            RoutePath::Normal(Path::new(HashSize::One, alloc::vec![0x11, 0x22, 0x33]).unwrap());
        assert_eq!(queued_hops(&packet.encode().unwrap()), 3);
        packet.path = RoutePath::Normal(Path::empty());
        assert_eq!(queued_hops(&packet.encode().unwrap()), 0);
        packet.route_type = RouteType::Direct;
        packet.path =
            RoutePath::Normal(Path::new(HashSize::One, alloc::vec![0x11, 0x22, 0x33]).unwrap());
        assert_eq!(queued_hops(&packet.encode().unwrap()), 0);
        assert_eq!(queued_hops(&[]), 0);
    }

    #[test]
    fn only_forwarded_floods_wait_briefly() {
        let mut packet = ack_packet(1, 4, None);
        packet.route_type = RouteType::Flood;
        let flood = packet.encode().unwrap();
        assert_eq!(
            max_queue_age_ms(&flood, true),
            FLOOD_FORWARD_MAX_QUEUE_AGE_MS
        );
        assert_eq!(max_queue_age_ms(&flood, false), OUTBOUND_MAX_QUEUE_AGE_MS);
        packet.route_type = RouteType::Direct;
        let direct = packet.encode().unwrap();
        assert_eq!(max_queue_age_ms(&direct, true), OUTBOUND_MAX_QUEUE_AGE_MS);
        assert_eq!(max_queue_age_ms(&[], true), OUTBOUND_MAX_QUEUE_AGE_MS);
    }

    #[test]
    fn promote_sends_the_eligible_packet_with_the_fewest_hops_first() {
        let channel = SortedOutboundChannel::new(4);
        channel.try_send(queued(100, 3)).unwrap();
        channel.try_send(queued(50, 1)).unwrap();
        channel.try_send(queued(10, 2)).unwrap();
        channel.promote(100);
        assert_eq!(channel.next().unwrap().eligible_at_ms, 50);
        let taken = channel.take_first().unwrap();
        assert_eq!(taken.hops, 1);
        assert_eq!(taken.eligible_at_ms, 50);
        channel.complete_current();
    }

    #[test]
    fn promote_never_lets_a_packet_that_is_not_eligible_yet_overtake() {
        let channel = SortedOutboundChannel::new(2);
        channel.try_send(queued(10, 5)).unwrap();
        channel.try_send(queued(500, 0)).unwrap();
        channel.promote(100);
        let taken = channel.take_first().unwrap();
        assert_eq!(taken.eligible_at_ms, 10);
        assert_eq!(taken.hops, 5);
        channel.complete_current();
    }

    #[test]
    fn promote_keeps_equal_hops_in_their_order() {
        let channel = SortedOutboundChannel::new(3);
        channel.try_send(queued(10, 2)).unwrap();
        channel.try_send(queued(20, 2)).unwrap();
        channel.try_send(queued(30, 2)).unwrap();
        channel.promote(100);
        assert_eq!(channel.take_first().unwrap().eligible_at_ms, 10);
        channel.complete_current();
        channel.promote(100);
        assert_eq!(channel.take_first().unwrap().eligible_at_ms, 20);
        channel.complete_current();
        channel.promote(100);
        assert_eq!(channel.take_first().unwrap().eligible_at_ms, 30);
        channel.complete_current();
    }

    #[test]
    fn promote_keeps_later_packets_in_order_and_puts_expired_ones_first() {
        let channel = SortedOutboundChannel::new(3);
        channel.try_send(queued(30, 2)).unwrap();
        channel.try_send(queued(60, 1)).unwrap();
        channel.promote(100);
        channel.try_send(queued(500, 0)).unwrap();
        let order = |now_ms| {
            channel.promote(now_ms);
            let taken = channel.take_first().unwrap();
            channel.complete_current();
            taken.eligible_at_ms
        };
        assert_eq!(order(100), 60);
        let mut fresh = queued(200, 0);
        fresh.expires_at_ms *= 2;
        channel.try_send(fresh).unwrap();
        assert_eq!(order(OUTBOUND_MAX_QUEUE_AGE_MS), 500);
        assert_eq!(order(OUTBOUND_MAX_QUEUE_AGE_MS), 30);
        assert_eq!(order(OUTBOUND_MAX_QUEUE_AGE_MS), 200);
    }
}
