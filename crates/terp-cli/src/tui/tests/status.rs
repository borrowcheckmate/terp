//! The menu, the status and the details.

use ratatui::crossterm::event::MouseEventKind;

use super::*;

#[test]
fn shows_the_status_and_refreshes_it_on_the_same_login() {
    let mut tui = Tui::new(World::default());
    tui.log_in("secret");
    tui.until("> Status");
    tui.press(KeyCode::Enter);
    assert!(tui.screen().contains("Asking over the mesh"));
    let status = tui.until("> Refresh");
    for line in [
        "Status of Tower",
        "Version:          Terp 0.3.2+1b6d5c0c",
        "Uptime:           3 d 4 h",
        "Airtime received: 1 h 2 min (1.4%)",
        "  Back",
    ] {
        assert!(status.contains(line), "{line}:\n{status}");
    }
    let small = tui.draw(40, 8).0.join("\n");
    assert!(small.contains("> Refresh"), "stays in view:\n{small}");
    tui.click("Refresh");
    assert!(tui.screen().contains("Asking over the mesh"));
    tui.until("> Refresh");
    tui.click("Back");
    assert!(tui.screen().contains("> Status"));
    tui.press(KeyCode::Esc);
    assert!(tui.screen().contains("Choose the repeater"));
    assert!(tui.files().is_empty(), "saves nothing");
    let (asked, air) = tui.end();
    let once = ["status", "ver"];
    assert_eq!(asked, [&["login"][..], &once, &once].concat());
    assert!(air.is_empty());
}

#[test]
fn a_status_without_answer_can_be_asked_again() {
    let mut tui = Tui::new(World {
        change: |r, _| r.deaf_to = "status",
        ..Default::default()
    });
    tui.log_in("secret");
    tui.until("> Status");
    tui.press(KeyCode::Enter);
    let failed = tui.until("> Refresh");
    assert!(
        failed.contains("No answer to the status request."),
        "{failed}"
    );
    tui.press(KeyCode::Enter);
    tui.until("> Refresh");
    let (asked, _) = tui.end();
    let logins = asked.iter().filter(|a| *a == "login").count();
    assert_eq!(
        logins, 2,
        "logs in again, as the repeater may have forgotten"
    );
}

#[test]
fn escape_cancels_the_login_and_the_status() {
    let mut tui = Tui::new(World::default());
    tui.log_in("secret");
    tui.press(KeyCode::Esc);
    assert!(tui.screen().contains("Stopping"));
    tui.until("Filter:");
    tui.press(KeyCode::Enter);
    tui.typing("secret");
    tui.press(KeyCode::Enter);
    tui.until("> Status");
    tui.press(KeyCode::Enter);
    tui.press(KeyCode::Esc);
    assert!(tui.screen().contains("Stopping"));
    let menu = tui.until("> Status");
    assert!(menu.contains("Logged in."), "{menu}");
    tui.end();
}

/// Up to the status of Tower.
fn to_status(tui: &mut Tui) {
    tui.log_in("secret");
    tui.until("> Status");
    tui.press(KeyCode::Enter);
    tui.until("> Refresh");
}

/// The lines of the text, on a terminal too low for all of them.
fn low(tui: &Tui) -> Vec<String> {
    tui.draw(80, 12).0[2..9].to_vec()
}

#[test]
fn shows_the_details_and_scrolls_them() {
    let mut tui = Tui::new(World::default());
    to_status(&mut tui);
    tui.click("Details");
    assert!(tui.screen().contains("Asking over the mesh"));
    let details = tui.until("> Back");
    for line in [
        "Details of Tower",
        "Self-test",
        "  Bridge: 2 min 5 s ago, SNR 7.5 dB",
    ] {
        assert!(details.contains(line), "{line}:\n{details}");
    }

    let top = low(&tui);
    assert_eq!(top[0], "Self-test");
    tui.press(KeyCode::Down);
    assert_eq!(low(&tui)[..6], top[1..], "one line down");
    tui.press(KeyCode::Up);
    assert_eq!(low(&tui), top);
    tui.press(KeyCode::PageDown);
    tui.press(KeyCode::PageDown);
    let end = low(&tui);
    assert_eq!(end[5], "Clock", "stops at the last line: {end:?}");
    // One step back shows at once, however far it was pushed.
    tui.scroll(MouseEventKind::ScrollUp);
    assert_eq!(low(&tui)[1..], end[..6]);
    assert!(tui.draw(80, 12).0.join("\n").contains("> Back"));

    tui.press(KeyCode::Enter);
    let status = tui.screen();
    assert!(
        status.contains("Uptime:") && status.contains("> Refresh"),
        "{status}"
    );
    assert!(tui.files().is_empty(), "saves nothing");
    let (asked, _) = tui.end();
    let logins = asked.iter().filter(|a| *a == "login").count();
    assert_eq!(logins, 1, "{asked:?}");
}

#[test]
fn escape_stops_the_details_after_the_question_under_way() {
    let mut tui = Tui::new(World::default());
    to_status(&mut tui);
    tui.click("Details");
    tui.press(KeyCode::Esc);
    assert!(tui.screen().contains("Stopping"));
    let status = tui.until("> Refresh");
    assert!(status.contains("Status of Tower"), "{status}");
    tui.end();
}

#[test]
fn details_without_answer_say_so() {
    let mut tui = Tui::new(World {
        change: |r, _| r.deaf_to = "selftest",
        ..Default::default()
    });
    to_status(&mut tui);
    tui.click("Details");
    let failed = tui.until("> Back");
    assert!(failed.contains("No answer to 'selftest'."), "{failed}");
    tui.press(KeyCode::Esc);
    assert!(tui.screen().contains("  Details"));
    tui.end();
}
