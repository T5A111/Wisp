//! Scripts of the user (`.user.js`), as sites like Greasy Fork offer them. Each is a file in
//! the folder of the user, with the libraries it asks for next to it.
use serde::Serialize;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use url::Url;

const LONGEST: usize = 4 << 20;
const MOST_LIBRARIES: usize = 12;
const OFF: &str = "scripts-off";
const END: &str = ".user.js";

/// What the head of a script says.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct About {
    pub name: String,
    pub description: String,
    pub version: String,
    space: String,
    /// As written, for the user.
    pub pages: Vec<String>,
    excluded: Vec<String>,
    libraries: Vec<Url>,
    at: String,
    noframes: bool,
    /// Functions that Wisp does not have.
    pub missing: Vec<String>,
    head: String,
}

const KNOWN: [&str; 12] = [
    "none",
    "unsafeWindow",
    "info",
    "addStyle",
    "getValue",
    "setValue",
    "deleteValue",
    "listValues",
    "openInTab",
    "setClipboard",
    "log",
    "window.close",
];

impl About {
    /// Nothing if the text is no script of this kind.
    pub fn read(text: &str) -> Option<Self> {
        let begin = text.find("==UserScript==")?;
        let end = begin + text[begin..].find("==/UserScript==")?;
        let mut about = Self::default();
        for line in text[begin..end].lines().skip(1) {
            let line = line.trim().trim_start_matches('/').trim();
            let Some(line) = line.strip_prefix('@') else {
                continue;
            };
            about.head.push_str(&format!("// @{line}\n"));
            let (key, value) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let value = value.trim();
            let text = || value.to_owned();
            match key {
                "name" => about.name = text(),
                "namespace" => about.space = text(),
                // The one in the language of the user comes later and wins.
                "name:zh-TW" | "name:zh-Hant" => about.name = text(),
                "description" | "description:zh-TW" | "description:zh-Hant" => {
                    about.description = text();
                }
                "version" => about.version = text(),
                "match" => about.pages.extend(match_pattern(value).map(|_| text())),
                "include" => about.pages.extend(glob(value).map(|_| text())),
                "exclude" | "exclude-match" => {
                    let pattern = match_pattern(value).filter(|_| key != "exclude");
                    about.excluded.extend(pattern.or_else(|| glob(value)));
                }
                "require" => about.libraries.extend(Url::parse(value).ok()),
                "run-at" => about.at = value.trim_start_matches("document-").into(),
                "noframes" => about.noframes = true,
                "grant" => {
                    let name = value.trim_start_matches("GM_").trim_start_matches("GM.");
                    if !KNOWN.contains(&name) && !about.missing.iter().any(|m| m == name) {
                        about.missing.push(name.into());
                    }
                }
                _ => {}
            }
        }
        (!about.name.is_empty() && !about.pages.is_empty()).then_some(about)
    }
    /// Its file and its values keep this name through all versions.
    fn id(&self) -> String {
        let hash = ring_hash(&format!("{}\n{}", self.space, self.name));
        let name: String = self
            .name
            .chars()
            .filter(|c| c.is_alphanumeric())
            .take(40)
            .collect();
        format!("{name}-{hash:08x}")
    }
}

/// FNV-1a: the same in every version of Wisp.
fn ring_hash(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if ".*+?^${}()|[]\\/-".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `@match` as a regular expression, like `*://*.example.com/path/*`.
fn match_pattern(text: &str) -> Option<String> {
    if text == "<all_urls>" {
        return Some("^(https?|file):".into());
    }
    let (scheme, rest) = text.split_once("://")?;
    let scheme = match scheme {
        "*" | "http*" => "https?".into(),
        "http" | "https" | "file" => scheme.to_owned(),
        _ => return None,
    };
    let (host, path) = rest.split_at(rest.find('/')?);
    let host = match host.strip_prefix("*.") {
        _ if host == "*" => "[^/]+".into(),
        Some(host) if !host.contains('*') => format!("([^/]+\\.)?{}", escape(host)),
        None if !host.contains('*') => escape(host),
        _ => return None,
    };
    let port = if host.contains(':') || scheme == "file" {
        ""
    } else {
        "(:\\d+)?"
    };
    let path = escape(path).replace("\\*", ".*");
    Some(format!("^{scheme}:\\/\\/{host}{port}{path}(#.*)?$"))
}

/// `@include`: a pattern with stars, or a regular expression between slashes.
fn glob(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    if text.len() > 2 && text.starts_with('/') && text.ends_with('/') {
        return Some(text[1..text.len() - 1].into());
    }
    Some(format!("^{}$", escape(text).replace("\\*", ".*")))
}

/// Not `include`d and `match`ed separately, as both only add pages.
fn page(text: &str) -> Option<String> {
    match_pattern(text).or_else(|| glob(text))
}

pub struct Script {
    pub about: About,
    pub on: bool,
    file: PathBuf,
    /// Wrapped, ready for a page.
    code: String,
}

/// A script that was fetched. The user decides about it.
#[derive(Debug, Clone)]
pub struct Offer {
    pub from: Url,
    pub about: About,
    text: String,
    libraries: String,
}

#[derive(Default)]
pub struct Scripts {
    pub list: Vec<Script>,
    pub offer: Option<Offer>,
    pub notice: String,
    mounted: Vec<Rc<libservo::UserScript>>,
}

/// What the user does on the page about scripts.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Install,
    Refuse,
    Toggle(usize),
    Remove(usize),
    Folder,
}

