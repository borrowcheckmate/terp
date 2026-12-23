//! I²C environment sensors that the official MeshCore firmware finds at start-up,
//! and a GPS on I²C or a serial port.
//!
//! The sensors are looked for once, at the first sample, in the order of the
//! official sensor table (`EnvironmentSensorManager.cpp`), and each one found
//! takes the next telemetry channel from 2, or more channels where the official
//! firmware gives it more. Values are converted as the
//! official firmware's libraries and Cayenne LPP convert them, so apps show the
//! same numbers. A sensor that is missing or fails is left out; it never stops
//! the repeater.
#![no_std]

use embedded_hal_async::{delay::DelayNs, i2c::I2c};
use terp_repeater::platform::sensors::{
    CHANNEL_SELF, GpsStatus, SensorReadings, SensorValue, Sensors,
};

mod aht;
mod bme680;
mod bmp085;
mod bosch;
mod gps;
mod ina;
mod lps22hb;
mod mlx90614;
mod rak12035;
mod sensirion;
mod serial_gps;
mod vl53l0x;

pub use serial_gps::SerialGps;

/// One of each kind this crate drives.
const MAX_SENSORS: usize = 15;
/// Channel 1 is the node itself.
const FIRST_CHANNEL: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sensor {
    Aht,
    Bme680(u8, bme680::Calibration),
    Bme280(u8, bosch::Calibration),
    Bmp280(u8, bosch::Calibration),
    Shtc3,
    Sht4x,
    Lps22hb,
    Ina3221,
    Ina219(u8),
    Ina260,
    Ina226,
    Mlx90614,
    /// With its stop variable.
    Vl53l0x(u8),
    Bmp085(bmp085::Calibration),
    Rak12035,
}

impl Sensor {
    /// How many telemetry channels it takes.
    fn channels(&self) -> u8 {
        match self {
            Self::Ina3221 => ina::INA3221_CHANNELS,
            Self::Mlx90614 => 2,
            _ => 1,
        }
    }
}

/// The sensors found on one I²C bus.
pub struct I2cSensors<I2C, D> {
    i2c: I2C,
    delay: D,
    found: Option<[Option<Sensor>; MAX_SENSORS]>,
    gps: Option<gps::Gps>,
}

impl<I2C: I2c, D: DelayNs> I2cSensors<I2C, D> {
    /// Takes the bus; nothing is sent until the first sample.
    pub fn new(i2c: I2C, delay: D) -> Self {
        Self {
            i2c,
            delay,
            found: None,
            gps: None,
        }
    }

    /// Also looks for a RAK12500 GPS, and reports its position on channel 1
    /// while [`Sensors::set_gps`] has it on.
    pub fn with_gps(mut self) -> Self {
        self.gps = Some(gps::Gps::default());
        self
    }

    async fn detect(&mut self) -> [Option<Sensor>; MAX_SENSORS] {
        let (i2c, delay) = (&mut self.i2c, &mut self.delay);
        let mut candidates: [Option<Sensor>; MAX_SENSORS] = [None; MAX_SENSORS];
        let mut free = candidates.iter_mut();
        // There is a slot for every kind.
        let mut add = |sensor| {
            if let Some(slot) = free.next() {
                *slot = Some(sensor);
            }
        };
        if aht::detect(i2c, delay).await {
            add(Sensor::Aht);
        }
        for address in bosch::ADDRESSES {
            if let Some(calibration) = bme680::detect(i2c, delay, address).await {
                add(Sensor::Bme680(address, calibration));
                break;
            }
        }
        for address in bosch::ADDRESSES {
            if let Some(calibration) = bosch::detect(i2c, delay, address, bosch::Chip::Bme280).await
            {
                add(Sensor::Bme280(address, calibration));
                break;
            }
        }
        for address in bosch::ADDRESSES {
            if let Some(calibration) = bosch::detect(i2c, delay, address, bosch::Chip::Bmp280).await
            {
                add(Sensor::Bmp280(address, calibration));
                break;
            }
        }
        if sensirion::detect_shtc3(i2c, delay).await {
            add(Sensor::Shtc3);
        }
        if sensirion::detect_sht4x(i2c, delay).await {
            add(Sensor::Sht4x);
        }
        if lps22hb::detect(i2c).await {
            add(Sensor::Lps22hb);
        }
        if ina::detect_ina3221(i2c, delay).await {
            add(Sensor::Ina3221);
        }
        for address in ina::INA219 {
            if ina::detect_ina219(i2c, delay, address).await {
                add(Sensor::Ina219(address));
                break;
            }
        }
        if ina::detect_ina260(i2c, delay).await {
            add(Sensor::Ina260);
        }
        if ina::detect_ina226(i2c, delay).await {
            add(Sensor::Ina226);
        }
        if mlx90614::detect(i2c).await {
            add(Sensor::Mlx90614);
        }
        if let Some(stop) = vl53l0x::detect(i2c, delay).await {
            add(Sensor::Vl53l0x(stop));
        }
        if let Some(calibration) = bmp085::detect(i2c).await {
            add(Sensor::Bmp085(calibration));
        }
        if rak12035::detect(i2c, delay).await {
            add(Sensor::Rak12035);
        }
        candidates
    }

