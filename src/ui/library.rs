//! Bookmarks and history in the settings.
use super::{
    chrome_overlay::Action,
    glass::{Palette, strong},
    icons::{self, Icon},
    users::{button, note},
};
use crate::browser::{
    bookmarks::{self, Source, clean_folder},
    storage::{Bookmark, Storage, Visit},
};
use egui::{FontId, Id, Rect, Sense, Ui, pos2, vec2};
use std::collections::BTreeMap;
use std::path::PathBuf;
use url::Url;

/// What the user wants to change. The window carries it out.
pub enum Change {
    Add(Bookmark),
    Edit(Url, Bookmark),
    Delete(Url),
    RenameFolder(String, String),
    DeleteFolder(String),
    /// Bookmarks of another browser.
    Read(PathBuf),
    /// Bookmarks from a file that the user picks.
    Pick,
    Forget(Url),
    /// Everything that a search finds.
    ForgetFound(String),
    ForgetRecent(i64),
    ForgetAll,
}

/// How many visits are read at a time.
const PAGE: usize = 300;
const ROW: f32 = 40.;

struct Draft {
    old: Url,
    title: String,
    address: String,
    folder: String,
    error: &'static str,
}

#[derive(Clone, PartialEq)]
enum Ask {
    Rename(String, String),
    DeleteFolder(String, usize),
    Ranges,
    Found(String),
}

#[derive(Default)]
pub(crate) struct Library {
    search: String,
    draft: Option<Draft>,
    ask: Option<Ask>,
    open: Vec<String>,
    deleted: Option<Bookmark>,
    pub notice: String,
    pub busy: bool,
    sources: Option<Vec<Source>>,
    visits: Option<Vec<Visit>>,
    limit: usize,
}

/// Bookmarks without a folder first, then the folders in alphabetical order.
pub(super) fn arrange(list: &[Bookmark]) -> (Vec<&Bookmark>, BTreeMap<&str, Vec<&Bookmark>>) {
    let mut top = vec![];
    let mut folders = BTreeMap::<_, Vec<_>>::new();
    for b in list {
        if b.folder.is_empty() {
            top.push(b);
        } else {
            folders.entry(b.folder.as_str()).or_default().push(b);
        }
    }
    (top, folders)
}

/// The same address again, as people would type it.
fn address(text: &str) -> Option<Url> {
    let text = text.trim();
    let parse = |text: &str| {
        Url::parse(text)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
    };
    parse(text).or_else(|| (!text.contains("://")).then(|| parse(&format!("https://{text}")))?)
}

fn search(ui: &mut Ui, id: &str, text: &mut String, hint: &str) -> bool {
    ui.add(
        egui::TextEdit::singleline(text)
            .id(Id::unique(id))
            .hint_text(hint)
            .margin(vec2(10., 7.))
            .char_limit(100)
            .desired_width(ui.available_width().min(320.) - 20.),
    )
    .changed()
}

fn field(ui: &mut Ui, pal: &Palette, id: &str, label: &str, text: &mut String) {
    note(ui, pal, label);
    ui.add(
        egui::TextEdit::singleline(text)
            .id(Id::unique(id))
            .margin(vec2(10., 7.))
            .desired_width(ui.available_width().min(460.) - 20.),
    );
    ui.add_space(8.);
}

/// One line with icon buttons at its end. Returns whether the line and which button
/// was pressed.
struct Line<'a> {
    id: Id,
    icon: Icon,
    title: &'a str,
    note: &'a str,
    hint: &'a str,
    indent: f32,
}
impl Line<'_> {
    fn show(&self, ui: &mut Ui, pal: &Palette, tools: &[(Icon, &str)]) -> (bool, Option<usize>) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
        let end = r.right() - tools.len() as f32 * 34.;
        let main = Rect::from_min_max(r.min, pos2(end, r.max.y));
        let response = ui.interact(main, self.id, Sense::click());
        let over = ui.rect_contains_pointer(r);
        if over || response.has_focus() {
            ui.painter().rect_filled(r, 8, pal.hover);
        }
        let mut pressed = None;
        for (i, (icon, label)) in tools.iter().enumerate() {
            let at = pos2(end + 17. + i as f32 * 34., r.center().y);
            let place = Rect::from_center_size(at, vec2(32., 32.));
            let button = ui.interact(place, self.id.with(i), Sense::click());
            if pal.paint_button(ui, button.on_hover_text(*label), *icon, true, false) {
                pressed = Some(i);
            }
        }
        let at = main.left_center() + vec2(18. + self.indent, 0.);
        icons::draw(ui.painter(), at, self.icon, pal.muted, false);
        let left = at.x + 18.;
        let width = main.right() - 8. - left;
        // The title may use what the address leaves, but at least 60 percent.
        let split = if self.note.is_empty() { 1. } else { 0.6 };
        let title = Rect::from_min_max(pos2(left, r.top()), pos2(left + width * split, r.bottom()));
        pal.label(ui, title, self.title, 14., pal.ink);
        if split < 1. {
            let rest = Rect::from_min_max(
                pos2(title.right() + 10., r.top()),
                pos2(main.right() - 8., r.bottom()),
            );
            pal.label(ui, rest, self.note, 12.5, pal.muted);
        }
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        let response = if self.hint.is_empty() {
            response
        } else {
            response.on_hover_text(self.hint)
        };
        (response.clicked(), pressed)
    }
}

