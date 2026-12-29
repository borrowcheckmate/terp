//! Runs several complete repeaters on a simulated radio channel and clock.
//! Time jumps to the next deadline, so minutes of mesh traffic take
//! milliseconds and every run is repeatable.
//!
//! Not simulated: the hardware watchdog, storage, noise and the capture effect.
mod battery;
mod busy;
mod clock;
mod compare;
mod console;
mod delivery;
mod load;
#[cfg(official)]
#[path = "official/tests.rs"]
mod official;
mod remote;
mod room;
mod sim;
mod viewer;

use terp_protocol::{
    ControlMessage, GroupEncryptedPayload, Packet, Path, Payload, RoutePath, RouteType,
    TransportCodes, derive_transport_code,
};
use terp_repeater::app::discovery::discover_neighbours_request;
use sha2::{Digest, Sha256};
use sim::{Firmware, Mesh};

fn group_text(id: u8) -> Vec<u8> {
    Packet {
        route_type: RouteType::Flood,
        transport_codes: None,
        path: RoutePath::Normal(Path::empty()),
        payload: Payload::GroupText(GroupEncryptedPayload {
            channel_hash: 1,
            mac: [id; 2],
            ciphertext: vec![id; 32],
        }),
    }
    .encode()
    .unwrap()
}

/// The flood with the transport code of a public region.
fn in_region(bytes: &[u8], region: &str) -> Vec<u8> {
    let mut packet = Packet::decode(bytes).unwrap();
    let key = Sha256::digest(format!("#{region}"));
    let code = derive_transport_code(
        key[..16].try_into().unwrap(),
        packet.payload.kind(),
        &packet.payload.encode().unwrap(),
    );
    packet.route_type = RouteType::TransportFlood;
    packet.transport_codes = Some(TransportCodes::new(code));
    packet.encode().unwrap()
}

/// With the Dutch setup, a line repeats a message in `nl`, but not one without
/// a region or in a region it doesn't have.
fn only_its_regions_are_repeated(firmware: &[Firmware]) {
    let firmware: Vec<_> = firmware.iter().copied().cycle().take(3).collect();
    let mut mesh = Mesh::running(&firmware, &[(3, 0), (0, 1), (1, 2)], 1);
    mesh.inject(&group_text(1));
    mesh.run_ms(60_000);
    mesh.inject(&in_region(&group_text(2), "de"));
    mesh.run_ms(60_000);
    for node in 0..3 {
        assert_eq!(mesh.sent_by(node), [], "{firmware:?} node {node}");
    }
    mesh.send_text(3);
    mesh.run_ms(60_000);
    for node in 0..3 {
        let sent = mesh.sent_by(node);
        assert_eq!(sent.len(), 1, "{firmware:?} node {node}");
        assert_eq!(hops(&sent[0]), node + 1);
    }
}

#[test]
fn regions_limit_what_is_repeated() {
    only_its_regions_are_repeated(&[Firmware::OursDutch]);
}

#[test]
fn what_is_passed_on_and_what_not_is_counted_once() {
    // The second repeater sends its copies back to the first.
    let mut mesh = Mesh::running(&[Firmware::OursDutch; 2], &[(2, 0), (0, 1)], 1);
    mesh.send_text(2);
    mesh.run_ms(60_000);
    for _ in 0..3 {
        mesh.inject(&in_region(&group_text(2), "de"));
        mesh.run_ms(10_000);
    }
    let stats = mesh.ask(0, "stats-forward");
    let counts = r#"{"floods":1,"routed":0,"region":1,"hops":0,"loops":0,"queue_full":0,"paused":0,"other":0}"#;
    assert!(stats.contains(counts), "{stats}");
}

fn hops(packet: &Packet) -> usize {
    match &packet.path {
        RoutePath::Normal(path) => path.hop_count(),
        RoutePath::Trace(_) => panic!("unexpected trace"),
    }
}

/// Links every node to every other, including the test's transmitter.
fn all_linked(repeaters: usize) -> Vec<(usize, usize)> {
    (0..=repeaters)
        .flat_map(|a| (0..a).map(move |b| (b, a)))
        .collect()
}

#[test]
fn a_new_repeater_starts_with_the_settings_in_its_image() {
    let text = "node.name=Filled\nregion.nl=true\nregion.nl-ut=true\nregion.default=nl-ut\n";
    let mut mesh = Mesh::running(&[Firmware::Filled(text)], &[(1, 0)], 1);
    assert!(mesh.ask(0, "get name").contains("> Filled"));
    let regions = mesh.ask(0, "region list allowed");
    assert!(regions.contains("nl-ut"), "{regions}");
    // Those of a new repeater are not added.
    assert!(!regions.contains("bx"), "{regions}");
}

