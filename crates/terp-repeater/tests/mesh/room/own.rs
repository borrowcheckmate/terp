//! What our room does that the official one doesn't.
use super::{ADMIN, PASSWORD, Scene, advertised_key};
use crate::{
    group_text, hops,
    sim::{Firmware, Mesh},
};
use terp_protocol::{AdvertNodeType, Payload, PayloadKind};

#[test]
fn posts_and_members_survive_a_restart() {
    let mut scene = Scene::new(Firmware::Ours, 3);
    scene.mesh.world.clock_offset_s.set(1_000_000);
    scene.login(0, PASSWORD, 0).unwrap();
    scene.login(1, PASSWORD, 0).unwrap();
    assert!(scene.post(0, "Voor de herstart"));
    scene.run(30);
    assert_eq!(scene.members[1].texts(), ["Voor de herstart"]);
    let (old, _) = scene.members[1].post("Nog een keer");
    scene.outbox.push_back(old.clone());
    scene.run(30);
    let before = scene.members[0].texts().len();
    // The clock starts again too, so it is behind the post.
    scene.mesh.world.clock_offset_s.set(0);
    scene.mesh.restart(0);
    assert!(scene.mesh.ask(0, "set room on").contains("OK"));
    assert!(
        scene
            .mesh
            .ask(0, "get room.status")
            .contains("members 2, posts 2")
    );
    // A recording of an earlier message isn't a new post.
    scene.outbox.push_back(old);
    scene.run(30);
    assert!(scene.mesh.ask(0, "get room.status").contains("posts 2,"));
    assert_eq!(scene.members[0].texts().len(), before);
    // No one has to log in again, or gets a post twice.
    assert!(scene.post(0, "Na de herstart"));
    scene.run(30);
    assert_eq!(
        scene.members[1].texts(),
        ["Voor de herstart", "Na de herstart"]
    );
    assert!(!scene.post(2, "Ik was er niet bij"));
    assert!(scene.members[1].got[1].timestamp > scene.members[1].got[0].timestamp);
}

#[test]
fn a_room_that_is_off_is_not_there() {
    let mut mesh = Mesh::new(1, &[(0, 1)], 1);
    assert!(mesh.ask(0, "get room").contains("> off"));
    mesh.ask(0, "advert.zerohop");
    mesh.run_ms(10_000);
    assert_eq!(mesh.sent_by(0).len(), 1);

    let mut scene = Scene::new(Firmware::Ours, 1);
    scene.login(0, PASSWORD, 0).unwrap();
    assert!(scene.mesh.ask(0, "set room off").contains("OK"));
    let before = scene.mesh.sent_by(0).len();
    assert!(!scene.post(0, "Hoi"));
    assert_eq!(scene.login(0, PASSWORD, 0), None);
    // It repeats nothing for itself, as these came straight to it.
    assert_eq!(scene.mesh.sent_by(0).len(), before);
}

#[test]
fn the_repeater_keeps_working_next_to_the_room() {
    let mut scene = Scene::with_links(&[Firmware::Ours; 2], &[(0, 1), (0, 2)], 2);
    scene.login(0, PASSWORD, 0).unwrap();
    scene.login(1, PASSWORD, 0).unwrap();
    let floods = |mesh: &Mesh, node| {
        mesh.sent_by(node)
            .iter()
            .filter(|packet| packet.payload.kind() == PayloadKind::GroupText)
            .count()
    };
    scene.mesh.inject(&group_text(1));
    scene.run(10);
    assert_eq!(floods(&scene.mesh, 0), 1);
    assert_eq!(floods(&scene.mesh, 1), 1);
    // Packets for the room itself go no further.
    let for_room = scene.mesh.sent_by(1).iter().any(|packet| {
        matches!(&packet.payload, Payload::AnonymousRequest(p) if p.destination_hash == scene.key[0])
    });
    assert!(!for_room);
}

