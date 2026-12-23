//! Bosch BME680 (RAK1906): temperature, humidity, pressure and altitude, with
//! the integer compensation of the datasheet.
//!
//! The gas sensor and its heater stay off: the official RAK4631 firmware
//! reports an air quality index at this place, which only Bosch's closed BSEC
//! library can compute.
use super::{bosch, humidity, pressure, temperature};
use embedded_hal_async::{delay::DelayNs, i2c::I2c};
use terp_repeater::platform::sensors::{SensorReadings, SensorValue};

const CHIP_ID: u8 = 0xd0;
const ID: u8 = 0x61;
const RESET: u8 = 0xe0;
const CTRL_GAS_1: u8 = 0x71;
const CTRL_HUM: u8 = 0x72;
const CTRL_MEAS: u8 = 0x74;
const CONFIG: u8 = 0x75;
const STATUS: u8 = 0x1d;
const DATA: u8 = 0x1f;
const CALIBRATION: [u8; 2] = [0x8a, 0xe1];
/// Temperature ×8 and pressure ×4, as the official firmware's library, forced.
const MEASURE: u8 = 0x8d;
/// Humidity ×2.
const HUMIDITY_OVERSAMPLING: u8 = 0x02;
/// A measurement takes about 30 ms; give up after 100.
const POLLS: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Calibration {
    t: [i32; 3],
    p: [i32; 10],
    h: [i32; 7],
}

impl Calibration {
    /// From the 23 bytes at 0x8a and the 14 at 0xe1.
    fn parse(a: &[u8; 23], b: &[u8; 14]) -> Self {
        let signed = |low: u8, high: u8| i32::from(i16::from_le_bytes([low, high]));
        let unsigned = |low: u8, high: u8| i32::from(u16::from_le_bytes([low, high]));
        let byte = |v: u8| i32::from(v as i8);
        Self {
            t: [unsigned(b[8], b[9]), signed(a[0], a[1]), byte(a[2])],
            p: [
                unsigned(a[4], a[5]),
                signed(a[6], a[7]),
                byte(a[8]),
                signed(a[10], a[11]),
                signed(a[12], a[13]),
                byte(a[15]),
                byte(a[14]),
                signed(a[18], a[19]),
                signed(a[20], a[21]),
                i32::from(a[22]),
            ],
            h: [
                (i32::from(b[2]) << 4) | i32::from(b[1] & 0x0f),
                (i32::from(b[0]) << 4) | i32::from(b[1] >> 4),
                byte(b[3]),
                byte(b[4]),
                byte(b[5]),
                i32::from(b[6]),
                byte(b[7]),
            ],
        }
    }

    // Wrapping, as in the C original: a broken chip's calibration gives
    // nonsense, never a panic.
    fn t_fine(&self, adc: i32) -> i32 {
        let [t1, t2, t3] = self.t;
        let var1 = (adc >> 3) - (t1 << 1);
        let var2 = var1.wrapping_mul(t2) >> 11;
        let var3 = (var1 >> 1).wrapping_mul(var1 >> 1) >> 12;
        var2.wrapping_add(var3.wrapping_mul(t3 << 4) >> 14)
    }

    /// Pascal, or `None` where the datasheet would divide by zero.
    fn pressure(&self, t_fine: i32, adc: i32) -> Option<i32> {
        let [p1, p2, p3, p4, p5, p6, p7, p8, p9, p10] = self.p;
        let var1 = (t_fine >> 1).wrapping_sub(64_000);
        let square = (var1 >> 2).wrapping_mul(var1 >> 2);
        let var2 = (square >> 11).wrapping_mul(p6) >> 2;
        let var2 = var2.wrapping_add(var1.wrapping_mul(p5) << 1);
        let var2 = (var2 >> 2).wrapping_add(p4 << 16);
        let var1 = ((square >> 13).wrapping_mul(p3 << 5) >> 3)
            .wrapping_add(p2.wrapping_mul(var1) >> 1)
            >> 18;
        let var1 = 32_768_i32.wrapping_add(var1).wrapping_mul(p1) >> 15;
        let raw = (1_048_576 - adc).wrapping_sub(var2 >> 12) as u32;
        let raw = raw.wrapping_mul(3125);
        let divisor = var1 as u32;
        let p = if raw >= 1 << 30 {
            raw.checked_div(divisor)?.wrapping_shl(1)
        } else {
            (raw << 1).checked_div(divisor)?
        } as i32;
        let var1 = p9.wrapping_mul((p >> 3).wrapping_mul(p >> 3) >> 13) >> 12;
        let var2 = (p >> 2).wrapping_mul(p8) >> 13;
        let var3 = (p >> 8)
            .wrapping_mul(p >> 8)
            .wrapping_mul(p >> 8)
            .wrapping_mul(p10)
            >> 17;
        let sum = var1
            .wrapping_add(var2)
            .wrapping_add(var3)
            .wrapping_add(p7 << 7);
        Some(p.wrapping_add(sum >> 4))
    }

