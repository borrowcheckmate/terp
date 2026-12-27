use embassy_nrf::{
    Peri,
    pac::{CLOCK, POWER},
    peripherals::WDT,
    wdt::{Config, Watchdog, WatchdogHandle},
};
use embassy_time::{Duration, Instant, Timer};
use terp_repeater::{
    SleepRequest,
    app::config::{AppConfig, LowVoltageConfig},
    platform::{Battery, Radio, Storage},
    watchdog::{CHECK_INTERVAL, TIMEOUT},
};

/// Starts the watchdog after the battery check, or takes it over after a soft reset.
pub async fn check_startup_voltage(
    battery: &mut impl Battery,
    storage: &mut impl Storage,
    wdt: Peri<'static, WDT>,
) -> WatchdogHandle {
    let mut watchdog = if Config::try_new(&wdt).is_some() {
        Ok(start_watchdog(wdt))
    } else {
        Err(wdt)
    };
    let config = AppConfig::load_lowvoltage(storage);
    if config.enabled
        && !battery
            .millivolts()
            .await
            .is_some_and(|mv| mv >= config.wake_mv)
    {
        enter(
            SleepRequest::LowVoltage,
            config,
            battery,
            watchdog.as_mut().ok(),
        )
        .await;
    }
    watchdog.unwrap_or_else(start_watchdog)
}

fn start_watchdog(wdt: Peri<'static, WDT>) -> WatchdogHandle {
    let (mut watchdog, [handle]) = Watchdog::try_new(wdt, watchdog_config())
        .unwrap_or_else(|_| panic!("Incompatible running watchdog configuration"));
    watchdog.disable_interrupt();
    handle
}

fn watchdog_config() -> Config {
    let mut config = Config::default();
    config.timeout_ticks = (TIMEOUT.as_secs() * 32_768) as u32;
    config
}

/// Waits for the reset of another firmware's watchdog, such as Dutch MeshCore's
/// or Meshtastic's, when one still runs: it can't be fed on this firmware's
/// schedule. That reset must not look like a hang, so a soft reset comes first:
/// RESETREAS keeps it, and it leaves the watchdog running.
pub(crate) fn wait_out_other_watchdog() {
    // SAFETY: nothing else uses the watchdog this early.
    let wdt = unsafe { WDT::steal() };
    if Config::try_new(&wdt).is_some() && Watchdog::try_new::<_, 1>(wdt, watchdog_config()).is_err()
    {
        defmt::error!("Another watchdog is running, waiting for its reset");
        // Not set after an update from Dutch MeshCore, which jumps to the
        // bootloader, as the bootloader does to this firmware.
        if !POWER.resetreas().read().sreq() {
            cortex_m::peripheral::SCB::sys_reset();
        }
        // Busy, as it may pause while the core sleeps.
        loop {
            core::hint::spin_loop();
        }
    }
}

pub async fn enter(
    request: SleepRequest,
    config: LowVoltageConfig,
    battery: &mut impl Battery,
    mut watchdog: Option<&mut WatchdogHandle>,
) -> ! {
    // Sleeping ends in a restart on purpose. Nothing is written to flash here,
    // as this can run before the earlier settings are taken over.
    crate::boot::clear_count();
    CLOCK.tasks_hfclkstop().write_value(1);
    POWER.tasks_lowpwr().write_value(1);
    match request {
        SleepRequest::Hibernate(duration) => {
            sleep_for(Duration::from_secs(duration.as_secs()), watchdog).await;
            cortex_m::peripheral::SCB::sys_reset();
        }
        SleepRequest::LowVoltage => loop {
            sleep_for(
                Duration::from_secs(u64::from(config.interval_seconds)),
                watchdog.as_deref_mut(),
            )
            .await;
            if !config.enabled
                || battery
                    .millivolts()
                    .await
                    .is_some_and(|mv| mv >= config.wake_mv)
            {
                cortex_m::peripheral::SCB::sys_reset();
            }
        },
    }
}

async fn sleep_for(duration: Duration, watchdog: Option<&mut WatchdogHandle>) {
    let deadline = Instant::now() + duration;
    let Some(watchdog) = watchdog else {
        Timer::at(deadline).await;
        return;
    };

    // System ON sleep leaves the watchdog running. Keep the original wake
    // deadline so intermediate feeds do not change the battery sample interval.
    loop {
        let next = deadline.min(Instant::now() + CHECK_INTERVAL);
        Timer::at(next).await;
        watchdog.pet();
        if next == deadline {
            return;
        }
    }
}

pub async fn shutdown_radio(radio: &mut impl Radio) -> bool {
    match embassy_time::with_timeout(Duration::from_secs(2), radio.shutdown()).await {
        Ok(Ok(())) => true,
        Ok(Err(())) => {
            defmt::error!("Radio shutdown failed");
            false
        }
        Err(_) => {
            defmt::error!("Radio shutdown timed out");
            false
        }
    }
}
