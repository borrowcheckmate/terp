//! What the screens say when an installed firmware can't be checked, and what
//! stays in the terminal afterwards.

use ratatui::crossterm::event::KeyCode;

use super::*;

/// Confirms the update of Tower.
fn confirm(tui: &mut Tui) {
    tui.choose_update();
    tui.until("Update Tower?");
    tui.press(KeyCode::Enter);
}

#[test]
fn installed_but_not_checked_can_be_checked_again() {
    // Lost during the transfer, and away for as long as the run tries.
    let mut tui = Tui::new(World {
        change: |_, air| {
            let mut line = air.line.borrow_mut();
            (line.breaks, line.away) = (true, 5);
        },
        ..Default::default()
    });
    confirm(&mut tui);
    let screen = tui.until("> Check again");
    for words in [
        "Installed, but not checked",
        "got its firmware",
        "Can't reach the companion again",
        "MeshCore app",
        "Settings saved in",
        "  Close",
    ] {
        assert!(screen.contains(words), "{words}:\n{screen}");
    }
    assert!(!screen.contains("failed"), "{screen}");
    tui.press(KeyCode::Enter);
    let done = tui.until("> Close");
    assert!(done.contains("Tower is updated"), "{done}");
    assert!(
        done.contains("Same public key and settings as before."),
        "{done}"
    );
    let (asked, air) = tui.end();
    assert_eq!(sent_ota(&asked), 1, "nothing is sent again");
    assert_eq!(air, ["ready", "install 1000 None"]);
}

#[test]
fn escape_while_checking_again_comes_back_to_the_choice() {
    let mut tui = Tui::new(World {
        change: |_, air| {
            let mut line = air.line.borrow_mut();
            (line.breaks, line.away) = (true, usize::MAX);
        },
        ..Default::default()
    });
    confirm(&mut tui);
    tui.until("> Check again");
    tui.press(KeyCode::Enter);
    tui.press(KeyCode::Esc);
    assert!(tui.screen().contains("Stopping"));
    tui.until("> Check again");
    tui.press(KeyCode::Esc);
    assert!(tui.app.quit);
    tui.end();
}

#[test]
fn a_repeater_that_runs_the_old_firmware_is_a_failed_update() {
    let mut tui = Tui::new(World {
        change: |_, air| air.version = OLD.into(),
        ..Default::default()
    });
    confirm(&mut tui);
    let failed = tui.until("> Back");
    assert!(failed.contains("The update failed"), "{failed}");
    assert!(failed.contains("not the new firmware"), "{failed}");
    tui.end();
}

#[test]
fn what_happened_is_printed_afterwards_without_the_password() {
    let mut tui = Tui::new(World {
        change: |_, air| air.fails = true,
        ..Default::default()
    });
    confirm(&mut tui);
    tui.until("> Back");
    // Another login clears the screens' part of it.
    tui.press(KeyCode::Enter);
    tui.press(KeyCode::Enter);
    tui.typing("not-the-password");
    tui.press(KeyCode::Enter);
    tui.until("That didn't work");
    tui.app.history.push("a name with \u{1b}[2J".into());
    let mut out = Vec::new();
    crate::tui::print_log(&tui.app, &mut out);
    let log = String::from_utf8(out).unwrap();
    for words in [
        "Logged in.",
        "Saved ",
        "Sent 'ota start'.",
        "The transfer failed at 50%: Bluetooth: the connection broke.",
        "The transfer failed 5 times.",
        "No answer to the login",
        "a name with  [2J",
    ] {
        assert!(log.contains(words), "{words}:\n{log}");
    }
    assert!(!log.contains("secret") && !log.contains("not-the-password"));
    tui.end();
}
