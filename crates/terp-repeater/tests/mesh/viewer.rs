//! Plays simulated runs back in a browser.
use crate::{
    compare::{METRICS, averages},
    hops,
    sim::{Firmware, Mesh, link},
};
use std::fmt::Write;
use terp_protocol::Packet;
use terp_repeater::app::discovery::discover_neighbours_request;

mod attacks;
mod drops;
mod typical;

pub use attacks::{ATTACK, ATTACKS};

/// What the viewer plays side by side. Every one has its own default settings.
const PLAYED: &[(&str, Firmware)] = &[
    ("This firmware", Firmware::Ours),
    #[cfg(official)]
    ("Official firmware 1.19.0", Firmware::Official),
];

/// A run to play back in the viewer. The last position is the test's own
/// transmitter, and nodes closer than `range` hear each other.
pub struct Scene {
    pub name: &'static str,
    note: &'static str,
    range: f64,
    positions: &'static [(f64, f64)],
    /// A second transmitter, which spams.
    attacker: Option<(f64, f64)>,
    /// Whether the attacker sends real messages again, rather than junk.
    replays: bool,
    /// What this firmware calls the protection that stops the attacker's
    /// packets, for those that it doesn't stop as duplicates.
    protection: &'static str,
    /// How many deliveries a perfect run has, as `compare` counts them.
    pub deliveries: usize,
    run: fn(&mut Mesh),
}

impl Scene {
    /// The positions of every radio, with the attacker last.
    fn radios(&self) -> Vec<(f64, f64)> {
        self.positions
            .iter()
            .copied()
            .chain(self.attacker)
            .collect()
    }

    pub fn links(&self) -> Vec<(usize, usize)> {
        self.links_with(&[])
    }

    /// The links with `extra` radios added after the attacker, as node numbers
    /// one past each position.
    pub fn links_with(&self, extra: &[(f64, f64)]) -> Vec<(usize, usize)> {
        let mut radios = self.radios();
        radios.extend_from_slice(extra);
        let mut links = Vec::new();
        for b in 0..radios.len() {
            for a in 0..b {
                let ((ax, ay), (bx, by)) = (radios[a], radios[b]);
                if (ax - bx).hypot(ay - by) < self.range {
                    links.push((a, b));
                }
            }
        }
        links
    }

    /// Every link with `extra` radios as in `links_with`, with its average SNR.
    /// Those that `links_with` leaves out are weak.
    pub fn fading_links_with(
        &self,
        extra: &[(f64, f64)],
        closeness: f64,
    ) -> Vec<((usize, usize), f64)> {
        let mut radios = self.radios();
        radios.extend_from_slice(extra);
        let mut links = Vec::new();
        for b in 0..radios.len() {
            for a in 0..b {
                let ((ax, ay), (bx, by)) = (radios[a], radios[b]);
                let distance = (ax - bx).hypot(ay - by) / closeness;
                if distance < link::EDGE * self.range {
                    links.push(((a, b), link::snr_db(distance, self.range)));
                }
            }
        }
        links
    }

    /// The number of the test's own transmitter.
    pub fn transmitter(&self) -> usize {
        self.positions.len() - 1
    }

    /// Plays the scene and returns the mesh and when the scene started. The
    /// choices of firmware are used in turn.
    pub fn play(&self, firmware: &[Firmware], seed: u32) -> (Mesh, u64) {
        let firmware: Vec<_> = firmware
            .iter()
            .copied()
            .cycle()
            .take(self.transmitter())
            .collect();
        let mut mesh = Mesh::running(&firmware, &self.links(), seed);
        let (start, started) = (mesh.world.now.get(), mesh.started);
        (self.run)(&mut mesh);
        // A scene that moves `started` shows only what comes after.
        let start = match mesh.started {
            moved if moved != started => mesh.world.sent.borrow()[moved].start,
            _ => start,
        };
        (mesh, start)
    }

    /// The firmware as the scene runs it: an attack is played the way `load`
    /// measures it.
    fn setup(&self, firmware: Firmware) -> Firmware {
        match self.attacker {
            Some(_) => firmware.in_dutch_setup(),
            None => firmware,
        }
    }

