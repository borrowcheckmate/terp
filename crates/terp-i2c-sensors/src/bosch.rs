//! Bosch BME280 and BMP280, as the Adafruit libraries read them.
//!
//! Temperature and pressure use the datasheet's integer formulas, which the
//! BMP280 library uses as they are; the BME280 library divides where they
//! shift, which can differ in the last bit of `t_fine`. Humidity follows the
//! BME280 library.
use super::{humidity, pressure, temperature};
use embedded_hal_async::{delay::DelayNs, i2c::I2c};
use terp_repeater::platform::sensors::{SensorReadings, SensorValue};

/// SDO chooses the address; the official firmware tries both.
pub(crate) const ADDRESSES: [u8; 2] = [0x76, 0x77];
const CHIP_ID: u8 = 0xd0;
const RESET: u8 = 0xe0;
const CTRL_HUM: u8 = 0xf2;
const STATUS: u8 = 0xf3;
const CTRL_MEAS: u8 = 0xf4;
const CONFIG: u8 = 0xf5;
const DATA: u8 = 0xf7;
const CALIBRATION: u8 = 0x88;
const HUMIDITY_CALIBRATION: u8 = 0xe1;
const POLLS: usize = 30;
const SEA_LEVEL_HPA: f32 = 1013.25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chip {
    Bme280,
    Bmp280,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Calibration {
    t1: i32,
    t2: i32,
    t3: i32,
    p: [i64; 9],
    humidity: Option<[i32; 6]>,
}

impl Calibration {
    fn parse(bytes: &[u8; 26], humidity: Option<&[u8; 7]>) -> Self {
        let word = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let signed = |i: usize| i32::from(word(i) as i16);
        let mut p = [0; 9];
        p[0] = i64::from(word(6));
        for (n, value) in p.iter_mut().enumerate().skip(1) {
            *value = i64::from(signed(6 + 2 * n));
        }
        Self {
            t1: i32::from(word(0)),
            t2: signed(2),
            t3: signed(4),
            p,
            humidity: humidity.map(|h| {
                [
                    i32::from(bytes[25]),
                    i32::from(i16::from_le_bytes([h[0], h[1]])),
                    i32::from(h[2]),
                    (i32::from(h[3] as i8) << 4) | i32::from(h[4] & 0x0f),
                    (i32::from(h[5] as i8) << 4) | i32::from(h[4] >> 4),
                    i32::from(h[6] as i8),
                ]
            }),
        }
    }

    // Wrapping, as in the C original: a broken chip's calibration gives
    // nonsense, never a panic.
    fn t_fine(&self, adc: i32) -> i32 {
        let var1 = ((adc >> 3) - (self.t1 << 1)).wrapping_mul(self.t2) >> 11;
        let delta = (adc >> 4) - self.t1;
        let var2 = (delta.wrapping_mul(delta) >> 12).wrapping_mul(self.t3) >> 14;
        var1.wrapping_add(var2)
    }

    /// Pascal in Q24.8, or `None` where the datasheet would divide by zero.
    fn pressure(&self, t_fine: i32, adc: i32) -> Option<i64> {
        let [p1, p2, p3, p4, p5, p6, p7, p8, p9] = self.p;
        let var1 = i64::from(t_fine) - 128_000;
        let var2 = var1
            .wrapping_mul(var1)
            .wrapping_mul(p6)
            .wrapping_add(var1.wrapping_mul(p5) << 17)
            .wrapping_add(p4 << 35);
        let var1 = (var1.wrapping_mul(var1).wrapping_mul(p3) >> 8)
            .wrapping_add(var1.wrapping_mul(p2) << 12);
        let var1 = (1_i64 << 47).wrapping_add(var1).wrapping_mul(p1) >> 33;
        let p = 1_048_576 - i64::from(adc);
        let p = ((p << 31).wrapping_sub(var2))
            .wrapping_mul(3125)
            .checked_div(var1)?;
        let var1 = p9.wrapping_mul(p >> 13).wrapping_mul(p >> 13) >> 25;
        let var2 = p8.wrapping_mul(p) >> 19;
        Some((p.wrapping_add(var1).wrapping_add(var2) >> 8).wrapping_add(p7 << 4))
    }

    /// Percent in Q22.10.
    fn humidity(&self, t_fine: i32, adc: i32) -> Option<u32> {
        let [h1, h2, h3, h4, h5, h6] = self.humidity?;
        let var1 = t_fine.wrapping_sub(76_800);
        let var5 = (adc * 16_384)
            .wrapping_sub(h4 * 1_048_576)
            .wrapping_sub(h5.wrapping_mul(var1))
            .wrapping_add(16_384)
            / 32_768;
        let var2 = var1.wrapping_mul(h6) / 1024;
        let var3 = var1.wrapping_mul(h3) / 2048;
        let var4 = (var2.wrapping_mul(var3 + 32_768) / 1024).wrapping_add(2_097_152);
        let var2 = var4.wrapping_mul(h2).wrapping_add(8192) / 16_384;
        let var3 = var5.wrapping_mul(var2);
        let var4 = (var3 / 32_768).wrapping_mul(var3 / 32_768) / 128;
        let var5 = var3.wrapping_sub(var4.wrapping_mul(h1) / 16);
        Some((var5.clamp(0, 419_430_400) / 4096) as u32)
    }
}

pub(crate) async fn detect<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    address: u8,
    chip: Chip,
) -> Option<Calibration> {
    let mut id = [0];
    i2c.write_read(address, &[CHIP_ID], &mut id).await.ok()?;
    let expected = match chip {
        Chip::Bme280 => 0x60,
        Chip::Bmp280 => 0x58,
    };
    if id[0] != expected {
        return None;
    }
    i2c.write(address, &[RESET, 0xb6]).await.ok()?;
    delay.delay_ms(10).await;
    let mut status = [0x01];
    for _ in 0..POLLS {
        i2c.write_read(address, &[STATUS], &mut status).await.ok()?;
        if status[0] & 0x01 == 0 {
            break;
        }
        delay.delay_ms(10).await;
    }
    let mut bytes = [0; 26];
    i2c.write_read(address, &[CALIBRATION], &mut bytes)
        .await
        .ok()?;
    let mut humidity = [0; 7];
    if chip == Chip::Bme280 {
        i2c.write_read(address, &[HUMIDITY_CALIBRATION], &mut humidity)
            .await
            .ok()?;
        i2c.write(address, &[CTRL_HUM, 0x01]).await.ok()?;
    }
    i2c.write(address, &[CONFIG, 0x00]).await.ok()?;
    Some(Calibration::parse(
        &bytes,
        (chip == Chip::Bme280).then_some(&humidity),
    ))
}

