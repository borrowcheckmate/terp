use super::{AppContext, config::AppConfig};
use crate::platform::{
    Platform, Storage,
    sensors::{SensorReadings, Sensors},
};
use defmt::{error, info};
use embedded_hal_async::delay::DelayNs;

/// Monotonic periodic countdown. Zero disables it; changing the interval restarts it.
struct Schedule {
    interval_ms: u64,
    started_ms: u64,
}

impl Schedule {
    fn new(interval_ms: u64, now_ms: u64) -> Self {
        Self {
            interval_ms,
            started_ms: now_ms,
        }
    }

    /// No deadline when disabled; zero means work is already due.
    fn remaining_ms(&self, now_ms: u64) -> Option<u64> {
        (self.interval_ms != 0).then(|| {
            self.interval_ms
                .saturating_sub(now_ms.saturating_sub(self.started_ms))
        })
    }

    fn due(&mut self, interval_ms: u64, now_ms: u64) -> bool {
        if interval_ms != self.interval_ms {
            *self = Self::new(interval_ms, now_ms);
            return false;
        }
        if self.remaining_ms(now_ms) != Some(0) {
            return false;
        }
        // Missed intervals do not cause a burst of adverts.
        self.started_ms = now_ms;
        true
    }
}

const SENSOR_SAMPLE_TIMEOUT_MS: u32 = 2_000;

/// Attempt one zero-hop advert 30 seconds after successful radio initialization,
/// unless zero-hop adverts are off (`advert.interval 0`).
pub(crate) async fn startup_advert<P: Platform, S: Storage>(context: &AppContext<P, S>) {
    context.platform.delay().delay_ms(30_000).await;
    // Read after the wait, so an owner can switch adverts off before the first one.
    if !context.with_config(startup_advert_wanted).await {
        info!("Startup advert skipped: advert.interval is 0");
        return;
    }
    let packet = context
        .with_config(|config| {
            super::discovery::zero_hop_advert(config, context.platform.now_seconds())
        })
        .await;
    send_advert(context, packet, "startup zero-hop").await;
    super::room::advertise(false, context).await;
}

/// The official firmware always sends it; `0 = never` here means never, even at startup.
fn startup_advert_wanted(config: &AppConfig) -> bool {
    config.advert_interval_minutes() != 0
}

pub(super) fn intervals(config: &AppConfig) -> [u64; 3] {
    [
        u64::from(config.advert_interval_minutes()) * 60_000,
        u64::from(config.flood_advert_interval_hours()) * 3_600_000,
        u64::from(config.sensor_interval_minutes()) * 60_000,
    ]
}

/// Runs due work, then sleeps until the next deadline or an interval change.
pub(crate) async fn run<P: Platform, S: Storage, T: Sensors>(
    context: &AppContext<P, S>,
    sensors: &mut T,
) {
    let mut delay = context.platform.delay();
    let initial = context.with_config(intervals).await;
    let now_ms = context.platform.now_millis();
    let mut schedules = initial.map(|interval| Schedule::new(interval, now_ms));
    let mut subscriptions = Schedule::new(0, now_ms);
    let mut gps_on = None;
    loop {
        // Reset before reading config so changes during processing remain latched.
        context.periodic_changed.reset();
        let current = context.with_config(intervals).await;
        let now_ms = context.platform.now_millis();
        let [zero_hop_due, flood_due, sensor_due] =
            core::array::from_fn(|i| schedules[i].due(current[i], now_ms));
        let subscribed = context
            .remote_logins
            .lock()
            .await
            .subscribers(now_ms)
            .next()
            .is_some();
        let push_due = subscriptions.due(
            if subscribed {
                super::subscription::INTERVAL_MS
            } else {
                0
            },
            now_ms,
        );
        let gps = context.with_config(|config| config.gps_enabled()).await;
        // Also true at the start, for the first sample.
        let gps_changed = gps_on.replace(gps) != Some(gps);
        if gps_changed {
            set_gps(sensors, &mut delay, gps).await;
        }
        if current[2] == 0 {
            *context.sensor_readings.borrow_mut() = SensorReadings::default();
        } else if sensor_due || push_due || gps_changed {
            let readings = sample_sensors(sensors, &mut delay).await;
            *context.sensor_readings.borrow_mut() = readings;
        }
        context.gps.set(sensors.gps());
        if push_due {
            super::subscription::push(context).await;
        }
        if flood_due {
            let packet = context
                .with_config(|config| {
                    super::discovery::flood_advert(config, context.platform.now_seconds())
                })
                .await;
            send_advert(context, packet, "flood").await;
            super::room::advertise(true, context).await;
        }
        if zero_hop_due {
            let packet = context
                .with_config(|config| {
                    super::discovery::zero_hop_advert(config, context.platform.now_seconds())
                })
                .await;
            send_advert(context, packet, "zero-hop").await;
            super::room::advertise(false, context).await;
        }
        let now_ms = context.platform.now_millis();
        match next_wakeup_ms(schedules.iter().chain([&subscriptions]), now_ms) {
            Some(remaining_ms) => {
                embassy_futures::select::select(
                    sleep_ms(&mut delay, remaining_ms),
                    context.periodic_changed.wait(),
                )
                .await;
            }
            None => context.periodic_changed.wait().await,
        }
    }
}

