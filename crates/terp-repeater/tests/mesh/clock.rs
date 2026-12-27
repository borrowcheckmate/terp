//! Taking the time from the adverts of others.
use crate::{Firmware, Mesh, load, sim::World};
use terp_protocol::Payload;

const START: u32 = 1_790_000_000;

fn now_s(world: &World) -> u32 {
    START + (world.now.get() / 1000) as u32
}

/// Lets a node advertise a time that is this much off.
fn advertise(mesh: &mut Mesh, node: u32, off_s: i32) {
    let time = now_s(&mesh.world).saturating_add_signed(off_s);
    mesh.inject(&load::advert(node, time));
    mesh.run_ms(60_000);
}

fn shows(mesh: &mut Mesh, expected: &str) {
    let answer = mesh.ask(0, "clock");
    assert!(answer.contains(expected), "{answer:?}, not {expected:?}");
}

fn clock_s(mesh: &mut Mesh) -> u32 {
    let answer = mesh.ask(0, "clock");
    let time = answer.split("Clock: ").nth(1).unwrap();
    time.split([' ', '\r']).next().unwrap().parse().unwrap()
}

#[test]
fn a_clock_that_nobody_set_takes_the_time_of_five_nodes() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(0, 1)], 1);
    // One is years ahead, one has an unset clock, and one says it twice.
    advertise(&mut mesh, 1, 100_000_000);
    advertise(&mut mesh, 2, -1_000_000_000);
    for node in [3, 3, 4, 5, 6] {
        advertise(&mut mesh, node, -10);
    }
    shows(&mut mesh, "(not set, heard 5 of the 5 nodes it needs)");
    advertise(&mut mesh, 7, 30);
    shows(&mut mesh, "(from the mesh)");
    let off = clock_s(&mut mesh).abs_diff(now_s(&mesh.world));
    assert!(off < 60, "{off} s off");
    // Its own adverts have that time now.
    mesh.ask(0, "advert");
    mesh.run_ms(60_000);
    let own = mesh
        .sent_by(0)
        .into_iter()
        .rev()
        .find_map(|packet| match packet.payload {
            Payload::Advert(advert) => Some(advert.timestamp),
            _ => None,
        });
    assert!(own.unwrap() > START);
}

#[test]
fn a_forged_advert_does_not_count() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(0, 1)], 1);
    for node in 1..=8 {
        let mut forged = load::advert(node, now_s(&mesh.world));
        // In the signature, which comes before the name.
        let place = forged.len() - 20;
        forged[place] ^= 1;
        mesh.inject(&forged);
        mesh.run_ms(60_000);
    }
    shows(&mut mesh, "heard 0 of the 5");
}

#[test]
fn the_owners_time_always_wins() {
    for by_mesh_first in [false, true] {
        let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(0, 1)], 1);
        if by_mesh_first {
            for node in 1..=5 {
                advertise(&mut mesh, node, 0);
            }
            shows(&mut mesh, "(from the mesh)");
        }
        // Even an earlier one, as the mesh can be wrong.
        let owners = START - 1_000_000;
        assert!(mesh.ask(0, &format!("time {owners}")).contains("OK"));
        for node in 1..=8 {
            advertise(&mut mesh, node, 0);
        }
        assert!(clock_s(&mut mesh) < START, "by mesh first: {by_mesh_first}");
    }
}

#[test]
fn it_can_be_turned_off() {
    let mut mesh = Mesh::running(&[Firmware::OursDutch], &[(0, 1)], 1);
    mesh.ask(0, "set clock.mesh off");
    for node in 1..=8 {
        advertise(&mut mesh, node, 0);
    }
    shows(&mut mesh, "(not set)");
}
