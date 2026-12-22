use crate::{
    app::{AppContext, config::AppConfig, identity::Identity},
    platform::{Platform, Storage},
};
use alloc::{string::String, vec::Vec};
use defmt::{error, info, warn};
use terp_protocol::{
    AdvertAppData, AdvertNodeType, AdvertPayload, ControlMessage, ControlPayload, HashSize,
    MAX_ADVERT_DATA_SIZE, Packet, Path, Payload, RoutePath, RouteType,
};

pub const DISCOVER_NEIGHBOURS_TTL_MS: u64 = 60_000;

/// Every repeater in range answers the same request, so spread the replies over
/// ten airtimes, matching the official firmware's default window.
pub fn response_delay_ms(airtime_ms: u32, random: u32) -> u32 {
    random % airtime_ms.saturating_mul(10).saturating_add(1)
}

/// Who an advert is of.
struct Advertiser<'a> {
    identity: &'a Identity,
    node_type: AdvertNodeType,
    name: String,
}

impl<'a> Advertiser<'a> {
    fn repeater(config: &'a AppConfig) -> Self {
        Self {
            identity: config.identity(),
            node_type: AdvertNodeType::Repeater,
            name: String::from(config.node_name()),
        }
    }

    fn room(config: &AppConfig, identity: &'a Identity) -> Option<Self> {
        let room = config.room();
        room.on.then(|| Self {
            identity,
            node_type: AdvertNodeType::Room,
            name: room.shown_name(config.node_name()),
        })
    }
}

pub fn zero_hop_advert(config: &AppConfig, timestamp: u32) -> Option<Vec<u8>> {
    advert(config, &Advertiser::repeater(config), false, timestamp)
}

pub fn flood_advert(config: &AppConfig, timestamp: u32) -> Option<Vec<u8>> {
    advert(config, &Advertiser::repeater(config), true, timestamp)
}

/// The advert of the room on this board, unless it is off.
pub fn room_advert(
    config: &AppConfig,
    identity: &Identity,
    flood: bool,
    timestamp: u32,
) -> Option<Vec<u8>> {
    advert(
        config,
        &Advertiser::room(config, identity)?,
        flood,
        timestamp,
    )
}

fn advert(
    config: &AppConfig,
    advertiser: &Advertiser,
    flood: bool,
    timestamp: u32,
) -> Option<Vec<u8>> {
    if !flood {
        return advert_packet(config, advertiser, RouteType::Direct, timestamp)?
            .encode()
            .ok();
    }
    let mut packet = advert_packet(config, advertiser, RouteType::Flood, timestamp)?;
    let default_region = config
        .regions()
        .default_region()
        .map(|region| String::from(region.display_name()));
    match config.regions().apply_default_scope(&mut packet) {
        Ok(true) => match default_region {
            Some(region) => info!("Advert: using default region scope region={}", region),
            None => info!("Advert: using default region scope"),
        },
        Ok(false) => {}
        Err(error) => {
            error!("Advert: default region scope failed: {}", error);
            return None;
        }
    }
    packet.encode().ok()
}

fn advert_packet(
    config: &AppConfig,
    advertiser: &Advertiser,
    route_type: RouteType,
    timestamp: u32,
) -> Option<Packet> {
    info!(
        "Advert: sending {} name={}",
        route_type_name(route_type),
        advertiser.name
    );

    let location = config.location();
    let app_data = AdvertAppData {
        node_type: advertiser.node_type,
        location,
        feature1: None,
        feature2: None,
        name: advert_name(&advertiser.name, location.is_some()),
    };
    let app_data_bytes = app_data.encode().ok()?;
    let public_key = *advertiser.identity.public_key();

    let mut signed_message = Vec::new();
    signed_message.extend_from_slice(&public_key);
    signed_message.extend_from_slice(&timestamp.to_le_bytes());
    signed_message.extend_from_slice(&app_data_bytes);

    Some(Packet {
        route_type,
        transport_codes: None,
        path: RoutePath::Normal(advert_path(config)?),
        payload: Payload::Advert(AdvertPayload {
            public_key,
            timestamp,
            signature: advertiser.identity.sign(&signed_message),
            app_data: Some(app_data),
        }),
    })
}

fn advert_path(config: &AppConfig) -> Option<Path> {
    Path::new(
        HashSize::from_code(config.path_hash_mode()).ok()?,
        Vec::new(),
    )
    .ok()
}

fn advert_name(name: &str, has_location: bool) -> Option<String> {
    let fixed_len = 1 + if has_location { 8 } else { 0 };
    let max_name_len = MAX_ADVERT_DATA_SIZE.saturating_sub(fixed_len);
    if max_name_len == 0 {
        return None;
    }

    let mut out = String::new();
    for character in name.chars() {
        if out.len() + character.len_utf8() > max_name_len {
            break;
        }
        out.push(character);
    }

    (!out.is_empty()).then_some(out)
}

