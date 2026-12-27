//! The companion radio protocol of the official firmware
//! (`examples/companion_radio/MyMesh.cpp`), as far as reading a repeater over
//! the mesh needs it: contacts, login, CLI commands, status and logout.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

const DEVICE_QUERY: u8 = 22;
const APP_START: u8 = 1;
const SEND_TEXT: u8 = 2;
const GET_CONTACTS: u8 = 4;
const GET_TIME: u8 = 5;
const SYNC_NEXT: u8 = 10;
const LOGIN: u8 = 26;
const LOGOUT: u8 = 29;
const BINARY_REQUEST: u8 = 50;

const OK: u8 = 0;
const ERR: u8 = 1;
const CONTACTS_START: u8 = 2;
const CONTACT: u8 = 3;
const END_OF_CONTACTS: u8 = 4;
const SELF_INFO: u8 = 5;
const SENT: u8 = 6;
const MESSAGE: u8 = 7;
const TIME: u8 = 9;
const NO_MORE_MESSAGES: u8 = 10;
const DEVICE_INFO: u8 = 13;
const MESSAGE_V3: u8 = 16;
/// Pushes come unasked, and have the high bit set.
const PUSH: u8 = 0x80;
const MESSAGE_WAITING: u8 = 0x83;
const LOGIN_SUCCESS: u8 = 0x85;
const LOGIN_FAIL: u8 = 0x86;
const BINARY_RESPONSE: u8 = 0x8C;

const CLI_DATA: u8 = 1;
const SIGNED_PLAIN: u8 = 2;
const STATUS_REQUEST: u8 = 1;
/// The kind of contact a repeater is.
pub const REPEATER: u8 = 2;
/// How long the companion itself may take to answer.
const COMPANION_WAIT: Duration = Duration::from_secs(5);
/// Pushes kept while waiting for something else; more are old news.
const MAX_PUSHES: usize = 64;

/// One frame at a time to and from the companion.
pub trait Transport {
    /// Sends one frame.
    fn send(&mut self, frame: &[u8]) -> Result<(), String>;
    /// The next frame, or `None` when none came `within`.
    fn recv(&mut self, within: Duration) -> Result<Option<Vec<u8>>, String>;
    /// Connects to the same companion again, after the connection was lost.
    /// Serial and TCP keep theirs.
    fn reconnect(&mut self) -> Result<(), String> {
        Ok(())
    }
}

/// The framing over USB and TCP: `<` and a 16-bit length to the companion,
/// `>` and the length back.
pub struct Stream<S> {
    stream: S,
    buffer: Vec<u8>,
}

impl<S: Read + Write> Stream<S> {
    /// `stream` must time out on reads, so `recv` can give up.
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
        }
    }
}

impl<S: Read + Write> Transport for Stream<S> {
    fn send(&mut self, frame: &[u8]) -> Result<(), String> {
        let mut out = vec![b'<'];
        out.extend_from_slice(&(frame.len() as u16).to_le_bytes());
        out.extend_from_slice(frame);
        self.stream
            .write_all(&out)
            .and_then(|()| self.stream.flush())
            .map_err(|_| lost())
    }

    fn recv(&mut self, within: Duration) -> Result<Option<Vec<u8>>, String> {
        let deadline = Instant::now() + within;
        loop {
            // Skip anything before a start byte, such as a debug line.
            if let Some(start) = self.buffer.iter().position(|&b| b == b'>') {
                self.buffer.drain(..start);
                if self.buffer.len() >= 3 {
                    let len = usize::from(u16::from_le_bytes([self.buffer[1], self.buffer[2]]));
                    if self.buffer.len() >= 3 + len {
                        let frame = self.buffer[3..3 + len].to_vec();
                        self.buffer.drain(..3 + len);
                        return Ok(Some(frame));
                    }
                }
            } else {
                self.buffer.clear();
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            let mut chunk = [0u8; 512];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(lost()),
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
                    ) => {}
                Err(_) => return Err(lost()),
            }
        }
    }
}

fn lost() -> String {
    "Lost the connection to the companion.".into()
}

/// A contact of the companion.
#[derive(Clone, Debug, PartialEq)]
pub struct Contact {
    /// Its public key.
    pub key: [u8; 32],
    /// [`REPEATER`], or another kind of node.
    pub kind: u8,
    /// The name of its advert.
    pub name: String,
}

