//! Measures messages that follow a known route through the village, each sent
//! once, with their confirmation back, and floods over a long distance or where all
//! repeaters are close.
use super::{Attack, Load, Random, Village, direct_message};
use crate::{
    sim::{Firmware, Mesh, link},
    viewer::{SPREADERS, VILLAGE},
};
use std::collections::{BTreeMap, BTreeSet};
use terp_protocol::{AckPayload, Packet, Path, Payload, RoutePath, RouteType};

/// The second village lies this far to the right of the first.
const NEXT_VILLAGE: f64 = 12.3;
const RANGE: f64 = 3.1;
const MINUTES: u64 = 60;
const ROUTE_ATTEMPTS: u32 = 5;

#[derive(Clone, Copy, Debug, Default)]
struct Outcome {
    messages: usize,
    delivered: usize,
    confirmed: usize,
    hops: usize,
    airtime_ms: u64,
}

struct Trip {
    from: usize,
    to: usize,
    message: Vec<u8>,
    ack: Vec<u8>,
    delivered: bool,
    confirmed: bool,
}

fn routed(payload: Payload, path: Path) -> Vec<u8> {
    Packet {
        route_type: RouteType::Direct,
        transport_codes: None,
        path: RoutePath::Normal(path),
        payload,
    }
    .encode()
    .unwrap()
}

/// What a phone goes by: the payload of a routed packet at the end of its route.
fn arrived(bytes: &[u8]) -> Option<Vec<u8>> {
    let packet = Packet::decode(bytes).ok()?;
    let at_end = packet.route_type.is_direct() && packet.normal_path()?.hop_count() == 0;
    at_end.then(|| packet.payload.encode().unwrap())
}

fn payload(bytes: &[u8]) -> Vec<u8> {
    Packet::decode(bytes).unwrap().payload.encode().unwrap()
}

/// The path of the first copy of a flood that reaches the other phone, as the apps use it.
fn find_route(mesh: &mut Mesh, repeaters: usize, from: usize, to: usize, id: u32) -> Option<Path> {
    let bytes = direct_message(b'?', id);
    let first = mesh.world.sent.borrow().len();
    mesh.world
        .transmit(from, &bytes, super::airtime_ms(bytes.len()));
    mesh.run_ms(12_000);
    let sent = mesh.world.sent.borrow();
    (first..sent.len())
        .filter(|&index| sent[index].from < repeaters && mesh.world.received(to, index))
        .filter(|&index| payload(&sent[index].bytes) == payload(&bytes))
        .min_by_key(|&index| sent[index].end)
        .and_then(|index| {
            Packet::decode(&sent[index].bytes)
                .ok()?
                .normal_path()
                .cloned()
        })
}

/// Starts the first `repeaters` of these radios, which use `firmware` in turn.
fn start(
    places: &[(f64, f64)],
    repeaters: usize,
    firmware: &[Firmware],
    commands: &[&str],
    seed: u32,
) -> Mesh {
    let mut snr = Vec::new();
    for (b, &(bx, by)) in places.iter().enumerate() {
        for (a, &(ax, ay)) in places[..b].iter().enumerate() {
            let distance = (ax - bx).hypot(ay - by).max(0.2);
            if distance < link::EDGE * RANGE {
                snr.push(((a, b), link::snr_db(distance, RANGE)));
            }
        }
    }
    let links: Vec<_> = snr.iter().map(|&(link, _)| link).collect();
    let firmware: Vec<_> = firmware.iter().copied().cycle().take(repeaters).collect();
    let mut mesh = Mesh::fading(&firmware, &links, &snr, seed);
    for node in 0..repeaters {
        for command in commands {
            assert!(mesh.ask(node, command).contains("OK"));
        }
    }
    mesh
}

