use super::*;
use mock::{Bus, Commands, Registers};

/// Every address a sensor is looked for at.
const ADDRESSES: [u8; 12] = [
    0x20, 0x29, 0x38, 0x40, 0x41, 0x42, 0x44, 0x5a, 0x5c, 0x70, 0x76, 0x77,
];

extern crate std;
use std::{boxed::Box, vec::Vec};

fn sample(sensors: &mut I2cSensors<Bus, mock::NoDelay>) -> Vec<(u8, SensorValue)> {
    let mut readings = SensorReadings::default();
    embassy_futures::block_on(sensors.sample(&mut readings));
    readings.iter().map(|r| (r.channel, r.value)).collect()
}

#[test]
fn an_empty_bus_reports_nothing_and_is_not_scanned_again() {
    let bus = Bus::default();
    let mut sensors = I2cSensors::new(bus.clone(), mock::NoDelay);
    assert!(sample(&mut sensors).is_empty());
    let transfers = bus.transfers();
    assert!(transfers > 0);
    assert!(sample(&mut sensors).is_empty());
    assert_eq!(bus.transfers(), transfers);
}

#[test]
fn channels_follow_the_official_table_order() {
    let bus = Bus::default();
    bus.attach(0x5c, lps22hb::tests::device());
    bus.attach(0x70, sensirion::tests::shtc3());
    bus.attach(0x76, bosch::tests::bmp280());
    let mut sensors = I2cSensors::new(bus, mock::NoDelay);
    let readings = sample(&mut sensors);
    let channels: Vec<_> = readings
        .iter()
        .map(|(channel, value)| (*channel, value.lpp_type()))
        .collect();
    assert_eq!(
        channels,
        [
            (2, 103), // BMP280 temperature
            (2, 115), // pressure
            (2, 121), // altitude
            (3, 103), // SHTC3
            (3, 104),
            (4, 103), // LPS22HB
            (4, 115),
        ]
    );
}

#[test]
fn a_sensor_that_fails_later_keeps_its_channel_and_others_still_report() {
    let bus = Bus::default();
    bus.attach(0x70, sensirion::tests::shtc3());
    bus.attach(0x5c, lps22hb::tests::device());
    let mut sensors = I2cSensors::new(bus.clone(), mock::NoDelay);
    assert_eq!(sample(&mut sensors).len(), 4);
    bus.detach(0x70);
    let readings = sample(&mut sensors);
    assert_eq!(readings.len(), 2);
    assert!(readings.iter().all(|(channel, _)| *channel == 3));
}

#[test]
fn garbage_from_a_device_is_not_taken_for_a_sensor() {
    let bus = Bus::default();
    // Something at every address the sensors use, answering only zeros or ones.
    for address in ADDRESSES {
        bus.attach(address, Registers::new(&[]));
    }
    let mut sensors = I2cSensors::new(bus.clone(), mock::NoDelay);
    assert!(sample(&mut sensors).is_empty());
    let bus = Bus::default();
    for address in ADDRESSES {
        bus.attach(address, Commands::new(&[], &[0xff; 32]));
    }
    let mut sensors = I2cSensors::new(bus, mock::NoDelay);
    assert!(sample(&mut sensors).is_empty());
}

#[test]
fn values_are_truncated_like_cayenne_lpp() {
    assert_eq!(temperature(23.49), SensorValue::Temperature(234));
    assert_eq!(temperature(-0.99), SensorValue::Temperature(-9));
    assert_eq!(humidity(50.4), SensorValue::RelativeHumidity(100));
    assert_eq!(humidity(-2.0), SensorValue::RelativeHumidity(0));
    assert_eq!(humidity(103.0), SensorValue::RelativeHumidity(200));
    assert_eq!(pressure(1013.25), SensorValue::BarometricPressure(10132));
}

/// Every sensor added after the climate sensors, alone on the bus.
fn each_alone() -> Vec<(u8, Box<dyn mock::Device>)> {
    std::vec![
        (0x76, Box::new(bme680::tests::device())),
        (0x42, Box::new(ina::tests::ina3221())),
        (0x40, Box::new(ina::tests::ina219())),
        (0x41, Box::new(ina::tests::ina219())),
        (0x41, Box::new(ina::tests::ina260())),
        (0x44, Box::new(ina::tests::ina226())),
        (0x5a, Box::new(mlx90614::tests::device())),
        (0x29, Box::new(vl53l0x::tests::device())),
        (0x77, Box::new(bmp085::tests::device())),
        (0x20, Box::new(rak12035::tests::device())),
    ]
}

#[test]
fn each_sensor_reports_on_channel_2_and_nothing_once_it_stops_answering() {
    for (address, device) in each_alone() {
        let bus = Bus::default();
        bus.attach(address, device);
        let mut sensors = I2cSensors::new(bus.clone(), mock::NoDelay);
        let readings = sample(&mut sensors);
        assert_eq!(readings.first().map(|r| r.0), Some(2), "{address:#x}");
        bus.detach(address);
        assert!(sample(&mut sensors).is_empty(), "{address:#x}");
    }
}

#[test]
fn sensors_with_more_channels_move_the_later_ones() {
    let bus = Bus::default();
    bus.attach(0x42, ina::tests::ina3221());
    bus.attach(0x5a, mlx90614::tests::device());
    bus.attach(0x20, rak12035::tests::device());
    let mut sensors = I2cSensors::new(bus.clone(), mock::NoDelay);
    let channels = |readings: Vec<(u8, SensorValue)>| {
        let mut channels: Vec<_> = readings.iter().map(|r| r.0).collect();
        channels.dedup();
        channels
    };
    assert_eq!(channels(sample(&mut sensors)), [2, 3, 4, 5, 6, 7]);
    // A sensor that dies keeps all its channels.
    bus.detach(0x42);
    assert_eq!(channels(sample(&mut sensors)), [5, 6, 7]);
}

#[test]
fn a_full_bus_stays_within_the_reply() {
    let bus = Bus::default();
    for (address, device) in each_alone() {
        bus.attach(address, device);
    }
    bus.attach(0x70, sensirion::tests::shtc3());
    bus.attach(0x5c, lps22hb::tests::device());
    let mut sensors = I2cSensors::new(bus, mock::NoDelay);
    let readings = sample(&mut sensors);
    let bytes: usize = readings
        .iter()
        .map(|(_, value)| match value.lpp_type() {
            130 => 6,
            104 | 120 => 3,
            _ => 4,
        })
        .sum();
    // What `SensorReadings` accepts; the first sensors are the ones kept.
    assert!(bytes > 100 && bytes <= 128, "{bytes}");
    assert_eq!(readings[0].0, 2);
}
