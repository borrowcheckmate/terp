//! Telemetry that is sent by itself when it changes, to a login that asked for
//! it, as the official firmware does since 1.19.
use super::{AppContext, crypto, regions::RegionEntry};
use crate::platform::{
    Platform, Storage,
    sensors::{CHANNEL_SELF, SensorReadings, SensorValue},
};
use alloc::vec::Vec;
use defmt::{info, warn};
use terp_protocol::{Packet, RequestPlaintext};

pub const REQ_TYPE_SUBSCRIBE: u8 = 0x08;
pub const REQ_TYPE_UNSUBSCRIBE: u8 = 0x09;
/// How often the sensors are read while someone is subscribed.
pub const INTERVAL_MS: u64 = 60_000;
const MAX_SECONDS: u16 = 3_600;
/// The size of the official firmware's buffer for the minimum changes.
const MAX_DELTAS_LEN: usize = 14;
/// As many as fit in that: a channel, a type and at least one byte.
const MAX_WATCHES: usize = MAX_DELTAS_LEN / 3;

/// A value to watch, in the units of its minimum change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Watch {
    channel: u8,
    kind: u8,
    min_change: i64,
}

type Watches = [Option<Watch>; MAX_WATCHES];

/// What a login asked for. It is part of the login, so it ends with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subscription {
    tag: [u8; 4],
    region: u16,
    expires_ms: u64,
    watches: Watches,
    /// The values last sent. They start at zero, as in the official firmware,
    /// so the first reading is usually sent.
    sent: [i64; MAX_WATCHES],
}

impl Subscription {
    pub fn is_active(&self, now_ms: u64) -> bool {
        now_ms < self.expires_ms
    }

    /// Renewing the same subscription doesn't send the same values again.
    pub fn renews(&mut self, old: &Self) {
        if self.watches == old.watches {
            self.sent = old.sent;
        }
    }

    /// The values now, if one changed by more than its minimum.
    fn changed(&self, value: impl Fn(u8, u8) -> i64) -> Option<[i64; MAX_WATCHES]> {
        let now = self
            .watches
            .map(|watch| watch.map_or(0, |watch| value(watch.channel, watch.kind)));
        self.watches
            .iter()
            .zip(now.iter().zip(&self.sent))
            .any(|(watch, (now, sent))| {
                watch.is_some_and(|watch| (now - sent).abs() > watch.min_change)
            })
            .then_some(now)
    }
}

/// How many bytes a minimum change of this type has, for types with one value.
/// Humidity has two, in 0.1%, although telemetry has it in one, in 0.5%:
/// `LPPDataHelpers.h` of the official firmware differs from its LPP library.
fn min_change_len(kind: u8) -> Option<usize> {
    match kind {
        0 | 1 | 102 | 120 | 142 => Some(1),
        2 | 3 | 101 | 103 | 104 | 115 | 116 | 117 | 121 | 125 | 128 | 132 => Some(2),
        100 | 118 | 130 | 131 | 133 => Some(4),
        _ => None,
    }
}

/// At most four bytes of an LPP value.
fn number(kind: u8, bytes: &[u8]) -> i64 {
    let value = bytes
        .iter()
        .fold(0, |value, byte| value << 8 | i64::from(*byte));
    let is_signed = matches!(kind, 2 | 3 | 103 | 121);
    if is_signed && bytes.first().is_some_and(|byte| byte & 0x80 != 0) {
        value - (1 << (8 * bytes.len()))
    } else {
        value
    }
}

/// `None` if a type is unknown or has more than one value, or a change is cut
/// off or negative, which would send every reading.
fn parse_watches(mut bytes: &[u8]) -> Option<Watches> {
    if bytes.is_empty() || bytes.len() > MAX_DELTAS_LEN {
        return None;
    }
    let mut watches = [None; MAX_WATCHES];
    for slot in &mut watches {
        let [channel, kind, rest @ ..] = bytes else {
            break;
        };
        let (min_change, rest) = rest.split_at_checked(min_change_len(*kind)?)?;
        *slot = Some(Watch {
            channel: *channel,
            kind: *kind,
            min_change: Some(number(*kind, min_change)).filter(|change| *change >= 0)?,
        });
        bytes = rest;
    }
    bytes.is_empty().then_some(watches)
}

