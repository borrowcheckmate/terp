//! The boundary between the repeater and the hardware it runs on.
//!
//! A board crate implements [`Platform`] for the services the whole board
//! provides: clocks, randomness, delays, rebooting and firmware updates. It
//! passes that to [`crate::Repeater::new`] along with each device the repeater
//! drives, and every device has its own trait in this module. Devices that a
//! standard embedded trait already describes use that trait instead: the
//! console is an `embedded-io-async` stream and the button an
//! `embedded-hal-async` input. A board without storage, a console, status
//! screen, button or battery monitor passes [`NoStorage`], [`NoConsole`],
//! [`NoDisplay`], [`NoButton`] or [`NoBattery`].
//!
//! Drivers for particular chips, such as the SX1262 in `terp-sx1262`,
//! implement these traits in crates of their own, so the repeater depends on
//! no hardware.

pub mod led;
mod radio;
pub mod sensors;
pub mod storage;

pub use radio::{
    BoardRadio, ChannelStatus, FemGainSupport, NoRadioFrontend, Radio, RadioFrontend,
    ReceivedPacket,
};

use crate::memory::MemoryProfile;
use alloc::{format, string::String};
use core::{convert::Infallible, fmt, future::Future, net::SocketAddrV4};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embedded_hal_async::{delay::DelayNs, digital::Wait};
use embedded_io_async::{ErrorType, Read, Write};

pub(crate) static CONSOLE_LOG: Channel<CriticalSectionRawMutex, String, 8> = Channel::new();

/// Prefix reserved for plain-text diagnostics on the local serial console.
pub const CONSOLE_LOG_PREFIX: &str = "| ";

pub(crate) fn log_fmt(args: fmt::Arguments<'_>) {
    // The radio must keep running if the console cannot keep up.
    if !CONSOLE_LOG.is_full() {
        for line in format!("{args}").lines() {
            let line = format!("{CONSOLE_LOG_PREFIX}{line}\r\n");
            if CONSOLE_LOG.try_send(line).is_err() {
                break;
            }
        }
    }
}

#[test]
fn console_log_prefixes_each_physical_line() {
    log_fmt(format_args!("one\ntwo\r\nthree"));
    for expected in ["| one\r\n", "| two\r\n", "| three\r\n"] {
        assert_eq!(CONSOLE_LOG.try_receive().unwrap(), expected);
    }
    assert!(CONSOLE_LOG.try_receive().is_err());
}

/// The services the whole board provides. The repeater shares the platform
/// between its tasks.
pub trait Platform {
    /// Delays for the repeater's timers.
    type Delay: DelayNs;

    /// The board's model name, as reported by the CLI and MQTT.
    fn model(&self) -> &'static str;

    /// Sizes the repeater's queues and tables to the board's memory.
    fn memory_profile(&self) -> MemoryProfile;

    /// Random bytes for a new identity, used when storage holds none.
    fn identity_seed(&self) -> [u8; 32];

    /// A new delay. Each task that waits gets its own.
    fn delay(&self) -> Self::Delay;

    /// Milliseconds since boot.
    fn now_millis(&self) -> u64;

    /// Unix time in seconds, or the uptime until the clock has been set.
    fn now_seconds(&self) -> u32;

    /// Sets the wall clock to the supplied Unix time, including backwards.
    fn set_wall_clock(&self, unix_seconds: u32);

    /// Sets the wall clock unless that would move it backwards, and returns
    /// whether it changed.
    fn set_wall_clock_if_forward(&self, unix_seconds: u32) -> bool;

    fn random_u32(&self) -> u32;

    fn reboot(&self) -> !;

    /// Starts taking a firmware update, as [`Platform::ota_status`] then
    /// describes. When the board's bootloader takes it
    /// ([`OtaStatus::PendingBootloader`]), the repeater reboots into the
    /// bootloader once it has replied.
    fn start_ota(&self);

    /// Stops taking a firmware update.
    fn stop_ota(&self);

    fn ota_status(&self) -> OtaStatus;

    /// Starts the board's USB update mode, if it has one, which
    /// [`Platform::ota_status`] then reports as
    /// [`OtaStatus::PendingBootloader`]. Returns whether the board has one;
    /// the default is for boards without.
    fn start_ota_usb(&self) -> bool {
        false
    }

