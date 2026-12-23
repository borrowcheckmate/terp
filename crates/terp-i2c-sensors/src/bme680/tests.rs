use super::*;
use crate::mock::{Bus, NoDelay, Registers};

extern crate std;
use std::vec::Vec;

/// A chip's calibration, at 0x8a and 0xe1.
const A: [u8; 23] = [
    0xa3, 0x66, 0x03, 0x00, 0x6e, 0x8e, 0x6d, 0xd7, 0x58, 0x00, 0xfa, 0x1b, 0x42, 0xff, 0x2a, 0x1e,
    0x00, 0x00, 0xc5, 0xf6, 0x52, 0xf2, 0x1e,
];
const B: [u8; 14] = [
    0x3f, 0x3a, 0x2e, 0x00, 0x2d, 0x14, 0x78, 0x9c, 0x8b, 0x65, 0x00, 0x00, 0x00, 0x00,
];

fn chip(id: u8, status: u8) -> Registers {
    // Raw pressure 415000, temperature 500000 and humidity 20000.
    Registers::new(&[
        (CHIP_ID, &[id]),
        (CALIBRATION[0], &A),
        (CALIBRATION[1], &B),
        (STATUS, &[status]),
        (DATA, &[0x65, 0x51, 0x80, 0x7a, 0x12, 0x00, 0x4e, 0x20]),
    ])
}

pub(crate) fn device() -> Registers {
    chip(ID, 0x80)
}

fn sample(device: Registers) -> Option<Vec<SensorValue>> {
    let mut bus = Bus::default();
    bus.attach(0x76, device);
    let mut readings = SensorReadings::default();
    embassy_futures::block_on(async {
        let calibration = detect(&mut bus, &mut NoDelay, 0x76).await?;
        read(&mut bus, &mut NoDelay, 0x76, &calibration, 2, &mut readings)
            .await
            .unwrap();
        Some(readings.iter().map(|r| r.value).collect())
    })
}

#[test]
fn agrees_with_bosch_float_compensation() {
    // Degrees, pascal and percent from Bosch's BME68x driver, for the same
    // calibration and raw values.
    let calibration = Calibration::parse(&A, &B);
    for (raw, celsius, pascal, percent) in [
        ([415_000, 500_000, 20_000], 26.340, 88_886.14, 40.678),
        ([350_000, 450_000, 30_000], 10.675, 97_462.16, 100.0),
        ([480_000, 540_000, 15_000], 38.873, 79_396.05, 14.404),
    ] {
        let [adc_pressure, adc_temperature, adc_humidity] = raw;
        let t_fine = calibration.t_fine(adc_temperature);
        let got = f64::from((t_fine * 5 + 128) >> 8) / 100.0;
        assert!((got - celsius).abs() < 0.02, "{got}");
        let got = f64::from(calibration.pressure(t_fine, adc_pressure).unwrap());
        assert!((got - pascal).abs() < 10.0, "{got}");
        let got = f64::from(calibration.humidity(t_fine, adc_humidity)) / 1000.0;
        assert!((got - percent).abs() < 0.1, "{got}");
    }
}

#[test]
fn reports_no_gas_value() {
    assert_eq!(
        sample(device()).unwrap(),
        [
            SensorValue::Temperature(263),
            SensorValue::RelativeHumidity(81),
            SensorValue::BarometricPressure(8888),
            SensorValue::Altitude(1091),
        ]
    );
}

#[test]
fn another_chip_or_no_new_data_reports_nothing() {
    assert!(sample(chip(0x60, 0x80)).is_none());
    assert_eq!(sample(chip(ID, 0x00)).unwrap(), []);
}

#[test]
fn nonsense_calibration_does_not_panic() {
    for fill in [0x00, 0x7f, 0x80, 0xff] {
        let calibration = Calibration::parse(&[fill; 23], &[fill; 14]);
        for adc in [0, 1, 0x7ffff, 0xfffff] {
            let t_fine = calibration.t_fine(adc);
            let _ = calibration.pressure(t_fine, adc);
            let _ = calibration.humidity(t_fine, adc & 0xffff);
        }
    }
}
