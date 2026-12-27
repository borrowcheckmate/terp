//! What a screen hears and decides during a run, beyond the text.

use std::path::PathBuf;

use super::Reading;

/// A firmware to install: its file name, firmware and init packet.
pub type Firmware = (String, Vec<u8>, Vec<u8>);

/// How far a run is.
#[derive(Debug, PartialEq)]
pub enum Progress {
    /// Question `.0` of `.1` goes to the repeater.
    Question(usize, usize),
    /// The settings are saved in this file.
    Saved(PathBuf),
    /// Bytes of the firmware sent over Bluetooth, and all of them.
    Sent(usize, usize),
    /// Installed; waiting for the repeater to restart.
    Restarting,
    /// The firmware is installed, but the repeater couldn't be read to check
    /// it, for this reason.
    Unchecked(String),
    /// The new firmware runs, with the same key: the version before and
    /// after. The settings are compared next.
    Updated(String, String),
}

/// Follows a run. `terp nearby` needs none of this, and passes `()`.
pub trait Screen {
    /// `false` stops the reading before its next question.
    fn progress(&mut self, _progress: Progress) -> bool {
        true
    }

    /// The firmware for a repeater that answers `board`, when the request has none.
    fn firmware(
        &mut self,
        _board: &str,
        _say: &mut dyn FnMut(&str),
    ) -> Result<Option<Firmware>, String> {
        Ok(None)
    }

    /// Asked before `ota start`, once the repeater is read and the file passed
    /// the checks. `false` sends nothing.
    fn confirm(&mut self, _reading: &Reading, _file: &str) -> bool {
        true
    }
}

impl Screen for () {}
