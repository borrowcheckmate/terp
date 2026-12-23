//! Whether the repeater is busy, as `dc.gate` of the Dutch MeshCore firmware
//! measures it: the share of the last minute it spent transmitting. Two
//! protections follow it: `dc.gate` sheds floods of other regions, and
//! `filter rate 02 auto` holds flooded direct messages to the strict limit.
//!
//! What those protections shed counts as sent here. Otherwise shedding makes the
//! repeater quiet, which lets everything through again, which makes it busy: it
//! would flip with every minute that the traffic lasts.

use super::regions::RegionMap;
use terp_protocol::Packet;

/// Six bins of 10 seconds, as `TxDutyWindow` of Dutch MeshCore.
const SLOTS: usize = 6;
const SLOT_MS: u64 = 10_000;
const WINDOW_MS: u64 = SLOTS as u64 * SLOT_MS;

/// In percent of the time. Dutch MeshCore takes 5 and 2; then the strict limit
/// also holds back honest flooded direct messages at 10 a minute in the simulated mesh.
pub const DEFAULT_THRESHOLD: u8 = 8;
pub const DEFAULT_HYSTERESIS: u8 = 3;
pub const MAX_HYSTERESIS: u8 = 50;

/// At most this much sent, in percent, is quiet: about 9 messages a minute in
/// the simulated mesh. Fixed, as it isn't about protection as the threshold is.
const QUIET_PERCENT: u8 = 3;

/// Whether a flood is in the repeater's default region. Without one, only
/// floods without a region are foreign.
pub fn is_own_region(regions: &RegionMap, packet: &Packet) -> bool {
    match (regions.match_flood_region(packet), regions.default_region()) {
        (Some(region), Some(home)) => region.id == home.id,
        (Some(region), None) => !region.is_wildcard(),
        (None, _) => false,
    }
}

/// `dc.gate`, `dc.gate.thresh` and `dc.gate.hyst`. The threshold and hysteresis
/// also decide when `filter rate 02 auto` is strict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateSettings {
    pub on: bool,
    pub threshold: u8,
    pub hysteresis: u8,
}

impl Default for GateSettings {
    fn default() -> Self {
        Self {
            on: false,
            threshold: DEFAULT_THRESHOLD,
            hysteresis: DEFAULT_HYSTERESIS,
        }
    }
}

impl GateSettings {
    pub fn parse_threshold(text: &str) -> Option<u8> {
        text.parse()
            .ok()
            .filter(|percent| (1..=100).contains(percent))
    }

    pub fn parse_hysteresis(text: &str) -> Option<u8> {
        text.parse()
            .ok()
            .filter(|percent| *percent <= MAX_HYSTERESIS)
    }
}

/// Airtime in a rolling window of a minute. Its memory never grows.
#[derive(Clone, Debug, Default)]
struct Window {
    slots: [u32; SLOTS],
    current: usize,
    slot_start_ms: u64,
}

impl Window {
    fn add(&mut self, now_ms: u64, airtime_ms: u32) {
        self.advance(now_ms);
        self.slots[self.current] = self.slots[self.current].saturating_add(airtime_ms);
    }

    /// The share of the last minute, rounded to a percent, at most 100.
    fn percent(&mut self, now_ms: u64) -> u8 {
        self.advance(now_ms);
        let sum: u64 = self.slots.iter().map(|&slot| u64::from(slot)).sum();
        ((sum * 100 + WINDOW_MS / 2) / WINDOW_MS).min(100) as u8
    }

    fn advance(&mut self, now_ms: u64) {
        // A clock that goes back leaves the bins as they are.
        let steps = now_ms.saturating_sub(self.slot_start_ms) / SLOT_MS;
        if steps >= SLOTS as u64 {
            *self = Self {
                slot_start_ms: now_ms,
                ..Self::default()
            };
            return;
        }
        for _ in 0..steps {
            self.current = (self.current + 1) % SLOTS;
            self.slots[self.current] = 0;
        }
        self.slot_start_ms += steps * SLOT_MS;
    }
}

/// The busy signal, with what it saw in the last minute.
#[derive(Clone, Debug, Default)]
pub struct Busy {
    sent: Window,
    shed: Window,
    heard: Window,
    busy: bool,
    /// When `busy` last changed.
    since_ms: u64,
    /// Floods `dc.gate` dropped since startup.
    pub gated: u32,
}

/// What `get dc.gate.status` shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub busy: bool,
    pub seconds: u64,
    pub sent_percent: u8,
    pub shed_percent: u8,
    pub heard_percent: u8,
    pub gated: u32,
}

impl Busy {
    pub fn sent(&mut self, now_ms: u64, airtime_ms: u32) {
        self.sent.add(now_ms, airtime_ms);
    }

    /// Airtime a protection saved because the repeater was busy.
    pub fn shed(&mut self, now_ms: u64, airtime_ms: u32) {
        self.shed.add(now_ms, airtime_ms);
    }

    pub fn heard(&mut self, now_ms: u64, airtime_ms: u32) {
        self.heard.add(now_ms, airtime_ms);
    }

    /// Share of the last minute in which the repeater transmitted.
    pub fn sent_percent(&mut self, now_ms: u64) -> u8 {
        self.sent.percent(now_ms)
    }

