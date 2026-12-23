//! A simulated I²C bus with fake devices, for the tests.
extern crate std;

use embedded_hal_async::{
    delay::DelayNs,
    i2c::{ErrorKind, ErrorType, I2c, NoAcknowledgeSource, Operation},
};
use std::{boxed::Box, cell::RefCell, collections::BTreeMap, rc::Rc, vec::Vec};

pub trait Device {
    fn write(&mut self, bytes: &[u8]);
    fn read(&mut self, buffer: &mut [u8]);
}

#[derive(Default)]
struct State {
    devices: BTreeMap<u8, Box<dyn Device>>,
    transfers: usize,
}

/// Addresses without a device don't acknowledge.
#[derive(Clone, Default)]
pub struct Bus(Rc<RefCell<State>>);

impl Bus {
    pub fn attach(&self, address: u8, device: impl Device + 'static) {
        self.0
            .borrow_mut()
            .devices
            .insert(address, Box::new(device));
    }

    pub fn detach(&self, address: u8) {
        self.0.borrow_mut().devices.remove(&address);
    }

    pub fn transfers(&self) -> usize {
        self.0.borrow().transfers
    }
}

impl ErrorType for Bus {
    type Error = ErrorKind;
}

impl I2c for Bus {
    async fn transaction(
        &mut self,
        address: u8,
        operations: &mut [Operation<'_>],
    ) -> Result<(), ErrorKind> {
        let mut state = self.0.borrow_mut();
        state.transfers += 1;
        let device = state
            .devices
            .get_mut(&address)
            .ok_or(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address))?;
        for operation in operations {
            match operation {
                Operation::Write(bytes) => device.write(bytes),
                Operation::Read(buffer) => device.read(buffer),
            }
        }
        Ok(())
    }
}

impl<D: Device + ?Sized> Device for Box<D> {
    fn write(&mut self, bytes: &[u8]) {
        (**self).write(bytes);
    }

    fn read(&mut self, buffer: &mut [u8]) {
        (**self).read(buffer);
    }
}

/// A chip with 16-bit registers, most significant byte first. A write of the
/// top bit of register 0 puts that register back as after a reset.
#[derive(Clone)]
pub struct Words(Rc<RefCell<(BTreeMap<u8, u16>, u8)>>, u16);

impl Words {
    pub fn new(values: &[(u8, u16)], config: u16) -> Self {
        let mut registers: BTreeMap<u8, u16> = values.iter().copied().collect();
        registers.insert(0, config);
        Self(Rc::new(RefCell::new((registers, 0))), config)
    }

    pub fn get(&self, register: u8) -> u16 {
        self.0.borrow().0.get(&register).copied().unwrap_or(0)
    }
}

impl Device for Words {
    fn write(&mut self, bytes: &[u8]) {
        let mut state = self.0.borrow_mut();
        match *bytes {
            [register] => state.1 = register,
            [register, high, low] => {
                let mut value = u16::from_be_bytes([high, low]);
                if register == 0 && value & 0x8000 != 0 {
                    value = self.1;
                }
                state.0.insert(register, value);
                state.1 = register;
            }
            _ => {}
        }
    }

    fn read(&mut self, buffer: &mut [u8]) {
        let value = self.get(self.0.borrow().1).to_be_bytes();
        for (byte, value) in buffer.iter_mut().zip(value) {
            *byte = value;
        }
    }
}

pub struct NoDelay;

impl DelayNs for NoDelay {
    async fn delay_ns(&mut self, _: u32) {}
}

/// A register map: the first byte written selects a register, and both writes
/// and reads go on to the next one.
pub struct Registers {
    memory: [u8; 256],
    pointer: u8,
    self_clearing: Option<(u8, u8)>,
}

impl Registers {
    pub fn new(values: &[(u8, &[u8])]) -> Self {
        let mut memory = [0; 256];
        for (start, bytes) in values {
            let start = usize::from(*start);
            memory[start..start + bytes.len()].copy_from_slice(bytes);
        }
        Self {
            memory,
            pointer: 0,
            self_clearing: None,
        }
    }

    /// Bits of a register that the chip clears itself once it is done.
    pub fn self_clearing(mut self, register: u8, mask: u8) -> Self {
        self.self_clearing = Some((register, mask));
        self
    }
}

impl Device for Registers {
    fn write(&mut self, bytes: &[u8]) {
        let Some((&pointer, values)) = bytes.split_first() else {
            return;
        };
        self.pointer = pointer;
        for value in values {
            self.memory[usize::from(self.pointer)] = *value;
            self.pointer = self.pointer.wrapping_add(1);
        }
        if let Some((register, mask)) = self.self_clearing {
            self.memory[usize::from(register)] &= !mask;
        }
    }

    fn read(&mut self, buffer: &mut [u8]) {
        for byte in buffer {
            *byte = self.memory[usize::from(self.pointer)];
            self.pointer = self.pointer.wrapping_add(1);
        }
    }
}

/// A chip that answers a read with what its last command asked for.
pub struct Commands {
    answers: Vec<(Vec<u8>, Vec<u8>)>,
    fallback: Vec<u8>,
    last: Vec<u8>,
}

impl Commands {
    pub fn new(answers: &[(&[u8], &[u8])], fallback: &[u8]) -> Self {
        Self {
            answers: answers
                .iter()
                .map(|(command, answer)| (command.to_vec(), answer.to_vec()))
                .collect(),
            fallback: fallback.to_vec(),
            last: Vec::new(),
        }
    }
}

impl Device for Commands {
    fn write(&mut self, bytes: &[u8]) {
        self.last = bytes.to_vec();
    }

    fn read(&mut self, buffer: &mut [u8]) {
        let answer = self
            .answers
            .iter()
            .find(|(command, _)| *command == self.last)
            .map_or(&self.fallback, |(_, answer)| answer);
        for (byte, value) in buffer
            .iter_mut()
            .zip(answer.iter().chain(core::iter::repeat(&0)))
        {
            *byte = *value;
        }
    }
}
