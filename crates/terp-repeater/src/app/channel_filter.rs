//! Checks flooded group texts on channels whose key anyone can know: Public, and
//! the hashtag channels on the watch list, whose key is derived from the name as
//! the MeshCore apps do. As the Dutch MeshCore packet filter, a message is only
//! judged when its MAC checks out under one of those keys: about one private
//! channel in 256 shares a hash byte with Public, and its messages must pass.
//! A blocked channel is recognised the same way, and nothing on it is passed on.

use super::crypto::open_group;
use alloc::{string::String, vec::Vec};
use terp_protocol::GroupEncryptedPayload;
use sha2::{Digest, Sha256};

/// The Public channel's key, as in the official firmware and apps.
const PUBLIC_KEY: [u8; 16] = [
    0x8b, 0x33, 0x87, 0xe9, 0xc5, 0xcd, 0xea, 0x6a, 0xc9, 0xe5, 0xed, 0xba, 0xa1, 0x15, 0xcd, 0x72,
];
const PUBLIC: &str = "Public";
/// How many hashtag channels each list holds.
const MAX_HASHTAGS: usize = 4;
const MAX_NAME_LEN: usize = 31;
/// One week, the longest `filter age`.
pub const MAX_AGE_MINUTES: u16 = 10_080;
/// 2026-01-01. A clock before it has not been set: unset, it counts from zero.
const CLOCK_SET_AFTER: u32 = 1_767_225_600;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Channel {
    name: String,
    key: [u8; 32],
    hash: u8,
}

impl Channel {
    fn new(name: &str, key: [u8; 16]) -> Self {
        let mut padded = [0; 32];
        padded[..16].copy_from_slice(&key);
        Self {
            name: String::from(name),
            key: padded,
            hash: Sha256::digest(key)[0],
        }
    }

    fn public() -> Self {
        Self::new(PUBLIC, PUBLIC_KEY)
    }

    fn hashtag(name: &str) -> Self {
        let digest = Sha256::digest(name.as_bytes());
        Self::new(name, digest[..16].try_into().unwrap())
    }

    /// The message, if it is on this channel.
    fn open(&self, payload: &GroupEncryptedPayload) -> Option<Vec<u8>> {
        (self.hash == payload.channel_hash)
            .then(|| open_group(&self.key, payload))
            .flatten()
    }
}

/// The settings of the check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelFilter {
    /// Drop messages whose text is empty, invalid UTF-8 or ends with two spaces,
    /// or whose time is zero.
    pub malformed: bool,
    /// Drop messages more than this many minutes off the repeater's clock; 0 is off.
    pub age_minutes: u16,
    watched: Vec<Channel>,
    /// Channels of which nothing is passed on.
    blocked: Vec<Channel>,
}

/// Why a message was not passed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Malformed,
    Old,
    /// On a blocked channel.
    Blocked,
    /// Over `filter rate`, of flooded direct messages.
    Rate,
}

impl Refusal {
    /// As `trace` and the log give it.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Malformed | Self::Old => "malformed or old group text",
            Self::Blocked => "blocked channel",
            Self::Rate => "too many flooded direct messages",
        }
    }
}

/// Messages refused since startup.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Refused {
    pub malformed: u32,
    pub old: u32,
    pub blocked: u32,
    pub rate: u32,
}

