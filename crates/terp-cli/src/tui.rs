//! `terp tui`: updates a repeater over the air, one screen per step. It does
//! what `terp nearby` does with `--firmware`, without options to know.

use std::io::{Write, stdout};
use std::path::Path;
use std::sync::mpsc::{TryRecvError, channel};
use std::time::Duration;

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind,
};
use ratatui::crossterm::execute;

use crate::nearby::{Firmware, WAITING, command};
use app::App;
use work::Command;

mod app;
mod draw;
#[cfg(test)]
mod tests;
mod work;

const USAGE: &str = "Usage: terp tui [--firmware <file>-dfu-ota.zip]";

/// Runs `terp tui` with the arguments after `tui`.
pub fn main(args: &[String]) -> Result<(), String> {
    let firmware = match args {
        [] => None,
        [flag, file] if flag == "--firmware" => Some(command::load(file)?),
        _ => return Err(USAGE.into()),
    };
    let fail = |e: std::io::Error| format!("Can't use this terminal: {e}");
    let mut terminal = ratatui::try_init().map_err(fail)?;
    // ratatui's panic hook restores the rest.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(stdout(), DisableMouseCapture);
        hook(info);
    }));
    let mut app = App::default();
    let result = execute!(stdout(), EnableMouseCapture)
        .map_err(fail)
        .and_then(|()| screens(&mut terminal, firmware, &mut app));
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
    // What happened went with the screens, so it goes to the terminal.
    print_log(&app, &mut stdout());
    result
}

fn print_log(app: &App, out: &mut impl Write) {
    for line in &app.history {
        let _ = writeln!(out, "{}", draw::clean(line));
    }
}

fn screens(
    terminal: &mut DefaultTerminal,
    firmware: Option<Firmware>,
    app: &mut App,
) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("Can't use this terminal: {e}");
    let (commands, asked) = channel();
    let (tell, events) = channel();
    let worker = std::thread::spawn(move || {
        work::work(
            &mut work::Bluetooth::default(),
            &mut work::newest,
            firmware.as_ref(),
            Path::new("."),
            &asked,
            &tell,
        );
    });
    let _ = commands.send(Command::Scan);
    while !app.quit {
        let mut hits = Vec::new();
        terminal
            .draw(|frame| hits = draw::draw(frame, app))
            .map_err(fail)?;
        app.tick = app.tick.wrapping_add(1);
        // Input first: it belongs to what was just drawn.
        if event::poll(Duration::from_millis(100)).map_err(fail)? {
            let command = match event::read().map_err(fail)? {
                Event::Key(key) if key.kind != KeyEventKind::Release => app.key(key),
                Event::Mouse(mouse) => app.mouse(mouse, &hits),
                _ => None,
            };
            if let Some(command) = command {
                let _ = commands.send(command);
            }
        }
        loop {
            match events.try_recv() {
                Ok(event) => app.event(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    return Err("terp stopped working: this is a bug.".into());
                }
            }
        }
    }
    if app.stopped {
        return Err(format!("Stopped during the update. {WAITING}"));
    }
    // Lets it log out and disconnect. A busy one ends with the program.
    drop(commands);
    if app.idle() {
        let _ = worker.join();
    }
    Ok(())
}
