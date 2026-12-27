//! Takes the time from the adverts it hears, as `clock mesh` of the Dutch
//! MeshCore firmware does, for boards that forget it when they restart.
//!
//! Every node signs its adverts with its own time. When enough nodes agree,
//! that is the time. Keys are free to make, so this gives a likely time, not a
//! certain one: whoever sets the clock another way wins.

use super::{AppContext, RateLimiter, channel_filter::clock_set};
use crate::platform::{Platform, Storage};
use alloc::{format, string::String, vec::Vec};
use defmt::info;
use terp_protocol::{PUB_KEY_SIZE, Packet, Payload};

const NODES: usize = 16;
/// How many nodes have to agree, and they have to be most of those heard.
const QUORUM: usize = 5;
/// How far from the middle one a node still agrees, in seconds. Adverts take up
/// to a minute to arrive, and many clocks are a little off.
const WINDOW_S: u32 = 300;
/// A difference this small, in seconds, is left alone.
const TOLERANCE_S: u32 = 60;
/// Many repeaters flood an advert only every 47 hours. The uptime, by which
/// adverts are kept, drifts a few seconds in that time.
const KEEP_S: u32 = 48 * 3600;
/// Checking a signature is slow, and anyone can send adverts.
const CHECKS_PER_MINUTE: u32 = 20;

struct Sample {
    /// The start of the public key.
    key: [u8; 8],
    timestamp: u32,
    /// The uptime when it was heard.
    heard_s: u32,
}

impl Sample {
    /// What the time was at our start, according to this node.
    fn start_s(&self) -> u32 {
        self.timestamp.saturating_sub(self.heard_s)
    }
}

pub(crate) struct MeshClock {
    samples: Vec<Sample>,
    /// Whether the clock has the time that this set.
    is_ours: bool,
    checks: RateLimiter,
}

impl MeshClock {
    pub fn new() -> Self {
        Self {
            samples: Vec::with_capacity(NODES),
            is_ours: false,
            checks: RateLimiter::new(CHECKS_PER_MINUTE, 60_000),
        }
    }

    /// Whether an advert with this time tells something. An older one than the
    /// last of its node may be a recording.
    fn is_news(&self, key: [u8; 8], timestamp: u32) -> bool {
        clock_set(timestamp)
            && self
                .samples
                .iter()
                .all(|sample| sample.key != key || sample.timestamp < timestamp)
    }

    fn add(&mut self, key: [u8; 8], timestamp: u32, uptime_s: u32) {
        self.samples
            .retain(|s| s.key != key && uptime_s.saturating_sub(s.heard_s) <= KEEP_S);
        if self.samples.len() == NODES {
            // They are in the order they were heard.
            self.samples.remove(0);
        }
        self.samples.push(Sample {
            key,
            timestamp,
            heard_s: uptime_s,
        });
    }

    /// The time now, if enough nodes agree on it.
    fn agreed(&self, uptime_s: u32) -> Option<u32> {
        let mut starts: Vec<u32> = self.samples.iter().map(Sample::start_s).collect();
        starts.sort_unstable();
        let middle = *starts.get(starts.len() / 2)?;
        let agreeing = starts
            .iter()
            .filter(|start| start.abs_diff(middle) <= WINDOW_S)
            .count();
        (agreeing >= QUORUM && agreeing * 2 > starts.len()).then(|| middle.saturating_add(uptime_s))
    }
}

/// Learns from a received packet, and sets the clock when enough nodes agree.
pub(super) async fn observe<P: Platform, S: Storage>(context: &AppContext<P, S>, packet: &Packet) {
    let Payload::Advert(advert) = &packet.payload else {
        return;
    };
    if !context.with_config(|config| config.clock_mesh()).await
        || is_own(context, &advert.public_key).await
    {
        return;
    }
    let now_ms = context.platform.now_millis();
    let now_s = context.platform.now_seconds();
    let uptime_s = u32::try_from(now_ms / 1000).unwrap_or(u32::MAX);
    let mut key = [0; 8];
    key.copy_from_slice(&advert.public_key[..8]);

    let mut clock = context.mesh_clock.borrow_mut();
    if (clock_set(now_s) && !clock.is_ours)
        || !clock.is_news(key, advert.timestamp)
        || !clock.checks.allow(now_ms)
        || !advert.verify_signature()
    {
        return;
    }
    clock.add(key, advert.timestamp, uptime_s);
    if let Some(time) = clock.agreed(uptime_s)
        && time.abs_diff(now_s) > TOLERANCE_S
    {
        context.platform.set_wall_clock(time);
        clock.is_ours = true;
        info!("Clock: set from the mesh, unix={}", time);
    }
}

