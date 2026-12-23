//! What the room does with the packets sent to it.
use super::{Room, ack_hash, post};
use crate::app::{AppContext, acl, cli, config::AppConfig, crypto, remote::ReplyRoute};
use crate::platform::{Platform, Storage};
use alloc::vec::Vec;
use defmt::info;
use terp_protocol::{
    AckPayload, PERM_ACL_ADMIN, PERM_ACL_GUEST, PERM_ACL_READ_WRITE, Packet, Path, PathPlaintext,
    Payload, PayloadKind, RepeaterLoginResponsePlaintext, RoutePath, RouteType, TextType,
};

const REQ_KEEP_ALIVE: u8 = 0x02;
/// The answer to a login should arrive before the first post.
const LOGIN_HOLD_MS: u64 = 2_000;
const FIRMWARE_LEVEL: u8 = 1;

/// A decrypted packet, with the zeroes that pad it.
struct Opened {
    sender: [u8; 32],
    secret: [u8; 32],
    plaintext: Vec<u8>,
}

impl Room {
    fn decrypt(&self, packet: &Packet) -> Option<Opened> {
        match &packet.payload {
            Payload::AnonymousRequest(payload) => {
                let opened = crypto::decrypt_anonymous_request(payload, &self.identity)?;
                Some(Opened {
                    sender: opened.sender_pubkey,
                    secret: opened.shared_secret,
                    plaintext: opened.plaintext,
                })
            }
            Payload::Path(payload) | Payload::Request(payload) | Payload::TextMessage(payload) => {
                if payload.destination_hash != self.identity.public_key()[0] {
                    return None;
                }
                self.members
                    .0
                    .iter()
                    .filter(|member| member.key[0] == payload.source_hash)
                    .find_map(|member| {
                        Some(Opened {
                            sender: member.key,
                            secret: member.secret,
                            plaintext: crypto::open_direct(&member.secret, payload)?,
                        })
                    })
            }
            _ => None,
        }
    }
}

/// Whether a packet is for the room, without doing anything with it.
pub(in crate::app) fn is_for_room<P: Platform, S: Storage>(
    packet: &Packet,
    context: &AppContext<P, S>,
) -> bool {
    let room = context.room.borrow();
    room.open && room.decrypt(packet).is_some()
}

/// Handles a packet if it's for the room. The first value says whether it was,
/// and the second is the answer.
pub(in crate::app) async fn handle<P: Platform, S: Storage>(
    packet: &Packet,
    context: &AppContext<P, S>,
) -> (bool, Option<Vec<u8>>) {
    if !context.room.borrow().open || !has_arrived(packet) {
        return (false, None);
    }
    let ack = match &packet.payload {
        Payload::Ack(ack) => Some(&ack.ack_hash),
        Payload::Multipart(part) if part.sub_type == PayloadKind::Ack => Some(&part.sub_payload),
        _ => None,
    };
    if let Some(ack) = ack {
        let confirmed = confirm(ack, context);
        // Other copies of it aren't to be repeated.
        if confirmed && let Ok(signature) = packet.dedup_signature() {
            context.seen_packets.borrow_mut().touch(signature);
        }
        return (confirmed, None);
    }
    let Some(opened) = context.room.borrow().decrypt(packet) else {
        return (false, None);
    };
    (true, answer(packet, &opened, context).await)
}

/// A flood, or a packet at the end of its route. The repeater doesn't pass on
/// floods for the room, so no route to the room has the repeater in it.
fn has_arrived(packet: &Packet) -> bool {
    packet.route_type.is_flood()
        || packet
            .normal_path()
            .is_some_and(|path| path.hop_count() == 0)
}

fn confirm<P: Platform, S: Storage>(ack: &[u8], context: &AppContext<P, S>) -> bool {
    let confirmed = context.room.borrow_mut().confirm(ack);
    if confirmed {
        context.room_changed.signal(());
    }
    confirmed
}