#[test]
fn a_repeater_with_wrong_settings_in_its_image_starts_without_them() {
    let text = "node.name=Filled\nidentity.seed=00\n";
    let mut mesh = Mesh::running(&[Firmware::Filled(text)], &[(1, 0)], 1);
    assert!(mesh.ask(0, "get name").contains("> Repeater-"));
    // With the regions of a new repeater, which a profile replaces.
    #[cfg(not(terp_profile))]
    assert!(mesh.ask(0, "region list allowed").contains("bx"));
}

#[test]
fn a_flood_crosses_a_line_of_repeaters() {
    let mut mesh = Mesh::new(3, &[(3, 0), (0, 1), (1, 2)], 1);
    mesh.inject(&group_text(7));
    mesh.run_ms(60_000);
    for node in 0..3 {
        let sent = mesh.sent_by(node);
        assert_eq!(sent.len(), 1, "node {node}");
        assert_eq!(hops(&sent[0]), node + 1);
    }
}

#[test]
fn a_dense_mesh_repeats_each_flood_at_most_once_per_node() {
    for seed in 0..20 {
        let mut mesh = Mesh::new(6, &all_linked(6), seed);
        mesh.inject(&group_text(7));
        mesh.run_ms(120_000);
        let sent: Vec<_> = (0..6).map(|node| mesh.sent_by(node).len()).collect();
        assert!(
            sent.iter().all(|&count| count <= 1),
            "seed {seed}: {sent:?}"
        );
        assert!(sent.contains(&1), "seed {seed}: nothing was repeated");
    }
}

#[test]
fn a_run_is_repeatable() {
    let run = |seed| {
        let mut mesh = Mesh::new(4, &all_linked(4), seed);
        mesh.inject(&group_text(7));
        mesh.run_ms(60_000);
        mesh.world.sent.take()
    };
    assert_eq!(run(1), run(1));
    assert_ne!(run(1), run(2));
}

#[test]
fn a_node_does_not_repeat_its_own_advert() {
    let mut mesh = Mesh::new(2, &[(0, 1)], 1);
    mesh.type_line(0, "advert");
    mesh.run_ms(60_000);
    assert_eq!(mesh.sent_by(1).len(), 1, "the neighbour repeats it back");
    assert_eq!(mesh.sent_by(0).len(), 1);
}

#[test]
fn a_forged_advert_is_not_repeated() {
    // Node 0 is out of range, so only the test passes its advert on.
    let mut mesh = Mesh::new(2, &[(1, 2)], 1);
    mesh.type_line(0, "advert");
    mesh.run_ms(60_000);
    let genuine = mesh.sent_by(0).remove(0);
    let mut forged = genuine.clone();
    let Payload::Advert(advert) = &mut forged.payload else {
        panic!("expected an advert");
    };
    advert.signature[0] ^= 1;

    mesh.inject(&forged.encode().unwrap());
    mesh.run_ms(60_000);
    assert_eq!(mesh.sent_by(1).len(), 0);

    mesh.inject(&genuine.encode().unwrap());
    mesh.run_ms(60_000);
    assert_eq!(mesh.sent_by(1).len(), 1);
}

#[test]
fn discovery_replies_are_spread_out() {
    const REPEATERS: usize = 5;
    const RUNS: usize = 20;
    // The repeaters can't hear each other, so only timing keeps them apart.
    let links: Vec<_> = (0..REPEATERS).map(|node| (node, REPEATERS)).collect();
    let mut replies = 0;
    for seed in 0..RUNS {
        let mut mesh = Mesh::new(REPEATERS, &links, seed as u32);
        mesh.inject(&discover_neighbours_request(seed as u32 + 1).unwrap());
        mesh.run_ms(60_000);
        let sent = mesh.world.sent.borrow();
        replies += (mesh.started..sent.len())
            .filter(|&index| mesh.world.received(REPEATERS, index))
            .filter(|&index| {
                matches!(
                    Packet::decode(&sent[index].bytes).unwrap().payload,
                    Payload::Control(control) if matches!(
                        control.message(),
                        Ok(ControlMessage::DiscoverResponse { .. })
                    )
                )
            })
            .count();
    }
    // Chance alone gets a bit under half through; without a delay none arrive.
    assert!(
        replies * 4 > RUNS * REPEATERS,
        "{replies} of {} replies arrived",
        RUNS * REPEATERS
    );
}

