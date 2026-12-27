//! The screens with keys and clicks, on the simulated companion, repeater and
//! Bluetooth of `nearby`, drawn to a test terminal.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;

use super::app::{App, Screen};
use super::draw;
use super::work::{Command, Event, Hardware, work};
use crate::nearby::Air;
use crate::nearby::tests::sim::{Bluetooth, KEY_A, KEY_B, Mesh, Repeater, Sim, repeater};

const FILE: &str = "terp-rak4631-f271fdf1-dfu-ota.zip";
const OLD: &str = "Terp 0.3.2+1b6d5c0c";
const NEW: &str = "Terp 0.3.3+f271fdf1";
const SMALL: [(u16, u16); 4] = [(40, 12), (20, 6), (10, 3), (1, 1)];

struct Fake {
    companions: Vec<String>,
    mesh: Mesh,
    air: Bluetooth,
}

impl Hardware for Fake {
    type Link = Sim;

    fn scan(&mut self) -> Result<Vec<String>, String> {
        Ok(self.companions.clone())
    }

    fn connect(&mut self, _: usize) -> Result<Sim, String> {
        Ok(Sim::new(self.mesh.clone()))
    }

    fn air(&mut self) -> Result<&mut dyn Air, String> {
        Ok(&mut self.air)
    }
}

/// What a test sets up: the companions, the first repeater, Bluetooth, and
/// the file given with `--firmware`.
struct World {
    companions: &'static [&'static str],
    change: fn(&mut Repeater, &mut Bluetooth),
    given: Option<&'static str>,
    newest: &'static str,
}

impl Default for World {
    fn default() -> Self {
        World {
            companions: &["Pocket"],
            change: |_, _| {},
            given: None,
            newest: FILE,
        }
    }
}

/// The screens and their worker. The worker returns the commands the first
/// repeater got, and what Bluetooth was asked.
struct Tui {
    app: App,
    commands: Sender<Command>,
    events: Receiver<Event>,
    worker: JoinHandle<(Vec<String>, Vec<String>)>,
    out: PathBuf,
}

