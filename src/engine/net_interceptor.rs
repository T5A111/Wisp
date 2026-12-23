use adblock::{
    Engine,
    lists::{FilterSet, ParseOptions, RuleTypes},
    request::Request,
};
use content_security_policy::Destination as D;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
};
use url::Url;

pub struct Filter {
    engine: RefCell<Engine>,
    pub enabled: Cell<bool>,
    exceptions: RefCell<BTreeSet<String>>,
    pub easylist: Cell<bool>,
}

fn kind(destination: &D) -> &'static str {
    match destination {
        D::Image => "image",
        D::Script
        | D::Worker
        | D::SharedWorker
        | D::ServiceWorker
        | D::AudioWorklet
        | D::PaintWorklet => "script",
        D::Audio | D::Video | D::Track => "media",
        D::Style => "stylesheet",
        D::Frame | D::IFrame => "subdocument",
        D::Font => "font",
        D::Object | D::Embed => "object",
        D::None | D::Json => "xmlhttprequest",
        _ => "other",
    }
}

/// All users share the rules.
fn rules_folder() -> Option<std::path::PathBuf> {
    if cfg!(test) {
        // Tests read what the user has, and never change it.
        return Some(dirs::data_local_dir()?.join("Wisp"));
    }
    crate::browser::users::root()
}

fn read_rules() -> Option<String> {
    let folder = rules_folder()?;
    ["easylist.txt", "easylist.previous"]
        .iter()
        .find_map(|name| {
            let path = folder.join(name);
            if !(100_000..=16_777_216).contains(&path.metadata().ok()?.len()) {
                return None;
            }
            std::fs::read_to_string(path).ok().filter(|v| usable(v))
        })
}

fn usable(text: &str) -> bool {
    text.starts_with("[Adblock Plus")
        && text.contains("! Title: EasyList")
        && text
            .lines()
            .filter(|l| l.starts_with("||"))
            .take(1000)
            .count()
            == 1000
}

/// How old the rules are. Missing ones are as old as can be.
pub fn rules_age() -> Option<std::time::Duration> {
    let path = rules_folder()?.join("easylist.txt");
    let changed = path.metadata().and_then(|data| data.modified());
    // A clock that was wrong must not stop the updates forever.
    let age = changed.ok().and_then(|when| when.elapsed().ok());
    Some(age.unwrap_or(std::time::Duration::MAX))
}

/// Replace the rules, if the new ones look complete. The old ones are kept once.
pub fn save_rules(text: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let bad = || std::io::Error::other("收到的廣告規則不完整");
    let rules = std::str::from_utf8(text).map_err(|_| bad())?;
    if text.len() < 100_000 || !usable(rules) {
        return Err(bad());
    }
    let folder = rules_folder().ok_or_else(bad)?;
    if cfg!(test) {
        return Ok(());
    }
    std::fs::create_dir_all(&folder)?;
    let mut file = tempfile::NamedTempFile::new_in(&folder)?;
    file.write_all(text)?;
    file.as_file().sync_all()?;
    let path = folder.join("easylist.txt");
    if path.exists() {
        std::fs::copy(&path, folder.join("easylist.previous"))?;
    }
    file.persist(path)?;
    Ok(())
}

impl Filter {
    pub fn load(enabled: bool, allowed: &str) -> Self {
        let list = read_rules();
        let full = list.is_some();
        let filter = Self::parse(list.unwrap_or_default());
        filter.easylist.set(full);
        filter.enabled.set(full && enabled);
        filter.set_sites(allowed);
        filter
    }
    /// Use the rules that were just fetched.
    pub fn reload(&self, enabled: bool) {
        if let Some(list) = read_rules() {
            self.engine.swap(&Self::parse(list).engine);
            self.easylist.set(true);
            self.enabled.set(enabled);
        }
    }
    fn parse(text: String) -> Self {
        let mut set = FilterSet::new(false);
        let mut opts = ParseOptions::default();
        opts.rule_types = RuleTypes::NetworkOnly;
        set.add_filter_list(text, opts);
        Self {
            engine: Engine::new_with_filter_set(set).into(),
            enabled: true.into(),
            exceptions: Default::default(),
            easylist: false.into(),
        }
    }
    pub fn excepted(&self, site: &Url) -> bool {
        site.host_str()
            .is_some_and(|host| self.exceptions.borrow().contains(host))
    }
    pub fn toggle_site(&self, host: &str) {
        let mut sites = self.exceptions.borrow_mut();
        if !sites.remove(host) {
            sites.insert(host.to_owned());
        }
    }
    pub fn set_sites(&self, allowed: &str) {
        self.exceptions
            .replace(allowed.split_whitespace().map(Into::into).collect());
    }
    /// Sites whose ads are not blocked.
    pub fn sites(&self) -> Vec<String> {
        self.exceptions.borrow().iter().cloned().collect()
    }
    pub fn blocks(&self, site: &Url, source: &Url, target: &Url, dest: &D, method: &str) -> bool {
        if !self.enabled.get()
            || matches!(dest, D::Document)
            || !matches!(target.scheme(), "http" | "https")
            || self.excepted(site)
        {
            return false;
        }
        Request::new(target.as_str(), source.as_str(), kind(dest), method).is_ok_and(|req| {
            self.engine
                .borrow()
                .check_network_request(&req)
                .should_block()
        })
    }
}

#[test]
fn resource_policy() {
    let filter =
        Filter::parse("||ads.test^$script,third-party\n@@||ads.test/safe.js$script".into());
    let page = Url::parse("https://news.example/").unwrap();
    let ad = Url::parse("https://ads.test/ad.js").unwrap();
    let blocked = || filter.blocks(&page, &page, &ad, &D::Script, "GET");
    assert!(blocked());
    assert!(!filter.blocks(
        &page,
        &page,
        &ad.join("safe.js").unwrap(),
        &D::Script,
        "GET"
    ));
    assert!(!filter.blocks(&page, &ad, &ad, &D::Script, "GET"));
    assert!(!filter.blocks(&page, &page, &ad, &D::Image, "GET"));
    filter.toggle_site("news.example");
    assert!(!blocked());
    filter.toggle_site("news.example");
    filter.enabled.set(false);
    assert!(!blocked());
}