#[test]
fn an_echo_of_a_flooded_post_is_not_repeated() {
    let mut scene = Scene::with_links(&[Firmware::Ours; 2], &[(0, 1), (0, 2)], 2);
    scene.login(0, PASSWORD, 0).unwrap();
    // Without the member's answer, the room doesn't know a route.
    let packet = scene.members[1].login(PASSWORD, Some(0));
    scene.mesh.inject(&packet);
    scene.mesh.run_ms(5_000);
    scene.heard = scene.mesh.world.sent.borrow().len();
    let before = scene.mesh.sent_by(0).len();
    assert!(scene.post(0, "Overal heen"));
    scene.run(20);
    let posts: Vec<_> = scene.mesh.sent_by(0)[before..]
        .iter()
        .filter(|packet| packet.payload.kind() == PayloadKind::TextMessage)
        .cloned()
        .collect();
    // It can send it again if the answer got lost, but an echo would have a hop.
    assert!(!posts.is_empty());
    for post in posts {
        assert!(post.route_type.is_flood());
        assert_eq!(hops(&post), 0);
    }
    assert_eq!(scene.members[1].texts()[0], "Overal heen");
}

#[test]
fn a_member_can_only_post_so_much() {
    let mut scene = Scene::new(Firmware::Ours, 1);
    scene.login(0, PASSWORD, 0).unwrap();
    let posted = (0..70)
        .filter(|n| scene.post(0, &format!("Bericht {n}")))
        .count();
    assert!((60..70).contains(&posted), "{posted}");
    assert!(scene.mesh.ask(0, "get room.status").contains("posts 32,"));
}

#[test]
fn a_new_password_ends_the_sessions_it_let_in() {
    let mut scene = Scene::new(Firmware::Ours, 2);
    scene.login(0, PASSWORD, 0).unwrap();
    scene.login(1, ADMIN, 0).unwrap();
    assert!(scene.mesh.ask(0, "set room.password nieuw").contains("OK"));
    assert!(!scene.post(0, "Hoi"));
    assert!(scene.post(1, "Hoi"));
    assert!(scene.mesh.ask(0, "password anders").contains("password"));
    assert!(!scene.post(1, "Hoi"));
    assert!(scene.login(0, "nieuw", 0).is_some());
}

#[test]
fn someone_denied_cannot_join() {
    let mut scene = Scene::new(Firmware::Ours, 1);
    let key: String = scene.members[0]
        .key()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert!(
        scene
            .mesh
            .ask(0, &format!("set acl {key} deny"))
            .contains("OK")
    );
    assert_eq!(scene.login(0, PASSWORD, 0), None);
}

#[test]
fn the_owner_can_post_as_the_room() {
    let mut scene = Scene::new(Firmware::Ours, 1);
    scene.login(0, PASSWORD, 0).unwrap();
    assert!(
        scene
            .mesh
            .ask(0, "room.post Vanavond onderhoud")
            .contains("OK")
    );
    scene.run(20);
    assert_eq!(scene.members[0].texts(), ["Vanavond onderhoud"]);
    assert_eq!(scene.members[0].got[0].author, scene.key[..4]);
    assert_eq!(scene.key, advertised_key(&scene.mesh, AdvertNodeType::Room));
    // To add the room without its advert.
    let key: String = scene.key.iter().map(|byte| format!("{byte:02x}")).collect();
    assert!(scene.mesh.ask(0, "get room.key").contains(&key));
}

#[test]
fn its_settings_can_be_read_back() {
    let mut mesh = Mesh::new(1, &[(0, 1)], 1);
    for (setting, value) in [
        ("room", "on"),
        ("room.name", "Buurtkamer"),
        ("room.password", "geheim"),
        ("room.read.only", "on"),
    ] {
        assert!(
            mesh.ask(0, &format!("set {setting} {value}"))
                .contains("OK")
        );
        let answer = mesh.ask(0, &format!("get {setting}"));
        assert!(answer.contains(&format!("> {value}")), "{answer}");
    }
    assert!(mesh.ask(0, "set room maybe").contains("Error"));
    assert!(
        mesh.ask(0, "set room.password 1234567890123456")
            .contains("Error")
    );
    assert!(mesh.ask(0, "unset room.password").contains("OK"));
    assert!(mesh.ask(0, "get room.password").contains("> hello"));
}
