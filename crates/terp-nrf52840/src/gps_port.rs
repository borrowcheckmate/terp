//! The serial port that a GPS receiver sends to.
use embassy_nrf::{
    Peri,
    gpio::Pin,
    interrupt::typelevel::Binding,
    uarte::{Baudrate, Config, Error, Instance, InterruptHandler, UarteRx},
};
use embedded_io_async::{ErrorKind, ErrorType, Read};

/// Receives at 9600 baud, the rate the official firmware expects.
pub struct GpsPort<'d>(UarteRx<'d>);

impl<'d> GpsPort<'d> {
    pub fn new<T: Instance>(
        uarte: Peri<'d, T>,
        irq: impl Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        pin: Peri<'d, impl Pin>,
    ) -> Self {
        let mut config = Config::default();
        config.baudrate = Baudrate::Baud9600;
        Self(UarteRx::new(uarte, irq, pin, config))
    }
}

/// A line that breaks off or a wrong rate.
#[derive(Debug)]
pub struct PortError(pub Error);

impl core::fmt::Display for PortError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("GPS port")
    }
}

impl core::error::Error for PortError {}

impl embedded_io_async::Error for PortError {
    fn kind(&self) -> ErrorKind {
        ErrorKind::Other
    }
}

impl ErrorType for GpsPort<'_> {
    type Error = PortError;
}

impl Read for GpsPort<'_> {
    /// Waits for a full buffer. The receiver only runs meanwhile.
    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, PortError> {
        self.0.read(buffer).await.map_err(PortError)?;
        Ok(buffer.len())
    }
}
