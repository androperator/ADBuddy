//! Which app an entry belongs to.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::Entry;
use crate::Result;
use crate::adb::{Adb, Session};
use crate::devices::Device;

/// Each user of a device has this many accounts, and an app has the same one for all.
const PER_USER: u32 = 100_000;
/// The accounts that Android gives to apps when they are installed.
const INSTALLED: std::ops::Range<u32> = 10_000..20_000;

/// How long the device may take for a newer list, while nobody reads its log.
const RENEWING: Duration = Duration::from_secs(5);
/// How long to wait before asking again a device that gave no list. While Android starts, there
/// is none.
const ASK_AGAIN: Duration = Duration::from_secs(3);

/// The newest list, if the device can say.
#[derive(Debug)]
pub struct Known {
    pub apps: Option<Apps>,
    /// If the device is too old to say.
    is_final: bool,
    /// If the device did not answer the last time.
    ask_again: Option<Instant>,
    /// The accounts for which it was asked again.
    asked: HashSet<u32>,
}

impl Known {
    pub fn new(apps: Option<Apps>) -> Self {
        Self {
            ask_again: apps.is_none().then(|| Instant::now() + ASK_AGAIN),
            apps,
            is_final: false,
            asked: HashSet::new(),
        }
    }

    /// For a device that cannot say which app has which account.
    pub fn never() -> Self {
        Self {
            apps: None,
            is_final: true,
            ask_again: None,
            asked: HashSet::new(),
        }
    }

    /// Asks again if one of these comes from an app that was installed after the list was made.
    pub fn learn(&mut self, entries: &[Entry], adb: &Adb, device: &Device, session: Session) {
        if self.is_final {
            return;
        }
        let mut unknown = HashSet::new();
        if let Some(apps) = &self.apps {
            unknown.extend(entries.iter().filter_map(|it| apps.unknown(it.uid)));
            if unknown.is_subset(&self.asked) {
                return;
            }
        }
        if self.ask_again.is_some_and(|it| Instant::now() < it) {
            return;
        }
        let session = Session {
            deadline: session.deadline.min(Instant::now() + RENEWING),
            ..session
        };
        if let Ok(Some(apps)) = Apps::list(adb, device, session) {
            self.apps = Some(apps);
            self.asked.extend(unknown);
            self.ask_again = None;
        } else {
            self.ask_again = Some(Instant::now() + ASK_AGAIN);
        }
    }

    /// Whether [`Known::learn`] has asked before.
    pub fn has_asked(&self) -> bool {
        !self.asked.is_empty() || self.ask_again.is_some()
    }
}

#[derive(Debug, Default)]
pub struct Apps {
    /// `None` if several apps share the account.
    by_account: HashMap<u32, Option<Arc<str>>>,
    accounts: HashMap<Arc<str>, HashSet<u32>>,
}

impl Apps {
    /// `None` if the device cannot say.
    pub fn list(adb: &Adb, device: &Device, session: Session) -> Result<Option<Self>> {
        let said = adb.ask(device, "cmd package list packages -U", session)?;
        let apps = Self::parse(&said);
        Ok(Some(apps).filter(|it| !it.accounts.is_empty()))
    }

    /// Lines such as `package:com.example uid:10234`, or with several users
    /// `uid:10234,1010234`.
    fn parse(said: &str) -> Self {
        let mut apps = Self::default();
        let lines = said.lines().filter_map(|line| {
            let (package, uids) = line.trim().strip_prefix("package:")?.split_once(" uid:")?;
            Some((Arc::<str>::from(package.trim()), uids))
        });
        for (package, uids) in lines {
            for uid in uids
                .split(',')
                .filter_map(|it| it.trim().parse::<u32>().ok())
            {
                let account = uid % PER_USER;
                let accounts = apps.accounts.entry(package.clone()).or_default();
                if accounts.insert(account) {
                    apps.by_account
                        .entry(account)
                        .and_modify(|it| *it = None)
                        .or_insert_with(|| Some(package.clone()));
                }
            }
        }
        apps
    }

    pub fn has(&self, package: &str) -> bool {
        self.accounts.contains_key(package)
    }

    /// The only app with the account.
    pub fn name(&self, uid: Option<u32>) -> Option<Arc<str>> {
        self.by_account.get(&(uid? % PER_USER))?.clone()
    }

    /// Whether the app may have written it. Those that share an account cannot be told apart.
    pub fn is_of(&self, uid: Option<u32>, package: &str) -> bool {
        let accounts = self.accounts.get(package);
        uid.is_some_and(|uid| accounts.is_some_and(|it| it.contains(&(uid % PER_USER))))
    }

    /// The account, if it is one of an app that was installed after this list was made.
    pub fn unknown(&self, uid: Option<u32>) -> Option<u32> {
        let account = uid? % PER_USER;
        let is_new = INSTALLED.contains(&account) && !self.by_account.contains_key(&account);
        is_new.then_some(account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_apps_by_their_accounts() {
        let apps = Apps::parse(
            "package:com.a uid:10001\npackage:com.work uid:10002,1010002\r\n\
             package:com.gms uid:10003\npackage:com.gsf uid:10003\n\
             package:android uid:1000\nnonsense\npackage:com.none\n",
        );
        let name = |uid| apps.name(Some(uid)).map(|it| it.to_string());
        assert_eq!(name(10_001).as_deref(), Some("com.a"));
        assert_eq!(name(10_002).as_deref(), Some("com.work"));
        assert_eq!(name(1_010_002).as_deref(), Some("com.work"));
        assert_eq!((name(10_003), name(10_004), name(0)), (None, None, None));
        assert_eq!(apps.name(None), None);

        assert!(apps.is_of(Some(1_010_002), "com.work"));
        assert!(!apps.is_of(Some(1_010_002), "com.a"));
        assert!(apps.is_of(Some(10_003), "com.gms") && apps.is_of(Some(10_003), "com.gsf"));
        assert!(!apps.is_of(None, "com.a") && !apps.is_of(Some(10_001), "com.b"));
        assert!(apps.has("com.gsf") && !apps.has("com.none"));

        assert_eq!(apps.unknown(Some(1_010_005)), Some(10_005));
        for known in [Some(10_003), Some(0), Some(99_001), None] {
            assert_eq!(apps.unknown(known), None, "{known:?}");
        }
    }
}
