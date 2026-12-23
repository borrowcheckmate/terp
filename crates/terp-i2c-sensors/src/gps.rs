//! The RAK12500 GPS, a u-blox receiver spoken to in its UBX protocol over I²C.
//!
//! It shares address 0x42 with the INA3221, so only an answer in UBX makes it a
//! GPS. A position is taken from `NAV-PVT` when the receiver says its fix is
//! good, and kept when the fix goes, as the official firmware does.
use embedded_hal_async::{delay::DelayNs, i2c::I2c};
use terp_repeater::platform::sensors::GpsStatus;

const ADDRESS: u8 = 0x42;
/// How many bytes wait to be read, in two registers.
const AVAILABLE: u8 = 0xfd;
/// Reading this register takes bytes out of the receiver's queue.
const STREAM: u8 = 0xff;
/// Waits of 20 ms for an answer.
const WAITS: u8 = 15;
/// Reads for one answer, enough to get past a full 4 KiB queue.
const READS: u8 = 200;
const CHUNK: usize = 32;

/// `NAV-PVT`, the longest message read.
const PAYLOAD: usize = 92;
const SYNC: [u8; 2] = [0xb5, 0x62];
const NAV_PVT: [u8; 2] = [0x01, 0x07];
const ACK: [u8; 2] = [0x05, 0x01];
const CFG_PRT: [u8; 2] = [0x06, 0x00];
const CFG_RST: [u8; 2] = [0x06, 0x04];
/// The I²C port talks UBX both ways and no NMEA, which would fill the queue.
const PORT: [u8; 20] = [
    0,
    0,
    0,
    0,
    ADDRESS << 1,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    1,
    0,
    1,
    0,
    0,
    0,
    0,
    0,
];
/// Hot start, then stop or start the satellite receiver. It goes on listening
/// on I²C while stopped.
const STOP: [u8; 4] = [0, 0, 0x08, 0];
const START: [u8; 4] = [0, 0, 0x09, 0];

/// The receiver and what it last said.
#[derive(Default)]
pub(crate) struct Gps {
    /// `None` until it has been looked for.
    found: Option<bool>,
    on: bool,
    /// Latitude and longitude in 0.0001°, height above the ellipsoid in 0.01 m,
    /// which is the height the official firmware reports.
    position: Option<[i32; 3]>,
    /// Of the last answer, when it had a fix.
    satellites: Option<u8>,
}

impl Gps {
    pub(crate) fn status(&self) -> Option<GpsStatus> {
        (self.found == Some(true)).then_some(GpsStatus {
            satellites: self.satellites,
        })
    }

    pub(crate) async fn set<I: I2c, D: DelayNs>(&mut self, i2c: &mut I, delay: &mut D, on: bool) {
        self.on = on;
        if !on {
            self.position = None;
            self.satellites = None;
        }
        if !self.look(i2c, delay).await {
            return;
        }
        // Not acknowledged by the receiver.
        let _ = send(i2c, CFG_RST, if on { &START } else { &STOP }).await;
    }

    /// The position to report, if it is on and has had a fix.
    pub(crate) async fn sample<I: I2c, D: DelayNs>(
        &mut self,
        i2c: &mut I,
        delay: &mut D,
    ) -> Option<[i32; 3]> {
        // Also finishes a search that the sample timeout cut short.
        if !self.look(i2c, delay).await || !self.on {
            return None;
        }
        self.satellites = None;
        if send(i2c, NAV_PVT, &[]).await.is_ok()
            && let Some(pvt) = receive(i2c, delay, NAV_PVT, PAYLOAD).await
            // gnssFixOK
            && pvt[21] & 1 != 0
        {
            let field =
                |at: usize| i32::from_le_bytes([pvt[at], pvt[at + 1], pvt[at + 2], pvt[at + 3]]);
            // 1e-7° to 0.0001°, millimetres to 0.01 m.
            self.position = Some([field(28) / 1000, field(24) / 1000, field(32) / 10]);
            self.satellites = Some(pvt[23]);
        }
        self.position
    }

    async fn look<I: I2c, D: DelayNs>(&mut self, i2c: &mut I, delay: &mut D) -> bool {
        if let Some(found) = self.found {
            return found;
        }
        let found = detect(i2c, delay).await;
        self.found = Some(found);
        found
    }
}

