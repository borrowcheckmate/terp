//! What the screens show, and what keys and clicks do. No drawing and no radio.

use std::path::PathBuf;

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};

use super::work::{Command, Event};
use crate::companion::{Contact, REPEATER};
use crate::nearby::{Progress, Reading};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Screen {
    #[default]
    Scanning,
    Companions,
    Connecting,
    Repeaters,
    Password,
    Reading,
    Confirm,
    Updating,
    Done,
    Failed,
}

/// The steps of an update, in order.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub(super) enum Step {
    #[default]
    UpdateMode,
    Sending,
    Restarting,
    Checking,
}

#[derive(Default)]
pub(super) struct App {
    pub screen: Screen,
    /// The choice that Enter takes.
    pub selected: usize,
    pub companions: Vec<String>,
    /// The companion that was chosen.
    pub companion: String,
    pub repeaters: Vec<Contact>,
    pub filter: String,
    /// The repeater that was chosen.
    pub repeater: String,
    key: String,
    pub password: String,
    /// What `terp nearby` would have printed for this repeater.
    pub log: Vec<String>,
    /// The settings file, and how long the log was when it was written.
    pub saved: Option<(PathBuf, usize)>,
    pub question: (usize, usize),
    /// The repeater as read, and the file it would get.
    pub reading: Option<(Box<Reading>, String)>,
    /// A reading was cancelled and hasn't ended yet.
    pub stopping: bool,
    /// The update was confirmed.
    pub started: bool,
    pub step: Step,
    pub sent: (usize, usize),
    /// Asking whether to really stop an update.
    pub warning: bool,
    /// Once the new firmware runs: the versions before and after, and how
    /// long the log was.
    pub updated: Option<(String, String, usize)>,
    pub error: String,
    /// The companion is gone, so going back means scanning.
    rescan: bool,
    /// Counts the redraws, for the spinner.
    pub tick: usize,
    pub quit: bool,
    /// Quit halfway through an update.
    pub stopped: bool,
}

impl App {
    fn go(&mut self, screen: Screen) {
        self.screen = screen;
        self.selected = 0;
        self.warning = false;
    }

    /// The repeaters whose name matches what was typed.
    pub fn shown(&self) -> Vec<&Contact> {
        let filter = self.filter.to_lowercase();
        self.repeaters
            .iter()
            .filter(|c| c.name.to_lowercase().contains(&filter))
            .collect()
    }

    /// The list items or buttons of the screen.
    pub fn choices(&self) -> Vec<String> {
        let fixed: &[&str] = match self.screen {
            Screen::Companions => {
                let mut all = self.companions.clone();
                all.push("Scan again".into());
                return all;
            }
            Screen::Repeaters if self.repeaters.is_empty() => &["Scan again"],
            Screen::Repeaters => {
                return self
                    .shown()
                    .iter()
                    .map(|c| format!("{}  ({})", c.name, &c.hex()[..8]))
                    .collect();
            }
            Screen::Password => &["Log in", "Back"],
            Screen::Confirm => &["Update", "Cancel"],
            Screen::Updating if self.warning => &["Keep updating", "Stop anyway"],
            Screen::Done => &["Close"],
            Screen::Failed => &["Back", "Close"],
            _ => &[],
        };
        fixed.iter().map(|c| (*c).to_owned()).collect()
    }

    /// Whether the worker has nothing to do, or only waits for an answer.
    pub fn idle(&self) -> bool {
        !matches!(
            self.screen,
            Screen::Scanning | Screen::Connecting | Screen::Reading | Screen::Updating
        )
    }

    fn scan(&mut self) -> Option<Command> {
        self.go(Screen::Scanning);
        Some(Command::Scan)
    }

    fn choose(&mut self, choice: usize) -> Option<Command> {
        if choice >= self.choices().len() {
            return None;
        }
        match self.screen {
            Screen::Companions => match self.companions.get(choice) {
                Some(name) => {
                    self.companion = name.clone();
                    self.go(Screen::Connecting);
                    Some(Command::Connect(choice))
                }
                None => self.scan(),
            },
            Screen::Repeaters => {
                let Some(contact) = self.shown().get(choice).map(|c| (*c).clone()) else {
                    return self.scan();
                };
                self.key = contact.hex();
                self.repeater = contact.name;
                self.password.clear();
                self.go(Screen::Password);
                None
            }
            Screen::Password if choice == 1 => self.back(),
            // A double click on a repeater lands on "Log in" with nothing typed.
            Screen::Password if self.password.is_empty() => None,
            Screen::Password => {
                self.log.clear();
                self.saved = None;
                self.updated = None;
                self.error.clear();
                self.question = (0, 0);
                self.stopping = false;
                self.started = false;
                self.go(Screen::Reading);
                Some(Command::Read {
                    key: self.key.clone(),
                    password: std::mem::take(&mut self.password),
                })
            }
            Screen::Confirm if choice == 0 => {
                self.started = true;
                self.step = Step::UpdateMode;
                self.sent = (0, 0);
                self.go(Screen::Updating);
                Some(Command::Go(true))
            }
            Screen::Confirm => {
                self.stopping = true;
                self.go(Screen::Reading);
                Some(Command::Go(false))
            }
            Screen::Updating => {
                if choice == 1 {
                    self.stopped = true;
                    self.quit = true;
                }
                self.go(Screen::Updating);
                None
            }
            Screen::Failed if choice == 0 => {
                if self.rescan {
                    self.scan()
                } else {
                    self.go(Screen::Repeaters);
                    None
                }
            }
            Screen::Done | Screen::Failed => {
                self.quit = true;
                None
            }
            _ => None,
        }
    }

