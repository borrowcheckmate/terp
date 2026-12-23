//! Keeps direct messages for a companion radio that is off or away, and sends
//! them once its advert is heard again. They stay encrypted: only the address,
//! one byte of the companion's key, can be read here.
//!
//! A companion that was there after all confirms what it got. Then the copy is
//! dropped, so that it isn't sent, and shown, a second time.
use super::{AppContext, acl::parse_key, config::ConfigError};
use crate::platform::{Platform, Storage};
use alloc::{collections::VecDeque, format, string::String, vec::Vec};
use core::fmt::Write;
use defmt::{info, warn};
use embassy_futures::select::select;
use embedded_hal_async::delay::DelayNs;
use terp_protocol::{
    DirectEncryptedPayload, Packet, Path, Payload, PayloadKind, RoutePath, RouteType,
};

const MAX_OWNERS: usize = 4;
/// Hex digits of a key that `mailbox list` shows.
const SHORT: usize = 16;
/// For all owners together, at most 6 KiB.
const MAX_LETTERS: usize = 32;
/// Messages recognised when a neighbour repeats them.
const MAX_HEARD: usize = 32;
const KEEP_MS: u64 = 3 * 24 * 60 * 60 * 1000;
/// How long an ACK, which doesn't say what it confirms, can be for a message.
const ACK_MS: u64 = 10_000;
/// How long the returned path that confirms a flood can take.
const PATH_MS: u64 = 60_000;
/// The app sends a message that isn't confirmed again within this time.
const RETRY_MS: u64 = 5 * 60 * 1000;
/// The companion recognises a second copy and doesn't confirm it, so a lost
/// confirmation must not keep the message for days.
const MAX_SENDS: u8 = 3;
const PAUSE_MS: u32 = 3_000;
const IDLE_MS: u32 = 250;
const BLOCK: usize = 16;

/// The companions that messages are kept for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owners(Vec<[u8; 32]>);

impl Owners {
    /// Keys in hex with commas between them.
    pub fn parse(text: &str) -> Option<Self> {
        let mut owners = Self::default();
        for key in text.split(',').filter(|_| !text.is_empty()) {
            owners.add(key).ok()?;
        }
        Some(owners)
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for (n, key) in self.0.iter().enumerate() {
            if n > 0 {
                out.push(',');
            }
            for byte in key {
                let _ = write!(out, "{byte:02x}");
            }
        }
        out
    }

    fn add(&mut self, key: &str) -> Result<(), ConfigError> {
        let key = parse_key(key).ok_or(ConfigError::InvalidMailbox)?;
        if !self.0.contains(&key) {
            if self.0.len() == MAX_OWNERS {
                return Err(ConfigError::InvalidMailbox);
            }
            self.0.push(key);
        }
        Ok(())
    }

    /// The start of each key, as four whole ones don't fit in a reply by radio.
    fn list(&self) -> String {
        let keys = self.text();
        let short: Vec<_> = keys
            .split(',')
            .map(|key| &key[..key.len().min(SHORT)])
            .collect();
        format!("> {}", short.join(", "))
    }

    /// By its whole key, or by the start of it that `list` gives.
    fn remove(&mut self, key: &str) -> Result<(), ConfigError> {
        let key = key.to_ascii_lowercase();
        let before = self.0.len();
        if key.len() >= SHORT {
            self.0
                .retain(|owner| !Self(alloc::vec![*owner]).text().starts_with(&key));
        }
        if self.0.len() == before {
            return Err(ConfigError::InvalidMailbox);
        }
        Ok(())
    }
}

struct Letter {
    payload: DirectEncryptedPayload,
    heard_ms: u64,
    /// Until when an ACK is taken as one for this message.
    ack_until_ms: u64,
    sends: u8,
    /// Whether it goes out now that its owner is back.
    due: bool,
}

impl Letter {
    /// The same message, maybe sent again by the app. The cipher treats every 16
    /// bytes separately and a retry only changes the first of them, so a
    /// message no longer than that can't be recognised.
    fn is_same_message(&self, other: &DirectEncryptedPayload, now_ms: u64) -> bool {
        let (ours, theirs) = (&self.payload.ciphertext, &other.ciphertext);
        self.payload.source_hash == other.source_hash
            && self.payload.destination_hash == other.destination_hash
            && ours.len() == theirs.len()
            && ours.len() > BLOCK
            && ours[BLOCK..] == theirs[BLOCK..]
            && now_ms.saturating_sub(self.heard_ms) < RETRY_MS
    }
}

