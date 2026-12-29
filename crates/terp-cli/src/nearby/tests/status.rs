//! The statistics and details, against the simulated companion.

use super::sim::{Heard, KEY_A, KEY_B, Mesh, Repeater, Sim, repeater};
use super::*;

/// Logs in and asks the status, as `terp nearby --status` does.
fn status_of(change: impl FnOnce(&mut Repeater)) -> (Result<Vec<String>, String>, Vec<String>) {
    let mut r = repeater("Tower", KEY_A);
    change(&mut r);
    let mesh = Mesh::new(vec![r].into());
    let mut companion = Companion::start(Sim::new(mesh.clone())).unwrap();
    let say = &mut |_: &str| {};
    let mut on = login(&mut companion, "Tower", &mut |_| "secret".into(), say).unwrap();
    let lines = status(&mut companion, &mut on, say, &mut ());
    logout(&mut companion, &on);
    let repeater = &mesh.borrow()[0];
    assert!(!repeater.admin, "logged out");
    (lines, repeater.asked.clone())
}

#[test]
fn the_status_takes_a_few_messages_and_changes_nothing() {
    let (lines, asked) = status_of(|_| {});
    assert_eq!(asked, ["login", "status", "ver"]);
    assert_eq!(
        lines.unwrap(),
        [
            "Version:          Terp 0.3.2+1b6d5c0c",
            "Uptime:           3 d 4 h",
            "Battery:          4012 mV",
            "Noise floor:      -112 dBm",
            "Last packet:      RSSI -87 dBm, SNR 7.5 dB",
            "Received:         1234 (flood 1000, direct 234)",
            "Sent:             567 (flood 500, direct 67)",
            "Duplicates:       89 (flood 80, direct 9)",
            "Receive errors:   3",
            "Send queue:       2",
            "Airtime sent:     12 min 3 s (0.3%)",
            "Airtime received: 1 h 2 min (1.4%)",
        ]
    );
}

#[test]
fn the_status_of_older_and_other_firmware_leaves_out_what_it_lacks() {
    // Without the last two fields, and padded with zeros to a whole block.
    let (lines, asked) = status_of(|r| {
        r.version = "v1.19.0-a292187 (Build: 03-Dec-2026)".into();
        r.stats.truncate(46);
        r.stats.resize(58, 0);
    });
    assert_eq!(asked, ["login", "status", "ver"]);
    let lines = lines.unwrap().join("\n");
    assert!(lines.contains("Duplicates:       89"), "{lines}");
    for missing in ["Receive errors", "Airtime received"] {
        assert!(!lines.contains(missing), "{lines}");
    }

    // A much shorter answer: the battery, the queue and the noise floor.
    let (lines, _) = status_of(|r| r.stats.truncate(4));
    assert_eq!(
        lines.unwrap(),
        [
            "Version:          Terp 0.3.2+1b6d5c0c",
            "Battery:          4012 mV",
            "Noise floor:      -112 dBm",
            "Send queue:       2",
        ]
    );
}

#[test]
fn a_status_without_answer_says_so() {
    let (lines, asked) = status_of(|r| r.deaf_to = "status");
    assert_eq!(lines.unwrap_err(), "No answer to the status request.");
    assert_eq!(asked, ["login", "status", "status", "status", "status"]);
}

/// Logs in and asks the status and the details, as `--status --details` does.
fn details_of(change: impl FnOnce(&mut Repeater)) -> (Result<Vec<String>, String>, Vec<String>) {
    let mut r = repeater("Tower", KEY_A);
    change(&mut r);
    let mesh = Mesh::new(vec![r, repeater("Bridge", KEY_B)].into());
    let mut companion = Companion::start(Sim::new(mesh.clone())).unwrap();
    let say = &mut |_: &str| {};
    let mut on = login(&mut companion, "Tower", &mut |_| "secret".into(), say).unwrap();
    status(&mut companion, &mut on, say, &mut ()).unwrap();
    mesh.borrow_mut()[0].asked.clear();
    let lines = details(&mut companion, &mut on, say, &mut ());
    logout(&mut companion, &on);
    let asked = mesh.borrow()[0].asked.clone();
    (lines, asked)
}

/// The answer under `heading`.
fn under<'a>(lines: &'a [String], heading: &str) -> Vec<&'a str> {
    let at = lines.iter().position(|l| l == heading).unwrap();
    let answer = lines[at + 1..].iter().take_while(|l| l.starts_with("  "));
    answer.map(|l| l.trim_start()).collect()
}

