//! Limits how many flooded direct messages (TXT_MSG) a repeater passes on, as
//! `filter rate 02` in the Dutch MeshCore firmware. A phone floods a direct
//! message only while it has no route to the receiver, so honest ones are rare,
//! and a repeater can't read them to tell them apart. All senders share the limit,
//! but what entered the mesh at one repeater can only use part of it, and what this
//! repeater hears straight from phones even less once that is more than people send.

use alloc::{format, string::String, vec::Vec};

/// The longest window, a day.
pub const MAX_SECONDS: u32 = 86_400;

/// At most `limit` messages in `seconds`; a limit of 0 is no limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirectRate {
    pub limit: u16,
    pub seconds: u32,
}

impl DirectRate {
    /// `<type> <limit> <seconds>`, as the command takes it. Only type 02.
    pub fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_ascii_whitespace();
        let (kind, limit, seconds) = (words.next()?, words.next()?, words.next()?);
        if words.next().is_some() || !matches!(kind, "2" | "02") {
            return None;
        }
        Some(Self {
            limit: limit.parse().ok()?,
            seconds: seconds
                .parse()
                .ok()
                .filter(|seconds| (1..=MAX_SECONDS).contains(seconds))?,
        })
    }

    /// This percentage of the limit, at least one message.
    fn part(self, percent: u32) -> Self {
        Self {
            limit: (u32::from(self.limit) * percent / 100).max(1) as u16,
            ..self
        }
    }

    pub fn text(&self) -> String {
        format!("02 {} {}", self.limit, self.seconds)
    }
}

/// The limits of `filter rate 02 auto`, as Dutch MeshCore advises for a typical
/// repeater and for a busy or abused one.
pub const QUIET: DirectRate = DirectRate {
    limit: 20,
    seconds: 60,
};
pub const BUSY: DirectRate = DirectRate {
    limit: 5,
    seconds: 60,
};

/// `filter rate 02`: the limit an owner chose, or one that follows how busy the
/// repeater is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectLimit {
    Auto,
    Fixed(DirectRate),
}

impl DirectLimit {
    /// `auto`, or `<type> <limit> <seconds>` as `DirectRate::parse` takes it.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "02 auto" | "2 auto" | "auto" => Some(Self::Auto),
            text => DirectRate::parse(text).map(Self::Fixed),
        }
    }

    pub fn text(&self) -> String {
        match self {
            Self::Auto => String::from("02 auto"),
            Self::Fixed(rate) => rate.text(),
        }
    }

    /// The rate that applies now.
    pub fn rate(&self, busy: bool) -> DirectRate {
        match self {
            Self::Auto if busy => BUSY,
            Self::Auto => QUIET,
            Self::Fixed(rate) => *rate,
        }
    }
}

/// Percentage of the limit for messages that entered the mesh at one repeater,
/// so that a spammer there leaves room for the others. At 40 one phone without
/// spam loses nothing up to 15 messages a minute; at 25 it does.
const ENTRY_PERCENT: u32 = 40;
/// More new messages a minute than this straight from phones is spam. One phone
/// or a few send at most that many, and lose nothing.
const HEARD_PER_MINUTE: u64 = 20;
/// Percentage of the limit for messages straight from phones during such spam.
const HEARD_PERCENT: u32 = 20;
/// Paths can be made up, so there is no end to the entries.
const MAX_ENTRIES: usize = 16;

/// The limit, for all messages and for each repeater where they entered.
#[derive(Clone, Debug, Default)]
pub struct DirectLimiter {
    all: Allowance,
    /// The first byte of the entry repeater's hash.
    entries: Vec<(u8, Allowance)>,
    /// How fast messages come straight from phones, and their part during spam.
    heard: Arrivals,
    heard_part: Allowance,
}

