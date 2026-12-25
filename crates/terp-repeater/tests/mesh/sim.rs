//! The simulated radio channel, clock and devices, and the repeaters on them.
use crate::{console::SimConsole, group_text, in_region};
use embedded_hal_async::delay::DelayNs;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, VecDeque},
    future::{Future, poll_fn},
    pin::Pin,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};
use terp_protocol::Packet;
use terp_repeater::{
    Platform,
    app::config::RadioConfig,
    memory::MemoryProfile,
    platform::{ChannelStatus, OtaStatus, Radio, ReceivedPacket},
};

mod firmware;
pub mod link;
#[cfg(official)]
#[path = "official/node.rs"]
pub mod official;

#[cfg(official)]
use firmware::DUTCH_COMMANDS;
pub use firmware::Firmware;
use firmware::{DUTCH_REGIONS, NO_REGIONS, SimPosts, SimSettings, SimStorage, run_repeater};

const SNR_QUARTERS: i16 = 20;
const RSSI: i16 = -90;
/// Four symbols at the Dutch settings, rounded as in `official::run`, so that
/// both firmwares notice a transmission equally soon.
const DETECT_MS: u64 = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Transmission {
    pub from: usize,
    pub start: u64,
    pub end: u64,
    pub bytes: Vec<u8>,
    /// Symbols of preamble.
    pub preamble: u16,
}

impl Transmission {
    fn overlaps(&self, other: &Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Received,
    Collision,
    Sending,
    /// Too weak to decode, on a link with an SNR.
    Faded,
}

/// The clock and the radio channel that all nodes share.
#[derive(Default)]
pub struct World {
    pub now: Cell<u64>,
    deadlines: RefCell<BTreeSet<u64>>,
    /// Pairs of nodes that hear each other.
    pub links: RefCell<BTreeSet<(usize, usize)>>,
    /// The average SNR of links that can fade. The others always decode.
    snr: RefCell<BTreeMap<(usize, usize), f64>>,
    /// Picks the fading.
    seed: Cell<u32>,
    pub sent: RefCell<Vec<Transmission>>,
    /// The longest airtime so far.
    longest_ms: Cell<u64>,
    /// Added to every node's clock, which otherwise counts from the start as an
    /// unset one does.
    pub clock_offset_s: Cell<u32>,
    /// The battery in mV and the temperature in 0.1 °C that every node measures,
    /// which has neither otherwise. The official one then has 4000 mV.
    pub measured: Cell<Option<(u16, i16)>>,
}

impl World {
    async fn sleep_until(&self, deadline: u64) {
        poll_fn(|_| {
            if self.now.get() >= deadline {
                return Poll::Ready(());
            }
            self.deadlines.borrow_mut().insert(deadline);
            Poll::Pending
        })
        .await
    }

    /// The first transmission that can still be on air at `time`. They are kept
    /// in the order they started. Without this, long runs take minutes.
    fn on_air_from(&self, sent: &[Transmission], time: u64) -> usize {
        sent.partition_point(|packet| packet.start + self.longest_ms.get() < time)
    }

    /// A transmission with the 32 symbols of preamble that MeshCore sends.
    pub fn transmit(&self, from: usize, bytes: &[u8], airtime_ms: u32) -> u64 {
        self.transmit_with_preamble(from, bytes, airtime_ms, 32)
    }

    pub fn transmit_with_preamble(
        &self,
        from: usize,
        bytes: &[u8],
        airtime_ms: u32,
        preamble: u16,
    ) -> u64 {
        let start = self.now.get();
        let end = start + u64::from(airtime_ms);
        self.deadlines.borrow_mut().insert(end);
        self.longest_ms
            .set(self.longest_ms.get().max(u64::from(airtime_ms)));
        self.sent.borrow_mut().push(Transmission {
            from,
            start,
            end,
            bytes: bytes.to_vec(),
            preamble,
        });
        end
    }

    fn hears(&self, node: usize, from: usize) -> bool {
        self.links
            .borrow()
            .contains(&(node.min(from), node.max(from)))
    }

    /// What became of a transmission at `node`, or `None` if it's out of range.
    /// A packet is lost if `node` was transmitting, or if anything else was
    /// audible on the channel at the same time, or if it faded.
    pub fn outcome(&self, node: usize, index: usize) -> Option<Outcome> {
        let sent = self.sent.borrow();
        let packet = &sent[index];
        if !self.hears(node, packet.from) {
            return None;
        }
        let mut outcome = Outcome::Received;
        let near = self.on_air_from(&sent, packet.start)
            ..sent.partition_point(|other| other.start < packet.end);
        for (other_index, other) in near.clone().zip(&sent[near]) {
            if other_index == index || !other.overlaps(packet) {
                continue;
            }
            if other.from == node {
                return Some(Outcome::Sending);
            }
            if self.hears(node, other.from) {
                outcome = Outcome::Collision;
            }
        }
        let pair = (node.min(packet.from), node.max(packet.from));
        if outcome == Outcome::Received
            && let Some(&snr) = self.snr.borrow().get(&pair)
            && !link::decodes(snr, packet.preamble, self.seed.get(), node, index)
        {
            outcome = Outcome::Faded;
        }
        Some(outcome)
    }

