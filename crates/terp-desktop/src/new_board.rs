//! The forms that put Terp on a board: a new one, or one with the official
//! firmware.

use eframe::egui;
use terp_cli::setup::{Answers, BOARDS, Board, Country};

/// The choice of a board.
fn choose_board(ui: &mut egui::Ui, id: &str, board: &mut &'static Board) {
    let label = ui.label("Board");
    egui::ComboBox::from_id_salt(id)
        .selected_text(board.name)
        .show_ui(ui, |ui| {
            for one in &BOARDS {
                ui.selectable_value(board, one, one.name);
            }
        })
        .response
        .labelled_by(label.id);
}

/// Asks `question` with a yes and a cancel. Returns true for a yes; `asking`
/// ends with either.
fn confirm(ui: &mut egui::Ui, question: &str, yes: &str, asking: &mut bool) -> bool {
    ui.label(question);
    ui.horizontal(|ui| {
        let yes = ui.button(yes).clicked();
        if yes || ui.button("Cancel").clicked() {
            *asking = false;
        }
        yes
    })
    .inner
}

/// The form for a repeater with the official firmware.
pub struct Switch {
    pub board: &'static Board,
    /// Waits for a yes.
    asking: bool,
}

impl Default for Switch {
    fn default() -> Self {
        Self {
            board: &BOARDS[0],
            asking: false,
        }
    }
}

impl Switch {
    /// Shows it. Returns true when the owner has said yes, for `port`.
    pub fn show(&mut self, ui: &mut egui::Ui, port: &str) -> bool {
        ui.label(
            "Puts Terp on a repeater with the official firmware. It first saves a backup, with \
             the private key, in your own folder. Terp then takes over the key and the settings. \
             It uses the file named above, or the newest.",
        );
        let before = self.board;
        ui.horizontal(|ui| choose_board(ui, "switch board", &mut self.board));
        if before != self.board {
            self.asking = false;
        }
        if !self.asking {
            let button = egui::Button::new("Back up and switch");
            self.asking = ui.add_enabled(!port.is_empty(), button).clicked();
            return false;
        }
        let question = format!(
            "Switch the {} on {port} to Terp? The repeater is away for some minutes.",
            self.board.name
        );
        confirm(ui, &question, "Yes, switch", &mut self.asking)
    }
}

/// The answers so far.
pub struct Form {
    pub answers: Answers,
    /// Waits for a yes.
    asking: bool,
    error: Option<String>,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            answers: Answers::new(&BOARDS[0]),
            asking: false,
            error: None,
        }
    }
}

impl Form {
    /// Shows the form. Returns true when the owner has said yes to installing
    /// on `port`.
    pub fn show(&mut self, ui: &mut egui::Ui, port: &str) -> bool {
        ui.label(
            "Puts Terp with your settings on a board on a USB cable. \
             For a board that has other firmware, or none. \
             It uses the file named above, or the newest.",
        );
        egui::Grid::new("new board")
            .num_columns(2)
            .show(ui, |ui| self.fields(ui));
        ui.label(
            "At most 500 mW (27 dBm e.r.p.) may be radiated: with 22 dBm, use an antenna of at most 7 dBi.",
        );
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if !self.asking {
            let button = egui::Button::new("Install on the board");
            if ui.add_enabled(!port.is_empty(), button).clicked() {
                self.error = self.answers.settings().err();
                self.asking = self.error.is_none();
            }
            return false;
        }
        let question = format!(
            "Install Terp on the {} on {port}? It replaces the firmware that is on it.",
            self.answers.board.name
        );
        confirm(ui, &question, "Yes, install", &mut self.asking)
    }

