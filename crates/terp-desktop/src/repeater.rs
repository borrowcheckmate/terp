//! What the window shows of a repeater, and changing its settings.

use std::io::{Read, Write};

use terp_cli::console::Console;
use terp_cli::settings::{Check, FIELDS, Field, checks, set_command};

/// A setting with the value the repeater has and the one in the form.
#[derive(Clone)]
pub struct Setting {
    pub field: &'static Field,
    pub saved: String,
    pub edited: String,
}

impl Setting {
    pub fn changed(&self) -> bool {
        self.edited.trim() != self.saved
    }
}

/// A repeater as it was when it was last read.
#[derive(Clone)]
pub struct Repeater {
    pub port: String,
    pub board: String,
    pub version: String,
    pub public_key: String,
    pub checks: Vec<Check>,
    /// Only the settings its firmware has.
    pub settings: Vec<Setting>,
}

/// Reads all of it from the repeater on `port`.
pub fn read<P: Read + Write>(port: &str, console: &mut Console<P>) -> Result<Repeater, String> {
    let fail = |e: terp_cli::console::Error| e.to_string();
    let plain = |text: String| text.trim().trim_start_matches("> ").to_owned();
    let version = plain(console.command("ver").map_err(fail)?);
    let board = plain(console.command("board").map_err(fail)?);
    let public_key = console.get("public.key").map_err(fail)?.unwrap_or_default();
    let mut settings = Vec::new();
    for field in FIELDS {
        if let Some(saved) = console.get(field.key).map_err(fail)? {
            settings.push(Setting {
                field,
                edited: saved.clone(),
                saved,
            });
        }
    }
    Ok(Repeater {
        port: port.to_owned(),
        board,
        version,
        public_key,
        checks: checks(&console.command("selftest").map_err(fail)?),
        settings,
    })
}

/// Sends the changed settings and says what became of each. Checks all of
/// them first, so that a typing error changes nothing.
pub fn save<P: Read + Write>(
    settings: &[Setting],
    console: &mut Console<P>,
    out: &mut dyn Write,
) -> Result<(), String> {
    let mut commands = Vec::new();
    for setting in settings.iter().filter(|s| s.changed()) {
        let label = setting.field.label;
        let command = set_command(setting.field, &setting.edited)
            .map_err(|why| format!("{label}: {why}."))?;
        commands.push((label, command));
    }
    let mut refused = 0;
    for (label, command) in commands {
        let answer = console.command(&command).map_err(|e| e.to_string())?;
        refused += usize::from(!answer.trim_start().starts_with("OK"));
        let _ = writeln!(out, "{label}: {answer}");
    }
    match refused {
        0 => Ok(()),
        _ => Err(format!("The repeater refused {refused} of the changes.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io;
    use std::time::Duration;

    /// A port with a repeater that echoes and answers, and notes what was typed.
    #[derive(Default)]
    struct Port {
        line: Vec<u8>,
        answers: VecDeque<u8>,
        typed: Vec<String>,
    }
    impl Write for Port {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            for &byte in bytes {
                if byte != b'\r' && byte != b'\n' {
                    self.line.push(byte);
                } else if !self.line.is_empty() {
                    let line = String::from_utf8(std::mem::take(&mut self.line)).unwrap();
                    let answer = match line.as_str() {
                        "ver" => "Terp 0.3.2+test".to_owned(),
                        "board" => "RAK4631".into(),
                        "get public.key" => format!("> {}", "ab".repeat(32)),
                        "get name" => "> Tower".into(),
                        "get tx" => "> 22".into(),
                        "selftest" => "radio: OK started\r\nheard: WARN nothing yet".into(),
                        "set tx 99" => "Error: out of range".into(),
                        l if l.starts_with("set ") => "OK".into(),
                        _ => "Unknown".into(),
                    };
                    self.answers
                        .extend(format!("{line}\r\n{answer}\r\n").bytes());
                    self.typed.push(line);
                }
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Read for Port {
        fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
            let n = to.len().min(self.answers.len());
            if n == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            for (to, byte) in to.iter_mut().zip(self.answers.drain(..n)) {
                *to = byte;
            }
            Ok(n)
        }
    }
    fn console() -> Console<Port> {
        Console::new(Port::default(), Duration::from_secs(1))
    }

    #[test]
    fn shows_only_what_the_firmware_has() {
        let repeater = read("/dev/x", &mut console()).unwrap();
        assert_eq!(repeater.board, "RAK4631");
        assert_eq!(repeater.checks.len(), 2);
        let keys: Vec<_> = repeater.settings.iter().map(|s| s.field.key).collect();
        assert_eq!(keys, ["name", "tx"]);
        assert!(repeater.settings.iter().all(|s| !s.changed()));
    }

    fn change(edits: [&str; 2]) -> (Result<(), String>, String) {
        let mut repeater = read("/dev/x", &mut console()).unwrap();
        for (setting, edit) in repeater.settings.iter_mut().zip(edits) {
            setting.edited = edit.into();
        }
        let mut out = Vec::new();
        let result = save(&repeater.settings, &mut console(), &mut out);
        (result, String::from_utf8(out).unwrap())
    }

    #[test]
    fn sends_only_what_changed() {
        let (result, said) = change(["Mast", " 22 "]);
        assert_eq!(result, Ok(()));
        assert_eq!(said, "Name: OK\n");
    }

    #[test]
    fn a_typing_error_sends_nothing_and_a_refusal_is_told() {
        let (result, said) = change(["Mast", &"9".repeat(200)]);
        assert!(result.unwrap_err().contains("Too long"));
        assert!(said.is_empty());
        let (result, said) = change(["Mast", "99"]);
        assert!(result.unwrap_err().contains("refused 1"));
        assert!(said.contains("Transmit power (dBm): Error: out of range"));
    }
}
