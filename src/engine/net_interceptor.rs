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
    engine: Engine,
    pub enabled: Cell<bool>,
    exceptions: RefCell<BTreeSet<String>>,
    pub easylist: bool,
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

impl Filter {
    pub fn load(enabled: bool, allowed: &str) -> Self {
        let list = std::env::var_os("LOCALAPPDATA")
            .map(|dir| std::path::PathBuf::from(dir).join("Wisp"))
            .and_then(|dir| {
                ["easylist.txt", "easylist.previous"]
                    .iter()
                    .find_map(|name| {
                        let path = dir.join(name);
                        if !(100_000..=16_777_216).contains(&path.metadata().ok()?.len()) {
                            return None;
                        }
                        std::fs::read_to_string(path).ok().filter(|v| {
                            v.starts_with("[Adblock Plus")
                                && v.lines().filter(|l| l.starts_with("||")).take(1000).count()
                                    == 1000
                        })
                    })
            });
        let full = list.is_some();
        let mut filter = Self::parse(list.unwrap_or_default());
        filter.easylist = full;
        filter.enabled.set(full && enabled);
        filter.set_sites(allowed);
        filter
    }
    fn parse(text: String) -> Self {
        let mut set = FilterSet::new(false);
        let mut opts = ParseOptions::default();
        opts.rule_types = RuleTypes::NetworkOnly;
        set.add_filter_list(text, opts);
        Self {
            engine: Engine::new_with_filter_set(set),
            enabled: true.into(),
            exceptions: Default::default(),
            easylist: false,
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
        Request::new(target.as_str(), source.as_str(), kind(dest), method)
            .is_ok_and(|req| self.engine.check_network_request(&req).should_block())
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
