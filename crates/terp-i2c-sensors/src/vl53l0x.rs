//! ST VL53L0X time-of-flight distance sensor, in single-shot ranging.
//!
//! The datasheet has no register map: the start-up sequence and its values are
//! those of ST's API, as Pololu's compact port of it orders them (see
//! `LICENSE-ST` in this crate).
use embedded_hal_async::{delay::DelayNs, i2c::I2c};
use terp_repeater::platform::sensors::{SensorReadings, SensorValue};

mod tuning;

const ADDRESS: u8 = 0x29;
const MODEL_ID: u8 = 0xc0;
const REVISION_ID: u8 = 0xc2;
const SYSRANGE_START: u8 = 0x00;
const SEQUENCE_CONFIG: u8 = 0x01;
const INTERRUPT_CONFIG: u8 = 0x0a;
const INTERRUPT_CLEAR: u8 = 0x0b;
const INTERRUPT_STATUS: u8 = 0x13;
const RANGE_STATUS: u8 = 0x14;
const RANGE: u8 = 0x1e;
const MSRC_CONFIG: u8 = 0x60;
const GPIO_ACTIVE_HIGH: u8 = 0x84;
const SPAD_MAP: u8 = 0xb0;
const SPAD_START: u8 = 0xb6;
/// 5 ms apart: a measurement takes about 33 ms.
const POLLS: usize = 40;

async fn get<I: I2c>(i2c: &mut I, register: u8) -> Result<u8, I::Error> {
    let mut value = [0];
    i2c.write_read(ADDRESS, &[register], &mut value).await?;
    Ok(value[0])
}

async fn set<I: I2c>(i2c: &mut I, register: u8, value: u8) -> Result<(), I::Error> {
    i2c.write(ADDRESS, &[register, value]).await
}

async fn write_all<I: I2c>(i2c: &mut I, settings: &[(u8, u8)]) -> Result<(), I::Error> {
    for (register, value) in settings {
        set(i2c, *register, *value).await?;
    }
    Ok(())
}

/// Whether `register & mask` became non-zero, or zero with `clear`, in time.
async fn wait<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    register: u8,
    mask: u8,
    clear: bool,
) -> Result<bool, I::Error> {
    for _ in 0..POLLS {
        if (get(i2c, register).await? & mask == 0) == clear {
            return Ok(true);
        }
        delay.delay_ms(5).await;
    }
    Ok(false)
}

/// Turns on the reference SPADs that the factory measured.
async fn set_reference_spads<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
) -> Result<bool, I::Error> {
    write_all(
        i2c,
        &[(0x80, 0x01), (0xff, 0x01), (0x00, 0x00), (0xff, 0x06)],
    )
    .await?;
    let value = get(i2c, 0x83).await?;
    set(i2c, 0x83, value | 0x04).await?;
    write_all(
        i2c,
        &[
            (0xff, 0x07),
            (0x81, 0x01),
            (0x80, 0x01),
            (0x94, 0x6b),
            (0x83, 0x00),
        ],
    )
    .await?;
    if !wait(i2c, delay, 0x83, 0xff, false).await? {
        return Ok(false);
    }
    set(i2c, 0x83, 0x01).await?;
    let spads = get(i2c, 0x92).await?;
    write_all(i2c, &[(0x81, 0x00), (0xff, 0x06)]).await?;
    let value = get(i2c, 0x83).await?;
    set(i2c, 0x83, value & !0x04).await?;
    write_all(
        i2c,
        &[(0xff, 0x01), (0x00, 0x01), (0xff, 0x00), (0x80, 0x00)],
    )
    .await?;

    let mut map = [0; 7];
    map[0] = SPAD_MAP;
    i2c.write_read(ADDRESS, &[SPAD_MAP], &mut map[1..]).await?;
    write_all(
        i2c,
        &[
            (0xff, 0x01),
            (0x4f, 0x00),
            (0x4e, 0x2c),
            (0xff, 0x00),
            (SPAD_START, 0xb4),
        ],
    )
    .await?;
    // The twelfth is the first SPAD with an aperture.
    let first = if spads & 0x80 != 0 { 12 } else { 0 };
    let mut enabled = 0;
    for spad in 0..48 {
        let (byte, bit) = (1 + spad / 8, 1 << (spad % 8));
        if spad < first || enabled == spads & 0x7f {
            map[byte] &= !bit;
        } else if map[byte] & bit != 0 {
            enabled += 1;
        }
    }
    i2c.write(ADDRESS, &map).await?;
    Ok(true)
}