/// The messages kept, in memory only.
#[derive(Default)]
pub struct Mailbox {
    owners: Owners,
    /// Of the last advert of each owner that was taken.
    adverts: Vec<([u8; 32], u32)>,
    letters: VecDeque<Letter>,
    heard: VecDeque<[u8; 4]>,
    /// Can be sent more than once.
    last_ack: [u8; 4],
    delivered: u16,
}

impl Mailbox {
    pub fn new(owners: &Owners) -> Self {
        Self {
            owners: owners.clone(),
            ..Self::default()
        }
    }

    pub fn set_owners(&mut self, owners: &Owners) {
        self.owners = owners.clone();
        self.adverts.retain(|(key, _)| owners.0.contains(key));
        self.letters
            .retain(|letter| is_owner(owners, letter.payload.destination_hash));
    }

    fn status(&self) -> String {
        format!(
            "> {} companions, {} messages kept, {} delivered",
            self.owners.0.len(),
            self.letters.len(),
            self.delivered
        )
    }

    /// Takes note of a packet that was heard. True when messages can go out.
    fn hear(&mut self, packet: &Packet, node_hash: &[u8], now_ms: u64) -> bool {
        if self.owners.0.is_empty() {
            return false;
        }
        let Some(path) = packet.normal_path() else {
            return false;
        };
        let is_direct = packet.route_type.is_direct();
        // From the sender itself, or over a route through this node.
        let is_near = path.hop_count() == 0 || (is_direct && path.first_hash_matches(node_hash));
        match &packet.payload {
            Payload::TextMessage(payload) if is_near || !is_direct => {
                self.keep(payload, is_direct, now_ms);
            }
            Payload::Path(payload) => self.letters.retain(|letter| {
                letter.payload.destination_hash != payload.source_hash
                    || letter.payload.source_hash != payload.destination_hash
                    || now_ms.saturating_sub(letter.heard_ms) > PATH_MS
            }),
            Payload::Ack(ack) if is_near => self.confirm(&ack.ack_hash, now_ms),
            Payload::Multipart(part) if is_near && part.sub_type == PayloadKind::Ack => {
                self.confirm(&part.sub_payload, now_ms);
            }
            // Over a hop, a message sent without a route wouldn't arrive.
            Payload::Advert(advert) if path.hop_count() == 0 => {
                let last = self
                    .adverts
                    .iter()
                    .find(|(key, _)| *key == advert.public_key);
                if !self.owners.0.contains(&advert.public_key)
                    || last.is_some_and(|(_, time)| advert.timestamp <= *time)
                    || !advert.verify_signature()
                {
                    return false;
                }
                self.adverts.retain(|(key, _)| *key != advert.public_key);
                self.adverts.push((advert.public_key, advert.timestamp));
                let mut any = false;
                for letter in &mut self.letters {
                    if letter.payload.destination_hash == advert.public_key[0] {
                        letter.due = true;
                        any = true;
                    }
                }
                return any;
            }
            _ => {}
        }
        false
    }

    fn keep(&mut self, payload: &DirectEncryptedPayload, is_direct: bool, now_ms: u64) {
        if !is_owner(&self.owners, payload.destination_hash) {
            return;
        }
        let [mac0, mac1] = payload.mac;
        let id = [payload.destination_hash, payload.source_hash, mac0, mac1];
        if self.heard.contains(&id) {
            return;
        }
        push_bounded(&mut self.heard, id, MAX_HEARD);
        self.letters
            .retain(|letter| !letter.is_same_message(payload, now_ms));
        let letter = Letter {
            payload: payload.clone(),
            heard_ms: now_ms,
            ack_until_ms: if is_direct { now_ms + ACK_MS } else { 0 },
            sends: 0,
            due: false,
        };
        push_bounded(&mut self.letters, letter, MAX_LETTERS);
    }

