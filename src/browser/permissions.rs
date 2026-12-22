//! What the user decided for each site. The delegate reads these while a page
//! waits for an answer, so they are kept in memory and written through.
use super::storage::Storage;
use std::cell::RefCell;
use std::collections::BTreeMap;
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feature {
    Location,
    Notifications,
    Clipboard,
    /// Only refusals are kept: never offer to save here.
    Passwords,
    /// Play this site with the media component of Windows.
    Protected,
}

impl Feature {
    const ALL: [Self; 5] = [
        Self::Location,
        Self::Notifications,
        Self::Clipboard,
        Self::Passwords,
        Self::Protected,
    ];
    fn key(self) -> &'static str {
        match self {
            Self::Location => "location",
            Self::Notifications => "notifications",
            Self::Clipboard => "clipboard",
            Self::Passwords => "passwords",
            Self::Protected => "protected",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Location => "位置",
            Self::Notifications => "通知",
            Self::Clipboard => "讀取剪貼簿",
            Self::Passwords => "詢問儲存密碼",
            Self::Protected => "受保護的影音",
        }
    }
    /// Servo cannot tell which frame wants to read the clipboard, so a yes only
    /// counts once. Refusals can always be remembered.
    pub fn remembers(self, allow: bool) -> bool {
        !allow || !matches!(self, Self::Clipboard | Self::Passwords)
    }
}

/// The site a page belongs to. Pages without a host have no lasting identity.
pub fn origin(url: &Url) -> Option<String> {
    (matches!(url.scheme(), "http" | "https") && url.has_host())
        .then(|| url.origin().ascii_serialization())
}

#[derive(Default)]
pub struct Permissions(RefCell<BTreeMap<(String, Feature), bool>>);

impl Permissions {
    pub fn reload(&self, db: &Storage) {
        self.0.replace(Self::load(db).0.into_inner());
    }
    pub fn load(db: &Storage) -> Self {
        let rows = db.permissions().unwrap_or_else(|e| {
            eprintln!("Permissions: {e}");
            vec![]
        });
        let all = Self(RefCell::new(
            rows.into_iter()
                .filter_map(|(origin, key, allow)| {
                    let feature = Feature::ALL.into_iter().find(|f| f.key() == key)?;
                    Some(((origin, feature), allow))
                })
                .collect(),
        ));
        all.route();
        all
    }
    /// Tell the router which sites the user plays with the native view.
    fn route(&self) {
        let chosen = self.list().into_iter();
        crate::engine::router::choose(chosen.filter_map(|(site, feature, allow)| {
            (allow && feature == Feature::Protected).then_some(site)
        }));
    }
    pub fn get(&self, origin: &str, feature: Feature) -> Option<bool> {
        self.0.borrow().get(&(origin.to_owned(), feature)).copied()
    }
    pub fn set(&self, db: &Storage, origin: &str, feature: Feature, allow: Option<bool>) {
        let key = (origin.to_owned(), feature);
        match allow {
            Some(allow) => self.0.borrow_mut().insert(key, allow),
            None => self.0.borrow_mut().remove(&key),
        };
        self.route();
        if let Err(e) = db.set_permission(origin, feature.key(), allow) {
            eprintln!("Permissions: {e}");
        }
    }
    pub fn list(&self) -> Vec<(String, Feature, bool)> {
        let decided = self.0.borrow();
        let rows = decided.iter();
        rows.map(|((origin, feature), allow)| (origin.clone(), *feature, *allow))
            .collect()
    }
    /// Forget every decision for a site and its subdomains, or for all sites.
    pub fn forget(&self, db: &Storage, site: Option<&str>) {
        for (origin, feature, _) in self.list() {
            if site.is_none_or(|site| belongs(&origin, site)) {
                self.set(db, &origin, feature, None);
            }
        }
    }
    /// Servo asks again in every document, and pages expect to find an earlier
    /// permission without asking. Requests from this script are answered at once.
    pub fn script(&self) -> Option<String> {
        let sites: Vec<String> = self
            .list()
            .into_iter()
            .filter(|(_, feature, allow)| *feature == Feature::Notifications && *allow)
            .map(|(origin, ..)| format!("'{}'", origin.replace(['\'', '\\'], "")))
            .collect();
        (!sites.is_empty()).then(|| {
            format!(
                "(()=>{{if(window.top===window&&typeof Notification==='function'&&Notification.permission==='default'&&[{}].includes(location.origin))Notification.requestPermission()}})()",
                sites.join(",")
            )
        })
    }
}

/// Whether an origin is part of a site such as `example.com`.
pub fn belongs(origin: &str, site: &str) -> bool {
    Url::parse(origin).is_ok_and(|url| {
        url.host_str().is_some_and(|host| {
            host == site
                || host
                    .strip_suffix(site)
                    .is_some_and(|rest| rest.ends_with('.'))
        })
    })
}

#[test]
fn decisions_are_kept_per_origin() {
    let db = Storage::open().unwrap();
    let page = |raw: &str| origin(&Url::parse(raw).unwrap());
    let site = page("https://mail.example.com/inbox?x=1").unwrap();
    assert_eq!(site, "https://mail.example.com");
    assert_eq!(page("data:text/html,x"), None);
    let saved = Permissions::load(&db);
    assert!(saved.script().is_none());
    saved.set(&db, &site, Feature::Notifications, Some(true));
    saved.set(&db, "https://other.org", Feature::Location, Some(false));
    let again = Permissions::load(&db);
    assert_eq!(again.get(&site, Feature::Notifications), Some(true));
    assert_eq!(again.get(&site, Feature::Location), None);
    assert_eq!(
        again.get("http://mail.example.com", Feature::Notifications),
        None
    );
    assert!(again.script().unwrap().contains(&site));
    again.forget(&db, Some("example.com"));
    assert_eq!(Permissions::load(&db).list().len(), 1);
    again.forget(&db, None);
    assert!(Permissions::load(&db).list().is_empty());
    assert!(!belongs("https://badexample.com", "example.com"));
    assert!(!Feature::Clipboard.remembers(true) && Feature::Clipboard.remembers(false));
}
