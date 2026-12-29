//! What the repeater passed on since startup, and why it didn't pass on the rest,
//! for `stats-forward`. What the spam filters drop is in their own counters.

use super::{channel_filter::Refusal, trace::Verdict};
use alloc::{format, string::String};
use core::cell::{Cell, RefCell};
use terp_protocol::SeenPacketCache;

/// Floods to remember that weren't passed on, to count their copies once.
const REMEMBERED: usize = 64;

#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    floods: u32,
    routed: u32,
    region: u32,
    hops: u32,
    loops: u32,
    queue_full: u32,
    paused: u32,
    other: u32,
}

pub(super) struct ForwardStats {
    counts: Cell<Counts>,
    refused: RefCell<SeenPacketCache>,
}

impl ForwardStats {
    pub fn new() -> Self {
        Self {
            counts: Cell::default(),
            refused: RefCell::new(SeenPacketCache::new(REMEMBERED)),
        }
    }

    /// Counts what was done with a packet. `flood` is the signature of a flood, and
    /// `None` for a packet with a known route: most of those are for others.
    pub fn count(&self, verdict: Verdict, flood: Option<[u8; 8]>) {
        let mut counts = self.counts.get();
        let count = match (verdict, flood) {
            (Verdict::Forward { .. }, Some(_)) => &mut counts.floods,
            (Verdict::Forward { .. }, None) => &mut counts.routed,
            (Verdict::QueueFull, _) => &mut counts.queue_full,
            (Verdict::Duplicate | Verdict::ForThisNode, _) | (_, None) => return,
            (Verdict::Drop(reason) | Verdict::NotForwarded(reason), _) => match reason {
                "unknown or denied flood region" => &mut counts.region,
                "advert hop limit" | "unscoped hop limit" | "path full" => &mut counts.hops,
                "loop detected" => &mut counts.loops,
                "repeat off" | "battery low" => &mut counts.paused,
                "own advert" | "old or too frequent advert" | "busy, and from another region" => {
                    return;
                }
                _ if [Refusal::Malformed, Refusal::Blocked, Refusal::Rate]
                    .iter()
                    .any(|refusal| refusal.reason() == reason) =>
                {
                    return;
                }
                _ => &mut counts.other,
            },
        };
        *count = count.saturating_add(1);
        let is_new = matches!(verdict, Verdict::Forward { .. })
            || flood.is_none_or(|flood| self.refused.borrow_mut().check_and_insert(flood));
        if is_new {
            self.counts.set(counts);
        }
    }

    /// What `stats-forward` shows. It has to fit in one message.
    pub fn text(&self) -> String {
        let counts = self.counts.get();
        format!(
            "{{\"floods\":{},\"routed\":{},\"region\":{},\"hops\":{},\"loops\":{},\"queue_full\":{},\"paused\":{},\"other\":{}}}",
            counts.floods,
            counts.routed,
            counts.region,
            counts.hops,
            counts.loops,
            counts.queue_full,
            counts.paused,
            counts.other
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flood_that_is_not_passed_on_counts_once() {
        let stats = ForwardStats::new();
        let far = Verdict::NotForwarded("advert hop limit");
        for id in [1, 1, 2, 1] {
            stats.count(far, Some([id; 8]));
        }
        stats.count(Verdict::Forward { delay_ms: 1 }, Some([1; 8]));
        stats.count(Verdict::Forward { delay_ms: 1 }, None);
        stats.count(Verdict::QueueFull, Some([3; 8]));
        stats.count(Verdict::QueueFull, None);
        stats.count(Verdict::Drop("invalid advert signature"), Some([4; 8]));
        // Counted elsewhere, or nothing for this repeater to pass on.
        stats.count(Verdict::Duplicate, Some([5; 8]));
        stats.count(Verdict::Drop(Refusal::Blocked.reason()), Some([6; 8]));
        stats.count(Verdict::NotForwarded("not the next hop"), None);
        assert_eq!(
            stats.text(),
            r#"{"floods":1,"routed":1,"region":0,"hops":2,"loops":0,"queue_full":2,"paused":0,"other":1}"#
        );
    }

    #[test]
    fn large_numbers_still_fit_in_one_message() {
        let stats = ForwardStats::new();
        stats.counts.set(Counts {
            floods: 9_999_999,
            routed: 9_999_999,
            region: 9_999_999,
            hops: 9_999_999,
            loops: 9_999_999,
            queue_full: 9_999_999,
            paused: 9_999_999,
            other: 9_999_999,
        });
        // The tool puts a number of three in front.
        assert!(stats.text().len() + 3 < 160, "{}", stats.text().len());
    }
}
