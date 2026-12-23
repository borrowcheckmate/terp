//! A window to manage a Terp or MeshCore repeater on a USB cable, and to
//! update it over USB or Bluetooth, also without internet.

// No terminal beside the window on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod new_board;
mod repeater;
mod work;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};
use terp_cli::commands::Outcome;
use terp_cli::settings::{Kind, Level};
use terp_cli::{firmware, install, switch};
use work::{Shared, State};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([760.0, 720.0])
            .with_min_inner_size([520.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native("Terp", options, Box::new(|_| Ok(Box::new(App::new()))))
}

struct App {
    shared: Shared,
    ports: Vec<String>,
    port: String,
    ports_read: Option<Instant>,
    /// The firmware file; empty for the newest.
    file: String,
    /// The update that waits for a yes: over Bluetooth or not.
    asking: Option<bool>,
    new_board: new_board::Form,
    switch: new_board::Switch,
}

impl App {
    fn new() -> Self {
        let shared = Shared::default();
        if let Ok(folder) = firmware::folder() {
            shared.lock().kept = firmware::kept(&folder);
        }
        Self {
            shared,
            ports: Vec::new(),
            port: String::new(),
            ports_read: None,
            file: String::new(),
            asking: None,
            new_board: new_board::Form::default(),
            switch: new_board::Switch::default(),
        }
    }

    /// Looks at the USB ports every two seconds, but never during an update,
    /// when the board comes and goes.
    fn find_ports(&mut self, ctx: &egui::Context, busy: bool) {
        const EVERY: Duration = Duration::from_secs(2);
        if !busy && self.ports_read.is_none_or(|t| t.elapsed() >= EVERY) {
            self.ports = install::ports();
            self.ports_read = Some(Instant::now());
            if !self.ports.contains(&self.port) {
                self.port = self.ports.first().cloned().unwrap_or_default();
                self.shared.lock().repeater = None;
            }
        }
        ctx.request_repaint_after(EVERY);
    }

    fn read(&self, ctx: &egui::Context) {
        let (port, ctx) = (self.port.clone(), ctx.clone());
        self.shared.start(
            "Reading the repeater…",
            move || ctx.request_repaint(),
            move |shared, _| {
                let read = repeater::read(&port, &mut install::open(&port)?)?;
                shared.lock().repeater = Some(read);
                Ok(())
            },
        );
    }

    fn save_settings(&self, ctx: &egui::Context, repeater: &repeater::Repeater) {
        let (port, settings) = (repeater.port.clone(), repeater.settings.clone());
        let ctx = ctx.clone();
        self.shared.start(
            "Saving the settings…",
            move || ctx.request_repaint(),
            move |shared, log| {
                let mut console = install::open(&port)?;
                let saved = repeater::save(&settings, &mut console, log);
                // Read back also after a refusal, to show what it has now.
                let read = repeater::read(&port, &mut console)?;
                shared.lock().repeater = Some(read);
                saved
            },
        );
    }

    fn download(&self, ctx: &egui::Context) {
        let ctx = ctx.clone();
        self.shared.start(
            "Downloading the firmware…",
            move || ctx.request_repaint(),
            |shared, _| {
                let folder = firmware::folder()?;
                let result = firmware::download(&folder, &firmware::curl);
                shared.lock().kept = firmware::kept(&folder);
                result.map(|_| ())
            },
        );
    }

    fn update(&self, ctx: &egui::Context, bluetooth: bool) {
        let ctx = ctx.clone();
        let port = Some(self.port.clone()).filter(|p| !p.is_empty());
        let file = self.chosen_file();
        self.shared.start(
            "Updating. Leave the repeater connected and this window open.",
            move || ctx.request_repaint(),
            move |shared, log| {
                // It may come back with other settings and another version.
                shared.lock().repeater = None;
                let outcome = match (&port, bluetooth) {
                    (_, true) => install::over_bluetooth(port.as_deref(), file.as_deref(), log),
                    (Some(port), false) => install::over_usb(port, file.as_deref(), log),
                    (None, false) => Err("No repeater found on USB.".into()),
                }?;
                if let Ok(folder) = firmware::folder() {
                    shared.lock().kept = firmware::kept(&folder);
                }
                finish(outcome)
            },
        );
    }

    fn switch(&self, ctx: &egui::Context) {
        let (ctx, port) = (ctx.clone(), self.port.clone());
        let (board, file) = (self.switch.board, self.chosen_file());
        self.shared.start(
            "Switching to Terp. Leave the repeater connected and this window open.",
            move || ctx.request_repaint(),
            move |shared, log| {
                shared.lock().repeater = None;
                let folder = switch::home()?;
                finish(switch::switch(&port, board, file.as_deref(), &folder, log)?)
            },
        );
    }

    /// The chosen firmware file; `None` for the newest.
    fn chosen_file(&self) -> Option<PathBuf> {
        Some(self.file.trim())
            .filter(|f| !f.is_empty())
            .map(PathBuf::from)
    }

    fn install(&self, ctx: &egui::Context) {
        let (ctx, port) = (ctx.clone(), self.port.clone());
        let (answers, file) = (self.new_board.answers.clone(), self.chosen_file());
        self.shared.start(
            "Installing. Leave the board connected and this window open.",
            move || ctx.request_repaint(),
            move |shared, log| {
                shared.lock().repeater = None;
                let outcome = terp_cli::new_board::install(&port, &answers, file.as_deref(), log)?;
                if let Ok(folder) = firmware::folder() {
                    shared.lock().kept = firmware::kept(&folder);
                }
                finish(outcome)
            },
        );
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let shared = self.shared.clone();
        let busy = shared.lock().busy;
        // Closing during an update would break it off.
        if busy.is_some() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .first()
                .map(|f| f.path().display().to_string())
        });
        if let (Some(path), None) = (dropped, busy) {
            self.file = path;
        }
        let (mut read, mut save) = (false, None);
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                let mut state = shared.lock();
                ui.add_enabled_ui(busy.is_none(), |ui| {
                    self.repeater(ui, &mut state);
                    ui.horizontal(|ui| {
                        let button = egui::Button::new("Read the repeater");
                        read = ui.add_enabled(!self.port.is_empty(), button).clicked();
                        if let Some(repeater) = &state.repeater {
                            let changed = repeater.settings.iter().any(|s| s.changed());
                            let button = egui::Button::new("Save the changes");
                            if ui.add_enabled(changed, button).clicked() {
                                save = Some(repeater.clone());
                            }
                        }
                    });
                    ui.separator();
                });
                let snapshot = State {
                    kept: state.kept.clone(),
                    ..State::default()
                };
                drop(state);
                // Without the lock: its buttons start work.
                ui.add_enabled_ui(busy.is_none(), |ui| {
                    self.firmware(ui, &snapshot);
                    ui.separator();
                    ui.collapsing("New board", |ui| {
                        if self.new_board.show(ui, &self.port) {
                            self.install(ui.ctx());
                        }
                    });
                    ui.collapsing("Switch from the official firmware", |ui| {
                        if self.switch.show(ui, &self.port) {
                            self.switch(ui.ctx());
                        }
                    });
                });
                ui.separator();
                let state = shared.lock();
                if let Some(busy) = state.busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(busy);
                    });
                }
                if let Some(error) = &state.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.label(RichText::new(&state.log).monospace());
            });
        });
        if read {
            self.read(&ctx);
        }
        if let Some(repeater) = save {
            self.save_settings(&ctx, &repeater);
        }
    }

    fn repeater(&mut self, ui: &mut egui::Ui, state: &mut State) {
        ui.heading("Repeater on USB");
        ui.horizontal(|ui| {
            let before = self.port.clone();
            let shown = match self.port.as_str() {
                "" => "None found",
                port => port,
            };
            egui::ComboBox::from_label("Port")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    for port in &self.ports {
                        ui.selectable_value(&mut self.port, port.clone(), port);
                    }
                });
            if before != self.port {
                state.repeater = None;
            }
        });
        let Some(repeater) = &mut state.repeater else {
            ui.label("Connect a repeater with a USB cable, then read it. Nothing is changed.");
            return;
        };
        ui.label(format!("{} with {}", repeater.board, repeater.version));
        ui.label(RichText::new(&repeater.public_key).monospace().small());
        for check in &repeater.checks {
            let (word, colour) = match check.level {
                Level::Ok => ("OK", Color32::from_rgb(0x2e, 0x9e, 0x5b)),
                Level::Warn => ("Note", Color32::from_rgb(0xc9, 0x7a, 0x12)),
                Level::Fail => ("Failed", Color32::from_rgb(0xd6, 0x3b, 0x3b)),
            };
            ui.horizontal(|ui| {
                ui.colored_label(colour, word);
                ui.label(format!("{}: {}", check.part, check.detail));
            });
        }
        ui.add_space(8.0);
        egui::Grid::new("settings").num_columns(2).show(ui, |ui| {
            for setting in &mut repeater.settings {
                let label = ui.label(setting.field.label);
                match setting.field.kind {
                    Kind::Text => {
                        ui.text_edit_singleline(&mut setting.edited)
                            .labelled_by(label.id);
                    }
                    Kind::Choice(choices) => {
                        egui::ComboBox::from_id_salt(setting.field.key)
                            .selected_text(&setting.edited)
                            .show_ui(ui, |ui| {
                                for choice in choices {
                                    ui.selectable_value(
                                        &mut setting.edited,
                                        (*choice).to_owned(),
                                        *choice,
                                    );
                                }
                            })
                            .response
                            .labelled_by(label.id);
                    }
                }
                ui.end_row();
            }
        });
    }

    fn firmware(&mut self, ui: &mut egui::Ui, state: &State) {
        ui.heading("Update");
        ui.label("For nRF boards, such as the RAK4631. The key and settings stay, and are checked afterwards.");
        ui.horizontal(|ui| {
            let label = ui.label("File");
            ui.add(
                egui::TextEdit::singleline(&mut self.file)
                    .hint_text("The newest for this board, or drop a file here")
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(label.id);
        });
        if let Some(bluetooth) = self.asking {
            let how = if bluetooth { "Bluetooth" } else { "USB" };
            ui.label(format!(
                "Update over {how} now? The repeater is away for some minutes."
            ));
            ui.horizontal(|ui| {
                if ui.button("Yes, update").clicked() {
                    self.asking = None;
                    let ctx = ui.ctx().clone();
                    self.update(&ctx, bluetooth);
                }
                if ui.button("No").clicked() {
                    self.asking = None;
                }
            });
        } else {
            ui.horizontal(|ui| {
                let usb = egui::Button::new("Update over USB");
                if ui.add_enabled(!self.port.is_empty(), usb).clicked() {
                    self.asking = Some(false);
                }
                if ui.button("Update over Bluetooth").clicked() {
                    self.asking = Some(true);
                }
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Download firmware for all boards").clicked() {
                self.download(ui.ctx());
            }
            ui.label(match state.kept.len() {
                0 => "Nothing on this computer yet.".to_owned(),
                n => format!("{n} files on this computer, for updates without internet."),
            });
        });
        ui.collapsing("Files on this computer", |ui| {
            for name in &state.kept {
                ui.label(RichText::new(name).monospace().small());
            }
        });
    }
}