    /// Esc.
    fn back(&mut self) -> Option<Command> {
        match self.screen {
            Screen::Scanning | Screen::Connecting | Screen::Companions | Screen::Done => {
                self.quit = true;
            }
            Screen::Repeaters if !self.filter.is_empty() => {
                self.filter.clear();
                self.selected = 0;
            }
            Screen::Repeaters => return self.scan(),
            Screen::Password => {
                self.password.clear();
                self.go(Screen::Repeaters);
            }
            Screen::Reading if !self.stopping => {
                self.stopping = true;
                return Some(Command::Stop);
            }
            Screen::Reading => {}
            Screen::Confirm => return self.choose(1),
            // Never stops an update, only asks or takes the question back.
            Screen::Updating => {
                self.warning = !self.warning;
                self.selected = 0;
            }
            Screen::Failed => return self.choose(0),
        }
        None
    }

    fn typed(&mut self) -> Option<&mut String> {
        match self.screen {
            Screen::Repeaters => {
                self.selected = 0;
                Some(&mut self.filter)
            }
            Screen::Password => Some(&mut self.password),
            _ => None,
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> Option<Command> {
        // AltGr comes as Ctrl with Alt on Windows, and types characters.
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('c') if ctrl => {
                if self.screen == Screen::Updating {
                    self.warning = true;
                    self.selected = 0;
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some(text) = self.typed() {
                    text.push(c);
                }
            }
            KeyCode::Backspace => {
                if let Some(text) = self.typed() {
                    text.pop();
                }
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(self.choices().len().saturating_sub(1));
            }
            KeyCode::Enter => return self.choose(self.selected),
            KeyCode::Esc => return self.back(),
            _ => {}
        }
        None
    }

    /// `hits` is where the last draw put the choices.
    pub fn mouse(&mut self, mouse: MouseEvent, hits: &[(Rect, usize)]) -> Option<Command> {
        match mouse.kind {
            MouseEventKind::ScrollUp => self.key(KeyCode::Up.into()),
            MouseEventKind::ScrollDown => self.key(KeyCode::Down.into()),
            MouseEventKind::Down(MouseButton::Left) => {
                let at = Position::new(mouse.column, mouse.row);
                let choice = hits.iter().find(|(area, _)| area.contains(at))?.1;
                self.selected = choice;
                self.choose(choice)
            }
            _ => None,
        }
    }

    fn fail(&mut self, error: String, rescan: bool) {
        self.error = error;
        self.rescan = rescan;
        self.go(Screen::Failed);
    }

    pub fn event(&mut self, event: Event) {
        match event {
            Event::Companions(Ok(found)) => {
                self.companions = found;
                self.go(Screen::Companions);
            }
            Event::Repeaters(Ok(mut contacts)) => {
                contacts.retain(|c| c.kind == REPEATER);
                contacts.sort_by_key(|c| c.name.to_lowercase());
                self.repeaters = contacts;
                self.filter.clear();
                self.go(Screen::Repeaters);
            }
            Event::Companions(Err(e)) | Event::Repeaters(Err(e)) => self.fail(e, true),
            Event::Say(text) => self.log.push(text),
            Event::Progress(progress) => match progress {
                Progress::Question(n, all) => {
                    self.question = (n, all);
                    if self.started {
                        self.step = Step::Checking;
                    }
                }
                Progress::Saved(path) => self.saved = Some((path, self.log.len())),
                Progress::Sent(done, all) => {
                    self.step = Step::Sending;
                    self.sent = (done, all);
                }
                Progress::Restarting => self.step = Step::Restarting,
                Progress::Updated(before, after) => {
                    self.updated = Some((before, after, self.log.len()));
                }
            },
            Event::Confirm(reading, file) => {
                if self.screen == Screen::Reading && !self.stopping {
                    self.reading = Some((reading, file));
                    self.go(Screen::Confirm);
                }
            }
            Event::Finished(result) => match result {
                _ if self.screen == Screen::Reading && self.stopping => self.go(Screen::Repeaters),
                Ok(()) if self.updated.is_some() => self.go(Screen::Done),
                Ok(()) => self.go(Screen::Repeaters),
                // It is updated; only some settings differ.
                Err(e) if self.updated.is_some() => {
                    self.error = e;
                    self.go(Screen::Done);
                }
                Err(e) => {
                    let lost = e.starts_with("Lost the connection");
                    self.fail(e, lost);
                }
            },
        }
    }
}