fn next_wakeup_ms<'a>(
    schedules: impl IntoIterator<Item = &'a Schedule>,
    now_ms: u64,
) -> Option<u64> {
    schedules
        .into_iter()
        .filter_map(|schedule| schedule.remaining_ms(now_ms))
        .min()
}

async fn sleep_ms<D: DelayNs>(delay: &mut D, mut remaining_ms: u64) {
    // DelayNs accepts u32 milliseconds; preserve long configured intervals.
    while remaining_ms != 0 {
        let chunk = remaining_ms.min(u64::from(u32::MAX)) as u32;
        delay.delay_ms(chunk).await;
        remaining_ms -= u64::from(chunk);
    }
}

async fn send_advert<P: Platform, S: Storage>(
    context: &AppContext<P, S>,
    packet: Option<alloc::vec::Vec<u8>>,
    kind: &str,
) {
    let Some(packet) = packet else {
        error!("Periodic: {} advert encode failed", kind);
        return;
    };

    let len = packet.len();
    let region = context.outbound_region_label(&packet).await;
    match context.enqueue_outbound(packet) {
        Ok(()) => match region {
            Some(region) => info!(
                "Periodic: queued {} advert {} bytes region={}",
                kind, len, region
            ),
            None => info!("Periodic: queued {} advert {} bytes", kind, len),
        },
        Err(_) => error!("Periodic: {} advert queue full", kind),
    }
}

async fn set_gps<T: Sensors, D: DelayNs>(sensors: &mut T, delay: &mut D, on: bool) {
    embassy_futures::select::select(sensors.set_gps(on), delay.delay_ms(SENSOR_SAMPLE_TIMEOUT_MS))
        .await;
}

