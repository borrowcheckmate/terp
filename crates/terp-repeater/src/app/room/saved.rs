//! Members as records in flash, between the posts, so that a restart doesn't log
//! them out.
//!
//! One record has a member as it logged in. Another has how far each of them has
//! read, written once the room has nothing left to send. A member's record holds a
//! check value of everything that let it in: after a new password it no longer counts.
use super::{Member, Members};
use crate::app::{acl, config::AppConfig, identity::Identity, remote::ReplyRoute};
use alloc::vec::Vec;
use sha2::{Digest, Sha256};
use terp_protocol::{HashSize, PERM_ACL_ADMIN, Path};

/// Instead of the timestamp that a post starts with.
const NO_POST: [u8; 4] = [0xff; 4];
const MEMBER: u8 = b'M';
const PROGRESS: u8 = b'P';
/// Up to here a record says what it is about. A later one about the same replaces it.
const SUBJECT_LEN: usize = 4 + 1 + 32;
/// Never in a text, so that versions that only know posts skip the record.
const END: u8 = 0xff;
/// Bytes of the key that name a member in the progress record.
const SHORT_KEY_LEN: usize = 4;

/// What a record that isn't a post is about. `None` for a post.
pub fn subject(record: &[u8]) -> Option<&[u8]> {
    record
        .starts_with(&NO_POST)
        .then(|| &record[..record.len().min(SUBJECT_LEN)])
}

fn check(key: &[u8; 32], role: u8, room: &Identity, config: &AppConfig) -> [u8; 4] {
    let rule = match config.acl().role(key) {
        None => 0,
        Some(acl::Role::Admin) => 1,
        Some(acl::Role::ReadOnly) => 2,
        Some(acl::Role::Deny) => 3,
    };
    let settings = config.room();
    let password = if role == PERM_ACL_ADMIN {
        config.remote_cli_password()
    } else {
        &settings.password
    };
    let read_only = role != PERM_ACL_ADMIN && settings.read_only;
    let digest = Sha256::new()
        .chain_update(room.public_key())
        .chain_update([rule, u8::from(read_only)])
        .chain_update(password)
        .finalize();
    [digest[0], digest[1], digest[2], digest[3]]
}

/// The record of a member that logged in, or whose route changed.
pub fn encode(member: &Member, room: &Identity, config: &AppConfig) -> Option<Vec<u8>> {
    let mut record = NO_POST.to_vec();
    record.push(MEMBER);
    record.extend_from_slice(&member.key);
    record.push(member.role);
    record.extend_from_slice(&check(&member.key, member.role, room, config));
    record.extend_from_slice(&member.since.to_le_bytes());
    record.extend_from_slice(&member.last_timestamp.to_le_bytes());
    match &member.route {
        ReplyRoute::Flood(size) => record.extend_from_slice(&[0, size.size() as u8]),
        ReplyRoute::Direct(path) => {
            record.push(1);
            path.encode_wire(&mut record).ok()?;
        }
    }
    record.push(END);
    Some(record)
}

/// How far all members have read, and the last message of each.
pub fn encode_progress(members: &Members) -> Vec<u8> {
    let mut record = NO_POST.to_vec();
    record.push(PROGRESS);
    record.resize(SUBJECT_LEN, 0);
    for member in &members.0 {
        record.extend_from_slice(&member.key[..SHORT_KEY_LEN]);
        record.extend_from_slice(&member.since.to_le_bytes());
        record.extend_from_slice(&member.last_timestamp.to_le_bytes());
    }
    record.push(END);
    record
}

/// Takes the next `N` bytes.
fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (first, rest) = bytes.split_first_chunk::<N>()?;
    *bytes = rest;
    Some(*first)
}

fn load_member(
    record: &[u8],
    members: &mut Members,
    room: &Identity,
    config: &AppConfig,
) -> Option<()> {
    let mut rest = record.get(NO_POST.len() + 1..)?.strip_suffix(&[END])?;
    let key: [u8; 32] = take(&mut rest)?;
    let [role] = take(&mut rest)?;
    let denied = config.acl().role(&key) == Some(acl::Role::Deny);
    if denied || take(&mut rest)? != check(&key, role, room, config) {
        return None;
    }
    let since = u32::from_le_bytes(take(&mut rest)?);
    let last_timestamp = u32::from_le_bytes(take(&mut rest)?);
    let route = match take(&mut rest)? {
        [0] => ReplyRoute::Flood(HashSize::new(take::<1>(&mut rest)?[0].into()).ok()?),
        _ => {
            let [length] = take(&mut rest)?;
            ReplyRoute::Direct(Path::decode_wire(length, rest).ok()?.0)
        }
    };
    let secret = room.shared_secret_with_ed25519_public(&key)?;
    let member = members.admit(&key, &secret, route)?;
    member.role = role;
    member.since = since;
    member.last_timestamp = last_timestamp;
    Some(())
}

