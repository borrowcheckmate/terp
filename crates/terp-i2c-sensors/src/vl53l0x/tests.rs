use super::*;
use crate::mock::{Bus, Device, NoDelay};

extern crate std;
use std::vec::Vec;

/// A register file that finishes at once whatever is asked of it.
pub(crate) struct Chip {
    memory: [u8; 256],
    pointer: u8,
    stuck: bool,
}

impl Device for Chip {
    fn write(&mut self, bytes: &[u8]) {
        let Some((&pointer, values)) = bytes.split_first() else {
            return;
        };
        self.pointer = pointer;
        for (register, value) in (pointer..=u8::MAX).zip(values) {
            // The results are the chip's own, and the start bit clears itself.
            match register {
                INTERRUPT_STATUS | RANGE_STATUS | RANGE | 0x1f => {}
                SYSRANGE_START => self.memory[0] = value & !0x01,
                0x83 => self.memory[0x83] = value | 0x10,
                _ => self.memory[usize::from(register)] = *value,
            }
        }
    }

    fn read(&mut self, buffer: &mut [u8]) {
        for byte in buffer {
            *byte = self.memory[usize::from(self.pointer)];
            if self.stuck && self.pointer == INTERRUPT_STATUS {
                *byte = 0;
            }
            self.pointer = self.pointer.wrapping_add(1);
        }
    }
}

fn chip(status: u8, millimetres: u16) -> Chip {
    let mut memory = [0; 256];
    memory[usize::from(MODEL_ID)] = 0xee;
    memory[usize::from(REVISION_ID)] = 0x10;
    memory[usize::from(INTERRUPT_STATUS)] = 0x07;
    memory[usize::from(RANGE_STATUS)] = status << 3;
    memory[usize::from(RANGE)..][..2].copy_from_slice(&millimetres.to_be_bytes());
    memory[0x91] = 0x3c;
    // Three reference SPADs with an aperture.
    memory[0x92] = 0x83;
    memory[usize::from(SPAD_MAP)..][..6].fill(0xff);
    Chip {
        memory,
        pointer: 0,
        stuck: false,
    }
}

pub(crate) fn device() -> Chip {
    chip(11, 1234)
}

fn values(device: Chip) -> Option<Vec<SensorValue>> {
    let mut bus = Bus::default();
    bus.attach(ADDRESS, device);
    let mut readings = SensorReadings::default();
    embassy_futures::block_on(async {
        let stop = detect(&mut bus, &mut NoDelay).await?;
        assert_eq!(stop, 0x3c);
        read(&mut bus, &mut NoDelay, stop, 2, &mut readings)
            .await
            .unwrap();
        Some(readings.iter().map(|r| r.value).collect())
    })
}

#[test]
fn reports_the_distance_unless_the_phase_check_failed() {
    assert_eq!(values(device()).unwrap(), [SensorValue::Distance(1234)]);
    assert_eq!(values(chip(9, 1234)).unwrap(), [SensorValue::Distance(0)]);
    // Out of range: no target, so the chip's largest distance.
    assert_eq!(
        values(chip(4, 8190)).unwrap(),
        // 8190 mm, which the official float steps make 8189.
        [SensorValue::Distance(8189)]
    );
}

#[test]
fn a_chip_that_never_finishes_is_given_up_on() {
    let mut stuck = device();
    stuck.stuck = true;
    assert!(values(stuck).is_none());
}

#[test]
fn turns_on_the_factory_reference_spads() {
    let mut bus = Bus::default();
    bus.attach(ADDRESS, device());
    embassy_futures::block_on(async {
        assert!(set_reference_spads(&mut bus, &mut NoDelay).await.unwrap());
        let mut map = [0; 6];
        embedded_hal_async::i2c::I2c::write_read(&mut bus, ADDRESS, &[SPAD_MAP], &mut map)
            .await
            .unwrap();
        assert_eq!(map, [0x00, 0x70, 0x00, 0x00, 0x00, 0x00]);
    });
}