    /// When the last transmission that `node` notices on the channel ends.
    pub fn busy_until(&self, node: usize) -> Option<u64> {
        let now = self.now.get();
        let sent = self.sent.borrow();
        sent[self.on_air_from(&sent, now)..]
            .iter()
            .filter(|packet| {
                // It notices its own at once, and others after half a scan.
                packet.end > now
                    && (packet.from == node
                        || self.hears(node, packet.from) && packet.start + DETECT_MS <= now)
            })
            .map(|packet| packet.end)
            .max()
    }

    pub fn received(&self, node: usize, index: usize) -> bool {
        self.outcome(node, index) == Some(Outcome::Received)
    }
}

struct SimRadio {
    world: Rc<World>,
    node: usize,
    config: Option<RadioConfig>,
    /// Transmissions already offered to the repeater: all before `next`, and
    /// these.
    next: usize,
    handled: BTreeSet<usize>,
    inbox: VecDeque<usize>,
}

impl SimRadio {
    fn new(world: Rc<World>, node: usize) -> Self {
        // One that restarts didn't hear what was sent before.
        let next = world.sent.borrow().len();
        Self {
            world,
            node,
            config: None,
            next,
            handled: BTreeSet::new(),
            inbox: VecDeque::new(),
        }
    }

    fn collect(&mut self) {
        let now = self.world.now.get();
        let sent = self.world.sent.borrow();
        for index in self.next..sent.len() {
            if sent[index].end <= now && !self.handled.contains(&index) {
                self.handled.insert(index);
                if self.world.received(self.node, index) {
                    self.inbox.push_back(index);
                }
            }
        }
        while self.handled.remove(&self.next) {
            self.next += 1;
        }
    }

    fn config(&self) -> RadioConfig {
        self.config.expect("radio used before start")
    }
}

impl Radio for SimRadio {
    async fn start(&mut self, config: RadioConfig) -> Result<(), ()> {
        self.config = Some(config);
        Ok(())
    }

    async fn start_receive(&mut self) -> Result<(), ()> {
        Ok(())
    }

    async fn wait_for_irq(&mut self) -> Result<(), ()> {
        poll_fn(|_| {
            self.collect();
            if self.inbox.is_empty() {
                Poll::Pending
            } else {
                Poll::Ready(Ok(()))
            }
        })
        .await
    }

    async fn read_received(
        &mut self,
        buffer: &mut [u8],
        _now_ms: u64,
    ) -> Result<Option<ReceivedPacket>, ()> {
        self.collect();
        let Some(index) = self.inbox.pop_front() else {
            return Ok(None);
        };
        let sent = self.world.sent.borrow();
        let bytes = &sent[index].bytes;
        buffer[..bytes.len()].copy_from_slice(bytes);
        Ok(Some(ReceivedPacket {
            len: bytes.len(),
            rssi: RSSI,
            snr_quarters: SNR_QUARTERS,
        }))
    }

    async fn channel_status(&mut self, now_ms: u64) -> Result<ChannelStatus, ()> {
        self.collect();
        if !self.inbox.is_empty() {
            return Ok(ChannelStatus::Receiving { until_ms: now_ms });
        }
        // A scan covers eight symbols and needs about half of them to notice a
        // transmission, so two nodes that start together still collide.
        let end = self.world.now.get() + 2 * DETECT_MS;
        self.world.sleep_until(end).await;
        let sent = self.world.sent.borrow();
        let busy = sent[self.world.on_air_from(&sent, end)..]
            .iter()
            .any(|packet| {
                self.world.hears(self.node, packet.from)
                    && packet.start + DETECT_MS <= end
                    && packet.end > end
            });
        drop(sent);
        Ok(if busy {
            ChannelStatus::Busy
        } else {
            ChannelStatus::Clear
        })
    }

    async fn sample_noise_floor(&mut self) -> Option<i16> {
        Some(-120)
    }

