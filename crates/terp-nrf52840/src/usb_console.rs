//! A USB CDC packet endpoint presented as a terminal byte stream.
use core::future::Future;

use embassy_futures::select::{Either, select};
use embassy_nrf::pac::{CLOCK, POWER, clock::vals::HfclkstatSrc};
use embassy_usb::{
    Builder, Config, UsbDevice,
    class::cdc_acm::{CdcAcmClass, CdcAcmError, ControlChanged, Receiver, Sender, State},
    driver::{Driver, EndpointError},
};
use embedded_io_async::{ErrorType, Read, Write};
use terp_repeater::platform::{DfuTouch, LocalConsole};

use crate::DFU_MAGIC_SERIAL_ONLY_RESET;

/// Descriptor and control storage kept alive alongside the USB device.
pub struct UsbBuffers<'d> {
    config: [u8; 256],
    bos: [u8; 256],
    control: [u8; 64],
    state: State<'d>,
}

impl<'d> UsbBuffers<'d> {
    pub const fn new() -> Self {
        Self {
            config: [0; 256],
            bos: [0; 256],
            control: [0; 64],
            state: State::new(),
        }
    }
}

/// A CDC terminal with the same packet size and descriptors on each nRF board.
pub fn build_console<'d, D: Driver<'d>>(
    enabled: bool,
    driver: impl FnOnce() -> D,
    config: Config<'d>,
    buffers: &'d mut UsbBuffers<'d>,
) -> (Option<UsbDevice<'d, D>>, LocalConsole<UsbConsole<'d, D>>) {
    if !enabled {
        CLOCK.tasks_hfclkstop().write_value(1);
        return (None, LocalConsole(None));
    }

    CLOCK.tasks_hfclkstart().write_value(1);
    while CLOCK.hfclkstat().read().src() != HfclkstatSrc::Xtal {
        core::hint::spin_loop();
    }

    let mut builder = Builder::new(
        driver(),
        config,
        &mut buffers.config,
        &mut buffers.bos,
        &mut [],
        &mut buffers.control,
    );
    let class = CdcAcmClass::new(&mut builder, &mut buffers.state, 64);
    (
        Some(builder.build()),
        LocalConsole(Some(UsbConsole::new(class))),
    )
}

/// Owns a full USB packet so the CLI can safely read one byte at a time.
pub struct UsbConsole<'d, D: Driver<'d>> {
    sender: Sender<'d, D>,
    receiver: Receiver<'d, D>,
    control: ControlChanged<'d>,
    touch: DfuTouch,
    packet: [u8; 64],
    start: usize,
    end: usize,
}

impl<'d, D: Driver<'d>> UsbConsole<'d, D> {
    pub fn new(class: CdcAcmClass<'d, D>) -> Self {
        assert_eq!(class.max_packet_size(), 64);
        let (sender, receiver, control) = class.split_with_control();
        Self {
            sender,
            receiver,
            control,
            touch: DfuTouch::new(),
            packet: [0; 64],
            start: 0,
            end: 0,
        }
    }
}

/// Does `io`, unless the computer asks for the update mode meanwhile.
async fn unless_touched<T>(
    touch: &mut DfuTouch,
    control: &ControlChanged<'_>,
    baud: impl Fn() -> u32,
    io: impl Future<Output = T>,
) -> T {
    let touched = async {
        loop {
            control.control_changed().await;
            if touch.line_state(control.dtr(), baud()) {
                break;
            }
        }
    };
    match select(touched, io).await {
        Either::First(()) => {
            crate::boot::proven();
            // Kept through the reset, for the bootloader to find.
            POWER
                .gpregret()
                .write(|w| w.set_gpregret(DFU_MAGIC_SERIAL_ONLY_RESET));
            cortex_m::peripheral::SCB::sys_reset()
        }
        Either::Second(output) => output,
    }
}

impl<'d, D: Driver<'d>> ErrorType for UsbConsole<'d, D> {
    type Error = CdcAcmError;
}

impl<'d, D: Driver<'d>> Read for UsbConsole<'d, D> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.start == self.end {
            // Sleep until enumeration, including after an unplug. Never spin
            // on a disabled endpoint while the repeater runs on battery.
            self.receiver.wait_connection().await;
            self.start = 0;
            self.end = 0;
            let sender = &self.sender;
            self.end = unless_touched(
                &mut self.touch,
                &self.control,
                || sender.line_coding().data_rate(),
                self.receiver.read_packet(&mut self.packet),
            )
            .await
            .map_err(|_| CdcAcmError::NotConnected)?;
        }
        let count = buf.len().min(self.end - self.start);
        buf[..count].copy_from_slice(&self.packet[self.start..self.start + count]);
        self.start += count;
        Ok(count)
    }
}

impl<'d, D: Driver<'d>> Write for UsbConsole<'d, D> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        let count = buf.len().min(64);
        let (sender, receiver) = (&mut self.sender, &self.receiver);
        let send = async {
            sender.write_packet(&buf[..count]).await?;
            // A full packet needs a short packet to terminate the host transfer.
            if count == 64 {
                sender.write_packet(&[]).await?;
            }
            Ok::<_, EndpointError>(count)
        };
        unless_touched(
            &mut self.touch,
            &self.control,
            || receiver.line_coding().data_rate(),
            send,
        )
        .await
        .map_err(|_| CdcAcmError::NotConnected)
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}