    /// The flash in which a UF2 bootloader has the text about itself. The
    /// default is for boards without one.
    fn bootloader(&self) -> &'static [u8] {
        &[]
    }

    /// Whether the board supports Wi-Fi, independently of connection state.
    fn supports_wifi(&self) -> bool {
        false
    }

    /// The connected station network, optional IPv4 address and signal strength in dBm.
    /// The network can remain connected while DHCP has not provided a valid address.
    /// Boards without Wi-Fi report no connection.
    fn wifi_status(
        &self,
    ) -> impl Future<Output = Option<(alloc::string::String, Option<core::net::Ipv4Addr>, Option<i32>)>>
    {
        async { None }
    }
}

/// Where a firmware update started with [`Platform::start_ota`] stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OtaStatus {
    /// No update has been started, or it has been stopped.
    Stopped,
    /// Started, and waiting for a network to serve the update page on.
    Waiting,
    /// The update page is served at this address, for a browser to upload
    /// the new firmware to.
    Serving(SocketAddrV4),
    /// Pending reset into bootloader
    PendingBootloader,
}

/// The rate at which closing a USB serial port restarts the board into its
/// bootloader's update mode, as the Adafruit nRF52 core answers it.
pub const DFU_TOUCH_BAUD: u32 = 1200;

/// Decides from the state of a USB serial line whether the board should
/// restart into the bootloader's update mode: the port must have been open,
/// be closed now, and be set to [`DFU_TOUCH_BAUD`]. A bus reset or an unplug
/// closes the port at the default rate instead, so it does not count.
#[derive(Default)]
pub struct DfuTouch {
    was_open: bool,
}

impl DfuTouch {
    pub const fn new() -> Self {
        Self { was_open: false }
    }

    /// One change of the line state: `open` is DTR, `baud` the rate the host
    /// set. Returns whether to restart into the update mode.
    pub fn line_state(&mut self, open: bool, baud: u32) -> bool {
        let touch = self.was_open && !open && baud == DFU_TOUCH_BAUD;
        self.was_open = open;
        touch
    }
}

#[test]
fn a_normal_close_at_another_rate_does_not_touch() {
    let mut touch = DfuTouch::new();
    assert!(!touch.line_state(true, 115_200));
    assert!(!touch.line_state(false, 115_200));
}

#[test]
fn a_rate_of_1200_set_before_the_port_opens_does_not_touch() {
    let mut touch = DfuTouch::new();
    assert!(!touch.line_state(false, DFU_TOUCH_BAUD));
    assert!(!touch.line_state(true, DFU_TOUCH_BAUD));
}

#[test]
fn opening_and_closing_at_1200_touches() {
    let mut touch = DfuTouch::new();
    assert!(!touch.line_state(true, DFU_TOUCH_BAUD));
    assert!(touch.line_state(false, DFU_TOUCH_BAUD));
}

#[test]
fn a_bus_reset_or_unplug_while_open_does_not_touch() {
    let mut touch = DfuTouch::new();
    assert!(!touch.line_state(true, DFU_TOUCH_BAUD));
    // A bus reset, also on an unplug, closes the port at the default rate.
    assert!(!touch.line_state(false, 8000));
    // A rate set while the port is closed does not touch either.
    assert!(!touch.line_state(false, DFU_TOUCH_BAUD));
}

/// Keeps small files, such as the configuration, across reboots.
pub trait Storage {
    /// Reads the file `key` into `buffer` and returns its length.
    fn read(&mut self, key: &str, buffer: &mut [u8]) -> Result<usize, storage::Error>;

    /// Replaces the file `key`. A power cut leaves either the old or the new
    /// contents.
    fn write_atomic(&mut self, key: &str, data: &[u8]) -> Result<(), storage::Error>;

    /// The image's block of settings, see [`crate::app::settings_block`]. Only
    /// tests give another one.
    fn settings_block(&mut self) -> alloc::vec::Vec<u8> {
        crate::app::settings_block::image()
    }

    /// The room's posts that were kept, oldest first.
    fn posts(&mut self) -> Result<alloc::vec::Vec<alloc::vec::Vec<u8>>, storage::Error> {
        Ok(alloc::vec::Vec::new())
    }

    /// Keeps a post, which can push out the oldest ones.
    fn append_post(&mut self, _post: &[u8]) -> Result<(), storage::Error> {
        Err(storage::Error::NotAvailable)
    }

    /// Erases all posts.
    fn forget_posts(&mut self) -> Result<(), storage::Error> {
        Ok(())
    }
}