async fn calibrate<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    sequence: u8,
    start: u8,
) -> Result<bool, I::Error> {
    set(i2c, SEQUENCE_CONFIG, sequence).await?;
    set(i2c, SYSRANGE_START, start).await?;
    if !wait(i2c, delay, INTERRUPT_STATUS, 0x07, false).await? {
        return Ok(false);
    }
    set(i2c, INTERRUPT_CLEAR, 0x01).await?;
    set(i2c, SYSRANGE_START, 0x00).await?;
    Ok(true)
}

/// Returns the stop variable, which every measurement needs.
async fn initialise<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
) -> Result<Option<u8>, I::Error> {
    if get(i2c, MODEL_ID).await? != 0xee || get(i2c, REVISION_ID).await? != 0x10 {
        return Ok(None);
    }
    write_all(
        i2c,
        &[(0x88, 0x00), (0x80, 0x01), (0xff, 0x01), (0x00, 0x00)],
    )
    .await?;
    let stop = get(i2c, 0x91).await?;
    write_all(i2c, &[(0x00, 0x01), (0xff, 0x00), (0x80, 0x00)]).await?;
    // No signal-rate checks in the steps before the final range.
    let msrc = get(i2c, MSRC_CONFIG).await?;
    set(i2c, MSRC_CONFIG, msrc | 0x12).await?;
    set(i2c, SEQUENCE_CONFIG, 0xff).await?;
    if !set_reference_spads(i2c, delay).await? {
        return Ok(None);
    }
    write_all(i2c, &tuning::SETTINGS).await?;
    // An interrupt status for a new sample, active low.
    set(i2c, INTERRUPT_CONFIG, 0x04).await?;
    let gpio = get(i2c, GPIO_ACTIVE_HIGH).await?;
    set(i2c, GPIO_ACTIVE_HIGH, gpio & !0x10).await?;
    set(i2c, INTERRUPT_CLEAR, 0x01).await?;
    // The voltage and phase calibrations.
    if !calibrate(i2c, delay, 0x01, 0x41).await? || !calibrate(i2c, delay, 0x02, 0x01).await? {
        return Ok(None);
    }
    // shortcut: ST stretches the final range into the time of the steps left
    // out here; a reading is a little noisier without. Port its timing budget
    // if that shows.
    set(i2c, SEQUENCE_CONFIG, 0xe8).await?;
    Ok(Some(stop))
}

pub(crate) async fn detect<I: I2c, D: DelayNs>(i2c: &mut I, delay: &mut D) -> Option<u8> {
    initialise(i2c, delay).await.ok().flatten()
}

pub(crate) async fn read<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    stop: u8,
    channel: u8,
    readings: &mut SensorReadings,
) -> Result<(), I::Error> {
    write_all(
        i2c,
        &[
            (0x80, 0x01),
            (0xff, 0x01),
            (0x00, 0x00),
            (0x91, stop),
            (0x00, 0x01),
            (0xff, 0x00),
            (0x80, 0x00),
            (SYSRANGE_START, 0x01),
        ],
    )
    .await?;
    if !wait(i2c, delay, SYSRANGE_START, 0x01, true).await?
        || !wait(i2c, delay, INTERRUPT_STATUS, 0x07, false).await?
    {
        return Ok(());
    }
    let status = (get(i2c, RANGE_STATUS).await? >> 3) & 0x0f;
    let mut range = [0; 2];
    i2c.write_read(ADDRESS, &[RANGE], &mut range).await?;
    set(i2c, INTERRUPT_CLEAR, 0x01).await?;
    // The official firmware reports 0 for a failed phase check, and whatever
    // the chip measured for every other fault.
    let millimetres = match status {
        6 | 9 => 0,
        _ => u16::from_be_bytes(range),
    };
    // Through metres, as Cayenne LPP gets it.
    let metres = f32::from(millimetres) / 1000.0;
    readings.push(channel, SensorValue::Distance((metres * 1000.0) as u32));
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
