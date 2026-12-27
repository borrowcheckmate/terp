//! The screens and their worker on the simulation, and what a test does
//! with them.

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

use super::{FILE, NEW, SMALL};
use crate::nearby::Air;
use crate::nearby::tests::sim::{Bluetooth, KEY_A, KEY_B, Mesh, Repeater, Sim, repeater};
use crate::tui::app::App;
use crate::tui::draw;
use crate::tui::work::{Command, Event, Hardware, work};

pub(super) struct Fake {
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
        let mut sim = Sim::new(self.mesh.clone());
        sim.line = self.air.line.clone();
        Ok(sim)
    }

    fn air(&mut self) -> Result<&mut dyn Air, String> {
        Ok(&mut self.air)
    }
}

/// What a test sets up: the companions, the first repeater, Bluetooth, and
/// the file given with `--firmware`.
pub(super) struct World {
    pub(super) companions: &'static [&'static str],
    pub(super) change: fn(&mut Repeater, &mut Bluetooth),
    pub(super) given: Option<&'static str>,
    pub(super) newest: &'static str,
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

/// The screens and their worker. The worker returns what the first repeater
/// got over the mesh, and what Bluetooth was asked.
pub(super) struct Tui {
    pub(super) app: App,
    pub(super) commands: Sender<Command>,
    pub(super) events: Receiver<Event>,
    pub(super) worker: JoinHandle<(Vec<String>, Vec<String>)>,
    pub(super) out: PathBuf,
}

impl Tui {
    pub(super) fn new(world: World) -> Self {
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
            let asked = mesh.borrow()[0].asked.clone();
            (asked, fake.air.calls)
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

    pub(super) fn draw(&self, width: u16, height: u16) -> (Vec<String>, Vec<(Rect, usize)>) {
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
    pub(super) fn screen(&self) -> String {
        for (width, height) in SMALL {
            self.draw(width, height);
        }
        self.draw(80, 24).0.join("\n")
    }

    /// Takes events until the screen shows `text`.
    pub(super) fn until(&mut self, text: &str) -> String {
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

    pub(super) fn send(&mut self, command: Option<Command>) {
        if let Some(command) = command {
            self.commands.send(command).unwrap();
        }
    }

    pub(super) fn press(&mut self, code: KeyCode) {
        let command = self.app.key(code.into());
        self.send(command);
    }

    pub(super) fn ctrl_c(&mut self) {
        let key = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let command = self.app.key(key);
        self.send(command);
    }

    pub(super) fn typing(&mut self, text: &str) {
        text.chars().for_each(|c| self.press(KeyCode::Char(c)));
    }

    /// Clicks on the line that shows `text`.
    pub(super) fn click(&mut self, text: &str) {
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

    /// Turns the mouse wheel.
    pub(super) fn scroll(&mut self, kind: MouseEventKind) {
        let mouse = MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        let command = self.app.mouse(mouse, &[]);
        self.send(command);
    }

    /// Up to the password screen of Tower.
    pub(super) fn open_password(&mut self) {
        self.until("Scan again");
        self.press(KeyCode::Enter);
        self.until("Filter:");
        self.typing("tow");
        self.press(KeyCode::Enter);
        self.until("Admin password");
    }

    pub(super) fn log_in(&mut self, password: &str) {
        self.open_password();
        self.typing(password);
        self.press(KeyCode::Enter);
    }

    pub(super) fn files(&self) -> Vec<String> {
        std::fs::read_dir(&self.out)
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect()
    }

    /// Logs in and chooses "Update" from the menu.
    pub(super) fn choose_update(&mut self) {
        self.log_in("secret");
        self.until("> Status");
        self.press(KeyCode::Down);
        self.press(KeyCode::Enter);
    }

    /// Ends the worker: what the repeater got, and what Bluetooth did.
    pub(super) fn end(self) -> (Vec<String>, Vec<String>) {
        drop(self.commands);
        let result = self.worker.join().unwrap();
        let _ = std::fs::remove_dir_all(&self.out);
        result
    }
}
