//! Measures the village under rising traffic and under spam. Real messages come
//! from the phone, spam from a second transmitter at the other end.
//! `cargo xtask compare-official load` prints the tables.
use crate::{
    group_text, in_region,
    sim::{Firmware, Mesh},
    viewer::{ATTACK, ATTACKER, SPREADERS},
};
use aes::{
    Aes128,
    cipher::{BlockCipherEncrypt, KeyInit},
};
use ed25519_dalek::{Signer, SigningKey};
use hmac::{Hmac, Mac};
use terp_protocol::{
    AdvertAppData, AdvertNodeType, AdvertPayload, DirectEncryptedPayload, GroupEncryptedPayload,
    HashSize, Packet, Path, Payload, RoutePath, RouteType,
};
use sha2::Sha256;
use std::collections::BTreeMap;

const REAL: u8 = b'R';
const SPAM: u8 = b'S';

#[derive(Clone, Copy, Debug, PartialEq)]
// Only the official build measures the attacks.
#[cfg_attr(not(official), allow(dead_code))]
pub enum Attack {
    None,
    /// Ever new group messages.
    Junk,
    /// Ever new group messages on the Public channel, with made-up contents.
    PublicJunk,
    /// New adverts of one node.
    Advert,
    /// Adverts of ever new nodes.
    Nodes,
    /// The newest so many real messages of earlier, sent again.
    Replay(usize),
    /// Ever new flooded direct messages, to and from made-up nodes.
    Direct,
    /// Ever new group messages in another region, `eu`, as of a busy area nearby.
    Region,
}

/// Where the real messages come from, and who repeats them.
#[derive(Clone, Copy, Debug, PartialEq)]
// Only the official build measures the others.
#[cfg_attr(not(official), allow(dead_code))]
pub enum Village {
    /// One phone.
    Phone,
    /// The same, with everything half as far apart.
    Dense,
    /// The phone and three other places.
    Spread,
    /// As `Spread`, and every other repeater runs the official firmware.
    Mixed,
    /// One phone, whose messages are direct messages to contacts it has no
    /// route to, so that it floods them.
    Direct,
    /// One phone, whose messages are in another region than the repeaters' own: `eu`.
    Abroad,
}

#[derive(Clone, Copy, Debug)]
pub struct Load {
    pub village: Village,
    pub real_per_minute: u64,
    pub attack: Attack,
    pub attack_per_minute: u64,
    /// Traffic before anything is counted, and the time that is counted.
    pub warmup_ms: u64,
    pub measure_ms: u64,
    /// A message that takes longer to reach a repeater counts as lost.
    pub window_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measured {
    /// Percentage of the repeaters that real messages reached.
    pub delivered: f64,
    /// Seconds from sending until a repeater has a message.
    pub delay: f64,
    /// Percentage of the time a repeater is transmitting.
    pub airtime: f64,
    pub messages: usize,
}

/// The airtime of a phone, which runs the official firmware: spreading factor 7
/// at 62.5 kHz, coding rate 4/5 and 32 preamble symbols, as in `shim.cpp`.
pub fn airtime_ms(len: usize) -> u32 {
    let symbols = 44.25 + ((8 * len + 16).div_ceil(28) * 5) as f64;
    (symbols * 2.048) as u32
}

/// A flood with 2-byte path hashes in region `nl`, as the Dutch mesh sends.
fn flood(payload: Payload) -> Vec<u8> {
    flood_in(payload, "nl")
}

fn flood_in(payload: Payload, region: &str) -> Vec<u8> {
    let packet = Packet {
        route_type: RouteType::Flood,
        transport_codes: None,
        path: RoutePath::Normal(Path::new(HashSize::Two, Vec::new()).unwrap()),
        payload,
    };
    in_region(&packet.encode().unwrap(), region)
}

/// A group message that no other call gives, of the size of `group_text`.
pub fn message(kind: u8, id: u32) -> Vec<u8> {
    message_in(kind, id, "nl")
}

fn message_in(kind: u8, id: u32, region: &str) -> Vec<u8> {
    let mut ciphertext = vec![kind; 32];
    ciphertext[1..5].copy_from_slice(&id.to_le_bytes());
    let Payload::GroupText(text) = Packet::decode(&group_text(0)).unwrap().payload else {
        unreachable!()
    };
    flood_in(
        Payload::GroupText(GroupEncryptedPayload { ciphertext, ..text }),
        region,
    )
}

/// A group message on the Public channel, sealed with its key as the official
/// firmware does: AES-128 in blocks, then the start of an HMAC-SHA256.
pub fn public_message(plaintext: &[u8]) -> Vec<u8> {
    let key = hex_key("8b3387e9c5cdea6ac9e5edbaa115cd72");
    let mut ciphertext = plaintext.to_vec();
    ciphertext.resize(plaintext.len().next_multiple_of(16), 0);
    let cipher = Aes128::new_from_slice(&key).unwrap();
    for block in ciphertext.as_chunks_mut::<16>().0 {
        cipher.encrypt_block(block.into());
    }
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&key).unwrap();
    mac.update(&ciphertext);
    let digest = mac.finalize().into_bytes();
    flood(Payload::GroupText(GroupEncryptedPayload {
        channel_hash: 0x11,
        mac: [digest[0], digest[1]],
        ciphertext,
    }))
}