    async fn transmit(&mut self, payload: &[u8], preamble: u16) -> Result<(), ()> {
        let airtime_ms = self
            .config()
            .airtime_with_preamble_ms(payload.len(), preamble);
        let end = self
            .world
            .transmit_with_preamble(self.node, payload, airtime_ms, preamble);
        self.world.sleep_until(end).await;
        Ok(())
    }

    async fn shutdown(&mut self) -> Result<(), ()> {
        Ok(())
    }
}

struct SimDelay(Rc<World>);

impl DelayNs for SimDelay {
    async fn delay_ns(&mut self, ns: u32) {
        let ms = u64::from(ns).div_ceil(1_000_000);
        self.0.sleep_until(self.0.now.get() + ms).await;
    }

    async fn delay_ms(&mut self, ms: u32) {
        self.0.sleep_until(self.0.now.get() + u64::from(ms)).await;
    }
}

struct SimPlatform {
    world: Rc<World>,
    node: usize,
    seed: u32,
    random: Cell<u32>,
    /// Added to the uptime once this node's clock was set.
    clock_offset_s: Cell<Option<u32>>,
}

impl Platform for SimPlatform {
    type Delay = SimDelay;

    fn model(&self) -> &'static str {
        "simulator"
    }

    fn memory_profile(&self) -> MemoryProfile {
        // As many seen packets as the board with the fewest.
        MemoryProfile::new(0, 16, 32, 32, 1024)
    }

    fn identity_seed(&self) -> [u8; 32] {
        identity_seed(self.seed, self.node)
    }

    fn delay(&self) -> SimDelay {
        SimDelay(self.world.clone())
    }

    fn now_millis(&self) -> u64 {
        self.world.now.get()
    }

    fn now_seconds(&self) -> u32 {
        let offset_s = self.clock_offset_s.get();
        self.uptime_s() + offset_s.unwrap_or_else(|| self.world.clock_offset_s.get())
    }

    fn set_wall_clock(&self, unix_seconds: u32) {
        self.clock_offset_s
            .set(Some(unix_seconds - self.uptime_s()));
    }

    fn set_wall_clock_if_forward(&self, unix_seconds: u32) -> bool {
        let forward = unix_seconds > self.now_seconds();
        if forward {
            self.set_wall_clock(unix_seconds);
        }
        forward
    }

    fn random_u32(&self) -> u32 {
        // xorshift32: repeatable, with a different sequence on each node.
        let mut value = self.random.get();
        value ^= value << 13;
        value ^= value >> 17;
        value ^= value << 5;
        self.random.set(value);
        value
    }

    fn reboot(&self) -> ! {
        panic!("node {} rebooted", self.node)
    }

    fn start_ota(&self) {}

    fn stop_ota(&self) {}

    fn ota_status(&self) -> OtaStatus {
        OtaStatus::Stopped
    }
}

impl SimPlatform {
    fn uptime_s(&self) -> u32 {
        (self.world.now.get() / 1000) as u32
    }
}

// Distinct and never zero for up to 63 nodes.
fn random_seed(seed: u32, node: usize) -> u32 {
    (seed * 64 + node as u32 + 1).wrapping_mul(0x9e37_79b9)
}

// Forwarding delays follow from the node's key, so it has to vary too.
fn identity_seed(seed: u32, node: usize) -> [u8; 32] {
    let mut identity = [node as u8 + 1; 32];
    identity[..4].copy_from_slice(&seed.to_le_bytes());
    identity
}

#[derive(Default)]
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub struct Mesh {
    pub world: Rc<World>,
    nodes: Vec<Pin<Box<dyn Future<Output = ()>>>>,
    consoles: Vec<SimConsole>,
    posts: Vec<SimPosts>,
    seed: u32,
    /// How many transmissions belong to startup.
    pub started: usize,
    /// Whether messages have to be sent in the Dutch region.
    dutch: bool,
}

impl Mesh {
    /// Starts `repeaters` nodes and runs them until their startup adverts are
    /// over. Node number `repeaters` is the test's own transmitter.
    pub fn new(repeaters: usize, links: &[(usize, usize)], seed: u32) -> Self {
        Self::running(&vec![Firmware::Ours; repeaters], links, seed)
    }

    /// The same, with a choice of firmware for each node.
    pub fn running(firmware: &[Firmware], links: &[(usize, usize)], seed: u32) -> Self {
        Self::fading(firmware, links, &[], seed)
    }

