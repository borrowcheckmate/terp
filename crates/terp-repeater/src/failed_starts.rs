//! For boards with room for one firmware: new firmware that keeps failing goes
//! to the bootloader's update mode, so that other firmware can be sent. A build
//! that has worked once never does, or a packet that crashes it could take the
//! repeater off the air for good.
//!
//! The count of starts is in a register that a soft reset keeps. Power-on,
//! brown-out, a watchdog reset and the reset pin clear it.
use embedded_storage::nor_flash::{NorFlash, ReadNorFlash};

/// RESETREAS after a watchdog reset alone. With other bits it was no hang: they
/// are old, or the board waited for another firmware's watchdog.
const WATCHDOG_ONLY: u32 = 1 << 1;
/// This many failed starts in a row are too many.
const FAILED_STARTS: u8 = 3;
/// After this many, flash is no longer read, as reading it may be what fails.
const UNREAD_STARTS: u8 = 5;
/// Marks the count as ours: the official firmware uses the register too.
const TAG: u8 = 0xb0;
/// In the register after [`Start::Reset`], so that it is done only once, also
/// with a bootloader that clears RESETREAS.
const RESET: u8 = 0xc5;
const MARK_LEN: usize = 64;

/// What to do with a start.
#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    Run,
    /// Do a soft reset first.
    Reset,
    /// Go to the bootloader's update mode.
    Update,
}

/// Counts this start and says what to do with it. `register` is what the last
/// start left, and `set_register` writes it. `reason` is RESETREAS since then.
/// `proven` says whether this build has worked before.
pub fn at_start(
    register: u8,
    reason: u32,
    mut set_register: impl FnMut(u8),
    proven: impl FnOnce() -> bool,
) -> Start {
    // Without a reason this is power-on, or other firmware that jumped to the
    // bootloader, as Dutch MeshCore does. That leaves its peripherals running,
    // which can hang this one.
    if reason == 0 && register != RESET && register & 0xf0 != TAG {
        set_register(RESET);
        return Start::Reset;
    }
    // The starts before this one that did not get to work.
    let failed = if register & 0xf0 == TAG {
        register & 0x0f
    } else {
        0
    };
    // Counted before flash is read.
    set_register(TAG | (failed + 1).min(0x0f));
    if failed < FAILED_STARTS && reason != WATCHDOG_ONLY {
        return Start::Run;
    }
    let start = if failed < UNREAD_STARTS && proven() {
        Start::Run
    } else {
        Start::Update
    };
    // A proven build must not reach the unread limit, and whatever is sent in
    // update mode starts clean.
    set_register(0);
    start
}

/// The version padded with zeros. The padding is compared too, so that a
/// version doesn't match a longer one.
fn mark(version: &str) -> [u8; MARK_LEN] {
    let mut mark = [0; MARK_LEN];
    let len = version.len().min(MARK_LEN);
    mark[..len].copy_from_slice(&version.as_bytes()[..len]);
    mark
}

/// Whether the page at `at` says that `version` has worked.
pub fn is_proven(flash: &mut impl ReadNorFlash, at: u32, version: &str) -> bool {
    let mut found = [0; MARK_LEN];
    flash.read(at, &mut found).is_ok() && found == mark(version)
}

