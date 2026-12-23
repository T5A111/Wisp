//! The settings page: every section draws, and its controls change what they name.
use super::login::Browser;
use super::*;
use crate::ui::layout::{Sidebar, Theme};
use egui::Id;

pub(super) fn press(h: &mut ServoHost, id: Id) {
    // The sidebar may still be moving.
    h.draw();
    std::thread::sleep(Duration::from_millis(190));
    h.draw();
    let at = h
        .chrome
        .gui
        .egui_ctx
        .read_response(id)
        .unwrap_or_else(|| panic!("nothing to press"))
        .interact_rect
        .center();
    click(h, at);
}
pub(super) fn section(h: &mut ServoHost, i: usize) {
    press(h, Id::unique(("settings", i)));
}
pub(super) fn setting(name: &str) -> Id {
    Id::unique(("setting", name))
}

pub(super) fn write(h: &mut ServoHost, field: &'static str, text: &str) {
    press(h, Id::unique(field));
    let input = h.chrome.gui.egui_winit.egui_input_mut();
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    input
        .events
        .push(key(egui::Key::A, egui::Modifiers::COMMAND));
    input.events.push(egui::Event::Text(text.into()));
    h.draw();
}
pub(super) fn exists(h: &ServoHost, id: Id) -> bool {
    h.chrome.gui.egui_ctx.read_response(id).is_some()
}

/// Press a button of the user pages.
pub(super) fn push(h: &mut ServoHost, key: &'static str) {
    press(h, Id::unique(("button", key)));
}