#[test]
fn a_replayed_flood_is_not_repeated() {
    let mut mesh = Mesh::new(3, &[(3, 0), (0, 1), (1, 2)], 1);
    for _ in 0..10 {
        mesh.inject(&group_text(7));
        mesh.run_ms(60_000);
    }
    for node in 0..3 {
        assert_eq!(mesh.sent_by(node).len(), 1, "node {node}");
    }
}

#[test]
fn a_replay_after_hundreds_of_other_packets_is_not_repeated() {
    // More than the 256 a repeater used to remember, fewer than it does now.
    const OTHERS: u32 = 600;
    let mut mesh = Mesh::new(1, &[(0, 1)], 1);
    let recorded = group_text(7);
    let mut send = |bytes: &[u8]| {
        mesh.inject(bytes);
        mesh.run_ms(5_000);
    };
    send(&recorded);
    for index in 0..OTHERS {
        let mut other = recorded.clone();
        let end = other.len();
        other[end - 4..].copy_from_slice(&index.to_le_bytes());
        send(&other);
    }
    send(&recorded);
    let repeated = mesh
        .sent_by(0)
        .iter()
        .filter(|packet| matches!(packet.payload, Payload::GroupText(_)))
        .count();
    assert_eq!(repeated, 1 + OTHERS as usize);
}

/// The adverts that node `node` repeated, by their timestamp.
fn repeated_adverts(mesh: &Mesh, node: usize) -> Vec<u32> {
    mesh.sent_by(node)
        .iter()
        // Not the node's own zero-hop adverts.
        .filter(|packet| packet.route_type.is_flood())
        .filter_map(|packet| match &packet.payload {
            Payload::Advert(advert) => Some(advert.timestamp),
            _ => None,
        })
        .collect()
}

#[test]
fn a_node_that_keeps_advertising_is_limited_and_others_are_not() {
    let firmware = [Firmware::OursDutch; 3];
    let mut mesh = Mesh::running(&firmware, &[(3, 0), (0, 1), (1, 2)], 1);
    for timestamp in 1..=60 {
        mesh.inject(&load::advert(1, timestamp));
        mesh.run_ms(5_000);
    }
    mesh.inject(&load::advert(2, 1000));
    mesh.run_ms(60_000);
    mesh.send_text(3);
    mesh.run_ms(60_000);
    for node in 0..3 {
        assert_eq!(
            repeated_adverts(&mesh, node),
            [1, 2, 3, 1000],
            "node {node}"
        );
        assert_eq!(mesh.sent_by(node).len(), 5, "node {node}: and the message");
    }
    mesh.run_ms(3_600_000);
    mesh.inject(&load::advert(1, 61));
    mesh.run_ms(60_000);
    for node in 0..3 {
        assert_eq!(
            repeated_adverts(&mesh, node).last(),
            Some(&61),
            "node {node}"
        );
    }
}

#[test]
fn counting_only_repeats_what_would_be_dropped_and_counts_the_same() {
    for (command, repeated) in [
        ("get advert.limit", &[10, 11, 12][..]),
        ("set advert.limit count", &[10, 11, 12, 13, 5]),
    ] {
        let mut mesh = Mesh::running(&[Firmware::OursDutch; 3], &[(3, 0), (0, 1), (1, 2)], 1);
        for node in 0..3 {
            mesh.ask(node, command);
        }
        // Twice each, as a neighbour's copy would arrive.
        for timestamp in [10, 11, 12, 13, 5] {
            for _ in 0..2 {
                mesh.inject(&load::advert(1, timestamp));
                mesh.run_ms(5_000);
            }
        }
        for node in 0..3 {
            assert_eq!(repeated_adverts(&mesh, node), repeated, "{command}");
        }
        // The first repeater. Those behind it never hear what it drops.
        let stats = mesh.ask(0, "stats-adverts");
        assert!(
            stats.contains(r#"{"node_limit":1,"not_newer":1,"new_limit":0}"#),
            "{command}: {stats}"
        );
    }
}

#[test]
fn a_busy_hour_of_different_nodes_is_repeated_in_full() {
    // 3000 nodes that advertise every 12 hours, and as many again at an event.
    const NODES: u32 = 500;
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(0, 1)], 1);
    for node in 1..=NODES {
        mesh.inject(&load::advert(node, node));
        mesh.run_ms(3_600_000 / u64::from(NODES));
    }
    mesh.run_ms(60_000);
    assert_eq!(repeated_adverts(&mesh, 0), (1..=NODES).collect::<Vec<_>>());
}

