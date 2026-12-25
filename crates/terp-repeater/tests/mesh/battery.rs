//! A repeater whose battery runs low.
use crate::{Firmware, Mesh};
use terp_protocol::PayloadKind;

fn battery(mesh: &mut Mesh, mv: u16) {
    mesh.world.measured.set(Some((mv, 200)));
    // Three samples of a minute, and the one that was running.
    mesh.run_ms(4 * 60_000);
}

/// Whether it passes on a new message.
fn repeats(mesh: &mut Mesh, id: u8) -> bool {
    let count = |mesh: &Mesh| {
        let sent = mesh.sent_by(0);
        sent.iter()
            .filter(|packet| packet.payload.kind() == PayloadKind::GroupText)
            .count()
    };
    let before = count(mesh);
    mesh.send_text(id);
    mesh.run_ms(10_000);
    count(mesh) > before
}

#[test]
fn a_low_battery_stops_repeating_and_nothing_else() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(0, 1)], 1);
    battery(&mut mesh, 3300);
    assert!(repeats(&mut mesh, 1), "off by default");
    assert!(mesh.ask(0, "set bat.gate on").contains("OK"));
    battery(&mut mesh, 3300);
    assert!(!repeats(&mut mesh, 2));
    assert!(
        mesh.ask(0, "get bat.gate.status")
            .contains("> on, holding back, 3300 mV")
    );
    // It still speaks for itself.
    let before = mesh.sent_by(0).len();
    mesh.ask(0, "advert");
    mesh.run_ms(10_000);
    assert_eq!(mesh.sent_by(0).len(), before + 1);
    battery(&mut mesh, 3500);
    assert!(!repeats(&mut mesh, 3), "not recovered yet");
    battery(&mut mesh, 3700);
    assert!(repeats(&mut mesh, 4));
    // Turned off, it repeats at once.
    battery(&mut mesh, 3300);
    mesh.ask(0, "set bat.gate off");
    assert!(repeats(&mut mesh, 5));
}
