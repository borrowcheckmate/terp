//! The room's posts, in flash pages of their own. Each post is added after the
//! last, and only a full page makes the oldest one be erased, so that posting
//! hardly wears the flash. Records about its members go in between, and the last
//! one about each subject moves along when its page is erased.
//!
//! A page starts with [`MAGIC`] and its sequence number. A record is its
//! checksum, its length and the bytes, padded to whole words.
use crate::{
    app::{
        official::littlefs1::crc,
        room::{MAX_POSTS, subject},
    },
    platform::storage::Error,
};
use alloc::{vec, vec::Vec};
use embedded_storage::nor_flash::NorFlash;

pub(super) const PAGE_LEN: u32 = 4096;
/// As many pages as there are free on most boards. One less also works.
pub(super) const MAX_PAGES: u32 = 3;
const MAGIC: [u8; 4] = *b"TRPM";
const HEADER_LEN: u32 = 8;
/// How far 32 members have read takes 422 bytes.
const MAX_RECORD_LEN: usize = 512;
/// So much of a new page is for records from the erased one. The oldest are lost.
const MAX_MOVED_LEN: usize = PAGE_LEN as usize / 2;

#[derive(Clone, Copy)]
pub(super) struct Log {
    pub start: u32,
    pub pages: u32,
}

struct Page {
    at: u32,
    sequence: u32,
    /// Where the next record goes, unless the page is full or damaged.
    end: Option<u32>,
}

fn record_header(data: &[u8]) -> [u8; 8] {
    let len = (data.len() as u32).to_le_bytes();
    let mut header = [0; 8];
    header[..4].copy_from_slice(&crc(&[&len, data].concat()).to_le_bytes());
    header[4..].copy_from_slice(&len);
    header
}

/// A record as it is written: with its header, and padded.
fn in_flash(data: &[u8]) -> Vec<u8> {
    let mut record = record_header(data).to_vec();
    record.extend_from_slice(data);
    record.resize(record.len().next_multiple_of(4), 0xff);
    record
}

/// The page at `at`, if it is one of the log. `found` gets each record in it.
fn read_page(
    flash: &mut impl NorFlash,
    at: u32,
    mut found: impl FnMut(&[u8]),
) -> Result<Option<Page>, Error> {
    let mut bytes = vec![0; PAGE_LEN as usize];
    flash.read(at, &mut bytes).map_err(|_| Error::Io)?;
    if bytes[..4] != MAGIC {
        return Ok(None);
    }
    let word = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let mut page = Page {
        at,
        sequence: word(4).unwrap_or(0),
        end: None,
    };
    let mut next = HEADER_LEN as usize;
    while let Some(len) = word(next + 4) {
        let len = len as usize;
        let data = (len <= MAX_RECORD_LEN)
            .then(|| bytes.get(next + 8..next + 8 + len))
            .flatten();
        match data {
            Some(data) if record_header(data) == bytes[next..next + 8] => {
                found(data);
                next += 8 + len.next_multiple_of(4);
            }
            // A power cut can leave half a record. Nothing goes after that.
            _ => {
                if bytes[next..].iter().all(|byte| *byte == 0xff) {
                    page.end = Some(at + next as u32);
                }
                break;
            }
        }
    }
    Ok(Some(page))
}

/// Adds a record to what was read before it.
fn add(records: &mut Vec<Vec<u8>>, record: &[u8]) {
    let replaced = match subject(record) {
        Some(about) => records.iter().position(|r| subject(r) == Some(about)),
        None => {
            let mut posts = (0..records.len()).filter(|&i| subject(&records[i]).is_none());
            let first = posts.next();
            first.filter(|_| posts.count() + 1 >= MAX_POSTS)
        }
    };
    if let Some(index) = replaced {
        records.remove(index);
    }
    records.push(record.to_vec());
}

