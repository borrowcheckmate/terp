//! `terp`: manage a repeater. The library also has the screens of `terp tui`,
//! so tests can run them against simulated radios.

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
pub mod tui;
pub mod update;