/// Users and backups. File dialogs are skipped, everything after them is real.
#[cfg(windows)]
#[test]
#[ignore = "requires a Windows desktop: users and backups"]
fn users_and_backups() {
    use crate::browser::{
        backup::{self, Outcome},
        storage::Storage,
        users,
    };
    use std::sync::Arc;
    let root = tempfile::tempdir().unwrap();
    // SAFETY: This test has a process of its own, and no other thread runs yet.
    unsafe { std::env::set_var("WISP_TEST_USERS", root.path()) };

    let mut b = Browser::open("data:text/html,<title>first</title>first");
    b.title("first");
    let h = b.host();
    let _ = h.window.request_inner_size(LogicalSize::new(1280, 800));
    b.wait("resize", |h| {
        (h.context.size().width as f64 / h.window.scale_factor()).round() == 1280.
    });
    let h = b.host();
    h.chrome.layout.theme = Theme::Dark;

    // The picture in the sidebar leads to the list and from there to the settings.
    press(h, Id::unique("user"));
    assert!(h.chrome.modal());
    capture_overlay(h, "users-list");
    h.action(Action::ManageUsers);
    assert!(!h.chrome.modal() && h.tabs.current().settings);

    // Rename the first user and create two others.
    press(h, Id::unique(("user", 0usize)));
    write(h, "user-name", "小明");
    press(h, Id::unique(("user-color", 1usize)));
    capture_overlay(h, "users-edit");
    push(h, "user-save");
    assert_eq!(
        (users::list()[0].name.as_str(), users::list()[0].color),
        ("小明", 1)
    );
    for name in ["工作", "家人"] {
        press(h, setting("新增使用者"));
        write(h, "user-name", name);
        push(h, "user-save");
    }
    let list = users::list();
    assert_eq!(list.len(), 3);
    assert!(users::title("x").contains("小明"));
    capture_overlay(h, "users-dark");
    // A name in use is refused, and the page stays.
    press(h, setting("新增使用者"));
    write(h, "user-name", "工作");
    push(h, "user-save");
    capture_overlay(h, "users-taken");
    assert_eq!(users::list().len(), 3);
    press(h, Id::unique("回到上一層"));

    // Deleting takes two clicks.
    press(h, Id::unique(("user", 2usize)).with(1usize));
    push(h, "user-remove");
    assert_eq!(users::list().len(), 3);
    capture_overlay(h, "users-delete");
    push(h, "user-delete");
    assert_eq!(users::list().len(), 2);
    assert!(!users::folder(&list[2].id).unwrap().exists());

    // Starting again shows this window. Another user gets a process of their own.
    assert!(matches!(users::claim(None).unwrap(), users::Claim::Ready));
    users::opened(&h.window);
    let proxy = h.delegate.waker.proxy.clone();
    crate::browser::inbox::listen(&h.tabs.runtime, proxy).unwrap();
    let count = h.tabs.items.len();
    let mut second = |id: &str| {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["second_start", "--ignored", "--nocapture"])
            .env("WISP_TEST_SECOND", id)
            .env("WISP_TEST_LINK", "http://link.localhost:9/")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        b.wait("second start", |_| child.try_wait().unwrap().is_some());
        let out = child.wait_with_output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(second(users::FIRST).contains("second default shown"));
    let other = &list[1].id;
    assert!(second(other).contains(&format!("second {other} ready")));
    // The link was opened here once, and not for the other user.
    let h = b.host();
    assert_eq!(h.tabs.items.len(), count + 1);
    assert_eq!(h.tabs.current().url.as_str(), "http://link.localhost:9/");
    h.action(Action::CloseTab(h.tabs.active));
    h.action(Action::Center);

    // Something to back up.
    let kept = Url::parse("https://kept.invalid/").unwrap();
    h.tabs.db.bookmark(&kept, "Kept", false).unwrap();
    h.tabs.db.visit(&kept, "Kept").unwrap();
    h.action(Action::Engine(2));
    h.action(Action::Delay(900));
    h.chrome.layout.theme = Theme::Light;
    section(h, 0);
    capture_overlay(h, "users-light");
    press(h, setting("匯出備份"));
    write(h, "backup-password", "long enough");
    write(h, "backup-again", "different");
    capture_overlay(h, "users-export");
    let look = h.chrome.layout.text();
    let data = backup::collect(&h.tabs.db, look, true, true).unwrap();
    assert_eq!(data.name, "小明");
    let path = root.path().join("test.wispbackup");
    backup::write(&path, &backup::seal(&data, "long enough").unwrap()).unwrap();
    h.backup(Outcome::Saved("test.wispbackup".into()));
    capture_overlay(h, "users-saved");
    let content = Arc::new(std::fs::read(&path).unwrap());

    // Changes made after the backup.
    h.action(Action::Engine(1));
    h.action(Action::Delay(60));
    h.tabs.db.bookmark(&kept, "", true).unwrap();
    let newer = Url::parse("https://newer.invalid/").unwrap();
    h.tabs.db.bookmark(&newer, "Newer", false).unwrap();
    h.chrome.layout.theme = Theme::Dark;

    // A wrong password changes nothing and can be corrected.
    press(h, setting("從備份還原"));
    h.backup(Outcome::Chosen("test.wispbackup".into(), content));
    write(h, "backup-password", "wrong password");
    push(h, "backup-here");
    capture_overlay(h, "users-busy");
    b.wait("wrong password", |h| !h.chrome.settings.busy());
    let h = b.host();
    capture_overlay(h, "users-wrong");
    assert_eq!(h.chrome.engine, 1);
    write(h, "backup-password", "long enough");
    push(h, "backup-here");
    b.wait("restored", |h| h.chrome.engine == 2);
    let h = b.host();
    capture_overlay(h, "users-restored");
    assert_eq!(h.tabs.delay.as_secs(), 900);
    assert!(h.chrome.layout.theme == Theme::Light);
    let marks: Vec<_> = h.chrome.bookmarks.iter().map(|b| b.url.clone()).collect();
    assert!(marks.contains(&kept) && marks.contains(&newer));
    assert!(!exists(h, Id::unique("backup-password")));

    // The same file as a new user, which gets a free name.
    let content = Arc::new(std::fs::read(&path).unwrap());
    press(h, setting("從備份還原"));
    h.backup(Outcome::Chosen("test.wispbackup".into(), content));
    write(h, "backup-password", "long enough");
    push(h, "backup-new");
    b.wait("new user", |_| users::list().len() == 3);
    let user = users::list().pop().unwrap();
    assert_eq!((user.name.as_str(), user.color), ("小明 2", 1));
    let folder = users::folder(&user.id).unwrap();
    let db = Storage::at(&folder).unwrap();
    assert_eq!(db.option("engine"), Some(2));
    let list = db.list(false).unwrap();
    assert!(list.iter().any(|(u, _)| u == &kept) && !list.iter().any(|(u, _)| u == &newer));
    assert!(folder.join("appearance.txt").exists());

    // Small windows keep every control reachable.
    let _ = b
        .host()
        .window
        .request_inner_size(LogicalSize::new(560, 520));
    b.wait("small", |h| {
        (h.context.size().width as f64 / h.window.scale_factor()).round() == 560.
    });
    let h = b.host();
    section(h, 0);
    capture_overlay(h, "users-small");
    press(h, setting("匯出備份"));
    capture_overlay(h, "users-small-export");
    h.action(Action::Menu(egui::pos2(9., 41.)));
    capture_overlay(h, "users-menu");
}

