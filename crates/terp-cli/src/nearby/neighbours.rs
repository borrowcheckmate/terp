//! The neighbours of a repeater, newest heard first, with the request both
//! firmwares answer: `REQ_TYPE_GET_NEIGHBOURS` of the official
//! `examples/simple_repeater/MyMesh.cpp`. The text command is for firmware
//! without it.

use super::status::duration;
use super::{ASKS, Session};
use crate::companion::{Contact, Transport};

const GET_NEIGHBOURS: u8 = 6;
/// Bytes of each neighbour's key that are asked.
const PREFIX: usize = 4;
/// Key, seconds since it was heard, and the SNR times four.
const ENTRY: usize = PREFIX + 4 + 1;
/// The entries that fit in the 130 bytes an answer has for them.
const PER_ANSWER: u8 = 14;
/// The first request and at most four more: 70 neighbours, and Terp keeps 64.
const REQUESTS: usize = 5;
/// Terp cuts a text answer at 160 bytes, three of them the number of the
/// question. One this long may end halfway a line.
const CUT: usize = 155;

struct Heard {
    key: [u8; PREFIX],
    ago: u32,
    quarters: i8,
}

/// The list as lines, or `None` when the repeater doesn't answer the request.
pub(super) fn list<T: Transport>(
    session: &mut Session<T>,
    contacts: &[Contact],
) -> Result<Option<Vec<String>>, String> {
    session.count()?;
    let mut heard: Vec<Heard> = Vec::new();
    let (mut offset, mut total, mut answered) = (0, 0, false);
    for _ in 0..REQUESTS {
        let Some((all, page)) = ask(session, offset)? else {
            break;
        };
        (total, answered) = (all, true);
        offset += page.len() as u16;
        let more = !page.is_empty() && offset < total;
        // One heard between two requests moves the others up.
        for new in page {
            if !heard.iter().any(|h| h.key == new.key) {
                heard.push(new);
            }
        }
        if !more {
            break;
        }
    }
    // Commands after a request have to be newer than it.
    session.follow_the_companion()?;
    if !answered {
        return Ok(None);
    }
    let mut lines: Vec<String> = heard
        .iter()
        .map(|h| {
            let key: String = h.key.iter().map(|b| format!("{b:02x}")).collect();
            line(&named(&key, contacts), h.ago, h.quarters.into())
        })
        .collect();
    let missing = usize::from(total).saturating_sub(heard.len());
    if missing > 0 {
        lines.push(format!("({missing} more not shown)"));
    } else if heard.is_empty() {
        lines.push("none heard".into());
    }
    Ok(Some(lines))
}

/// The neighbours from `offset` on, and how many there are in all.
fn ask<T: Transport>(
    session: &mut Session<T>,
    offset: u16,
) -> Result<Option<(u16, Vec<Heard>)>, String> {
    let [low, high] = offset.to_le_bytes();
    // Version 0, newest first. The last four bytes are to tell requests apart,
    // which the companion's timestamp does already.
    #[rustfmt::skip]
    let request = [GET_NEIGHBOURS, 0, PER_ANSWER, low, high, 0, PREFIX as u8, 0, 0, 0, 0];
    for _ in 0..ASKS {
        session.go_on()?;
        let contact = &session.login.contact;
        let answer = session
            .companion
            .request(contact, &request, "the neighbours request")?;
        if let Some(page) = answer.as_deref().and_then(parse) {
            return Ok(Some(page));
        }
    }
    Ok(None)
}

/// The total, the number of entries and the entries. `None` when bytes are
/// missing; what follows the entries is padding.
fn parse(answer: &[u8]) -> Option<(u16, Vec<Heard>)> {
    let short = |at| Some(u16::from_le_bytes(answer.get(at..at + 2)?.try_into().ok()?));
    let (total, count) = (short(0)?, usize::from(short(2)?));
    let entries = answer.get(4..4 + count * ENTRY)?;
    let heard = entries.as_chunks::<ENTRY>().0.iter().map(|e| Heard {
        key: [e[0], e[1], e[2], e[3]],
        ago: u32::from_le_bytes([e[4], e[5], e[6], e[7]]),
        quarters: e[8] as i8,
    });
    Some((total, heard.collect()))
}

/// The name of the contact whose key starts so, and otherwise the key.
fn named(key: &str, contacts: &[Contact]) -> String {
    let known = contacts.iter().find(|c| c.hex().starts_with(key));
    known.map_or_else(|| key.to_owned(), |c| c.name.clone())
}

fn line(who: &str, ago: u32, quarters: i16) -> String {
    let snr = f32::from(quarters) / 4.0;
    format!("{who}: {} ago, SNR {snr} dB", duration(ago))
}

/// The answer to Terp's `neighbours` as lines: a count, then each with its
/// signal. A cut one loses its broken last line.
pub(super) fn from_terp(answer: &str, contacts: &[Contact]) -> Vec<String> {
    let mut lines: Vec<&str> = answer.lines().collect();
    if answer.len() >= CUT {
        lines.pop();
    }
    let mut lines: Vec<String> = lines
        .iter()
        .map(|line| match line.strip_prefix("Neighbour: hash=") {
            Some(rest) => {
                let (key, rest) = rest.split_once(' ').unwrap_or((rest, ""));
                format!("{}: {rest}", named(key, contacts))
            }
            None => line.trim_start_matches("Neighbours: ").to_owned(),
        })
        .collect();
    if answer.len() >= CUT {
        lines.push("(the rest doesn't fit in one answer)".into());
    }
    lines
}

/// The answer to the official `neighbors` as lines: there
/// `key:seconds ago:SNR times four`.
pub(super) fn from_official(answer: &str, contacts: &[Contact]) -> Vec<String> {
    let text = |answer: &str| {
        let mut parts = answer.split(':');
        let key = parts.next()?.to_lowercase();
        let ago = parts.next()?.parse().ok()?;
        let quarters = parts.next()?.parse().ok()?;
        Some(line(&named(&key, contacts), ago, quarters))
    };
    answer
        .lines()
        .map(|l| text(l).unwrap_or_else(|| l.to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_short_answer_is_not_read() {
        // One of three, and padding after it.
        let mut answer = vec![3, 0, 1, 0, 1, 2, 3, 4, 60, 0, 0, 0, 0xf4];
        answer.resize(28, 0);
        let (total, heard) = super::parse(&answer).unwrap();
        assert_eq!((total, heard.len()), (3, 1));
        assert_eq!((heard[0].ago, heard[0].quarters), (60, -12));
        for length in 0..13 {
            assert!(super::parse(&answer[..length]).is_none(), "{length}");
        }
        // More entries said than are there.
        assert!(super::parse(&[3, 0, 0xff, 0xff, 1, 2, 3]).is_none());
    }
}
