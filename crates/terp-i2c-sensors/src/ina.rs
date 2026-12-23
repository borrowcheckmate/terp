//! TI power monitors INA3221, INA219, INA260 and INA226, set up and scaled as
//! the libraries of the official firmware do.
//!
//! All have 16-bit registers, most significant byte first. Cayenne LPP has
//! voltage, current and power unsigned, so a current that flows the other way
//! is reported without its sign, as the official firmware does.
use embedded_hal_async::{delay::DelayNs, i2c::I2c};
use terp_repeater::platform::sensors::{SensorReadings, SensorValue};

const CONFIG: u8 = 0x00;
const RESET: u16 = 0x8000;
const MANUFACTURER: u8 = 0xfe;
const DIE: u8 = 0xff;
const TEXAS_INSTRUMENTS: u16 = 0x5449;

pub(crate) const INA3221: u8 = 0x42;
/// The official firmware takes the second address when the first is empty.
pub(crate) const INA219: [u8; 2] = [0x40, 0x41];
pub(crate) const INA260: u8 = 0x41;
pub(crate) const INA226: u8 = 0x44;

/// Hardware channels of the INA3221; each takes a telemetry channel.
pub(crate) const INA3221_CHANNELS: u8 = 3;
/// All channels, continuous shunt and bus: the value after a reset.
const INA3221_CONFIG: u16 = 0x7127;
/// 32 V, 320 mV, 12 bits, continuous: the value after a reset.
const INA219_CONFIG: u16 = 0x399f;
/// 100 µA per bit with the 0.1 Ω shunt.
const INA219_CALIBRATION: u16 = 4096;
/// 50 µA per bit with a 0.1 Ω shunt and 0.8 A at most.
const INA226_CALIBRATION: u16 = 1024;

async fn get<I: I2c>(i2c: &mut I, address: u8, register: u8) -> Result<u16, I::Error> {
    let mut bytes = [0; 2];
    i2c.write_read(address, &[register], &mut bytes).await?;
    Ok(u16::from_be_bytes(bytes))
}

async fn set<I: I2c>(i2c: &mut I, address: u8, register: u8, value: u16) -> Result<(), I::Error> {
    let [high, low] = value.to_be_bytes();
    i2c.write(address, &[register, high, low]).await
}

async fn is_ti<I: I2c>(i2c: &mut I, address: u8, die: u16, mask: u16) -> Result<bool, I::Error> {
    Ok(get(i2c, address, MANUFACTURER).await? == TEXAS_INSTRUMENTS
        && get(i2c, address, DIE).await? & mask == die)
}

async fn reset<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    address: u8,
) -> Result<(), I::Error> {
    set(i2c, address, CONFIG, RESET).await?;
    // The first conversion of every channel is done by then.
    delay.delay_ms(10).await;
    Ok(())
}

pub(crate) async fn detect_ina3221<I: I2c, D: DelayNs>(i2c: &mut I, delay: &mut D) -> bool {
    async {
        if !is_ti(i2c, INA3221, 0x3220, 0xffff).await? {
            return Ok(false);
        }
        reset(i2c, delay, INA3221).await?;
        Ok::<_, I::Error>(get(i2c, INA3221, CONFIG).await? == INA3221_CONFIG)
    }
    .await
    .unwrap_or(false)
}

/// The INA219 has no id: it is what is not another TI chip and has the
/// INA219's configuration after a reset.
pub(crate) async fn detect_ina219<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    address: u8,
) -> bool {
    async {
        if get(i2c, address, MANUFACTURER).await? == TEXAS_INSTRUMENTS {
            return Ok(false);
        }
        reset(i2c, delay, address).await?;
        Ok::<_, I::Error>(get(i2c, address, CONFIG).await? == INA219_CONFIG)
    }
    .await
    .unwrap_or(false)
}

pub(crate) async fn detect_ina260<I: I2c, D: DelayNs>(i2c: &mut I, delay: &mut D) -> bool {
    async {
        // The low four bits of the die id are the revision.
        if !is_ti(i2c, INA260, 0x2270, 0xfff0).await? {
            return Ok(false);
        }
        reset(i2c, delay, INA260).await?;
        Ok::<_, I::Error>(true)
    }
    .await
    .unwrap_or(false)
}

