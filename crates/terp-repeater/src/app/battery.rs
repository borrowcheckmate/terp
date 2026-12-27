//! Samples the battery for the status screen, telemetry and MQTT, and decides
//! when it is too low to repeat.
use crate::{
    app::AppContext,
    platform::{Battery, Platform, Storage},
};
use defmt::info;
use embassy_futures::select::{Either, select};
use embedded_hal_async::delay::DelayNs;

const SAMPLE_INTERVAL_MS: u32 = 60_000;
const LOW_BATTERY_SAMPLES: u8 = 3;
/// `bat.gate.cut` and `bat.gate.resume` for one lithium-ion cell, as Dutch MeshCore.
const DEFAULT_CUT_MV: u16 = 3400;
const DEFAULT_RESUME_MV: u16 = 3600;
const GATE_MV: core::ops::RangeInclusive<u16> = 2000..=30_000;
// TODO: These percentages may not apply to all platforms/batteries.
const PERCENT_MIN_MV: u16 = 3000;
const PERCENT_MAX_MV: u16 = 4200;

/// `bat.gate`, `bat.gate.cut` and `bat.gate.resume`: at a low battery the
/// repeater stops passing on packets of others, as in the Dutch MeshCore
/// firmware, but still answers its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryGate {
    pub on: bool,
    pub cut_mv: u16,
    pub resume_mv: u16,
}

impl Default for BatteryGate {
    fn default() -> Self {
        Self {
            on: false,
            cut_mv: DEFAULT_CUT_MV,
            resume_mv: DEFAULT_RESUME_MV,
        }
    }
}

impl BatteryGate {
    pub fn is_valid(self) -> bool {
        self.cut_mv < self.resume_mv
            && GATE_MV.contains(&self.cut_mv)
            && GATE_MV.contains(&self.resume_mv)
    }
}

/// Whether the gate holds packets back now.
#[derive(Clone, Copy, Default)]
struct Holding {
    now: bool,
    /// Samples in a row that say otherwise.
    against: u8,
}

impl Holding {
    fn update(&mut self, gate: BatteryGate, reading: Option<u16>) {
        if !gate.on {
            *self = Self::default();
            return;
        }
        let otherwise = if self.now {
            // A battery that can't be measured must not silence it for good.
            reading.is_none_or(|mv| mv >= gate.resume_mv)
        } else {
            reading.is_some_and(|mv| mv < gate.cut_mv)
        };
        self.against = if otherwise { self.against + 1 } else { 0 };
        if self.against >= LOW_BATTERY_SAMPLES {
            *self = Self {
                now: !self.now,
                against: 0,
            };
        }
    }
}

pub(crate) async fn run<P, S, B>(
    battery: &mut B,
    context: &AppContext<P, S>,
    lowvoltage_supported: bool,
) where
    P: Platform,
    S: Storage,
    B: Battery,
{
    let mut delay = context.platform.delay();

    let mut low_samples = 0;
    let mut holding = Holding::default();
    loop {
        context.lowvoltage_changed.reset();
        let reading = battery.millivolts().await;
        match reading {
            Some(millivolts) => {
                let percent = level_percent(millivolts);
                info!("Battery: {}mV {}%", millivolts, percent);
                context.set_battery_millivolts(Some(millivolts));
                context.set_battery_level_percent(Some(percent));
            }
            None => {
                context.set_battery_millivolts(None);
                context.set_battery_level_percent(None);
            }
        }

        let gate = context.with_config(|config| config.battery_gate()).await;
        holding.update(gate, reading);
        if context.battery_holds.replace(holding.now) != holding.now {
            info!("Battery: repeating={}", !holding.now);
        }

        let voltage_warning_mv = if lowvoltage_supported {
            context
                .with_config(|config| {
                    let lowvoltage = config.lowvoltage();
                    if lowvoltage.enabled {
                        lowvoltage.sleep_mv
                    } else {
                        0
                    }
                })
                .await
        } else {
            0
        };
        if context.lowvoltage_changed.signaled() {
            low_samples = 0;
            continue;
        }
        if update_low_samples(&mut low_samples, reading, voltage_warning_mv) {
            return;
        }

        if matches!(
            select(
                context.lowvoltage_changed.wait(),
                delay.delay_ms(SAMPLE_INTERVAL_MS)
            )
            .await,
            Either::First(())
        ) {
            low_samples = 0;
        }
    }
}