/// Saves in the page at `at` that `version` has worked. Writes only when the
/// page says something else, so that flash isn't worn.
pub fn prove<F: NorFlash>(flash: &mut F, at: u32, version: &str) -> Result<(), F::Error> {
    if is_proven(flash, at, version) {
        return Ok(());
    }
    flash.erase(at, at + F::ERASE_SIZE as u32)?;
    flash.write(at, &mark(version))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    extern crate std;

    /// Power-on, or a jump from other firmware that cleared RESETREAS.
    const NO_REASON: u32 = 0;
    const PIN: u32 = 1 << 0;
    const SOFT: u32 = 1 << 2;

    /// Starts a board whose register is `register`. With `None` as `proven`,
    /// flash must not be read.
    fn start(register: &Cell<u8>, reason: u32, proven: Option<bool>) -> Start {
        at_start(
            register.get(),
            reason,
            |value| register.set(value),
            || proven.expect("flash was read"),
        )
    }

    fn crash(register: &Cell<u8>, times: usize) {
        for _ in 0..times {
            assert_eq!(start(register, SOFT, None), Start::Run);
        }
    }

    #[test]
    fn a_start_without_a_reset_does_one_first() {
        // Power-on, and what the official firmware can leave.
        for left in [0, 0x42, 0x4c, 0x55, 0xff] {
            let register = Cell::new(left);
            assert_eq!(start(&register, NO_REASON, None), Start::Reset);
            assert_eq!(start(&register, SOFT, None), Start::Run);
            // It doesn't count as a failed start.
            crash(&register, 2);
            assert_eq!(start(&register, SOFT, Some(false)), Start::Update);
        }
    }

    #[test]
    fn a_bootloader_that_clears_the_reason_gives_one_reset_and_still_counts() {
        let register = Cell::new(0);
        assert_eq!(start(&register, NO_REASON, None), Start::Reset);
        for _ in 0..3 {
            assert_eq!(start(&register, NO_REASON, None), Start::Run);
        }
        assert_eq!(start(&register, NO_REASON, Some(false)), Start::Update);
    }

    #[test]
    fn new_firmware_that_crashes_three_times_goes_to_update_mode() {
        let register = Cell::new(0);
        assert_eq!(start(&register, PIN, None), Start::Run);
        crash(&register, 2);
        assert_eq!(start(&register, SOFT, Some(false)), Start::Update);
        // What is sent there starts clean.
        assert_eq!(register.get(), 0);
    }

    #[test]
    fn one_watchdog_reset_is_enough() {
        let register = Cell::new(0);
        assert_eq!(start(&register, WATCHDOG_ONLY, Some(false)), Start::Update);
        assert_eq!(register.get(), 0);
    }

    #[test]
    fn old_reset_bits_are_not_a_watchdog_reset() {
        for reason in [WATCHDOG_ONLY | SOFT, WATCHDOG_ONLY | PIN, PIN] {
            assert_eq!(start(&Cell::new(0), reason, None), Start::Run);
        }
    }

    #[test]
    fn only_the_reset_by_another_firmwares_watchdog_does_not_count() {
        let register = Cell::new(0);
        // The soft reset before the wait is still set beside it.
        assert_eq!(start(&register, SOFT | WATCHDOG_ONLY, None), Start::Run);
        // A watchdog reset clears the register, and that start the reason.
        register.set(0);
        assert_eq!(start(&register, WATCHDOG_ONLY, Some(false)), Start::Update);
    }

    #[test]
    fn power_loss_or_a_restart_on_purpose_starts_the_count_again() {
        let register = Cell::new(0);
        for _ in 0..10 {
            crash(&register, 3);
            // Both leave the register empty.
            register.set(0);
        }
    }

    #[test]
    fn the_official_firmware_leaves_no_count() {
        // Its reasons for shutting down.
        for left in [0x42, 0x4c, 0x55, 0xff] {
            let register = Cell::new(left);
            assert_eq!(start(&register, SOFT, None), Start::Run);
            crash(&register, 2);
            assert_eq!(start(&register, SOFT, Some(false)), Start::Update);
        }
    }

    #[test]
    fn a_proven_build_never_goes_to_update_mode() {
        let register = Cell::new(0);
        for count in 0..100 {
            let reason = if count % 7 == 0 { WATCHDOG_ONLY } else { SOFT };
            assert_eq!(start(&register, reason, Some(true)), Start::Run);
        }
    }

    #[test]
    fn a_crash_while_reading_flash_ends_in_update_mode_without_reading() {
        let register = Cell::new(0);
        crash(&register, 3);
        for _ in 0..2 {
            let read = catch_unwind(AssertUnwindSafe(|| start(&register, SOFT, None)));
            assert!(read.is_err());
        }
        assert_eq!(start(&register, SOFT, None), Start::Update);
        assert_eq!(register.get(), 0);
    }
}