pub fn folder() -> Option<PathBuf> {
    use super::users;
    Some(users::folder(users::current())?.join("Scripts"))
}

fn wrap(about: &About, libraries: &str, text: &str) -> String {
    #[derive(Serialize)]
    struct Info<'a> {
        name: &'a str,
        namespace: &'a str,
        version: &'a str,
        description: &'a str,
        matches: &'a [String],
    }
    #[derive(Serialize)]
    struct Head<'a> {
        id: String,
        pages: Vec<String>,
        excluded: &'a [String],
        noframes: bool,
        at: &'a str,
        version: &'a str,
        head: &'a str,
        info: Info<'a>,
    }
    let head = Head {
        id: about.id(),
        pages: about.pages.iter().filter_map(|text| page(text)).collect(),
        excluded: &about.excluded,
        noframes: about.noframes,
        at: &about.at,
        version: env!("CARGO_PKG_VERSION"),
        head: &about.head,
        info: Info {
            name: &about.name,
            namespace: &about.space,
            version: &about.version,
            description: &about.description,
            matches: &about.pages,
        },
    };
    let head = serde_json::to_string(&head).unwrap_or_default();
    let (before, rest) = include_str!("../engine/user_script.js")
        .split_once("})(WISP_ABOUT,")
        .unwrap();
    let (middle, after) = rest.split_once("WISP_SCRIPT").unwrap();
    format!("{before}}})({head},{middle}{libraries}\n;{text}\n{after}")
}

impl Scripts {
    pub fn load(&mut self, db: &super::storage::Storage) {
        self.list.clear();
        let Some(folder) = folder() else { return };
        let off = db.text_option(OFF).unwrap_or_default();
        let off: Vec<_> = off.lines().collect();
        let files = folder.read_dir().into_iter().flatten().flatten();
        for file in files.map(|file| file.path()) {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            if !name.ends_with(END) {
                continue;
            }
            let small = file
                .metadata()
                .is_ok_and(|about| about.len() <= LONGEST as u64);
            let Some(text) = small.then(|| std::fs::read_to_string(&file).ok()).flatten() else {
                continue;
            };
            let Some(about) = About::read(&text) else {
                continue;
            };
            let libraries = std::fs::read_to_string(library(&file)).unwrap_or_default();
            self.list.push(Script {
                code: wrap(&about, &libraries, &text),
                on: !off.contains(&&*name),
                about,
                file: file.clone(),
            });
        }
        self.list
            .sort_by_cached_key(|script| script.about.name.to_lowercase());
    }
    fn save(&self, db: &super::storage::Storage) {
        let off = self.list.iter().filter(|script| !script.on);
        let off = off.filter_map(|script| Some(script.file.file_name()?.to_string_lossy()));
        db.set_text_option(OFF, &off.collect::<Vec<_>>().join("\n"));
    }
    /// Give the scripts that are on to all pages that load from now on.
    pub fn mount(&mut self, pages: &libservo::UserContentManager) {
        for script in self.mounted.drain(..) {
            pages.remove_script(script);
        }
        // A private window leaves nothing behind, but scripts may.
        if super::private::on() {
            return;
        }
        for script in self.list.iter().filter(|script| script.on) {
            let script = Rc::new(libservo::UserScript::from(script.code.clone()));
            pages.add_script(Rc::clone(&script));
            self.mounted.push(script);
        }
    }
    /// True if the scripts changed.
    pub fn act(&mut self, command: Command, db: &super::storage::Storage) -> bool {
        self.notice.clear();
        match command {
            Command::Refuse => self.offer = None,
            Command::Install => {
                let Some(offer) = self.offer.take() else {
                    return false;
                };
                if let Err(error) = keep(&offer) {
                    self.notice = format!("無法安裝：{error}");
                    return false;
                }
                self.load(db);
                self.notice = format!("已安裝「{}」，重新整理網頁後生效", offer.about.name);
                return true;
            }
            Command::Toggle(index) => {
                let Some(script) = self.list.get_mut(index) else {
                    return false;
                };
                script.on = !script.on;
                self.save(db);
                self.notice = "重新整理網頁後生效".into();
                return true;
            }
            Command::Remove(index) => {
                if index >= self.list.len() {
                    return false;
                }
                let file = self.list[index].file.clone();
                if let Err(error) = std::fs::remove_file(&file) {
                    self.notice = format!("無法移除：{error}");
                    return false;
                }
                let _ = std::fs::remove_file(library(&file));
                self.list.remove(index);
                self.save(db);
                return true;
            }
            Command::Folder => {
                if let Some(folder) = folder()
                    && std::fs::create_dir_all(&folder).is_ok()
                {
                    let _ = std::process::Command::new("explorer.exe")
                        .arg(folder)
                        .spawn();
                }
            }
        }
        false
    }
    /// The version that is installed.
    pub fn installed(&self, about: &About) -> Option<&str> {
        let same = |script: &&Script| script.about.id() == about.id();
        self.list
            .iter()
            .find(same)
            .map(|script| &*script.about.version)
    }
}

