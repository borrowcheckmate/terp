//! Melexis MLX90614 infrared thermometer, as the Adafruit library reads it: the
//! object's temperature and the chip's own, on a channel each.
use super::temperature;
use embedded_hal_async::i2c::I2c;
use terp_repeater::platform::sensors::SensorReadings;

const ADDRESS: u8 = 0x5a;
const AMBIENT: u8 = 0x06;
const OBJECT: u8 = 0x07;

/// The SMBus packet error code: CRC-8 with polynomial 0x07.
fn crc(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |crc, byte| {
        (0..8).fold(crc ^ byte, |crc, _| {
            (crc << 1) ^ if crc & 0x80 != 0 { 0x07 } else { 0 }
        })
    })
}

/// A RAM word, or `None` when its packet error code is wrong.
async fn word<I: I2c>(i2c: &mut I, register: u8) -> Result<Option<u16>, I::Error> {
    let mut data = [0; 3];
    i2c.write_read(ADDRESS, &[register], &mut data).await?;
    let [low, high, code] = data;
    let message = [ADDRESS << 1, register, (ADDRESS << 1) | 1, low, high];
    Ok((crc(&message) == code).then_some(u16::from_le_bytes([low, high])))
}

/// The chip has no id to ask for; a reading with a right error code is one.
pub(crate) async fn detect<I: I2c>(i2c: &mut I) -> bool {
    matches!(word(i2c, AMBIENT).await, Ok(Some(_)))
}

/// Object temperature on `channel`, ambient on the one after it.
pub(crate) async fn read<I: I2c>(
    i2c: &mut I,
    channel: u8,
    readings: &mut SensorReadings,
) -> Result<(), I::Error> {
    for (channel, register) in [(channel, OBJECT), (channel + 1, AMBIENT)] {
        // The top bit flags an error.
        if let Some(raw @ 1..0x8000) = word(i2c, register).await? {
            let celsius = f64::from(raw) * 0.02 - 273.15;
            readings.push(channel, temperature(celsius as f32));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mock::{Bus, Commands};
    use terp_repeater::platform::sensors::SensorValue;

    extern crate std;
    use std::vec::Vec;

    fn frame(register: u8, raw: u16) -> [u8; 3] {
        let [low, high] = raw.to_le_bytes();
        [low, high, crc(&[0xb4, register, 0xb5, low, high])]
    }

    pub(crate) fn device() -> Commands {
        // 28.01 °C object, 24.99 °C ambient.
        Commands::new(
            &[
                (&[OBJECT], &frame(OBJECT, 0x3ad2)),
                (&[AMBIENT], &frame(AMBIENT, 14907)),
            ],
            &[],
        )
    }

    fn values(bus: &mut Bus) -> Vec<(u8, SensorValue)> {
        let mut readings = SensorReadings::default();
        embassy_futures::block_on(read(bus, 4, &mut readings)).unwrap();
        readings.iter().map(|r| (r.channel, r.value)).collect()
    }

    #[test]
    fn the_datasheet_read_has_the_right_error_code() {
        assert_eq!(frame(OBJECT, 0x3ad2), [0xd2, 0x3a, 0x30]);
    }

    #[test]
    fn object_and_ambient_take_a_channel_each() {
        let mut bus = Bus::default();
        bus.attach(ADDRESS, device());
        assert!(embassy_futures::block_on(detect(&mut bus)));
        assert_eq!(
            values(&mut bus),
            [
                (4, SensorValue::Temperature(280)),
                (5, SensorValue::Temperature(249)),
            ]
        );
    }

    #[test]
    fn errors_and_bad_codes_report_nothing() {
        let mut bus = Bus::default();
        let mut bad = frame(OBJECT, 0x3ad2);
        bad[2] ^= 1;
        bus.attach(
            ADDRESS,
            Commands::new(
                &[(&[OBJECT], &bad), (&[AMBIENT], &frame(AMBIENT, 0x8000))],
                &[],
            ),
        );
        assert!(values(&mut bus).is_empty());
    }
}
