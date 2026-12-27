//! The thread beside the screens. It does the slow work with the library, one
//! command at a time, and tells the screens what happens.

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use crate::bluetooth::{Advert, CompanionLink, Radio};
use crate::companion::{Companion, Contact, Transport};
use crate::firmware;
use crate::nearby::{self, Air, Firmware, Progress, Reading, Request, Stamp, command};

/// What the screens ask for.
pub(super) enum Command {
    /// Disconnects, and looks for companion radios.
    Scan,
    /// Connects to one of those found, and gets its contacts.
    Connect(usize),
    /// Logs in on the repeater with this key, and reads it.
    Read { key: String, password: String },
    /// The answer to [`Event::Confirm`].
    Go(bool),
    /// Stops a reading.
    Stop,
}

/// What happened.
pub(super) enum Event {
    Companions(Result<Vec<String>, String>),
    Repeaters(Result<Vec<Contact>, String>),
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
        let ask = Event::Confirm(Box::new(reading.clone()), file.to_owned());
        let _ = self.events.send(ask);
        matches!(self.commands.recv(), Ok(Command::Go(true)))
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
    while let Ok(command) = commands.recv() {
        let event = match command {
            Command::Scan => {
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
            Command::Read { key, password } => {
                let mut follow = Follow {
                    commands,
                    events,
                    newest: &mut *newest,
                };
                let request = Request {
                    repeater: &key,
                    out,
                    firmware: firmware.cloned(),
                };
                let result = match (&mut companion, hardware.air()) {
                    (None, _) => Err("Lost the connection to the companion.".into()),
                    (_, Err(e)) => Err(e),
                    (Some(companion), Ok(air)) => nearby::run(
                        companion,
                        &request,
                        &mut |_| password.clone(),
                        &mut |text| {
                            let _ = events.send(Event::Say(text.to_owned()));
                        },
                        air,
                        &Stamp::now(),
                        &mut follow,
                    ),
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
}
