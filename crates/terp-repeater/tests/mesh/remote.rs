//! Logging in to a repeater, and telemetry that is sent by itself. `cargo xtask
//! compare-official` runs the same tests against the official repeater.
use crate::{
    in_region,
    room::{ADMIN, Scene},
    sim::{Firmware, Mesh},
};
use terp_protocol::{AdvertNodeType, Packet, Path, PayloadKind, RouteType};

const READER: &str = "kijker";
const TELEMETRY: [u8; 5] = [3, 0, 0, 0, 0];
const TAG: [u8; 4] = [9, 8, 7, 6];
/// A change of more than 0.1 V or 0.5 °C.
const DELTAS: [u8; 8] = [1, 116, 0, 10, 2, 103, 0, 5];

/// Runs a test on each repeater there is.
fn on_each(test: impl Fn(Firmware)) {
    test(Firmware::Ours);
    #[cfg(official)]
    test(Firmware::Official);
}

/// A repeater with a read-only password, two regions, a battery and a sensor.
fn scene(firmware: Firmware, members: u8) -> Scene {
    let mut mesh = Mesh::running(&[firmware], &[(0, 1)], 1);
    mesh.world.measured.set(Some((4_100, 215)));
    mesh.ask(0, &format!("set ro.password {READER}"));
    for command in ["region put nl", "region put eu", "region default nl"] {
        mesh.ask(0, command);
    }
    // Ours reads its sensors now and then instead of when asked.
    mesh.run_ms(3_600_000);
    Scene::around(mesh, 1, AdvertNodeType::Repeater, members)
}

fn send(scene: &mut Scene, member: usize, packet: Vec<u8>) -> Option<Vec<u8>> {
    scene.members[member].responses.clear();
    scene.outbox.push_back(packet);
    scene.run(5);
    scene.members[member].responses.pop()
}

fn login(scene: &mut Scene, member: usize, password: &str) -> Option<Vec<u8>> {
    let packet = scene.members[member].login(password, None);
    send(scene, member, packet)
}

fn ask(scene: &mut Scene, member: usize, data: &[u8]) -> Option<Vec<u8>> {
    let packet = scene.members[member].request(data).0;
    send(scene, member, packet)
}

fn subscribe_data(seconds: u16, deltas: &[u8]) -> Vec<u8> {
    let mut data = vec![8];
    data.extend(TAG);
    data.extend(seconds.to_le_bytes());
    data.extend([0, deltas.len() as u8]);
    data.extend(deltas);
    data
}

fn subscribe(scene: &mut Scene, seconds: u16) -> Vec<u8> {
    ask(scene, 0, &subscribe_data(seconds, &DELTAS)).expect("no answer")
}

/// How many times telemetry was sent by itself in this time.
fn pushes(scene: &mut Scene, seconds: u64) -> usize {
    scene.members[0].responses.clear();
    scene.run(seconds);
    let responses = &scene.members[0].responses;
    assert!(responses.iter().all(|response| response[..4] == TAG));
    responses.len()
}

#[test]
fn the_read_only_password_gives_that_role() {
    on_each(|firmware| {
        let mut scene = scene(firmware, 3);
        let reader = login(&mut scene, 0, READER).expect("no answer");
        // Accepted, not an admin, the role, and the version.
        assert_eq!(reader[4..8], [0, 0, 0, 1], "{firmware:?}");
        assert_eq!(reader[12], 2);
        let admin = login(&mut scene, 1, ADMIN).expect("no answer");
        assert_eq!(admin[4..8], [0, 0, 1, 3], "{firmware:?}");
        assert_eq!(login(&mut scene, 2, "wrong"), None, "{firmware:?}");
        scene.mesh.ask(0, "set ro.password");
        for password in [READER, "ro.password", "readonly"] {
            assert_eq!(login(&mut scene, 2, password), None, "{firmware:?}");
        }
    });
}