fn library(file: &Path) -> PathBuf {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    file.with_file_name(name.replace(END, ".libraries.js"))
}

fn keep(offer: &Offer) -> io::Result<()> {
    let folder = folder().ok_or_else(|| io::Error::other("找不到使用者資料夾"))?;
    std::fs::create_dir_all(&folder)?;
    let file = folder.join(offer.about.id() + END);
    if offer.libraries.is_empty() {
        let _ = std::fs::remove_file(library(&file));
    } else {
        std::fs::write(library(&file), &offer.libraries)?;
    }
    std::fs::write(file, &offer.text)
}

/// Whether an address the user opens is a script to install.
pub fn is_script(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.path().ends_with(END)
}

async fn text(client: &reqwest::Client, url: &Url) -> io::Result<String> {
    let problem = |error: reqwest::Error| io::Error::other(error.without_url().to_string());
    let mut response = client.get(url.clone()).send().await.map_err(problem)?;
    if !response.status().is_success() {
        return Err(io::Error::other(format!(
            "伺服器回應 {}",
            response.status().as_u16()
        )));
    }
    let mut out = vec![];
    while let Some(part) = response.chunk().await.map_err(problem)? {
        if out.len() + part.len() > LONGEST {
            return Err(io::Error::other("檔案過大"));
        }
        out.extend_from_slice(&part);
    }
    String::from_utf8(out).map_err(|_| io::Error::other("不是文字檔"))
}

/// Fetch a script and its libraries. Nothing is installed.
pub async fn fetch(from: Url) -> Result<Offer, String> {
    let fetch = async {
        let client = reqwest::Client::builder()
            .user_agent("Wisp")
            .connect_timeout(std::time::Duration::from_secs(20))
            .read_timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(io::Error::other)?;
        let code = text(&client, &from).await?;
        let about =
            About::read(&code).ok_or_else(|| io::Error::other("這個檔案不是可用的使用者腳本"))?;
        if about.libraries.len() > MOST_LIBRARIES {
            return Err(io::Error::other("腳本需要過多的程式庫"));
        }
        let mut libraries = String::new();
        for library in &about.libraries {
            // One without encryption could be replaced on its way.
            let local = from.host_str() == library.host_str();
            if library.scheme() != "https" && !local {
                return Err(io::Error::other(format!("程式庫的網址不安全：{library}")));
            }
            libraries.push_str(&text(&client, library).await?);
            libraries.push_str("\n;\n");
        }
        Ok(Offer {
            about,
            text: code,
            libraries,
            from: from.clone(),
        })
    };
    fetch.await.map_err(|error: io::Error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "// ==UserScript==\n// @name  Test\n// @name:zh-TW 測試\n// @namespace me\n\
        // @match https://*.example.com/a/*\n// @include /^http:.x/\n// @grant GM_addStyle\n\
        // @grant GM_xmlhttpRequest\n// @run-at document-end\n// @require https://cdn.example/x.js\n\
        // ==/UserScript==\ncode()";

    #[test]
    fn heads_are_read() {
        let about = About::read(TEXT).unwrap();
        assert_eq!((&*about.name, &*about.at), ("測試", "end"));
        assert_eq!(about.pages.len(), 2);
        assert_eq!(about.missing, ["xmlhttpRequest"]);
        assert_eq!(about.libraries.len(), 1);
        assert_eq!(About::read("alert(1)"), None);
        assert_eq!(
            About::read(&TEXT.replace("@match", "@x").replace("@include", "@y")),
            None
        );
        let code = wrap(&about, "library()", TEXT);
        assert!(code.contains("library()\n;// ==UserScript==") && !code.contains("WISP_"));
        // No path in a name.
        let evil = About::read(&TEXT.replace("測試", "..\\..\\a/b")).unwrap();
        assert!(!evil.id().contains(['.', '/', '\\']));
    }

    #[test]
    fn patterns_become_expressions() {
        assert_eq!(
            match_pattern("*://*.example.com/a*").unwrap(),
            "^https?:\\/\\/([^/]+\\.)?example\\.com(:\\d+)?\\/a.*(#.*)?$"
        );
        for wrong in [
            "https://a*b.com/",
            "ftp://a/",
            "example.com",
            "https://a.com",
        ] {
            assert_eq!(match_pattern(wrong), None, "{wrong}");
        }
        assert_eq!(glob("/a.b/").unwrap(), "a.b");
        assert_eq!(glob("http://x/*").unwrap(), "^http:\\/\\/x\\/.*$");
    }
}
