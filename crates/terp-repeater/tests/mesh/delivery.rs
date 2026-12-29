//! Sending routed packets (`direct.resend`) and floods (`flood.resend`) again, and
//! leaving out floods that the neighbours already have (`flood.skip`).
use crate::{
    all_linked, group_text, load,
    sim::{Firmware, Mesh},
};
use terp_protocol::{
    AckPayload, HashSize, Packet, Path, Payload, PayloadKind, RoutePath, RouteType,
};

fn hash(mesh: &mut Mesh, node: usize) -> Vec<u8> {
    let key = mesh.ask(node, "get public.key");
    let key = key.split_whitespace().last().unwrap();
    (0..2)
        .map(|i| u8::from_str_radix(&key[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

fn routed(payload: Payload, hops: &[&[u8]]) -> Vec<u8> {
    Packet {
        route_type: RouteType::Direct,
        transport_codes: None,
        path: RoutePath::Normal(Path::new(HashSize::Two, hops.concat()).unwrap()),
        payload,
    }
    .encode()
    .unwrap()
}

fn text(id: u32) -> Payload {
    Packet::decode(&load::direct_message(b'D', id))
        .unwrap()
        .payload
}

fn count(mesh: &Mesh, node: usize, kind: PayloadKind) -> usize {
    let sent = mesh.sent_by(node);
    sent.iter()
        .filter(|packet| packet.payload.kind() == kind)
        .count()
}

#[test]
fn a_routed_packet_is_sent_again_only_until_the_next_repeater_has_it() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch; 3], &[(3, 0), (0, 1), (1, 2)], 1);
    let hashes: Vec<_> = (0..3).map(|node| hash(&mut mesh, node)).collect();
    let route: Vec<&[u8]> = hashes.iter().map(Vec::as_slice).collect();
    mesh.inject(&routed(text(1), &route));
    mesh.run_ms(60_000);
    let sent = |mesh: &Mesh| [0, 1, 2].map(|node| count(mesh, node, PayloadKind::TextMessage));
    // No one answers the last one.
    assert_eq!(sent(&mesh), [1, 1, 3]);

    // The next repeater doesn't exist.
    mesh.inject(&routed(text(2), &[&hashes[0], &[0, 0], &hashes[1]]));
    mesh.run_ms(60_000);
    assert_eq!(sent(&mesh), [5, 1, 3]);
    let stats = mesh.ask(0, "stats-delivery");
    assert!(
        stats.contains(r#"{"resent":3,"arrived_after_resend":0,"floods_resent":0,"#),
        "{stats}"
    );

    assert!(mesh.ask(0, "set direct.resend maybe").contains("Error"));
    assert!(mesh.ask(0, "set direct.resend off").contains("OK"));
    assert!(mesh.ask(0, "get direct.resend").contains("> off"));
    mesh.inject(&routed(text(3), &[&hashes[0], &[0, 0], &hashes[1]]));
    mesh.run_ms(60_000);
    assert_eq!(sent(&mesh), [6, 1, 3]);
}

#[test]
fn an_answer_of_the_receiver_stops_the_resends() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(1, 0)], 1);
    let node = hash(&mut mesh, 0);
    let ack = Payload::Ack(AckPayload {
        ack_hash: vec![1, 2, 3, 4],
    });
    mesh.inject(&routed(text(1), &[&node]));
    while count(&mesh, 0, PayloadKind::TextMessage) == 0 {
        mesh.run_ms(50);
    }
    let end = mesh.world.sent.borrow().last().unwrap().end;
    mesh.run_ms(end - mesh.world.now.get() + 50);
    assert_eq!(count(&mesh, 0, PayloadKind::TextMessage), 1);
    // The test's transmitter is both phones here.
    mesh.inject(&routed(ack, &[&node]));
    mesh.run_ms(60_000);
    assert_eq!(count(&mesh, 0, PayloadKind::TextMessage), 1);
    // Nothing shows whether this one arrived.
    assert_eq!(count(&mesh, 0, PayloadKind::Ack), 2);
}

#[test]
fn made_up_routes_get_only_so_many_resends() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(1, 0)], 1);
    let node = hash(&mut mesh, 0);
    for id in 0..60 {
        mesh.inject(&routed(text(id), &[&node, &[0, 0]]));
        mesh.run_ms(1_000);
    }
    let sent = count(&mesh, 0, PayloadKind::TextMessage);
    assert!((60..=60 + 2 * 30).contains(&sent), "{sent}");
}

