//! A GPS on a serial port, such as the RAK12501, that sends NMEA by itself.
//!
//! It is only listened to for a moment at each sample. A position is taken from
//! a `GGA` sentence with a fix, and kept when the fix goes, as the official
//! firmware does. Its height is the one above sea level.
use embassy_futures::{select::select, yield_now};
use embedded_hal_async::delay::DelayNs;
use embedded_io_async::Read;
use terp_repeater::platform::sensors::{
    CHANNEL_SELF, GpsStatus, SensorReadings, SensorValue, Sensors,
};

/// Receivers send everything once a second. The repeater stops a batch of
/// sensors after two.
const LISTEN_MS: u32 = 1_300;
/// How often to look for a receiver, as it can still be starting.
const LOOKS: u8 = 3;
/// An empty slot leaves the line floating, which can give errors without end.
const MAX_ERRORS: u8 = 50;
const CHUNK: usize = 32;
/// The standard allows 82; the official firmware 100.
const SENTENCE: usize = 100;

/// Listens for a GPS receiver on `serial`, at the rate that is set there.
pub struct SerialGps<R, D> {
    serial: R,
    delay: D,
    found: bool,
    looks: u8,
    on: bool,
    /// Latitude and longitude in 0.0001°, height in 0.01 m.
    position: Option<[i32; 3]>,
    satellites: Option<u8>,
}

impl<R: Read, D: DelayNs> SerialGps<R, D> {
    /// Takes the port; nothing is read until the GPS is set on or off.
    pub fn new(serial: R, delay: D) -> Self {
        Self {
            serial,
            delay,
            found: false,
            looks: 0,
            on: false,
            position: None,
            satellites: None,
        }
    }

    /// Looks for a receiver, if that is still to be done.
    async fn look(&mut self) {
        if !self.found && self.looks < LOOKS {
            self.looks += 1;
            self.found = listen(&mut self.serial, &mut self.delay, |_| Some(()))
                .await
                .is_some();
        }
    }
}

impl<R: Read, D: DelayNs> Sensors for SerialGps<R, D> {
    async fn set_gps(&mut self, on: bool) {
        // The receiver itself goes on: only its power could stop it, which it
        // shares with the other slots.
        self.on = on;
        if !on {
            self.position = None;
            self.satellites = None;
        }
        self.look().await;
    }

    fn gps(&self) -> Option<GpsStatus> {
        self.found.then_some(GpsStatus {
            satellites: self.satellites,
        })
    }

    async fn sample(&mut self, readings: &mut SensorReadings) {
        self.look().await;
        if !self.found || !self.on {
            return;
        }
        self.satellites = None;
        if let Some(Some((position, satellites))) =
            listen(&mut self.serial, &mut self.delay, gga).await
        {
            self.position = Some(position);
            self.satellites = Some(satellites);
        }
        if let Some(position) = self.position {
            readings.push(CHANNEL_SELF, SensorValue::Gps(position));
        }
    }
}

/// The first answer that `parse` gives for a sound sentence, within a moment.
async fn listen<R: Read, D: DelayNs, T>(
    serial: &mut R,
    delay: &mut D,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    let mut answer = None;
    let read = async {
        let mut line = Line::default();
        let mut errors = 0;
        while errors < MAX_ERRORS {
            let mut chunk = [0; CHUNK];
            let Ok(count @ 1..) = serial.read(&mut chunk).await else {
                errors += 1;
                yield_now().await;
                continue;
            };
            for &byte in chunk.iter().take(count) {
                answer = line.push(byte).and_then(&parse);
                if answer.is_some() {
                    return;
                }
            }
        }
    };
    select(read, delay.delay_ms(LISTEN_MS)).await;
    answer
}

/// A sentence being received.
struct Line {
    bytes: [u8; SENTENCE],
    /// `None` until a `$`.
    len: Option<usize>,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            bytes: [0; SENTENCE],
            len: None,
        }
    }
}

impl Line {
    /// The text between `$` and `*` of a sentence that this byte ends.
    fn push(&mut self, byte: u8) -> Option<&[u8]> {
        if byte == b'$' {
            self.len = Some(0);
            return None;
        }
        let len = self.len?;
        if !matches!(byte, b'\r' | b'\n') {
            self.len = self.bytes.get_mut(len).map(|slot| {
                *slot = byte;
                len + 1
            });
            return None;
        }
        self.len = None;
        let [text @ .., b'*', high, low] = &self.bytes[..len] else {
            return None;
        };
        let digit = |byte: u8| char::from(byte).to_digit(16);
        let expected = digit(*high)? << 4 | digit(*low)?;
        let sum = text.iter().fold(0, |sum, byte| sum ^ byte);
        (u32::from(sum) == expected).then_some(text)
    }
}

/// The position and number of satellites in a `GGA` sentence. `None` for any
/// other sentence, `Some(None)` for one without a fix.
fn gga(text: &[u8]) -> Option<Option<([i32; 3], u8)>> {
    let mut fields = text.split(|&byte| byte == b',');
    // Two letters for the satellites used, then the type.
    if fields.next()?.get(2..) != Some(b"GGA") {
        return None;
    }
    Some(fix(fields))
}

fn fix<'a>(mut fields: impl Iterator<Item = &'a [u8]>) -> Option<([i32; 3], u8)> {
    let _time = fields.next()?;
    let latitude = degrees(fields.next()?, fields.next()?, [b"N", b"S"])?;
    let longitude = degrees(fields.next()?, fields.next()?, [b"E", b"W"])?;
    // Not 6 to 8: estimated, typed in or simulated.
    if !matches!(fields.next()?, [b'1'..=b'5']) {
        return None;
    }
    let satellites = u8::try_from(decimal(fields.next()?, 0)?).ok()?;
    let _precision = fields.next()?;
    let height = i32::try_from(decimal(fields.next()?, 2)?).ok()?;
    (satellites > 0).then_some(([latitude, longitude, height], satellites))
}

/// `dddmm.mmmm` and the side of the equator or meridian, in 0.0001°.
fn degrees(value: &[u8], side: &[u8], sides: [&[u8]; 2]) -> Option<i32> {
    let value = decimal(value, 5)?;
    let (whole, minutes) = (value / 10_000_000, value % 10_000_000);
    let size = i32::try_from(whole * 10_000 + minutes / 600).ok()?;
    match sides.iter().position(|&name| name == side)? {
        0 => Some(size),
        _ => Some(-size),
    }
}

/// A decimal number times ten to the power `places`, the rest cut off.
fn decimal(text: &[u8], places: usize) -> Option<i64> {
    let (negative, digits) = match text {
        [b'-', rest @ ..] => (true, rest),
        _ => (false, text),
    };
    let point = digits.iter().position(|&byte| byte == b'.');
    let whole = &digits[..point.unwrap_or(digits.len())];
    let rest = point.map_or(&[][..], |point| &digits[point + 1..]);
    // Few enough to never overflow.
    if whole.is_empty() || whole.len() > 9 {
        return None;
    }
    let mut value = 0;
    let padded = rest.iter().chain(core::iter::repeat(&b'0')).take(places);
    for &byte in whole.iter().chain(padded) {
        value = value * 10 + i64::from(char::from(byte).to_digit(10)?);
    }
    Some(if negative { -value } else { value })
}

#[cfg(test)]
mod tests;