impl Contact {
    /// The public key in hex.
    pub fn hex(&self) -> String {
        self.key.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// A text from a contact: an answer to a command, or a message meanwhile.
#[derive(Debug, PartialEq)]
pub struct Text {
    /// The first 6 bytes of the sender's key.
    pub from: [u8; 6],
    /// The text.
    pub text: String,
}

/// The companion, through any transport.
pub struct Companion<T> {
    link: T,
    pushes: VecDeque<Vec<u8>>,
}

impl<T: Transport> Companion<T> {
    /// Tells the companion that an app of protocol version 3 connected.
    pub fn start(link: T) -> Result<Self, String> {
        let mut companion = Self {
            link,
            pushes: VecDeque::new(),
        };
        companion.greet()?;
        Ok(companion)
    }

    fn greet(&mut self) -> Result<(), String> {
        self.ask(&[DEVICE_QUERY, 3], DEVICE_INFO, "the device query")?;
        let mut start = vec![APP_START, 0, 0, 0, 0, 0, 0, 0];
        start.extend_from_slice(b"terp");
        self.ask(&start, SELF_INFO, "the start")?;
        Ok(())
    }

    /// Connects to the same companion again, and starts as a new app.
    pub fn reconnect(&mut self) -> Result<(), String> {
        // They told of the old connection. Messages stay in the companion.
        self.pushes.clear();
        self.link.reconnect()?;
        self.greet()
    }

    /// The next answer of the companion itself, keeping pushes for later.
    fn answer(&mut self) -> Result<Vec<u8>, String> {
        let deadline = Instant::now() + COMPANION_WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.link.recv(left)? {
                Some(frame) if frame.first().is_some_and(|&c| c >= PUSH) => self.keep(frame),
                Some(frame) if !frame.is_empty() => return Ok(frame),
                Some(_) => {}
                None => return Err("The companion doesn't answer.".into()),
            }
        }
    }

    fn keep(&mut self, push: Vec<u8>) {
        if self.pushes.len() == MAX_PUSHES {
            self.pushes.pop_front();
        }
        self.pushes.push_back(push);
    }

    fn ask(&mut self, frame: &[u8], expect: u8, what: &str) -> Result<Vec<u8>, String> {
        self.link.send(frame)?;
        let answer = self.answer()?;
        if answer[0] != expect {
            return Err(format!("The companion refused {what}."));
        }
        Ok(answer)
    }

    /// The first push for which `wanted` holds, within `within`.
    pub fn push(
        &mut self,
        within: Duration,
        wanted: impl Fn(&[u8]) -> bool,
    ) -> Result<Option<Vec<u8>>, String> {
        if let Some(at) = self.pushes.iter().position(|p| wanted(p)) {
            return Ok(self.pushes.remove(at));
        }
        let deadline = Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.link.recv(left)? {
                Some(frame) if wanted(&frame) => return Ok(Some(frame)),
                Some(frame) if frame.first().is_some_and(|&c| c >= PUSH) => self.keep(frame),
                Some(_) => {}
                None => return Ok(None),
            }
        }
    }

    /// The companion's contacts.
    pub fn contacts(&mut self) -> Result<Vec<Contact>, String> {
        self.ask(&[GET_CONTACTS], CONTACTS_START, "its contacts")?;
        let mut contacts = Vec::new();
        loop {
            let frame = self.answer()?;
            match frame[0] {
                // Key, kind, flags, path length, path of 64, name of 32.
                CONTACT if frame.len() >= 132 => {
                    let name = &frame[100..132];
                    let end = name.iter().position(|&b| b == 0).unwrap_or(32);
                    contacts.push(Contact {
                        key: frame[1..33].try_into().unwrap(),
                        kind: frame[33],
                        name: String::from_utf8_lossy(&name[..end]).into_owned(),
                    });
                }
                END_OF_CONTACTS => return Ok(contacts),
                _ => return Err("The companion didn't give its contacts.".into()),
            }
            if contacts.len() > 10_000 {
                return Err("The companion gave too many contacts.".into());
            }
        }
    }

