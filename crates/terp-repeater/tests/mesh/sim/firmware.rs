//! The firmwares a simulated node can run, and the settings they get.
use super::{SimPlatform, SimRadio, World, random_seed};
use crate::console::SimConsole;
use std::{
    cell::{Cell, RefCell},
    future::pending,
    rc::Rc,
};
use terp_repeater::{
    Repeater,
    app::{config::AppConfig, settings_block},
    platform::{
        Battery, NoButton, NoDisplay, Storage,
        led::NoLed,
        sensors::{SensorReadings, SensorValue, Sensors},
        storage,
    },
};

/// The firmware a simulated node runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Firmware {
    Ours,
    /// Ours with the regions of the Dutch setup.
    OursDutch,
    /// Ours as installed: nothing saved yet, and an image with this text filled
    /// into its block of settings.
    Filled(&'static str),
    /// The official repeater with its default settings.
    #[cfg(official)]
    Official,
    /// The official repeater with the Dutch setup.
    #[cfg(official)]
    OfficialDutch,
    /// The official room server with its default settings.
    #[cfg(official)]
    OfficialRoom,
}

impl Firmware {
    /// The same firmware with the Dutch setup.
    pub fn in_dutch_setup(self) -> Self {
        match self {
            Self::Ours | Self::OursDutch => Self::OursDutch,
            Self::Filled(_) => self,
            #[cfg(official)]
            Self::Official | Self::OfficialDutch => Self::OfficialDutch,
            #[cfg(official)]
            Self::OfficialRoom => self,
        }
    }

    pub fn is_dutch(self) -> bool {
        match self {
            Self::Ours | Self::Filled(_) => false,
            Self::OursDutch => true,
            #[cfg(official)]
            Self::Official | Self::OfficialRoom => false,
            #[cfg(official)]
            Self::OfficialDutch => true,
        }
    }

    /// Whether it is this firmware rather than the official one.
    pub fn is_ours(self) -> bool {
        matches!(self, Self::Ours | Self::OursDutch | Self::Filled(_))
    }
}

/// Saved settings without regions, as a new repeater starts with some and most
/// messages in the tests have none.
pub const NO_REGIONS: &str = "region.*=true";
/// The regions of a new repeater. With our defaults, that is the Dutch setup.
pub const DUTCH_REGIONS: &str = include_str!("../../../../../profiles/new-repeater.conf");
/// The same setup, as commands for the official repeater.
#[cfg(official)]
pub const DUTCH_COMMANDS: &str = include_str!("../official/dutch.txt");

/// The posts a node has in flash, which it finds again after a restart.
pub type SimPosts = Rc<RefCell<Vec<Vec<u8>>>>;

pub struct SimStorage {
    pub settings: SimSettings,
    pub posts: SimPosts,
}

/// The settings a node finds in flash or in its image.
#[derive(Clone, Copy)]
pub enum SimSettings {
    Saved(&'static str),
    Filled(&'static str),
}

impl Storage for SimStorage {
    fn read(&mut self, _: &str, buffer: &mut [u8]) -> Result<usize, storage::Error> {
        let SimSettings::Saved(settings) = self.settings else {
            return Err(storage::Error::NotFound);
        };
        // Every setting, as a real repeater saves them: one that is missing gets
        // the default of an old version. The identity comes from the platform.
        let defaults = AppConfig::generated_defaults([0; 32]).export_config(false);
        let mut saved: String = defaults
            .lines()
            .filter(|line| !line.starts_with("identity.") && !line.starts_with("node.name="))
            .flat_map(|line| [line, "\n"])
            .collect();
        saved.push_str(settings);
        let settings = saved.as_bytes();
        buffer[..settings.len()].copy_from_slice(settings);
        Ok(settings.len())
    }

    fn write_atomic(&mut self, _: &str, _: &[u8]) -> Result<(), storage::Error> {
        Ok(())
    }

    fn settings_block(&mut self) -> Vec<u8> {
        match self.settings {
            SimSettings::Saved(_) => settings_block::image(),
            SimSettings::Filled(text) => settings_block::filled(text.as_bytes()).unwrap(),
        }
    }

    fn posts(&mut self) -> Result<Vec<Vec<u8>>, storage::Error> {
        Ok(self.posts.borrow().clone())
    }

    fn append_post(&mut self, post: &[u8]) -> Result<(), storage::Error> {
        self.posts.borrow_mut().push(post.to_vec());
        Ok(())
    }
}

struct Measured(Rc<World>);

impl Sensors for Measured {
    async fn sample(&mut self, readings: &mut SensorReadings) {
        if let Some((_, temperature)) = self.0.measured.get() {
            readings.push(2, SensorValue::Temperature(temperature));
        }
    }
}

impl Battery for Measured {
    async fn millivolts(&mut self) -> Option<u16> {
        self.0.measured.get().map(|(battery, _)| battery)
    }
}

pub async fn run_repeater(
    world: Rc<World>,
    node: usize,
    seed: u32,
    mut console: SimConsole,
    storage: SimStorage,
) {
    let platform = SimPlatform {
        world: world.clone(),
        node,
        seed,
        random: Cell::new(random_seed(seed, node)),
        clock_offset_s: Cell::new(None),
    };
    let mut radio = SimRadio::new(world.clone(), node);
    Repeater::new(
        platform,
        storage,
        &mut radio,
        &mut console,
        &mut NoDisplay,
        &mut NoButton,
        &mut Measured(world.clone()),
        &mut Measured(world),
        &mut NoLed,
    )
    .run(false, pending::<()>(), || {})
    .await;
}
