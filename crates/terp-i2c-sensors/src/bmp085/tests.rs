use super::*;
use crate::mock::{Bus, Device, NoDelay};

extern crate std;
use std::vec::Vec;

/// The calibration of the datasheet's example.
const WORDS: [i32; 11] = [
    408, -72, -14383, 32741, 32757, 23153, 6190, 4, -32768, -8711, 2868,
];

/// Gives the temperature or the pressure that was last asked for.
pub(crate) struct Chip {
    pointer: u8,
    control: u8,
}

impl Device for Chip {
    fn write(&mut self, bytes: &[u8]) {
        match bytes {
            [CONTROL, value] => self.control = *value,
            [register] => self.pointer = *register,
            _ => {}
        }
    }

    fn read(&mut self, buffer: &mut [u8]) {
        let answer: Vec<u8> = match self.pointer {
            CHIP_ID => std::vec![ID],
            CALIBRATION => WORDS
                .iter()
                .flat_map(|word| (*word as u16).to_be_bytes())
                .collect(),
            // The example's raw values, 27898 and 23843.
            DATA if self.control == MEASURE_TEMPERATURE => 27898_u16.to_be_bytes().to_vec(),
            DATA => 23843_u16.to_be_bytes().to_vec(),
            _ => std::vec![0],
        };
        for (byte, value) in buffer.iter_mut().zip(answer) {
            *byte = value;
        }
    }
}

pub(crate) fn device() -> Chip {
    Chip {
        pointer: 0,
        control: 0,
    }
}

#[test]
fn reports_the_datasheet_example() {
    let mut bus = Bus::default();
    bus.attach(ADDRESS, device());
    let mut readings = SensorReadings::default();
    embassy_futures::block_on(async {
        let calibration = detect(&mut bus).await.unwrap();
        // 15.0 °C and 69964 Pa.
        assert_eq!(calibration.compensate(27898, 23843), Some((150, 69964)));
        read(&mut bus, &mut NoDelay, &calibration, 2, &mut readings)
            .await
            .unwrap();
    });
    let values: Vec<_> = readings.iter().map(|r| r.value).collect();
    assert_eq!(
        values,
        [
            SensorValue::Temperature(150),
            SensorValue::BarometricPressure(6990),
            SensorValue::Altitude(3016),
        ]
    );
}

#[test]
fn nonsense_calibration_does_not_panic() {
    for fill in [0x00, 0x7f, 0x80, 0xff] {
        let calibration = Calibration::parse(&[fill; 22]);
        for raw in [0, 1, 0x7fff, 0xffff] {
            let _ = calibration.compensate(raw, raw);
        }
    }
}
