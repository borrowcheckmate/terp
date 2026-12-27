//! What a repeater does when it is busy: `dc.gate`, `filter rate 02 auto`,
//! `radio.preamble busy` and shorter waits for a clear channel.
use crate::{
    group_text, in_region, load,
    sim::{Firmware, Mesh},
};
use terp_protocol::{HashSize, Packet, Path, Payload, PayloadKind, RoutePath};
use terp_repeater::app::config::AppConfig;

fn sent(mesh: &Mesh, node: usize, kind: PayloadKind) -> usize {
    mesh.sent_by(node)
        .into_iter()
        .filter(|packet| packet.payload.kind() == kind)
        .count()
}

/// Makes node 0 of a line busy with messages in its own region, `nl`.
fn busy_line(gate: bool) -> Mesh {
    let mut mesh = Mesh::running(&[Firmware::OursDutch; 2], &[(2, 0), (0, 1)], 1);
    for line in ["set dc.gate.thresh 1", "set dc.gate.hyst 0"] {
        assert!(mesh.ask(0, line).contains("OK"), "{line}");
    }
    if gate {
        assert!(mesh.ask(0, "set dc.gate on").contains("OK"));
    }
    assert!(mesh.ask(0, "get dc.gate.status").contains("quiet"));
    for id in 1..=4 {
        mesh.inject(&in_region(&group_text(id), "nl"));
        mesh.run_ms(2_000);
    }
    assert_eq!(sent(&mesh, 0, PayloadKind::GroupText), 4);
    let status = mesh.ask(0, "get dc.gate.status");
    assert!(status.contains("busy for "), "{status}");
    mesh
}

#[test]
fn a_busy_repeater_gates_floods_of_other_regions() {
    let mut mesh = busy_line(true);
    assert!(mesh.ask(0, "get dc.gate").contains("> on"));
    assert!(mesh.ask(0, "set dc.gate.thresh 0").contains("Error"));
    assert!(mesh.ask(0, "set dc.gate.hyst 51").contains("Error"));
    // Twice, as a neighbour's copy would arrive; it counts once.
    for _ in 0..2 {
        mesh.inject(&in_region(&group_text(5), "eu"));
        mesh.run_ms(2_000);
    }
    mesh.inject(&in_region(&group_text(6), "nl"));
    mesh.run_ms(2_000);
    assert_eq!(sent(&mesh, 0, PayloadKind::GroupText), 5);
    assert_eq!(sent(&mesh, 1, PayloadKind::GroupText), 5);
    let stats = mesh.ask(0, "stats-filter");
    assert!(stats.contains(r#""gate":1}"#), "{stats}");
    let status = mesh.ask(0, "get dc.gate.status");
    assert!(status.contains("gate on, gated 1"), "{status}");
    // A quiet minute later, the other region passes again.
    mesh.run_ms(70_000);
    assert!(mesh.ask(0, "get dc.gate.status").contains("quiet"));
    mesh.inject(&in_region(&group_text(7), "eu"));
    mesh.run_ms(2_000);
    assert_eq!(sent(&mesh, 0, PayloadKind::GroupText), 6);
}

#[test]
fn a_repeater_without_the_gate_passes_other_regions_when_busy() {
    let mut mesh = busy_line(false);
    mesh.inject(&in_region(&group_text(5), "eu"));
    mesh.run_ms(2_000);
    assert_eq!(sent(&mesh, 0, PayloadKind::GroupText), 5);
    assert!(mesh.ask(0, "stats-filter").contains(r#""gate":0}"#));
}

#[test]
fn direct_message_spam_straight_from_a_phone_gets_a_small_part() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(1, 0)], 1);
    let mut repeated = |ids: std::ops::Range<u32>| {
        let before = mesh.sent_by(0).len();
        for id in ids {
            mesh.inject(&load::direct_message(b'D', id));
            mesh.run_ms(1_000);
        }
        mesh.sent_by(0).len() - before
    };
    // Over the start of the spam, 60 a minute for three minutes.
    repeated(0..60);
    let later = repeated(60..180);
    assert!(later <= 8, "{later}");
}

#[test]
fn a_phone_that_floods_one_conversation_does_not_silence_another() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(1, 0)], 1);
    let repeated = |mesh: &Mesh, hash: u8| {
        let of = |packet: &&Packet| matches!(&packet.payload, Payload::TextMessage(text) if text.source_hash == hash);
        mesh.sent_by(0).iter().filter(of).count()
    };
    // One a second for four minutes, next to one every 20 seconds.
    let mut at_start = 0;
    for second in 0..240u32 {
        if second == 60 {
            at_start = repeated(&mesh, 1);
        }
        let hash = if second % 20 == 10 { 2 } else { 1 };
        mesh.inject(&load::direct_message_between(hash, hash, b'D', second));
        mesh.run_ms(1_000);
    }
    let (spam, others) = (repeated(&mesh, 1) - at_start, repeated(&mesh, 2));
    assert!(others >= 11, "{others} of 12");
    assert!(spam <= 15, "{spam}");
}

fn flood_direct_messages(mesh: &mut Mesh, count: u32) -> usize {
    let before = sent(mesh, 0, PayloadKind::TextMessage);
    for id in 0..count {
        mesh.inject(&load::direct_message(b'D', 100 + id));
        // Apart, so that node 0 isn't sending when the next arrives.
        mesh.run_ms(3_000);
    }
    sent(mesh, 0, PayloadKind::TextMessage) - before
}