fn route_type_name(route_type: RouteType) -> &'static str {
    match route_type {
        RouteType::TransportFlood => "TRANSPORT_FLOOD",
        RouteType::Flood => "FLOOD",
        RouteType::Direct => "DIRECT",
        RouteType::TransportDirect => "TRANSPORT_DIRECT",
    }
}

pub fn discover_neighbours_request(tag: u32) -> Option<Vec<u8>> {
    let type_filter = 1 << AdvertNodeType::Repeater.to_nibble();
    Packet {
        route_type: RouteType::Direct,
        transport_codes: None,
        path: RoutePath::Normal(Path::empty()),
        payload: Payload::Control(ControlPayload::discover_request(
            type_filter,
            tag,
            Some(0),
            false,
        )),
    }
    .encode()
    .ok()
}

pub async fn handle_control_packet<P: Platform, S: Storage>(
    packet: &Packet,
    context: &AppContext<P, S>,
    rssi: i16,
    snr_quarters: i16,
    now_ms: u64,
) -> Option<Vec<u8>> {
    if !is_zero_hop(packet) {
        return None;
    }

    let Payload::Control(payload) = &packet.payload else {
        return None;
    };

    match payload.message().ok()? {
        ControlMessage::DiscoverRequest {
            prefix_only,
            type_filter,
            tag,
            since,
        } => {
            handle_discover_request(context, snr_quarters, prefix_only, type_filter, tag, since)
                .await
        }
        ControlMessage::DiscoverResponse {
            node_type,
            tag,
            pubkey,
            ..
        } => {
            handle_discover_response(context, rssi, snr_quarters, now_ms, node_type, tag, &pubkey)
                .await;
            None
        }
        ControlMessage::Unknown(_) => None,
    }
}

async fn handle_discover_request<P: Platform, S: Storage>(
    context: &AppContext<P, S>,
    snr_quarters: i16,
    prefix_only: bool,
    type_filter: u8,
    tag: u32,
    since: Option<u32>,
) -> Option<Vec<u8>> {
    if !context.with_config(|config| config.repeat_enabled()).await {
        return None;
    }
    if type_filter & (1 << AdvertNodeType::Repeater.to_nibble()) == 0 {
        return None;
    }
    if since.is_some_and(|since| since > context.platform.now_seconds()) {
        return None;
    }

    if !context
        .discover_limiter
        .allow(context.platform.now_millis())
    {
        warn!("Discover neighbours: rate limit reached, not responding");
        return None;
    }

    let public_key = context.public_key().await;
    let prefix_len = if prefix_only { 8 } else { public_key.len() };
    let payload = ControlPayload::discover_response(
        AdvertNodeType::Repeater,
        snr_quarters.clamp(i8::MIN as i16, i8::MAX as i16) as i8,
        tag,
        public_key[..prefix_len].to_vec(),
    );

    info!("Discover neighbours: response queued");
    Packet {
        route_type: RouteType::Direct,
        transport_codes: None,
        path: RoutePath::Normal(Path::empty()),
        payload: Payload::Control(payload),
    }
    .encode()
    .ok()
}

async fn handle_discover_response<P: Platform, S: Storage>(
    context: &AppContext<P, S>,
    rssi: i16,
    snr_quarters: i16,
    now_ms: u64,
    node_type: AdvertNodeType,
    tag: u32,
    pubkey: &[u8],
) {
    if node_type != AdvertNodeType::Repeater || pubkey.len() != terp_protocol::PUB_KEY_SIZE {
        return;
    }
    if !context.accept_discover_response(tag, now_ms) {
        return;
    }

    let mut public_key = [0; terp_protocol::PUB_KEY_SIZE];
    public_key.copy_from_slice(pubkey);
    context
        .observe_neighbour_public_key(public_key, rssi, snr_quarters, now_ms)
        .await;
}

fn is_zero_hop(packet: &Packet) -> bool {
    let RoutePath::Normal(path) = &packet.path else {
        return false;
    };
    packet.route_type.is_direct() && path.hop_count() == 0
}

#[cfg(test)]
mod tests {
    use super::{
        super::crypto::tests::{TestPlatform, ready},
        *,
    };

    #[test]
    fn discovery_replies_are_rate_limited() {
        let config = AppConfig::generated_defaults([1; 32]);
        let context = AppContext::new(TestPlatform, config, crate::platform::NoStorage);
        let request = Packet::decode(&discover_neighbours_request(7).unwrap()).unwrap();
        for attempt in 0..6 {
            let reply = ready(handle_control_packet(&request, &context, 0, 0, 100));
            assert_eq!(reply.is_some(), attempt < 4);
        }
    }

    #[test]
    fn response_delay_spans_ten_airtimes() {
        assert_eq!(response_delay_ms(400, 0), 0);
        assert_eq!(response_delay_ms(400, 4_000), 4_000);
        assert_eq!(response_delay_ms(400, 4_001), 0);
        assert_eq!(response_delay_ms(0, u32::MAX), 0);
        let _ = response_delay_ms(u32::MAX, u32::MAX);
    }
}
