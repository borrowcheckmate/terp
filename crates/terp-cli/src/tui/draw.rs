//! The screens: a title, text, the list or buttons, and a line with the keys.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::Line;

use super::app::{App, Screen, Step};
use crate::firmware::PACKAGE;
use crate::nearby::board_of;

/// Differing settings listed, so that they fit on 80x24.
const DIFFERENCES: usize = 10;

/// Draws the screen, and returns where the choices are, for the mouse.
pub(super) fn draw(frame: &mut Frame, app: &App) -> Vec<(Rect, usize)> {
    let [title, _, body, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    let (heading, text, help) = content(app, usize::from(body.width));
    frame.render_widget(
        Line::from(format!("terp · {}", clean(&heading))).bold(),
        title,
    );
    frame.render_widget(Line::from(help).dim(), keys);

    let width = usize::from(body.width);
    let height = usize::from(body.height);
    let text: Vec<String> = text.iter().flat_map(|line| wrap(line, width)).collect();
    let choices = app.choices();
    // The choices keep a few lines, however long the text is.
    let reserved = match choices.len() {
        0 => 0,
        n => n.min(5) + 1,
    };
    let shown = text.len().min(height.saturating_sub(reserved));
    // Only the details scroll, to their last line at most.
    let first = if app.screen == Screen::Details {
        app.scroll.get().min(text.len() - shown)
    } else {
        0
    };
    app.scroll.set(first);
    for (line, y) in text.into_iter().skip(first).take(shown).zip(body.y..) {
        frame.render_widget(Line::from(line), Rect::new(body.x, y, body.width, 1));
    }
    let top = shown + usize::from(shown > 0);
    // Scrolls as far as needed to keep the selected choice on the screen.
    let skip = (app.selected + 1).saturating_sub(height.saturating_sub(top));
    let mut hits = Vec::new();
    let ys = (body.y..body.bottom()).skip(top);
    for ((i, choice), y) in choices.iter().enumerate().skip(skip).zip(ys) {
        let area = Rect::new(body.x, y, body.width, 1);
        let (mark, style) = if i == app.selected {
            (">", Style::new().reversed())
        } else {
            (" ", Style::new())
        };
        let line = format!("{mark} {}", clean(choice));
        frame.render_widget(Line::styled(line, style), area);
        hits.push((area, i));
    }
    hits
}

/// The title, the text above the choices and the keys of a screen.
fn content(app: &App, width: usize) -> (String, Vec<String>, &'static str) {
    let spin = ['|', '/', '-', '\\'][app.tick / 2 % 4];
    let name = &app.repeater;
    let mut text = Vec::new();
    let (title, help) = match app.screen {
        Screen::Scanning => {
            text.push(format!(
                "{spin} Scanning for companion radios over Bluetooth…"
            ));
            ("Choose your companion radio".into(), "Esc quit")
        }
        Screen::Companions => {
            text.push(if app.companions.is_empty() {
                "No companion radio found. Turn it on, bring it near this computer, and disconnect the MeshCore app from it.".into()
            } else {
                "Not listed? Turn it on, bring it near, and disconnect the MeshCore app.".into()
            });
            (
                "Choose your companion radio".into(),
                "Up/Down move · Enter choose · Esc quit",
            )
        }
        Screen::Connecting => {
            text.push(format!("{spin} Connecting to {}…", app.companion));
            text.push("The first time, this computer may ask for the companion's PIN.".into());
            ("Choose your companion radio".into(), "Esc quit")
        }
        Screen::Repeaters => {
            if app.repeaters.is_empty() {
                text.push("The companion has no repeater among its contacts. Wait for its advert, or add it in the app.".into());
            } else {
                text.push(format!("Filter: {}_", app.filter));
                if app.shown().is_empty() {
                    text.push("No repeater matches.".into());
                }
            }
            (
                "Choose the repeater".into(),
                "Type to filter · Up/Down move · Enter choose · Esc back",
            )
        }
        Screen::Password => {
            let hidden = "*".repeat(app.password.chars().count());
            text.push(format!("Admin password: {hidden}_"));
            (format!("Log in on {name}"), "Enter log in · Esc back")
        }
        Screen::LogIn => {
            text.push(if app.stopping {
                format!("{spin} Stopping…")
            } else {
                format!("{spin} Logging in over the mesh…")
            });
            (format!("Log in on {name}"), "Esc cancel")
        }
        Screen::Menu => {
            text.push("Logged in.".into());
            text.extend(received(app));
            (name.clone(), "Up/Down move · Enter choose · Esc back")
        }
        Screen::Status => {
            text.extend(app.status.iter().cloned());
            if !app.status.is_empty() {
                text.push(String::new());
            }
            if app.stopping {
                text.push(format!("{spin} Stopping…"));
            } else if app.loading {
                text.push(format!("{spin} Asking over the mesh…"));
            } else if !app.error.is_empty() {
                text.push(app.error.clone());
            }
            text.extend(received(app));
            let help = if app.loading {
                "Esc cancel"
            } else {
                "Up/Down move · Enter choose · Esc back"
            };
            (format!("Status of {name}"), help)
        }
        Screen::Details => {
            text.extend(app.details.iter().cloned());
            if app.stopping {
                text.push(format!("{spin} Stopping…"));
            } else if app.loading && app.question.0 == 0 {
                text.push(format!("{spin} Asking over the mesh…"));
            } else if app.loading {
                let (n, all) = app.question;
                text.push(format!("{spin} Question {n} of {all}"));
                text.push(bar(n, all, width));
            } else if !app.error.is_empty() {
                text.push(app.error.clone());
            }
            text.extend(received(app));
            let help = if app.loading {
                "Esc cancel"
            } else {
                "Up/Down scroll · Enter or Esc back"
            };
            (format!("Details of {name}"), help)
        }
        Screen::Reading => {
            if app.stopping {
                text.push(format!("{spin} Stopping…"));
            } else if app.question.0 == 0 {
                text.push(format!("{spin} Logging in over the mesh…"));
            } else {
                let (n, all) = app.question;
                text.push(format!("{spin} Question {n} of {all}"));
                text.push(bar(n, all, width));
            }
            text.extend(app.log.last().cloned());
            (format!("Reading {name}"), "Esc cancel")
        }
        Screen::Confirm => {
            if let Some((reading, file)) = &app.reading {
                text.extend([
                    format!("Board:    {}", reading.detail("board")),
                    format!("Version:  {}", reading.detail("version")),
                    format!("New:      {}", new_version(file)),
                    format!("Battery:  {}", reading.detail("battery")),
                ]);
            }
            text.push(String::new());
            text.extend(saved(app));
            // Warnings, and where the firmware came from.
            if let Some((_, from)) = &app.saved {
                text.extend(app.log.iter().skip(*from).cloned());
            }
            text.push("Stay near the repeater: the update goes over Bluetooth.".into());
            (
                format!("Update {name}?"),
                "Up/Down move · Enter choose · Esc cancel",
            )
        }
        Screen::Updating => {
            for (step, label) in [
                (Step::UpdateMode, "Update mode"),
                (Step::Sending, "Sending the firmware"),
                (Step::Restarting, "Restarting"),
                (Step::Checking, "Checking"),
            ] {
                let mark = match step {
                    _ if step < app.step => "[x]",
                    _ if step == app.step => "[>]",
                    _ => "[ ]",
                };
                text.push(format!("{mark} {label}"));
            }
            text.push(String::new());
            let (done, all) = match app.step {
                Step::UpdateMode => (0, 1),
                Step::Sending => app.sent,
                Step::Restarting => (1, 1),
                Step::Checking => app.question,
            };
            text.push(bar(done, all, width));
            text.extend(app.log.last().cloned());
            text.push(String::new());
            text.push(if app.warning {
                "Stop now? The repeater may be left waiting for its firmware, and doesn't repeat until it has it.".into()
            } else {
                format!("{spin} Keep this window open and stay near the repeater.")
            });
            (
                format!("Updating {name}"),
                if app.warning {
                    "Up/Down move · Enter choose · Esc keep updating"
                } else {
                    "Esc stop (asks first)"
                },
            )
        }
        Screen::Done => {
            if let Some((before, after, from)) = &app.updated {
                text.push(format!("{before} -> {after}"));
                // The library's verdict, or the settings that differ.
                let compared = &app.log[*from..];
                if app.error.is_empty() {
                    text.extend(compared.iter().cloned());
                } else {
                    text.push(app.error.clone());
                    text.push(String::new());
                    text.extend(compared.iter().take(DIFFERENCES).cloned());
                    if compared.len() > DIFFERENCES {
                        let more = compared.len() - DIFFERENCES;
                        text.push(format!("… and {more} more."));
                    }
                    text.push(String::new());
                }
            }
            text.extend(saved(app));
            text.extend(received(app));
            let check = if app.error.is_empty() {
                ""
            } else {
                ", but check these settings"
            };
            (format!("{name} is updated{check}"), "Enter close")
        }
        Screen::Unchecked => {
            text.push("The repeater got its firmware, but it couldn't be checked:".into());
            text.extend(app.unchecked.clone());
            text.push(String::new());
            text.push("Look for it in the MeshCore app, or check it again: that only logs in and compares.".into());
            text.extend(saved(app));
            text.extend(received(app));
            (
                "Installed, but not checked".into(),
                "Up/Down move · Enter choose · Esc close",
            )
        }
        Screen::Failed => {
            text.push(app.error.clone());
            text.push(String::new());
            text.extend(saved(app));
            if let Some((_, from)) = &app.saved {
                let new = &app.log[*from..];
                let tail = new.len().saturating_sub(5);
                // Where the downloaded file is, to send it again.
                let file = new[..tail].iter().filter(|l| l.starts_with("Firmware: "));
                text.extend(file.chain(&new[tail..]).cloned());
            }
            let title = if app.started {
                "The update failed"
            } else {
                "That didn't work"
            };
            (title.into(), "Up/Down move · Enter choose · Esc back")
        }
    };
    (title, text, help)
}

/// The messages that reached the companion meanwhile, which it won't show again.
fn received(app: &App) -> impl Iterator<Item = String> {
    app.log
        .iter()
        .filter(|l| l.starts_with("Received "))
        .cloned()
}

fn saved(app: &App) -> Option<String> {
    let (path, _) = app.saved.as_ref()?;
    Some(format!("Settings saved in {}", path.display()))
}

/// The version in the name of a published file, or else the name.
fn new_version(file: &str) -> String {
    board_of(file)
        .and_then(|board| {
            file.strip_prefix(&format!("terp-{board}-"))?
                .strip_suffix(PACKAGE)
        })
        .unwrap_or(file)
        .to_owned()
}

/// A progress bar in text, at most 40 wide.
fn bar(done: usize, all: usize, width: usize) -> String {
    let all = all.max(1);
    let done = done.min(all);
    let wide = width.saturating_sub(5).min(40);
    let full = done * wide / all;
    format!(
        "{}{} {:>3}%",
        "█".repeat(full),
        "░".repeat(wide - full),
        done * 100 / all
    )
}

/// Without control characters, which names and messages from the mesh may have.
pub(super) fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Lines of at most `width` characters, broken at spaces where it can.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = clean(text).chars().collect();
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut start = 0;
    while chars.len() - start > width {
        let space = (start + 1..=start + width).rev().find(|&i| chars[i] == ' ');
        let end = space.unwrap_or(start + width);
        lines.push(chars[start..end].iter().collect());
        start = end + usize::from(space.is_some());
    }
    lines.push(chars[start..].iter().collect());
    lines
}
