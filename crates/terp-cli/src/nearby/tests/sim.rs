//! A companion and the repeaters it reaches, answering as the official
//! firmware and Terp do: a wrong password gets no answer, an empty one a
//! guest login, and a command whose timestamp is not newer than the last is
//! ignored. Bluetooth is simulated too.

mod doing;
mod line;

use super::super::*;
use crate::companion::REPEATER;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

pub(crate) use doing::Heard;
use doing::{diagnostics, stats};
pub(crate) use line::Line;

pub(crate) const KEY_A: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
pub(crate) const KEY_B: &str = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
const ESTIMATE_MS: u32 = 400;

#[derive(Clone)]
pub(crate) struct Repeater {
    pub(crate) name: String,
    pub(crate) key: [u8; 32],
    pub(crate) password: String,
    pub(crate) board: String,
    pub(crate) version: String,
    pub(crate) settings: BTreeMap<String, String>,
    pub(crate) battery_mv: u16,
    pub(crate) answers: bool,
    /// The answer to `ota start` or `start ota`, which only then is known.
    pub(crate) ota: Option<String>,
    /// The key it answers to `get public.key`, when not its own.
    pub(crate) claims: Option<String>,
    pub(crate) admin: bool,
    pub(crate) last_timestamp: u32,
    pub(crate) commands: Vec<String>,
    /// Every how many commands an answer comes only after the next command.
    pub(crate) late_every: Option<usize>,
    /// Its answer to `ota start` or `start ota` gets lost.
    pub(crate) loses_ota: bool,
    /// Its `RepeaterStats` after the battery.
    pub(crate) stats: Vec<u8>,
    /// What it answers to the questions about how it is doing.
    pub(crate) diagnostics: BTreeMap<String, String>,
    /// A command, `status` or `neighbours request`, that gets no answer, or
    /// `more neighbours` for all requests after the first.
    pub(crate) deaf_to: &'static str,
    /// What the neighbours request gives, or `None` for firmware without it.
    pub(crate) neighbours: Option<Vec<Heard>>,
    /// What came to it over the mesh: logins, status requests and commands.
    pub(crate) asked: Vec<String>,
    late: Vec<Vec<u8>>,
}

fn key(hex: &str) -> [u8; 32] {
    std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
}

pub(crate) fn repeater(name: &str, hex: &str) -> Repeater {
    let settings = [("name", name), ("radio", "869.618,62.5,8,8"), ("tx", "22")];
    Repeater {
        name: name.into(),
        key: key(hex),
        password: "secret".into(),
        board: "RAK4631".into(),
        version: "Terp 0.3.2+1b6d5c0c".into(),
        settings: settings
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        battery_mv: 4012,
        answers: true,
        ota: None,
        claims: None,
        admin: false,
        last_timestamp: 0,
        commands: Vec::new(),
        late_every: None,
        loses_ota: false,
        stats: stats(),
        diagnostics: diagnostics(),
        deaf_to: "",
        neighbours: Some(vec![([0xb2; 4], 125, 30)]),
        asked: Vec::new(),
        late: Vec::new(),
    }
}

impl Repeater {
    fn cli(&self, command: &str) -> String {
        let own = || {
            self.key
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        match command {
            "ver" => self.version.clone(),
            "board" => self.board.clone(),
            question if self.diagnostics.contains_key(question) => {
                self.diagnostics[question].clone()
            }
            "get public.key" => format!("> {}", self.claims.clone().unwrap_or_else(own)),
            "ota start" | "start ota" if self.ota.is_some() => self.ota.clone().unwrap(),
            _ => {
                let key = command.strip_prefix("get ").unwrap_or(command);
                self.settings
                    .get(key)
                    .map_or_else(|| format!("Unknown config: {key}"), |v| format!("> {v}"))
            }
        }
    }
}

pub(crate) type Mesh = Rc<RefCell<Vec<Repeater>>>;

/// The companion. `drop_after` loses the connection after that many frames.
pub(crate) struct Sim {
    mesh: Mesh,
    pub(crate) clock_ahead: u32,
    inbox: VecDeque<Vec<u8>>,
    out: VecDeque<Vec<u8>>,
    pub(crate) drop_after: Option<usize>,
    received: usize,
    pub(crate) line: Rc<RefCell<Line>>,
}

fn now() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as u32
}

fn find(mesh: &[Repeater], prefix: &[u8]) -> Option<usize> {
    mesh.iter().position(|r| r.key.starts_with(prefix))
}

impl Sim {
    pub(crate) fn new(mesh: Mesh) -> Self {
        Self {
            mesh,
            clock_ahead: 100,
            inbox: VecDeque::new(),
            out: VecDeque::new(),
            drop_after: None,
            received: 0,
            line: Rc::default(),
        }
    }

    fn sent(&self, tag: [u8; 4]) -> Vec<u8> {
        [vec![6, 1], tag.to_vec(), ESTIMATE_MS.to_le_bytes().to_vec()].concat()
    }

