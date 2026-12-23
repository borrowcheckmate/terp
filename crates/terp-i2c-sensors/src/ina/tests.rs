use super::*;
use crate::mock::{Bus, NoDelay, Words};

extern crate std;
use std::vec::Vec;

pub(crate) fn ina3221() -> Words {
    Words::new(
        &[
            // 12 V and 100 mA on the first channel, 5 V and −1 A on the second.
            (0x01, 250 << 3),
            (0x02, 1500 << 3),
            (0x03, (-2500_i16 << 3) as u16),
            (0x04, 625 << 3),
            (MANUFACTURER, TEXAS_INSTRUMENTS),
            (DIE, 0x3220),
        ],
        INA3221_CONFIG,
    )
}

pub(crate) fn ina219() -> Words {
    // 12 V, 500 mA and 6 W.
    Words::new(
        &[(0x02, 3000 << 3), (0x03, 3000), (0x04, 5000)],
        INA219_CONFIG,
    )
}

pub(crate) fn ina260() -> Words {
    Words::new(
        &[
            (0x01, 800),
            (0x02, 9600),
            (0x03, 1200),
            (MANUFACTURER, TEXAS_INSTRUMENTS),
            (DIE, 0x2270),
        ],
        0x6127,
    )
}

pub(crate) fn ina226() -> Words {
    Words::new(
        &[
            (0x02, 9600),
            (0x03, 9600),
            (0x04, (-20000_i16) as u16),
            (MANUFACTURER, TEXAS_INSTRUMENTS),
            (DIE, 0x2260),
        ],
        0x4127,
    )
}

fn values(readings: &SensorReadings) -> Vec<(u8, SensorValue)> {
    readings.iter().map(|r| (r.channel, r.value)).collect()
}

fn power(channel: u8, volts: u16, milliamps: u16, watts: u16) -> [(u8, SensorValue); 3] {
    [
        (channel, SensorValue::Voltage(volts)),
        (channel, SensorValue::Current(milliamps)),
        (channel, SensorValue::Power(watts)),
    ]
}

#[test]
fn ina3221_reports_three_channels_and_the_size_of_a_reverse_current() {
    let mut bus = Bus::default();
    bus.attach(INA3221, ina3221());
    embassy_futures::block_on(async {
        assert!(detect_ina3221(&mut bus, &mut NoDelay).await);
        let mut readings = SensorReadings::default();
        read_ina3221(&mut bus, 2, &mut readings).await.unwrap();
        assert_eq!(
            values(&readings),
            [
                // 99 mA: the float steps of the official firmware lose one here.
                power(2, 1200, 99, 1),
                power(3, 500, 1000, 5),
                power(4, 0, 0, 0)
            ]
            .concat()
        );
    });
}

#[test]
fn ina219_is_read_with_the_32_volt_2_amp_calibration() {
    let mut bus = Bus::default();
    let chip = ina219();
    bus.attach(0x40, chip.clone());
    embassy_futures::block_on(async {
        assert!(detect_ina219(&mut bus, &mut NoDelay, 0x40).await);
        let mut readings = SensorReadings::default();
        read_ina219(&mut bus, 0x40, 2, &mut readings).await.unwrap();
        assert_eq!(values(&readings), power(2, 1200, 500, 6));
    });
    assert_eq!(chip.get(0x05), INA219_CALIBRATION);
}

#[test]
fn ina260_is_read() {
    let mut bus = Bus::default();
    bus.attach(INA260, ina260());
    embassy_futures::block_on(async {
        assert!(detect_ina260(&mut bus, &mut NoDelay).await);
        let mut readings = SensorReadings::default();
        read_ina260(&mut bus, 2, &mut readings).await.unwrap();
        // 800 × 1.25 mA, 9600 × 1.25 mV and 1200 × 10 mW.
        assert_eq!(values(&readings), power(2, 1200, 1000, 12));
    });
}

#[test]
fn ina226_is_calibrated_before_each_reading() {
    let mut bus = Bus::default();
    let chip = ina226();
    bus.attach(INA226, chip.clone());
    embassy_futures::block_on(async {
        assert!(detect_ina226(&mut bus, &mut NoDelay).await);
        let mut readings = SensorReadings::default();
        read_ina226(&mut bus, 2, &mut readings).await.unwrap();
        assert_eq!(values(&readings), power(2, 1200, 1000, 12));
    });
    assert_eq!(chip.get(0x05), INA226_CALIBRATION);
}

#[test]
fn one_ti_chip_is_not_taken_for_another() {
    let mut bus = Bus::default();
    bus.attach(0x41, ina260());
    bus.attach(INA3221, ina226());
    bus.attach(INA226, ina3221());
    embassy_futures::block_on(async {
        assert!(!detect_ina219(&mut bus, &mut NoDelay, 0x41).await);
        assert!(!detect_ina3221(&mut bus, &mut NoDelay).await);
        assert!(!detect_ina226(&mut bus, &mut NoDelay).await);
    });
}
