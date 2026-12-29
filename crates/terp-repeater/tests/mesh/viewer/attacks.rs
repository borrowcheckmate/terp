//! The village under attack, from a spammer next to its far end.
use super::{ATTACKER, Scene, VILLAGE};
use crate::{load, sim::Mesh};

/// The village with a spammer at the far end. `load` measures it.
pub const ATTACK: Scene = attack(
    "Junk on an unknown channel",
    "The attacker sends group messages on a channel that no repeater has the key for: 24 in 36 s, 40 a minute, while the phone sends 3 real ones. A repeater can't tell them from messages on a private channel, so both firmwares have to repeat them.",
    "",
    false,
    |mesh| spam(mesh, |id| load::message(b'S', id)),
);

/// The other attacks that the viewer plays, from the same place.
pub const ATTACKS: [Scene; 3] = [
    attack(
        "Junk on the Public channel",
        "The attacker seals made-up contents with the key of the Public channel, which everyone has: 24 group messages in 36 s, 40 a minute. This firmware doesn't pass on the Public channel unless its owner chooses to, and then still drops these, as they aren't text; the official firmware repeats them as real messages.",
        "spam filter",
        false,
        |mesh| spam(mesh, load::public_junk),
    ),
    attack(
        "Replayed messages",
        "First the phone sends 200 real messages, not shown. Then the attacker sends the oldest 24 again, unchanged, in 36 s, 40 a minute. They are real messages, so a repeater can only tell by remembering them: this firmware remembers 1024 packets and drops them as duplicates, the official firmware remembers 160 and repeats them.",
        "",
        true,
        |mesh| {
            let recorded: Vec<_> = (0..200).map(|id| load::message(b'R', id)).collect();
            for message in &recorded {
                let phone = ATTACKER - 1;
                mesh.world
                    .transmit(phone, message, load::airtime_ms(message.len()));
                mesh.run_ms(4_000);
            }
            mesh.run_ms(30_000);
            mesh.started = mesh.world.sent.borrow().len();
            spam(mesh, |id| load::message(b'R', id));
        },
    ),
    attack(
        "Adverts of one node",
        "The attacker sends 24 adverts of one made-up node in 36 s, 40 a minute, each newer and validly signed, so a repeater can't tell them from real ones. This firmware passes on 3 of one node, then one an hour; the official firmware repeats most of them.",
        "advert limit",
        false,
        |mesh| spam(mesh, |id| load::advert(0, id + 1)),
    ),
];

const fn attack(
    name: &'static str,
    note: &'static str,
    protection: &'static str,
    replays: bool,
    run: fn(&mut Mesh),
) -> Scene {
    Scene {
        name,
        note,
        range: 3.1,
        positions: VILLAGE,
        attacker: Some((12.3, 3.6)),
        replays,
        protection,
        deliveries: 0,
        run,
    }
}

/// 24 packets from the attacker, while the phone sends three messages.
fn spam(mesh: &mut Mesh, junk: fn(u32) -> Vec<u8>) {
    for id in 0..24 {
        if id % 8 == 4 {
            mesh.send_text(id as u8);
        }
        let junk = junk(id);
        mesh.world
            .transmit(ATTACKER, &junk, load::airtime_ms(junk.len()));
        mesh.run_ms(1_500);
    }
    mesh.run_ms(30_000);
}
