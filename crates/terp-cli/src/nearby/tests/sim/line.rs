//! The companion's connection, which can get lost during the transfer.

/// Shared by the companions of a test and its Bluetooth.
#[derive(Default)]
pub(crate) struct Line {
    /// Nothing gets through until it is connected again.
    pub(crate) lost: bool,
    /// The connection is lost during the transfer.
    pub(crate) breaks: bool,
    /// How many times connecting again fails.
    pub(crate) away: usize,
    /// How many times connecting again was tried.
    pub(crate) connects: usize,
    /// How many times an app started on the companion.
    pub(crate) starts: usize,
}

impl Line {
    pub(super) fn connect(&mut self) -> Result<(), String> {
        self.connects += 1;
        if self.away > 0 {
            self.away -= 1;
            return Err("Bluetooth: Not found.".into());
        }
        self.lost = false;
        Ok(())
    }
}