#[test]
fn old_adverts_of_a_node_dont_use_up_its_allowance() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(0, 1)], 1);
    let mut send = |bytes: &[u8]| {
        mesh.inject(bytes);
        mesh.run_ms(5_000);
    };
    send(&load::advert(1, 100));
    // As an attacker would, with adverts the repeater has forgotten.
    for _ in 0..20 {
        for old in [10, 20, 30] {
            send(&load::advert(1, old));
        }
    }
    send(&load::advert(1, 101));
    assert_eq!(repeated_adverts(&mesh, 0), [100, 101]);
}

#[test]
fn a_rescoped_copy_is_not_a_new_advert() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(0, 1)], 1);
    let advert = load::advert(1, 100);
    for bytes in [advert.clone(), in_region(&advert, "eu")] {
        mesh.inject(&bytes);
        mesh.run_ms(60_000);
    }
    assert_eq!(repeated_adverts(&mesh, 0), [100]);
}

#[test]
fn a_node_whose_clock_went_back_is_repeated_again_after_a_day() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(0, 1)], 1);
    for (wait_ms, timestamp) in [(0, 1000), (3_600_000, 10), (25 * 3_600_000, 11)] {
        mesh.run_ms(wait_ms);
        mesh.inject(&load::advert(1, timestamp));
        mesh.run_ms(60_000);
    }
    assert_eq!(repeated_adverts(&mesh, 0), [1000, 11]);
}

#[test]
fn a_zero_hop_advert_doesnt_block_the_flood_of_the_same_second() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(0, 1)], 1);
    let flood = load::advert(1, 100);
    let mut zero_hop = Packet::decode(&flood).unwrap();
    zero_hop.route_type = RouteType::Direct;
    zero_hop.transport_codes = None;
    mesh.inject(&zero_hop.encode().unwrap());
    mesh.run_ms(1_000);
    assert_eq!(repeated_adverts(&mesh, 0), []);
    mesh.inject(&flood);
    mesh.run_ms(60_000);
    assert_eq!(repeated_adverts(&mesh, 0), [100]);
}

#[test]
fn malformed_and_old_public_messages_are_not_repeated() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch; 3], &[(3, 0), (0, 1), (1, 2)], 1);
    let now = 1_790_000_000;
    mesh.world.clock_offset_s.set(now);
    mesh.ask(0, "filter age 60");
    for node in 0..3 {
        assert!(mesh.ask(node, "filter block remove Public").contains("OK"));
    }
    let mut bad_mac = load::public_text(now, "alice: hi");
    let last = bad_mac.len() - 1;
    bad_mac[last] ^= 1;
    let messages = [
        (load::public_text(now, "alice: hello"), true),
        (load::public_text(now, "alice: \u{1f44b}"), true),
        (load::public_text(now, "alice: hello "), true),
        // Spam gets another space each time it is sent again.
        (load::public_text(now, "alice: hello  "), false),
        (load::public_text(now, "alice: \u{fffd}\0\u{ff}"), true),
        (load::public_message(b"\x01\0\0\0\0alice: \xff\xfe"), false),
        (load::public_text(now - 7200, "alice: late"), false),
        // A private channel that shares Public's hash byte, as far as anyone can tell.
        (bad_mac, true),
        (group_text(9), true),
    ];
    for (bytes, _) in &messages {
        // Twice, as a neighbour's copy would arrive.
        for _ in 0..2 {
            mesh.inject(&in_region(bytes, "nl"));
            mesh.run_ms(5_000);
        }
    }
    let payloads = |packets: Vec<Packet>| -> Vec<Vec<u8>> {
        packets
            .into_iter()
            .filter(|packet| packet.payload.kind() == terp_protocol::PayloadKind::GroupText)
            .map(|packet| packet.payload.encode().unwrap())
            .collect()
    };
    let expected: Vec<Vec<u8>> = messages
        .iter()
        .filter(|(_, repeated)| *repeated)
        .map(|(bytes, _)| Packet::decode(bytes).unwrap().payload.encode().unwrap())
        .collect();
    for node in 0..3 {
        assert_eq!(payloads(mesh.sent_by(node)), expected, "node {node}");
    }
    let stats = mesh.ask(0, "stats-filter");
    assert!(
        stats.contains(r#"{"malformed":2,"age":1,"blocked":0,"rate":0,"gate":0}"#),
        "{stats}"
    );
    // Without a set clock, the age of a message can't be told.
    mesh.world.clock_offset_s.set(0);
    mesh.inject(&in_region(
        &load::public_text(now - 7200, "alice: later"),
        "nl",
    ));
    mesh.run_ms(5_000);
    assert_eq!(payloads(mesh.sent_by(2)).len(), expected.len() + 1);
}