    /// The companion's own answers, and the pushes that come after them.
    fn answer(&mut self, data: &[u8]) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        let time = now() + self.clock_ahead;
        let mut mesh = self.mesh.borrow_mut();
        match data[0] {
            22 => (vec![vec![13, 9]], vec![]),
            1 => (vec![vec![5, 1]], vec![]),
            5 => (
                vec![[vec![9], time.to_le_bytes().to_vec()].concat()],
                vec![],
            ),
            4 => {
                let mut frames =
                    vec![[vec![2], (mesh.len() as u32).to_le_bytes().to_vec()].concat()];
                for r in mesh.iter() {
                    let mut name = r.name.as_bytes().to_vec();
                    name.resize(32, 0);
                    frames.push(
                        [
                            vec![3],
                            r.key.to_vec(),
                            vec![REPEATER, 0, 0],
                            vec![0; 64],
                            name,
                            vec![0; 16],
                        ]
                        .concat(),
                    );
                }
                frames.push(vec![4, 0, 0, 0, 0]);
                (frames, vec![])
            }
            26 => {
                let password = String::from_utf8_lossy(&data[33..]).into_owned();
                let mut pushes = vec![];
                if let Some(i) = find(&mesh, &data[1..33]) {
                    mesh[i].asked.push("login".into());
                }
                if let Some(r) = find(&mesh, &data[1..33]).map(|i| &mut mesh[i])
                    && r.answers
                    && (password.is_empty() || password == r.password)
                {
                    r.admin = password == r.password;
                    r.last_timestamp = time;
                    pushes.push(
                        [
                            vec![0x85, u8::from(r.admin)],
                            r.key[..6].to_vec(),
                            time.to_le_bytes().to_vec(),
                            vec![3, 1],
                        ]
                        .concat(),
                    );
                }
                (vec![self.sent([1, 2, 3, 4])], pushes)
            }
            2 => {
                let timestamp = u32::from_le_bytes(data[3..7].try_into().unwrap());
                let text = String::from_utf8_lossy(&data[13..]).into_owned();
                let (number, text) = match text.as_bytes().get(2) {
                    Some(b'|') => (text[..3].to_owned(), text[3..].to_owned()),
                    _ => (String::new(), text),
                };
                let mut pushes = vec![];
                if let Some(r) = find(&mesh, &data[7..13]).map(|i| &mut mesh[i])
                    && r.answers
                {
                    r.commands.push(text.clone());
                    r.asked.push(text.clone());
                    if r.admin && timestamp > r.last_timestamp && text != r.deaf_to {
                        r.last_timestamp = timestamp;
                        let answer = (number + &r.cli(&text)).into_bytes();
                        let answer = [
                            vec![16, 0, 0, 0],
                            r.key[..6].to_vec(),
                            vec![0, 1],
                            timestamp.to_le_bytes().to_vec(),
                            answer,
                        ]
                        .concat();
                        let ota = text == "ota start" || text == "start ota";
                        if r.late_every.is_some_and(|n| r.commands.len() % n == 0) {
                            r.late.push(answer);
                        } else if !(ota && r.loses_ota) {
                            self.inbox.extend(r.late.drain(..));
                            self.inbox.push_back(answer);
                            pushes.push(vec![0x83]);
                        }
                    }
                }
                (vec![self.sent([0; 4])], pushes)
            }
            10 => (vec![self.inbox.pop_front().unwrap_or(vec![10])], vec![]),
            50 => {
                let tag = [9, 8, 7, 6];
                // By now minutes have passed, more than the questions of a read add
                // to a timestamp. The repeater takes nothing older from then on.
                self.clock_ahead += 300;
                let time = time + 300;
                let mut pushes = vec![];
                if let Some(r) = find(&mesh, &data[1..33]).map(|i| &mut mesh[i])
                    && r.answers
                    && let Some(answer) = r.answer_request(&data[33..])
                {
                    r.last_timestamp = r.last_timestamp.max(time);
                    pushes.push([vec![0x8C, 0], tag.to_vec(), answer].concat());
                }
                (vec![self.sent(tag)], pushes)
            }
            29 => {
                if let Some(i) = find(&mesh, &data[1..33]) {
                    mesh[i].admin = false;
                }
                (vec![vec![0]], vec![])
            }
            _ => (vec![vec![1, 1]], vec![]),
        }
    }
}

impl Transport for Sim {
    fn send(&mut self, frame: &[u8]) -> Result<(), String> {
        self.received += 1;
        if frame[0] == 1 {
            self.line.borrow_mut().starts += 1;
        }
        if self.line.borrow().lost || self.drop_after.is_some_and(|n| self.received > n) {
            return Err("Lost the connection to the companion.".into());
        }
        // Answers over the mesh come after the companion's own.
        let (answers, pushes) = self.answer(frame);
        self.out.extend(answers);
        self.out.extend(pushes);
        Ok(())
    }