/// What the status screen shows.
pub struct DisplayStatus<'a> {
    pub node_name: &'a str,
    pub version: &'a str,
    pub public_key_prefix: [u8; 3],
    pub packets_sent: u32,
    pub packets_received: u32,
    pub packet_errors: u32,
    pub battery_millivolts: Option<u16>,
    pub battery_level_percent: Option<u8>,
    /// A notice for the user, such as confirmation that an advert was sent.
    pub message: Option<&'a str>,
}

/// A screen that shows the repeater's status.
pub trait StatusDisplay {
    /// Powers the screen on and clears it.
    fn init<D: DelayNs>(&mut self, delay: &mut D) -> impl Future<Output = Result<(), ()>>;

    fn show(&mut self, status: &DisplayStatus<'_>) -> Result<(), ()>;

    /// Turns the screen off to save power.
    fn sleep(&mut self) -> Result<(), ()>;

    /// Turns the screen back on after [`StatusDisplay::sleep`].
    fn wake<D: DelayNs>(&mut self, delay: &mut D) -> impl Future<Output = Result<(), ()>>;
}

/// Measures the battery.
pub trait Battery {
    /// The battery voltage in millivolts, or `None` if the reading failed.
    fn millivolts(&mut self) -> impl Future<Output = Option<u16>>;
}

/// Storage for a board without any. Nothing is kept, so the repeater starts
/// from its defaults with a new identity on every boot.
pub struct NoStorage;

impl Storage for NoStorage {
    fn read(&mut self, _key: &str, _buffer: &mut [u8]) -> Result<usize, storage::Error> {
        Err(storage::Error::NotAvailable)
    }

    fn write_atomic(&mut self, _key: &str, _data: &[u8]) -> Result<(), storage::Error> {
        Err(storage::Error::NotAvailable)
    }
}

/// A local console that can be disabled at boot.
pub struct LocalConsole<C>(pub Option<C>);

impl<C: ErrorType> ErrorType for LocalConsole<C> {
    type Error = C::Error;
}

impl<C: Read> Read for LocalConsole<C> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        match &mut self.0 {
            Some(console) => console.read(buf).await,
            None if buf.is_empty() => Ok(0),
            None => core::future::pending().await,
        }
    }
}

impl<C: Write> Write for LocalConsole<C> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        match &mut self.0 {
            Some(console) => console.write(buf).await,
            None => Ok(buf.len()),
        }
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        match &mut self.0 {
            Some(console) => console.flush().await,
            None => Ok(()),
        }
    }
}

/// The console for a board without one. It never receives input and discards
/// output.
pub struct NoConsole;

impl embedded_io_async::ErrorType for NoConsole {
    type Error = Infallible;
}

impl Read for NoConsole {
    async fn read(&mut self, _buf: &mut [u8]) -> Result<usize, Self::Error> {
        core::future::pending().await
    }
}

impl Write for NoConsole {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        Ok(buf.len())
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// The status screen for a board without one. Every operation succeeds and
/// shows nothing.
pub struct NoDisplay;

impl StatusDisplay for NoDisplay {
    async fn init<D: DelayNs>(&mut self, _delay: &mut D) -> Result<(), ()> {
        Ok(())
    }

    fn show(&mut self, _status: &DisplayStatus<'_>) -> Result<(), ()> {
        Ok(())
    }

    fn sleep(&mut self) -> Result<(), ()> {
        Ok(())
    }

    async fn wake<D: DelayNs>(&mut self, _delay: &mut D) -> Result<(), ()> {
        Ok(())
    }
}

/// The user button for a board without one. Its input stays high, as if the
/// button were never pressed.
pub struct NoButton;

impl embedded_hal::digital::ErrorType for NoButton {
    type Error = Infallible;
}

impl Wait for NoButton {
    async fn wait_for_high(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn wait_for_low(&mut self) -> Result<(), Self::Error> {
        core::future::pending().await
    }

    async fn wait_for_rising_edge(&mut self) -> Result<(), Self::Error> {
        core::future::pending().await
    }

    async fn wait_for_falling_edge(&mut self) -> Result<(), Self::Error> {
        core::future::pending().await
    }

    async fn wait_for_any_edge(&mut self) -> Result<(), Self::Error> {
        core::future::pending().await
    }
}

/// The battery monitor for a board without sensing. It never has a reading.
pub struct NoBattery;

impl Battery for NoBattery {
    async fn millivolts(&mut self) -> Option<u16> {
        None
    }
}