    /// Share of the last minute with packets from others.
    pub fn heard_percent(&mut self, now_ms: u64) -> u8 {
        self.heard.percent(now_ms)
    }

    /// Whether it sent so little that its forwards can take their time.
    pub fn is_quiet(&mut self, now_ms: u64) -> bool {
        self.sent.percent(now_ms) <= QUIET_PERCENT
    }

    /// Busy above `threshold` percent, and quiet again below `threshold - hysteresis`.
    pub fn is_busy(&mut self, now_ms: u64, threshold: u8, hysteresis: u8) -> bool {
        let percent = self
            .sent
            .percent(now_ms)
            .saturating_add(self.shed.percent(now_ms));
        let busy = if self.busy {
            // So that a hysteresis as large as the threshold can't keep it busy forever.
            percent >= threshold.saturating_sub(hysteresis).max(1)
        } else {
            percent > threshold
        };
        if busy != self.busy {
            self.busy = busy;
            self.since_ms = now_ms;
        }
        busy
    }

    pub fn status(&mut self, now_ms: u64, threshold: u8, hysteresis: u8) -> Status {
        let busy = self.is_busy(now_ms, threshold, hysteresis);
        Status {
            busy,
            seconds: now_ms.saturating_sub(self.since_ms) / 1000,
            sent_percent: self.sent.percent(now_ms),
            shed_percent: self.shed.percent(now_ms),
            heard_percent: self.heard.percent(now_ms),
            gated: self.gated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = 1_000_000;

    #[test]
    fn measures_the_last_minute() {
        let mut window = Window::default();
        assert_eq!(window.percent(START), 0);
        // 3 seconds in a minute is 5%.
        window.add(START, 3_000);
        assert_eq!(window.percent(START), 5);
        assert_eq!(window.percent(START + 50_000), 5);
        window.add(START + 55_000, 600);
        assert_eq!(window.percent(START + 55_000), 6);
        // The first bin ages out, the last one not yet.
        assert_eq!(window.percent(START + 75_000), 1);
        assert_eq!(window.percent(START + 200_000), 0);
        // Never more than all of the time, and no overflow.
        window.add(START + 200_000, u32::MAX);
        window.add(START + 200_000, u32::MAX);
        assert_eq!(window.percent(START + 200_000), 100);
        assert_eq!(window.percent(u64::MAX), 0);
        // A clock that goes back.
        window.add(START, 600);
        assert_eq!(window.percent(START), 1);
    }

    #[test]
    fn is_quiet_up_to_three_percent_of_the_last_minute() {
        let mut busy = Busy::default();
        assert!(busy.is_quiet(START));
        busy.sent(START, 1_800);
        assert!(busy.is_quiet(START));
        busy.sent(START, 600);
        assert!(!busy.is_quiet(START));
        assert!(busy.is_quiet(START + WINDOW_MS));
    }

    #[test]
    fn turns_busy_above_the_threshold_and_quiet_below_the_hysteresis() {
        let mut busy = Busy::default();
        let is_busy = |busy: &mut Busy, at| busy.is_busy(START + at, 5, 2);
        assert!(!is_busy(&mut busy, 0));
        busy.sent(START, 3_000);
        // 5% is not above 5%.
        assert!(!is_busy(&mut busy, 0));
        busy.sent(START, 600);
        assert!(is_busy(&mut busy, 0));
        busy.sent(START + 50_000, 2_400);
        // The first 6% has aged out; at 4%, between 3% and 5%, it stays busy.
        assert!(is_busy(&mut busy, 65_000));
        let status = busy.status(START + 65_000, 5, 2);
        assert_eq!(
            (status.busy, status.seconds, status.sent_percent),
            (true, 65, 4)
        );
        // Below 3% it is quiet, and has to go above 5% again to be busy.
        assert!(!is_busy(&mut busy, 115_000));
        busy.sent(START + 115_000, 2_400);
        assert!(!is_busy(&mut busy, 115_000));
        assert_eq!(busy.status(START + 125_000, 5, 2).seconds, 10);
    }

    #[test]
    fn what_was_shed_keeps_it_busy() {
        let mut busy = Busy::default();
        busy.sent(START, 4_000);
        assert!(busy.is_busy(START, 5, 2));
        // The spam goes on, but is no longer sent.
        busy.sent(START + 60_000, 600);
        busy.shed(START + 60_000, 3_000);
        busy.heard(START + 60_000, 12_000);
        assert!(busy.is_busy(START + 60_000, 5, 2));
        let status = busy.status(START + 60_000, 5, 2);
        assert_eq!(
            (
                status.sent_percent,
                status.shed_percent,
                status.heard_percent
            ),
            (1, 5, 20)
        );
        // Without a hysteresis it is quiet at the threshold.
        assert!(busy.is_busy(START + 60_000, 6, 0));
        assert!(!busy.is_busy(START + 120_000, 6, 0));
        // Nor with one as large as the threshold, once nothing is sent.
        busy.sent(START + 120_000, 6_000);
        assert!(busy.is_busy(START + 120_000, 5, 50));
        assert!(busy.is_busy(START + 179_000, 5, 50));
        assert!(!busy.is_busy(START + 200_000, 5, 50));
    }
}
