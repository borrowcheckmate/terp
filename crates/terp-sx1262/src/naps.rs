//! When the radio sleeps between listens, for `radio.rxps`.
//!
//! The SX1262 listens, sleeps and listens again by itself. It stays awake once
//! it notices a preamble, so it has to be awake for long enough within every
//! preamble. The rules are those of `radio.rxps` in Dutch MeshCore.

use lora_phy::mod_params::DutyCycleParams;
use terp_repeater::app::config::RadioConfig;

/// What the chip needs to wake up, and what lora-phy gives an oscillator that
/// the chip powers itself.
const WAKE_US: u32 = 1_000;
const TCXO_US: u32 = 10_000;
/// The clock that times both, in steps of 15.625 µs.
const STEPS_PER_MS: u32 = 64;

/// Symbols of a preamble that the radio has to hear to notice it.
fn needed_symbols(config: RadioConfig) -> u32 {
    if config.spreading_factor.factor() <= 6 {
        12
    } else {
        8
    }
}

/// How long to listen and to sleep, or nothing if a preamble is too short for it.
pub(crate) fn naps(config: RadioConfig, tcxo: bool) -> Option<DutyCycleParams> {
    let symbol_us = (1_000_000u32 << config.spreading_factor.factor()) / config.bandwidth.hz();
    let preamble = u32::from(config.preamble_length());
    let needed = needed_symbols(config);
    let wake_us = WAKE_US + if tcxo { TCXO_US } else { 0 };

    // A preamble can start just too late to be noticed in one listen. The next
    // one must still hear enough of it.
    let away_us = preamble.checked_sub(2 * needed)? * symbol_us;
    let sleep_us = away_us.checked_sub(wake_us).filter(|&us| us >= 1_000)?;

    // After noticing one, the chip waits for the header for twice this and the
    // sleep. That has to cover the rest of the preamble, 4.25 symbols of sync,
    // 8 of the header, and one to spare.
    let rest_us = (4 * (preamble - needed) + 53) * (symbol_us + 1) / 4;
    let listen_us = (needed * (symbol_us + 1)).max(rest_us.saturating_sub(sleep_us).div_ceil(2));
    Some(DutyCycleParams {
        rx_time: (listen_us * STEPS_PER_MS).div_ceil(1000),
        sleep_time: sleep_us * STEPS_PER_MS / 1000,
    })
}

/// The part of the time it listens.
pub(crate) fn listening_percent(naps: DutyCycleParams, tcxo: bool) -> u32 {
    let wake = (WAKE_US + if tcxo { TCXO_US } else { 0 }) * STEPS_PER_MS / 1000;
    naps.rx_time * 100 / (naps.rx_time + naps.sleep_time + wake)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::config;
    use terp_repeater::app::config::{Bandwidth, SpreadingFactor};

    fn at(spreading_factor: SpreadingFactor, bandwidth: Bandwidth) -> RadioConfig {
        RadioConfig {
            spreading_factor,
            bandwidth,
            ..config()
        }
    }

    #[test]
    fn it_never_misses_a_preamble() {
        use {Bandwidth::*, SpreadingFactor::*};
        let mut sleeping = 0;
        for factor in [Sf5, Sf6, Sf7, Sf8, Sf9, Sf10, Sf11, Sf12] {
            for (bandwidth, tcxo) in [Khz31_25, Khz62_5, Khz125, Khz250, Khz500]
                .into_iter()
                .flat_map(|bandwidth| [(bandwidth, false), (bandwidth, true)])
            {
                let config = at(factor, bandwidth);
                let Some(naps) = naps(config, tcxo) else {
                    continue;
                };
                sleeping += 1;
                let us = |steps: u32| f64::from(steps) * 15.625;
                let symbol = f64::from(1u32 << factor.factor()) * 1e6 / f64::from(bandwidth.hz());
                let (listen, sleep) = (us(naps.rx_time), us(naps.sleep_time));
                let wake = if tcxo { 11_000.0 } else { 1_000.0 };
                let cycle = listen + sleep + wake;
                let needed = f64::from(needed_symbols(config)) * symbol;
                let preamble = f64::from(config.preamble_length()) * symbol;
                for step in 0..1_000 {
                    // The preamble starts here in the first listen or sleep.
                    let start = cycle * f64::from(step) / 1_000.0;
                    let noticed = (0..4)
                        .map(|n| f64::from(n) * cycle)
                        .find_map(|from| {
                            let heard = from.max(start) + needed;
                            (heard <= (from + listen).min(start + preamble)).then_some(heard)
                        })
                        .unwrap_or_else(|| panic!("missed: {config:?}, at {step}"));
                    let header = start + preamble + 12.25 * symbol;
                    assert!(header <= noticed + 2.0 * listen + sleep, "{config:?}");
                }
            }
        }
        assert!(sleeping >= 16, "{sleeping}");
    }

    #[test]
    fn it_sleeps_more_than_half_of_the_time_on_the_dutch_settings() {
        let naps = naps(at(SpreadingFactor::Sf8, Bandwidth::Khz62_5), true).unwrap();
        assert_eq!(listening_percent(naps, true), 42);
    }

    #[test]
    fn it_does_not_sleep_with_the_shorter_preamble_of_slow_settings() {
        assert_eq!(
            naps(at(SpreadingFactor::Sf9, Bandwidth::Khz62_5), true),
            None
        );
    }
}
