//! What resending and leaving out copies did since startup, for `stats-delivery`.

use super::{ShortHash, short};
use alloc::{format, string::String, vec::Vec};
use core::cell::{Cell, RefCell};
use terp_protocol::Path;

/// Floods sent again of which to count whether that helped.
const MAX_FLOODS_AGAIN: usize = 16;

#[derive(Debug, Default)]
pub(in crate::app) struct Counts {
    pub resent: Cell<u32>,
    pub arrived_after_resend: Cell<u32>,
    pub floods_resent: Cell<u32>,
    floods_arrived_after_resend: Cell<u32>,
    pub skipped: Cell<u32>,
    /// The signature of the last floods sent again, and the neighbours they were for.
    floods_again: RefCell<Vec<([u8; 8], Vec<ShortHash>)>>,
}

pub(super) fn add(count: &Cell<u32>) {
    count.set(count.get().saturating_add(1));
}

impl Counts {
    /// What `stats-delivery` shows.
    pub fn text(&self) -> String {
        format!(
            "{{\"resent\":{},\"arrived_after_resend\":{},\"floods_resent\":{},\"floods_arrived_after_resend\":{},\"skipped\":{}}}",
            self.resent.get(),
            self.arrived_after_resend.get(),
            self.floods_resent.get(),
            self.floods_arrived_after_resend.get(),
            self.skipped.get()
        )
    }

    /// Notes for whom a flood was sent again.
    pub fn flood_sent_again(&self, signature: [u8; 8], missing: Vec<ShortHash>) {
        let mut floods = self.floods_again.borrow_mut();
        if floods.len() >= MAX_FLOODS_AGAIN {
            floods.remove(0);
        }
        floods.push((signature, missing));
    }

    /// Counts a flood that a neighbour repeats only now that we sent it again. `path`
    /// is of a copy just heard.
    pub fn flood_heard(&self, signature: [u8; 8], path: &Path, node_hash: &[u8]) {
        let mut floods = self.floods_again.borrow_mut();
        let helped = floods.iter().position(|(sent, missing)| {
            *sent == signature
                && path
                    .hashes()
                    .zip(path.hashes().skip(1))
                    .any(|(from, to)| node_hash.starts_with(from) && missing.contains(&short(to)))
        });
        if let Some(index) = helped {
            floods.remove(index);
            add(&self.floods_arrived_after_resend);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use terp_protocol::HashSize;

    const US: [u8; 4] = [9, 9, 9, 9];

    #[test]
    fn a_flood_sent_again_helped_only_who_repeats_it_from_us_after_that() {
        let counts = Counts::default();
        let heard = |signature, hops: &[u8]| {
            let path = Path::new(HashSize::One, hops.to_vec()).unwrap();
            counts.flood_heard([signature; 8], &path, &US);
            counts.floods_arrived_after_resend.get()
        };
        let missing = || alloc::vec![[7, 0], [8, 0]];
        counts.flood_sent_again([1; 8], missing());
        // Another flood, from another repeater, and one that wasn't missing.
        assert_eq!(heard(2, &[9, 7]), 0);
        assert_eq!(heard(1, &[9, 5, 7]), 0);
        assert_eq!(heard(1, &[9, 5]), 0);
        // From the one after it, and each flood counts once.
        assert_eq!(heard(1, &[4, 9, 7, 3]), 1);
        assert_eq!(heard(1, &[4, 9, 8]), 1);
        for signature in 0..100 {
            counts.flood_sent_again([signature; 8], missing());
        }
        assert_eq!(counts.floods_again.borrow().len(), MAX_FLOODS_AGAIN);
        assert_eq!(heard(99, &[9, 8]), 2);
    }
}
