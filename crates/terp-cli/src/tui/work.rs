//! The thread beside the screens. It does the slow work with the library, one
//! command at a time, and tells the screens what happens.

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use crate::bluetooth::{Advert, CompanionLink, Radio};
use crate::companion::{Companion, Contact, Transport};
use crate::firmware;
use crate::nearby::{self, Air, Firmware, Login, Progress, Reading, Request, Stamp, command};

/// What the screens ask for.
pub(super) enum Command {
    /// Disconnects, and looks for companion radios.
    Scan,
    /// Connects to one of those found, and gets its contacts.
    Connect(usize),
    /// Logs in on the repeater with this key.
    Login { key: String, password: String },
    /// Asks its statistics.
    Status,
    /// Asks what helps to find a fault.
    Details,
    /// Reads it, and updates it once confirmed.
    Update,
    /// Compares it again with what was read before the last update.
    Check,
    /// The answer to [`Event::Confirm`].
    Go(bool),
    /// Stops what takes questions.
    Stop,
}

/// What happened.
pub(super) enum Event {
    Companions(Result<Vec<String>, String>),
    Repeaters(Result<Vec<Contact>, String>),
    LoggedIn(Result<(), String>),
    /// The lines of [`nearby::status`].
    Status(Result<Vec<String>, String>),
    /// The lines of [`nearby::details`].
    Details(Result<Vec<String>, String>),
    /// A line that `terp nearby` would print.
    Say(String),
    Progress(Progress),
    /// Waits for [`Command::Go`] before it updates to the file.
    Confirm(Box<Reading>, String),
    Finished(Result<(), String>),
}

/// The radios, so tests can use simulated ones.
pub(super) trait Hardware {
    type Link: Transport;
    /// The names of the companion radios nearby.
    fn scan(&mut self) -> Result<Vec<String>, String>;
    /// Connects to one of the last scan.
    fn connect(&mut self, found: usize) -> Result<Self::Link, String>;
    /// The Bluetooth that sends the update.
    fn air(&mut self) -> Result<&mut dyn Air, String>;
}

impl Event {
    /// What `terp nearby` would have printed for it.
    pub fn line(&self) -> Option<&String> {
        match self {
            Self::Say(line)
            | Self::Companions(Err(line))
            | Self::Repeaters(Err(line))
            | Self::LoggedIn(Err(line))
            | Self::Status(Err(line))
            | Self::Details(Err(line))
            | Self::Finished(Err(line)) => Some(line),
            _ => None,
        }
    }
}

/// Gets the firmware for a board, when none was given.
pub(super) type Newest<'a> = dyn FnMut(&str, &mut dyn FnMut(&str)) -> Result<Firmware, String> + 'a;

/// The newest published firmware, or the one kept on this computer.
pub(super) fn newest(board: &str, say: &mut dyn FnMut(&str)) -> Result<Firmware, String> {
    say("Getting the newest firmware for this board.");
    let path = firmware::update_for(board, &firmware::folder()?, &firmware::curl, say)?;
    say(&format!("Firmware: {}", path.display()));
    command::load(&path.to_string_lossy())
}

/// This computer's Bluetooth.
#[derive(Default)]
pub(super) struct Bluetooth {
    radio: Option<Radio>,
    found: Vec<Advert>,
}

const NO_RADIO: &str = "Bluetooth isn't available.";

impl Hardware for Bluetooth {
    type Link = CompanionLink;

    fn scan(&mut self) -> Result<Vec<String>, String> {
        if self.radio.is_none() {
            self.radio = Some(Radio::new()?);
        }
        self.found = self.radio.as_ref().ok_or(NO_RADIO)?.companions()?;
        Ok(self
            .found
            .iter()
            .map(|a| match a.name.as_str() {
                "" => "(no name)".to_owned(),
                name => name.to_owned(),
            })
            .collect())
    }

    fn connect(&mut self, found: usize) -> Result<CompanionLink, String> {
        let advert = self.found.get(found).ok_or("Scan again.")?;
        self.radio.as_ref().ok_or(NO_RADIO)?.link(advert)
    }

    fn air(&mut self) -> Result<&mut dyn Air, String> {
        Ok(self.radio.as_mut().ok_or(NO_RADIO)?)
    }
}

/// Passes on what a run says, and gets its answers from the screens.
struct Follow<'a, 'b> {
    commands: &'a Receiver<Command>,
    events: &'a Sender<Event>,
    newest: &'a mut Newest<'b>,
    /// The repeater as confirmed, and the commit it was to get.
    confirmed: Option<(Reading, Option<String>)>,
}

impl nearby::Screen for Follow<'_, '_> {
    fn progress(&mut self, progress: Progress) -> bool {
        let _ = self.events.send(Event::Progress(progress));
        !matches!(
            self.commands.try_recv(),
            Ok(Command::Stop) | Err(TryRecvError::Disconnected)
        )
    }

    fn firmware(
        &mut self,
        board: &str,
        say: &mut dyn FnMut(&str),
    ) -> Result<Option<Firmware>, String> {
        (self.newest)(board, say).map(Some)
    }

