//! Who is logged in to the room, and how far each has read.
use crate::app::{RateLimiter, remote::ReplyRoute};
use alloc::vec::Vec;
use terp_protocol::PERM_ACL_ADMIN;

/// As many as the official room server remembers.
pub const MAX_MEMBERS: usize = 32;
/// A member who doesn't confirm this many posts in a row is away, and gets the
/// rest after sending something again.
const MAX_FAILURES: u8 = 3;
const MAX_POSTS_AN_HOUR: u32 = 60;

/// A post on its way.
pub struct Pending {
    pub ack: [u8; 4],
    pub timestamp: u32,
    pub until_ms: u64,
}

pub struct Member {
    pub key: [u8; 32],
    pub secret: [u8; 32],
    pub role: u8,
    pub route: ReplyRoute,
    /// The timestamp of the last post it has.
    pub since: u32,
    pub last_timestamp: u32,
    pub last_request: u32,
    pub last_seen_ms: u64,
    pub pending: Option<Pending>,
    failures: u8,
    /// Differs for each post sent, so that repeaters don't drop a repeated one.
    pub attempt: u8,
    pub limit: RateLimiter,
    /// Flash doesn't have it as it is now.
    pub unsaved: bool,
}

impl Member {
    /// It sent something, so it can get posts again.
    pub fn seen(&mut self, now_ms: u64) {
        self.last_seen_ms = now_ms;
        self.failures = 0;
    }

    pub fn confirmed(&mut self) {
        self.failures = 0;
    }

    /// Whether it can be sent a post now. Also gives up on a late confirmation.
    pub fn is_ready(&mut self, now_ms: u64) -> bool {
        if self.pending.as_ref().is_some_and(|p| now_ms >= p.until_ms) {
            self.pending = None;
            self.failures += 1;
        }
        self.pending.is_none() && !self.is_away()
    }

    pub fn is_away(&self) -> bool {
        self.failures >= MAX_FAILURES
    }
}

#[derive(Default)]
pub struct Members(pub Vec<Member>);

impl Members {
    pub fn find(&mut self, key: &[u8; 32]) -> Option<&mut Member> {
        self.0.iter_mut().find(|member| &member.key == key)
    }

    /// The member with this key, new if need be. A full room forgets the one it
    /// heard longest ago, but never an admin.
    pub fn admit(
        &mut self,
        key: &[u8; 32],
        secret: &[u8; 32],
        route: ReplyRoute,
    ) -> Option<&mut Member> {
        let known = self.0.iter().position(|member| &member.key == key);
        let index = match known {
            Some(index) => index,
            None => {
                if self.0.len() >= MAX_MEMBERS {
                    let (oldest, _) = self
                        .0
                        .iter()
                        .enumerate()
                        .filter(|(_, member)| member.role != PERM_ACL_ADMIN)
                        .min_by_key(|(_, member)| member.last_seen_ms)?;
                    self.0.remove(oldest);
                }
                self.0.push(Member {
                    key: *key,
                    secret: *secret,
                    role: 0,
                    route,
                    since: 0,
                    last_timestamp: 0,
                    last_request: 0,
                    last_seen_ms: 0,
                    pending: None,
                    failures: 0,
                    attempt: 0,
                    limit: RateLimiter::new(MAX_POSTS_AN_HOUR, 3_600_000),
                    unsaved: false,
                });
                self.0.len() - 1
            }
        };
        self.0.get_mut(index)
    }
}
