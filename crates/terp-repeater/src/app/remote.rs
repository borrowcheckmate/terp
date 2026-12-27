use super::{acl::Role, subscription::Subscription};
use terp_protocol::{HashSize, PUB_KEY_SIZE, Path};

/// Unknown return routes must be flooded, not mistaken for a known zero-hop path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplyRoute {
    Direct(Path),
    Flood(HashSize),
}

/// For each privilege, so that guests can't push out the others.
pub(crate) const MAX_REMOTE_LOGINS: usize = 4;
const PRIVILEGES: usize = 3;
pub(crate) const MAX_REMOTE_SESSIONS: usize = MAX_REMOTE_LOGINS * PRIVILEGES;
const REMOTE_LOGIN_TTL_MS: u64 = 30 * 60 * 1000;

type RemoteLoginEntries = [Option<RemoteLogin>; MAX_REMOTE_LOGINS];

#[derive(Clone)]
struct RemoteLogin {
    public_key: [u8; PUB_KEY_SIZE],
    shared_secret: [u8; 32],
    last_seen_ms: u64,
    last_timestamp: u32,
    reply_route: ReplyRoute,
    subscription: Option<Subscription>,
}

#[derive(Clone)]
pub struct RemoteSession {
    pub public_key: [u8; PUB_KEY_SIZE],
    pub shared_secret: [u8; 32],
    pub privilege: RemotePrivilege,
    pub reply_route: ReplyRoute,
}

/// From the fewest rights to the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RemotePrivilege {
    Guest,
    ReadOnly,
    Admin,
}

impl RemotePrivilege {
    pub const ALL: [Self; PRIVILEGES] = [Self::Guest, Self::ReadOnly, Self::Admin];
}

pub struct RemoteLoginTable {
    /// Indexed by privilege.
    entries: [RemoteLoginEntries; PRIVILEGES],
}

impl RemoteLoginTable {
    pub const fn new() -> Self {
        Self {
            entries: [const { [const { None }; MAX_REMOTE_LOGINS] }; PRIVILEGES],
        }
    }

    pub fn remove(&mut self, public_key: &[u8; PUB_KEY_SIZE]) {
        for entries in &mut self.entries {
            remove_login(entries, public_key);
        }
    }

    pub fn clear(&mut self, privilege: RemotePrivilege) {
        *self.entries_mut(privilege) = [const { None }; MAX_REMOTE_LOGINS];
    }

    pub fn clear_except(&mut self, preserved_public_key: Option<&[u8; PUB_KEY_SIZE]>) {
        for entry in self.entries.iter_mut().flatten() {
            if entry
                .as_ref()
                .is_some_and(|login| preserved_public_key != Some(&login.public_key))
            {
                *entry = None;
            }
        }
    }

    pub fn authenticate(
        &mut self,
        public_key: &[u8; PUB_KEY_SIZE],
        shared_secret: &[u8; 32],
        privilege: RemotePrivilege,
        last_timestamp: u32,
        now_ms: u64,
        reply_route: &ReplyRoute,
    ) -> bool {
        self.prune(now_ms);

        // Validate before removing the old session, including when changing
        // privilege, so replayed logins cannot reset its replay protection.
        let previous = self.login_mut(public_key);
        if last_timestamp <= previous.as_ref().map_or(0, |login| login.last_timestamp) {
            return false;
        }
        // Logging in again keeps a subscription, except as a guest.
        let subscription = previous
            .and_then(|login| login.subscription.take())
            .filter(|_| privilege > RemotePrivilege::Guest);

        // A public key represents one logical session. Remove any prior entry
        // from every privilege table so reauthentication upgrades or
        // downgrades the session instead of leaving contradictory copies.
        self.remove(public_key);

        let entries = self.entries_mut(privilege);
        let index = first_empty_index(entries).unwrap_or_else(|| oldest_index(entries));
        entries[index] = Some(RemoteLogin {
            public_key: *public_key,
            shared_secret: *shared_secret,
            last_seen_ms: now_ms,
            last_timestamp,
            reply_route: reply_route.clone(),
            subscription,
        });
        true
    }

    pub fn reply_route_for(
        &mut self,
        public_key: &[u8; PUB_KEY_SIZE],
        now_ms: u64,
    ) -> Option<ReplyRoute> {
        self.prune(now_ms);
        self.login_mut(public_key)
            .map(|login| login.reply_route.clone())
    }