/// How work that ended is shown.
fn finish(outcome: Outcome) -> Result<(), String> {
    match outcome {
        Outcome::Done => Ok(()),
        Outcome::Refused => Err("Done, but not all is as expected. See the lines below.".into()),
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let busy = self.shared.lock().busy.is_some();
        self.find_ports(ui.ctx(), busy);
        self.show(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::accesskit::Role;
    use repeater::{Repeater, Setting};
    use terp_cli::settings::{FIELDS, checks};

    fn app() -> App {
        App {
            shared: Shared::default(),
            ports: vec!["/dev/x".into()],
            port: "/dev/x".into(),
            ports_read: None,
            file: String::new(),
            asking: None,
            new_board: new_board::Form::default(),
            switch: new_board::Switch::default(),
        }
    }

    fn repeater() -> Repeater {
        let settings = FIELDS.iter().map(|field| Setting {
            field,
            saved: "1".into(),
            edited: "1".into(),
        });
        Repeater {
            port: "/dev/x".into(),
            board: "RAK4631".into(),
            version: "Terp 0.3.2".into(),
            public_key: "ab".repeat(32),
            checks: checks("radio: OK started\r\nheard: WARN nothing yet"),
            settings: settings.collect(),
        }
    }

    /// The buttons a screen reader finds, and whether each can be pressed.
    fn buttons(app: &mut App) -> Vec<(String, bool)> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| app.show(ui));
        output.textures_delta.clear();
        let nodes = output.platform_output.accesskit_update.unwrap().nodes;
        nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button)
            .filter_map(|(_, node)| Some((node.label()?.to_owned(), !node.is_disabled())))
            .collect()
    }

    fn enabled(app: &mut App, button: &str) -> Option<bool> {
        let buttons = buttons(app);
        buttons.iter().find(|(b, _)| b == button).map(|(_, on)| *on)
    }

    #[test]
    fn saving_needs_a_change() {
        let mut app = app();
        assert_eq!(enabled(&mut app, "Read the repeater"), Some(true));
        assert_eq!(enabled(&mut app, "Save the changes"), None);
        app.shared.lock().repeater = Some(repeater());
        assert_eq!(enabled(&mut app, "Save the changes"), Some(false));
        let shared = app.shared.clone();
        shared.lock().repeater.as_mut().unwrap().settings[0].edited = "2".into();
        assert_eq!(enabled(&mut app, "Save the changes"), Some(true));
    }

    #[test]
    fn an_update_asks_first_and_nothing_starts_during_work() {
        let mut app = app();
        assert_eq!(enabled(&mut app, "Yes, update"), None);
        app.asking = Some(false);
        assert_eq!(enabled(&mut app, "Yes, update"), Some(true));
        app.shared.lock().busy = Some("Updating");
        assert!(buttons(&mut app).iter().all(|(_, on)| !on));
    }
}