#[test]
fn flooded_direct_messages_get_the_strict_limit_only_when_busy() {
    let mut quiet = Mesh::running(&[Firmware::OursDutch; 2], &[(2, 0), (0, 1)], 1);
    assert!(quiet.ask(0, "filter rate").contains("> 02 auto"));
    assert_eq!(flood_direct_messages(&mut quiet, 7), 7);
    assert!(quiet.ask(0, "get dc.gate.status").contains("quiet"));

    let mut busy = busy_line(false);
    // 5 at once, and one more after 12 seconds.
    assert_eq!(flood_direct_messages(&mut busy, 7), 6);
    assert!(busy.ask(0, "stats-filter").contains(r#""rate":1,"#));

    // A limit the owner chose holds, busy or not.
    let mut fixed = busy_line(false);
    assert!(fixed.ask(0, "filter rate 02 3 60").contains("OK"));
    assert_eq!(flood_direct_messages(&mut fixed, 7), 3);
    assert!(fixed.ask(0, "filter rate 02 auto").contains("OK"));
    assert!(fixed.ask(0, "filter rate").contains("> 02 auto"));
}

/// The preamble of each packet node 0 sent, from its airtime.
fn preambles(mesh: &Mesh) -> Vec<u16> {
    let radio = AppConfig::generated_defaults([1; 32]).radio();
    mesh.world.sent.borrow()[mesh.started..]
        .iter()
        .filter(|packet| packet.from == 0)
        .map(|packet| {
            let airtime = u32::try_from(packet.end - packet.start).unwrap();
            [32, 16]
                .into_iter()
                .find(|&preamble| {
                    radio.airtime_with_preamble_ms(packet.bytes.len(), preamble) == airtime
                })
                .unwrap()
        })
        .collect()
}

#[test]
fn the_preamble_is_short_only_as_set() {
    for (mode, first, last) in [("official", 32, 32), ("short", 16, 16), ("busy", 32, 16)] {
        let mut mesh = Mesh::running(&[Firmware::OursDutch; 2], &[(2, 0), (0, 1)], 1);
        for line in ["set dc.gate.thresh 1", "set dc.gate.hyst 0"] {
            assert!(mesh.ask(0, line).contains("OK"), "{line}");
        }
        let reply = mesh.ask(0, &format!("set radio.preamble {mode}"));
        assert!(reply.contains("OK"), "{mode}: {reply}");
        assert!(
            mesh.ask(0, "get radio.preamble")
                .contains(&format!("> {mode}"))
        );
        for id in 1..=6 {
            mesh.send_text(id);
            mesh.run_ms(2_000);
        }
        let sent = preambles(&mesh);
        assert_eq!(sent.len(), 6, "{mode}");
        assert_eq!((sent[0], sent[5]), (first, last), "{mode}: {sent:?}");
        // Node 1 still receives everything, as the simulation assumes.
        assert_eq!(mesh.sent_by(1).len(), 6, "{mode}");
    }
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(1, 0)], 1);
    assert!(mesh.ask(0, "set radio.preamble 8").contains("Error"));
    assert!(mesh.ask(0, "get radio.preamble").contains("> official"));
}

/// How long after a busy channel a repeater sends a flood that waited for it, in
/// quarters of that flood's airtime, with `before` other floods just before.
fn waits_after_a_busy_channel(before: u8) -> Vec<u64> {
    (0..40)
        .filter_map(|seed| {
            let mut mesh = Mesh::new(1, &[(0, 1)], seed);
            for id in 0..before {
                mesh.send_text(id);
                mesh.run_ms(2_000);
            }
            let sent_before = mesh.world.sent.borrow().len();
            mesh.send_text(100);
            mesh.run_ms(400);
            // Overlapping, so without gaps, for longer than the random delay lasts.
            for _ in 0..5 {
                mesh.send_text(101);
                mesh.run_ms(380);
            }
            let free = mesh.world.now.get() + 20;
            mesh.run_ms(10_000);
            let sent = mesh.world.sent.borrow();
            let own = sent[sent_before..].iter().find(|packet| packet.from == 0);
            let own = own.expect("it is repeated");
            // With hardly any delay it sends before the channel gets busy.
            let wait = own.start.checked_sub(free)?;
            Some(wait * 4 / (own.end - own.start))
        })
        .collect()
}

#[test]
fn a_quiet_repeater_spreads_its_forwards_wider_after_a_busy_channel() {
    let quiet = waits_after_a_busy_channel(0);
    let busy = waits_after_a_busy_channel(20);
    assert!(quiet.len() >= 30 && busy.len() >= 30);
    // Three quarters of the airtime at most, and the channel check.
    assert!(busy.iter().all(|&wait| wait <= 3), "{busy:?}");
    assert!(
        quiet.iter().filter(|&&wait| wait > 3).count() >= 10,
        "{quiet:?}"
    );
    assert!(quiet.iter().all(|&wait| wait <= 9), "{quiet:?}");
}

#[test]
fn a_spammer_elsewhere_leaves_room_for_direct_messages() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(0, 1)], 1);
    assert!(mesh.ask(0, "filter rate 02 5 600").contains("OK"));
    let mut repeated = |entry: u8, ids: std::ops::Range<u32>| {
        let before = mesh.sent_by(0).len();
        for id in ids {
            let mut packet = Packet::decode(&load::direct_message(b'D', id)).unwrap();
            packet.path = RoutePath::Normal(Path::new(HashSize::One, vec![entry]).unwrap());
            mesh.inject(&packet.encode().unwrap());
            mesh.run_ms(4_000);
        }
        mesh.sent_by(0).len() - before
    };
    assert_eq!(repeated(0xaa, 0..10), 2);
    assert_eq!(repeated(0xbb, 10..12), 2);
}