    /// The same, where the links in `snr` fade: see `link`.
    pub fn fading(
        firmware: &[Firmware],
        links: &[(usize, usize)],
        snr: &[((usize, usize), f64)],
        seed: u32,
    ) -> Self {
        let repeaters = firmware.len();
        let world = Rc::new(World::default());
        world
            .links
            .borrow_mut()
            .extend(links.iter().map(|&(a, b)| (a.min(b), a.max(b))));
        world
            .snr
            .borrow_mut()
            .extend(snr.iter().map(|&((a, b), snr)| ((a.min(b), a.max(b)), snr)));
        world.seed.set(seed);
        let consoles: Vec<_> = (0..repeaters).map(|_| SimConsole::default()).collect();
        let posts: Vec<_> = (0..repeaters).map(|_| SimPosts::default()).collect();
        let nodes = consoles
            .iter()
            .zip(firmware)
            .enumerate()
            .map(
                |(node, (console, firmware))| -> Pin<Box<dyn Future<Output = ()>>> {
                    let (world, console) = (world.clone(), console.clone());
                    match firmware {
                        #[cfg(official)]
                        Firmware::Official | Firmware::OfficialDutch => {
                            Box::pin(official::run(world, node, seed, console, false))
                        }
                        #[cfg(official)]
                        Firmware::OfficialRoom => {
                            Box::pin(official::run(world, node, seed, console, true))
                        }
                        _ => {
                            let settings = match firmware {
                                Firmware::OursDutch => SimSettings::Saved(DUTCH_REGIONS),
                                Firmware::Filled(text) => SimSettings::Filled(text),
                                _ => SimSettings::Saved(NO_REGIONS),
                            };
                            let posts = posts[node].clone();
                            let storage = SimStorage { settings, posts };
                            Box::pin(run_repeater(world, node, seed, console, storage))
                        }
                    }
                },
            )
            .collect();
        let mut mesh = Self {
            world,
            nodes,
            consoles,
            posts,
            seed,
            started: 0,
            dutch: firmware.iter().any(|firmware| firmware.is_dutch()),
        };
        #[cfg(official)]
        for (node, _) in firmware
            .iter()
            .enumerate()
            .filter(|(_, firmware)| **firmware == Firmware::OfficialDutch)
        {
            for command in DUTCH_COMMANDS.lines() {
                mesh.type_line(node, command);
            }
        }
        mesh.run_ms(60_000);
        mesh.started = mesh.world.sent.borrow().len();
        mesh
    }

    /// Starts one of our repeaters again, with only what it had in flash. That
    /// is its posts, as the simulated flash doesn't keep new settings.
    pub fn restart(&mut self, node: usize) {
        let storage = SimStorage {
            settings: SimSettings::Saved(NO_REGIONS),
            posts: self.posts[node].clone(),
        };
        let console = self.consoles[node].clone();
        self.nodes[node] = Box::pin(run_repeater(
            self.world.clone(),
            node,
            self.seed,
            console,
            storage,
        ));
        self.run_ms(60_000);
    }

    pub fn run_ms(&mut self, duration_ms: u64) {
        let stop = self.world.now.get() + duration_ms;
        let woken = Arc::new(Woken::default());
        let waker = Waker::from(woken.clone());
        let mut context = Context::from_waker(&waker);
        loop {
            for node in &mut self.nodes {
                assert!(node.as_mut().poll(&mut context).is_pending());
            }
            if woken.0.swap(false, Ordering::Relaxed) {
                continue;
            }
            let now = self.world.now.get();
            let mut deadlines = self.world.deadlines.borrow_mut();
            *deadlines = deadlines.split_off(&(now + 1));
            match deadlines.first() {
                Some(&next) if next <= stop => self.world.now.set(next),
                _ => {
                    self.world.now.set(stop);
                    return;
                }
            }
        }
    }

    pub fn type_line(&self, node: usize, line: &str) {
        let mut input = self.consoles[node].0.borrow_mut();
        input.extend(line.bytes());
        input.push_back(b'\r');
    }

    /// What the node's console says to a command.
    pub fn ask(&mut self, node: usize, line: &str) -> String {
        self.consoles[node].1.borrow_mut().clear();
        self.type_line(node, line);
        self.run_ms(1_000);
        String::from_utf8(self.consoles[node].1.borrow().clone()).unwrap()
    }

    pub fn inject(&self, bytes: &[u8]) {
        self.world.transmit(self.nodes.len(), bytes, 400);
    }

    /// Injects a group message, sent the way the mesh's clients would.
    pub fn send_text(&self, id: u8) {
        let text = group_text(id);
        self.inject(&if self.dutch {
            in_region(&text, "nl")
        } else {
            text
        });
    }

    pub fn sent_by(&self, node: usize) -> Vec<Packet> {
        self.world.sent.borrow()[self.started..]
            .iter()
            .filter(|packet| packet.from == node)
            .map(|packet| Packet::decode(&packet.bytes).unwrap())
            .collect()
    }
}