fn hex_key(hex: &str) -> [u8; 16] {
    std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
}

/// A text on the Public channel as an app sends it.
pub fn public_text(timestamp: u32, text: &str) -> Vec<u8> {
    public_message(&[&timestamp.to_le_bytes()[..], &[0], text.as_bytes()].concat())
}

/// Made-up contents on the Public channel, as long as `message`.
pub fn public_junk(id: u32) -> Vec<u8> {
    let mut random = Random(u64::from(id).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let plaintext: Vec<u8> = (0..32).map(|_| random.below(256) as u8).collect();
    public_message(&plaintext)
}

/// A flooded direct message that no other call gives, with as much text as `message`.
pub fn direct_message(kind: u8, id: u32) -> Vec<u8> {
    let [to, from, ..] = id.wrapping_mul(0x9e37_79b9).to_le_bytes();
    direct_message_between(to, from, kind, id)
}

pub fn direct_message_between(destination_hash: u8, source_hash: u8, kind: u8, id: u32) -> Vec<u8> {
    let mut ciphertext = vec![kind; 32];
    ciphertext[1..5].copy_from_slice(&id.to_le_bytes());
    flood(Payload::TextMessage(DirectEncryptedPayload {
        destination_hash,
        source_hash,
        mac: [kind, kind],
        ciphertext,
    }))
}

pub fn advert(node: u32, timestamp: u32) -> Vec<u8> {
    let mut seed = [SPAM; 32];
    seed[..4].copy_from_slice(&node.to_le_bytes());
    let key = SigningKey::from_bytes(&seed);
    let public_key = key.verifying_key().to_bytes();
    let app_data = AdvertAppData {
        node_type: AdvertNodeType::Chat,
        location: None,
        feature1: None,
        feature2: None,
        name: Some(format!("spam {node}")),
    };
    let signed = [
        &public_key[..],
        &timestamp.to_le_bytes(),
        &app_data.encode().unwrap(),
    ]
    .concat();
    flood(Payload::Advert(AdvertPayload {
        public_key,
        timestamp,
        signature: key.sign(&signed).to_bytes(),
        app_data: Some(app_data),
    }))
}

/// Which real message a packet is, if it is one.
fn real_id(bytes: &[u8]) -> Option<u32> {
    match Packet::decode(bytes).unwrap().payload {
        // Junk on the Public channel can start with any byte.
        Payload::GroupText(text) if text.channel_hash != 0x11 && text.ciphertext[0] == REAL => {
            Some(u32::from_le_bytes(
                text.ciphertext[1..5].try_into().unwrap(),
            ))
        }
        Payload::TextMessage(text) if text.ciphertext[0] == REAL => Some(u32::from_le_bytes(
            text.ciphertext[1..5].try_into().unwrap(),
        )),
        _ => None,
    }
}

/// xorshift64, so a seed gives the same traffic every time.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }
}

/// A transmitter that sends at a steady rate, one packet at a time and only when
/// it hears nothing.
struct Sender {
    node: usize,
    interval: u64,
    /// When the next packet is due, and when it can be tried.
    due: u64,
    ready: u64,
    count: u32,
    random: Random,
}

