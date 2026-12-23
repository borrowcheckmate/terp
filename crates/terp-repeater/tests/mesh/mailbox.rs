//! Direct messages kept for a companion that is away. The companion itself is
//! only an antenna: the official one was tried apart from this, see issue 129.
use crate::{load::advert, room::member::Member, sim::Mesh};
use terp_protocol::{AckPayload, Packet, Path, Payload, RoutePath, RouteType};

const MINUTE: u64 = 60_000;
const OWNER: u32 = 5;

fn key(advert: &[u8]) -> [u8; 32] {
    match Packet::decode(advert).unwrap().payload {
        Payload::Advert(advert) => advert.public_key,
        _ => unreachable!(),
    }
}

/// A repeater with an antenna next to it, for the owner and the sender.
fn scene(command: &str) -> (Mesh, Member) {
    let mut mesh = Mesh::new(1, &[(0, 1)], 1);
    let owner = key(&advert(OWNER, 1));
    let hex: String = owner.iter().map(|byte| format!("{byte:02x}")).collect();
    let answer = mesh.ask(0, &command.replace("<owner>", &hex));
    assert!(answer.contains("OK"), "{answer}");
    mesh.run_ms(5_000);
    (mesh, Member::new(101, owner))
}

/// The messages that went out without a route.
fn delivered(mesh: &Mesh) -> Vec<Payload> {
    mesh.sent_by(0)
        .into_iter()
        .filter(|packet| {
            packet.route_type.is_direct() && matches!(packet.payload, Payload::TextMessage(_))
        })
        .map(|packet| packet.payload)
        .collect()
}

fn hear(mesh: &mut Mesh, bytes: &[u8], then_ms: u64) {
    mesh.inject(bytes);
    mesh.run_ms(then_ms);
}

fn ack(id: u8) -> Vec<u8> {
    Packet {
        route_type: RouteType::Flood,
        transport_codes: None,
        path: RoutePath::Normal(Path::empty()),
        payload: Payload::Ack(AckPayload {
            ack_hash: vec![id; 4],
        }),
    }
    .encode()
    .unwrap()
}

#[test]
fn messages_wait_for_the_companion_to_be_back() {
    let (mut mesh, mut sender) = scene("mailbox add <owner>");
    let texts = [
        "are you there? it is about tonight",
        "never mind, see you tomorrow",
    ];
    let sent = texts.map(|text| sender.post(text).0);
    for bytes in &sent {
        hear(&mut mesh, bytes, 10 * MINUTE);
    }
    assert!(mesh.ask(0, "mailbox").contains("2 messages kept"));
    assert!(delivered(&mesh).is_empty());

    hear(&mut mesh, &advert(OWNER, 10), 5_000);
    assert_eq!(delivered(&mesh).len(), 1);
    hear(&mut mesh, &ack(1), 5_000);
    assert_eq!(delivered(&mesh).len(), 2);
    hear(&mut mesh, &ack(2), MINUTE);
    let expected = sent.map(|bytes| Packet::decode(&bytes).unwrap().payload);
    assert_eq!(delivered(&mesh), expected);
    let status = mesh.ask(0, "mailbox");
    assert!(status.contains("0 messages kept, 2 delivered"), "{status}");

    hear(&mut mesh, &advert(OWNER, 20), MINUTE);
    assert_eq!(delivered(&mesh).len(), 2);
}

#[test]
fn nothing_is_kept_for_others() {
    // Someone else's key, so that the owner of the messages isn't registered.
    let (mut mesh, mut sender) = scene(&format!("mailbox add {}", "00".repeat(32)));
    hear(
        &mut mesh,
        &sender.post("a message for someone else").0,
        MINUTE,
    );
    assert!(mesh.ask(0, "mailbox").contains("0 messages kept"));
    hear(&mut mesh, &advert(OWNER, 10), MINUTE);
    assert!(delivered(&mesh).is_empty());
}

#[test]
fn removing_a_companion_forgets_its_messages() {
    let (mut mesh, mut sender) = scene("mailbox add <owner>");
    hear(&mut mesh, &sender.post("a message for the owner").0, MINUTE);
    assert!(mesh.ask(0, "mailbox").contains("1 messages kept"));
    let list = mesh.ask(0, "mailbox list");
    let owner = list.split("> ").nth(1).unwrap()[..16].to_owned();
    assert!(
        mesh.ask(0, "export config all")
            .contains(&format!("mailbox={owner}"))
    );
    assert!(
        mesh.ask(0, &format!("mailbox remove {owner}"))
            .contains("OK")
    );
    let status = mesh.ask(0, "mailbox");
    assert!(status.contains("0 companions, 0 messages kept"), "{status}");
}