#[test]
fn the_details_of_terp_are_asked_once_each_and_put_under_headings() {
    let (lines, asked) = details_of(|_| {});
    assert_eq!(
        asked,
        [
            "selftest",
            "stats-forward",
            "stats-delivery",
            "stats-filter",
            "stats-adverts",
            "neighbours request",
            "get bat.gate.status",
            "get dc.gate.status",
            "get room.status",
            "clock",
        ]
    );
    assert_eq!(
        lines.unwrap(),
        [
            "Self-test",
            "  OK",
            "Passed on",
            "  500 flooded",
            "  67 with a known route",
            "  not: 340 past the hop limit",
            "  not: 12 from a region it doesn't serve",
            "  not: 1 damaged or unknown",
            "Delivery",
            "  sent again: 2 with a known route, 1 of those arrived then (50%)",
            "  sent again: 9 flooded, 1 of those arrived then (11%)",
            "  left out: 30 the neighbours already had",
            "Filtered",
            "  4 direct messages over the limit",
            "Adverts refused",
            "  5 of nodes that sent too many",
            "Neighbours",
            "  Bridge: 2 min 5 s ago, SNR 7.5 dB",
            "Battery gate",
            "  on, repeating, 4012 mV",
            "Duty cycle gate",
            "  duty 1%, shed 0%, heard 3%, quiet for 60 s, gate on, gated 0",
            "Room",
            "  closed, key 11111111, members 0, posts 0, received 0, sent 0",
            "Clock",
            "  2026-12-27 10:00 UTC (from the mesh)",
        ]
    );
}