    fn confirm(&mut self, reading: &Reading, file: &str) -> bool {
        self.confirmed = Some((reading.clone(), nearby::commit_of(file).map(str::to_owned)));
        let ask = Event::Confirm(Box::new(reading.clone()), file.to_owned());
        let _ = self.events.send(ask);
        matches!(self.commands.recv(), Ok(Command::Go(true)))
    }
}

const LOST: &str = "Lost the connection to the companion.";

/// [`nearby::status`] or [`nearby::details`].
type Ask<T> = fn(
    &mut Companion<T>,
    &mut Login,
    &mut dyn FnMut(&str),
    &mut dyn nearby::Screen,
) -> Result<Vec<String>, String>;

/// Ends the login, if there is one.
fn leave<T: Transport>(companion: &mut Option<Companion<T>>, login: &mut Option<Login>) {
    if let (Some(companion), Some(login)) = (companion, login.take()) {
        nearby::logout(companion, &login);
    }
}

/// Runs until the screens are gone. The settings are saved in `out`.
pub(super) fn work<H: Hardware>(
    hardware: &mut H,
    newest: &mut Newest,
    firmware: Option<&Firmware>,
    out: &Path,
    commands: &Receiver<Command>,
    events: &Sender<Event>,
) {
    let mut companion: Option<Companion<H::Link>> = None;
    // The key and password of the chosen repeater, and its login while it lasts.
    let mut chosen: Option<(String, String)> = None;
    let mut login: Option<Login> = None;
    // What the last update is checked against.
    let mut updated: Option<(Reading, Option<String>)> = None;
    let mut say = |text: &str| {
        let _ = events.send(Event::Say(text.to_owned()));
    };
    while let Ok(command) = commands.recv() {
        let mut follow = Follow {
            commands,
            events,
            newest: &mut *newest,
            confirmed: None,
        };
        let event = match command {
            Command::Scan => {
                leave(&mut companion, &mut login);
                companion = None;
                Event::Companions(hardware.scan())
            }
            Command::Connect(found) => Event::Repeaters(
                hardware
                    .connect(found)
                    .and_then(Companion::start)
                    .and_then(|mut link| {
                        let contacts = link.contacts()?;
                        companion = Some(link);
                        Ok(contacts)
                    })
                    .map_err(|e| format!("Can't reach the companion: {e}")),
            ),
            Command::Login { key, password } => {
                leave(&mut companion, &mut login);
                let result = match &mut companion {
                    Some(companion) => {
                        nearby::login(companion, &key, &mut |_| password.clone(), &mut say)
                    }
                    None => Err(LOST.into()),
                };
                chosen = Some((key, password));
                Event::LoggedIn(result.map(|on| login = Some(on)))
            }
            command @ (Command::Status | Command::Details) => {
                let details = matches!(command, Command::Details);
                let ask: Ask<H::Link> = if details {
                    nearby::details
                } else {
                    nearby::status
                };
                let result = match (&mut companion, &chosen) {
                    (Some(companion), Some((key, password))) => {
                        // Logs in again after an update or a question that failed.
                        let on = match login.take() {
                            Some(on) => Ok(on),
                            None => {
                                nearby::login(companion, key, &mut |_| password.clone(), &mut say)
                            }
                        };
                        on.and_then(|mut on| {
                            let lines = ask(companion, &mut on, &mut say, &mut follow);
                            match lines {
                                Ok(_) => login = Some(on),
                                Err(_) => nearby::logout(companion, &on),
                            }
                            lines
                        })
                    }
                    _ => Err(LOST.into()),
                };
                if details {
                    Event::Details(result)
                } else {
                    Event::Status(result)
                }
            }
            Command::Update => {
                // The update logs in and out itself.
                leave(&mut companion, &mut login);
                let result = match (&mut companion, &chosen, hardware.air()) {
                    (Some(companion), Some((key, password)), Ok(air)) => {
                        let request = Request {
                            repeater: key,
                            out,
                            firmware: firmware.cloned(),
                        };
                        nearby::run(
                            companion,
                            &request,
                            &mut |_| password.clone(),
                            &mut say,
                            air,
                            &Stamp::now(),
                            &mut follow,
                        )
                    }
                    (_, _, Err(e)) => Err(e),
                    _ => Err(LOST.into()),
                };
                updated = follow.confirmed.take().or(updated);
                Event::Finished(result)
            }
            Command::Check => {
                say("Checking the repeater again.");
                let result = match (&mut companion, &chosen, &updated, hardware.air()) {
                    (Some(companion), Some((_, password)), Some((before, commit)), Ok(air)) => {
                        nearby::check(
                            companion,
                            before,
                            commit.as_deref(),
                            &mut |_| password.clone(),
                            &mut say,
                            air,
                            &mut follow,
                        )
                    }
                    (_, _, _, Err(e)) => Err(e),
                    _ => Err(LOST.into()),
                };
                Event::Finished(result)
            }
            // Too late: what they answer has ended.
            Command::Go(_) | Command::Stop => continue,
        };
        if events.send(event).is_err() {
            break;
        }
    }
    leave(&mut companion, &mut login);
}
