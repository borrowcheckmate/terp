//! A room server next to the repeater, with its own key and name. Members log
//! in, post, and get the posts they missed. It answers as the official
//! `simple_room_server` does, so the MeshCore apps use it as any other room.
//!
//! Two things differ: posts and members are kept over a restart, and sending
//! posts waits for everything the repeater has to send.
mod handler;
mod members;
mod posts;
mod saved;
mod settings;

use super::{
    AppContext, RateLimiter, config::AppConfig, crypto, identity::Identity, remote::ReplyRoute,
};
use crate::platform::{Platform, Storage};
use alloc::{format, string::String, vec::Vec};
use defmt::{info, warn};
use embassy_futures::select::select;
use embedded_hal_async::delay::DelayNs;
pub(super) use handler::{handle, is_for_room};
use members::{Member, Members, Pending};
pub use posts::MAX_POSTS;
use posts::Posts;
pub use saved::subject;
pub use settings::{RoomSettings, set};
use sha2::{Digest, Sha256};
use terp_protocol::TextType;

/// Records about members an hour, so that logging in again and again doesn't wear
/// out the flash.
const MAX_SAVES_AN_HOUR: u32 = 120;
const PUSH_INTERVAL_MS: u32 = 1_200;
/// How long to wait when no post can go out now.
const IDLE_MS: u32 = 250;
/// The pause after a post, in times its airtime: a tenth of the time at most.
const PAUSE_AIRTIMES: u32 = 9;
const FLOOD_TIMEOUT_MS: u64 = 12_000;
const DIRECT_TIMEOUT_MS: u64 = 4_000;
const HOP_TIMEOUT_MS: u64 = 2_000;

/// The room's own state. Empty while the room is off.
pub struct Room {
    identity: Identity,
    open: bool,
    members: Members,
    posts: Posts,
    /// Whose turn it is.
    next: usize,
    hold_until_ms: u64,
    posted: u16,
    pushed: u16,
    /// The record of how far members have read, as it is in flash.
    progress: Vec<u8>,
    saves: RateLimiter,
}

