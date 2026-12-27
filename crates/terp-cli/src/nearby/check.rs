//! After an update: reads the repeater again, and compares. It changes nothing
//! on the repeater, so it can be done again.

use std::time::Duration;

use super::{Air, LOGINS, Progress, Reading, Screen, compare, read};
use crate::companion::{Companion, REPEATER, Transport};

/// Logs in, and compares the repeater with `before` and the `commit` of the new
/// firmware, connecting to the companion again when the connection was lost. A repeater that can't be read is told
/// to `screen` as [`Progress::Unchecked`], as the firmware is installed then.
pub fn check<T: Transport>(
    companion: &mut Companion<T>,
    before: &Reading,
    commit: Option<&str>,
    password: &mut dyn FnMut(&str) -> String,
    say: &mut dyn FnMut(&str),
    air: &mut dyn Air,
    screen: &mut dyn Screen,
) -> Result<(), String> {
    match read_again(companion, before, password, say, air, screen) {
        Ok(after) => compare(before, &after, commit, say, screen),
        Err(why) => {
            screen.progress(Progress::Unchecked(why.clone()));
            Err(format!(
                "The firmware is installed, but not checked. {why} Look for the repeater in the MeshCore app, or check it with `terp nearby {} --status`.",
                &before.detail("public key")[..12]
            ))
        }
    }
}

/// The repeater once it runs again, with a few tries for it and the companion.
fn read_again<T: Transport>(
    companion: &mut Companion<T>,
    before: &Reading,
    password: &mut dyn FnMut(&str) -> String,
    say: &mut dyn FnMut(&str),
    air: &mut dyn Air,
    screen: &mut dyn Screen,
) -> Result<Reading, String> {
    let key = before.detail("public key");
    let (mut lost, mut last) = (false, String::new());
    for attempt in 0..LOGINS {
        if attempt > 0 {
            air.pause(Duration::from_secs(10));
        }
        // Also where a screen stops it while the companion stays away.
        if !screen.progress(Progress::Restarting) {
            return Err("Stopped.".into());
        }
        if lost && let Err(e) = companion.reconnect() {
            last = format!(
                "Can't reach the companion again: {e} If the MeshCore app is connected to it, disconnect it."
            );
            say(&last);
            continue;
        }
        match read(companion, key, password, say, screen, |_, _| Ok(())) {
            Ok((after, ())) => return Ok(after),
            Err(e) if e == "Stopped." => return Err(e),
            Err(e) => {
                say(&e);
                lost = e.starts_with("Lost the connection");
                last = e;
            }
        }
    }
    if lost {
        return Err(last);
    }
    let contacts = companion.contacts()?;
    if contacts
        .iter()
        .any(|c| c.kind == REPEATER && c.name == before.name && c.hex() != key)
    {
        return Err(
            "A repeater with its name came back with another public key: it lost its identity."
                .into(),
        );
    }
    Err(format!(
        "The repeater doesn't answer after the update. {last}"
    ))
}
