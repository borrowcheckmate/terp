//! The last posts, in the order they came in.
use super::Member;
use alloc::{collections::VecDeque, string::String, vec::Vec};

/// As many as the official room server keeps.
pub const MAX_POSTS: usize = 32;
/// The longest text that fits in a packet with its author.
pub const MAX_POST_LEN: usize = 151;
/// Members hear of a post this long after it came in, as with the official one.
const SYNC_DELAY_MS: u64 = 6_000;

pub struct Post {
    /// Each has its own, later than that of the post before it.
    pub timestamp: u32,
    pub author: [u8; 32],
    pub text: String,
    ready_ms: u64,
}

impl Post {
    pub fn encode(&self) -> Vec<u8> {
        [
            &self.timestamp.to_le_bytes()[..],
            &self.author,
            self.text.as_bytes(),
        ]
        .concat()
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let (timestamp, rest) = bytes.split_first_chunk::<4>()?;
        let (author, text) = rest.split_first_chunk::<32>()?;
        Some(Self {
            timestamp: u32::from_le_bytes(*timestamp),
            author: *author,
            text: String::from(core::str::from_utf8(text).ok()?),
            ready_ms: 0,
        })
    }

    fn is_for(&self, member: &Member) -> bool {
        self.timestamp > member.since && self.author != member.key
    }
}

#[derive(Default)]
pub struct Posts(VecDeque<Post>);

impl Posts {
    /// The posts that were kept, at most `MAX_POSTS`.
    pub fn load(records: &[Vec<u8>]) -> Self {
        Self(
            records
                .iter()
                .filter(|record| super::subject(record).is_none())
                .filter_map(|record| Post::decode(record))
                .collect(),
        )
    }

    /// The clock can be behind the last post, as a restart forgets the time.
    /// Members only ask for later posts, so a new one still has to be later.
    pub fn add(&mut self, author: [u8; 32], text: &str, now_s: u32, now_ms: u64) -> &Post {
        let after = self
            .0
            .back()
            .map_or(0, |post| post.timestamp.saturating_add(1));
        if self.0.len() == MAX_POSTS {
            self.0.pop_front();
        }
        self.0.push_back(Post {
            timestamp: now_s.max(after),
            author,
            text: String::from(&text[..text.floor_char_boundary(MAX_POST_LEN)]),
            ready_ms: now_ms + SYNC_DELAY_MS,
        });
        &self.0[self.0.len() - 1]
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The oldest post that `member` still has to get.
    pub fn next_for(&self, member: &Member, now_ms: u64) -> Option<&Post> {
        self.0
            .iter()
            .find(|post| post.is_for(member) && post.ready_ms <= now_ms)
    }

    pub fn waiting_for(&self, member: &Member) -> usize {
        self.0.iter().filter(|post| post.is_for(member)).count()
    }
}