#[test]
fn a_guest_password_keeps_others_from_the_version() {
    // The request for the owner info, which starts with the version.
    const OWNER: [u8; 1] = [7];
    on_each(|firmware| {
        let mut scene = scene(firmware, 3);
        assert!(login(&mut scene, 0, "").is_some(), "{firmware:?}");
        assert!(ask(&mut scene, 0, &OWNER).is_some(), "{firmware:?}");
        scene.mesh.ask(0, "set guest.password gast");
        assert_eq!(login(&mut scene, 1, ""), None, "{firmware:?}");
        assert_eq!(ask(&mut scene, 1, &OWNER), None, "{firmware:?}");
        assert!(login(&mut scene, 2, "gast").is_some(), "{firmware:?}");
        assert!(ask(&mut scene, 2, &OWNER).is_some(), "{firmware:?}");
        // The official firmware lets those stay who were in.
        if firmware == Firmware::Ours {
            assert_eq!(ask(&mut scene, 0, &OWNER), None);
        }
    });
}

#[test]
fn a_guest_password_ends_commands_without_a_login() {
    let mut scene = scene(Firmware::Ours, 1);
    let packets = |scene: &mut Scene| {
        let before = scene.mesh.world.sent.borrow().len();
        // Goes out as a password does, and the command is the text.
        login(scene, 0, "cli ver");
        scene.mesh.world.sent.borrow().len() - before
    };
    assert_eq!(packets(&mut scene), 2, "the command and its answer");
    scene.mesh.ask(0, "set guest.password gast");
    assert_eq!(packets(&mut scene), 1, "only the command");
}

#[test]
fn a_read_only_login_reads_and_changes_nothing() {
    on_each(|firmware| {
        let mut scene = scene(firmware, 2);
        login(&mut scene, 0, READER).unwrap();
        let telemetry = ask(&mut scene, 0, &TELEMETRY).unwrap();
        assert_eq!(
            telemetry[4..12],
            [
                1,
                116,
                410u16.to_be_bytes()[0],
                410u16.to_be_bytes()[1],
                2,
                103,
                0,
                215
            ],
            "{firmware:?}"
        );
        // Without the sensors, if the app asks for that.
        let battery = ask(&mut scene, 0, &[3, 0xff, 0, 0, 0]).unwrap();
        assert_eq!(battery[8..].iter().max(), Some(&0), "{firmware:?}");
        assert!(ask(&mut scene, 0, &[1, 0, 0, 0, 0]).is_some(), "status");
        assert_eq!(ask(&mut scene, 0, &[5, 0, 0]), None, "access list");

        for command in [
            "set name Zolder",
            "password hacked",
            "set ro.password hacked",
            "get ro.password",
            "reboot",
        ] {
            let packet = scene.members[0].command(command);
            send(&mut scene, 0, packet);
        }
        let said = scene.members[0].cli.join("\n");
        assert!(!said.contains("OK") && !said.contains(READER), "{said}");
        assert!(!scene.mesh.ask(0, "get name").contains("Zolder"));
        assert!(login(&mut scene, 1, ADMIN).is_some(), "{firmware:?}");
    });
}

#[test]
fn a_subscriber_gets_telemetry_when_it_changes() {
    on_each(|firmware| {
        let mut scene = scene(firmware, 1);
        login(&mut scene, 0, READER).unwrap();
        let answer = subscribe(&mut scene, 600);
        assert_eq!(answer[..4], scene.members[0].clock.to_le_bytes());
        assert_eq!(answer[4..8], [88, 2, 0, 0], "{firmware:?}");
        assert_eq!(answer[8..10], *b"nl", "{firmware:?}");

        // The first reading, and then only enough of a change.
        assert_eq!(pushes(&mut scene, 70), 1, "{firmware:?}");
        assert_eq!(
            scene.members[0].responses[0][8..16],
            [1, 116, 1, 154, 2, 103, 0, 215],
            "{firmware:?}"
        );
        assert_eq!(pushes(&mut scene, 130), 0, "{firmware:?}");
        scene.mesh.world.measured.set(Some((4_100, 220)));
        assert_eq!(pushes(&mut scene, 70), 0, "{firmware:?}");
        scene.mesh.world.measured.set(Some((4_100, 221)));
        assert_eq!(pushes(&mut scene, 70), 1, "{firmware:?}");
        scene.mesh.world.measured.set(Some((4_100, -30)));
        assert_eq!(pushes(&mut scene, 70), 1, "{firmware:?}");
        // Over the route it knows.
        let last = scene.mesh.sent_by(0).pop().unwrap();
        assert!(last.route_type.is_direct(), "{firmware:?}");

        // It ends by itself.
        scene.run(240);
        scene.mesh.world.measured.set(Some((4_100, 300)));
        assert_eq!(pushes(&mut scene, 130), 0, "{firmware:?}");
    });
}