fn update_low_samples(count: &mut u8, reading: Option<u16>, voltage_warning_mv: u16) -> bool {
    if voltage_warning_mv != 0 && reading.is_some_and(|mv| mv <= voltage_warning_mv) {
        *count = count.saturating_add(1);
    } else {
        *count = 0;
    }
    *count >= LOW_BATTERY_SAMPLES
}

fn level_percent(millivolts: u16) -> u8 {
    if millivolts <= PERCENT_MIN_MV {
        return 0;
    }

    if millivolts >= PERCENT_MAX_MV {
        return 100;
    }

    let range = u32::from(PERCENT_MAX_MV - PERCENT_MIN_MV);
    let offset = u32::from(millivolts - PERCENT_MIN_MV);
    ((offset * 100) / range) as u8
}

#[cfg(test)]
mod tests {
    use super::{BatteryGate, Holding, level_percent, update_low_samples};

    #[test]
    fn shutdown_requires_consecutive_valid_low_readings() {
        let mut count = 0;
        assert!(!update_low_samples(&mut count, Some(3300), 3300));
        assert!(!update_low_samples(&mut count, Some(3200), 3300));
        assert!(!update_low_samples(&mut count, Some(3301), 3300));
        assert_eq!(count, 0);
        assert!(!update_low_samples(&mut count, Some(3200), 3300));
        assert!(!update_low_samples(&mut count, None, 3300));
        assert_eq!(count, 0);
        assert!(!update_low_samples(&mut count, Some(3300), 3300));
        assert!(!update_low_samples(&mut count, Some(3300), 3300));
        assert!(update_low_samples(&mut count, Some(3300), 3300));
    }

    #[test]
    fn voltage_cutoff_uses_the_supplied_setting() {
        let mut count = 0;
        for _ in 0..3 {
            assert!(!update_low_samples(&mut count, Some(3400), 3300));
        }
        assert!(!update_low_samples(&mut count, Some(3400), 3400));
        assert!(!update_low_samples(&mut count, Some(3400), 3400));
        assert!(update_low_samples(&mut count, Some(3400), 3400));
    }

    #[test]
    fn the_gate_needs_three_samples_either_way() {
        let gate = BatteryGate {
            on: true,
            ..BatteryGate::default()
        };
        let mut holding = Holding::default();
        let mut after = |readings: &[Option<u16>]| {
            for reading in readings {
                holding.update(gate, *reading);
            }
            holding.now
        };
        // A dip while sending, and the cut itself, change nothing.
        assert!(!after(&[
            Some(3300),
            Some(3300),
            Some(3400),
            Some(3300),
            Some(3300)
        ]));
        assert!(after(&[Some(3399)]));
        // Not until it has recovered.
        assert!(after(&[
            Some(3599),
            Some(3599),
            Some(3599),
            Some(3600),
            Some(3600)
        ]));
        assert!(!after(&[Some(3600)]));
        assert!(after(&[Some(3300), Some(3300), Some(3300)]));
        assert!(!after(&[None, None, None]));
    }

    #[test]
    fn a_gate_that_is_turned_off_holds_nothing() {
        let mut holding = Holding {
            now: true,
            against: 0,
        };
        holding.update(BatteryGate::default(), Some(3000));
        assert!(!holding.now);
    }

    #[test]
    fn level_is_linear_between_empty_and_full() {
        assert_eq!(level_percent(0), 0);
        assert_eq!(level_percent(3000), 0);
        assert_eq!(level_percent(3600), 50);
        assert_eq!(level_percent(3700), 58);
        assert_eq!(level_percent(4200), 100);
        assert_eq!(level_percent(u16::MAX), 100);
    }
}
