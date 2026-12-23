use super::*;
use crate::app::identity::{Identity, PrivateKey};
use alloc::vec;
use terp_protocol::{AckPayload, AdvertPayload, HashSize};

const NODE: [u8; 1] = [0x77];
const SENDER: u8 = 0x55;
const HOUR: u64 = 60 * 60 * 1000;

fn owner() -> Identity {
    Identity::from_private_key(PrivateKey::Seed([9; 32]))
}

fn mailbox() -> Mailbox {
    let mut owners = Owners::default();
    let key: String = owner()
        .public_key()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    owners.add(&key).unwrap();
    Mailbox::new(&owners)
}

/// A message whose blocks are filled with these bytes, over `hops`.
fn message(route_type: RouteType, hops: &[u8], blocks: &[u8]) -> Packet {
    let ciphertext: Vec<u8> = blocks.iter().flat_map(|b| [*b; BLOCK]).collect();
    packet(
        route_type,
        hops,
        Payload::TextMessage(DirectEncryptedPayload {
            destination_hash: owner().public_key()[0],
            source_hash: SENDER,
            mac: [blocks[0], blocks.len() as u8],
            ciphertext,
        }),
    )
}

fn packet(route_type: RouteType, hops: &[u8], payload: Payload) -> Packet {
    Packet {
        route_type,
        transport_codes: None,
        path: RoutePath::Normal(Path::new(HashSize::One, hops.to_vec()).unwrap()),
        payload,
    }
}

fn advert(timestamp: u32, hops: &[u8]) -> Packet {
    let signed = [&owner().public_key()[..], &timestamp.to_le_bytes()].concat();
    let advert = AdvertPayload {
        public_key: *owner().public_key(),
        timestamp,
        signature: owner().sign(&signed),
        app_data: None,
    };
    packet(RouteType::Flood, hops, Payload::Advert(advert))
}

fn ack(route_type: RouteType, hops: &[u8], id: u8) -> Packet {
    let ack_hash = vec![id; 4];
    packet(route_type, hops, Payload::Ack(AckPayload { ack_hash }))
}

#[test]
fn a_message_goes_out_unchanged_when_its_owner_is_back() {
    let mut mailbox = mailbox();
    let kept = message(RouteType::Flood, &[1, 2], &[7, 8]);
    assert!(!mailbox.hear(&kept, &NODE, 0));
    assert_eq!(mailbox.next(1), None);
    // An advert over another repeater, or with a wrong signature.
    assert!(!mailbox.hear(&advert(10, &[3]), &NODE, HOUR));
    let mut forged = advert(10, &[]);
    if let Payload::Advert(advert) = &mut forged.payload {
        advert.signature[0] ^= 1;
    }
    assert!(!mailbox.hear(&forged, &NODE, HOUR));

    assert!(mailbox.hear(&advert(10, &[]), &NODE, HOUR));
    let sent = Packet::decode(&mailbox.next(HOUR).unwrap()).unwrap();
    assert_eq!(sent.payload, kept.payload);
    assert_eq!(sent.route_type, RouteType::Direct);
    assert_eq!(sent.normal_path().unwrap().hop_count(), 0);
    mailbox.hear(&ack(RouteType::Flood, &[], 1), &NODE, HOUR + 500);
    assert_eq!(
        mailbox.status(),
        "> 1 companions, 0 messages kept, 1 delivered"
    );
    // The same advert again.
    assert!(!mailbox.hear(&advert(10, &[]), &NODE, HOUR));
}

#[test]
fn what_the_companion_got_itself_is_dropped() {
    // A flood is answered with a path, a message over a route with an ACK.
    let mut mailbox = mailbox();
    mailbox.hear(&message(RouteType::Flood, &[1], &[1, 2]), &NODE, 0);
    let path = DirectEncryptedPayload {
        destination_hash: SENDER,
        source_hash: owner().public_key()[0],
        mac: [0; 2],
        ciphertext: vec![0; BLOCK],
    };
    let path = packet(RouteType::Flood, &[], Payload::Path(path));
    mailbox.hear(&path, &NODE, 2_000);
    assert!(mailbox.letters.is_empty());
    // A neighbour repeats the message after that.
    mailbox.hear(&message(RouteType::Flood, &[1, 4], &[1, 2]), &NODE, 3_000);
    assert!(mailbox.letters.is_empty());

    mailbox.hear(&message(RouteType::Direct, &NODE, &[3, 4]), &NODE, 10_000);
    // One between others, and one that comes too late.
    mailbox.hear(&ack(RouteType::Direct, &[5], 2), &NODE, 11_000);
    mailbox.hear(&ack(RouteType::Direct, &NODE, 3), &NODE, 10_000 + ACK_MS);
    assert_eq!(mailbox.letters.len(), 1);
    mailbox.letters[0].ack_until_ms = 40_000;
    mailbox.hear(&message(RouteType::Direct, &NODE, &[5, 6]), &NODE, 30_500);
    mailbox.hear(&ack(RouteType::Direct, &NODE, 4), &NODE, 31_000);
    // The same confirmation once more is not for the message before it.
    mailbox.hear(&ack(RouteType::Direct, &NODE, 4), &NODE, 31_500);
    assert_eq!(mailbox.letters.len(), 1);
    assert_eq!(mailbox.letters[0].payload.mac[0], 3);
}