/// As Terp answered before it counted what it passes on.
#[test]
fn older_counters_claim_nothing_they_did_not_count() {
    let (lines, _) = details_of(|r| {
        r.diagnostics.remove("stats-forward");
        for (command, answer) in [
            (
                "stats-delivery",
                r#"{"resent":5177,"arrived_after_resend":13,"skipped":0}"#,
            ),
            (
                "stats-filter",
                r#"{"malformed":0,"age":0,"blocked":0,"rate":0,"gate":0}"#,
            ),
            // One that this doesn't know yet, and no counters at all.
            ("stats-adverts", r#"{"node_limit":0,"too_long":2}"#),
            ("get dc.gate.status", "{odd}"),
        ] {
            r.diagnostics.insert(command.into(), answer.into());
        }
    });
    let lines = lines.unwrap();
    assert!(!lines.iter().any(|l| l == "Passed on"), "{lines:?}");
    assert_eq!(under(&lines, "Delivery"), ["sent again: 5177"]);
    assert_eq!(under(&lines, "Filtered"), ["none"]);
    assert_eq!(under(&lines, "Adverts refused"), ["2 too long"]);
    assert_eq!(under(&lines, "Duty cycle gate"), ["{odd}"]);
}

#[test]
fn a_question_the_repeater_does_not_know_is_left_out() {
    let (lines, _) = details_of(|r| {
        r.diagnostics.remove("get room.status");
        r.diagnostics.insert(
            "stats-delivery".into(),
            "CLI: unknown command; use help".into(),
        );
    });
    let lines = lines.unwrap().join("\n");
    assert!(
        !lines.contains("Room") && !lines.contains("Delivery"),
        "{lines}"
    );
    assert!(lines.contains("Duty cycle gate"), "{lines}");
}

#[test]
fn other_firmware_is_asked_only_what_it_answers() {
    let official = "v1.19.0-a292187 (Build: 03-Dec-2026)";
    let (lines, asked) = details_of(|r| {
        r.version = official.into();
        r.diagnostics
            .insert("clock".into(), "10:00 - 27/12/2026 UTC".into());
    });
    assert_eq!(asked, ["neighbours request", "clock"]);
    let lines = lines.unwrap();
    assert_eq!(
        under(&lines, "Neighbours"),
        ["Bridge: 2 min 5 s ago, SNR 7.5 dB"]
    );
    assert_eq!(under(&lines, "Clock"), ["10:00 - 27/12/2026 UTC"]);

    let (lines, asked) = details_of(|r| {
        r.version = official.into();
        r.neighbours = None;
        // A name or answer from the radio can't move the cursor.
        r.diagnostics.insert(
            "neighbors".into(),
            "B2B2B2B2:125:30\nAABBCCDD:5:-29\u{1b}[2J".into(),
        );
    });
    assert_eq!(asked[4..], ["neighbors", "clock"]);
    assert_eq!(
        under(&lines.unwrap(), "Neighbours"),
        ["Bridge: 2 min 5 s ago, SNR 7.5 dB", "AABBCCDD:5:-29[2J"]
    );
}

#[test]
fn a_detail_without_answer_is_said_and_the_rest_still_asked() {
    let (lines, asked) = details_of(|r| r.deaf_to = "stats-filter");
    let lines = lines.unwrap();
    assert_eq!(under(&lines, "Filtered"), ["No answer."]);
    assert!(lines.iter().any(|l| l == "Clock"), "{lines:?}");
    assert_eq!(asked.iter().filter(|a| *a == "stats-filter").count(), 4);

    // Nothing at all: it stops at the first.
    let (lines, asked) = details_of(|r| r.deaf_to = "selftest");
    assert_eq!(lines.unwrap_err(), "No answer to 'selftest'.");
    assert_eq!(asked, ["selftest"; 4]);
}

/// As many neighbours as `count`, the newest first.
fn neighbours(count: u8) -> Option<Vec<Heard>> {
    let one = |i: u8| ([0x0a, 0, 0, i], 60 * u32::from(i), -29);
    Some((0..count).map(one).collect())
}

fn requests(asked: &[String]) -> usize {
    asked.iter().filter(|a| *a == "neighbours request").count()
}

#[test]
fn a_long_list_of_neighbours_takes_more_requests_up_to_five() {
    for (count, sent, shown, missing) in [(40, 3, 40, 0), (75, 5, 70, 5)] {
        let (lines, asked) = details_of(|r| r.neighbours = neighbours(count));
        assert_eq!(requests(&asked), sent, "{count}");
        let lines = lines.unwrap();
        let listed = under(&lines, "Neighbours");
        assert_eq!(listed[0], "0a000000: 0 s ago, SNR -7.25 dB");
        assert_eq!(listed[1], "0a000001: 1 min 0 s ago, SNR -7.25 dB");
        if missing == 0 {
            assert_eq!(listed.len(), shown);
        } else {
            assert_eq!(listed.len(), shown + 1);
            assert_eq!(listed[shown], format!("({missing} more not shown)"));
        }
    }
    let (lines, _) = details_of(|r| r.neighbours = neighbours(0));
    assert_eq!(under(&lines.unwrap(), "Neighbours"), ["none heard"]);
}

#[test]
fn neighbours_that_do_not_come_are_counted() {
    let (lines, asked) = details_of(|r| {
        r.neighbours = neighbours(20);
        r.deaf_to = "more neighbours";
    });
    assert_eq!(requests(&asked), 1 + 4);
    let lines = lines.unwrap();
    let listed = under(&lines, "Neighbours");
    assert_eq!((listed.len(), listed[14]), (15, "(6 more not shown)"));
    // The commands after the requests are still newer than them.
    assert_eq!(
        under(&lines, "Clock"),
        ["2026-12-27 10:00 UTC (from the mesh)"]
    );
}

#[test]
fn firmware_without_the_neighbours_request_is_asked_in_text() {
    // Terp cuts a long answer, halfway a line.
    let (lines, asked) = details_of(|r| {
        r.neighbours = None;
        let one = "Neighbour: hash=0a0b0c0d rssi=-101 snr=-7.25 packets=1234\n";
        let mut all = format!("Neighbours: count=9\n{}", one.repeat(9));
        all.truncate(157);
        r.diagnostics.insert("neighbours".into(), all);
    });
    assert_eq!(requests(&asked), 4);
    assert!(asked.iter().any(|a| a == "neighbours"), "{asked:?}");
    let line = "0a0b0c0d: rssi=-101 snr=-7.25 packets=1234";
    assert_eq!(
        under(&lines.unwrap(), "Neighbours"),
        [
            "count=9",
            line,
            line,
            "(the rest doesn't fit in one answer)"
        ]
    );

    // Neither: nothing came from it at all.
    let (lines, _) = details_of(|r| {
        r.version = "v1.19.0".into();
        r.neighbours = None;
        r.deaf_to = "neighbors";
    });
    assert_eq!(lines.unwrap_err(), "No answer to 'neighbors'.");
}

#[test]
fn details_go_only_with_status() {
    let args = ["Tower", "--details", "--firmware", "no-such-dfu-ota.zip"];
    let args: Vec<String> = args.map(str::to_owned).into();
    assert_eq!(command::main(&args), Err(command::USAGE.to_owned()));
}

#[test]
fn status_and_firmware_do_not_go_together() {
    // A file that isn't there, so nothing is opened even if this fails.
    let args = ["Tower", "--status", "--firmware", "no-such-dfu-ota.zip"];
    let args: Vec<String> = args.map(str::to_owned).into();
    assert_eq!(command::main(&args), Err(command::USAGE.to_owned()));
}

#[test]
fn a_clock_that_is_not_set_shows_no_date() {
    for (answer, shown) in [
        (
            "Clock: 120 (not set, heard 0 of the 5 nodes it needs)",
            "not set, heard 0 of the 5 nodes it needs",
        ),
        ("Clock: 120 (not set)", "not set"),
    ] {
        let (lines, _) = details_of(|r| {
            r.diagnostics.insert("clock".into(), answer.into());
        });
        assert_eq!(under(&lines.unwrap(), "Clock"), [shown]);
    }
}
