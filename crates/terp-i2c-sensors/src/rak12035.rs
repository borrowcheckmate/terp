//! RAKwireless RAK12035 soil moisture sensor: a microcontroller that takes a
//! command byte and answers in a read of its own.
use super::temperature;
use embedded_hal_async::{delay::DelayNs, i2c::I2c};
use terp_repeater::platform::sensors::{SensorReadings, SensorValue};

const ADDRESS: u8 = 0x20;
const CAPACITANCE: u8 = 0x01;
const VERSION: u8 = 0x04;
const TEMPERATURE: u8 = 0x05;
const MOISTURE: u8 = 0x09;
const WET_CALIBRATION: u8 = 0x0a;
const DRY_CALIBRATION: u8 = 0x0b;
/// The first firmware that works out the moisture itself.
const WITH_MOISTURE: u8 = 3;
/// The sensor needs this long to prepare an answer.
const ANSWER_MS: u32 = 20;

async fn ask<I: I2c, D: DelayNs, const N: usize>(
    i2c: &mut I,
    delay: &mut D,
    command: u8,
) -> Result<[u8; N], I::Error> {
    i2c.write(ADDRESS, &[command]).await?;
    delay.delay_ms(ANSWER_MS).await;
    let mut answer = [0; N];
    i2c.read(ADDRESS, &mut answer).await?;
    Ok(answer)
}

/// Like the official firmware's library: there if it names a version.
pub(crate) async fn detect<I: I2c, D: DelayNs>(i2c: &mut I, delay: &mut D) -> bool {
    matches!(ask(i2c, delay, VERSION).await, Ok([1..=0xfe]))
}

pub(crate) async fn read<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    channel: u8,
    readings: &mut SensorReadings,
) -> Result<(), I::Error> {
    let tenths = i16::from_be_bytes(ask(i2c, delay, TEMPERATURE).await?);
    readings.push(channel, temperature(f32::from(tenths) / 10.0));
    let [version] = ask(i2c, delay, VERSION).await?;
    let percent = if version >= WITH_MOISTURE {
        let [percent] = ask(i2c, delay, MOISTURE).await?;
        percent
    } else {
        // Older sensors leave the sum to us, from their own calibration.
        let mut word = async |command| {
            Ok::<_, I::Error>(f32::from(u16::from_be_bytes(
                ask(i2c, delay, command).await?,
            )))
        };
        let wet = word(WET_CALIBRATION).await?;
        let dry = word(DRY_CALIBRATION).await?;
        let capacitance = word(CAPACITANCE).await?;
        // How far from dry towards wet, whichever of the two is higher.
        // With both the same this is 0 / 0, which `as` makes 0.
        // Not `clamp`, whose panic message brings in all of float formatting.
        let capacitance = capacitance.max(wet.min(dry)).min(wet.max(dry));
        let from = if dry < wet { wet } else { dry };
        ((from - capacitance) * 100.0 / (wet - dry).abs()) as u8
    };
    // Rejected above 100, which is how the sensor says it failed.
    readings.push(channel, SensorValue::Percentage(percent));
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mock::{Bus, Commands, NoDelay};

    extern crate std;
    use std::vec::Vec;

    pub(crate) fn device() -> Commands {
        // 21.5 °C and 42%.
        Commands::new(
            &[
                (&[VERSION], &[3]),
                (&[TEMPERATURE], &[0x00, 215]),
                (&[MOISTURE], &[42]),
            ],
            &[],
        )
    }

    fn values(device: Commands) -> Vec<SensorValue> {
        let mut bus = Bus::default();
        bus.attach(ADDRESS, device);
        let mut readings = SensorReadings::default();
        embassy_futures::block_on(async {
            assert!(detect(&mut bus, &mut NoDelay).await);
            read(&mut bus, &mut NoDelay, 2, &mut readings)
                .await
                .unwrap();
        });
        readings.iter().map(|r| r.value).collect()
    }

    #[test]
    fn temperature_and_moisture() {
        assert_eq!(
            values(device()),
            [SensorValue::Temperature(215), SensorValue::Percentage(42)]
        );
    }

    #[test]
    fn an_old_sensor_has_its_moisture_worked_out() {
        let device = |dry: u16, wet: u16| {
            Commands::new(
                &[
                    (&[VERSION], &[2]),
                    (&[TEMPERATURE], &[0xff, 0xf6]),
                    (&[DRY_CALIBRATION], &dry.to_be_bytes()),
                    (&[WET_CALIBRATION], &wet.to_be_bytes()),
                    (&[CAPACITANCE], &300_u16.to_be_bytes()),
                ],
                &[],
            )
        };
        // The two branches of the official library, as it computes them.
        assert_eq!(
            values(device(200, 600)),
            [SensorValue::Temperature(-10), SensorValue::Percentage(75)]
        );
        assert_eq!(values(device(600, 200))[1], SensorValue::Percentage(75));
        assert_eq!(values(device(300, 300))[1], SensorValue::Percentage(0));
    }
}