enum Item<'a> {
    Mark(&'a Bookmark, bool),
    Folder(&'a str, usize, bool),
}

impl Library {
    /// The lists may have changed elsewhere.
    pub fn refresh(&mut self) {
        self.visits = None;
        self.sources = None;
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn report(&mut self, notice: String) {
        self.busy = false;
        self.notice = notice;
        self.visits = None;
    }

    fn head(ui: &mut Ui, pal: &Palette, title: &str) {
        ui.add_space(30.);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::hover());
        pal.text(ui, r, title, strong(20.), pal.ink);
        ui.add_space(14.);
    }

    /// The question or form that is open. Returns whether it was answered.
    fn question(&mut self, ui: &mut Ui, pal: &Palette) -> Option<Change> {
        let mut ask = self.ask.take()?;
        let mut change = None;
        let mut open = true;
        match &mut ask {
            Ask::Rename(old, new) => {
                field(ui, pal, "folder-name", "資料夾名稱", new);
                ui.horizontal(|ui| {
                    open &= !button(ui, "cancel", "取消", true);
                    if button(ui, "folder-save", "儲存", !clean_folder(new).is_empty()) {
                        change = Some(Change::RenameFolder(old.clone(), clean_folder(new)));
                    }
                });
            }
            Ask::DeleteFolder(name, count) => {
                ui.label(format!("刪除「{name}」與其中 {count} 個書籤？無法復原。"));
                ui.horizontal(|ui| {
                    open &= !button(ui, "cancel", "取消", true);
                    if button(ui, "folder-delete", "確定刪除", true) {
                        change = Some(Change::DeleteFolder(name.clone()));
                    }
                });
            }
            Ask::Found(query) => {
                ui.label(format!("刪除所有符合「{query}」的紀錄？無法復原。"));
                ui.horizontal(|ui| {
                    open &= !button(ui, "cancel", "取消", true);
                    if button(ui, "found-delete", "確定刪除", true) {
                        change = Some(Change::ForgetFound(query.clone()));
                    }
                });
            }
            Ask::Ranges => {
                ui.label("要刪除哪一段時間的紀錄？無法復原。");
                ui.horizontal_wrapped(|ui| {
                    use chrono::Timelike;
                    let today = chrono::Local::now().num_seconds_from_midnight();
                    for (key, label, seconds) in [
                        ("last-hour", "最近一小時", 3600),
                        ("last-day", "今天", i64::from(today)),
                        ("last-week", "最近 7 天", 7 * 86400),
                    ] {
                        if button(ui, key, label, true) {
                            change = Some(Change::ForgetRecent(seconds));
                        }
                    }
                    if button(ui, "last-all", "全部", true) {
                        change = Some(Change::ForgetAll);
                    }
                    open &= !button(ui, "cancel", "取消", true);
                });
            }
        }
        if open && change.is_none() {
            self.ask = Some(ask);
        }
        ui.add_space(12.);
        change
    }

    fn form(&mut self, ui: &mut Ui, pal: &Palette, list: &[Bookmark]) -> Option<Change> {
        let draft = self.draft.as_mut()?;
        Self::head(ui, pal, "編輯書籤");
        field(ui, pal, "mark-title", "名稱", &mut draft.title);
        field(ui, pal, "mark-address", "網址", &mut draft.address);
        field(
            ui,
            pal,
            "mark-folder",
            "資料夾（可留空）",
            &mut draft.folder,
        );
        let folders = arrange(list).1;
        if !folders.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("mark-folders")
                .max_height(110.)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for name in folders.keys() {
                            let chosen = draft.folder == *name;
                            if ui.selectable_label(chosen, *name).clicked() {
                                draft.folder = (*name).to_owned();
                            }
                        }
                    });
                });
            ui.add_space(8.);
        }
        ui.label(draft.error);
        let mut change = None;
        let mut open = true;
        ui.horizontal(|ui| {
            open &= !button(ui, "cancel", "取消", true);
            if button(ui, "mark-save", "儲存", true) {
                if let Some(url) = address(&draft.address) {
                    let title = draft.title.trim();
                    let title = if title.is_empty() {
                        url.host_str().unwrap_or_default()
                    } else {
                        title
                    };
                    let new = Bookmark {
                        title: title.to_owned(),
                        folder: clean_folder(&draft.folder),
                        url,
                    };
                    change = Some(Change::Edit(draft.old.clone(), new));
                } else {
                    draft.error = "請輸入 HTTP 或 HTTPS 網址。";
                }
            }
        });
        if !open || change.is_some() {
            self.draft = None;
        }
        change
    }

    pub(super) fn bookmarks(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        list: &[Bookmark],
    ) -> Option<Action> {
        if self.draft.is_some() {
            return self.form(ui, pal, list).map(Action::Library);
        }
        Self::head(ui, pal, "書籤");
        let mut change = None;
        search(ui, "mark-search", &mut self.search, "搜尋書籤");
        ui.add_space(4.);
        let sources = self.sources.get_or_insert_with(bookmarks::sources);
        ui.horizontal_wrapped(|ui| {
            for (i, source) in sources.iter().enumerate() {
                let label = format!("從 {} 匯入", source.label);
                if button(ui, &format!("import-{i}"), &label, !self.busy) {
                    change = Some(Change::Read(source.path.clone()));
                }
            }
            if button(ui, "import-file", "從檔案匯入…", !self.busy) {
                change = Some(Change::Pick);
            }
        });
        self.busy |= change.is_some();
        ui.add_space(6.);
        change = change.or(self.question(ui, pal));
        if !self.notice.is_empty() {
            ui.horizontal(|ui| {
                note(ui, pal, &self.notice);
                if self.deleted.is_some() && button(ui, "mark-undo", "復原", true) {
                    change = self.deleted.take().map(Change::Add);
                }
            });
            ui.add_space(6.);
        }

        let query = self.search.trim().to_lowercase();
        let mut items = vec![];
        if query.is_empty() {
            let (top, folders) = arrange(list);
            items.extend(top.into_iter().map(|b| Item::Mark(b, false)));
            for (name, inside) in folders {
                let open = self.open.iter().any(|open| open == name);
                items.push(Item::Folder(name, inside.len(), open));
                if open {
                    items.extend(inside.into_iter().map(|b| Item::Mark(b, true)));
                }
            }
        } else {
            let found = list.iter().filter(|b| {
                [&b.title, &b.folder, b.url.as_str()]
                    .iter()
                    .any(|text: &&str| text.to_lowercase().contains(&query))
            });
            items.extend(found.map(|b| Item::Mark(b, false)));
        }
        if items.is_empty() {
            note(
                ui,
                pal,
                if query.is_empty() {
                    "還沒有書籤。在網頁上按 Ctrl + D 加入，或從其他瀏覽器匯入。"
                } else {
                    "找不到符合的書籤。"
                },
            );
        }
        let mut action = None;
        ui.spacing_mut().item_spacing.y = 0.;
        egui::ScrollArea::vertical()
            .id_salt(("marks", query.is_empty()))
            .auto_shrink([false, false])
            .show_rows(ui, ROW, items.len(), |ui, range| {
                for item in &items[range] {
                    match *item {
                        Item::Folder(name, count, open) => {
                            let line = Line {
                                id: Id::unique(("folder", name)),
                                icon: if open { Icon::Down } else { Icon::Folder },
                                title: name,
                                note: &format!("{count} 個書籤"),
                                hint: "",
                                indent: 0.,
                            };
                            let tools =
                                [(Icon::Edit, "重新命名資料夾"), (Icon::Trash, "刪除資料夾")];
                            let (clicked, tool) = line.show(ui, pal, &tools);
                            if clicked && open {
                                self.open.retain(|open| open != name);
                            } else if clicked {
                                self.open.push(name.to_owned());
                            }
                            match tool {
                                Some(0) => {
                                    self.ask = Some(Ask::Rename(name.into(), name.into()));
                                }
                                Some(_) => self.ask = Some(Ask::DeleteFolder(name.into(), count)),
                                None => {}
                            }
                        }
                        Item::Mark(b, inside) => {
                            let host = b.url.host_str().unwrap_or_default();
                            let line = Line {
                                id: Id::unique(("mark", b.url.as_str())),
                                icon: Icon::Star,
                                title: &b.title,
                                note: host,
                                hint: b.url.as_str(),
                                indent: if inside { 22. } else { 0. },
                            };
                            let tools = [(Icon::Edit, "編輯書籤"), (Icon::Trash, "刪除書籤")];
                            match line.show(ui, pal, &tools) {
                                (true, _) => action = Some(Action::OpenUrl(b.url.clone())),
                                (_, Some(0)) => {
                                    self.draft = Some(Draft {
                                        old: b.url.clone(),
                                        title: b.title.clone(),
                                        address: b.url.to_string(),
                                        folder: b.folder.clone(),
                                        error: "",
                                    });
                                }
                                (_, Some(_)) => {
                                    self.notice = format!("已刪除「{}」。", b.title);
                                    self.deleted = Some(b.clone());
                                    change = Some(Change::Delete(b.url.clone()));
                                }
                                _ => {}
                            }
                        }
                    }
                }
            });
        action.or(change.map(Action::Library))
    }

    pub(super) fn history(&mut self, ui: &mut Ui, pal: &Palette, db: &Storage) -> Option<Action> {
        Self::head(ui, pal, "歷史紀錄");
        let mut change = None;
        let changed = search(ui, "visit-search", &mut self.search, "搜尋標題或網址");
        if changed {
            self.visits = None;
            self.limit = PAGE;
            self.ask = None;
            self.notice.clear();
        }
        let query = self.search.trim().to_owned();
        ui.add_space(4.);
        if self.ask.is_none() {
            let any = self.visits.as_ref().is_some_and(|list| !list.is_empty());
            ui.horizontal(|ui| {
                if query.is_empty() {
                    if button(ui, "visits-clear", "刪除紀錄…", any) {
                        self.ask = Some(Ask::Ranges);
                    }
                } else if button(ui, "visits-found", "刪除搜尋結果…", any) {
                    self.ask = Some(Ask::Found(query.clone()));
                }
                note(ui, pal, &self.notice);
            });
            ui.add_space(6.);
        } else {
            change = self.question(ui, pal);
        }

        self.limit = self.limit.max(PAGE);
        let limit = self.limit;
        let visits = self.visits.get_or_insert_with(|| {
            db.history(&query, limit).unwrap_or_else(|e| {
                eprintln!("History: {e}");
                vec![]
            })
        });
        if visits.is_empty() {
            let text = if query.is_empty() {
                "還沒有瀏覽紀錄。"
            } else {
                "找不到符合的紀錄。"
            };
            note(ui, pal, text);
        }
        // The days are lines of their own.
        let mut items: Vec<Result<&Visit, &str>> = vec![];
        for (i, visit) in visits.iter().enumerate() {
            if i == 0 || visits[i - 1].day != visit.day {
                items.push(Err(&visit.day));
            }
            items.push(Ok(visit));
        }
        let today = chrono::Local::now().date_naive();
        let mut action = None;
        let mut more = false;
        ui.spacing_mut().item_spacing.y = 0.;
        egui::ScrollArea::vertical()
            .id_salt(("visits", query.is_empty()))
            .auto_shrink([false, false])
            .show_rows(ui, ROW, items.len(), |ui, range| {
                more = range.end == items.len() && visits.len() == limit;
                for item in &items[range] {
                    let visit = match item {
                        Ok(visit) => visit,
                        Err(day) => {
                            let size = vec2(ui.available_width(), ROW);
                            let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                            let name = if *day == today.to_string() {
                                format!("今天　{day}")
                            } else if today.pred_opt().is_some_and(|d| *day == d.to_string()) {
                                format!("昨天　{day}")
                            } else {
                                (*day).to_owned()
                            };
                            let r = Rect::from_min_max(r.min + vec2(4., 8.), r.max);
                            pal.text(ui, r, &name, FontId::proportional(13.), pal.muted);
                            continue;
                        }
                    };
                    let host = visit.url.host_str().unwrap_or_default();
                    let title = if visit.title.is_empty() {
                        host
                    } else {
                        &visit.title
                    };
                    let line = Line {
                        id: Id::unique(("visit", visit.url.as_str())),
                        icon: Icon::Globe,
                        title,
                        note: &format!("{}　{host}", visit.time),
                        hint: visit.url.as_str(),
                        indent: 0.,
                    };
                    match line.show(ui, pal, &[(Icon::Trash, "刪除這筆紀錄")]) {
                        (true, _) => action = Some(Action::OpenUrl(visit.url.clone())),
                        (_, Some(_)) => change = Some(Change::Forget(visit.url.clone())),
                        _ => {}
                    }
                }
            });
        if more {
            self.limit += PAGE;
            self.visits = None;
            ui.ctx().request_repaint();
        }
        action.or(change.map(Action::Library))
    }
}

#[test]
fn typed_addresses() {
    let is = |text: &str, url: &str| assert_eq!(address(text).unwrap().as_str(), url);
    is(" example.org/a ", "https://example.org/a");
    is("http://example.org", "http://example.org/");
    for bad in [
        "",
        "javascript:alert(1)",
        "file:///C:/a",
        "ftp://a.b",
        "a b",
    ] {
        assert!(address(bad).is_none(), "{bad}");
    }
}