#[test]
fn without_a_route_telemetry_floods_in_the_region_of_the_request() {
    on_each(|firmware| {
        let mut scene = scene(firmware, 1);
        // A login over a route, which doesn't say what the route back is.
        scene.members[0].confirms = false;
        scene.members[0].route = Some(Path::empty());
        login(&mut scene, 0, READER).unwrap();
        scene.members[0].route = None;
        let request = scene.members[0].request(&subscribe_data(600, &DELTAS)).0;
        let answer = send(&mut scene, 0, in_region(&request, "eu")).unwrap();
        assert_eq!(answer[8..10], *b"eu", "{firmware:?}");
        assert_eq!(pushes(&mut scene, 70), 1, "{firmware:?}");
        let sent = scene.mesh.sent_by(0);
        let push = sent
            .iter()
            .rfind(|packet| packet.payload.kind() == PayloadKind::Response)
            .unwrap();
        assert_eq!(push.route_type, RouteType::TransportFlood);
        let bytes = push.encode().unwrap();
        assert_eq!(Packet::decode(&in_region(&bytes, "eu")).unwrap(), *push);
    });
}

#[test]
fn a_subscription_has_limits() {
    on_each(|firmware| {
        let mut scene = scene(firmware, 1);
        login(&mut scene, 0, READER).unwrap();
        let hour = 3_600u16.to_le_bytes();
        assert_eq!(subscribe(&mut scene, u16::MAX)[4..6], hour, "{firmware:?}");
        // No minimum changes, or too many.
        for deltas in [&[][..], &[1, 116], &[1; 15]] {
            let answer = ask(&mut scene, 0, &subscribe_data(600, deltas)).unwrap();
            assert_eq!(answer[4..8], [0; 4], "{firmware:?} {deltas:?}");
        }
        // Without a region to send it in.
        scene.mesh.ask(0, "region default <null>");
        assert_eq!(subscribe(&mut scene, 600)[4..8], [0; 4], "{firmware:?}");
    });
}

#[test]
fn a_subscription_ends_when_asked_or_with_the_login() {
    on_each(|firmware| {
        let mut scene = scene(firmware, 1);
        login(&mut scene, 0, READER).unwrap();
        subscribe(&mut scene, 3_600);
        assert_eq!(pushes(&mut scene, 70), 1, "{firmware:?}");
        let answer = ask(&mut scene, 0, &[9]).unwrap();
        assert_eq!(answer[4..12], [0; 8], "{firmware:?}");
        scene.mesh.world.measured.set(Some((4_100, 300)));
        assert_eq!(pushes(&mut scene, 130), 0, "{firmware:?}");
    });
}

/// The official one has neither: a login there stays until it is removed.
#[test]
fn a_silent_subscriber_stays_until_the_password_changes() {
    let mut scene = scene(Firmware::Ours, 1);
    login(&mut scene, 0, READER).unwrap();
    subscribe(&mut scene, 3_600);
    assert_eq!(pushes(&mut scene, 70), 1);
    scene.run(40 * 60);
    scene.mesh.world.measured.set(Some((4_100, 300)));
    assert_eq!(pushes(&mut scene, 70), 1);
    scene.mesh.ask(0, "set ro.password iets-anders");
    scene.mesh.world.measured.set(Some((4_100, 100)));
    assert_eq!(pushes(&mut scene, 130), 0);
    assert_eq!(ask(&mut scene, 0, &TELEMETRY), None);
}

#[test]
fn a_guest_sees_no_sensors_and_cannot_subscribe() {
    // The official one has no guests with a blank password by default.
    let mut scene = scene(Firmware::Ours, 1);
    let guest = login(&mut scene, 0, "").unwrap();
    assert_eq!(guest[4..8], [0; 4]);
    let telemetry = ask(&mut scene, 0, &TELEMETRY).unwrap();
    assert_eq!(telemetry[4..8], [1, 116, 1, 154]);
    assert_eq!(telemetry[8..].iter().max(), Some(&0));
    assert_eq!(ask(&mut scene, 0, &subscribe_data(600, &DELTAS)), None);
    assert_eq!(ask(&mut scene, 0, &[9]), None);
}
