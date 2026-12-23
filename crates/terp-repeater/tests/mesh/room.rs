//! The room server, with simulated members. `cargo xtask compare-official` runs
//! the same tests against the official room server.
pub mod member;
mod own;

use crate::sim::{Firmware, Mesh, Outcome};
use member::Member;
use std::collections::VecDeque;
use terp_protocol::{AdvertNodeType, Packet, Payload};

const PASSWORD: &str = "hello";
pub const ADMIN: &str = "topsecret";
const KEEP_ALIVE: u8 = 2;

/// A room or repeater on node 0 and its members, who share one antenna.
pub struct Scene {
    pub mesh: Mesh,
    key: [u8; 32],
    pub members: Vec<Member>,
    antenna: usize,
    /// How many transmissions the members have dealt with.
    heard: usize,
    pub outbox: VecDeque<Vec<u8>>,
    next_send: u64,
}

impl Scene {
    /// Members next to the room.
    fn new(firmware: Firmware, members: u8) -> Self {
        Self::with_links(&[firmware], &[(0, 1)], members)
    }

    fn with_links(firmware: &[Firmware], links: &[(usize, usize)], members: u8) -> Self {
        let mut mesh = Mesh::running(firmware, links, 1);
        if firmware[0].is_ours() {
            assert!(mesh.ask(0, "set room on").contains("OK"));
        }
        Self::around(mesh, firmware.len(), AdvertNodeType::Room, members)
    }

    /// Members of what node 0 advertises as `kind`.
    pub fn around(mut mesh: Mesh, antenna: usize, kind: AdvertNodeType, members: u8) -> Self {
        mesh.ask(0, &format!("password {ADMIN}"));
        mesh.ask(0, "advert.zerohop");
        mesh.run_ms(10_000);
        let key = advertised_key(&mesh, kind);
        let heard = mesh.world.sent.borrow().len();
        Self {
            antenna,
            heard,
            mesh,
            key,
            members: (1..=members).map(|n| Member::new(n + 100, key)).collect(),
            outbox: VecDeque::new(),
            next_send: 0,
        }
    }

    /// Lets the members answer what they hear, and send what is waiting.
    pub fn run(&mut self, seconds: u64) {
        let stop = self.mesh.world.now.get() + seconds * 1000;
        while self.mesh.world.now.get() < stop {
            self.mesh.run_ms(20);
            let now = self.mesh.world.now.get();
            while let Some(packet) = self.hear(now) {
                for member in &mut self.members {
                    self.outbox.extend(member.receive(&packet));
                }
            }
            let world = &self.mesh.world;
            if now >= self.next_send
                && world.busy_until(self.antenna).is_none()
                && let Some(packet) = self.outbox.pop_front()
            {
                self.mesh.inject(&packet);
                // Leaves room for the answer.
                self.next_send = now + 1_500;
            }
        }
    }

    /// The next packet that ended and that the members could decode.
    fn hear(&mut self, now: u64) -> Option<Packet> {
        let sent = self.mesh.world.sent.borrow();
        while let Some(packet) = sent.get(self.heard).filter(|packet| packet.end <= now) {
            let index = self.heard;
            self.heard += 1;
            if packet.from != self.antenna
                && self.mesh.world.outcome(self.antenna, index) == Some(Outcome::Received)
            {
                return Some(Packet::decode(&packet.bytes).unwrap());
            }
        }
        None
    }

    fn login(&mut self, member: usize, password: &str, since: u32) -> Option<Vec<u8>> {
        let packet = self.members[member].login(password, Some(since));
        self.outbox.push_back(packet);
        self.members[member].responses.clear();
        self.run(5);
        self.members[member].responses.pop()
    }

    /// Whether the room confirmed the post.
    fn post(&mut self, member: usize, text: &str) -> bool {
        let (packet, ack) = self.members[member].post(text);
        self.confirmed(member, packet, &ack)
    }

    fn confirmed(&mut self, member: usize, packet: Vec<u8>, ack: &[u8]) -> bool {
        self.members[member].acks.clear();
        self.outbox.push_back(packet);
        self.run(5);
        self.members[member]
            .acks
            .iter()
            .any(|found| found.starts_with(ack))
    }