async fn detect<I: I2c, D: DelayNs>(i2c: &mut I, delay: &mut D) -> bool {
    // An INA3221 names its maker here; don't write UBX into its registers.
    let mut maker = [0; 2];
    if i2c.write_read(ADDRESS, &[0xfe], &mut maker).await.is_err() || maker == *b"TI" {
        return false;
    }
    // Twice, as the first can arrive while the receiver is still starting.
    for _ in 0..2 {
        if send(i2c, CFG_PRT, &PORT).await.is_err() {
            return false;
        }
        if let Some(answer) = receive(i2c, delay, ACK, 2).await
            && answer[..2] == CFG_PRT
        {
            return true;
        }
    }
    false
}

/// The 8-bit Fletcher checksum over class, id, length and payload.
fn checksum(bytes: &[u8]) -> [u8; 2] {
    let mut sum = [0_u8; 2];
    for &byte in bytes {
        sum[0] = sum[0].wrapping_add(byte);
        sum[1] = sum[1].wrapping_add(sum[0]);
    }
    sum
}

/// Sends a message with at most 20 bytes of payload.
async fn send<I: I2c>(i2c: &mut I, message: [u8; 2], payload: &[u8]) -> Result<(), I::Error> {
    let mut frame = [0; PORT.len() + 8];
    let end = 6 + payload.len();
    frame[..2].copy_from_slice(&SYNC);
    frame[2..4].copy_from_slice(&message);
    frame[4] = payload.len() as u8;
    frame[6..end].copy_from_slice(payload);
    let sum = checksum(&frame[2..end]);
    frame[end..end + 2].copy_from_slice(&sum);
    i2c.write(ADDRESS, &frame[..end + 2]).await
}

/// Reads until a sound message of this kind and length, skipping anything else.
/// Gives up after a while.
async fn receive<I: I2c, D: DelayNs>(
    i2c: &mut I,
    delay: &mut D,
    message: [u8; 2],
    length: usize,
) -> Option<[u8; PAYLOAD]> {
    let mut frame = Frame::default();
    let (mut waits, mut reads) = (0, 0);
    while waits < WAITS && reads < READS {
        let mut count = [0; 2];
        i2c.write_read(ADDRESS, &[AVAILABLE], &mut count)
            .await
            .ok()?;
        let count = u16::from_be_bytes(count);
        if count == 0 || count == u16::MAX {
            waits += 1;
            delay.delay_ms(20).await;
            continue;
        }
        reads += 1;
        let mut chunk = [0; CHUNK];
        let chunk = &mut chunk[..usize::from(count).min(CHUNK)];
        i2c.write_read(ADDRESS, &[STREAM], chunk).await.ok()?;
        for &byte in chunk.iter() {
            if frame.push(byte) == Some((message, length)) {
                let mut payload = [0; PAYLOAD];
                payload.copy_from_slice(&frame.bytes[4..4 + PAYLOAD]);
                return Some(payload);
            }
        }
    }
    None
}

/// One UBX message being received: class, id, length, payload and checksum.
struct Frame {
    bytes: [u8; PAYLOAD + 6],
    /// Bytes seen, sync characters included.
    len: usize,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            bytes: [0; PAYLOAD + 6],
            len: 0,
        }
    }
}

impl Frame {
    /// The kind and payload length of a message that this byte completes.
    fn push(&mut self, byte: u8) -> Option<([u8; 2], usize)> {
        if self.len < SYNC.len() {
            self.len = if byte == SYNC[self.len] {
                self.len + 1
            } else {
                usize::from(byte == SYNC[0])
            };
            return None;
        }
        self.bytes[self.len - 2] = byte;
        self.len += 1;
        if self.len < 6 {
            return None;
        }
        let length = usize::from(u16::from_le_bytes([self.bytes[2], self.bytes[3]]));
        if length > PAYLOAD {
            self.len = 0;
            return None;
        }
        if self.len < length + 8 {
            return None;
        }
        self.len = 0;
        let end = 4 + length;
        (checksum(&self.bytes[..end]) == self.bytes[end..end + 2])
            .then_some(([self.bytes[0], self.bytes[1]], length))
    }
}

#[cfg(test)]
mod tests;