impl Log {
    fn pages(self, flash: &mut impl NorFlash) -> Result<Vec<Page>, Error> {
        let mut pages = Vec::new();
        for index in 0..self.pages {
            pages.extend(read_page(flash, self.start + index * PAGE_LEN, |_| {})?);
        }
        pages.sort_unstable_by_key(|page| page.sequence);
        Ok(pages)
    }

    /// The last `MAX_POSTS` posts and the last record about each other subject,
    /// oldest first.
    pub fn read(self, flash: &mut impl NorFlash) -> Result<Vec<Vec<u8>>, Error> {
        let mut records = Vec::new();
        for page in self.pages(flash)? {
            read_page(flash, page.at, |record| {
                add(&mut records, record);
            })?;
        }
        Ok(records)
    }

    pub fn append(self, flash: &mut impl NorFlash, data: &[u8]) -> Result<(), Error> {
        // With one page, starting it again would lose every post at once.
        if self.pages < 2 {
            return Err(Error::NotAvailable);
        }
        if data.len() > MAX_RECORD_LEN {
            return Err(Error::BufferTooSmall);
        }
        let record = in_flash(data);
        let newest = self.pages(flash)?.pop();
        let end = newest.as_ref().and_then(|page| {
            page.end
                .filter(|end| end + record.len() as u32 <= page.at + PAGE_LEN)
        });
        let at = match end {
            Some(end) => end,
            None => self.next_page(flash, newest.as_ref())?,
        };
        flash.write(at, &record).map_err(|_| Error::Io)?;
        let mut written = vec![0; record.len()];
        flash.read(at, &mut written).map_err(|_| Error::Io)?;
        (written == record).then_some(()).ok_or(Error::Corrupt)
    }

    /// Erases the page after `newest`, which is the oldest, and starts it. Returns
    /// where the next record goes.
    fn next_page(self, flash: &mut impl NorFlash, newest: Option<&Page>) -> Result<u32, Error> {
        let (index, sequence) = newest.map_or((0, 1), |page| {
            let index = (page.at - self.start) / PAGE_LEN;
            ((index + 1) % self.pages, page.sequence.saturating_add(1))
        });
        let at = self.start + index * PAGE_LEN;
        let moved = self.only_in(flash, at)?;
        flash.erase(at, at + PAGE_LEN).map_err(|_| Error::Io)?;
        // The magic goes last, so that it never comes with half a number.
        flash
            .write(at + 4, &sequence.to_le_bytes())
            .and_then(|()| flash.write(at, &MAGIC))
            .and_then(|()| flash.write(at + HEADER_LEN, &moved))
            .map_err(|_| Error::Io)?;
        Ok(at + HEADER_LEN + moved.len() as u32)
    }

    /// The records in the page at `at` that aren't posts and that no other page has
    /// a later one of, as they are in flash.
    fn only_in(self, flash: &mut impl NorFlash, at: u32) -> Result<Vec<u8>, Error> {
        let mut records = Vec::new();
        read_page(flash, at, |record| {
            if subject(record).is_some() {
                add(&mut records, record);
            }
        })?;
        for index in 0..self.pages {
            let other = self.start + index * PAGE_LEN;
            if other != at && !records.is_empty() {
                read_page(flash, other, |record| {
                    if let Some(about) = subject(record) {
                        records.retain(|r| subject(r) != Some(about));
                    }
                })?;
            }
        }
        let mut moved = Vec::new();
        for record in records.iter().rev().map(|record| in_flash(record)) {
            if moved.len() + record.len() > MAX_MOVED_LEN {
                break;
            }
            moved.splice(0..0, record);
        }
        Ok(moved)
    }

    pub fn erase(self, flash: &mut impl NorFlash) -> Result<(), Error> {
        for index in 0..self.pages {
            let at = self.start + index * PAGE_LEN;
            // Anything else there isn't ours, or is erased already.
            if read_page(flash, at, |_| {})?.is_some() {
                flash.erase(at, at + PAGE_LEN).map_err(|_| Error::Io)?;
            }
        }
        Ok(())
    }
}