impl Tui {
    fn new(world: World) -> Self {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let out = std::env::temp_dir().join(format!("terp-tui-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let (commands, asked) = channel();
        let (tell, events) = channel();
        let folder = out.clone();
        let worker = std::thread::spawn(move || {
            let mut first = repeater("Tower", KEY_A);
            first.ota = Some("OTA: rebooting into the bootloader".into());
            let mut air = Bluetooth {
                version: NEW.into(),
                ..Default::default()
            };
            (world.change)(&mut first, &mut air);
            let mesh = Mesh::new(vec![first, repeater("Bridge", KEY_B)].into());
            air.mesh = Some(mesh.clone());
            let mut fake = Fake {
                companions: world.companions.iter().map(|c| (*c).to_owned()).collect(),
                mesh: mesh.clone(),
                air,
            };
            let package = |name: &str| (name.to_owned(), vec![0; 1000], vec![0; 14]);
            let given = world.given.map(package);
            work(
                &mut fake,
                &mut |board, _| {
                    assert_eq!(board, "RAK4631");
                    Ok(package(world.newest))
                },
                given.as_ref(),
                &folder,
                &asked,
                &tell,
            );
            let commands = mesh.borrow()[0].commands.clone();
            (commands, fake.air.calls)
        });
        commands.send(Command::Scan).unwrap();
        Tui {
            app: App::default(),
            commands,
            events,
            worker,
            out,
        }
    }

    fn draw(&self, width: u16, height: u16) -> (Vec<String>, Vec<(Rect, usize)>) {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut hits = Vec::new();
        terminal
            .draw(|frame| hits = draw::draw(frame, &self.app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let lines = (0..height)
            .map(|y| {
                let line: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
                line.trim_end().to_owned()
            })
            .collect();
        (lines, hits)
    }

    /// The screen at 80x24. Also draws it on small ones, which mustn't panic.
    fn screen(&self) -> String {
        for (width, height) in SMALL {
            self.draw(width, height);
        }
        self.draw(80, 24).0.join("\n")
    }

    /// Takes events until the screen shows `text`.
    fn until(&mut self, text: &str) -> String {
        loop {
            let screen = self.screen();
            if screen.contains(text) {
                return screen;
            }
            let event = self
                .events
                .recv_timeout(Duration::from_secs(20))
                .unwrap_or_else(|_| panic!("no '{text}' on:\n{screen}"));
            self.app.event(event);
        }
    }

    fn send(&mut self, command: Option<Command>) {
        if let Some(command) = command {
            self.commands.send(command).unwrap();
        }
    }

    fn press(&mut self, code: KeyCode) {
        let command = self.app.key(code.into());
        self.send(command);
    }

    fn ctrl_c(&mut self) {
        let key = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let command = self.app.key(key);
        self.send(command);
    }

    fn typing(&mut self, text: &str) {
        text.chars().for_each(|c| self.press(KeyCode::Char(c)));
    }

    /// Clicks on the line that shows `text`.
    fn click(&mut self, text: &str) {
        let (lines, hits) = self.draw(80, 24);
        let row = lines
            .iter()
            .rposition(|l| l.contains(text))
            .unwrap_or_else(|| panic!("no '{text}' to click on:\n{}", lines.join("\n")));
        let mouse = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 3,
            row: row as u16,
            modifiers: KeyModifiers::NONE,
        };
        let command = self.app.mouse(mouse, &hits);
        self.send(command);
    }

    /// Up to the password screen of Tower.
    fn open_password(&mut self) {
        self.until("Scan again");
        self.press(KeyCode::Enter);
        self.until("Filter:");
        self.typing("tow");
        self.press(KeyCode::Enter);
        self.until("Admin password");
    }

    fn log_in(&mut self, password: &str) {
        self.open_password();
        self.typing(password);
        self.press(KeyCode::Enter);
    }

    fn files(&self) -> Vec<String> {
        std::fs::read_dir(&self.out)
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect()
    }

    /// Ends the worker: what the repeater got, and what Bluetooth did.
    fn end(self) -> (Vec<String>, Vec<String>) {
        drop(self.commands);
        let result = self.worker.join().unwrap();
        let _ = std::fs::remove_dir_all(&self.out);
        result
    }
}

fn sent_ota(commands: &[String]) -> usize {
    commands.iter().filter(|c| *c == "ota start").count()
}

#[test]
fn updates_a_repeater_with_the_keyboard() {
    let mut tui = Tui::new(World::default());
    assert!(tui.screen().contains("Scanning for companion radios"));
    tui.until("> Pocket");
    tui.press(KeyCode::Enter);
    let list = tui.until("Filter:");
    assert!(list.contains("> Bridge  (b2b2b2b2)") && list.contains("Tower  (a1a1a1a1)"));
    tui.typing("tow");
    assert!(!tui.screen().contains("Bridge"));
    tui.press(KeyCode::Enter);
    tui.typing("secret");
    let password = tui.screen();
    assert!(password.contains("******") && !password.contains("secret"));
    tui.press(KeyCode::Enter);
    assert!(tui.screen().contains("Logging in"));
    tui.until("Question 1 of");
    let confirm = tui.until("Update Tower?");
    for line in [
        "Board:    RAK4631",
        &format!("Version:  {OLD}"),
        "New:      f271fdf1",
        "Battery:  4012 mV",
        "Settings saved in",
        "> Update",
        "  Cancel",
    ] {
        assert!(confirm.contains(line), "{line}:\n{confirm}");
    }
    let small = tui.draw(40, 8).0.join("\n");
    assert!(small.contains("> Update"), "stays in view:\n{small}");
    tui.press(KeyCode::Enter);
    assert!(tui.screen().contains("[>] Update mode"));
    tui.until("[>] Sending the firmware");
    assert!(tui.screen().contains("50%"));
    tui.until("[>] Restarting");
    tui.until("[>] Checking");
    let done = tui.until("Close");
    assert!(done.contains("Tower is updated"), "{done}");
    assert!(done.contains(&format!("{OLD} -> {NEW}")), "{done}");
    assert!(done.contains("Same public key and settings as before."));
    assert!(tui.files().iter().all(|f| !f.contains("secret")));
    assert_eq!(tui.files().len(), 1);
    assert!(tui.app.log.iter().all(|l| !l.contains("secret")));
    tui.press(KeyCode::Enter);
    assert!(tui.app.quit && !tui.app.stopped);
    let (commands, air) = tui.end();
    assert_eq!(sent_ota(&commands), 1);
    assert_eq!(air, ["ready", "install 1000 None"]);
}

#[test]
fn updates_a_repeater_with_the_mouse_and_a_given_file() {
    let mut tui = Tui::new(World {
        given: Some(FILE),
        newest: "not asked",
        ..Default::default()
    });
    tui.until("Scan again");
    tui.click("Pocket");
    tui.until("Filter:");
    tui.click("Tower");
    // Nothing typed: the second click of a double click.
    tui.click("Log in");
    assert_eq!(tui.app.screen, Screen::Password);
    tui.typing("secret");
    tui.click("Log in");
    tui.until("Update Tower?");
    tui.click("Update");
    tui.until("Close");
    assert_eq!(tui.app.screen, Screen::Done);
    tui.click("Close");
    assert!(tui.app.quit);
    assert_eq!(tui.end().1, ["ready", "install 1000 None"]);
}

#[test]
fn no_companion_offers_another_scan() {
    let mut tui = Tui::new(World {
        companions: &[],
        ..Default::default()
    });
    let none = tui.until("No companion radio found.");
    assert!(none.contains("disconnect the MeshCore app") && none.contains("> Scan again"));
    tui.press(KeyCode::Enter);
    assert!(tui.screen().contains("Scanning"));
    tui.until("Scan again");
    tui.press(KeyCode::Esc);
    assert!(tui.app.quit);
    tui.end();
}

#[test]
fn a_wrong_password_goes_back_to_the_repeaters() {
    let mut tui = Tui::new(World::default());
    tui.log_in("guess");
    let failed = tui.until("That didn't work");
    assert!(failed.contains("a wrong password gets none"), "{failed}");
    assert!(!failed.contains("guess"));
    tui.press(KeyCode::Enter);
    assert!(tui.screen().contains("Choose the repeater"));
    assert!(tui.files().is_empty());
    let (commands, air) = tui.end();
    assert!(commands.is_empty() && air.is_empty());
}

#[test]
fn a_wrong_board_or_low_battery_is_refused_before_ota_start() {
    let worlds = [
        (
            World {
                newest: "terp-solar-p1-f271fdf1-dfu-ota.zip",
                ..Default::default()
            },
            "The file is for solar-p1",
        ),
        (
            World {
                change: |r, _| r.battery_mv = 3500,
                ..Default::default()
            },
            "The battery is almost empty",
        ),
    ];
    for (world, words) in worlds {
        let mut tui = Tui::new(world);
        tui.log_in("secret");
        let failed = tui.until("Close");
        assert!(failed.contains(words), "{failed}");
        assert!(!failed.contains("Update Tower?"));
        let (commands, air) = tui.end();
        assert_eq!(sent_ota(&commands), 0, "{words}");
        assert!(air.is_empty(), "{words}");
    }
}

#[test]
fn cancelling_sends_no_ota_start() {
    for cancel in [&[KeyCode::Down, KeyCode::Enter][..], &[KeyCode::Esc]] {
        let mut tui = Tui::new(World::default());
        tui.log_in("secret");
        tui.until("Update Tower?");
        cancel.iter().for_each(|&key| tui.press(key));
        tui.until("Filter:");
        let (commands, air) = tui.end();
        assert_eq!(sent_ota(&commands), 0);
        assert!(air.is_empty());
    }
}

#[test]
fn escape_stops_the_reading() {
    let mut tui = Tui::new(World::default());
    tui.log_in("secret");
    tui.press(KeyCode::Esc);
    assert!(tui.screen().contains("Stopping"));
    tui.until("Filter:");
    assert!(tui.files().len() <= 1);
    let (commands, air) = tui.end();
    assert_eq!(sent_ota(&commands), 0);
    assert!(air.is_empty());
}

#[test]
fn a_failed_transfer_says_what_to_do() {
    let mut tui = Tui::new(World {
        change: |_, air| air.fails = true,
        ..Default::default()
    });
    tui.log_in("secret");
    tui.until("Update Tower?");
    tui.press(KeyCode::Enter);
    let failed = tui.until("> Back");
    for words in [
        "The update failed",
        "The transfer failed 5 times.",
        "install it over USB",
        "Settings saved in",
    ] {
        assert!(failed.contains(words), "{words}:\n{failed}");
    }
    tui.end();
}

const DUTCH: fn(&mut Repeater, &mut Bluetooth) = |r, _| {
    r.version = "v1.19.0.1-dutchmeshcore.nl-0ecf6d4".into();
    r.ota = Some("OK - mac: AA:BB:CC:DD:EE:01".into());
};

/// Confirms the update, and returns the last screen.
fn updated(tui: &mut Tui) -> String {
    tui.log_in("secret");
    tui.until("Update Tower?");
    tui.press(KeyCode::Enter);
    tui.until("> Close")
}

#[test]
fn after_another_firmware_the_library_says_what_was_compared() {
    let mut tui = Tui::new(World {
        change: DUTCH,
        ..Default::default()
    });
    let done = updated(&mut tui);
    assert!(done.contains("Tower is updated"), "{done}");
    assert!(
        done.contains("Same public key, and the same settings where both firmwares have them."),
        "{done}"
    );
    assert!(!done.contains("check these settings"));
    tui.end();
}

#[test]
fn differing_settings_are_to_check_and_not_a_failed_update() {
    let mut tui = Tui::new(World {
        change: |_, air| air.changes = vec![("tx", "14")],
        ..Default::default()
    });
    let done = updated(&mut tui);
    for words in [
        "Tower is updated, but check these settings",
        &format!("{OLD} -> {NEW}"),
        "1 settings differ after the update.",
        "tx: 22 -> 14",
        "Settings saved in",
    ] {
        assert!(done.contains(words), "{words}:\n{done}");
    }
    assert!(!done.contains("failed") && !done.contains("Same public key"));
    tui.press(KeyCode::Enter);
    assert!(tui.app.quit);
    tui.end();
}

#[test]
fn an_update_is_only_stopped_when_asked_twice() {
    let mut tui = Tui::new(World::default());
    tui.log_in("secret");
    tui.until("Update Tower?");
    tui.press(KeyCode::Enter);
    // No events taken, so it stays on the update screen.
    tui.press(KeyCode::Esc);
    let asked = tui.screen();
    assert!(asked.contains("Stop now?") && asked.contains("> Keep updating"));
    tui.press(KeyCode::Esc);
    assert!(!tui.screen().contains("Stop now?"));
    tui.ctrl_c();
    tui.ctrl_c();
    assert!(tui.screen().contains("> Keep updating"));
    tui.press(KeyCode::Enter);
    assert!(!tui.app.quit && !tui.screen().contains("Stop now?"));
    tui.ctrl_c();
    tui.press(KeyCode::Down);
    tui.press(KeyCode::Enter);
    assert!(tui.app.quit && tui.app.stopped);
    tui.end();
}