impl DirectLimiter {
    /// Whether a new message may pass, and if so, takes it from the allowance.
    /// `entry` is the first repeater of its path, none if this is the first.
    pub fn allows(&mut self, entry: Option<u8>, rate: DirectRate, now_ms: u64) -> bool {
        let Some(entry) = entry.filter(|_| rate.limit > 0) else {
            if !self.heard.too_many(now_ms) || rate.limit == 0 {
                return self.all.allows(rate, now_ms);
            }
            let mut part = self.heard_part.clone();
            let allowed =
                part.allows(rate.part(HEARD_PERCENT), now_ms) && self.all.allows(rate, now_ms);
            if allowed {
                self.heard_part = part;
            }
            return allowed;
        };
        let part = rate.part(ENTRY_PERCENT);
        let found = self.entries.iter().position(|(key, _)| *key == entry);
        let mut own = found.map_or_else(Allowance::default, |index| self.entries[index].1.clone());
        if !own.allows(part, now_ms) || !self.all.allows(rate, now_ms) {
            return false;
        }
        // The one that used least makes room.
        let index = found.or_else(|| {
            (self.entries.len() == MAX_ENTRIES)
                .then(|| (0..MAX_ENTRIES).min_by_key(|&index| self.entries[index].1.full_at_ms))?
        });
        match index {
            Some(index) => self.entries[index] = (entry, own),
            None => self.entries.push((entry, own)),
        }
        true
    }
}

/// A generic cell rate algorithm: a burst of `limit`, then one message every
/// `seconds / limit`. It keeps one time, so its memory never grows.
#[derive(Clone, Debug, Default)]
struct Allowance {
    /// When the allowance is full again.
    full_at_ms: u64,
}

impl Allowance {
    fn allows(&mut self, rate: DirectRate, now_ms: u64) -> bool {
        if rate.limit == 0 {
            return true;
        }
        let window_ms = u64::from(rate.seconds) * 1000;
        let full_at_ms = self
            .full_at_ms
            .max(now_ms)
            .saturating_add(window_ms / u64::from(rate.limit));
        if full_at_ms - now_ms > window_ms {
            return false;
        }
        self.full_at_ms = full_at_ms;
        true
    }
}

/// Counts what arrives, passed on or not, as a bucket that leaks
/// `HEARD_PER_MINUTE`: too many is more than a minute's worth.
#[derive(Clone, Debug, Default)]
struct Arrivals {
    empty_at_ms: u64,
}

