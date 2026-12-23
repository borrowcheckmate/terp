//! Commands to a repeater over its USB console, for Terp and the official firmware.

use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

/// Sent after every command. Both firmwares echo it and answer with the key,
/// so its full answer proves the command before it has finished.
const FENCE: &str = "get public.key";
/// The longest line the official firmware's console takes.
const MAX_COMMAND: usize = 159;
/// Terp's own console takes more, for a whole packet in hex.
const MAX_TEST_RX: usize = 527;
/// More than any answer; past this the port is talking nonsense.
const MAX_BUFFER: usize = 1 << 20;

/// What can go wrong with one command.
#[derive(Debug)]
pub enum Error {
    /// The command has a line break or control character, or is too long.
    BadCommand,
    /// No complete answer in time. Reconnect before the next command, so a
    /// late answer is not taken for the next one.
    Timeout,
    /// The port failed or closed.
    Port(io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::BadCommand => write!(
                f,
                "That command can't be sent: one line, at most {MAX_COMMAND} bytes."
            ),
            Error::Timeout => write!(
                f,
                "The repeater didn't answer in time. Disconnect and connect again."
            ),
            Error::Port(e) => write!(f, "The connection failed: {e}"),
        }
    }
}

/// Whether the repeater restarts or sleeps after `command`, which takes its
/// USB port away. Send such a command with [`Console::last`].
pub fn takes_port_away(command: &str) -> bool {
    let words: Vec<_> = command.split_ascii_whitespace().collect();
    matches!(
        words.as_slice(),
        // The last two lines are of the official firmware.
        ["reboot" | "lowvoltage" | "hibernate", ..]
            | ["ota", "start", ..]
            | ["erase", "config"]
            | ["clkreboot" | "poweroff" | "shutdown"]
            | ["start", "ota"]
    )
}

/// Checks a command before it goes out.
pub fn check(command: &str) -> Result<(), Error> {
    let most = if command.starts_with("test rx ") {
        MAX_TEST_RX
    } else {
        MAX_COMMAND
    };
    if command.len() > most || command.chars().any(char::is_control) {
        return Err(Error::BadCommand);
    }
    Ok(())
}

/// The answer to `command` in what the port sent so far, once the fence after
/// it has answered too. Echoed lines and the `-> ` the official firmware
/// puts in front are left out.
pub fn answer(received: &str, command: &str) -> Option<String> {
    let text = received.replace('\r', "");
    let lines: Vec<&str> = text.split('\n').collect();
    // The last piece may be a line still arriving.
    let complete = &lines[..lines.len() - 1];
    let need = if command == FENCE { 2 } else { 1 };
    let mut seen = 0;
    for (i, line) in complete.iter().enumerate() {
        if line.trim() != FENCE {
            continue;
        }
        seen += 1;
        if seen < need {
            continue;
        }
        if !complete[i + 1..].iter().any(|l| is_key_line(l)) {
            return None;
        }
        let out: Vec<&str> = complete[..i]
            .iter()
            .filter(|l| l.trim() != command.trim())
            .map(|l| {
                l.trim_start()
                    .strip_prefix("->")
                    .map_or(*l, str::trim_start)
            })
            .collect();
        return Some(out.join("\n").trim_end().to_owned());
    }
    None
}

