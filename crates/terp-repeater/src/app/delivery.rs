//! Three ways to get more messages across. A routed packet is sent again when the
//! next repeater isn't heard passing it on, and a flood when a neighbour that needs
//! us for it isn't. And when a lot is on the air, a flood that the neighbours
//! already heard from others isn't repeated once more.

mod dependents;

use super::{AppContext, OutboundError, QueuedTransmit, RateLimiter, config, warn};
use crate::platform::{Platform, Storage};
use alloc::{format, string::String, vec::Vec};
use core::cell::{Cell, RefCell};
use dependents::{MAX_NEIGHBOURS, Neighbours, short};
use terp_protocol::{Packet, Payload, PayloadKind};

/// Times a packet is sent again to the next repeater.
const RESENDS: u8 = 3;
/// To the receiver itself, whose answer shows that it arrived.
const RECEIVER_RESENDS: u8 = 2;
/// To the receiver, of what gets no answer. Only while the repeater is quiet.
const UNANSWERED_RESENDS: u8 = 1;
/// Enough for the next repeater to wait its turn and send, in airtimes of the packet.
const WAIT_AIRTIMES: u32 = 3;
/// Times a flood is sent again.
const FLOOD_RESENDS: u8 = 1;
/// Enough for the neighbours to repeat a flood, which they do after a random delay.
const FLOOD_WAIT_AIRTIMES: u32 = 8;
/// Floods aren't sent again if we sent more than this share of the last minute. In
/// the simulated mesh more takes airtime from other messages during spam.
const FLOOD_RESEND_MAX_PERCENT: u8 = 6;
const RESEND_MAX_QUEUE_AGE_MS: u64 = 10_000;
/// Anyone can send packets with a next repeater that doesn't exist.
const RESENDS_PER_MINUTE: u32 = 30;

/// Copies of a waiting flood to hear before ours is left out.
const COPIES: usize = 2;
/// Share of the last minute with packets on the air from which copies are left out.
const CROWDED_PERCENT: u8 = 25;

/// The first bytes of a repeater's hash, and a zero if the path has only one.
pub(super) type ShortHash = [u8; 2];

/// `direct.resend`, `flood.resend` and `flood.skip`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliverySettings {
    pub resend: bool,
    pub resend_floods: bool,
    pub skip: bool,
}

impl Default for DeliverySettings {
    fn default() -> Self {
        Self {
            resend: true,
            resend_floods: true,
            skip: true,
        }
    }
}

/// A packet waiting to be sent again, unless it turns out to have arrived.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Resend {
    signature: [u8; 8],
    /// Repeaters after us.
    hops_left: usize,
    /// First byte of the receiver's key, if it's next and should answer.
    receiver: Option<u8>,
    /// Of a flood, the neighbours not heard repeating it. Empty for a routed packet.
    missing: Vec<ShortHash>,
    count: u8,
}

impl Resend {
    /// What to wait for after sending `packet`, or `None` if it isn't sent again.
    fn after(
        packet: &Packet,
        previous: Option<&Self>,
        forwarded: bool,
        quiet: bool,
    ) -> Option<Self> {
        let hops_left = packet.normal_path()?.hop_count();
        if !packet.route_type.is_direct() {
            return None;
        }
        let receiver = match &packet.payload {
            Payload::TextMessage(payload) | Payload::Request(payload) => {
                Some(payload.destination_hash)
            }
            Payload::AnonymousRequest(payload) => Some(payload.destination_hash),
            Payload::Ack(_) | Payload::Response(_) | Payload::Path(_) => None,
            _ => return None,
        };
        let maximum = match (hops_left, receiver) {
            (1.., _) => RESENDS,
            // Who sends a packet itself has its own way to notice.
            (0, _) if !forwarded => 0,
            (0, Some(_)) => RECEIVER_RESENDS,
            (0, None) if quiet => UNANSWERED_RESENDS,
            (0, None) => 0,
        };
        let count = previous.map_or(0, |previous| previous.count) + 1;
        (count <= maximum).then_some(Self {
            signature: packet.dedup_signature().ok()?,
            hops_left,
            receiver: receiver.filter(|_| hops_left == 0),
            missing: Vec::new(),
            count,
        })
    }