    fn recv(&mut self, _: Duration) -> Result<Option<Vec<u8>>, String> {
        Ok(self.out.pop_front())
    }

    fn reconnect(&mut self) -> Result<(), String> {
        self.line.borrow_mut().connect()?;
        // Nothing of the old connection is left.
        self.out.clear();
        Ok(())
    }
}

/// Bluetooth, whose install puts `version` on the first repeater.
#[derive(Default)]
pub(crate) struct Bluetooth {
    pub(crate) mesh: Option<Mesh>,
    /// Every transfer breaks off.
    pub(crate) fails: bool,
    pub(crate) busy: bool,
    pub(crate) calls: Vec<String>,
    /// After the update: the version, settings that changed, and a new key.
    pub(crate) version: String,
    pub(crate) changes: Vec<(&'static str, &'static str)>,
    pub(crate) new_key: bool,
    /// The repeater answers nothing after it.
    pub(crate) silent: bool,
    /// The companion's connection.
    pub(crate) line: Rc<RefCell<Line>>,
}

impl Air for Bluetooth {
    fn ready(&mut self) -> Result<(), String> {
        self.calls.push("ready".into());
        if self.busy {
            Err("A board nearby already waits for an update over Bluetooth.".into())
        } else {
            Ok(())
        }
    }

    fn hand_over(&mut self, mac: Option<&str>, _: &mut dyn FnMut(&str)) -> Result<(), String> {
        self.calls.push(format!("hand over {mac:?}"));
        Ok(())
    }

    fn install(
        &mut self,
        bin: &[u8],
        _: &[u8],
        mac: Option<&str>,
        say: &mut dyn FnMut(&str),
        sent: &mut dyn FnMut(usize, usize),
    ) -> Result<(), String> {
        self.calls.push(format!("install {} {mac:?}", bin.len()));
        {
            let mut line = self.line.borrow_mut();
            line.lost = line.breaks;
        }
        sent(bin.len() / 2, bin.len());
        if self.fails {
            say("The transfer failed at 50%: Bluetooth: the connection broke.");
            return Err(format!("The transfer failed 5 times. {WAITING}"));
        }
        sent(bin.len(), bin.len());
        let mesh = self.mesh.as_ref().unwrap();
        let r = &mut mesh.borrow_mut()[0];
        r.version.clone_from(&self.version);
        r.admin = false;
        r.answers = !self.silent;
        for (k, v) in &self.changes {
            r.settings.insert((*k).into(), (*v).into());
        }
        if self.new_key {
            r.key[0] ^= 1;
        }
        Ok(())
    }

    fn pause(&mut self, _: Duration) {}
}

/// One run of the tool, with what it said and asked.
pub(crate) struct Run {
    pub(crate) mesh: Mesh,
    pub(crate) out: PathBuf,
    said: Vec<String>,
    pub(crate) prompts: Vec<String>,
}

fn folder() -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("terp-nearby-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

impl Run {
    pub(crate) fn new(repeaters: Vec<Repeater>) -> Self {
        Run {
            mesh: Rc::new(RefCell::new(repeaters)),
            out: folder(),
            said: vec![],
            prompts: vec![],
        }
    }

    pub(crate) fn tool(
        &mut self,
        wanted: &str,
        password: &str,
        firmware: Option<&str>,
        air: &mut Bluetooth,
        sim: impl FnOnce(&mut Sim),
    ) -> Result<(), String> {
        let mut link = Sim::new(self.mesh.clone());
        link.line = air.line.clone();
        sim(&mut link);
        air.mesh = Some(self.mesh.clone());
        let mut companion = Companion::start(link)?;
        let request = Request {
            repeater: wanted,
            out: &self.out,
            firmware: firmware.map(|f| (f.to_owned(), vec![0; 1000], vec![0; 14])),
        };
        let (said, prompts) = (&mut self.said, &mut self.prompts);
        let mut password = |p: &str| {
            prompts.push(p.to_owned());
            password.to_owned()
        };
        let result = run(
            &mut companion,
            &request,
            &mut password,
            &mut |t| said.push(t.to_owned()),
            air,
            &Stamp::at(1_766_000_000),
            &mut (),
        );
        if let Err(e) = &result {
            self.said.push(e.clone());
        }
        result
    }

    pub(crate) fn files(&self) -> Vec<String> {
        let mut names: Vec<PathBuf> = std::fs::read_dir(&self.out)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        names.sort();
        names
            .iter()
            .map(|p| std::fs::read_to_string(p).unwrap())
            .collect()
    }

    pub(crate) fn output(&self) -> String {
        self.said.join("\n")
    }
}

pub(crate) fn read_only(run: &mut Run, wanted: &str, password: &str) -> Result<(), String> {
    run.tool(wanted, password, None, &mut Bluetooth::default(), |_| {})
}