/// Our own adverts come back with the time that this set.
async fn is_own<P: Platform, S: Storage>(
    context: &AppContext<P, S>,
    public_key: &[u8; PUB_KEY_SIZE],
) -> bool {
    *public_key == context.public_key().await
        || public_key == context.room.borrow().identity().public_key()
}

/// Sets the clock for the owner. Only forward, unless the mesh had set it, as
/// adverts with an earlier time than the last are ignored by others.
pub(super) fn set<P: Platform, S: Storage>(context: &AppContext<P, S>, unix_seconds: u32) -> bool {
    if context.mesh_clock.borrow().is_ours {
        context.platform.set_wall_clock(unix_seconds);
    } else if !context.platform.set_wall_clock_if_forward(unix_seconds) {
        return false;
    }
    context.clock_was_set();
    true
}

/// What `clock` answers.
pub(super) async fn text<P: Platform, S: Storage>(context: &AppContext<P, S>) -> String {
    let on = context.with_config(|config| config.clock_mesh()).await;
    let now_s = context.platform.now_seconds();
    let clock = context.mesh_clock.borrow();
    let source = if clock.is_ours {
        String::from(" (from the mesh)")
    } else if clock_set(now_s) {
        String::new()
    } else if on {
        format!(
            " (not set, heard {} of the {QUORUM} nodes it needs)",
            clock.samples.len()
        )
    } else {
        String::from(" (not set)")
    };
    format!("Clock: {now_s}{source}")
}

impl<P, S> AppContext<P, S> {
    /// Tells that something better than the mesh set the clock.
    pub fn clock_was_set(&self) {
        self.mesh_clock.borrow_mut().is_ours = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u32 = 1_790_000_000;

    /// A clock that heard these nodes, by their difference with the real time.
    fn heard(differences: &[i32]) -> MeshClock {
        let mut clock = MeshClock::new();
        for (node, difference) in (0..).zip(differences) {
            let uptime_s = 100 * u32::from(node);
            let timestamp = (START + uptime_s).saturating_add_signed(*difference);
            assert!(clock.is_news([node; 8], timestamp));
            clock.add([node; 8], timestamp, uptime_s);
        }
        clock
    }

    #[test]
    fn five_nodes_that_agree_give_the_time() {
        assert_eq!(heard(&[0, 1, -20, 3]).agreed(1000), None);
        assert_eq!(heard(&[0, 1, -20, 3, 40]).agreed(1000), Some(START + 1001));
    }

    #[test]
    fn a_minority_that_is_wrong_changes_nothing() {
        let year = 365 * 24 * 3600;
        let clock = heard(&[year, 0, year, 0, year, 0, 0, year, 0, 0]);
        assert_eq!(clock.agreed(1000), Some(START + 1000));
        // Half and half doesn't tell.
        assert_eq!(
            heard(&[year, 0, year, 0, year, 0, 0, year, 0, year]).agreed(1000),
            None
        );
    }

    #[test]
    fn unset_clocks_and_recordings_are_no_news() {
        let mut clock = heard(&[0]);
        // Where the official firmware starts counting without a clock.
        assert!(!clock.is_news([9; 8], 1_715_770_351));
        assert!(!clock.is_news([0; 8], START));
        assert!(!clock.is_news([0; 8], START - 86_400));
        assert!(clock.is_news([0; 8], START + 60));
        clock.add([0; 8], START + 60, 60);
        assert_eq!(clock.samples.len(), 1);
    }

    #[test]
    fn it_remembers_a_few_nodes_for_two_days() {
        let mut clock = heard(&[0; NODES + 4]);
        assert_eq!(clock.samples.len(), NODES);
        assert_eq!(clock.samples[0].key, [4; 8]);
        let later = KEEP_S + 100 * NODES as u32;
        clock.add([99; 8], START + later, later);
        assert!(clock.samples.len() < 6, "{}", clock.samples.len());
    }
}
