//! Bookmarks from other browsers: the file of Chrome and Edge, and the HTML file that
//! every browser can export.
use super::storage::Bookmark;
use std::path::{Path, PathBuf};
use url::Url;

const LIMIT: u64 = 64 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub label: String,
    pub path: PathBuf,
}

/// What this computer has.
pub fn sources() -> Vec<Source> {
    // Tests must not show what the user of this computer has.
    let root = if cfg!(test) {
        std::env::var_os("WISP_TEST_BROWSERS").map(PathBuf::from)
    } else {
        dirs::data_local_dir()
    };
    root.map_or_else(Vec::new, |root| sources_in(&root))
}

fn sources_in(root: &Path) -> Vec<Source> {
    let mut found = vec![];
    for (browser, folder) in [
        ("Chrome", "Google/Chrome/User Data"),
        ("Edge", "Microsoft/Edge/User Data"),
    ] {
        let folder = root.join(folder);
        let state: serde_json::Value = std::fs::read(folder.join("Local State"))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        let mut profiles: Vec<_> = folder
            .read_dir()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let path = entry.path().join("Bookmarks");
                let id = entry.file_name().into_string().ok()?;
                path.is_file().then_some((id, path))
            })
            .collect();
        // "Profile 10" comes after "Profile 9".
        profiles.sort_by_key(|(id, _)| (id != "Default", id.len(), id.clone()));
        let several = profiles.len() > 1;
        for (id, path) in profiles {
            let name = state["profile"]["info_cache"][&id]["name"].as_str();
            found.push(Source {
                label: if several {
                    format!("{browser}　{}", name.unwrap_or(&id))
                } else {
                    browser.into()
                },
                path,
            });
        }
    }
    found
}

pub fn read(path: &Path) -> Result<Vec<Bookmark>, String> {
    let failed = |e| format!("無法讀取檔案：{e}");
    if std::fs::metadata(path).map_err(failed)?.len() > LIMIT {
        return Err("檔案太大，不像是書籤".into());
    }
    let raw = std::fs::read(path).map_err(failed)?;
    let text = String::from_utf8_lossy(&raw);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let list = if text.starts_with('{') {
        chromium(text)
    } else if text
        .get(..200.min(text.len()))
        .unwrap_or(text)
        .to_ascii_lowercase()
        .contains("netscape-bookmark")
        || text.contains("<DL")
        || text.contains("<dl")
    {
        Some(html(text))
    } else {
        None
    };
    list.ok_or_else(|| "這不是書籤檔".into())
}

fn push(list: &mut Vec<Bookmark>, address: &str, title: &str, folders: &[String]) {
    // Scripts and internal pages of the other browser are of no use here.
    let Ok(url) = Url::parse(address.trim()) else {
        return;
    };
    if !matches!(url.scheme(), "http" | "https") || url.password().is_some() {
        return;
    }
    let title = title.trim();
    list.push(Bookmark {
        title: if title.is_empty() {
            url.host_str().unwrap_or_default().into()
        } else {
            title.into()
        },
        url,
        folder: clean_folder(&folders.join(" / ")),
    });
}

/// The name of a folder as Wisp keeps it.
pub fn clean_folder(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    name.trim().chars().take(80).collect()
}

fn chromium(text: &str) -> Option<Vec<Bookmark>> {
    fn walk(node: &serde_json::Value, folders: &mut Vec<String>, list: &mut Vec<Bookmark>) {
        for child in node["children"].as_array().into_iter().flatten() {
            let name = child["name"].as_str().unwrap_or_default();
            if let Some(address) = child["url"].as_str() {
                push(list, address, name, folders);
            } else if folders.len() < 32 {
                folders.push(name.trim().into());
                walk(child, folders, list);
                folders.pop();
            }
        }
    }
    let file: serde_json::Value = serde_json::from_str(text).ok()?;
    let roots = file["roots"].as_object()?;
    let mut list = vec![];
    // The bar is what people see all the time. It needs no folder here.
    for (key, name) in [
        ("bookmark_bar", None),
        ("other", Some("其他書籤")),
        ("synced", Some("行動裝置書籤")),
    ] {
        if let Some(root) = roots.get(key) {
            let mut folders = name.map(String::from).into_iter().collect();
            walk(root, &mut folders, &mut list);
        }
    }
    Some(list)
}