    /// The companion's clock, in seconds since 1970.
    pub fn time(&mut self) -> Result<u32, String> {
        let frame = self.ask(&[GET_TIME], TIME, "the time")?;
        frame
            .get(1..5)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| "The companion gave no time.".into())
    }

    /// How long to wait for the answer to what was just sent: the companion's
    /// estimate, with room, and at least half a second.
    fn sent(&mut self, frame: &[u8], what: &str) -> Result<(Duration, [u8; 4]), String> {
        self.link.send(frame)?;
        let answer = self.answer()?;
        if answer[0] != SENT || answer.len() < 10 {
            return Err(format!("The companion refused {what}."));
        }
        let estimate = u32::from_le_bytes(answer[6..10].try_into().unwrap());
        let wait =
            Duration::from_millis(u64::from(estimate) * 5 / 4).max(Duration::from_millis(500));
        Ok((wait, answer[2..6].try_into().unwrap()))
    }

    /// Logs in. `Some(admin)` when the repeater answered within the wait.
    pub fn login(&mut self, contact: &Contact, password: &str) -> Result<Option<bool>, String> {
        let mut frame = vec![LOGIN];
        frame.extend_from_slice(&contact.key);
        frame.extend_from_slice(password.as_bytes());
        let (wait, _) = self.sent(&frame, "the login")?;
        let prefix = contact.key[..6].to_vec();
        let answer = self.push(wait, |p| {
            matches!(p.first(), Some(&LOGIN_SUCCESS | &LOGIN_FAIL)) && p.get(2..8) == Some(&prefix)
        })?;
        Ok(answer.map(|p| p[0] == LOGIN_SUCCESS && p[1] & 1 == 1))
    }

    /// Sends a CLI command; the answer comes as a [`Text`]. Returns the wait.
    pub fn command(
        &mut self,
        contact: &Contact,
        timestamp: u32,
        text: &str,
    ) -> Result<Duration, String> {
        let mut frame = vec![SEND_TEXT, CLI_DATA, 0];
        frame.extend_from_slice(&timestamp.to_le_bytes());
        frame.extend_from_slice(&contact.key[..6]);
        frame.extend_from_slice(text.as_bytes());
        Ok(self.sent(&frame, &format!("'{text}'"))?.0)
    }

    /// The next message waiting in the companion, if any.
    pub fn next_message(&mut self) -> Result<Option<Text>, String> {
        self.link.send(&[SYNC_NEXT])?;
        let frame = self.answer()?;
        // Version 3 adds the SNR and two reserved bytes in front.
        let at = match frame[0] {
            NO_MORE_MESSAGES => return Ok(None),
            MESSAGE_V3 => 4,
            MESSAGE => 1,
            // A channel message, or another frame: not for us, ask again.
            _ => {
                return Ok(Some(Text {
                    from: [0; 6],
                    text: String::new(),
                }));
            }
        };
        let Some(head) = frame.get(at..at + 12) else {
            return Err("The companion gave a damaged message.".into());
        };
        let signed = if head[7] == SIGNED_PLAIN { 4 } else { 0 };
        let text = frame.get(at + 12 + signed..).unwrap_or_default();
        Ok(Some(Text {
            from: head[..6].try_into().unwrap(),
            text: String::from_utf8_lossy(text).into_owned(),
        }))
    }

    /// Waits for the companion to say a message waits, up to `within`.
    pub fn wait_for_message(&mut self, within: Duration) -> Result<(), String> {
        self.push(within, |p| p.first() == Some(&MESSAGE_WAITING))
            .map(|_| ())
    }

    /// A binary request to a repeater: its answer after the tag, if one came.
    pub fn request(
        &mut self,
        contact: &Contact,
        data: &[u8],
        what: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        let mut frame = vec![BINARY_REQUEST];
        frame.extend_from_slice(&contact.key);
        frame.extend_from_slice(data);
        let (wait, tag) = self.sent(&frame, what)?;
        let answer = self.push(wait, |p| {
            p.first() == Some(&BINARY_RESPONSE) && p.get(2..6) == Some(&tag[..])
        })?;
        Ok(answer.map(|p| p[6..].to_vec()))
    }

    /// A repeater's answer to a status request: its `RepeaterStats`, as long
    /// as its firmware has them.
    pub fn status(&mut self, contact: &Contact) -> Result<Option<Vec<u8>>, String> {
        let answer = self.request(contact, &[STATUS_REQUEST], "the status request")?;
        // The battery, which every firmware has, comes first.
        Ok(answer.filter(|stats| stats.len() >= 2))
    }

    /// Ends the login.
    pub fn logout(&mut self, contact: &Contact) -> Result<(), String> {
        let mut frame = vec![LOGOUT];
        frame.extend_from_slice(&contact.key);
        self.link.send(&frame)?;
        match self.answer()?[0] {
            OK => Ok(()),
            ERR => Err("The companion refused the logout.".into()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Pipe(Vec<u8>, Vec<u8>);

    impl Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                return Err(ErrorKind::TimedOut.into());
            }
            let n = buf.len().min(self.0.len()).min(2);
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0.drain(..n);
            Ok(n)
        }
    }

    impl Write for Pipe {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.1.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn frames_are_cut_from_the_stream() {
        let mut stream = Stream::new(Pipe(
            b"noise>\x02\x00\x05\x06>\x01\x00\x0a".to_vec(),
            Vec::new(),
        ));
        stream.send(&[1, 2, 3]).unwrap();
        assert_eq!(stream.stream.1, b"<\x03\x00\x01\x02\x03");
        assert_eq!(
            stream.recv(Duration::from_millis(50)).unwrap(),
            Some(vec![5, 6])
        );
        assert_eq!(
            stream.recv(Duration::from_millis(50)).unwrap(),
            Some(vec![10])
        );
        assert_eq!(stream.recv(Duration::from_millis(10)).unwrap(), None);
    }
}