    pub fn learn_reply_path(
        &mut self,
        public_key: &[u8; PUB_KEY_SIZE],
        path: &Path,
        now_ms: u64,
    ) -> bool {
        self.prune(now_ms);
        let Some(login) = self.login_mut(public_key) else {
            return false;
        };
        // An authenticated PATH counts as activity, but has no command timestamp.
        login.reply_route = ReplyRoute::Direct(path.clone());
        login.last_seen_ms = now_ms;
        true
    }

    fn login_mut(&mut self, public_key: &[u8; PUB_KEY_SIZE]) -> Option<&mut RemoteLogin> {
        self.entries
            .iter_mut()
            .flatten()
            .flatten()
            .find(|login| &login.public_key == public_key)
    }

    /// Sets, replaces or ends the subscription of a login.
    pub fn subscribe(
        &mut self,
        public_key: &[u8; PUB_KEY_SIZE],
        mut subscription: Option<Subscription>,
        now_ms: u64,
    ) {
        self.prune(now_ms);
        let Some(login) = self.login_mut(public_key) else {
            return;
        };
        if let (Some(new), Some(old)) = (&mut subscription, &login.subscription) {
            new.renews(old);
        }
        login.subscription = subscription;
    }

    /// The key, secret, route and subscription of everyone with one.
    pub fn subscribers(
        &mut self,
        now_ms: u64,
    ) -> impl Iterator<
        Item = (
            &[u8; PUB_KEY_SIZE],
            &[u8; 32],
            &ReplyRoute,
            &mut Subscription,
        ),
    > {
        self.prune(now_ms);
        self.entries
            .iter_mut()
            .flatten()
            .flatten()
            .filter_map(|login| {
                Some((
                    &login.public_key,
                    &login.shared_secret,
                    &login.reply_route,
                    login.subscription.as_mut()?,
                ))
            })
    }

    pub fn privilege_for(
        &mut self,
        public_key: &[u8; PUB_KEY_SIZE],
        now_ms: u64,
    ) -> Option<RemotePrivilege> {
        self.prune(now_ms);

        // Only accepting a fresh timestamp should refresh session activity.
        RemotePrivilege::ALL
            .into_iter()
            .find(|privilege| find_login_mut(self.entries_mut(*privilege), public_key).is_some())
    }

    pub fn sessions_matching_source_hash(
        &mut self,
        source_hash: u8,
        now_ms: u64,
    ) -> [Option<RemoteSession>; MAX_REMOTE_SESSIONS] {
        self.prune(now_ms);

        let mut out = core::array::from_fn(|_| None);
        let mut index = 0;
        for privilege in RemotePrivilege::ALL.into_iter().rev() {
            append_matching_sessions(
                &mut out,
                &mut index,
                self.entries_mut(privilege),
                source_hash,
                privilege,
            );
        }

        out
    }

    pub fn accept_newer_timestamp(
        &mut self,
        public_key: &[u8; PUB_KEY_SIZE],
        privilege: RemotePrivilege,
        timestamp: u32,
        now_ms: u64,
    ) -> bool {
        self.prune(now_ms);

        if let Some(login) = find_login_mut(self.entries_mut(privilege), public_key) {
            if timestamp <= login.last_timestamp {
                return false;
            }

            login.last_timestamp = timestamp;
            login.last_seen_ms = now_ms;
            return true;
        }

        false
    }

    fn prune(&mut self, now_ms: u64) {
        for entries in &mut self.entries {
            prune_entries(entries, now_ms);
        }
    }

    fn entries_mut(&mut self, privilege: RemotePrivilege) -> &mut RemoteLoginEntries {
        &mut self.entries[privilege as usize]
    }
}

fn prune_entries(entries: &mut RemoteLoginEntries, now_ms: u64) {
    for entry in entries {
        let Some(login) = entry else {
            continue;
        };
        login
            .subscription
            .take_if(|subscription| !subscription.is_active(now_ms));
        // A subscriber may be silent until its subscription ends.
        if login.subscription.is_none()
            && now_ms.saturating_sub(login.last_seen_ms) > REMOTE_LOGIN_TTL_MS
        {
            *entry = None;
        }
    }
}

fn find_login_mut<'a>(
    entries: &'a mut RemoteLoginEntries,
    public_key: &[u8; PUB_KEY_SIZE],
) -> Option<&'a mut RemoteLogin> {
    entries
        .iter_mut()
        .flatten()
        .find(|login| &login.public_key == public_key)
}

fn remove_login(entries: &mut RemoteLoginEntries, public_key: &[u8; PUB_KEY_SIZE]) {
    if let Some(entry) = entries.iter_mut().find(|entry| {
        entry
            .as_ref()
            .is_some_and(|login| &login.public_key == public_key)
    }) {
        *entry = None;
    }
}