    fn fields(&mut self, ui: &mut egui::Ui) {
        let answers = &mut self.answers;
        let before = answers.board;
        choose_board(ui, "new board", &mut answers.board);
        ui.end_row();
        if before != answers.board {
            answers.low_voltage = answers.board.solar;
            // The yes was for another board.
            self.asking = false;
        }

        let label = ui.label("Country");
        ui.horizontal(|ui| {
            for (country, name) in [
                (Country::Netherlands, "Netherlands"),
                (Country::UnitedKingdom, "United Kingdom"),
            ] {
                ui.radio_value(&mut answers.country, country, name)
                    .labelled_by(label.id);
            }
        });
        ui.end_row();

        let mut text = |label: &str, value: &mut String, hint: &str| {
            let label = ui.label(label);
            ui.add(egui::TextEdit::singleline(value).hint_text(hint))
                .labelled_by(label.id);
            ui.end_row();
        };
        text("Name", &mut answers.name, "");
        text(
            "Admin password",
            &mut answers.password,
            "At most 15 characters",
        );
        text(
            "Latitude",
            &mut answers.lat,
            "Leave empty to keep it private",
        );
        text("Longitude", &mut answers.lon, "");
        text("Transmit power (dBm)", &mut answers.power, "");
        text(
            "More regions",
            &mut answers.regions,
            "Such as nl-ut. The country's own are added",
        );
        if answers.board.esp_flash_mb.is_some() {
            text("Wi-Fi name", &mut answers.wifi_name, "Leave empty for none");
            text("Wi-Fi password", &mut answers.wifi_password, "");
        }
        ui.label("Solar or battery");
        ui.checkbox(
            &mut answers.low_voltage,
            "Sleep when the battery is almost empty",
        );
        ui.end_row();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{Action, ActionRequest, NodeId, TreeId};

    /// Draws a form after pressing the button named `press`. Returns what
    /// it returned, and the names on it.
    fn draw(
        ctx: &egui::Context,
        mut show: impl FnMut(&mut egui::Ui) -> bool,
        press: &str,
    ) -> (bool, Vec<String>) {
        ctx.enable_accesskit();
        let mut run = |events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut yes = false;
            let mut output = ctx.run_ui(input, |ui| yes |= show(ui));
            output.textures_delta.clear();
            let nodes = output.platform_output.accesskit_update.unwrap().nodes;
            let named = nodes
                .into_iter()
                .filter_map(|(id, node)| Some((id, node.label().or(node.value())?.to_owned())));
            (yes, named.collect::<Vec<(NodeId, String)>>())
        };
        let (_, nodes) = run(vec![]);
        let events = nodes
            .iter()
            .filter(|(_, name)| name == press)
            .map(|(id, _)| {
                egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Click,
                    target_tree: TreeId::ROOT,
                    target_node: *id,
                    data: None,
                })
            });
        let (yes, _) = run(events.collect());
        let (_, nodes) = run(vec![]);
        (yes, nodes.into_iter().map(|(_, name)| name).collect())
    }

    #[test]
    fn asks_only_when_the_answers_are_right_and_installs_only_after_a_yes() {
        let ctx = egui::Context::default();
        let mut form = Form::default();
        let (yes, names) = draw(&ctx, |ui| form.show(ui, "/dev/x"), "Install on the board");
        assert!(!yes && names.iter().any(|n| n.contains("Give the repeater a name")));
        assert!(!names.iter().any(|n| n == "Yes, install"));

        form.answers.name = "Dak".into();
        form.answers.password = "geheim123".into();
        let (yes, names) = draw(&ctx, |ui| form.show(ui, "/dev/x"), "Install on the board");
        assert!(
            !yes && names
                .iter()
                .any(|n| n.contains("Terp on the RAK4631 on /dev/x?"))
        );
        let (yes, names) = draw(&ctx, |ui| form.show(ui, "/dev/x"), "Cancel");
        assert!(!yes && !names.iter().any(|n| n == "Yes, install"));

        draw(&ctx, |ui| form.show(ui, "/dev/x"), "Install on the board");
        let (yes, names) = draw(&ctx, |ui| form.show(ui, "/dev/x"), "Yes, install");
        assert!(yes && !names.iter().any(|n| n == "Yes, install"));
    }

    #[test]
    fn a_switch_asks_first() {
        let ctx = egui::Context::default();
        let mut form = Switch::default();
        let mut press = |button| draw(&ctx, |ui| form.show(ui, "/dev/x"), button);
        let (yes, names) = press("Back up and switch");
        assert!(
            !yes && names
                .iter()
                .any(|n| n.starts_with("Switch the RAK4631 on /dev/x"))
        );
        assert!(!press("Cancel").0);
        press("Back up and switch");
        let (yes, names) = press("Yes, switch");
        assert!(yes && !names.iter().any(|n| n == "Yes, switch"));
    }

    #[test]
    fn only_a_heltec_with_wifi_asks_for_it() {
        let ctx = egui::Context::default();
        let mut form = Form::default();
        let asks = |form: &mut Form| {
            draw(&ctx, |ui| form.show(ui, "/dev/x"), "")
                .1
                .iter()
                .any(|n| n == "Wi-Fi name")
        };
        assert!(!asks(&mut form));
        form.answers.board = BOARDS.iter().find(|b| b.id == "heltec-v3").unwrap();
        assert!(asks(&mut form));
    }
}