    /// An ACK names no message, so it is for the last one that waits for it.
    fn confirm(&mut self, ack: &[u8], now_ms: u64) {
        let Some(ack) = ack.first_chunk().filter(|ack| **ack != self.last_ack) else {
            return;
        };
        self.last_ack = *ack;
        let index = self
            .letters
            .iter()
            .enumerate()
            .filter(|(_, letter)| now_ms < letter.ack_until_ms)
            .max_by_key(|(_, letter)| letter.ack_until_ms)
            .map(|(index, _)| index);
        if let Some(letter) = index.and_then(|index| self.letters.remove(index))
            && letter.sends > 0
        {
            self.delivered = self.delivered.wrapping_add(1);
        }
    }

    fn has_due(&self) -> bool {
        self.letters.iter().any(|letter| letter.due)
    }

    /// The next message to send, once the one before it is dealt with.
    fn next(&mut self, now_ms: u64) -> Option<Vec<u8>> {
        self.letters.retain(|letter| {
            now_ms.saturating_sub(letter.heard_ms) < KEEP_MS
                && (letter.sends < MAX_SENDS || now_ms < letter.ack_until_ms)
        });
        if self
            .letters
            .iter()
            .any(|letter| letter.sends > 0 && now_ms < letter.ack_until_ms)
        {
            return None;
        }
        let letter = self.letters.iter_mut().find(|letter| letter.due)?;
        letter.due = false;
        letter.sends += 1;
        letter.ack_until_ms = now_ms + ACK_MS;
        // Without a route, so that no other repeater passes it on.
        Packet {
            route_type: RouteType::Direct,
            transport_codes: None,
            path: RoutePath::Normal(Path::empty()),
            payload: Payload::TextMessage(letter.payload.clone()),
        }
        .encode()
        .ok()
    }
}

fn is_owner(owners: &Owners, hash: u8) -> bool {
    owners.0.iter().any(|key| key[0] == hash)
}

fn push_bounded<T>(list: &mut VecDeque<T>, item: T, max: usize) {
    if list.len() == max {
        list.pop_front();
    }
    list.push_back(item);
}

/// Looks at every packet heard, before it is handled.
pub(super) fn hear<P: Platform, S: Storage>(
    packet: &Packet,
    node_hash: &[u8],
    context: &AppContext<P, S>,
) {
    let now_ms = context.platform.now_millis();
    if context.mailbox.borrow_mut().hear(packet, node_hash, now_ms) {
        info!("Mailbox: a companion is back");
        context.mailbox_changed.signal(());
    }
}

/// Sends out what is kept for companions that are back, one at a time, and only
/// while the repeater has nothing else to send.
pub(crate) async fn run<P: Platform, S: Storage>(context: &AppContext<P, S>) -> ! {
    let mut delay = context.platform.delay();
    loop {
        context.mailbox_changed.reset();
        if !context.mailbox.borrow().has_due() {
            context.mailbox_changed.wait().await;
            continue;
        }
        let next = match context.outbound.len() {
            0 => {
                let now_ms = context.platform.now_millis();
                context.mailbox.borrow_mut().next(now_ms)
            }
            _ => None,
        };
        let Some(packet) = next else {
            select(delay.delay_ms(IDLE_MS), context.mailbox_changed.wait()).await;
            continue;
        };
        if context.enqueue_outbound(packet).is_err() {
            warn!("Mailbox: outbound queue full");
        }
        delay.delay_ms(PAUSE_MS).await;
    }
}

/// `mailbox`, `mailbox list`, `mailbox add <key>` and `mailbox remove <key>`.
pub(super) async fn command<P: Platform, S: Storage>(
    arguments: &str,
    context: &AppContext<P, S>,
) -> String {
    let (verb, key) = arguments.split_once(' ').unwrap_or((arguments, ""));
    let result = match verb {
        "" => return context.mailbox.borrow().status(),
        "list" => {
            return context.with_config(|config| config.mailbox().list()).await;
        }
        "add" | "remove" => {
            context
                .update_config(|config| match verb {
                    "add" => config.mailbox_mut().add(key.trim()),
                    _ => config.mailbox_mut().remove(key.trim()),
                })
                .await
        }
        _ => return String::from("Error, use mailbox [list|add <pubkey>|remove <pubkey>]"),
    };
    match result {
        Ok(()) => String::from("OK"),
        Err(error) => format!("Error: {error}"),
    }
}

#[cfg(test)]
mod tests;