impl Arrivals {
    fn too_many(&mut self, now_ms: u64) -> bool {
        self.empty_at_ms = self
            .empty_at_ms
            .max(now_ms)
            .saturating_add(60_000 / HEARD_PER_MINUTE)
            // So that it ends within half a minute after the spam.
            .min(now_ms.saturating_add(90_000));
        self.empty_at_ms - now_ms > 60_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIVE_A_MINUTE: DirectRate = DirectRate {
        limit: 5,
        seconds: 60,
    };

    fn passed(limiter: &mut DirectLimiter, rate: DirectRate, times_ms: &[u64]) -> usize {
        times_ms
            .iter()
            .filter(|now| limiter.allows(None, rate, **now))
            .count()
    }

    #[test]
    fn allows_a_burst_then_the_rate() {
        let mut limiter = DirectLimiter::default();
        let start = 1_000_000;
        assert_eq!(passed(&mut limiter, FIVE_A_MINUTE, &[start; 8]), 5);
        // One comes back every 12 seconds.
        assert!(!limiter.allows(None, FIVE_A_MINUTE, start + 11_999));
        assert!(limiter.allows(None, FIVE_A_MINUTE, start + 12_000));
        assert!(!limiter.allows(None, FIVE_A_MINUTE, start + 12_000));
        // A steady flood gets 5 a minute through, however fast it is:
        let flood: Vec<u64> = (0..6_000).map(|i| start + 100_000 + i * 100).collect();
        // The burst, then one at 12 s, 24 s, ... up to 588 s.
        let mut all = Allowance::default();
        let passed_all = flood.iter().filter(|now| all.allows(FIVE_A_MINUTE, **now));
        assert_eq!(passed_all.count(), 5 + 49);
        // After a quiet minute, the whole burst again.
        assert_eq!(
            passed(&mut limiter, FIVE_A_MINUTE, &[start + 800_000; 8]),
            5
        );
    }

    #[test]
    fn one_entry_repeater_leaves_room_for_the_others() {
        let mut limiter = DirectLimiter::default();
        let mut from = |entry, times| {
            (0..times)
                .filter(|_| limiter.allows(entry, FIVE_A_MINUTE, 0))
                .count()
        };
        assert_eq!(from(Some(1), 100), 2);
        assert_eq!(from(Some(2), 1), 1);
        assert_eq!(from(None, 1), 1);
        // The limit of all together still holds, whatever the path says.
        assert_eq!(
            (3..=255).map(|entry| from(Some(entry), 1)).sum::<usize>(),
            1
        );
        assert!(limiter.allows(Some(1), FIVE_A_MINUTE, 60_000));
        // Even the lowest limit lets one through.
        let one = DirectRate {
            limit: 1,
            seconds: 60,
        };
        assert!(DirectLimiter::default().allows(Some(1), one, 0));
    }

    #[test]
    fn spam_straight_from_phones_gets_a_small_part() {
        let every = |ms: u64, count: u64| (0..count).map(move |i| i * ms).collect::<Vec<_>>();
        let mut limiter = DirectLimiter::default();
        // 20 a minute for ten minutes is not spam.
        assert_eq!(passed(&mut limiter, QUIET, &every(3_000, 200)), 200);
        // At 60 a minute for ten minutes, the start passes and then 4 a minute.
        let mut limiter = DirectLimiter::default();
        let through = passed(&mut limiter, QUIET, &every(1_000, 600));
        assert!((60..=80).contains(&through), "{through}");
        // Messages from elsewhere still have their own part.
        assert!(limiter.allows(Some(1), QUIET, 600_000));
        // It ends within half a minute after the spam.
        assert!(limiter.heard.too_many(600_000));
        assert!(!limiter.heard.too_many(633_000));
    }

    #[test]
    fn made_up_paths_fill_a_bounded_table() {
        let mut limiter = DirectLimiter::default();
        let many = DirectRate {
            limit: 1_000,
            seconds: 60,
        };
        for _ in 0..3 {
            assert!(limiter.allows(Some(0), many, 0));
        }
        for entry in 1..=255 {
            assert!(limiter.allows(Some(entry), many, 0));
        }
        assert_eq!(limiter.entries.len(), MAX_ENTRIES);
        // The one that used most is still known.
        assert!(limiter.entries.iter().any(|(entry, _)| *entry == 0));
    }

    #[test]
    fn a_limit_of_zero_is_none() {
        let mut limiter = DirectLimiter::default();
        let off = DirectRate {
            limit: 0,
            seconds: 60,
        };
        assert_eq!(passed(&mut limiter, off, &[0; 1000]), 1000);
        assert!((0..1000).all(|_| limiter.allows(Some(1), off, 0)));
        // More than a thousand a second costs nothing each, and never overflows.
        let many = DirectRate {
            limit: u16::MAX,
            seconds: 1,
        };
        assert_eq!(passed(&mut limiter, many, &[u64::MAX - 5_000; 100]), 100);
        let day = DirectRate {
            limit: 1,
            seconds: MAX_SECONDS,
        };
        assert_eq!(
            passed(&mut DirectLimiter::default(), day, &[u64::MAX / 2; 3]),
            1
        );
    }

    #[test]
    fn parses_the_command_of_dutch_meshcore() {
        assert_eq!(DirectRate::parse("02 5 60"), Some(FIVE_A_MINUTE));
        assert_eq!(DirectRate::parse("2 5 60"), Some(FIVE_A_MINUTE));
        assert_eq!(
            DirectRate::parse("02 0 1"),
            Some(DirectRate {
                limit: 0,
                seconds: 1
            })
        );
        assert_eq!(FIVE_A_MINUTE.text(), "02 5 60");
        assert_eq!(DirectLimit::parse("02 auto"), Some(DirectLimit::Auto));
        assert_eq!(DirectLimit::parse("auto"), Some(DirectLimit::Auto));
        assert_eq!(DirectLimit::Auto.text(), "02 auto");
        assert_eq!(DirectLimit::Auto.rate(false), QUIET);
        assert_eq!(DirectLimit::Auto.rate(true), BUSY);
        let fixed = DirectLimit::parse("02 5 60").unwrap();
        assert_eq!(fixed, DirectLimit::Fixed(FIVE_A_MINUTE));
        assert_eq!(
            (fixed.rate(false), fixed.text()),
            (FIVE_A_MINUTE, "02 5 60".into())
        );
        assert_eq!(DirectLimit::parse("05 auto"), None);
        for bad in [
            "",
            "02",
            "02 5",
            "05 5 60",
            "02 -1 60",
            "02 65536 60",
            "02 5 0",
            "02 5 86401",
            "02 5 60 3",
            "02 x 60",
        ] {
            assert_eq!(DirectRate::parse(bad), None, "{bad}");
        }
    }
}
