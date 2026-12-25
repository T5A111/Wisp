//! Which pages have the dark theme: pages with a dark design of their own show it, and the
//! others get dark colors from the engine (`pixels::dark`) if the user wants that.
use crate::browser::storage::Storage;
use libservo::{Theme, WebView, WebViewId};
use std::collections::{BTreeSet, HashMap, HashSet};
use url::Url;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// Pages never hear of the dark theme.
    Never,
    /// They do, and decide themselves.
    Own,
    /// Pages without a dark design are drawn in dark colors.
    All,
}

const LIGHT_SITES: &str = "dark-except";

pub fn mode(db: &Storage) -> Mode {
    match db.option("dark-pages") {
        Some(0) => Mode::Never,
        Some(2) => Mode::All,
        // The tests compare colors of pages, whatever theme this computer has.
        None if cfg!(test) => Mode::Never,
        _ => Mode::Own,
    }
}
pub fn set_mode(db: &Storage, mode: u64) {
    db.set_option("dark-pages", mode);
}

/// Sites that stay light.
pub fn light_sites(db: &Storage) -> BTreeSet<String> {
    let text = db.text_option(LIGHT_SITES).unwrap_or_default();
    text.split_whitespace().map(Into::into).collect()
}

pub struct Dark {
    pub mode: Mode,
    light: BTreeSet<String>,
    /// Whether pages without a design of their own are dark now.
    all: Option<bool>,
    /// What each page was told.
    told: HashMap<WebViewId, bool>,
    /// Pages that have to draw themselves again, which they do when their theme changes.
    again: HashSet<WebViewId>,
}

impl Dark {
    pub fn new(db: &Storage) -> Self {
        Self {
            mode: mode(db),
            light: light_sites(db),
            all: None,
            told: HashMap::new(),
            again: HashSet::new(),
        }
    }
    pub fn load(&mut self, db: &Storage) {
        self.mode = mode(db);
        self.light = light_sites(db);
    }
    pub fn toggle_site(&mut self, db: &Storage, host: &str) {
        if !self.light.remove(host) {
            self.light.insert(host.to_owned());
        }
        let sites: Vec<_> = self.light.iter().map(String::as_str).collect();
        db.set_text_option(LIGHT_SITES, &sites.join(" "));
    }
    fn wants(&self, dark: bool, url: &Url) -> bool {
        dark && self.mode != Mode::Never
            && !url.host_str().is_some_and(|host| self.light.contains(host))
    }
    /// The new value if pages without a dark design change.
    pub fn switched(&mut self, dark: bool) -> Option<bool> {
        let all = dark && self.mode == Mode::All;
        let before = self.all.replace(all);
        if before.is_none() && !all || before == Some(all) {
            return None;
        }
        self.again = self.told.keys().copied().collect();
        Some(all)
    }
    /// Called for every page before a frame, so it has to be quick.
    pub fn tell(&mut self, view: &WebView, url: &Url, dark: bool) {
        let wanted = self.wants(dark, url);
        // New pages are light.
        let told = self.told.entry(view.id()).or_insert(false);
        let theme = |dark| if dark { Theme::Dark } else { Theme::Light };
        let again = !self.again.is_empty() && self.again.remove(&view.id());
        if *told != wanted || again {
            if *told == wanted {
                view.notify_theme_change(theme(!wanted));
            }
            *told = wanted;
            view.notify_theme_change(theme(wanted));
        }
    }
    pub fn keep(&mut self, exists: impl Fn(WebViewId) -> bool) {
        if self.told.len() > 32 {
            self.told.retain(|id, _| exists(*id));
        }
    }
}
