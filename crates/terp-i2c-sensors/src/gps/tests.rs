use super::*;
use crate::{
    I2cSensors,
    mock::{Bus, Device, NoDelay, Words},
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc, vec::Vec};
use terp_repeater::platform::sensors::{SensorReadings, SensorValue, Sensors};

extern crate std;

#[derive(Default)]
struct State {
    queue: VecDeque<u8>,
    register: u8,
    /// Payload of the next `NAV-PVT`.
    pvt: Option<[u8; PAYLOAD]>,
    sent: Vec<([u8; 2], Vec<u8>)>,
    /// Bytes queued ahead of each answer.
    noise: Vec<u8>,
}

/// A u-blox receiver on I²C.
#[derive(Clone, Default)]
struct Receiver(Rc<RefCell<State>>);

fn frame(message: [u8; 2], payload: &[u8]) -> Vec<u8> {
    let mut frame = [&SYNC[..], &message, &(payload.len() as u16).to_le_bytes()].concat();
    frame.extend_from_slice(payload);
    let sum = checksum(&frame[2..]);
    frame.extend_from_slice(&sum);
    frame
}

impl Device for Receiver {
    fn write(&mut self, bytes: &[u8]) {
        let mut state = self.0.borrow_mut();
        if let [register] = bytes {
            state.register = *register;
            return;
        }
        let message = [bytes[2], bytes[3]];
        let payload = bytes[6..bytes.len() - 2].to_vec();
        assert_eq!(bytes, frame(message, &payload), "a sound frame");
        state.sent.push((message, payload));
        let answer = match message {
            CFG_PRT => Some(frame(ACK, &CFG_PRT)),
            NAV_PVT => state.pvt.map(|pvt| frame(NAV_PVT, &pvt)),
            _ => None,
        };
        if let Some(answer) = answer {
            let noise = state.noise.clone();
            state.queue.extend(noise);
            state.queue.extend(answer);
        }
    }

    fn read(&mut self, buffer: &mut [u8]) {
        let mut state = self.0.borrow_mut();
        if state.register == AVAILABLE {
            buffer.copy_from_slice(&(state.queue.len() as u16).to_be_bytes());
        } else {
            for byte in buffer {
                *byte = state.queue.pop_front().unwrap_or(0xff);
            }
        }
    }
}

/// Made-up coordinates: 1.2345678° N, 2.3456789° W, 12.34 m.
fn pvt(fix: bool) -> [u8; PAYLOAD] {
    let mut pvt = [0; PAYLOAD];
    pvt[21] = u8::from(fix);
    pvt[23] = 7;
    pvt[24..28].copy_from_slice(&(-23_456_789_i32).to_le_bytes());
    pvt[28..32].copy_from_slice(&12_345_678_i32.to_le_bytes());
    pvt[32..36].copy_from_slice(&12_340_i32.to_le_bytes());
    pvt
}

const POSITION: SensorValue = SensorValue::Gps([12_345, -23_456, 1_234]);

async fn read(sensors: &mut I2cSensors<Bus, NoDelay>) -> Vec<(u8, SensorValue)> {
    let mut readings = SensorReadings::default();
    sensors.sample(&mut readings).await;
    readings.iter().map(|r| (r.channel, r.value)).collect()
}

fn setup() -> (Receiver, Bus, I2cSensors<Bus, NoDelay>) {
    let (receiver, bus) = (Receiver::default(), Bus::default());
    bus.attach(ADDRESS, receiver.clone());
    let sensors = I2cSensors::new(bus.clone(), NoDelay).with_gps();
    (receiver, bus, sensors)
}