/// The value now in the units of a minimum change, 0 without a reading.
fn value_of(battery_mv: Option<u16>, readings: &SensorReadings, channel: u8, kind: u8) -> i64 {
    let battery = battery_mv.map(|mv| (CHANNEL_SELF, SensorValue::Voltage(mv / 10)));
    let value = battery
        .into_iter()
        .chain(readings.iter().map(|r| (r.channel, r.value)))
        .find(|(at, value)| (*at, value.lpp_type()) == (channel, kind));
    let Some((_, value)) = value else {
        return 0;
    };
    let mut bytes = Vec::new();
    value.encode_lpp(channel, &mut bytes);
    let value = number(kind, &bytes[2..]);
    if kind == SensorValue::RelativeHumidity(0).lpp_type() {
        value * 5
    } else {
        value
    }
}

/// Answers a request to subscribe or unsubscribe. `region` is that of the
/// request. The data still has the zeroes that pad it, as a minimum change can
/// end in them.
pub async fn answer<P: Platform, S: Storage>(
    request: &RequestPlaintext,
    sender: &[u8; 32],
    region: Option<RegionEntry>,
    context: &AppContext<P, S>,
) -> Option<Vec<u8>> {
    let mut response = request.timestamp.to_le_bytes().to_vec();
    let now_ms = context.platform.now_millis();
    if request.request_data.first() == Some(&REQ_TYPE_UNSUBSCRIBE) {
        let mut logins = context.remote_logins.lock().await;
        logins.subscribe(sender, None, now_ms);
        response.extend([0; 8]);
        response.extend(&context.platform.random_u32().to_le_bytes()[..2]);
        return Some(response);
    }

    let &[_, t0, t1, t2, t3, s0, s1, _, len, ref deltas @ ..] = &request.request_data[..] else {
        return None;
    };
    let region = match region.filter(|region| !region.is_wildcard()) {
        Some(region) => Some(region),
        None => {
            context
                .with_config(|config| config.regions().default_region())
                .await
        }
    };
    let watches = deltas.get(..usize::from(len)).and_then(parse_watches);
    let (Some(region), Some(watches)) = (region, watches) else {
        // Zero seconds means refused.
        response.extend([0; 4]);
        return Some(response);
    };
    let seconds = u16::from_le_bytes([s0, s1]).min(MAX_SECONDS);
    let subscription = Subscription {
        tag: [t0, t1, t2, t3],
        region: region.id,
        expires_ms: now_ms + u64::from(seconds) * 1000,
        watches,
        sent: [0; MAX_WATCHES],
    };
    let mut logins = context.remote_logins.lock().await;
    logins.subscribe(sender, Some(subscription), now_ms);
    drop(logins);
    context.periodic_changed.signal(());
    info!("Telemetry: subscribed for {} s", seconds);
    response.extend(seconds.to_le_bytes());
    response.extend([0; 2]);
    response.extend(region.name.as_bytes());
    Some(response)
}

