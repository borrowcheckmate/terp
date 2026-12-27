//! The check after an update, also when the companion's connection was lost.

use super::sim::{Bluetooth, Mesh, Run, Sim};
use super::{FILE, updating};
use crate::companion::Transport;

const OLD: &str = "Terp 0.3.2+1b6d5c0c";

fn terp() -> (Run, Bluetooth) {
    updating("OTA: rebooting into the bootloader", OLD)
}

fn update(run: &mut Run, air: &mut Bluetooth) -> Result<(), String> {
    run.tool("Tower", "secret", Some(FILE), air, |_| {})
}

/// A terp repeater, and a companion that is lost during the transfer and away
/// for `away` tries after it.
fn lost(away: usize) -> (Run, Bluetooth) {
    let (run, air) = terp();
    {
        let mut line = air.line.borrow_mut();
        (line.breaks, line.away) = (true, away);
    }
    (run, air)
}

#[test]
fn connects_again_to_a_companion_lost_during_the_transfer() {
    let (mut run, mut air) = lost(0);
    update(&mut run, &mut air).unwrap();
    let line = air.line.borrow();
    assert_eq!((line.connects, line.starts), (1, 2));
    let said = run.output();
    assert!(
        said.contains("Lost the connection to the companion."),
        "{said}"
    );
    assert!(said.contains("Same public key and settings as before."));
}

#[test]
fn waits_for_a_companion_that_stays_away_a_while() {
    let (mut run, mut air) = lost(3);
    update(&mut run, &mut air).unwrap();
    assert_eq!(air.line.borrow().connects, 4);
    let said = run.output();
    assert!(
        said.contains("Can't reach the companion again: Bluetooth: Not found."),
        "{said}"
    );
    assert!(said.contains("Same public key and settings as before."));
}

#[test]
fn a_companion_gone_for_good_leaves_it_installed_and_not_checked() {
    let (mut run, mut air) = lost(usize::MAX);
    let error = update(&mut run, &mut air).unwrap_err();
    assert!(
        error.starts_with("The firmware is installed, but not checked. Can't reach"),
        "{error}"
    );
    assert!(
        error.contains("`terp nearby a1a1a1a1a1a1 --status`"),
        "{error}"
    );
    // One try finds it lost, and the others connect.
    assert_eq!(air.line.borrow().connects, 5, "no more than that");
    let commands = &run.mesh.borrow()[0].commands;
    assert_eq!(commands.iter().filter(|c| *c == "ota start").count(), 1);
}

#[test]
fn only_a_firmware_that_did_not_get_in_is_a_failed_update() {
    let (mut run, mut air) = terp();
    air.fails = true;
    let error = update(&mut run, &mut air).unwrap_err();
    assert!(!error.contains("installed, but"), "{error}");

    // It was read, over the connection that was kept, and runs what it ran.
    let (mut run, mut air) = terp();
    air.version = OLD.into();
    let error = update(&mut run, &mut air).unwrap_err();
    assert!(error.starts_with("The repeater runs"), "{error}");
    assert_eq!(air.line.borrow().connects, 0);

    // It never comes back.
    let (mut run, mut air) = terp();
    air.silent = true;
    let error = update(&mut run, &mut air).unwrap_err();
    assert!(
        error
            .starts_with("The firmware is installed, but not checked. The repeater doesn't answer"),
        "{error}"
    );
}

#[test]
fn a_boxed_link_connects_again_too() {
    let sim = Sim::new(Mesh::default());
    let line = sim.line.clone();
    line.borrow_mut().lost = true;
    let mut link: Box<dyn Transport> = Box::new(sim);
    assert!(link.send(&[0]).is_err());
    link.reconnect().unwrap();
    assert_eq!(line.borrow().connects, 1);
}