impl Refused {
    pub fn count(&mut self, refusal: Refusal) {
        let counter = match refusal {
            Refusal::Malformed => &mut self.malformed,
            Refusal::Old => &mut self.old,
            Refusal::Blocked => &mut self.blocked,
            Refusal::Rate => &mut self.rate,
        };
        *counter = counter.saturating_add(1);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelError {
    /// Not `#` and 1 to 30 characters without spaces or commas.
    Name,
    Full,
}

/// Adds a hashtag channel to a list, or does nothing if it is there already.
fn add_hashtag(list: &mut Vec<Channel>, name: &str) -> Result<(), ChannelError> {
    let valid = name.len() <= MAX_NAME_LEN
        && name.strip_prefix('#').is_some_and(|rest| {
            !rest.is_empty() && !rest.contains(|c: char| c == ',' || c.is_whitespace())
        });
    if !valid {
        return Err(ChannelError::Name);
    }
    if list.iter().any(|channel| channel.name == name) {
        return Ok(());
    }
    if list.iter().filter(|channel| channel.name != PUBLIC).count() >= MAX_HASHTAGS {
        return Err(ChannelError::Full);
    }
    list.push(Channel::hashtag(name));
    Ok(())
}

/// Removes a channel from a list, and returns whether it was there.
fn remove(list: &mut Vec<Channel>, name: &str) -> bool {
    let before = list.len();
    list.retain(|channel| channel.name != name);
    list.len() != before
}

/// The names, separated by commas, as stored.
fn names(list: &[Channel]) -> String {
    let names: Vec<&str> = list.iter().map(|channel| channel.name.as_str()).collect();
    names.join(",")
}

/// People write the app's own channel in either case.
fn is_public(name: &str) -> bool {
    name.eq_ignore_ascii_case(PUBLIC)
}

impl ChannelFilter {
    pub const fn new(malformed: bool, age_minutes: u16) -> Self {
        Self {
            malformed,
            age_minutes,
            watched: Vec::new(),
            blocked: Vec::new(),
        }
    }

    /// Adds a hashtag channel, or does nothing if it is watched already.
    pub fn watch(&mut self, name: &str) -> Result<(), ChannelError> {
        add_hashtag(&mut self.watched, name)
    }

    /// Removes a hashtag channel, and returns whether it was watched.
    pub fn unwatch(&mut self, name: &str) -> bool {
        remove(&mut self.watched, name)
    }

    /// The watched channels, separated by commas, as stored.
    pub fn watch_list(&self) -> String {
        names(&self.watched)
    }

    /// Replaces the watch list with a stored one.
    pub fn set_watch_list(&mut self, list: &str) -> Result<(), ChannelError> {
        let mut next = Self::new(self.malformed, self.age_minutes);
        for name in list.split(',').filter(|name| !name.is_empty()) {
            next.watch(name)?;
        }
        self.watched = next.watched;
        Ok(())
    }

    /// Blocks Public or a hashtag channel, or does nothing if it is blocked already.
    pub fn block(&mut self, name: &str) -> Result<(), ChannelError> {
        if !is_public(name) {
            return add_hashtag(&mut self.blocked, name);
        }
        if !self.blocked.iter().any(|channel| channel.name == PUBLIC) {
            self.blocked.insert(0, Channel::public());
        }
        Ok(())
    }

    /// Passes a channel on again, and returns whether it was blocked.
    pub fn unblock(&mut self, name: &str) -> bool {
        remove(
            &mut self.blocked,
            if is_public(name) { PUBLIC } else { name },
        )
    }

    /// The blocked channels, separated by commas, as stored.
    pub fn block_list(&self) -> String {
        names(&self.blocked)
    }

    /// Replaces the blocked channels with a stored list.
    pub fn set_block_list(&mut self, list: &str) -> Result<(), ChannelError> {
        let mut next = Self::new(self.malformed, self.age_minutes);
        for name in list.split(',').filter(|name| !name.is_empty()) {
            next.block(name)?;
        }
        self.blocked = next.blocked;
        Ok(())
    }

    /// Whether a group text or datagram is on a blocked channel.
    pub fn blocks(&self, payload: &GroupEncryptedPayload) -> bool {
        self.blocked
            .iter()
            .any(|channel| channel.open(payload).is_some())
    }

    /// Whether a flooded group text must not be passed on. `now_s` is the
    /// repeater's clock.
    pub fn check(&self, payload: &GroupEncryptedPayload, now_s: u32) -> Option<Refusal> {
        if !self.malformed && self.age_minutes == 0 {
            return None;
        }
        let plaintext = core::iter::once(&Channel::public())
            .chain(&self.watched)
            .find_map(|channel| channel.open(payload))?;
        if self.malformed && !well_formed(&plaintext) {
            return Some(Refusal::Malformed);
        }
        let timestamp = u32::from_le_bytes(plaintext.get(..4)?.try_into().ok()?);
        let limit_s = u32::from(self.age_minutes) * 60;
        (limit_s > 0 && clock_set(now_s) && timestamp.abs_diff(now_s) > limit_s)
            .then_some(Refusal::Old)
    }
}

/// Whether the clock has been set, so that times can be judged by it.
pub fn clock_set(now_s: u32) -> bool {
    now_s >= CLOCK_SET_AFTER
}

/// As the Dutch MeshCore firmware checks it: a time that isn't zero, and text
/// that is valid UTF-8 and not empty. Unlike it, the time isn't compared with
/// our clock, which may be set wrong: that is `filter age`, off by default. And
/// the text type must be plain: the official firmware shows no other in a
/// group, and made-up contents rarely have one. Two spaces at the end are of
/// spam on the Dutch mesh, which gets one more each time a message is sent again,
/// so that repeaters take it for a new one; phones leave one at most. The
/// plaintext is a 4-byte time, a byte with the text type in its upper 6 bits, and
/// the text, padded with zeroes.
fn well_formed(plaintext: &[u8]) -> bool {
    let [t0, t1, t2, t3, flags, text @ ..] = plaintext else {
        return false;
    };
    let timestamp = u32::from_le_bytes([*t0, *t1, *t2, *t3]);
    if timestamp == 0 {
        return false;
    }
    if flags >> 2 != 0 {
        return false;
    }
    let end = text
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(text.len());
    end > 0 && core::str::from_utf8(&text[..end]).is_ok_and(|text| !text.ends_with("  "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::{
        Aes128,
        cipher::{BlockCipherEncrypt, KeyInit},
    };
    use hmac::{Hmac, Mac};

    const NOW: u32 = 1_790_000_000;

    /// A group text as the official firmware sends it on `channel`.
    fn sealed(channel: &Channel, timestamp: u32, text: &[u8]) -> GroupEncryptedPayload {
        seal(
            channel,
            &[&timestamp.to_le_bytes()[..], &[0], text].concat(),
        )
    }

    fn seal(channel: &Channel, plaintext: &[u8]) -> GroupEncryptedPayload {
        let mut plaintext = plaintext.to_vec();
        plaintext.resize(plaintext.len().next_multiple_of(16), 0);
        let cipher = Aes128::new_from_slice(&channel.key[..16]).unwrap();
        for block in plaintext.as_chunks_mut::<16>().0 {
            cipher.encrypt_block(block.into());
        }
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&channel.key).unwrap();
        mac.update(&plaintext);
        let digest = mac.finalize().into_bytes();
        GroupEncryptedPayload {
            channel_hash: channel.hash,
            mac: [digest[0], digest[1]],
            ciphertext: plaintext,
        }
    }

    fn public() -> Channel {
        Channel::public()
    }

    fn both() -> ChannelFilter {
        ChannelFilter::new(true, 60)
    }

    #[test]
    fn channel_hashes_are_the_official_ones() {
        assert_eq!(public().hash, 0x11);
        // Its key is the start of the name's SHA-256, as in the apps.
        let test = Channel::hashtag("#test");
        assert_eq!(&test.key[..4], &Sha256::digest(b"#test")[..4]);
        assert!(test.key[16..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn a_good_message_passes() {
        let message = sealed(&public(), NOW - 30, "alice: hello".as_bytes());
        assert_eq!(both().check(&message, NOW), None);
        let message = sealed(&public(), NOW, "bob: 👋 ok".as_bytes());
        assert_eq!(both().check(&message, NOW), None);
        // As a phone's keyboard leaves it.
        let message = sealed(&public(), NOW, b"alice: hello ");
        assert_eq!(both().check(&message, NOW), None);
    }

    #[test]
    fn bad_text_is_malformed() {
        for text in [&b"alice: \xff\xfe"[..], b"\xc0\x80", b"", b"alice: hi  "] {
            let message = sealed(&public(), NOW, text);
            assert_eq!(both().check(&message, NOW), Some(Refusal::Malformed));
        }
        let message = sealed(&public(), 0, b"alice: hi");
        assert_eq!(both().check(&message, NOW), Some(Refusal::Malformed));
        // A time far off is for `filter age` only: our clock may be wrong.
        for timestamp in [NOW - 8 * 24 * 3600, NOW + 8 * 24 * 3600] {
            let message = sealed(&public(), timestamp, b"alice: hi");
            assert_eq!(ChannelFilter::new(true, 0).check(&message, NOW), None);
        }
        // A text type other than plain, which no app shows.
        let plaintext = [&NOW.to_le_bytes()[..], &[1 << 2], b"alice: hi"].concat();
        let message = seal(&public(), &plaintext);
        assert_eq!(both().check(&message, NOW), Some(Refusal::Malformed));
        // Off, the same messages pass.
        let message = sealed(&public(), NOW, b"\xff");
        assert_eq!(ChannelFilter::new(false, 0).check(&message, NOW), None);
    }

    #[test]
    fn a_message_whose_mac_fails_is_not_judged() {
        // Junk on Public's hash byte, or a private channel that shares it.
        let mut message = sealed(&public(), NOW, b"\xff");
        message.mac[0] ^= 1;
        assert_eq!(both().check(&message, NOW), None);
    }

    #[test]
    fn an_unknown_channel_passes() {
        let message = sealed(&Channel::hashtag("#elsewhere"), 0, b"\xff");
        assert_eq!(both().check(&message, NOW), None);
    }

    #[test]
    fn a_watched_hashtag_channel_is_checked() {
        let channel = Channel::hashtag("#dutch");
        let mut filter = both();
        filter.watch("#dutch").unwrap();
        let message = sealed(&channel, NOW, b"\xff");
        assert_eq!(filter.check(&message, NOW), Some(Refusal::Malformed));
        assert!(filter.unwatch("#dutch"));
        assert_eq!(filter.check(&message, NOW), None);
    }

    #[test]
    fn old_and_early_messages_are_dropped_by_age() {
        let filter = ChannelFilter::new(false, 60);
        for (offset, refused) in [(-3601, true), (-3600, false), (3601, true), (120, false)] {
            let message = sealed(&public(), NOW.wrapping_add_signed(offset), b"alice: hi");
            let expected = refused.then_some(Refusal::Old);
            assert_eq!(filter.check(&message, NOW), expected, "{offset}");
        }
    }

    #[test]
    fn nothing_is_judged_by_a_clock_that_is_not_set() {
        // An unset clock counts the seconds since startup.
        let uptime = 5_000;
        let message = sealed(&public(), NOW, b"alice: hi");
        assert_eq!(both().check(&message, uptime), None);
        // Except a time of zero, which no sender gives.
        let message = sealed(&public(), 0, b"alice: hi");
        assert_eq!(both().check(&message, uptime), Some(Refusal::Malformed));
    }

    #[test]
    fn the_watch_list_is_bounded_and_round_trips() {
        let mut filter = both();
        for name in [
            "bots",
            "#",
            "#a b",
            "#a,b",
            "#0123456789012345678901234567890",
        ] {
            assert_eq!(filter.watch(name), Err(ChannelError::Name), "{name}");
        }
        filter.set_watch_list("#a,#b,#c").unwrap();
        filter.watch("#a").unwrap();
        filter.watch("#d").unwrap();
        assert_eq!(filter.watch("#e"), Err(ChannelError::Full));
        assert_eq!(filter.watch_list(), "#a,#b,#c,#d");
        let mut copy = ChannelFilter::new(true, 60);
        copy.set_watch_list(&filter.watch_list()).unwrap();
        assert_eq!(copy, filter);
        assert!(copy.set_watch_list("#a,b").is_err());
        assert_eq!(copy, filter);
    }

    #[test]
    fn nothing_on_a_blocked_channel_passes() {
        let mut filter = ChannelFilter::new(false, 0);
        let on_public = sealed(&public(), NOW, b"alice: hi");
        let on_hashtag = sealed(&Channel::hashtag("#bots"), NOW, b"alice: hi");
        // Another channel than the app's own Public.
        let on_other = sealed(&Channel::hashtag("#public"), NOW, b"alice: hi");
        assert!(!filter.blocks(&on_public));
        filter.block("public").unwrap();
        filter.block("#bots").unwrap();
        assert!(filter.blocks(&on_public) && filter.blocks(&on_hashtag));
        assert!(!filter.blocks(&on_other));
        // A private channel that shares Public's hash byte.
        let mut private = on_public.clone();
        private.mac[0] ^= 1;
        assert!(!filter.blocks(&private));
        assert!(filter.unblock("PUBLIC") && !filter.unblock("Public"));
        assert!(!filter.blocks(&on_public) && filter.blocks(&on_hashtag));
    }

    #[test]
    fn the_block_list_is_bounded_and_round_trips() {
        let mut filter = both();
        filter.set_block_list("#a,#b,#c,#d").unwrap();
        // Public doesn't take the place of a hashtag channel.
        filter.block("Public").unwrap();
        filter.block("Public").unwrap();
        assert_eq!(filter.block("#e"), Err(ChannelError::Full));
        assert_eq!(filter.block("bots"), Err(ChannelError::Name));
        assert_eq!(filter.block_list(), "Public,#a,#b,#c,#d");
        let mut copy = both();
        copy.set_block_list(&filter.block_list()).unwrap();
        assert_eq!(copy, filter);
        assert!(copy.set_block_list("Public,b").is_err());
        assert_eq!(copy, filter);
        copy.set_block_list("").unwrap();
        assert_eq!(copy, both());
    }
}