    /// A keep-alive, and how many posts the room says are waiting.
    fn keep_alive(&mut self, member: usize, since: u32) -> Option<u8> {
        let mut data = vec![KEEP_ALIVE];
        data.extend(since.to_le_bytes());
        let (packet, ack) = self.members[member].request(&data);
        assert!(self.confirmed(member, packet, &ack));
        self.members[member].acks.last()?.get(4).copied()
    }
}

/// The key in the last advert of this kind by node 0.
fn advertised_key(mesh: &Mesh, kind: AdvertNodeType) -> [u8; 32] {
    let sent = mesh.world.sent.borrow();
    sent.iter()
        .rev()
        .filter(|packet| packet.from == 0)
        .find_map(
            |packet| match Packet::decode(&packet.bytes).unwrap().payload {
                Payload::Advert(advert) if advert.app_data.as_ref()?.node_type == kind => {
                    assert!(advert.verify_signature());
                    Some(advert.public_key)
                }
                _ => None,
            },
        )
        .expect("no advert")
}

/// Runs a test on each room server there is.
fn on_each(test: impl Fn(Firmware)) {
    test(Firmware::Ours);
    #[cfg(official)]
    test(Firmware::OfficialRoom);
}

#[test]
fn members_get_the_posts_of_others_once() {
    on_each(|firmware| {
        let mut scene = Scene::new(firmware, 2);
        for member in 0..2 {
            let login = scene.login(member, PASSWORD, 0).expect("no answer");
            // Accepted, not an admin, may read and write, and the version.
            assert_eq!(login[4..8], [0, 0, 0, 2], "{firmware:?}");
            assert_eq!(login[12], 1);
        }
        assert!(scene.post(0, "Hoi allemaal"), "{firmware:?}");
        scene.run(20);
        assert_eq!(scene.members[1].texts(), ["Hoi allemaal"], "{firmware:?}");
        assert_eq!(scene.members[1].got[0].author, scene.members[0].author());
        assert!(scene.members[0].got.is_empty(), "{firmware:?}");
        assert!(scene.post(1, "Hoi"));
        scene.run(20);
        assert_eq!(scene.members[0].texts(), ["Hoi"], "{firmware:?}");
        assert_eq!(scene.members[1].got.len(), 1);
    });
}

#[test]
fn someone_who_was_away_gets_what_they_missed() {
    on_each(|firmware| {
        let mut scene = Scene::new(firmware, 3);
        scene.login(0, PASSWORD, 0).unwrap();
        for text in ["een", "twee", "drie"] {
            assert!(scene.post(0, text));
        }
        scene.run(10);
        scene.login(1, PASSWORD, 0).unwrap();
        scene.run(30);
        assert_eq!(scene.members[1].texts(), ["een", "twee", "drie"]);
        // With the time of the first one, only those after it.
        let first = scene.members[1].got[0].timestamp;
        scene.login(2, PASSWORD, first).unwrap();
        scene.run(30);
        assert_eq!(scene.members[2].texts(), ["twee", "drie"], "{firmware:?}");
    });
}

#[test]
fn a_wrong_password_gets_no_answer_or_only_reads() {
    on_each(|firmware| {
        let mut scene = Scene::new(firmware, 2);
        assert_eq!(scene.login(1, "wrong", 0), None, "{firmware:?}");
        assert!(!scene.post(1, "Hoi"));
        scene.mesh.ask(
            0,
            if firmware.is_ours() {
                "set room.read.only on"
            } else {
                "set allow.read.only on"
            },
        );
        scene.login(0, PASSWORD, 0).unwrap();
        let login = scene.login(1, "wrong", 0).expect("may not read");
        assert_eq!(login[4..8], [0, 0, 2, 0], "{firmware:?}");
        assert!(!scene.post(1, "Hoi"), "{firmware:?}");
        assert!(scene.post(0, "Lees maar"));
        scene.run(20);
        assert_eq!(scene.members[1].texts(), ["Lees maar"], "{firmware:?}");
        assert!(scene.members[0].got.is_empty());
    });
}

#[test]
fn a_repeated_post_is_confirmed_again_and_added_once() {
    on_each(|firmware| {
        let mut scene = Scene::new(firmware, 2);
        scene.login(0, PASSWORD, 0).unwrap();
        scene.login(1, PASSWORD, 0).unwrap();
        assert!(scene.post(0, "Een keer"));
        let (packet, ack) = scene.members[0].post_again("Een keer", 1);
        assert!(scene.confirmed(0, packet, &ack), "{firmware:?}");
        scene.run(20);
        assert_eq!(scene.members[1].texts(), ["Een keer"], "{firmware:?}");
    });
}

