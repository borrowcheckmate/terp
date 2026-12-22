//! The repeater's settings, in the nRF52840's own flash.
//!
//! Writes go straight to the NVMC, which will need changing if we ever use
//! SoftDevice.
use alloc::vec::Vec;
use defmt::{Debug2Format, error, info};
use embassy_nrf::nvmc::{Nvmc, PAGE_SIZE};
use terp_repeater::{
    app::store::SettingsStore,
    platform::{Storage, storage::Error},
};

unsafe extern "C" {
    // The bounds of regions in `memory.x`. Only their addresses mean anything.
    static __spare_start: u8;
    static __littlefs_start: u8;
    static __littlefs_end: u8;
}

/// Keeps the repeater's settings in flash.
pub struct NrfStorage(SettingsStore<Nvmc<'static>>);

impl NrfStorage {
    /// Creates read-only storage until `initialize` allows saving.
    pub fn new(nvmc: Nvmc<'static>) -> Self {
        let start = &raw const __littlefs_start as u32;
        let end = &raw const __littlefs_end as u32;
        let spare = &raw const __spare_start as u32;
        let blocks = (end - start) as usize / PAGE_SIZE;
        Self(SettingsStore::nrf(nvmc, spare, start, blocks))
    }

    pub fn initialize(&mut self) {
        match self.0.open() {
            Ok(()) => info!("storage ready"),
            Err(error) => error!("storage initialization failed: {}", Debug2Format(&error)),
        }
    }
}

impl Storage for NrfStorage {
    fn read(&mut self, key: &str, buffer: &mut [u8]) -> Result<usize, Error> {
        self.0.read(key, buffer)
    }

    fn write_atomic(&mut self, key: &str, data: &[u8]) -> Result<(), Error> {
        self.0.write_atomic(key, data)
    }

    fn posts(&mut self) -> Result<Vec<Vec<u8>>, Error> {
        self.0.posts()
    }

    fn append_post(&mut self, post: &[u8]) -> Result<(), Error> {
        self.0.append_post(post)
    }

    fn forget_posts(&mut self) -> Result<(), Error> {
        self.0.forget_posts()
    }
}