    /// Whether hearing `packet` shows that ours arrived.
    fn arrived(&mut self, packet: &Packet, signature: [u8; 8], node_hash: &[u8]) -> bool {
        let Some(path) = packet.normal_path() else {
            return false;
        };
        let direct = packet.route_type.is_direct();
        if !self.missing.is_empty() {
            if direct || signature != self.signature {
                return false;
            }
            // Those further back have it too.
            for hash in path.hashes().map(short) {
                self.missing.retain(|&missing| missing != hash);
            }
            return self.missing.is_empty();
        }
        if self.hops_left > 0 {
            return direct && signature == self.signature && path.hop_count() < self.hops_left;
        }
        // Straight from the receiver: a flood without hops, or on a route that starts with us.
        let from_receiver = if direct {
            path.first_hash_matches(node_hash)
        } else {
            path.hop_count() == 0
        };
        from_receiver
            && self.receiver.is_some_and(|receiver| match &packet.payload {
                // Doesn't say from whom it is.
                Payload::Ack(_) => true,
                Payload::Multipart(part) => part.sub_type == PayloadKind::Ack,
                Payload::Response(payload)
                | Payload::Path(payload)
                | Payload::Request(payload)
                | Payload::TextMessage(payload) => payload.source_hash == receiver,
                _ => false,
            })
    }
}

/// Counted since startup.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Counts {
    resent: u32,
    arrived_after_resend: u32,
    skipped: u32,
}

pub(super) struct Delivery {
    neighbours: RefCell<Neighbours>,
    limiter: RateLimiter,
    counts: Cell<Counts>,
}

impl Delivery {
    pub fn new() -> Self {
        Self {
            neighbours: RefCell::default(),
            limiter: RateLimiter::new(RESENDS_PER_MINUTE, 60_000),
            counts: Cell::default(),
        }
    }

    fn count(&self, change: impl FnOnce(&mut Counts)) {
        let mut counts = self.counts.get();
        change(&mut counts);
        self.counts.set(counts);
    }

    /// What `stats-delivery` shows.
    pub fn text(&self) -> String {
        let counts = self.counts.get();
        format!(
            "{{\"resent\":{},\"arrived_after_resend\":{},\"skipped\":{}}}",
            counts.resent, counts.arrived_after_resend, counts.skipped
        )
    }
}

impl<P: Platform, S: Storage> AppContext<P, S> {
    /// Drops what no longer has to be sent now that `packet` was heard.
    pub(super) async fn update_waiting(&self, packet: &Packet, node_hash: &[u8]) {
        let (Some(path), Ok(signature)) = (packet.normal_path(), packet.dedup_signature()) else {
            return;
        };
        let now_ms = self.platform.now_millis();
        if let Some(resend) = self
            .outbound
            .remove(|queued| {
                queued
                    .resend
                    .as_mut()
                    .is_some_and(|resend| resend.arrived(packet, signature, node_hash))
            })
            .and_then(|queued| queued.resend)
            && resend.count > 1
        {
            self.delivery.count(|counts| {
                counts.arrived_after_resend = counts.arrived_after_resend.saturating_add(1);
            });
        }
        if !packet.route_type.is_flood() || path.hop_count() == 0 {
            return;
        }
        let enabled = self.with_config(|config| config.delivery().skip).await;
        let mut neighbours = self.delivery.neighbours.borrow_mut();
        neighbours.heard(path, node_hash, now_ms);
        let crowded = self.busy.borrow_mut().heard_percent(now_ms) >= CROWDED_PERCENT;
        // `filter rate` counts on the airtime of direct messages: with less of it, a
        // repeater no longer notices that they are spam.
        let skips = enabled && crowded && packet.payload.kind() != PayloadKind::TextMessage;
        let from = path.hashes().last().map(short);
        let skipped = self.outbound.remove(|queued| {
            if queued.dedup_signature != Some(signature) {
                return false;
            }
            if queued.heard_from.len() < MAX_NEIGHBOURS {
                queued.heard_from.extend(from);
            }
            skips
                && queued.heard_from.len() >= COPIES
                && neighbours.covered(&queued.heard_from, path.hash_size(), now_ms)
        });
        drop(neighbours);
        if skipped.is_some() {
            self.release_forward(signature, true);
            self.delivery
                .count(|counts| counts.skipped = counts.skipped.saturating_add(1));
        }
    }