async fn answer<P: Platform, S: Storage>(
    packet: &Packet,
    opened: &Opened,
    context: &AppContext<P, S>,
) -> Option<Vec<u8>> {
    // A flood arrives over every route. Its other copies are no new packets.
    let signature = packet.dedup_signature().ok()?;
    if context.is_seen_or_pending(signature) {
        return None;
    }
    context.seen_packets.borrow_mut().touch(signature);

    let denied = context
        .with_config(|config| config.acl().role(&opened.sender) == Some(acl::Role::Deny))
        .await;
    let region = cli::reply_region(packet, context).await;
    if denied || packet.route_type.is_flood() && region.is_none() {
        return None;
    }
    let reply = match packet.payload.kind() {
        PayloadKind::AnonymousRequest => login(packet, opened, context).await,
        PayloadKind::Path => {
            learn_path(opened, context);
            None
        }
        PayloadKind::Request => request(packet, opened, context).await,
        PayloadKind::TextMessage => message(opened, context).await,
        _ => None,
    };
    context.room_changed.signal(());
    cli::scope_reply(reply?, region, context).await
}

/// What a login gives, or `None` if it's refused. An empty room password lets
/// everyone post.
fn role_for(password: &str, sender: &[u8; 32], config: &AppConfig) -> Option<u8> {
    let known_admin = config.acl().role(sender) == Some(acl::Role::Admin);
    if password == config.remote_cli_password() || known_admin && password.is_empty() {
        Some(PERM_ACL_ADMIN)
    } else if password == config.room().password {
        Some(PERM_ACL_READ_WRITE)
    } else {
        config.room().read_only.then_some(PERM_ACL_GUEST)
    }
}

async fn login<P: Platform, S: Storage>(
    packet: &Packet,
    opened: &Opened,
    context: &AppContext<P, S>,
) -> Option<Vec<u8>> {
    let timestamp = word(&opened.plaintext, 0)?;
    let since = word(&opened.plaintext, 4)?;
    let password = text_of(opened.plaintext.get(8..)?)?;
    let role = context
        .with_config(|config| role_for(password, &opened.sender, config))
        .await;
    let now_ms = context.platform.now_millis();
    let (role, route) = {
        let mut room = context.room.borrow_mut();
        let known = room.members.find(&opened.sender).map(|member| member.role);
        // An app that logs in again can leave the password out.
        let again = known.filter(|_| password.is_empty());
        let role = again.or(role)?;
        let hash_size = packet.normal_path()?.hash_size();
        let member =
            room.members
                .admit(&opened.sender, &opened.secret, ReplyRoute::Flood(hash_size))?;
        if timestamp <= member.last_timestamp {
            return None;
        }
        member.last_timestamp = timestamp;
        member.role = role;
        if again.is_none() {
            member.since = since;
            member.pending = None;
        }
        if packet.route_type.is_flood() {
            // The member sends its route back after our answer.
            member.route = ReplyRoute::Flood(hash_size);
        }
        member.seen(now_ms);
        member.unsaved = true;
        let route = member.route.clone();
        room.hold_until_ms = now_ms + LOGIN_HOLD_MS;
        (role, route)
    };
    info!("Room: login with role {}", role);
    let response = RepeaterLoginResponsePlaintext {
        server_timestamp: context.platform.now_seconds(),
        keep_alive_interval: 0,
        legacy_permissions: match role {
            PERM_ACL_ADMIN => 1,
            PERM_ACL_GUEST => 2,
            _ => 0,
        },
        acl_permissions: role,
        nonce: context.platform.random_u32().to_le_bytes(),
        firmware_version_level: FIRMWARE_LEVEL,
    };
    respond(packet, opened, &response.encode(), route, context)
}

/// An answer to a login or request. For a flood it holds the route it took, so
/// that the member can use that from then on.
fn respond<P: Platform, S: Storage>(
    packet: &Packet,
    opened: &Opened,
    plaintext: &[u8],
    route: ReplyRoute,
    context: &AppContext<P, S>,
) -> Option<Vec<u8>> {
    let room_key = *context.room.borrow().identity.public_key();
    if packet.route_type.is_flood() {
        let route = packet.normal_path()?.clone();
        return crypto::encode_path_response_packet(
            &opened.secret,
            &opened.sender,
            &room_key,
            plaintext,
            route,
        )?
        .encode()
        .ok();
    }
    crypto::encode_response_plaintext(&opened.secret, &opened.sender, &room_key, plaintext, route)
}

fn learn_path<P: Platform, S: Storage>(opened: &Opened, context: &AppContext<P, S>) {
    let Ok(path) = PathPlaintext::decode(&opened.plaintext) else {
        return;
    };
    if let Some(member) = context.room.borrow_mut().members.find(&opened.sender) {
        let route = ReplyRoute::Direct(path.path);
        member.unsaved |= member.route != route;
        member.route = route;
        member.last_seen_ms = context.platform.now_millis();
    }
    if path.extra_type == Some(PayloadKind::Ack) {
        confirm(&path.extra_payload, context);
    }
}