#[test]
fn reports_a_fix_and_keeps_it_when_the_fix_or_the_receiver_goes() {
    embassy_futures::block_on(async {
        let (receiver, bus, mut sensors) = setup();
        // A backlog of NMEA and a frame cut short, longer than one read.
        let mut noise = b"$GNGGA,,,,,,0,00,,,M,,M,,*78\r\n".repeat(20);
        noise.extend([0xb5, 0x62, 1, 7, 200, 200, 0xb5]);
        receiver.0.borrow_mut().noise = noise;
        sensors.set_gps(true).await;
        assert_eq!(sensors.gps(), Some(GpsStatus { satellites: None }));
        assert_eq!(receiver.0.borrow().sent[0], (CFG_PRT, PORT.to_vec()));
        assert_eq!(receiver.0.borrow().sent[1], (CFG_RST, START.to_vec()));

        receiver.0.borrow_mut().pvt = Some(pvt(false));
        assert_eq!(read(&mut sensors).await, []);
        receiver.0.borrow_mut().pvt = Some(pvt(true));
        assert_eq!(read(&mut sensors).await, [(1, POSITION)]);
        assert_eq!(
            sensors.gps(),
            Some(GpsStatus {
                satellites: Some(7)
            })
        );

        receiver.0.borrow_mut().pvt = Some(pvt(false));
        assert_eq!(read(&mut sensors).await, [(1, POSITION)]);
        assert_eq!(sensors.gps(), Some(GpsStatus { satellites: None }));
        bus.detach(ADDRESS);
        assert_eq!(read(&mut sensors).await, [(1, POSITION)]);
    });
}

#[test]
fn off_stops_the_receiver_and_forgets_the_position() {
    embassy_futures::block_on(async {
        let (receiver, _, mut sensors) = setup();
        receiver.0.borrow_mut().pvt = Some(pvt(true));
        sensors.set_gps(true).await;
        assert_eq!(read(&mut sensors).await, [(1, POSITION)]);
        sensors.set_gps(false).await;
        assert_eq!(
            receiver.0.borrow().sent.last().unwrap(),
            &(CFG_RST, STOP.to_vec())
        );
        let sent = receiver.0.borrow().sent.len();
        assert_eq!(read(&mut sensors).await, []);
        assert_eq!(receiver.0.borrow().sent.len(), sent);
    });
}

#[test]
fn garbage_and_silence_are_not_a_gps_and_end() {
    embassy_futures::block_on(async {
        for byte in [0x00, 0xb5, 0x62, 0x5a, 0xff] {
            let bus = Bus::default();
            bus.attach(ADDRESS, Endless(byte));
            let mut sensors = I2cSensors::new(bus.clone(), NoDelay).with_gps();
            sensors.set_gps(true).await;
            assert_eq!(sensors.gps(), None, "{byte:#x}");
            assert!(bus.transfers() < 1_000);
        }
    });
}

/// Answers everything with one byte.
struct Endless(u8);

impl Device for Endless {
    fn write(&mut self, _: &[u8]) {}

    fn read(&mut self, buffer: &mut [u8]) {
        buffer.fill(self.0);
    }
}

#[test]
fn an_ina3221_is_not_written_to_and_without_with_gps_nothing_is_looked_for() {
    embassy_futures::block_on(async {
        let bus = Bus::default();
        let chip = Words::new(&[(0xfe, 0x5449), (0xff, 0x3220)], 0x7127);
        bus.attach(ADDRESS, chip.clone());
        let mut sensors = I2cSensors::new(bus.clone(), NoDelay).with_gps();
        sensors.set_gps(true).await;
        assert_eq!((sensors.gps(), bus.transfers()), (None, 1));

        let (receiver, _, _) = setup();
        let bus = Bus::default();
        bus.attach(ADDRESS, receiver.clone());
        let mut sensors = I2cSensors::new(bus, NoDelay);
        sensors.set_gps(true).await;
        assert_eq!(read(&mut sensors).await, []);
        assert_eq!(sensors.gps(), None);
        assert!(receiver.0.borrow().sent.is_empty());
    });
}

#[test]
fn a_corrupted_frame_is_refused() {
    let mut bytes = frame(ACK, &CFG_PRT);
    bytes[6] ^= 1;
    let mut parser = Frame::default();
    assert!(bytes.iter().all(|&byte| parser.push(byte).is_none()));
    // And the next one is read.
    let got: Vec<_> = frame(ACK, &CFG_PRT)
        .into_iter()
        .filter_map(|byte| parser.push(byte))
        .collect();
    assert_eq!(got, [(ACK, 2)]);
}