/// The format has no closing tags for most elements, so only follow what matters.
fn html(text: &str) -> Vec<Bookmark> {
    let mut list = vec![];
    let mut folders: Vec<String> = vec![];
    // Whether each open list belongs to a named folder.
    let mut open: Vec<bool> = vec![];
    let mut heading: Option<(bool, String)> = None;
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        let Some(end) = tag_end(rest) else { break };
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        let name: String = tag
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '/')
            .collect::<String>()
            .to_ascii_lowercase();
        let content = |rest: &str| {
            let end = rest.find('<').unwrap_or(rest.len());
            decode(&rest[..end])
        };
        match name.as_str() {
            "h3" => {
                let bar = attribute(tag, "personal_toolbar_folder").is_some();
                heading = Some((bar, content(rest)));
            }
            "dl" => {
                let named = match heading.take() {
                    Some((false, name)) if !name.trim().is_empty() => {
                        folders.push(name.trim().into());
                        true
                    }
                    _ => false,
                };
                open.push(named);
            }
            "/dl" => {
                if open.pop() == Some(true) {
                    folders.pop();
                }
            }
            "a" => {
                if let Some(address) = attribute(tag, "href") {
                    push(&mut list, &address, &content(rest), &folders);
                }
            }
            _ => {}
        }
    }
    list
}

/// Where a tag ends, not counting what is quoted.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (None, '>') => return Some(i),
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if q == c => quote = None,
            _ => {}
        }
    }
    None
}

fn attribute(tag: &str, wanted: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(at) = rest.find('=') {
        let name = rest[..at].trim_end();
        let name = name.rsplit(char::is_whitespace).next().unwrap_or("");
        let value = rest[at + 1..].trim_start();
        let (value, after) = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split_once(q).unwrap_or((&value[1..], "")),
            _ => value.split_once(char::is_whitespace).unwrap_or((value, "")),
        };
        if name.eq_ignore_ascii_case(wanted) {
            return Some(decode(value));
        }
        rest = after;
    }
    None
}

fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest[1..].find(';').filter(|end| *end <= 8);
        let found = entity.and_then(|end| {
            let name = &rest[1..=end];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => number.parse(),
                    };
                    char::from_u32(code.ok()?)?
                }
            };
            Some((c, end + 2))
        });
        let (c, used) = found.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[used..];
    }
    out + rest
}

#[test]
fn other_browsers_bookmarks() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("Google/Chrome/User Data");
    for profile in ["Default", "Profile 2"] {
        std::fs::create_dir_all(data.join(profile)).unwrap();
    }
    std::fs::write(
        data.join("Local State"),
        r#"{"profile":{"info_cache":{"Default":{"name":"我"},"Profile 2":{"name":"公司"}}}}"#,
    )
    .unwrap();
    let file = r#"{"roots":{
        "bookmark_bar":{"children":[
            {"name":"One","type":"url","url":"https://one.test/"},
            {"name":"Work","type":"folder","children":[
                {"name":"Deep","type":"folder","children":[
                    {"name":"","type":"url","url":"https://two.test/a?b=1"}]},
                {"name":"js","type":"url","url":"javascript:alert(1)"}]}]},
        "other":{"children":[{"name":"Three","type":"url","url":"https://three.test/"}]},
        "synced":{"children":[]}}}"#;
    for profile in ["Default", "Profile 2"] {
        std::fs::write(data.join(profile).join("Bookmarks"), file).unwrap();
    }
    let found = sources_in(dir.path());
    let labels: Vec<_> = found.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, ["Chrome　我", "Chrome　公司"]);
    let short = |list: &[Bookmark]| -> Vec<String> {
        list.iter()
            .map(|b| format!("{}|{}|{}", b.folder, b.title, b.url))
            .collect()
    };
    assert_eq!(
        short(&read(&found[0].path).unwrap()),
        [
            "|One|https://one.test/",
            "Work / Deep|two.test|https://two.test/a?b=1",
            "其他書籤|Three|https://three.test/",
        ]
    );

    let page = "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<TITLE>Bookmarks</TITLE><H1>Bookmarks</H1>\n<DL><p>
        <DT><H3 ADD_DATE=\"1\" PERSONAL_TOOLBAR_FOLDER=\"true\">Bar</H3>\n<DL><p>
            <DT><A HREF=\"https://a.test/?x=1&amp;y=2\" ICON=\"data:image/png;base64,AA==\">A &lt;&#39;b&#x2764;&gt;</A>
            <DT><H3>測試</H3><DD>note<DL><p><DT><A HREF='https://b.test/'>B > C</A></DL><p>
            <DT><A HREF=\"https://c.test/\">C</A></DL><p>
        <DT><A HREF=\"place:sort=8\">Recent</A></DL>";
    let path = dir.path().join("bookmarks.html");
    std::fs::write(&path, page).unwrap();
    assert_eq!(
        short(&read(&path).unwrap()),
        [
            "|A <'b❤>|https://a.test/?x=1&y=2",
            "測試|B > C|https://b.test/",
            "|C|https://c.test/",
        ]
    );
    for bad in [
        "",
        "hello",
        "{}",
        "{\"roots\":1}",
        "<",
        "<dl",
        "<DL><a href=\"",
    ] {
        std::fs::write(&path, bad).unwrap();
        assert!(read(&path).map_or(true, |list| list.is_empty()), "{bad}");
    }
}