/// Sends the telemetry to everyone for whom it changed enough.
pub async fn push<P: Platform, S: Storage>(context: &AppContext<P, S>) {
    let now_ms = context.platform.now_millis();
    let battery_mv = context.status().battery_millivolts;
    let readings = *context.sensor_readings.borrow();
    let telemetry = super::cli::telemetry_response(
        context.platform.now_seconds(),
        battery_mv,
        &readings,
        u8::MAX,
    );
    // In this order, as a change of settings locks them too.
    let config = context.config.lock().await;
    let mut logins = context.remote_logins.lock().await;
    for (key, secret, route, subscription) in logins.subscribers(now_ms) {
        // It can have been removed since.
        let Some(region) = config.regions().find_by_id(subscription.region) else {
            continue;
        };
        let value = |channel, kind| value_of(battery_mv, &readings, channel, kind);
        let Some(values) = subscription.changed(value) else {
            continue;
        };
        let plaintext = [&subscription.tag[..], &telemetry].concat();
        let packet = crypto::encode_response_plaintext(
            secret,
            key,
            config.identity().public_key(),
            &plaintext,
            route.clone(),
        )
        .and_then(|bytes| {
            let mut packet = Packet::decode(&bytes).ok()?;
            if packet.route_type.is_flood() {
                config.regions().apply_scope(&mut packet, region).ok()?;
            }
            packet.encode().ok()
        });
        // Without room it tries again at the next reading.
        match packet.map(|packet| context.enqueue_outbound(packet)) {
            Some(Ok(())) => subscription.sent = values,
            _ => warn!("Telemetry: could not be queued"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch(channel: u8, kind: u8, min_change: i64) -> Option<Watch> {
        Some(Watch {
            channel,
            kind,
            min_change,
        })
    }

    #[test]
    fn minimum_changes_are_read_with_the_official_sizes() {
        assert_eq!(
            parse_watches(&[1, 116, 0, 10, 2, 104, 0, 15, 2, 130, 0, 0, 1, 0]),
            Some([
                watch(1, 116, 10),
                watch(2, 104, 15),
                watch(2, 130, 256),
                None
            ])
        );
        assert_eq!(
            parse_watches(&[1, 0, 1, 1, 1, 2, 1, 102, 0, 1, 120, 9]),
            Some([
                watch(1, 0, 1),
                watch(1, 1, 2),
                watch(1, 102, 0),
                watch(1, 120, 9)
            ])
        );
    }

    #[test]
    fn malformed_minimum_changes_are_refused() {
        for bytes in [
            &[][..],
            &[1],
            &[1, 116],
            &[1, 116, 0],
            &[1, 116, 0, 10, 2],
            &[1, 116, 0, 10, 2, 103, 0],
            &[1, 103, 0xff, 0xff],                          // negative
            &[1, 136, 0, 0, 0, 0, 0, 0, 0, 0, 0],           // three values
            &[1, 99, 1],                                    // unknown
            &[1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 1], // too many
        ] {
            assert_eq!(parse_watches(bytes), None, "{bytes:?}");
        }
        // Never panics, whatever the radio brings.
        let mut state = 1u32;
        for _ in 0..100_000 {
            let bytes: [u8; 16] = core::array::from_fn(|_| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (state >> 16) as u8
            });
            parse_watches(&bytes[..usize::from(bytes[15] % 16)]);
        }
    }

    #[test]
    fn values_have_the_units_of_their_minimum_change() {
        let mut readings = SensorReadings::default();
        readings.push(2, SensorValue::Temperature(-55));
        readings.push(2, SensorValue::RelativeHumidity(101));
        readings.push(3, SensorValue::Distance(u32::MAX));
        let value = |channel, kind| value_of(Some(4109), &readings, channel, kind);
        assert_eq!(value(1, 116), 410);
        assert_eq!(value(2, 103), -55);
        assert_eq!(value(2, 104), 505);
        assert_eq!(value(3, 130), i64::from(u32::MAX));
        assert_eq!(value(3, 103), 0);
    }

    #[test]
    fn only_more_than_the_minimum_counts() {
        let mut subscription = Subscription {
            tag: [0; 4],
            region: 1,
            expires_ms: 100,
            watches: parse_watches(&[2, 103, 0, 5]).unwrap(),
            sent: [0; MAX_WATCHES],
        };
        assert_eq!(subscription.changed(|_, _| 5), None);
        assert_eq!(subscription.changed(|_, _| -6), Some([-6, 0, 0, 0]));
        subscription.sent = [200, 0, 0, 0];
        assert_eq!(subscription.changed(|_, _| 195), None);
        let mut same = subscription.clone();
        same.sent = [0; MAX_WATCHES];
        same.renews(&subscription);
        assert_eq!(same.sent, subscription.sent);
        same.sent = [0; MAX_WATCHES];
        same.watches = parse_watches(&[2, 103, 0, 6]).unwrap();
        same.renews(&subscription);
        assert_eq!(same.sent, [0; MAX_WATCHES]);
        assert!(subscription.is_active(99) && !subscription.is_active(100));
    }
}