#[test]
fn an_old_message_is_ignored() {
    on_each(|firmware| {
        let mut scene = Scene::new(firmware, 1);
        scene.login(0, PASSWORD, 0).unwrap();
        scene.members[0].clock -= 100;
        assert!(!scene.post(0, "Van vroeger"), "{firmware:?}");
        assert_eq!(scene.login(0, PASSWORD, 0), None, "{firmware:?}");
    });
}

#[test]
fn posts_stop_after_three_tries_until_the_member_is_back() {
    on_each(|firmware| {
        let mut scene = Scene::new(firmware, 2);
        scene.login(0, PASSWORD, 0).unwrap();
        scene.login(1, PASSWORD, 0).unwrap();
        scene.members[1].confirms = false;
        assert!(scene.post(0, "Ben je er?"));
        scene.run(120);
        assert_eq!(scene.members[1].got.len(), 3, "{firmware:?}");
        scene.members[1].confirms = true;
        assert_eq!(scene.keep_alive(1, 0), Some(1), "{firmware:?}");
        scene.run(20);
        assert_eq!(scene.members[1].got.len(), 4, "{firmware:?}");
        assert_eq!(scene.keep_alive(1, 0), Some(0), "{firmware:?}");
        // It can also ask for older ones again.
        let before = scene.members[1].got[0].timestamp - 1;
        assert_eq!(scene.keep_alive(1, before), Some(1), "{firmware:?}");
        scene.run(20);
        // The official one can need more tries: it drops a confirmation that is
        // the same as an earlier one.
        let got = scene.members[1].got.len();
        assert!(
            got == 5 || got > 5 && !firmware.is_ours(),
            "{firmware:?}: {got}"
        );
    });
}

#[test]
fn a_member_behind_a_repeater_is_reached_over_its_route() {
    on_each(|firmware| {
        let repeater = Firmware::Ours;
        let mut scene = Scene::with_links(&[firmware, repeater], &[(0, 1), (1, 2)], 2);
        scene.login(0, PASSWORD, 0).expect("no answer");
        scene.login(1, PASSWORD, 0).expect("no answer");
        scene.run(10);
        assert_eq!(scene.members[0].route.as_ref().unwrap().hop_count(), 1);
        let before = scene.mesh.sent_by(0).len();
        assert!(scene.post(0, "Van ver"), "{firmware:?}");
        scene.run(30);
        assert_eq!(scene.members[1].texts(), ["Van ver"], "{firmware:?}");
        let sent = scene.mesh.sent_by(0);
        assert!(
            sent[before..].iter().all(|p| p.route_type.is_direct()),
            "{firmware:?}: {:?}",
            &sent[before..]
        );
    });
}

#[test]
fn an_admin_can_give_commands_and_others_cannot() {
    on_each(|firmware| {
        let mut scene = Scene::new(firmware, 2);
        scene.login(0, PASSWORD, 0).unwrap();
        let login = scene.login(1, ADMIN, 0).unwrap();
        assert_eq!(login[4..8], [0, 0, 1, 3], "{firmware:?}");
        for member in 0..2 {
            let packet = scene.members[member].command("set name Zolder");
            scene.outbox.push_back(packet);
            scene.run(10);
            assert_eq!(scene.members[member].cli.len(), member, "{firmware:?}");
        }
        assert!(scene.members[1].cli[0].contains("OK"));
    });
}

#[test]
fn its_status_counts_the_posts() {
    on_each(|firmware| {
        let mut scene = Scene::new(firmware, 2);
        scene.login(0, PASSWORD, 0).unwrap();
        scene.login(1, PASSWORD, 0).unwrap();
        assert!(scene.post(0, "een"));
        assert!(scene.post(0, "twee"));
        scene.run(20);
        scene.members[0].responses.clear();
        let (packet, _) = scene.members[0].request(&[1, 0, 0, 0, 0]);
        scene.outbox.push_back(packet);
        scene.run(5);
        let status = &scene.members[0].responses[0];
        assert_eq!(status[..4], scene.members[0].clock.to_le_bytes());
        // After the 48 bytes it shares with a repeater's: received and sent.
        assert_eq!(status[52..56], [2, 0, 2, 0], "{firmware:?}: {status:?}");
    });
}