    /// Thousandths of a percent.
    fn humidity(&self, t_fine: i32, adc: i32) -> i32 {
        let [h1, h2, h3, h4, h5, h6, h7] = self.h;
        let t = t_fine.wrapping_mul(5).wrapping_add(128) >> 8;
        let var1 = (adc - (h1 << 4)).wrapping_sub((t.wrapping_mul(h3) / 100) >> 1);
        let square = t.wrapping_mul(t.wrapping_mul(h5) / 100) >> 6;
        let sum = (t.wrapping_mul(h4) / 100)
            .wrapping_add(square / 100)
            .wrapping_add(1 << 14);
        let var2 = h2.wrapping_mul(sum) >> 10;
        let var3 = var1.wrapping_mul(var2);
        let var4 = (h6 << 7).wrapping_add(t.wrapping_mul(h7) / 100) >> 4;
        let var5 = (var3 >> 14).wrapping_mul(var3 >> 14) >> 10;
        let var6 = var4.wrapping_mul(var5) >> 1;
        let percent = (var3.wrapping_add(var6) >> 10).wrapping_mul(1000) >> 12;
        percent.clamp(0, 100_000)
    }
}

pub(crate) async fn detect<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    address: u8,
) -> Option<Calibration> {
    let mut id = [0];
    i2c.write_read(address, &[CHIP_ID], &mut id).await.ok()?;
    if id[0] != ID {
        return None;
    }
    i2c.write(address, &[RESET, 0xb6]).await.ok()?;
    delay.delay_ms(10).await;
    let (mut a, mut b) = ([0; 23], [0; 14]);
    i2c.write_read(address, &[CALIBRATION[0]], &mut a)
        .await
        .ok()?;
    i2c.write_read(address, &[CALIBRATION[1]], &mut b)
        .await
        .ok()?;
    // No filter: it would average over readings that are minutes apart.
    for setting in [
        [CTRL_GAS_1, 0x00],
        [CONFIG, 0x00],
        [CTRL_HUM, HUMIDITY_OVERSAMPLING],
    ] {
        i2c.write(address, &setting).await.ok()?;
    }
    Some(Calibration::parse(&a, &b))
}

pub(crate) async fn read<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    address: u8,
    calibration: &Calibration,
    channel: u8,
    readings: &mut SensorReadings,
) -> Result<(), I::Error> {
    i2c.write(address, &[CTRL_HUM, HUMIDITY_OVERSAMPLING])
        .await?;
    i2c.write(address, &[CTRL_MEAS, MEASURE]).await?;
    let mut status = [0];
    for _ in 0..POLLS {
        delay.delay_ms(5).await;
        i2c.write_read(address, &[STATUS], &mut status).await?;
        if status[0] & 0x80 != 0 {
            break;
        }
    }
    if status[0] & 0x80 == 0 {
        return Ok(());
    }
    let mut data = [0; 8];
    i2c.write_read(address, &[DATA], &mut data).await?;
    let adc20 = |i: usize| {
        (i32::from(data[i]) << 12) | (i32::from(data[i + 1]) << 4) | (i32::from(data[i + 2]) >> 4)
    };
    let t_fine = calibration.t_fine(adc20(3));
    let celsius = t_fine.wrapping_mul(5).wrapping_add(128) >> 8;
    readings.push(channel, temperature(celsius as f32 / 100.0));
    let adc_humidity = i32::from(u16::from_be_bytes([data[6], data[7]]));
    let percent = calibration.humidity(t_fine, adc_humidity);
    readings.push(channel, humidity(percent as f32 / 1000.0));
    if let Some(pascal) = calibration.pressure(t_fine, adc20(0)) {
        let hpa = pascal as f32 / 100.0;
        readings.push(channel, pressure(hpa));
        if let Some(metres) = bosch::altitude(hpa) {
            readings.push(channel, SensorValue::Altitude(metres as i16));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