    async fn read(
        &mut self,
        sensor: Sensor,
        channel: u8,
        readings: &mut SensorReadings,
    ) -> Result<(), I2C::Error> {
        let (i2c, delay) = (&mut self.i2c, &mut self.delay);
        match sensor {
            Sensor::Aht => aht::read(i2c, delay, channel, readings).await,
            Sensor::Bme680(address, calibration) => {
                bme680::read(i2c, delay, address, &calibration, channel, readings).await
            }
            Sensor::Bme280(address, calibration) | Sensor::Bmp280(address, calibration) => {
                bosch::read(i2c, delay, address, &calibration, channel, readings).await
            }
            Sensor::Shtc3 => sensirion::read_shtc3(i2c, delay, channel, readings).await,
            Sensor::Sht4x => sensirion::read_sht4x(i2c, delay, channel, readings).await,
            Sensor::Lps22hb => lps22hb::read(i2c, delay, channel, readings).await,
            Sensor::Ina3221 => ina::read_ina3221(i2c, channel, readings).await,
            Sensor::Ina219(address) => ina::read_ina219(i2c, address, channel, readings).await,
            Sensor::Ina260 => ina::read_ina260(i2c, channel, readings).await,
            Sensor::Ina226 => ina::read_ina226(i2c, channel, readings).await,
            Sensor::Mlx90614 => mlx90614::read(i2c, channel, readings).await,
            Sensor::Vl53l0x(stop) => vl53l0x::read(i2c, delay, stop, channel, readings).await,
            Sensor::Bmp085(calibration) => {
                bmp085::read(i2c, delay, &calibration, channel, readings).await
            }
            Sensor::Rak12035 => rak12035::read(i2c, delay, channel, readings).await,
        }
    }
}

impl<I2C: I2c, D: DelayNs> Sensors for I2cSensors<I2C, D> {
    async fn set_gps(&mut self, on: bool) {
        if let Some(gps) = &mut self.gps {
            gps.set(&mut self.i2c, &mut self.delay, on).await;
        }
    }

    fn gps(&self) -> Option<GpsStatus> {
        self.gps.as_ref().and_then(gps::Gps::status)
    }

    async fn sample(&mut self, readings: &mut SensorReadings) {
        // First, so that many sensors can't crowd the position out.
        if let Some(gps) = &mut self.gps
            && let Some(position) = gps.sample(&mut self.i2c, &mut self.delay).await
        {
            readings.push(CHANNEL_SELF, SensorValue::Gps(position));
        }
        // Detection that was cancelled by the sample timeout starts over next time.
        let found = match self.found {
            Some(found) => found,
            None => {
                let found = self.detect().await;
                self.found = Some(found);
                found
            }
        };
        let mut channel = FIRST_CHANNEL;
        for sensor in found.into_iter().flatten() {
            // A failed read keeps its channel, as in the official firmware.
            let _ = self.read(sensor, channel, readings).await;
            channel += sensor.channels();
        }
    }
}

// Cayenne LPP's float encoder multiplies and truncates toward zero; `as` does the same.
fn temperature(celsius: f32) -> SensorValue {
    SensorValue::Temperature((celsius * 10.0) as i16)
}

fn humidity(percent: f32) -> SensorValue {
    SensorValue::RelativeHumidity((percent * 2.0).clamp(0.0, 200.0) as u8)
}

fn pressure(hpa: f32) -> SensorValue {
    SensorValue::BarometricPressure((hpa * 10.0) as u16)
}

#[cfg(test)]
mod mock;

#[cfg(test)]
mod tests;