pub(crate) async fn read<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    address: u8,
    calibration: &Calibration,
    channel: u8,
    readings: &mut SensorReadings,
) -> Result<(), I::Error> {
    // One forced measurement per sample; the official BMP280 setting measures
    // continuously, which costs a solar repeater power for nothing.
    let measure = match calibration.humidity {
        Some(_) => 0x25, // ×1 temperature and pressure, as the official BME280 setting
        None => 0xb5,    // ×16, as the official BMP280 setting
    };
    i2c.write(address, &[CTRL_MEAS, measure]).await?;
    let mut status = [0x08];
    for _ in 0..POLLS {
        delay.delay_ms(5).await;
        i2c.write_read(address, &[STATUS], &mut status).await?;
        if status[0] & 0x08 == 0 {
            break;
        }
    }
    if status[0] & 0x08 != 0 {
        return Ok(());
    }
    let mut data = [0; 8];
    i2c.write_read(address, &[DATA], &mut data).await?;
    let adc20 = |i: usize| {
        (i32::from(data[i]) << 12) | (i32::from(data[i + 1]) << 4) | (i32::from(data[i + 2]) >> 4)
    };
    let (adc_pressure, adc_temperature) = (adc20(0), adc20(3));
    let adc_humidity = i32::from(u16::from_be_bytes([data[6], data[7]]));
    // These are the values of a skipped measurement.
    if adc_temperature == 0x80000 {
        return Ok(());
    }
    let t_fine = calibration.t_fine(adc_temperature);
    readings.push(
        channel,
        temperature(((t_fine * 5 + 128) >> 8) as f32 / 100.0),
    );
    if adc_humidity != 0x8000
        && let Some(percent) = calibration.humidity(t_fine, adc_humidity)
    {
        readings.push(channel, humidity(percent as f32 / 1024.0));
    }
    if adc_pressure == 0x80000 {
        return Ok(());
    }
    if let Some(pascal) = calibration.pressure(t_fine, adc_pressure) {
        let hpa = pascal as f32 / 256.0 / 100.0;
        readings.push(channel, pressure(hpa));
        if let Some(metres) = altitude(hpa) {
            readings.push(channel, SensorValue::Altitude(metres as i16));
        }
    }
    Ok(())
}