#[test]
fn a_blocked_channel_is_not_repeated_and_public_is_one_by_default() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch; 2], &[(2, 0), (0, 1)], 1);
    let now = 1_790_000_000;
    let repeated = |mesh: &mut Mesh, bytes: &[u8]| {
        let before = mesh.sent_by(0).len();
        // Twice, as a neighbour's copy would arrive.
        for _ in 0..2 {
            mesh.inject(&in_region(bytes, "nl"));
            mesh.run_ms(5_000);
        }
        mesh.sent_by(0).len() - before
    };
    let datagram = |bytes: &[u8]| {
        let mut packet = Packet::decode(bytes).unwrap();
        let Payload::GroupText(group) = packet.payload else {
            unreachable!()
        };
        packet.payload = Payload::GroupData(group);
        packet.encode().unwrap()
    };
    assert!(mesh.ask(0, "filter block").contains("> Public"));
    let text = |text| load::public_text(now, text);
    assert_eq!(repeated(&mut mesh, &text("alice: one")), 0);
    assert_eq!(repeated(&mut mesh, &datagram(&text("alice: two"))), 0);
    assert_eq!(repeated(&mut mesh, &group_text(1)), 1, "another channel");
    let stats = mesh.ask(0, "stats-filter");
    assert!(stats.contains(r#""blocked":2,"#), "{stats}");
    // The owner decides.
    assert!(mesh.ask(0, "filter block add bots").contains("Error"));
    assert!(mesh.ask(0, "filter block add #bots").contains("OK"));
    assert!(mesh.ask(0, "filter block remove public").contains("OK"));
    assert!(mesh.ask(0, "filter block remove public").contains("Error"));
    assert!(mesh.ask(0, "filter block list").contains("> #bots"));
    assert_eq!(repeated(&mut mesh, &text("alice: three")), 1);
    assert!(mesh.ask(0, "filter block remove #bots").contains("OK"));
    assert!(mesh.ask(0, "filter block").contains("> none"));
}

#[test]
fn flooded_direct_messages_are_limited_and_routed_ones_are_not() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch; 2], &[(2, 0), (0, 1)], 1);
    // Resends would count as more messages.
    assert!(mesh.ask(0, "set direct.resend off").contains("OK"));
    assert!(mesh.ask(0, "filter rate 02 2 60").contains("OK"));
    assert!(mesh.ask(0, "filter rate").contains("> 02 2 60"));
    assert!(mesh.ask(0, "filter rate 05 2 60").contains("Error"));
    let texts = |mesh: &Mesh, node| {
        mesh.sent_by(node)
            .into_iter()
            .filter(|packet| packet.payload.kind() == terp_protocol::PayloadKind::TextMessage)
            .count()
    };
    for id in 0..4 {
        // Twice, as a neighbour's copy would arrive.
        for _ in 0..2 {
            mesh.inject(&load::direct_message(b'D', id));
            mesh.run_ms(2_000);
        }
    }
    assert_eq!(texts(&mesh, 0), 2);
    // Routed through node 0, so not a flood, and passed on although the limit is spent.
    let key = mesh.ask(0, "get public.key");
    let key = key.split_whitespace().last().unwrap();
    let hash = (0..2)
        .map(|i| u8::from_str_radix(&key[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let mut routed = Packet::decode(&load::direct_message(b'D', 9)).unwrap();
    routed.route_type = RouteType::Direct;
    routed.transport_codes = None;
    routed.path = RoutePath::Normal(Path::new(terp_protocol::HashSize::Two, hash).unwrap());
    mesh.inject(&routed.encode().unwrap());
    mesh.run_ms(5_000);
    assert_eq!(texts(&mesh, 0), 3);
    assert!(
        mesh.ask(0, "stats-filter").contains(r#""rate":2,"#),
        "{}",
        mesh.ask(0, "stats-filter")
    );
    // One message's allowance comes back every 30 seconds.
    mesh.run_ms(30_000);
    mesh.inject(&load::direct_message(b'D', 10));
    mesh.run_ms(5_000);
    assert_eq!(texts(&mesh, 0), 4);
}