#[test]
#[ignore = "requires a Windows desktop: the settings page"]
fn settings_page() {
    let mut b = Browser::open("data:text/html,<title>first</title>first");
    b.title("first");
    let h = b.host();
    let _ = h.window.request_inner_size(LogicalSize::new(1280, 800));
    b.wait("resize", |h| {
        (h.context.size().width as f64 / h.window.scale_factor()).round() == 1280.
    });
    let h = b.host();
    h.chrome.layout.theme = Theme::Dark;
    let first = h.tabs.active;
    h.action(Action::Center);
    let page = h.tabs.active;
    assert!(page != first && h.tabs.current().home && h.tabs.current().settings);
    assert_eq!(h.tabs.current().title, "設定");
    assert!(!h.over_page() && !h.chrome.modal() && !h.chrome.editing);

    // Asking again shows the same tab.
    h.action(Action::Select(first));
    h.action(Action::Center);
    assert_eq!((h.tabs.active, h.tabs.items.len()), (page, 2));

    for i in 0..10 {
        section(h, i);
        capture_overlay(h, &format!("settings-{i}"));
    }

    section(h, 1);
    press(h, setting("搜尋引擎").with(1usize));
    assert_eq!(h.chrome.engine, 1);
    assert_eq!(h.tabs.db.option("engine"), Some(1));
    let before = h.chrome.layout.spotlight;
    press(h, setting("浮動搜尋框"));
    assert_ne!(h.chrome.layout.spotlight, before);
    press(h, setting("側邊欄").with(1usize));
    assert_eq!(h.chrome.layout.sidebar, Sidebar::Rail);
    capture_overlay(h, "settings-rail");
    press(h, setting("側邊欄").with(2usize));
    capture_overlay(h, "settings-auto");
    press(h, setting("側邊欄").with(0usize));
    press(h, setting("頁籤位置").with(1usize));
    assert!(h.chrome.layout.horizontal);
    capture_overlay(h, "settings-horizontal");
    press(h, setting("頁籤位置").with(0usize));
    assert!(!h.chrome.layout.horizontal);

    section(h, 2);
    press(h, Id::unique(("theme", 1usize)));
    assert_eq!(h.chrome.layout.theme, Theme::Light);
    for i in 0..6 {
        section(h, i);
        capture_overlay(h, &format!("settings-light-{i}"));
    }
    section(h, 2);
    press(h, setting("一般文字"));
    capture_overlay(h, "settings-fonts");
    press(h, Id::unique("回到上一層"));

    section(h, 5);
    let known = h.tabs.db.list(true).unwrap().len();
    h.tabs
        .db
        .visit(&Url::parse("https://example.org/").unwrap(), "Example")
        .unwrap();
    press(h, setting("清除瀏覽紀錄"));
    assert_eq!(h.tabs.db.list(true).unwrap().len(), known + 1);
    press(h, setting("清除瀏覽紀錄"));
    assert!(h.tabs.db.list(true).unwrap().is_empty());
    h.action(Action::AllowAds("example.org".into()));
    assert_eq!(h.tabs.db.text_option("allow-ads").unwrap(), "example.org");
    press(h, setting("允許清單"));
    capture_overlay(h, "settings-allowed");
    h.action(Action::AllowAds("example.org".into()));
    assert!(h.tabs.filter.sites().is_empty());
    press(h, Id::unique("回到上一層"));
    press(h, setting("網站資料"));
    capture_overlay(h, "settings-data");

    section(h, 7);
    press(h, setting("閒置多久後休眠").with(2usize));
    assert_eq!(h.tabs.delay.as_secs(), 900);

    for (action, name) in [
        (Action::Downloads, "sheet-downloads"),
        (Action::History, "sheet-history"),
    ] {
        h.action(action);
        capture_overlay(h, name);
        h.action(Action::Dismiss);
    }
    #[cfg(windows)]
    {
        let site = Url::parse("https://wisp-test.invalid/").unwrap();
        let site = crate::browser::credentials::Site::from_url(&site).unwrap();
        h.action(Action::Passwords(site));
        capture_overlay(h, "sheet-passwords");
        assert!(h.chrome.managing_passwords());
        h.action(Action::Dismiss);
    }

    // Search across sections.
    press(h, Id::unique("settings-search"));
    let input = h.chrome.gui.egui_winit.egui_input_mut();
    input.events.push(egui::Event::Text("字型".into()));
    h.draw();
    capture_overlay(h, "settings-search");
    assert!(
        h.chrome
            .gui
            .egui_ctx
            .read_response(setting("一般文字"))
            .is_some()
    );
    h.chrome.layout.theme = Theme::Obsidian;
    section(h, 6);
    capture_overlay(h, "settings-obsidian");

    // Small windows keep every control reachable.
    let _ = h.window.request_inner_size(LogicalSize::new(560, 520));
    b.wait("small", |h| {
        (h.context.size().width as f64 / h.window.scale_factor()).round() == 560.
    });
    let h = b.host();
    h.chrome.layout.theme = Theme::Light;
    section(h, 1);
    capture_overlay(h, "settings-small");
    h.action(Action::Switch);
    capture_overlay(h, "settings-small-horizontal");
    h.action(Action::Switch);

    // Closing and restoring keeps it a settings page; a web address turns it into a page.
    h.action(Action::CloseTab(page));
    assert_eq!(h.tabs.active, first);
    h.action(Action::Undo);
    assert!(h.tabs.current().settings);
    h.action(Action::Go(
        Url::parse("data:text/html,<title>second</title>").unwrap(),
    ));
    b.title("second");
    let tab = b.host().tabs.current();
    assert!(!tab.settings && !tab.home);
}