    /// The next time to send a flood, or `None` if all who need it from us have it.
    fn flood_resend(&self, sent: &QueuedTransmit, packet: &Packet, now_ms: u64) -> Option<Resend> {
        let path = packet.normal_path()?;
        let mut neighbours = self.delivery.neighbours.borrow_mut();
        if let Some(resend) = &sent.resend {
            neighbours.silent(&resend.missing, path.hash_size());
        }
        let count = sent.resend.as_ref().map_or(0, |resend| resend.count) + 1;
        if count > FLOOD_RESENDS
            || self.busy.borrow_mut().sent_percent(now_ms) > FLOOD_RESEND_MAX_PERCENT
        {
            return None;
        }
        let mut have: Vec<_> = path.hashes().map(short).collect();
        have.extend(&sent.heard_from);
        let missing = neighbours.waiting_for(&have, path.hash_size(), now_ms);
        (!missing.is_empty()).then_some(Resend {
            signature: packet.dedup_signature().ok()?,
            hops_left: 0,
            receiver: None,
            missing,
            count,
        })
    }

    /// Plans to send a packet that was just sent again.
    pub(super) fn plan_resend(
        &self,
        sent: &QueuedTransmit,
        packet: &Packet,
        radio: config::RadioConfig,
        settings: DeliverySettings,
    ) {
        if sent.resend.is_some() {
            self.delivery
                .count(|counts| counts.resent = counts.resent.saturating_add(1));
        }
        let now_ms = self.platform.now_millis();
        let (resend, wait_airtimes) = if packet.route_type.is_flood() {
            let resend = settings
                .resend_floods
                .then(|| self.flood_resend(sent, packet, now_ms));
            (resend.flatten(), FLOOD_WAIT_AIRTIMES)
        } else {
            let quiet = self.busy.borrow_mut().is_quiet(now_ms);
            let resend = settings
                .resend
                .then(|| Resend::after(packet, sent.resend.as_ref(), sent.is_forward, quiet));
            (resend.flatten(), WAIT_AIRTIMES)
        };
        let Some(resend) = resend else {
            return;
        };
        // New packets need the room more.
        if self.outbound.len() >= self.outbound.capacity / 2 || !self.delivery.limiter.allow(now_ms)
        {
            return;
        }
        let airtime_ms = radio.packet_airtime_ms(sent.packet.len());
        let wait_ms = airtime_ms.saturating_mul(wait_airtimes)
            + self.platform.random_u32() % (airtime_ms / 2 + 1);
        let eligible_at_ms = now_ms.saturating_add(u64::from(wait_ms));
        if let Err(OutboundError::QueueFull) = self.outbound.try_send(QueuedTransmit {
            expires_at_ms: eligible_at_ms.saturating_add(RESEND_MAX_QUEUE_AGE_MS),
            eligible_at_ms,
            hops: 0,
            tx_attempts: 0,
            cad_attempts: 0,
            packet: sent.packet.clone(),
            dedup_signature: None,
            post_tx_action: None,
            is_forward: sent.is_forward,
            resend: Some(resend),
            heard_from: Vec::new(),
        }) {
            warn!("Resend: could not be queued");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use terp_protocol::{AckPayload, DirectEncryptedPayload, HashSize, Path, RoutePath, RouteType};

    const US: [u8; 4] = [9, 9, 9, 9];

    fn packet(route_type: RouteType, payload: Payload, hops: &[u8]) -> Packet {
        Packet {
            route_type,
            transport_codes: None,
            path: RoutePath::Normal(Path::new(HashSize::One, hops.to_vec()).unwrap()),
            payload,
        }
    }

    fn text(from: u8, to: u8) -> Payload {
        Payload::TextMessage(DirectEncryptedPayload {
            destination_hash: to,
            source_hash: from,
            mac: [1, 2],
            ciphertext: alloc::vec![0; 16],
        })
    }

    fn ack() -> Payload {
        Payload::Ack(AckPayload {
            ack_hash: alloc::vec![1, 2, 3, 4],
        })
    }

    fn times(packet: &Packet, forwarded: bool, quiet: bool) -> usize {
        let mut last = None;
        (0..10)
            .take_while(|_| {
                last = Resend::after(packet, last.as_ref(), forwarded, quiet);
                last.is_some()
            })
            .count()
    }

    #[test]
    fn resends_are_bounded() {
        let between = packet(RouteType::Direct, text(1, 2), &[7, 8]);
        assert_eq!(times(&between, true, false), 3);
        assert_eq!(times(&between, false, false), 3);
        let last = packet(RouteType::Direct, text(1, 2), &[]);
        assert_eq!(times(&last, true, false), 2);
        assert_eq!(times(&last, false, true), 0);
        let last_ack = packet(RouteType::Direct, ack(), &[]);
        assert_eq!(times(&last_ack, true, true), 1);
        assert_eq!(times(&last_ack, true, false), 0);
        for flood in [RouteType::Flood, RouteType::TransportFlood] {
            assert_eq!(times(&packet(flood, text(1, 2), &[7]), true, true), 0);
        }
    }

    #[test]
    fn the_next_repeater_passing_it_on_shows_that_it_arrived() {
        let ours = packet(RouteType::Direct, text(1, 2), &[7, 8]);
        let mut resend = Resend::after(&ours, None, true, true).unwrap();
        let mut arrived = |route, payload, hops: &[u8]| {
            let heard = packet(route, payload, hops);
            resend.arrived(&heard, heard.dedup_signature().unwrap(), &US)
        };
        assert!(arrived(RouteType::Direct, text(1, 2), &[8]));
        // From further on, when the next one wasn't heard.
        assert!(arrived(RouteType::Direct, text(1, 2), &[]));
        // The one before us, sending it again.
        assert!(!arrived(RouteType::Direct, text(1, 2), &[9, 7, 8]));
        assert!(!arrived(RouteType::Direct, text(1, 2), &[7, 8]));
        assert!(!arrived(RouteType::Direct, text(1, 3), &[8]));
        assert!(!arrived(RouteType::Direct, ack(), &[8]));
    }

    #[test]
    fn only_an_answer_of_the_receiver_shows_that_it_arrived() {
        let ours = packet(RouteType::Direct, text(1, 2), &[]);
        let mut resend = Resend::after(&ours, None, true, true).unwrap();
        let mut arrived = |route, payload, hops: &[u8]| {
            let heard = packet(route, payload, hops);
            resend.arrived(&heard, heard.dedup_signature().unwrap(), &US)
        };
        assert!(arrived(RouteType::Direct, ack(), &[9, 7]));
        assert!(arrived(RouteType::Flood, ack(), &[]));
        assert!(arrived(RouteType::Direct, text(2, 1), &[9]));
        assert!(!arrived(RouteType::Direct, ack(), &[7, 9]));
        assert!(!arrived(RouteType::Flood, ack(), &[7]));
        assert!(!arrived(RouteType::Direct, text(3, 1), &[9]));
        assert!(!arrived(RouteType::Direct, text(1, 2), &[]));
    }

    #[test]
    fn a_flood_arrived_once_all_who_need_it_repeated_it() {
        let ours = packet(RouteType::Flood, text(1, 2), &[5, 9]);
        let signature = ours.dedup_signature().unwrap();
        let mut resend = Resend {
            signature,
            hops_left: 0,
            receiver: None,
            missing: alloc::vec![[7, 0], [8, 0]],
            count: 1,
        };
        let mut arrived = |route, payload, hops: &[u8]| {
            let heard = packet(route, payload, hops);
            resend.arrived(&heard, heard.dedup_signature().unwrap(), &US)
        };
        assert!(!arrived(RouteType::Flood, text(1, 2), &[5, 9, 7]));
        assert!(!arrived(RouteType::Flood, text(1, 3), &[5, 9, 8]));
        assert!(!arrived(RouteType::Direct, text(1, 2), &[8]));
        assert!(!arrived(RouteType::Flood, text(1, 2), &[5, 6]));
        // From the one after it.
        assert!(arrived(RouteType::Flood, text(1, 2), &[5, 9, 8, 4]));
    }
}