fn append_matching_sessions(
    out: &mut [Option<RemoteSession>; MAX_REMOTE_SESSIONS],
    out_index: &mut usize,
    entries: &RemoteLoginEntries,
    source_hash: u8,
    privilege: RemotePrivilege,
) {
    for login in entries
        .iter()
        .flatten()
        .filter(|login| login.public_key[0] == source_hash)
    {
        out[*out_index] = Some(RemoteSession {
            public_key: login.public_key,
            shared_secret: login.shared_secret,
            privilege,
            reply_route: login.reply_route.clone(),
        });
        *out_index += 1;
    }
}

fn first_empty_index(entries: &RemoteLoginEntries) -> Option<usize> {
    entries.iter().position(Option::is_none)
}

fn oldest_index(entries: &RemoteLoginEntries) -> usize {
    let mut oldest_index = 0;
    let mut oldest_seen = u64::MAX;

    for (index, entry) in entries.iter().enumerate() {
        let Some(login) = entry else {
            return index;
        };

        if login.last_seen_ms < oldest_seen {
            oldest_index = index;
            oldest_seen = login.last_seen_ms;
        }
    }

    oldest_index
}

/// What a login gives. An access rule raises what the password gives, and a rule
/// for a role needs no password. Without a read-only password nobody gets that
/// role with one. Without a guest password everyone is a guest.
pub fn login_privilege(
    body: &str,
    password: &str,
    read_only_password: &str,
    guest_password: &str,
    acl_role: Option<Role>,
) -> Option<RemotePrivilege> {
    let from_rule = match acl_role {
        Some(Role::Deny) => return None,
        Some(Role::Admin) if body.starts_with("login ") => return Some(RemotePrivilege::Admin),
        Some(Role::Admin) => RemotePrivilege::Admin,
        Some(Role::ReadOnly) => RemotePrivilege::ReadOnly,
        None => RemotePrivilege::Guest,
    };
    let candidate = match body.strip_prefix("login ") {
        Some(candidate) => candidate.trim(),
        None if body == "login" => "",
        None => body,
    };
    let is = |password: &str| body == password || candidate == password;
    let from_password = if candidate.is_empty() && (guest_password.is_empty() || acl_role.is_some())
    {
        RemotePrivilege::Guest
    } else if is(password) {
        RemotePrivilege::Admin
    } else if !read_only_password.is_empty() && is(read_only_password) {
        RemotePrivilege::ReadOnly
    } else if !guest_password.is_empty() && is(guest_password) {
        RemotePrivilege::Guest
    } else {
        return None;
    };
    Some(from_password.max(from_rule))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_expire_after_thirty_minutes_of_inactivity() {
        let mut table = RemoteLoginTable::new();
        let key = [7; PUB_KEY_SIZE];
        let minute = 60_000;
        assert!(table.authenticate(
            &key,
            &[9; 32],
            RemotePrivilege::Admin,
            10,
            0,
            &ReplyRoute::Flood(HashSize::One)
        ));
        assert_eq!(
            table.privilege_for(&key, 11 * minute),
            Some(RemotePrivilege::Admin)
        );
        assert!(table.accept_newer_timestamp(&key, RemotePrivilege::Admin, 11, 29 * minute));
        assert_eq!(
            table.privilege_for(&key, 31 * minute),
            Some(RemotePrivilege::Admin)
        );
        assert_eq!(
            table.privilege_for(&key, 59 * minute),
            Some(RemotePrivilege::Admin)
        );
        assert_eq!(table.privilege_for(&key, 59 * minute + 1), None);
    }

    #[test]
    fn learned_path_refreshes_activity_without_resetting_replay_protection() {
        let mut table = RemoteLoginTable::new();
        let key = [7; PUB_KEY_SIZE];
        let hash_size = HashSize::Three;
        let unknown = ReplyRoute::Flood(hash_size);
        assert!(!table.learn_reply_path(&key, &Path::empty(), 100));
        assert!(table.authenticate(&key, &[9; 32], RemotePrivilege::Admin, 10, 100, &unknown));
        assert_eq!(table.reply_route_for(&key, 200), Some(unknown));
        let path = Path::new(hash_size, alloc::vec![]).unwrap();
        assert!(table.learn_reply_path(&key, &path, 200));
        assert_eq!(
            table.reply_route_for(&key, 200),
            Some(ReplyRoute::Direct(path.clone()))
        );
        assert!(!table.accept_newer_timestamp(&key, RemotePrivilege::Admin, 10, 200));
        // The original login would have expired, but PATH reception extended it.
        assert_eq!(
            table.reply_route_for(&key, 101 + REMOTE_LOGIN_TTL_MS),
            Some(ReplyRoute::Direct(path.clone()))
        );
        // An expired session cannot be revived by another PATH packet.
        assert!(!table.learn_reply_path(&key, &path, 201 + REMOTE_LOGIN_TTL_MS));
        assert_eq!(table.reply_route_for(&key, 201 + REMOTE_LOGIN_TTL_MS), None);
    }

    #[test]
    fn acl_login_overrides_password_and_guest_access() {
        for body in ["", "login", "login wrong", "login secret", "secret"] {
            assert_eq!(
                login_privilege(body, "secret", "", "", Some(Role::Admin)),
                Some(RemotePrivilege::Admin)
            );
            assert_eq!(
                login_privilege(body, "secret", "", "", Some(Role::Deny)),
                None
            );
        }
        assert_eq!(
            login_privilege("login", "secret", "", "", None),
            Some(RemotePrivilege::Guest)
        );
        assert_eq!(
            login_privilege("secret", "secret", "", "", None),
            Some(RemotePrivilege::Admin)
        );
        assert_eq!(login_privilege("login wrong", "secret", "", "", None), None);
        assert_eq!(
            login_privilege("cli reboot", "secret", "", "", Some(Role::Admin)),
            None
        );
    }

    #[test]
    fn without_a_read_only_password_nobody_gets_that_role_with_one() {
        let login = |body, read_only, role| login_privilege(body, "secret", read_only, "", role);
        for body in ["kijker", "login kijker"] {
            assert_eq!(login(body, "kijker", None), Some(RemotePrivilege::ReadOnly));
            assert_eq!(login(body, "", None), None);
            assert_eq!(login(body, "kijker", Some(Role::Deny)), None);
            assert_eq!(
                login(body, "kijker", Some(Role::Admin)),
                Some(RemotePrivilege::Admin)
            );
        }
        for body in ["", "login", "login "] {
            assert_eq!(login(body, "", None), Some(RemotePrivilege::Guest));
            assert_eq!(
                login(body, "", Some(Role::ReadOnly)),
                Some(RemotePrivilege::ReadOnly)
            );
        }
        assert_eq!(
            login("secret", "", Some(Role::ReadOnly)),
            Some(RemotePrivilege::Admin)
        );
        assert_eq!(login("wrong", "", Some(Role::ReadOnly)), None);
    }

    #[test]
    fn a_guest_password_keeps_others_out_but_not_those_with_a_rule() {
        let login = |body, role| login_privilege(body, "secret", "kijker", "gast", role);
        for body in ["", "login", "login ", "wrong", "login wrong"] {
            assert_eq!(login(body, None), None, "{body:?}");
        }
        for body in ["gast", "login gast"] {
            assert_eq!(login(body, None), Some(RemotePrivilege::Guest));
            assert_eq!(login(body, Some(Role::Deny)), None);
        }
        assert_eq!(login("secret", None), Some(RemotePrivilege::Admin));
        assert_eq!(login("kijker", None), Some(RemotePrivilege::ReadOnly));
        assert_eq!(login("", Some(Role::Admin)), Some(RemotePrivilege::Admin));
        assert_eq!(
            login("", Some(Role::ReadOnly)),
            Some(RemotePrivilege::ReadOnly)
        );
    }

    #[test]
    fn removing_key_revokes_sessions_and_timestamp_acceptance() {
        for privilege in RemotePrivilege::ALL {
            let mut table = RemoteLoginTable::new();
            table.authenticate(
                &[1; 32],
                &[2; 32],
                privilege,
                10,
                100,
                &ReplyRoute::Direct(Path::empty()),
            );
            table.remove(&[1; 32]);
            assert_eq!(table.privilege_for(&[1; 32], 101), None);
            assert!(
                table
                    .sessions_matching_source_hash(1, 101)
                    .iter()
                    .all(Option::is_none)
            );
            assert!(!table.accept_newer_timestamp(&[1; 32], privilege, 11, 101));
        }
    }

    #[test]
    fn replayed_login_cannot_reset_or_change_an_existing_session() {
        for privilege in RemotePrivilege::ALL {
            let mut table = RemoteLoginTable::new();
            let key = [7; PUB_KEY_SIZE];
            assert!(table.authenticate(
                &key,
                &[9; 32],
                privilege,
                10,
                100,
                &ReplyRoute::Direct(Path::empty())
            ));
            assert!(table.accept_newer_timestamp(&key, privilege, 20, 200));

            for timestamp in [0, 10, 19, 20] {
                for attempted_privilege in RemotePrivilege::ALL {
                    assert!(!table.authenticate(
                        &key,
                        &[8; 32],
                        attempted_privilege,
                        timestamp,
                        300,
                        &ReplyRoute::Direct(Path::empty()),
                    ));
                    let session = table.sessions_matching_source_hash(7, 301)[0]
                        .clone()
                        .unwrap();
                    assert_eq!(session.privilege, privilege);
                    assert_eq!(session.shared_secret, [9; 32]);
                    assert!(!table.accept_newer_timestamp(&key, privilege, 20, 301));
                }
            }
            assert!(table.accept_newer_timestamp(&key, privilege, 21, 302));
            // Rejected login attempts must not extend the session lifetime.
            assert!(
                table
                    .sessions_matching_source_hash(7, 303 + REMOTE_LOGIN_TTL_MS)
                    .iter()
                    .all(Option::is_none)
            );
        }
    }

    #[test]
    fn commands_require_strictly_increasing_timestamps() {
        for privilege in RemotePrivilege::ALL {
            let mut table = RemoteLoginTable::new();
            let key = [7; PUB_KEY_SIZE];
            assert!(!table.authenticate(
                &key,
                &[9; 32],
                privilege,
                0,
                100,
                &ReplyRoute::Direct(Path::empty())
            ));
            assert!(table.authenticate(
                &key,
                &[9; 32],
                privilege,
                10,
                100,
                &ReplyRoute::Direct(Path::empty())
            ));
            for timestamp in [0, 9, 10] {
                assert!(!table.accept_newer_timestamp(&key, privilege, timestamp, 200));
            }
            assert!(table.accept_newer_timestamp(&key, privilege, 11, 200));
            assert!(!table.accept_newer_timestamp(&key, privilege, 11, 201));
            assert!(!table.accept_newer_timestamp(&key, privilege, 10, 202));
            assert!(table.accept_newer_timestamp(&key, privilege, 12, 203));
            assert_eq!(
                table.privilege_for(&key, REMOTE_LOGIN_TTL_MS + 200),
                Some(privilege)
            );
            assert!(!table.accept_newer_timestamp(&key, privilege, 12, REMOTE_LOGIN_TTL_MS + 200));
            assert_eq!(table.privilege_for(&key, REMOTE_LOGIN_TTL_MS + 204), None);
        }
    }

    #[test]
    fn reauthentication_moves_session_between_privilege_tables() {
        let mut table = RemoteLoginTable::new();
        let public_key = [7; PUB_KEY_SIZE];
        let shared_secret = [9; 32];

        table.authenticate(
            &public_key,
            &shared_secret,
            RemotePrivilege::Guest,
            10,
            100,
            &ReplyRoute::Direct(Path::empty()),
        );
        table.authenticate(
            &public_key,
            &shared_secret,
            RemotePrivilege::Admin,
            20,
            200,
            &ReplyRoute::Direct(Path::empty()),
        );

        assert_eq!(
            table.privilege_for(&public_key, 201),
            Some(RemotePrivilege::Admin)
        );
        assert_eq!(
            table
                .entries_mut(RemotePrivilege::Guest)
                .iter()
                .flatten()
                .count(),
            0
        );
        assert_eq!(
            table
                .entries_mut(RemotePrivilege::Admin)
                .iter()
                .flatten()
                .count(),
            1
        );
        assert!(!table.accept_newer_timestamp(&public_key, RemotePrivilege::Guest, 21, 202));
        assert!(!table.accept_newer_timestamp(&public_key, RemotePrivilege::Admin, 20, 202));
        assert!(table.accept_newer_timestamp(&public_key, RemotePrivilege::Admin, 21, 202));

        table.authenticate(
            &public_key,
            &shared_secret,
            RemotePrivilege::Guest,
            30,
            300,
            &ReplyRoute::Direct(Path::empty()),
        );
        assert_eq!(
            table.privilege_for(&public_key, 301),
            Some(RemotePrivilege::Guest)
        );
        assert_eq!(
            table
                .entries_mut(RemotePrivilege::Admin)
                .iter()
                .flatten()
                .count(),
            0
        );
        assert_eq!(
            table
                .entries_mut(RemotePrivilege::Guest)
                .iter()
                .flatten()
                .count(),
            1
        );
    }
}