impl Sender {
    /// One packet every `interval_ms`, the first at a random point in the first
    /// interval. `u64::MAX` never sends.
    fn new(node: usize, interval_ms: u64, start: u64, seed: u32) -> Self {
        let mut random =
            Random((u64::from(seed) << 8 | node as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let due = match interval_ms {
            u64::MAX => u64::MAX,
            _ => start + random.below(interval_ms),
        };
        Self {
            node,
            interval: interval_ms,
            due,
            ready: due,
            count: 0,
            random,
        }
    }

    /// Schedules the next packet, between half and one and a half interval on.
    fn sent(&mut self, end: u64) {
        self.count += 1;
        self.due = self
            .due
            .saturating_add(self.interval / 2)
            .saturating_add(self.random.below(self.interval));
        self.ready = self.due.max(end);
    }
}

/// Runs the traffic of `load` through the village and counts the real messages.
pub fn measure(firmware: Firmware, load: Load, seed: u32) -> Measured {
    let repeaters = ATTACK.transmitter();
    let spreaders = match load.village {
        Village::Phone | Village::Dense | Village::Direct | Village::Abroad => &[],
        Village::Spread | Village::Mixed => SPREADERS,
    };
    let firmwares: Vec<_> = (0..repeaters)
        .map(|node| match (load.village, node % 2) {
            #[cfg(official)]
            (Village::Mixed, 0) => Firmware::OfficialDutch,
            _ => firmware,
        })
        .collect();
    // Everything twice as near, so that nearly all repeaters hear each other.
    let closeness = if load.village == Village::Dense {
        2.0
    } else {
        1.0
    };
    let snr = ATTACK.fading_links_with(spreaders, closeness);
    let links: Vec<_> = snr.iter().map(|&(link, _)| link).collect();
    let mut mesh = Mesh::fading(&firmwares, &links, &snr, seed);
    let start = mesh.world.now.get();
    let counted = start + load.warmup_ms..start + load.warmup_ms + load.measure_ms;
    // Traffic goes on while the last counted messages are still on their way.
    let stop = counted.end + load.window_ms;
    // Together they send `real_per_minute` messages.
    let phones: Vec<usize> = [repeaters]
        .into_iter()
        .chain(ATTACKER + 1..ATTACKER + 1 + spreaders.len())
        .collect();
    let phone_interval = match load.real_per_minute {
        0 => u64::MAX,
        _ => 60_000 * phones.len() as u64 / load.real_per_minute,
    };
    let mut senders: Vec<Sender> = phones
        .iter()
        .map(|&node| Sender::new(node, phone_interval, start, seed))
        .collect();
    let attacks = match load.attack {
        Attack::None => 0,
        _ => load.attack_per_minute,
    };
    let attack_interval = match attacks {
        0 => u64::MAX,
        _ => 60_000 / attacks,
    };
    senders.push(Sender::new(ATTACKER, attack_interval, start, seed));
    // When each real message was first sent, and its bytes to replay.
    let mut real: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut replay = 0;
    loop {
        // The sender that is due first; a phone wins a tie against the attacker.
        let index = senders
            .iter()
            .enumerate()
            .min_by_key(|(_, sender)| sender.ready)
            .map(|(index, _)| index)
            .unwrap();
        let sender = &mut senders[index];
        if sender.ready >= stop {
            break;
        }
        mesh.run_ms(sender.ready - mesh.world.now.get());
        if let Some(end) = mesh.world.busy_until(sender.node) {
            sender.ready = end + 1 + sender.random.below(200);
            continue;
        }
        let now = mesh.world.now.get();
        let bytes = if sender.node == ATTACKER {
            match load.attack {
                Attack::None => None,
                Attack::Junk => Some(message(SPAM, sender.count)),
                Attack::PublicJunk => Some(public_junk(sender.count)),
                Attack::Advert => Some(advert(0, sender.count + 1)),
                Attack::Nodes => Some(advert(sender.count + 1, 1)),
                Attack::Direct => Some(direct_message(SPAM, sender.count)),
                Attack::Region => Some(message_in(SPAM, sender.count, "eu")),
                // Oldest first, and round again. Twice the window old, so a replay
                // can't pass for a slow message.
                Attack::Replay(recording) => {
                    let old = real.partition_point(|(sent, _)| sent + 2 * load.window_ms <= now);
                    let first = old.saturating_sub(recording);
                    (old > 0).then(|| {
                        if replay < first || replay >= old {
                            replay = first;
                        }
                        replay += 1;
                        real[replay - 1].1.clone()
                    })
                }
            }
        } else {
            let bytes = match load.village {
                Village::Direct => direct_message(REAL, real.len() as u32),
                Village::Abroad => message_in(REAL, real.len() as u32, "eu"),
                _ => message(REAL, real.len() as u32),
            };
            real.push((now, bytes.clone()));
            Some(bytes)
        };
        let end = match bytes {
            Some(bytes) => mesh
                .world
                .transmit(sender.node, &bytes, airtime_ms(bytes.len())),
            None => now,
        };
        sender.sent(end);
    }
    mesh.run_ms(stop - mesh.world.now.get());

    let sent = mesh.world.sent.borrow();
    let mut arrivals = BTreeMap::new();
    let mut airtime = 0;
    for (index, packet) in sent.iter().enumerate().skip(mesh.started) {
        if packet.from < repeaters && counted.contains(&packet.start) {
            airtime += packet.end - packet.start;
        }
        let Some(id) = real_id(&packet.bytes) else {
            continue;
        };
        let first = real[id as usize].0;
        if !counted.contains(&first) || packet.end > first + load.window_ms {
            continue;
        }
        for node in 0..repeaters {
            if mesh.world.received(node, index) {
                arrivals.entry((id, node)).or_insert(packet.end - first);
            }
        }
    }
    let messages = real
        .iter()
        .filter(|(sent, _)| counted.contains(sent))
        .count();
    Measured {
        delivered: 100.0 * arrivals.len() as f64 / (messages * repeaters) as f64,
        delay: arrivals.values().sum::<u64>() as f64 / arrivals.len().max(1) as f64 / 1000.0,
        airtime: 100.0 * airtime as f64 / (load.measure_ms * repeaters as u64) as f64,
        messages,
    }
}

#[cfg(official)]
#[path = "load/capacity.rs"]
mod capacity;
mod chart;
mod delivery;
#[cfg(official)]
#[path = "load/table.rs"]
mod table;

#[test]
fn real_messages_are_counted_and_spam_is_not() {
    let quiet = Load {
        village: Village::Phone,
        real_per_minute: 6,
        attack: Attack::None,
        attack_per_minute: 12,
        warmup_ms: 0,
        measure_ms: 30_000,
        window_ms: 10_000,
    };
    let alone = measure(Firmware::OursDutch, quiet, 1);
    assert!((2..=4).contains(&alone.messages), "{alone:?}");
    assert!(alone.delivered > 90.0, "{alone:?}");
    assert!(alone.delay > 0.2 && alone.delay < 5.0, "{alone:?}");
    let attack = Attack::Junk;
    let spammed = measure(Firmware::OursDutch, Load { attack, ..quiet }, 1);
    assert_eq!(spammed.messages, alone.messages);
    assert!(spammed.delivered <= 100.0, "{spammed:?}");
    assert!(spammed.airtime > 1.5 * alone.airtime, "{spammed:?}");
    let village = Village::Spread;
    let spread = measure(Firmware::OursDutch, Load { village, ..quiet }, 1);
    assert!((1..=6).contains(&spread.messages), "{spread:?}");
    assert!(
        spread.delivered > 80.0 && spread.delivered <= 100.0,
        "{spread:?}"
    );
    assert_eq!(real_id(&message(REAL, 7)), Some(7));
    assert_eq!(real_id(&message(SPAM, 7)), None);
    assert_eq!(real_id(&public_junk(7)), None);
    assert_eq!(public_junk(7).len(), message(SPAM, 7).len());
    assert_eq!(real_id(&advert(1, 1)), None);
    assert_eq!(real_id(&direct_message(REAL, 7)), Some(7));
    assert_eq!(real_id(&direct_message(SPAM, 7)), None);
    assert_eq!(real_id(&message_in(REAL, 7, "eu")), Some(7));
    assert_eq!(message_in(REAL, 7, "eu").len(), message(REAL, 7).len());
    // Its two hashes take a byte more than a channel hash.
    assert_eq!(direct_message(SPAM, 7).len(), message(SPAM, 7).len() + 1);
}