#[test]
fn a_retry_takes_the_place_of_the_message() {
    let mut mailbox = mailbox();
    for (at, blocks) in [(0, [1, 9]), (20_000, [2, 9]), (40_000, [3, 9])] {
        mailbox.hear(&message(RouteType::Flood, &[], &blocks), &NODE, at);
    }
    assert_eq!(mailbox.letters.len(), 1);
    assert_eq!(mailbox.letters[0].payload.mac[0], 3);
    // The same text much later, another one, and short ones, which can't be told apart.
    mailbox.hear(&message(RouteType::Flood, &[], &[4, 9]), &NODE, HOUR);
    mailbox.hear(&message(RouteType::Flood, &[], &[5, 8]), &NODE, HOUR);
    mailbox.hear(&message(RouteType::Flood, &[], &[6]), &NODE, HOUR);
    mailbox.hear(&message(RouteType::Flood, &[], &[7]), &NODE, HOUR);
    assert_eq!(mailbox.letters.len(), 5);
}

#[test]
fn messages_go_out_one_by_one_and_not_for_ever() {
    let mut mailbox = mailbox();
    for n in 1..=2 {
        mailbox.hear(&message(RouteType::Flood, &[], &[n]), &NODE, 0);
    }
    let mut sent = 0;
    for round in 1..=5_u32 {
        let start = u64::from(round) * HOUR;
        mailbox.hear(&advert(round, &[]), &NODE, start);
        for step in 0..100 {
            sent += usize::from(mailbox.next(start + step * 1_000).is_some());
            assert!(sent <= (round as usize - 1) * 2 + step as usize / 10 + 1);
        }
    }
    assert_eq!(sent, 2 * usize::from(MAX_SENDS));
    assert!(mailbox.letters.is_empty());
}

#[test]
fn it_keeps_a_bounded_number_for_a_few_days_and_only_for_owners() {
    let mut mailbox = mailbox();
    for n in 0..100 {
        mailbox.hear(&message(RouteType::Flood, &[], &[n]), &NODE, 0);
    }
    assert_eq!(mailbox.letters.len(), MAX_LETTERS);
    assert_eq!(mailbox.letters[0].payload.mac[0], 68);
    let mut other = message(RouteType::Flood, &[], &[200]);
    if let Payload::TextMessage(payload) = &mut other.payload {
        payload.destination_hash ^= 1;
    }
    mailbox.hear(&other, &NODE, 0);
    // Between two other repeaters.
    mailbox.hear(&message(RouteType::Direct, &[1], &[201]), &NODE, 0);
    assert_eq!(mailbox.letters.back().unwrap().payload.mac[0], 99);
    mailbox.next(KEEP_MS);
    assert!(mailbox.letters.is_empty());

    mailbox.hear(&message(RouteType::Flood, &[], &[202]), &NODE, 0);
    mailbox.set_owners(&Owners::default());
    assert!(mailbox.letters.is_empty());
    mailbox.hear(&message(RouteType::Flood, &[], &[203]), &NODE, 0);
    assert!(mailbox.letters.is_empty());
}

#[test]
fn owners_are_read_back_as_written() {
    let keys: Vec<String> = (1..=5).map(|n| format!("{n:02x}").repeat(32)).collect();
    let mut owners = Owners::default();
    assert_eq!(Owners::parse(""), Some(owners.clone()));
    for key in &keys[..4] {
        owners.add(key).unwrap();
    }
    owners.add(&keys[0]).unwrap();
    assert!(owners.add(&keys[4]).is_err());
    assert_eq!(Owners::parse(&owners.text()), Some(owners.clone()));
    let list = owners.list();
    assert!(
        list.len() < 80 && list.ends_with(&keys[3][..SHORT]),
        "{list}"
    );
    owners.remove(&keys[1].to_ascii_uppercase()).unwrap();
    assert!(owners.remove(&keys[1]).is_err());
    owners.remove(&keys[2][..SHORT]).unwrap();
    assert!(owners.remove("").is_err());
    assert!(owners.remove(&keys[0][..SHORT - 1]).is_err());
    assert_eq!(owners.0.len(), 2);
    for bad in ["01", ",", &keys.join(",")] {
        assert_eq!(Owners::parse(bad), None, "{bad}");
    }
}
