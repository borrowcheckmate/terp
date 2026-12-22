//! The room's settings, their text and the commands for them.
use crate::app::{AppContext, config};
use crate::platform::{Platform, Storage};
use alloc::{format, string::String};
use core::fmt::Write;

const MAX_PASSWORD_LEN: usize = 15;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomSettings {
    pub on: bool,
    /// Empty for the repeater's name with ` Room` after it.
    pub name: String,
    /// For members who post. Empty lets everyone in.
    pub password: String,
    /// Whether someone with a wrong password may read.
    pub read_only: bool,
}

impl RoomSettings {
    pub fn set(&mut self, key: &str, value: &str) -> Option<()> {
        match key {
            "room" => self.on = config::parse_on_off(value)?,
            "room.name" if value.is_empty() => self.name.clear(),
            "room.name" => self.name = config::fit_node_name(value).ok()?,
            "room.password" if value.len() <= MAX_PASSWORD_LEN => self.password = value.into(),
            "room.read.only" => self.read_only = config::parse_on_off(value)?,
            _ => return None,
        }
        Some(())
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        Some(match key {
            "room" => config::on_off(self.on),
            "room.name" => &self.name,
            "room.password" => &self.password,
            "room.read.only" => config::on_off(self.read_only),
            _ => return None,
        })
    }

    /// The settings as lines, or only those that differ from `defaults`.
    pub fn write(&self, defaults: Option<&Self>, redact: bool, out: &mut String) {
        for key in ["room", "room.name", "room.password", "room.read.only"] {
            let value = self.get(key).unwrap_or_default();
            if defaults.is_some_and(|defaults| defaults.get(key) == Some(value)) {
                continue;
            }
            let hidden = redact && key == "room.password" && !value.is_empty();
            let _ = writeln!(out, "{key}={}", if hidden { "<redacted>" } else { value });
        }
    }

    /// The name others see.
    pub fn shown_name(&self, node_name: &str) -> String {
        if self.name.is_empty() {
            format!("{node_name} Room")
        } else {
            self.name.clone()
        }
    }
}

/// `set room…`, or `None` if it's another setting.
pub async fn set<P: Platform, S: Storage>(
    text: &str,
    context: &AppContext<P, S>,
) -> Option<String> {
    let (key, value) = text.split_once(' ').unwrap_or((text, ""));
    if key != "room" && !key.starts_with("room.") {
        return None;
    }
    let result = context
        .update_config(|config| {
            config
                .room_mut()
                .set(key, value.trim())
                .ok_or(config::ConfigError::InvalidRoomSetting)
        })
        .await;
    Some(match result {
        Ok(()) => String::from("OK"),
        Err(error) => format!("Error: {error}"),
    })
}