async fn sample_sensors<T: Sensors, D: DelayNs>(sensors: &mut T, delay: &mut D) -> SensorReadings {
    let mut readings = SensorReadings::default();
    // Drivers must be cancellation-safe. Keep successful readings if another
    // sensor in a collection stalls, and retry the collection next interval.
    embassy_futures::select::select(
        sensors.sample(&mut readings),
        delay.delay_ms(SENSOR_SAMPLE_TIMEOUT_MS),
    )
    .await;
    readings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::sensors::{CHANNEL_SELF, SensorValue};

    #[test]
    fn remaining_time_tracks_deadlines_and_interval_changes() {
        let mut schedule = Schedule::new(60_000, 1_000);
        assert_eq!(schedule.remaining_ms(1_000), Some(60_000));
        assert_eq!(schedule.remaining_ms(60_999), Some(1));
        assert_eq!(schedule.remaining_ms(61_000), Some(0));
        assert_eq!(schedule.remaining_ms(90_000), Some(0));
        assert!(schedule.due(60_000, 90_000));
        assert_eq!(schedule.remaining_ms(90_000), Some(60_000));
        assert!(!schedule.due(120_000, 100_000));
        assert_eq!(schedule.remaining_ms(100_000), Some(120_000));
        assert!(!schedule.due(0, 110_000));
        assert_eq!(schedule.remaining_ms(u64::MAX), None);
    }

    #[test]
    fn startup_advert_follows_advert_interval() {
        let mut config = AppConfig::generated_defaults([0; 32]);
        assert!(startup_advert_wanted(&config));
        config.set_advert_interval_minutes(0);
        assert!(!startup_advert_wanted(&config));
    }

    #[test]
    fn disabled_schedule_never_fires() {
        assert!(!Schedule::new(0, 0).due(0, u64::MAX));
    }

    #[test]
    fn repeats_in_hours_without_catching_up_missed_intervals() {
        let mut schedule = Schedule::new(7_200_000, 1_000);
        assert!(!schedule.due(7_200_000, 7_200_999));
        assert!(schedule.due(7_200_000, 7_201_000));
        assert!(!schedule.due(7_200_000, 14_400_999));
        assert!(schedule.due(7_200_000, 30_000_000));
        assert!(!schedule.due(7_200_000, 30_000_000));
        assert!(schedule.due(7_200_000, 37_200_000));
    }

    #[test]
    fn interval_changes_and_reenabling_restart_countdown() {
        let mut schedule = Schedule::new(0, 0);
        assert!(!schedule.due(3_600_000, 10_000));
        assert!(!schedule.due(3_600_000, 3_609_999));
        assert!(schedule.due(3_600_000, 3_610_000));
        assert!(!schedule.due(7_200_000, 7_210_000));
        assert!(!schedule.due(7_200_000, 14_409_999));
        assert!(schedule.due(7_200_000, 14_410_000));
        assert!(!schedule.due(0, 21_610_000));
        assert!(!schedule.due(3_600_000, 30_000_000));
        assert!(schedule.due(3_600_000, 33_600_000));
    }

    #[test]
    fn minute_intervals_preserve_sub_hour_precision() {
        let interval_ms = 61 * 60_000;
        let mut schedule = Schedule::new(interval_ms, 0);
        assert!(!schedule.due(interval_ms, 3_600_000));
        assert!(!schedule.due(interval_ms, 3_659_999));
        assert!(schedule.due(interval_ms, 3_660_000));
    }

    #[test]
    fn largest_interval_does_not_overflow() {
        let deadline = u64::from(u32::MAX) * 3_600_000;
        let mut schedule = Schedule::new(deadline, 0);
        assert!(!schedule.due(deadline, deadline - 1));
        assert!(schedule.due(deadline, deadline));
    }

    #[test]
    fn next_wakeup_uses_earliest_enabled_deadline() {
        let schedules = [
            Schedule::new(240 * 60_000, 0),
            Schedule::new(0, 0),
            Schedule::new(60_000, 0),
        ];
        assert_eq!(next_wakeup_ms(&schedules, 2_000), Some(58_000));
        assert_eq!(next_wakeup_ms(&schedules, 60_001), Some(0));
        assert_eq!(next_wakeup_ms(&[Schedule::new(0, 0)], 10), None);
    }

    #[test]
    fn long_sleeps_preserve_duration_without_secondly_polling() {
        struct RecordingDelay(alloc::vec::Vec<u32>);
        impl DelayNs for RecordingDelay {
            async fn delay_ns(&mut self, _: u32) {
                panic!("millisecond sleeps should use delay_ms directly");
            }
            async fn delay_ms(&mut self, ms: u32) {
                self.0.push(ms);
            }
        }
        embassy_futures::block_on(async {
            let mut delay = RecordingDelay(alloc::vec::Vec::new());
            sleep_ms(&mut delay, 60_000).await;
            assert_eq!(delay.0, [60_000]);
            delay.0.clear();
            sleep_ms(&mut delay, u64::from(u32::MAX) + 123).await;
            assert_eq!(delay.0, [u32::MAX, 123]);
            delay.0.clear();
            sleep_ms(&mut delay, 0).await;
            assert!(delay.0.is_empty());
        });
    }

    struct Driver {
        reading: Option<i16>,
    }
    impl Sensors for Driver {
        async fn sample(&mut self, readings: &mut SensorReadings) {
            if let Some(decicelsius) = self.reading {
                readings.push(CHANNEL_SELF, SensorValue::Temperature(decicelsius));
            }
        }
    }
    struct Stuck;
    impl Sensors for Stuck {
        async fn sample(&mut self, _: &mut SensorReadings) {
            core::future::pending::<()>().await;
        }
    }
    struct Timeout;
    impl DelayNs for Timeout {
        async fn delay_ns(&mut self, _: u32) {}
    }

    #[test]
    fn failed_readings_replace_old_data() {
        embassy_futures::block_on(async {
            let mut sensor = Driver { reading: Some(-55) };
            assert_eq!(
                sample_sensors(&mut sensor, &mut Timeout)
                    .await
                    .iter()
                    .count(),
                1
            );
            sensor.reading = None;
            assert_eq!(
                sample_sensors(&mut sensor, &mut Timeout)
                    .await
                    .iter()
                    .count(),
                0
            );
        });
    }

    #[test]
    fn collection_retains_successes_when_another_driver_times_out() {
        embassy_futures::block_on(async {
            let mut sensors = (Driver { reading: Some(253) }, Stuck);
            let snapshot = sample_sensors(&mut sensors, &mut Timeout).await;
            assert_eq!(
                snapshot.iter().next().unwrap().value,
                SensorValue::Temperature(253)
            );
        });
    }
}
