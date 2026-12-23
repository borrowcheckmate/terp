//! `terp`: manage a repeater on a USB cable. The parts that don't touch the
//! terminal, so a desktop app can use them later.

pub mod ble_dfu;
pub mod bluetooth;
pub mod commands;
pub mod companion;
pub mod console;
pub mod dfu;
mod esp;
pub mod firmware;
pub mod install;
pub mod nearby;
pub mod new_board;
pub mod package;
pub mod settings;
pub mod settings_block;
pub mod setup;
pub mod switch;
pub mod update;