pub(crate) async fn detect_ina226<I: I2c, D: DelayNs>(i2c: &mut I, delay: &mut D) -> bool {
    async {
        if !is_ti(i2c, INA226, 0x2260, 0xffff).await? {
            return Ok(false);
        }
        reset(i2c, delay, INA226).await?;
        Ok::<_, I::Error>(true)
    }
    .await
    .unwrap_or(false)
}

fn push(readings: &mut SensorReadings, channel: u8, volts: f32, amps: f32, watts: f32) {
    // `as` truncates toward zero, as Cayenne LPP does.
    readings.push(channel, SensorValue::Voltage((volts.abs() * 100.0) as u16));
    readings.push(channel, SensorValue::Current((amps.abs() * 1000.0) as u16));
    readings.push(channel, SensorValue::Power(watts.abs() as u16));
}

/// Three telemetry channels from `channel` on.
pub(crate) async fn read_ina3221<I: I2c>(
    i2c: &mut I,
    channel: u8,
    readings: &mut SensorReadings,
) -> Result<(), I::Error> {
    for n in 0..INA3221_CHANNELS {
        // Both registers hold their value in the upper 13 bits.
        let shunt = get(i2c, INA3221, 1 + 2 * n).await? as i16 >> 3;
        let bus = get(i2c, INA3221, 2 + 2 * n).await? as i16 >> 3;
        let volts = (f64::from(bus) * 8e-3) as f32;
        let amps = (f64::from(shunt) * 40e-6) as f32 / 0.1;
        push(readings, channel + n, volts, amps, volts * amps);
    }
    Ok(())
}

pub(crate) async fn read_ina219<I: I2c>(
    i2c: &mut I,
    address: u8,
    channel: u8,
    readings: &mut SensorReadings,
) -> Result<(), I::Error> {
    // Again each time, in case the chip lost its power.
    set(i2c, address, 0x05, INA219_CALIBRATION).await?;
    let bus = (get(i2c, address, 0x02).await? >> 3) * 4; // mV
    let power = get(i2c, address, 0x03).await? as i16; // 2 mW per bit
    let current = get(i2c, address, 0x04).await? as i16; // 0.1 mA per bit
    push(
        readings,
        channel,
        f32::from(bus) / 1000.0,
        f32::from(current) / 10.0 / 1000.0,
        f32::from(power) * 2.0 / 1000.0,
    );
    Ok(())
}

pub(crate) async fn read_ina260<I: I2c>(
    i2c: &mut I,
    channel: u8,
    readings: &mut SensorReadings,
) -> Result<(), I::Error> {
    let current = get(i2c, INA260, 0x01).await? as i16; // 1.25 mA per bit
    let bus = get(i2c, INA260, 0x02).await?; // 1.25 mV per bit
    let power = get(i2c, INA260, 0x03).await?; // 10 mW per bit
    push(
        readings,
        channel,
        f32::from(bus) * 1.25 / 1000.0,
        f32::from(current) * 1.25 / 1000.0,
        f32::from(power) * 10.0 / 1000.0,
    );
    Ok(())
}

pub(crate) async fn read_ina226<I: I2c>(
    i2c: &mut I,
    channel: u8,
    readings: &mut SensorReadings,
) -> Result<(), I::Error> {
    // Lost with the power, and current and power are zero without it.
    set(i2c, INA226, 0x05, INA226_CALIBRATION).await?;
    let bus = get(i2c, INA226, 0x02).await?; // 1.25 mV per bit
    let power = get(i2c, INA226, 0x03).await?; // 1.25 mW per bit
    let current = get(i2c, INA226, 0x04).await? as i16; // 50 µA per bit
    push(
        readings,
        channel,
        f32::from(bus) * 1.25e-3,
        f32::from(current) * 50e-6,
        f32::from(power) * 1.25e-3,
    );
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