fn is_key_line(line: &str) -> bool {
    let line = line.trim();
    let line = line.strip_prefix("->").map_or(line, str::trim_start);
    line.strip_prefix("> ")
        .is_some_and(|key| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The value in the answer to `get <key>`: the one line that starts with `> `.
pub fn value(answer: &str) -> Option<&str> {
    let mut values = answer
        .lines()
        .filter_map(|l| l.strip_prefix('>'))
        .map(str::trim);
    let first = values.next()?;
    values.next().is_none().then_some(first)
}

/// A console on a port that the caller opened.
pub struct Console<P> {
    port: P,
    timeout: Duration,
}

impl<P: Read + Write> Console<P> {
    /// A console that waits at most `timeout` for each answer.
    pub fn new(port: P, timeout: Duration) -> Self {
        Self { port, timeout }
    }

    /// Sends `command` and returns its answer.
    pub fn command(&mut self, command: &str) -> Result<String, Error> {
        check(command)?;
        self.drain()?;
        self.send(command)?;
        // Sent apart, so the official firmware's small receive buffer keeps up.
        std::thread::sleep(Duration::from_millis(100));
        self.send(FENCE)?;
        let deadline = Instant::now() + self.timeout;
        let mut received = Vec::new();
        let mut chunk = [0u8; 1024];
        while Instant::now() < deadline {
            match self.port.read(&mut chunk) {
                Ok(0) => return Err(Error::Port(io::ErrorKind::UnexpectedEof.into())),
                Ok(n) => received.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
                Err(e) => return Err(Error::Port(e)),
            }
            if received.len() > MAX_BUFFER {
                return Err(Error::Timeout);
            }
            if let Some(answer) = answer(&String::from_utf8_lossy(&received), command) {
                return Ok(answer);
            }
        }
        Err(Error::Timeout)
    }

    /// Sends a command after which the repeater restarts, such as `ota start`,
    /// and returns what came back before it went. No fence follows: the
    /// board is gone by then. Drop the console right after this.
    pub fn last(&mut self, command: &str) -> Result<String, Error> {
        check(command)?;
        self.drain()?;
        self.send(command)?;
        // Terp restarts 2 seconds after its answer. A port that vanishes while
        // open can crash macOS, so this stops well before that.
        let deadline = Instant::now() + Duration::from_millis(1000);
        let mut received = Vec::new();
        let mut chunk = [0u8; 1024];
        while Instant::now() < deadline && received.len() < MAX_BUFFER {
            match self.port.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => received.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
                Err(_) => break,
            }
        }
        let text = String::from_utf8_lossy(&received).replace('\r', "");
        Ok(text
            .lines()
            .filter(|l| l.trim() != command)
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_owned())
    }

    /// The value of `get <key>`, or `None` when the answer has no single value.
    pub fn get(&mut self, key: &str) -> Result<Option<String>, Error> {
        Ok(value(&self.command(&format!("get {key}"))?).map(str::to_owned))
    }

    fn send(&mut self, line: &str) -> Result<(), Error> {
        self.port
            .write_all(format!("{line}\r").as_bytes())
            .map_err(Error::Port)?;
        self.port.flush().map_err(Error::Port)
    }

    /// Drops what came in unasked, such as start-up lines.
    fn drain(&mut self) -> Result<(), Error> {
        let mut chunk = [0u8; 1024];
        loop {
            match self.port.read(&mut chunk) {
                Ok(0) => return Ok(()),
                Ok(_) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) =>
                {
                    return Ok(());
                }
                Err(e) => return Err(Error::Port(e)),
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;

    const KEY: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    /// A repeater that echoes each line and answers from `answers`.
    pub(crate) struct Fake {
        answers: fn(&str) -> String,
        out: VecDeque<u8>,
        line: String,
        official: bool,
    }

    impl Fake {
        /// A repeater that answers from `answers`, with the official firmware's `->` if `official`.
        pub(crate) fn new(answers: fn(&str) -> String, official: bool) -> Self {
            Self {
                answers,
                out: VecDeque::new(),
                line: String::new(),
                official,
            }
        }
    }

    impl Read for Fake {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.out.is_empty() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // A few bytes at a time, as a port delivers them.
            let n = buf.len().min(self.out.len()).min(7);
            for b in buf.iter_mut().take(n) {
                *b = self.out.pop_front().unwrap();
            }
            Ok(n)
        }
    }

    impl Write for Fake {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            for &b in buf {
                if b == b'\r' {
                    let line = std::mem::take(&mut self.line);
                    let answer = if line == FENCE {
                        format!("> {KEY}")
                    } else {
                        (self.answers)(&line)
                    };
                    let arrow = if self.official { "  -> " } else { "" };
                    let text = format!("{line}\r\n{arrow}{answer}\r\n");
                    self.out.extend(text.bytes());
                } else {
                    self.line.push(b as char);
                }
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn console(answers: fn(&str) -> String, official: bool) -> Console<Fake> {
        let fake = Fake {
            answers,
            out: VecDeque::new(),
            line: String::new(),
            official,
        };
        Console::new(fake, Duration::from_secs(2))
    }

    fn name(cmd: &str) -> String {
        match cmd {
            "get name" => "> NL-TEST-01".into(),
            "status" => "Battery: 4150mV\r\nUptime: 61s".into(),
            _ => "Unknown command".into(),
        }
    }

    #[test]
    fn an_answer_of_several_lines_comes_back_without_the_echo() {
        assert_eq!(
            console(name, false).command("status").unwrap(),
            "Battery: 4150mV\nUptime: 61s"
        );
    }

    #[test]
    fn get_reads_the_value_from_both_firmwares() {
        for official in [false, true] {
            assert_eq!(
                console(name, official).get("name").unwrap().as_deref(),
                Some("NL-TEST-01")
            );
        }
    }

    #[test]
    fn the_echo_of_a_command_with_a_trailing_space_is_left_out() {
        let received = "set owner.info \r\nOK\r\nget public.key\r\n> 00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff\r\n";
        assert_eq!(answer(received, "set owner.info ").as_deref(), Some("OK"));
    }

    #[test]
    fn a_last_command_sends_no_fence() {
        let mut c = console(|_| "OTA: rebooting into the bootloader".into(), false);
        assert_eq!(
            c.last("ota start").unwrap(),
            "OTA: rebooting into the bootloader"
        );
        assert!(
            c.port.out.is_empty() && c.port.line.is_empty(),
            "nothing else was sent"
        );
    }

    #[test]
    fn commands_that_take_the_port_away_are_known() {
        for command in ["reboot", "ota start", "ota  start usb", "hibernate 5m"] {
            assert!(takes_port_away(command), "{command}");
        }
        for command in ["ota status", "ota stop", "get name", "erase", ""] {
            assert!(!takes_port_away(command), "{command}");
        }
    }

    #[test]
    fn the_fence_itself_can_be_asked() {
        assert_eq!(
            console(name, false).get("public.key").unwrap().as_deref(),
            Some(KEY)
        );
    }

    #[test]
    fn an_answer_without_its_fence_is_not_complete() {
        assert_eq!(answer("status\r\nBattery: 4150mV\r\n", "status"), None);
        assert_eq!(
            answer("status\r\nBattery\r\nget public.key\r\n> 0011", "status"),
            None
        );
    }

    #[test]
    fn a_silent_port_times_out() {
        // Nothing comes back at all.
        struct Mute;
        impl Read for Mute {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::TimedOut.into())
            }
        }
        impl Write for Mute {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut mute = Console::new(Mute, Duration::from_millis(50));
        assert!(matches!(mute.command("status"), Err(Error::Timeout)));
    }

    #[test]
    fn commands_with_line_breaks_or_too_long_are_refused() {
        assert!(matches!(
            check("set name a\rreboot"),
            Err(Error::BadCommand)
        ));
        assert!(matches!(check(&"x".repeat(160)), Err(Error::BadCommand)));
        assert!(check("set name NL-TEST-01").is_ok());
        assert!(check(&format!("test rx {}", "ff".repeat(255))).is_ok());
    }

    #[test]
    fn a_value_needs_exactly_one_line() {
        assert_eq!(value("> 869.618"), Some("869.618"));
        assert_eq!(value("Error: unknown"), None);
        assert_eq!(value("> a\n> b"), None);
    }
}