impl Room {
    pub fn new(repeater: &Identity) -> Self {
        Self {
            identity: repeater.room(),
            open: false,
            members: Members::default(),
            posts: Posts::default(),
            next: 0,
            hold_until_ms: 0,
            posted: 0,
            pushed: 0,
            progress: Vec::new(),
            saves: RateLimiter::new(MAX_SAVES_AN_HOUR, 3_600_000),
        }
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Ends the sessions of admins, for a new admin password, or of the others,
    /// when who may join changes.
    pub fn log_out(&mut self, admins: bool, except: Option<&[u8; 32]>) {
        self.members.0.retain(|member| {
            (member.role == terp_protocol::PERM_ACL_ADMIN) != admins || except == Some(&member.key)
        });
        // Who stays did so with the old password.
        if let Some(member) = except.and_then(|key| self.members.find(key)) {
            member.unsaved = true;
        }
    }

    pub fn remove(&mut self, key: &[u8; 32]) {
        self.members.0.retain(|member| &member.key != key);
    }

    pub fn status(&self) -> String {
        let key: String = self.identity.public_key()[..4]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!(
            "> {}, key {key}, members {}, posts {}, received {}, sent {}",
            if self.open { "open" } else { "closed" },
            self.members.0.len(),
            self.posts.len(),
            self.posted,
            self.pushed,
        )
    }

    /// Whether some member still has to get or confirm a post.
    fn has_work(&self) -> bool {
        self.members.0.iter().any(|member| {
            !member.is_away() && (member.pending.is_some() || self.posts.waiting_for(member) > 0)
        })
    }

    /// The next record about the members that flash doesn't have yet.
    fn next_save(&mut self, config: &AppConfig, now_ms: u64) -> Option<Vec<u8>> {
        if let Some(index) = self.members.0.iter().position(|member| member.unsaved) {
            if !self.saves.allow(now_ms) {
                return None;
            }
            let member = &mut self.members.0[index];
            member.unsaved = false;
            return saved::encode(member, &self.identity, config);
        }
        // After each post would be a lot of writing.
        if self.members.0.is_empty() || self.has_work() {
            return None;
        }
        let progress = saved::encode_progress(&self.members);
        if progress == self.progress || !self.saves.allow(now_ms) {
            return None;
        }
        self.progress.clone_from(&progress);
        Some(progress)
    }

    /// The next post for the next member in turn, ready to send.
    fn next_push(&mut self, now_ms: u64) -> Option<Vec<u8>> {
        if now_ms < self.hold_until_ms {
            return None;
        }
        let count = self.members.0.len();
        for step in 0..count {
            let index = (self.next + step) % count;
            let member = &mut self.members.0[index];
            if !member.is_ready(now_ms) {
                continue;
            }
            let Some(post) = self.posts.next_for(member, now_ms) else {
                continue;
            };
            self.next = index + 1;
            member.attempt = member.attempt.wrapping_add(1);
            let mut text = post.timestamp.to_le_bytes().to_vec();
            text.push(TextType::SignedPlain.to_bits() << 2 | member.attempt & 3);
            text.extend_from_slice(&post.author[..4]);
            text.extend_from_slice(post.text.as_bytes());
            let timeout_ms = match &member.route {
                ReplyRoute::Flood(_) => FLOOD_TIMEOUT_MS,
                ReplyRoute::Direct(path) => {
                    DIRECT_TIMEOUT_MS + HOP_TIMEOUT_MS * (path.hop_count() as u64 + 1)
                }
            };
            member.pending = Some(Pending {
                ack: ack_hash(&text, &member.key),
                timestamp: post.timestamp,
                until_ms: now_ms + timeout_ms,
            });
            self.pushed = self.pushed.wrapping_add(1);
            return crypto::encode_direct_payload(
                crypto::PayloadKindForEncoding::TextMessage,
                &member.secret,
                &member.key,
                self.identity.public_key(),
                &text,
                member.route.clone(),
            );
        }
        None
    }

    /// Takes a member's confirmation of a post. False if it is another's.
    fn confirm(&mut self, ack: &[u8]) -> bool {
        for member in &mut self.members.0 {
            if let Some(pending) = member
                .pending
                .take_if(|pending| ack.get(..4) == Some(&pending.ack[..]))
            {
                member.since = pending.timestamp;
                member.confirmed();
                return true;
            }
        }
        false
    }
}

/// What the receiver of a message sends back to confirm it.
fn ack_hash(message: &[u8], receiver: &[u8; 32]) -> [u8; 4] {
    let digest = Sha256::new()
        .chain_update(message)
        .chain_update(receiver)
        .finalize();
    [digest[0], digest[1], digest[2], digest[3]]
}

/// Adds a post, in memory and in flash.
pub(super) async fn post<P: Platform, S: Storage>(
    author: [u8; 32],
    text: &str,
    context: &AppContext<P, S>,
) {
    let record = {
        let mut room = context.room.borrow_mut();
        room.posted = room.posted.wrapping_add(1);
        let (now_s, now_ms) = (
            context.platform.now_seconds(),
            context.platform.now_millis(),
        );
        room.posts.add(author, text, now_s, now_ms).encode()
    };
    if let Err(error) = context.storage.lock().await.append_post(&record) {
        warn!("Room: post not saved: {}", defmt::Debug2Format(&error));
    }
    context.room_changed.signal(());
}

/// `room.post <text>`: a post by the room itself.
pub(super) async fn post_as_room<P: Platform, S: Storage>(
    text: &str,
    context: &AppContext<P, S>,
) -> String {
    let author = {
        let room = context.room.borrow();
        if !room.open {
            return String::from("Error: the room is off, see set room on");
        }
        *room.identity.public_key()
    };
    if text.is_empty() {
        return String::from("Error: expected a text");
    }
    post(author, text, context).await;
    String::from("OK")
}

/// Advertises the room, if it is on. Goes with each advert of the repeater.
pub(super) async fn advertise<P: Platform, S: Storage>(flood: bool, context: &AppContext<P, S>) {
    let identity = *context.room.borrow().identity();
    let now_s = context.platform.now_seconds();
    let packet = context
        .with_config(|config| super::discovery::room_advert(config, &identity, flood, now_s))
        .await;
    if let Some(packet) = packet
        && context.enqueue_outbound(packet).is_err()
    {
        warn!("Room: advert queue full");
    }
}

/// Opens and closes the room as `set room` says, and sends out the posts.
pub(crate) async fn run<P: Platform, S: Storage>(context: &AppContext<P, S>) -> ! {
    let mut delay = context.platform.delay();
    loop {
        // Before looking, so that a change meanwhile isn't missed.
        context.room_changed.reset();
        let on = context.with_config(|config| config.room().on).await;
        let open = context.room.borrow().open;
        if on != open {
            let records = match on {
                true => context.storage.lock().await.posts().unwrap_or_default(),
                false => Vec::new(),
            };
            let config = context.config.lock().await;
            let mut room = context.room.borrow_mut();
            room.open = on;
            room.posts = Posts::load(&records);
            room.members = saved::load(&records, &room.identity, &config);
            room.progress = saved::encode_progress(&room.members);
            info!(
                "Room: {}, {} posts, {} members",
                if on { "open" } else { "closed" },
                room.posts.len(),
                room.members.0.len()
            );
        }
        if on {
            save_members(context).await;
        }
        if !on || !context.room.borrow().has_work() {
            context.room_changed.wait().await;
            continue;
        }
        let pause_ms = push(context).await.unwrap_or(IDLE_MS);
        // A new member or post doesn't shorten the pause after a post.
        match pause_ms {
            IDLE_MS => {
                select(delay.delay_ms(IDLE_MS), context.room_changed.wait()).await;
            }
            _ => delay.delay_ms(pause_ms).await,
        }
    }
}

/// Writes what changed about the members to flash.
async fn save_members<P: Platform, S: Storage>(context: &AppContext<P, S>) {
    loop {
        let now_ms = context.platform.now_millis();
        let record = context
            .with_config(|config| context.room.borrow_mut().next_save(config, now_ms))
            .await;
        let Some(record) = record else {
            return;
        };
        if let Err(error) = context.storage.lock().await.append_post(&record) {
            warn!("Room: member not saved: {}", defmt::Debug2Format(&error));
        }
    }
}

/// Sends one post, unless something else waits to be sent. Returns the pause
/// after it.
async fn push<P: Platform, S: Storage>(context: &AppContext<P, S>) -> Option<u32> {
    if context.outbound.len() > 0 {
        return None;
    }
    let packet = context
        .room
        .borrow_mut()
        .next_push(context.platform.now_millis())?;
    let packet = scope_flood(packet, context).await?;
    let airtime_ms = context
        .with_config(|config| config.radio().packet_airtime_ms(packet.len()))
        .await;
    if context.enqueue_outbound(packet).is_err() {
        warn!("Room: outbound queue full");
    }
    Some(PUSH_INTERVAL_MS.max(airtime_ms.saturating_mul(PAUSE_AIRTIMES + 1)))
}

/// A flood goes out in the default region, as our adverts do.
async fn scope_flood<P: Platform, S: Storage>(
    bytes: Vec<u8>,
    context: &AppContext<P, S>,
) -> Option<Vec<u8>> {
    let mut packet = terp_protocol::Packet::decode(&bytes).ok()?;
    if !packet.route_type.is_flood() {
        return Some(bytes);
    }
    context
        .with_config(|config| config.regions().apply_default_scope(&mut packet))
        .await
        .ok()?;
    packet.encode().ok()
}
