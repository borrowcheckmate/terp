//! Restarts after a crash, and goes to the bootloader's Bluetooth update mode
//! when new firmware keeps failing. `terp_repeater::failed_starts` decides when.
use embassy_nrf::{nvmc::Nvmc, pac::POWER, peripherals::NVMC, wdt::WatchdogHandle};
use terp_repeater::{
    VERSION,
    failed_starts::{self, Start},
};

use crate::DFU_MAGIC_OTA_RESET;

unsafe extern "C" {
    // The page in `memory.x` for the proven build. Only its address means anything.
    static __proven_start: u8;
}

/// Counts this start. Call it first in `main`, before anything that can fail.
pub fn check_start() {
    // Before RESETREAS is cleared: the soft reset before the wait then stays set
    // beside that watchdog's reset, which so doesn't count as a hang.
    crate::sleep::wait_out_other_watchdog();
    let reason = POWER.resetreas().read();
    // Its bits add up until they are written back.
    POWER.resetreas().write_value(reason);
    let count = POWER.gpregret2();
    let start = failed_starts::at_start(
        count.read().gpregret(),
        reason.0,
        |value| count.write(|w| w.set_gpregret(value)),
        || failed_starts::is_proven(&mut flash(), proven_page(), VERSION),
    );
    match start {
        Start::Run => return,
        Start::Reset => {}
        Start::Update => POWER
            .gpregret()
            .write(|w| w.set_gpregret(DFU_MAGIC_OTA_RESET)),
    }
    cortex_m::peripheral::SCB::sys_reset()
}

/// Marks this firmware as working, after a passed check or before a restart on
/// purpose. Writes flash, so only call it once `NrfStorage::initialize` has
/// taken over earlier settings.
pub fn proven() {
    clear_count();
    if failed_starts::prove(&mut flash(), proven_page(), VERSION).is_err() {
        defmt::warn!("can't mark this firmware as working");
    }
}

/// Feeds the watchdog after a passed check.
pub fn feed(watchdog: &mut WatchdogHandle) {
    watchdog.pet();
    proven();
}

/// The next start doesn't follow a failed one.
pub(crate) fn clear_count() {
    POWER.gpregret2().write(|w| w.set_gpregret(0));
}

fn proven_page() -> u32 {
    &raw const __proven_start as u32
}

fn flash() -> Nvmc<'static> {
    // SAFETY: there is one thread, and each operation is done when it returns.
    Nvmc::new(unsafe { NVMC::steal() })
}

/// A panic ends here. The default handler would loop until the watchdog, or
/// forever before that has started.
#[cortex_m_rt::exception]
unsafe fn HardFault(_: &cortex_m_rt::ExceptionFrame) -> ! {
    cortex_m::peripheral::SCB::sys_reset()
}