/// The members that may still be in, from the records in the order they were written.
pub fn load(records: &[Vec<u8>], room: &Identity, config: &AppConfig) -> Members {
    let mut members = Members::default();
    let of_kind = |kind| {
        records
            .iter()
            .filter(move |record| subject(record).is_some_and(|s| s.get(4) == Some(&kind)))
    };
    for record in of_kind(MEMBER) {
        // A damaged or outdated one only means logging in again.
        let _ = load_member(record, &mut members, room, config);
    }
    for record in of_kind(PROGRESS) {
        let entries = record.get(SUBJECT_LEN..record.len() - 1).unwrap_or(&[]);
        for entry in entries.as_chunks::<{ SHORT_KEY_LEN + 8 }>().0 {
            let word = |at: usize| {
                u32::from_le_bytes([entry[at], entry[at + 1], entry[at + 2], entry[at + 3]])
            };
            if let Some(member) = members
                .0
                .iter_mut()
                .find(|member| member.key.starts_with(&entry[..SHORT_KEY_LEN]))
            {
                // The member's own record can be the later one.
                member.since = member.since.max(word(SHORT_KEY_LEN));
                member.last_timestamp = member.last_timestamp.max(word(SHORT_KEY_LEN + 4));
            }
        }
    }
    members
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{format, string::String};
    use terp_protocol::PERM_ACL_READ_WRITE;

    fn setup() -> (AppConfig, Identity, Members) {
        let config = AppConfig::generated_defaults([1; 32]);
        let room = config.identity().room();
        let mut members = Members::default();
        let routes = [
            ReplyRoute::Flood(HashSize::Two),
            ReplyRoute::Direct(Path::empty()),
            ReplyRoute::Direct(Path::new(HashSize::Two, alloc::vec![1, 2, 3, 4]).unwrap()),
        ];
        for (seed, route) in (2..).zip(routes) {
            let key = *AppConfig::generated_defaults([seed; 32])
                .identity()
                .public_key();
            let secret = room.shared_secret_with_ed25519_public(&key).unwrap();
            let member = members.admit(&key, &secret, route).unwrap();
            member.role = PERM_ACL_READ_WRITE;
            member.since = 100;
            member.last_timestamp = 200;
        }
        members.0[0].role = PERM_ACL_ADMIN;
        (config, room, members)
    }

    fn records(members: &Members, room: &Identity, config: &AppConfig) -> Vec<Vec<u8>> {
        let each = members.0.iter();
        each.map(|member| encode(member, room, config).unwrap())
            .collect()
    }

    fn keys(members: &Members) -> Vec<[u8; 32]> {
        members.0.iter().map(|member| member.key).collect()
    }

    #[test]
    fn members_come_back_as_they_were() {
        let (config, room, mut members) = setup();
        let mut records = records(&members, &room, &config);
        members.0[1].since = 150;
        members.0[1].last_timestamp = 250;
        records.push(encode_progress(&members));
        let loaded = load(&records, &room, &config);
        assert_eq!(loaded.0.len(), 3);
        for (found, member) in loaded.0.iter().zip(&members.0) {
            assert_eq!(found.key, member.key);
            assert_eq!(found.secret, member.secret);
            assert_eq!(found.role, member.role);
            assert_eq!(found.route, member.route);
            assert_eq!(found.since, member.since);
            assert_eq!(found.last_timestamp, member.last_timestamp);
        }
        for record in &records {
            assert!(subject(record).is_some());
            // For versions that take every record for a post.
            assert!(core::str::from_utf8(&record[36..]).is_err());
        }
    }

    #[test]
    fn what_let_someone_in_has_to_be_the_same() {
        let (config, room, members) = setup();
        let records = records(&members, &room, &config);
        let all = keys(&members);
        let changed = |change: fn(&mut AppConfig)| {
            let mut config = AppConfig::generated_defaults([1; 32]);
            change(&mut config);
            keys(&load(&records, &room, &config))
        };
        assert_eq!(changed(|_| {}), all);
        assert_eq!(changed(|c| c.room_mut().password = "new".into()), all[..1]);
        assert_eq!(changed(|c| c.room_mut().read_only = true), all[..1]);
        assert_eq!(
            changed(|c| c.set_remote_cli_password("new").unwrap()),
            all[1..]
        );
        for role in ["deny", "admin"] {
            let mut config = AppConfig::generated_defaults([1; 32]);
            let key: String = all[2].iter().map(|byte| format!("{byte:02x}")).collect();
            config.set_acl(&key, role).unwrap();
            assert_eq!(keys(&load(&records, &room, &config)), all[..2], "{role}");
        }
        let other = AppConfig::generated_defaults([9; 32]).identity().room();
        assert!(load(&records, &other, &config).0.is_empty());
    }

    #[test]
    fn damaged_records_are_left_out() {
        let (config, room, members) = setup();
        let mut whole = records(&members, &room, &config);
        whole.push(encode_progress(&members));
        for record in whole {
            for len in 0..record.len() {
                load(&[record[..len].to_vec()], &room, &config);
                let mut ended = record[..len].to_vec();
                ended.push(END);
                load(&[ended], &room, &config);
            }
        }
    }
}