/// `floods` group messages a minute go through the same repeaters. `far` puts two
/// villages in a row, with a phone at each end. The repeaters use `firmware` in turn.
fn measure(firmware: &[Firmware], commands: &[&str], floods: u64, far: bool, seed: u32) -> Outcome {
    let (phone, village) = VILLAGE.split_last().unwrap();
    let mut places = village.to_vec();
    if far {
        places.extend(village.iter().map(|&(x, y)| (x + NEXT_VILLAGE, y)));
    }
    let repeaters = places.len();
    places.push(*phone);
    places.push((
        if far {
            2.0 * NEXT_VILLAGE
        } else {
            NEXT_VILLAGE
        },
        3.6,
    ));
    if !far {
        places.extend(SPREADERS);
    }
    let mut mesh = start(&places, repeaters, firmware, commands, seed);
    let mut random = Random((u64::from(seed) << 9 | 77).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let mut id = 1_000_000;
    let mut routes = BTreeMap::new();
    for from in repeaters..places.len() {
        for to in (repeaters..places.len()).filter(|&to| to != from) {
            for _ in 0..ROUTE_ATTEMPTS {
                id += 1;
                if let Some(path) = find_route(&mut mesh, repeaters, from, to, id) {
                    routes.insert((from, to), path);
                    break;
                }
            }
        }
    }
    let routes: Vec<_> = routes.into_iter().collect();
    mesh.run_ms(60_000);

    let start = mesh.world.now.get();
    let stop = start + MINUTES * 60_000;
    let mut scanned = mesh.world.sent.borrow().len();
    let measured_from = scanned;
    let mut next_message = start + 1_000;
    let mut next_flood = if floods == 0 { u64::MAX } else { start };
    let mut flood_id = 0;
    let mut waiting: Vec<(usize, u64, Vec<u8>)> = Vec::new();
    let mut trips: Vec<Trip> = Vec::new();
    let mut outcome = Outcome::default();
    while mesh.world.now.get() < stop + 40_000 {
        mesh.run_ms(100);
        let now = mesh.world.now.get();
        if now < stop && now >= next_message {
            next_message = now + 5_000 + random.below(10_000);
            let ((from, to), path) = &routes[random.below(routes.len() as u64) as usize];
            id += 1;
            outcome.hops += path.hop_count();
            let ack_hash = id.wrapping_mul(0x9e37_79b9).to_le_bytes().to_vec();
            let ack = routed(Payload::Ack(AckPayload { ack_hash }), path.reversed());
            let text = Packet::decode(&direct_message(b'?', id)).unwrap().payload;
            let message = routed(text, path.clone());
            waiting.push((*from, now, message.clone()));
            trips.push(Trip {
                from: *from,
                to: *to,
                message,
                ack,
                delivered: false,
                confirmed: false,
            });
        }
        if now < stop && now >= next_flood {
            next_flood = now + random.below(2 * 60_000 / floods);
            flood_id += 1;
            let phone = repeaters + random.below((places.len() - repeaters) as u64) as usize;
            waiting.push((phone, now, super::message(super::REAL, flood_id)));
        }
        let mut later = Vec::new();
        for (node, at, bytes) in waiting.drain(..) {
            if at > now {
                later.push((node, at, bytes));
            } else if let Some(end) = mesh.world.busy_until(node) {
                later.push((node, end + 1 + random.below(200), bytes));
            } else {
                mesh.world
                    .transmit(node, &bytes, super::airtime_ms(bytes.len()));
            }
        }
        waiting = later;
        let sent = mesh.world.sent.borrow();
        while scanned < sent.len() && sent[scanned].end <= now {
            let index = scanned;
            scanned += 1;
            let Some(heard) = arrived(&sent[index].bytes) else {
                continue;
            };
            for trip in trips.iter_mut().rev().take(12) {
                if !trip.delivered
                    && heard == payload(&trip.message)
                    && mesh.world.received(trip.to, index)
                {
                    trip.delivered = true;
                    waiting.push((trip.to, now + 200, trip.ack.clone()));
                } else if !trip.confirmed
                    && heard == payload(&trip.ack)
                    && mesh.world.received(trip.from, index)
                {
                    trip.confirmed = true;
                }
            }
        }
    }
    outcome.messages = trips.len();
    outcome.delivered = trips.iter().filter(|trip| trip.delivered).count();
    outcome.confirmed = trips.iter().filter(|trip| trip.confirmed).count();
    outcome.airtime_ms = mesh.world.sent.borrow()[measured_from..]
        .iter()
        .filter(|sent| sent.from < repeaters)
        .map(|sent| sent.end - sent.start)
        .sum::<u64>()
        / repeaters as u64;
    outcome
}

/// Prints the table of docs/src/simulated-mesh.md.
#[test]
#[ignore = "takes minutes; run with --release and --nocapture"]
fn routed_messages() {
    const SEEDS: u32 = 10;
    println!("| Route | Floods a minute | Firmware | Delivered | Confirmed | Airtime |");
    println!("| --- | --- | --- | --- | --- | --- |");
    for (far, floods) in [(false, 0), (false, 25), (true, 0), (true, 15)] {
        let cases: &[(&str, &[Firmware], &[&str])] = &[
            #[cfg(official)]
            ("Official", &[Firmware::OfficialDutch], &[]),
            #[cfg(official)]
            (
                "Half official, half Terp",
                &[Firmware::OfficialDutch, Firmware::OursDutch],
                &[],
            ),
            (
                "Terp, `direct.resend off`",
                &[Firmware::OursDutch],
                &["set direct.resend off"],
            ),
            ("Terp", &[Firmware::OursDutch], &[]),
        ];
        for &(name, firmware, commands) in cases {
            let mut sum = Outcome::default();
            for seed in 1..=SEEDS {
                let one = measure(firmware, commands, floods, far, seed);
                sum.messages += one.messages;
                sum.delivered += one.delivered;
                sum.confirmed += one.confirmed;
                sum.hops += one.hops;
                sum.airtime_ms += one.airtime_ms;
            }
            let share = |count: usize| 100.0 * count as f64 / sum.messages as f64;
            println!(
                "| {:.1} hops | {floods} | {name} | {:.1}% | {:.1}% | {:.2}% |",
                sum.hops as f64 / sum.messages as f64,
                share(sum.delivered),
                share(sum.confirmed),
                100.0 * sum.airtime_ms as f64
                    / f64::from(SEEDS)
                    / (MINUTES * 60_000 + 40_000) as f64,
            );
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Spread {
    /// Percentages: of the repeaters a message reached, and of the messages that
    /// reached the phone at the other end.
    repeaters: f64,
    phone: f64,
    airtime: f64,
}

/// `villages` in a row, with a phone at both ends that send `per_minute` group
/// messages together. Next to them `junk` a minute comes from the first village.
fn spread(
    firmware: &[Firmware],
    commands: &[&str],
    (villages, per_minute, junk): (usize, u64, u64),
    seed: u32,
) -> Spread {
    let (phone, village) = VILLAGE.split_last().unwrap();
    let mut places: Vec<_> = (0..villages)
        .flat_map(|n| {
            village
                .iter()
                .map(move |&(x, y)| (x + n as f64 * NEXT_VILLAGE, y))
        })
        .collect();
    let repeaters = places.len();
    places.extend([*phone, (villages as f64 * NEXT_VILLAGE, 3.6), (6.3, 3.4)]);
    let mut mesh = start(&places, repeaters, firmware, commands, seed);
    let mut random = Random((u64::from(seed) << 9 | 77).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let mut next = mesh.world.now.get() + 1_000;
    // The first 20 minutes don't count.
    let from = next + 20 * 60_000;
    let stop = from + MINUTES * 60_000;
    // When each real message was sent, and to which phone.
    let mut real = Vec::new();
    let mut spam = 0;
    while next < stop {
        mesh.run_ms(next.saturating_sub(mesh.world.now.get()));
        let is_junk = random.below(per_minute + junk) < junk;
        let side = random.below(2) as usize;
        let node = repeaters + if is_junk { 2 } else { side };
        if let Some(end) = mesh.world.busy_until(node) {
            next = end + 1 + random.below(200);
            continue;
        }
        let now = mesh.world.now.get();
        let bytes = if is_junk {
            spam += 1;
            super::message(super::SPAM, spam)
        } else {
            real.push((now, repeaters + 1 - side));
            super::message(super::REAL, real.len() as u32 - 1)
        };
        mesh.world
            .transmit(node, &bytes, super::airtime_ms(bytes.len()));
        next = now + 500 + random.below(2 * 60_000 / (per_minute + junk));
    }
    mesh.run_ms(60_000);

    let mut reached = BTreeSet::new();
    let mut airtime = 0;
    for (index, packet) in mesh.world.sent.borrow().iter().enumerate() {
        if packet.start < from {
            continue;
        }
        if packet.from < repeaters {
            airtime += packet.end - packet.start;
        }
        let Some(id) = super::real_id(&packet.bytes) else {
            continue;
        };
        let (sent, phone) = real[id as usize];
        if sent < from || packet.end > sent + 60_000 {
            continue;
        }
        let nodes = (0..repeaters).chain([phone]);
        reached.extend(
            nodes
                .filter(|&node| mesh.world.received(node, index))
                .map(|node| (id, node)),
        );
    }
    let messages = real.iter().filter(|(sent, _)| *sent >= from).count();
    let phones = reached
        .iter()
        .filter(|(_, node)| *node >= repeaters)
        .count();
    let share = |count: usize, of: usize| 100.0 * count as f64 / of as f64;
    Spread {
        repeaters: share(reached.len() - phones, messages * repeaters),
        phone: share(phones, messages),
        airtime: 100.0 * airtime as f64 / ((stop + 60_000 - from) * repeaters as u64) as f64,
    }
}

/// Prints the second table: floods over one to three villages.
#[test]
#[ignore = "takes minutes; run with --release and --nocapture"]
fn long_floods() {
    const SEEDS: u32 = 10;
    println!("| Villages | Messages | Junk | Firmware | Repeaters | Far phone | Airtime |");
    println!("| --- | --- | --- | --- | --- | --- | --- |");
    for load in [(1, 5, 0), (3, 5, 0), (2, 15, 0), (1, 5, 25)] {
        let cases: &[(&str, &[Firmware], &[&str])] = &[
            #[cfg(official)]
            ("Official", &[Firmware::OfficialDutch], &[]),
            #[cfg(official)]
            (
                "Half of each",
                &[Firmware::OfficialDutch, Firmware::OursDutch],
                &[],
            ),
            (
                "Terp, `flood.resend off`",
                &[Firmware::OursDutch],
                &["set flood.resend off"],
            ),
            ("Terp", &[Firmware::OursDutch], &[]),
        ];
        for &(name, firmware, commands) in cases {
            let runs: Vec<_> = (1..=SEEDS)
                .map(|seed| spread(firmware, commands, load, seed))
                .collect();
            let mean =
                |value: fn(&Spread) -> f64| runs.iter().map(value).sum::<f64>() / f64::from(SEEDS);
            let (villages, messages, junk) = load;
            println!(
                "| {villages} | {messages} | {junk} | {name} | {:.1}% | {:.1}% | {:.2}% |",
                mean(|run| run.repeaters),
                mean(|run| run.phone),
                mean(|run| run.airtime),
            );
        }
    }
}

/// Prints the third table: the village with everything half as far apart.
#[test]
#[ignore = "takes minutes; run with --release and --nocapture"]
fn dense_village() {
    const SEEDS: u32 = 10;
    println!("| Messages a minute | Junk a minute | Firmware | Delivered | Airtime |");
    println!("| --- | --- | --- | --- | --- |");
    for (real_per_minute, junk) in [(5, 0), (15, 0), (30, 0), (5, 25)] {
        let load = Load {
            village: Village::Dense,
            real_per_minute,
            attack: if junk == 0 {
                Attack::None
            } else {
                Attack::Junk
            },
            attack_per_minute: junk,
            warmup_ms: 20 * 60_000,
            measure_ms: MINUTES * 60_000,
            window_ms: 60_000,
        };
        let cases: &[(&str, Firmware)] = &[
            #[cfg(official)]
            ("Official", Firmware::OfficialDutch),
            ("Terp", Firmware::OursDutch),
        ];
        for &(name, firmware) in cases {
            let runs: Vec<_> = (1..=SEEDS)
                .map(|seed| super::measure(firmware, load, seed))
                .collect();
            let mean = |value: fn(&super::Measured) -> f64| {
                runs.iter().map(value).sum::<f64>() / runs.len() as f64
            };
            println!(
                "| {real_per_minute} | {junk} | {name} | {:.1}% | {:.2}% |",
                mean(|run| run.delivered),
                mean(|run| run.airtime),
            );
        }
    }
}