/// `44330 × (1 − (p / 1013.25)^0.1903)`, the official firmware's formula,
/// without a maths library: `x^0.1903 = exp(0.1903 × ln x)`.
pub(crate) fn altitude(hpa: f32) -> Option<f64> {
    let ratio = f64::from(hpa / SEA_LEVEL_HPA);
    if !(0.05..=2.0).contains(&ratio) {
        return None;
    }
    // ln x = 2 atanh((x − 1) / (x + 1)), which converges quickly near 1.
    let s = (ratio - 1.0) / (ratio + 1.0);
    let (mut term, mut ln) = (s, 0.0);
    for n in 0..40 {
        ln += term / f64::from(2 * n + 1);
        term *= s * s;
    }
    let y = 0.1903 * 2.0 * ln;
    let (mut term, mut exp) = (1.0, 0.0);
    for n in 1..30 {
        exp += term;
        term *= y / f64::from(n);
    }
    Some(44330.0 * (1.0 - exp))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mock::{Bus, NoDelay, Registers};

    extern crate std;
    use std::vec::Vec;

    /// The datasheet's example calibration, with humidity values of our own.
    const CALIBRATION_BYTES: [u8; 26] = [
        0x70, 0x6b, 0x43, 0x67, 0x18, 0xfc, 0x7d, 0x8e, 0x43, 0xd6, 0xd0, 0x0b, 0x27, 0x0b, 0x8c,
        0x00, 0xf9, 0xff, 0x8c, 0x3c, 0xf8, 0xc6, 0x70, 0x17, 0x00, 75,
    ];
    const HUMIDITY_BYTES: [u8; 7] = [0x6a, 0x01, 0x00, 0x14, 0x24, 0x03, 0x1e];
    /// The datasheet's example readings, and 30000 for humidity.
    const DATA_BYTES: [u8; 8] = [0x65, 0x5a, 0xc0, 0x7e, 0xed, 0x00, 0x75, 0x30];

    fn chip(id: u8) -> Registers {
        Registers::new(&[
            (CHIP_ID, &[id]),
            (CALIBRATION, &CALIBRATION_BYTES),
            (HUMIDITY_CALIBRATION, &HUMIDITY_BYTES),
            (DATA, &DATA_BYTES),
        ])
    }

    pub(crate) fn bmp280() -> Registers {
        chip(0x58)
    }

    fn sample(address: u8, id: u8, kind: Chip) -> Option<Vec<SensorValue>> {
        let mut bus = Bus::default();
        bus.attach(address, chip(id));
        embassy_futures::block_on(async {
            let calibration = detect(&mut bus, &mut NoDelay, address, kind).await?;
            let mut readings = SensorReadings::default();
            read(
                &mut bus,
                &mut NoDelay,
                address,
                &calibration,
                2,
                &mut readings,
            )
            .await
            .unwrap();
            Some(readings.iter().map(|r| r.value).collect())
        })
    }

    #[test]
    fn bmp280_reports_the_datasheet_example() {
        // 25.08 °C, 100653.25 Pa and 56.08 m, worked out as the official libraries do.
        assert_eq!(
            sample(0x77, 0x58, Chip::Bmp280).unwrap(),
            [
                SensorValue::Temperature(250),
                SensorValue::BarometricPressure(10065),
                SensorValue::Altitude(56),
            ]
        );
    }

    #[test]
    fn bme280_also_reports_humidity() {
        assert_eq!(
            sample(0x76, 0x60, Chip::Bme280).unwrap(),
            [
                SensorValue::Temperature(250),
                SensorValue::RelativeHumidity(102),
                SensorValue::BarometricPressure(10065),
                SensorValue::Altitude(56),
            ]
        );
    }

    #[test]
    fn another_chip_is_not_taken_for_this_one() {
        assert!(sample(0x76, 0x58, Chip::Bme280).is_none());
        assert!(sample(0x76, 0x61, Chip::Bmp280).is_none()); // a BME680
    }

    #[test]
    fn altitude_matches_the_maths_library() {
        // From pow() in double precision, as the official firmware computes it.
        for (hpa, metres) in [
            (1013.25, 0.0),
            (900.0, 988.6726551640043),
            (500.0, 5575.3469997545),
            (1050.0, -301.5719561189001),
        ] {
            let got = altitude(hpa).unwrap();
            assert!((got - metres).abs() < 1e-6, "{hpa}: {got}");
        }
        assert!(altitude(0.0).is_none());
        assert!(altitude(f32::NAN).is_none());
    }

    #[test]
    fn nonsense_calibration_does_not_panic() {
        for fill in [0x00, 0x7f, 0x80, 0xff] {
            let calibration = Calibration::parse(&[fill; 26], Some(&[fill; 7]));
            for adc in [0, 1, 0x7ffff, 0xfffff] {
                let t_fine = calibration.t_fine(adc);
                let _ = calibration.pressure(t_fine, adc);
                let _ = calibration.humidity(t_fine, adc & 0xffff);
            }
        }
    }
}
