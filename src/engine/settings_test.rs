//! The settings page: every section draws, and its controls change what they name.
use super::login::Browser;
use super::*;
use crate::ui::layout::{Sidebar, Theme};
use egui::Id;

fn press(h: &mut ServoHost, id: Id) {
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
fn section(h: &mut ServoHost, i: usize) {
    press(h, Id::unique(("settings", i)));
}
fn setting(name: &str) -> Id {
    Id::unique(("setting", name))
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

    for i in 0..7 {
        section(h, i);
        capture_overlay(h, &format!("settings-{i}"));
    }

    section(h, 0);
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

    section(h, 1);
    press(h, Id::unique(("theme", 1usize)));
    assert_eq!(h.chrome.layout.theme, Theme::Light);
    for i in 0..5 {
        section(h, i);
        capture_overlay(h, &format!("settings-light-{i}"));
    }
    section(h, 1);
    press(h, setting("一般文字"));
    capture_overlay(h, "settings-fonts");
    press(h, Id::unique("回到上一層"));

    section(h, 2);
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

    section(h, 4);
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
    section(h, 3);
    capture_overlay(h, "settings-obsidian");

    // Small windows keep every control reachable.
    let _ = h.window.request_inner_size(LogicalSize::new(560, 520));
    b.wait("small", |h| {
        (h.context.size().width as f64 / h.window.scale_factor()).round() == 560.
    });
    let h = b.host();
    h.chrome.layout.theme = Theme::Light;
    section(h, 0);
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