/// The page of the synchronization, with a real worker and folder.
#[cfg(windows)]
#[test]
#[ignore = "requires a Windows desktop: synchronization"]
fn sync_page() {
    use crate::browser::sync::Report;
    let root = tempfile::tempdir().unwrap();
    let cloud = tempfile::tempdir().unwrap();
    // SAFETY: This test has a process of its own, and no other thread runs yet.
    unsafe {
        std::env::set_var("WISP_TEST_USERS", root.path());
        std::env::set_var("WISP_TEST_DB_11B", root.path().join("browser.sqlite3"));
    }
    let mut b = Browser::open("data:text/html,<title>first</title>first");
    b.title("first");
    let h = b.host();
    h.action(Action::ManageUsers);
    press(h, setting("雲端資料夾同步"));
    capture_overlay(h, "sync-off");
    let folder = crate::browser::sync::place(cloud.path());
    h.synced(Report::Folder(folder.clone(), false));
    write(h, "backup-password", "long enough");
    write(h, "backup-again", "long enough");
    push(h, "sync-start");
    b.wait("joined", |h| {
        h.chrome.settings.sync.last.is_some() && !h.chrome.settings.busy()
    });
    let h = b.host();
    capture_overlay(h, "sync-on");
    assert_eq!(folder.read_dir().unwrap().count(), 1);
    push(h, "sync-stop");
    b.wait("left", |h| h.chrome.settings.sync.folder.is_none());
    capture_overlay(b.host(), "sync-left");
    assert_eq!(folder.read_dir().unwrap().count(), 1);
}