/// How often the nodes of a line of three repeated floods. Node 1 can't hear the last one
/// the first time node 0 sends it.
fn line_with_a_lost_flood(resend: bool) -> [usize; 3] {
    let mut mesh = Mesh::new(3, &[(3, 0), (0, 1), (1, 2)], 1);
    if !resend {
        assert!(mesh.ask(0, "set flood.resend off").contains("OK"));
    }
    for id in 0..3 {
        mesh.inject(&group_text(id));
        mesh.run_ms(30_000);
    }
    let sent = |mesh: &Mesh| [0, 1, 2].map(|node| count(mesh, node, PayloadKind::GroupText));
    // Nothing was lost, so nothing is sent again.
    assert_eq!(sent(&mesh), [3; 3]);
    mesh.world.links.borrow_mut().remove(&(0, 1));
    mesh.inject(&group_text(3));
    while sent(&mesh)[0] == 3 {
        mesh.run_ms(50);
    }
    mesh.run_ms(1_000);
    mesh.world.links.borrow_mut().insert((0, 1));
    mesh.run_ms(60_000);
    let again = usize::from(resend);
    let counts = format!(r#""floods_resent":{again},"floods_arrived_after_resend":{again},"#);
    let stats = mesh.ask(0, "stats-delivery");
    assert!(stats.contains(&counts), "{stats}");
    sent(&mesh)
}

#[test]
fn a_flood_is_sent_again_for_a_neighbour_that_missed_it() {
    assert_eq!(line_with_a_lost_flood(true), [5, 4, 4]);
    assert_eq!(line_with_a_lost_flood(false), [4, 3, 3]);
}

#[test]
fn a_neighbour_that_stops_repeating_gets_few_floods_again() {
    let mut mesh = Mesh::new(3, &[(3, 0), (0, 1), (1, 2)], 1);
    mesh.inject(&group_text(0));
    mesh.run_ms(30_000);
    assert!(mesh.ask(1, "set repeat off").contains("OK"));
    for id in 1..=20 {
        mesh.inject(&group_text(id));
        mesh.run_ms(30_000);
    }
    let sent = count(&mesh, 0, PayloadKind::GroupText);
    assert!((22..=30).contains(&sent), "{sent}");
}

/// Floods 30 messages in 90 seconds, and returns how many each node repeated.
fn crowd(mesh: &mut Mesh, nodes: usize, from: u8) -> Vec<usize> {
    let before: Vec<_> = (0..nodes)
        .map(|node| count(mesh, node, PayloadKind::GroupText))
        .collect();
    for id in 0..30 {
        // As a phone does.
        while let Some(end) = mesh.world.busy_until(nodes) {
            mesh.run_ms(end + 1 - mesh.world.now.get());
        }
        mesh.inject(&group_text(from + id));
        mesh.run_ms(3_000);
    }
    mesh.run_ms(10_000);
    (0..nodes)
        .map(|node| count(mesh, node, PayloadKind::GroupText) - before[node])
        .collect()
}

#[test]
fn a_crowded_mesh_repeats_less_but_never_forgets_who_depends_on_it() {
    const NODES: usize = 10;
    // All hear each other, and the last one hears only node 0.
    let mut links = all_linked(NODES - 1);
    // The test's transmitter comes after the last repeater.
    for link in &mut links {
        if link.1 == NODES - 1 {
            link.1 = NODES;
        }
    }
    links.push((0, NODES - 1));
    let mut mesh = Mesh::new(NODES, &links, 1);
    crowd(&mut mesh, NODES, 0);
    let sent = crowd(&mut mesh, NODES, 50);
    // Node 0 may send some again.
    assert!((30..40).contains(&sent[0]), "{sent:?}");
    assert_eq!(sent[NODES - 1], 30, "{sent:?}");
    // Of 240.
    assert!(sent[1..NODES - 1].iter().sum::<usize>() < 160, "{sent:?}");
    assert!(!mesh.ask(1, "stats-delivery").contains(r#""skipped":0"#));

    for node in 0..NODES {
        assert!(mesh.ask(node, "set flood.skip off").contains("OK"));
        assert!(mesh.ask(node, "set flood.resend off").contains("OK"));
    }
    assert_eq!(crowd(&mut mesh, NODES, 100), [30; NODES]);
}

#[test]
fn a_quiet_mesh_repeats_everything() {
    let mut mesh = Mesh::new(6, &all_linked(6), 1);
    for id in 0..10 {
        mesh.inject(&group_text(id));
        mesh.run_ms(30_000);
    }
    for node in 0..6 {
        assert_eq!(count(&mesh, node, PayloadKind::GroupText), 10);
    }
}