async fn message<P: Platform, S: Storage>(
    opened: &Opened,
    context: &AppContext<P, S>,
) -> Option<Vec<u8>> {
    let timestamp = word(&opened.plaintext, 0)?;
    let kind = TextType::from_bits(opened.plaintext.get(4)? >> 2);
    let text = text_of(&opened.plaintext[5..])?;
    if text.is_empty() {
        return None;
    }
    let (role, route, is_retry) = {
        let now_ms = context.platform.now_millis();
        let mut room = context.room.borrow_mut();
        let member = room.members.find(&opened.sender)?;
        if timestamp < member.last_timestamp {
            return None;
        }
        let is_retry = timestamp == member.last_timestamp;
        let is_post = kind == TextType::Plain && member.role != PERM_ACL_GUEST;
        // Without an answer, the app tells its user that it failed.
        if is_post && !is_retry && !member.limit.allow(now_ms) {
            return None;
        }
        member.last_timestamp = timestamp;
        member.seen(now_ms);
        (member.role, member.route.clone(), is_retry)
    };
    match kind {
        TextType::CliData if role == PERM_ACL_ADMIN && !is_retry => {
            let room_key = *context.room.borrow().identity.public_key();
            let keys = (&opened.secret, &opened.sender, &room_key);
            cli::answer_admin(text, timestamp, keys, route, context).await
        }
        TextType::Plain if role != PERM_ACL_GUEST => {
            if !is_retry {
                post(opened.sender, text, context).await;
            }
            let ack = ack_hash(&opened.plaintext[..5 + text.len()], &opened.sender);
            encode_ack(ack.to_vec(), route)
        }
        _ => None,
    }
}

async fn request<P: Platform, S: Storage>(
    packet: &Packet,
    opened: &Opened,
    context: &AppContext<P, S>,
) -> Option<Vec<u8>> {
    let timestamp = word(&opened.plaintext, 0)?;
    let data = opened.plaintext.get(4..)?;
    let is_keep_alive = data.first() == Some(&REQ_KEEP_ALIVE) && packet.route_type.is_direct();
    let (role, route, waiting, posted, pushed) = {
        let mut room = context.room.borrow_mut();
        let room = &mut *room;
        let member = room.members.find(&opened.sender)?;
        if timestamp < member.last_request {
            return None;
        }
        member.last_request = timestamp;
        member.seen(context.platform.now_millis());
        if is_keep_alive {
            // The last post it has, if it says so.
            if let Some(since) = word(data, 1).filter(|since| *since > 0) {
                member.since = since;
            }
            member.pending = None;
        }
        let waiting = room.posts.waiting_for(member) as u8;
        let route = member.route.clone();
        (member.role, route, waiting, room.posted, room.pushed)
    };
    if is_keep_alive {
        // Never flooded: apps send these every few minutes.
        let ReplyRoute::Direct(_) = route else {
            return None;
        };
        let mut ack = ack_hash(opened.plaintext.get(..9)?, &opened.sender).to_vec();
        ack.push(waiting);
        return encode_ack(ack, route);
    }
    let is_admin = role == PERM_ACL_ADMIN;
    let response = cli::room_response(timestamp, data, is_admin, [posted, pushed], context)?;
    respond(packet, opened, &response, route, context)
}

fn encode_ack(ack_hash: Vec<u8>, route: ReplyRoute) -> Option<Vec<u8>> {
    let (route_type, path) = match route {
        ReplyRoute::Direct(path) => (RouteType::Direct, path),
        ReplyRoute::Flood(size) => (RouteType::Flood, Path::new(size, Vec::new()).ok()?),
    };
    Packet {
        route_type,
        transport_codes: None,
        path: RoutePath::Normal(path),
        payload: Payload::Ack(AckPayload { ack_hash }),
    }
    .encode()
    .ok()
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// The text up to the zeroes after it.
fn text_of(bytes: &[u8]) -> Option<&str> {
    let end = bytes.iter().position(|byte| *byte == 0);
    core::str::from_utf8(&bytes[..end.unwrap_or(bytes.len())]).ok()
}