    /// One run as the viewer shows it.
    fn run_json(&self, name: &str, firmware: Firmware) -> String {
        let nodes = self.radios().len();
        let runs = self.deliveries(firmware, 1..=typical::RUNS);
        let seed = typical::typical(&runs) as u32 + 1;
        let average = 100.0 * runs.iter().sum::<f64>() / runs.len() as f64;
        let firmware = self.setup(firmware);
        let (mesh, start) = self.play(&[firmware], seed);
        let sent = mesh.world.sent.borrow();
        let decoded: Vec<_> = sent
            .iter()
            .map(|packet| Packet::decode(&packet.bytes).unwrap())
            .collect();
        let encoded: Vec<_> = decoded
            .iter()
            .map(|packet| packet.payload.encode().unwrap())
            .collect();
        let heard: Vec<_> = sent
            .iter()
            .zip(&decoded)
            .zip(&encoded)
            .map(|((packet, decoded), payload)| drops::Heard {
                from: packet.from,
                payload,
                flood: decoded.route_type.is_flood(),
            })
            .collect();
        let repeaters = self.transmitter();
        let waves = drops::waves(&heard, repeaters);
        let class = |wave: usize| match sent[wave].from {
            from if from <= repeaters => "Honest",
            _ if self.replays => "Replay",
            _ => "Spam",
        };
        let reasons = drops::reasons(
            &heard,
            &waves,
            repeaters,
            |node, index| mesh.world.received(node, index),
            |wave| class(wave) != "Honest",
            !self.protection.is_empty() && firmware.is_ours(),
        );
        let mut payloads = Vec::new();
        let packets: Vec<_> = (mesh.started..sent.len())
            .map(|index| {
                let packet = &decoded[index];
                let payload = encoded[index].clone();
                let message = payloads
                    .iter()
                    .position(|known| *known == payload)
                    .unwrap_or_else(|| {
                        payloads.push(payload);
                        payloads.len() - 1
                    });
                let outcomes: Vec<_> = (0..nodes)
                    .filter_map(|node| Some((node, mesh.world.outcome(node, index)?)))
                    .map(|(node, outcome)| {
                        match reasons[index].iter().find(|(quiet, _)| *quiet == node) {
                            Some((_, reason)) => format!(r#"[{node},"{outcome:?}","{reason:?}"]"#),
                            None => format!(r#"[{node},"{outcome:?}"]"#),
                        }
                    })
                    .collect();
                // Waves that started before what the scene shows have no number.
                let wave = waves[index] as i64 - mesh.started as i64;
                format!(
                    r#"{{"from":{},"start":{},"end":{},"kind":"{:?}","class":"{}","wave":{wave},"hops":{},"message":{message},"outcomes":[{}]}}"#,
                    sent[index].from,
                    sent[index].start - start,
                    sent[index].end - start,
                    packet.payload.kind(),
                    class(waves[index]),
                    hops(packet),
                    outcomes.join(",")
                )
            })
            .collect();
        // One run says little, so the differences are averages. They take a while.
        // Their numbers would count spam as messages; `load` measures the attack.
        let averages: Vec<_> = if PLAYED.len() > 1 && self.attacker.is_none() {
            averages(self, &[firmware])
                .iter()
                .map(|average| average.mean)
                .collect()
        } else {
            Vec::new()
        };
        format!(
            r#"{{"firmware":"{name}","seed":{seed},"runs":{},"average":{average:.1},"metrics":{:?},"packets":[{}]}}"#,
            typical::RUNS,
            averages,
            packets.join(",")
        )
    }

    fn to_json(&self) -> String {
        let runs: Vec<_> = PLAYED
            .iter()
            .map(|(name, firmware)| self.run_json(name, *firmware))
            .collect();
        let positions: Vec<_> = self
            .radios()
            .iter()
            .map(|(x, y)| format!("[{x},{y}]"))
            .collect();
        let links: Vec<_> = self
            .links()
            .iter()
            .map(|(a, b)| format!("[{a},{b}]"))
            .collect();
        format!(
            r#"{{"name":"{}","note":"{}","protection":"{}","range":{},"phone":{},"positions":[{}],"links":[{}],"runs":[{}]}}"#,
            self.name,
            self.note,
            self.protection,
            self.range,
            self.transmitter(),
            positions.join(","),
            links.join(","),
            runs.join(",")
        )
    }
}

pub const VILLAGE: &[(f64, f64)] = &[
    (1.6, 2.2),
    (1.9, 4.6),
    (3.9, 1.2),
    (4.0, 3.4),
    (3.8, 5.8),
    (6.3, 2.2),
    (6.2, 4.6),
    (8.4, 1.1),
    (8.6, 3.5),
    (8.3, 5.9),
    (10.8, 2.3),
    (10.7, 4.9),
    (0.0, 3.4),
];

pub const SCENES: [Scene; 4] = [
    Scene {
        name: "Village",
        note: "Two messages cross twelve repeaters, followed by an advert from R6.",
        range: 3.1,
        positions: VILLAGE,
        attacker: None,
        replays: false,
        protection: "",
        deliveries: 35,
        run: |mesh| {
            mesh.send_text(1);
            mesh.run_ms(20_000);
            mesh.send_text(2);
            mesh.run_ms(20_000);
            mesh.type_line(6, "advert");
            mesh.run_ms(30_000);
        },
    },
    Scene {
        name: "Line",
        note: "One message hops along repeaters that only reach their neighbours.",
        range: 2.5,
        positions: &[(2.0, 0.6), (4.0, 0.0), (6.0, 0.6), (8.0, 0.0), (0.0, 0.0)],
        attacker: None,
        replays: false,
        protection: "",
        deliveries: 4,
        run: |mesh| {
            mesh.send_text(1);
            mesh.run_ms(60_000);
        },
    },
    Scene {
        name: "Crowded",
        note: "Six repeaters hear each other and the same message.",
        range: 5.0,
        positions: &[
            (4.0, 2.0),
            (3.0, 3.7),
            (1.0, 3.7),
            (0.0, 2.0),
            (1.0, 0.3),
            (3.0, 0.3),
            (2.0, 2.0),
        ],
        attacker: None,
        replays: false,
        protection: "",
        deliveries: 6,
        run: |mesh| {
            mesh.send_text(1);
            mesh.run_ms(60_000);
        },
    },
    Scene {
        name: "Discovery",
        note: "Five repeaters that can't hear each other answer one discovery request.",
        range: 2.1,
        positions: &[
            (2.0, 0.0),
            (3.9, 1.4),
            (3.2, 3.6),
            (0.8, 3.6),
            (0.1, 1.4),
            (2.0, 2.0),
        ],
        attacker: None,
        replays: false,
        protection: "",
        deliveries: 5,
        run: |mesh| {
            mesh.inject(&discover_neighbours_request(1).unwrap());
            mesh.run_ms(60_000);
        },
    },
];

/// The radio that spams in the attack scene.
pub const ATTACKER: usize = VILLAGE.len();

/// Radios that send real messages in several places of the village, as node
/// numbers after `ATTACK`'s phone and attacker. `load` measures them.
pub const SPREADERS: &[(f64, f64)] = &[(2.6, 5.0), (6.9, 4.1), (9.3, 4.1)];

impl Scene {
    /// An animation of how the first message spreads, for the README.
    fn to_svg(&self) -> String {
        const SCALE: f64 = 70.0;
        const HOLD_MS: u64 = 2_500;
        let (mesh, start) = self.play(&[Firmware::Ours], 1);
        let sent = mesh.world.sent.borrow();
        let payload = |index: usize| Packet::decode(&sent[index].bytes).unwrap().payload.encode();
        let first = payload(mesh.started).unwrap();
        let packets: Vec<_> = (mesh.started..sent.len())
            .filter(|&index| payload(index).unwrap() == first)
            .collect();
        let length = packets.iter().map(|&index| sent[index].end).max().unwrap() - start + HOLD_MS;
        let percent = |time: u64| 100.0 * (time - start) as f64 / length as f64;
        let at = |node: usize| {
            let (x, y) = self.positions[node];
            (40.0 + x * SCALE, 40.0 + y * SCALE)
        };

        let (mut style, mut body) = (String::new(), String::new());
        for (a, b) in self.links() {
            let ((ax, ay), (bx, by)) = (at(a), at(b));
            writeln!(body, r#"<path d="M{ax:.0} {ay:.0}L{bx:.0} {by:.0}"/>"#).unwrap();
        }
        for &index in &packets {
            let packet = &sent[index];
            let (x, y) = at(packet.from);
            let (from, to) = (percent(packet.start), percent(packet.end));
            let radius = self.range * SCALE;
            writeln!(
                style,
                "@keyframes w{index}{{0%,{from:.2}%{{transform:scale(0);opacity:1}}\
                 {to:.2}%{{transform:scale(1);opacity:.3}}\
                 {:.2}%,to{{transform:scale(1);opacity:0}}}}",
                to + 2.0
            )
            .unwrap();
            writeln!(
                body,
                r#"<g transform="translate({x:.0} {y:.0})"><circle class="wave" r="{radius:.0}" style="animation-name:w{index}"/></g>"#
            )
            .unwrap();
        }
        for node in 0..self.positions.len() {
            let (x, y) = at(node);
            let heard = packets
                .iter()
                .filter(|&&index| sent[index].from == node || mesh.world.received(node, index))
                .map(|&index| {
                    if sent[index].from == node {
                        sent[index].start
                    } else {
                        sent[index].end
                    }
                })
                .min();
            let name = match heard {
                Some(time) => {
                    let time = percent(time);
                    writeln!(
                        style,
                        "@keyframes n{node}{{0%,{time:.2}%{{fill:var(--idle)}}\
                         {:.2}%,97%{{fill:var(--heard)}}}}",
                        time + 1.0
                    )
                    .unwrap();
                    format!("n{node}")
                }
                None => "none".to_owned(),
            };
            writeln!(
                body,
                r#"<circle class="node" cx="{x:.0}" cy="{y:.0}" r="11" style="animation-name:{name}"/>"#
            )
            .unwrap();
        }
        let (width, height) = self
            .positions
            .iter()
            .fold((0.0_f64, 0.0_f64), |size, &(x, y)| {
                (size.0.max(80.0 + x * SCALE), size.1.max(80.0 + y * SCALE))
            });
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.0} {height:.0}" role="img" aria-label="A message spreads through a simulated mesh of repeaters">
<style>
:root{{--idle:#b5b3a8;--heard:#2a78d6;--link:#8884}}
@media(prefers-color-scheme:dark){{:root{{--idle:#5c5b57;--heard:#3987e5}}}}
path{{stroke:var(--link);stroke-width:1.5}}
.wave{{fill:var(--heard);fill-opacity:.12;stroke:var(--heard);stroke-width:3;opacity:0}}
.node{{fill:var(--idle)}}
.wave,.node{{animation:{length}ms linear infinite}}
@media(prefers-reduced-motion:reduce){{.wave,.node{{animation:none}}.node{{fill:var(--heard)}}}}
{style}</style>
{body}</svg>
"#
        )
    }
}

/// Writes `target/mesh.html`, which plays the scenes back in a browser, and
/// `target/mesh.svg`, the animation in the README. With the official firmware
/// it also writes the runs that the website plays, `tools/mesh-runs.json`.
#[test]
#[ignore = "writes a page to look at; run with --ignored"]
fn write_viewer() {
    let scenes: Vec<_> = SCENES
        .iter()
        .chain([&ATTACK])
        .chain(&ATTACKS)
        .map(Scene::to_json)
        .collect();
    let (scenes, metrics) = (scenes.join(",\n"), format!("{METRICS:?}"));
    let metrics = &metrics[1..metrics.len() - 1];
    let page = include_str!("../../../../tools/mesh-viewer.html")
        .replace("/*SCENES*/", &scenes)
        .replace("/*METRICS*/", metrics);
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    std::fs::write(format!("{root}/target/mesh.html"), page).unwrap();
    std::fs::write(format!("{root}/target/mesh.svg"), SCENES[0].to_svg()).unwrap();
    if PLAYED.len() > 1 {
        let runs = format!("{{\"metrics\":[{metrics}],\"scenes\":[\n{scenes}\n]}}\n");
        std::fs::write(format!("{root}/tools/mesh-runs.json"), runs).unwrap();
    }
}
