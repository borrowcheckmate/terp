//! Which neighbours need this repeater for floods, going by the paths of what
//! they repeat.

use super::ShortHash;
use alloc::vec::Vec;
use terp_protocol::{HashSize, Path};

pub(super) const MAX_NEIGHBOURS: usize = 32;
/// A neighbour depends on us if at least this share of its floods, in thousandths,
/// came to it through us.
const DEPENDS_PER_MILLE: i32 = 300;
/// A neighbour not heard for this long no longer counts.
const NEIGHBOUR_MAX_AGE_MS: u64 = 3_600_000;
/// Sending a flood again for a neighbour stops while it repeats less than this of
/// what we send, as it may not repeat some region or hear us at all.
const ANSWERS_PER_MILLE: i32 = 300;

pub(super) fn short(hash: &[u8]) -> ShortHash {
    [hash[0], hash.get(1).copied().unwrap_or(0)]
}

#[derive(Debug)]
struct Neighbour {
    hash: ShortHash,
    /// It goes by another hash in paths of another size.
    size: HashSize,
    /// Of its floods, how many came to it through us, in thousandths.
    through_us: i32,
    /// Of the times we waited for it to repeat a flood, how often it did.
    answers: i32,
    heard_ms: u64,
}

/// The repeaters heard, and how much they depend on this one for floods.
#[derive(Debug, Default)]
pub(super) struct Neighbours(Vec<Neighbour>);

impl Neighbours {
    /// Notes who repeated a flood, and from whom that repeater had it.
    pub fn heard(&mut self, path: &Path, node_hash: &[u8], now_ms: u64) {
        let mut last_first = path.hashes().collect::<Vec<_>>().into_iter().rev();
        let Some(hash) = last_first.next().map(short) else {
            return;
        };
        let size = path.hash_size();
        let from_us = last_first
            .next()
            .is_some_and(|before| node_hash.starts_with(before));
        let through_us = if from_us { 1000 } else { 0 };
        if let Some(known) = self
            .0
            .iter_mut()
            .find(|known| known.hash == hash && known.size == size)
        {
            known.through_us += (through_us - known.through_us) / 16;
            if from_us {
                known.answers += (1000 - known.answers) / 8;
            }
            known.heard_ms = now_ms;
            return;
        }
        if self.0.len() >= MAX_NEIGHBOURS
            && let Some(oldest) = (0..self.0.len()).min_by_key(|&index| self.0[index].heard_ms)
        {
            self.0.swap_remove(oldest);
        }
        self.0.push(Neighbour {
            hash,
            size,
            through_us,
            answers: 2 * ANSWERS_PER_MILLE,
            heard_ms: now_ms,
        });
    }

    /// The neighbours that depend on us for floods with hashes of `size`, except `have`.
    fn without(
        &self,
        have: &[ShortHash],
        size: HashSize,
        now_ms: u64,
    ) -> impl Iterator<Item = &Neighbour> {
        self.0.iter().filter(move |neighbour| {
            neighbour.size == size
                && neighbour.through_us >= DEPENDS_PER_MILLE
                && now_ms.saturating_sub(neighbour.heard_ms) <= NEIGHBOUR_MAX_AGE_MS
                && !have.contains(&neighbour.hash)
        })
    }

    /// Whether every neighbour that depends on us is in `have`.
    pub fn covered(&self, have: &[ShortHash], size: HashSize, now_ms: u64) -> bool {
        self.without(have, size, now_ms).next().is_none()
    }

    /// Whom to send a flood again for if they aren't heard repeating it.
    pub fn waiting_for(&self, have: &[ShortHash], size: HashSize, now_ms: u64) -> Vec<ShortHash> {
        self.without(have, size, now_ms)
            .filter(|neighbour| neighbour.answers >= ANSWERS_PER_MILLE)
            .map(|neighbour| neighbour.hash)
            .collect()
    }

    /// Notes that these weren't heard repeating a flood.
    pub fn silent(&mut self, hashes: &[ShortHash], size: HashSize) {
        for neighbour in &mut self.0 {
            if neighbour.size == size && hashes.contains(&neighbour.hash) {
                neighbour.answers -= neighbour.answers / 8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const US: [u8; 4] = [9, 9, 9, 9];
    const ONE: HashSize = HashSize::One;

    fn path(hops: &[u8]) -> Path {
        Path::new(ONE, hops.to_vec()).unwrap()
    }

    #[test]
    fn knows_which_neighbours_depend_on_it() {
        let mut neighbours = Neighbours::default();
        assert!(neighbours.covered(&[], ONE, 0));
        neighbours.heard(&path(&[4, 9, 7]), &US, 0);
        neighbours.heard(&path(&[4, 8]), &US, 0);
        neighbours.heard(&path(&[]), &US, 0);
        assert!(!neighbours.covered(&[[8, 0]], ONE, 0));
        assert!(neighbours.covered(&[[7, 0]], ONE, 0));
        // Paths with longer hashes can't show the one it knows.
        assert!(neighbours.covered(&[], HashSize::Two, 0));
        // It has them from others now.
        for _ in 0..100 {
            neighbours.heard(&path(&[4, 6, 7]), &US, 0);
        }
        assert!(neighbours.covered(&[], ONE, 0));
        // Gone, so nothing to wait for.
        neighbours.heard(&path(&[9, 5]), &US, 1_000);
        assert!(!neighbours.covered(&[], ONE, NEIGHBOUR_MAX_AGE_MS + 1_000));
        assert!(neighbours.covered(&[], ONE, NEIGHBOUR_MAX_AGE_MS + 1_001));
        for hash in 0..=255 {
            neighbours.heard(&path(&[hash]), &US, 2_000);
        }
        assert_eq!(neighbours.0.len(), MAX_NEIGHBOURS);
    }

    #[test]
    fn stops_waiting_for_a_neighbour_that_never_answers() {
        let mut neighbours = Neighbours::default();
        neighbours.heard(&path(&[9, 7]), &US, 0);
        let times = (0..100)
            .take_while(|_| {
                let missing = neighbours.waiting_for(&[], ONE, 0);
                neighbours.silent(&missing, ONE);
                !missing.is_empty()
            })
            .count();
        assert!((3..=8).contains(&times), "{times}");
        // It still depends on us, so its floods aren't skipped.
        assert!(!neighbours.covered(&[], ONE, 0));
        neighbours.heard(&path(&[9, 7]), &US, 0);
        assert_eq!(neighbours.waiting_for(&[], ONE, 0), [[7, 0]]);
        assert!(neighbours.waiting_for(&[[7, 0]], ONE, 0).is_empty());
    }
}
