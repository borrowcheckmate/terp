//! Bosch BMP085 and BMP180, with the datasheet's formulas at the lowest
//! oversampling, as the official firmware uses the Adafruit library.
use super::{bosch, pressure, temperature};
use embedded_hal_async::{delay::DelayNs, i2c::I2c};
use terp_repeater::platform::sensors::{SensorReadings, SensorValue};

const ADDRESS: u8 = 0x77;
const CHIP_ID: u8 = 0xd0;
const ID: u8 = 0x55;
const CALIBRATION: u8 = 0xaa;
const CONTROL: u8 = 0xf4;
const DATA: u8 = 0xf6;
const MEASURE_TEMPERATURE: u8 = 0x2e;
const MEASURE_PRESSURE: u8 = 0x34;
/// Both measurements take 4.5 ms.
const CONVERSION_MS: u32 = 5;

/// AC1 to AC6, B1, B2, MB, MC and MD, as the chip stores them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Calibration([i32; 11]);

impl Calibration {
    fn parse(bytes: &[u8; 22]) -> Self {
        Self(core::array::from_fn(|i| {
            let word = u16::from_be_bytes([bytes[2 * i], bytes[2 * i + 1]]);
            // AC4, AC5 and AC6 are unsigned.
            if (3..6).contains(&i) {
                i32::from(word)
            } else {
                i32::from(word as i16)
            }
        }))
    }

    /// Tenths of a degree and pascal, or `None` where it would divide by zero.
    /// Wrapping, as in C: a broken chip gives nonsense, never a panic.
    fn compensate(&self, ut: i32, up: i32) -> Option<(i32, i32)> {
        let [ac1, ac2, ac3, ac4, ac5, ac6, b1, b2, _, mc, md] = self.0;
        let x1 = (ut - ac6).wrapping_mul(ac5) >> 15;
        let b5 = x1.wrapping_add((mc << 11).checked_div(x1.wrapping_add(md))?);
        let b6 = b5.wrapping_sub(4000);
        let square = b6.wrapping_mul(b6) >> 12;
        let x3 = (b2.wrapping_mul(square) >> 11).wrapping_add(ac2.wrapping_mul(b6) >> 11);
        let b3 = (ac1 * 4).wrapping_add(x3).wrapping_add(2) / 4;
        let x1 = ac3.wrapping_mul(b6) >> 13;
        let x2 = b1.wrapping_mul(square) >> 16;
        let x3 = x1.wrapping_add(x2).wrapping_add(2) >> 2;
        let b4 = (ac4 as u32).wrapping_mul(x3.wrapping_add(32_768) as u32) >> 15;
        let b7 = (up.wrapping_sub(b3) as u32).wrapping_mul(50_000);
        let p = if b7 < 0x8000_0000 {
            (b7 * 2).checked_div(b4)?
        } else {
            b7.checked_div(b4)?.wrapping_mul(2)
        } as i32;
        let x1 = (p >> 8).wrapping_mul(p >> 8).wrapping_mul(3038) >> 16;
        let x2 = p.wrapping_mul(-7357) >> 16;
        let p = p.wrapping_add((x1.wrapping_add(x2).wrapping_add(3791)) >> 4);
        Some((b5.wrapping_add(8) >> 4, p))
    }
}

pub(crate) async fn detect<I: I2c>(i2c: &mut I) -> Option<Calibration> {
    let mut id = [0];
    i2c.write_read(ADDRESS, &[CHIP_ID], &mut id).await.ok()?;
    if id[0] != ID {
        return None;
    }
    let mut bytes = [0; 22];
    i2c.write_read(ADDRESS, &[CALIBRATION], &mut bytes)
        .await
        .ok()?;
    Some(Calibration::parse(&bytes))
}

pub(crate) async fn read<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    calibration: &Calibration,
    channel: u8,
    readings: &mut SensorReadings,
) -> Result<(), I::Error> {
    let mut raw = [0; 2];
    i2c.write(ADDRESS, &[CONTROL, MEASURE_TEMPERATURE]).await?;
    delay.delay_ms(CONVERSION_MS).await;
    i2c.write_read(ADDRESS, &[DATA], &mut raw).await?;
    let ut = i32::from(u16::from_be_bytes(raw));
    i2c.write(ADDRESS, &[CONTROL, MEASURE_PRESSURE]).await?;
    delay.delay_ms(CONVERSION_MS).await;
    i2c.write_read(ADDRESS, &[DATA], &mut raw).await?;
    let up = i32::from(u16::from_be_bytes(raw));
    if let Some((tenths, pascal)) = calibration.compensate(ut, up) {
        readings.push(channel, temperature(tenths as f32 / 10.0));
        // Whole hectopascals: the official firmware divides integers.
        readings.push(channel, pressure((pascal / 100) as f32));
        if let Some(metres) = bosch::altitude(pascal as f32 / 100.0) {
            readings.push(channel, SensorValue::Altitude(metres as i16));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
