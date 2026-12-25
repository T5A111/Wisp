//! The settings page. It is a tab of its own and lists only choices that Wisp has.
use super::{
    chrome_overlay::Action,
    glass::{Palette, strong},
    icons::{self, Icon},
    layout::{Layout, Sidebar, Theme},
    library::Library,
    tools::{self, FontPanel, SitePanel},
    users::{Form, Page, avatar},
};
use crate::browser::{
    storage::Bookmark,
    tab_manager::Tabs,
    users::{self, User},
};
use crate::engine::dark;
use egui::{Color32 as Color, FontId, Id, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

const SECTIONS: [(Icon, &str); 10] = [
    (Icon::Profile, "使用者"),
    (Icon::Sliders, "一般"),
    (Icon::Palette, "外觀"),
    (Icon::Star, "書籤"),
    (Icon::History, "歷史紀錄"),
    (Icon::Shield, "隱私與安全"),
    (Icon::Key, "密碼"),
    (Icon::Play, "影音與效能"),
    (Icon::Keyboard, "快捷鍵"),
    (Icon::Info, "關於"),
];
pub const BOOKMARKS: usize = 3;
pub const HISTORY: usize = 4;
const PASSWORDS: usize = 6;
const SLEEP: [u64; 4] = [1, 5, 15, 30];
const SHORTCUTS: [(&str, &[(&str, &str)]); 3] = [
    (
        "分頁",
        &[
            ("開新分頁", "Ctrl + T"),
            ("關閉分頁", "Ctrl + W"),
            ("復原關閉的分頁", "Ctrl + Shift + T"),
            ("下一個分頁", "Ctrl + Tab"),
            ("將分頁靜音", "Ctrl + Shift + M"),
            ("切換工作空間", "Ctrl + Shift + S"),
            ("開啟無痕視窗", "Ctrl + Shift + N"),
        ],
    ),
    (
        "網頁",
        &[
            ("搜尋或輸入網址", "Ctrl + L"),
            ("快速搜尋", "Ctrl + K"),
            ("在頁面中尋找", "Ctrl + F"),
            ("重新整理", "Ctrl + R"),
            ("加入或移除書籤", "Ctrl + D"),
            ("管理書籤", "Ctrl + Shift + O"),
            ("放大、縮小、重設", "Ctrl + ＋ / − / 0"),
            ("列印", "Ctrl + P"),
        ],
    ),
    (
        "視窗",
        &[
            ("歷史紀錄", "Ctrl + H"),
            ("下載管理", "Ctrl + J"),
            ("設定", "Ctrl + ,"),
            ("收合側邊欄", "Ctrl + Shift + B"),
            ("切換頁籤位置", "Ctrl + Shift + L"),
            ("沉浸模式", "Ctrl + Shift + F"),
            ("全螢幕", "F11"),
        ],
    ),
];

#[derive(Clone, Copy, PartialEq)]
enum Sub {
    Font(bool),
    Allowed,
    Scripts,
    Permissions,
    Data,
    User(Page),
}

#[derive(Clone, Copy, PartialEq)]
enum Key {
    Startup,
    Default,
    Section(usize),
    Folder,
    Engine,
    Spotlight,
    Position,
    Sidebar,
    Downloads,
    Icons,
    Dark,
    Font(bool),
    Everywhere,
    Rules,
    Update,
    Automatic,
    Licenses,
    Reports,
    Block,
    Isolate,
    IsolateNow,
    Allowed,
    Scripts,
    TranslateTo,
    TranslateData,
    Permissions,
    Data,
    Clear,
    Private,
    Saved(usize),
    Sleep,
    Drm,
    User(usize),
    NewUser,
    Export,
    Import,
    Sync,
    Nothing,
}

enum Control {
    Switch(bool),
    Choice(Vec<String>, Option<usize>),
    Button(String),
    Text(String),
}

struct Row {
    key: Key,
    title: String,
    detail: String,
    control: Control,
    enabled: bool,
}

struct Group {
    title: &'static str,
    themes: bool,
    rows: Vec<Row>,
}

fn row(key: Key, title: &str, detail: &str, control: Control) -> Row {
    Row {
        key,
        title: title.into(),
        detail: detail.into(),
        control,
        enabled: true,
    }
}
fn choice(names: &[&str], chosen: Option<usize>) -> Control {
    Control::Choice(names.iter().map(ToString::to_string).collect(), chosen)
}
fn button(name: &str) -> Control {
    Control::Button(name.into())
}

#[cfg(windows)]
fn translation(tabs: &Tabs, models: u64) -> Vec<Row> {
    let targets = crate::engine::translate::TARGETS.map(|(_, name)| name);
    let chosen = tabs.db.option("translate-to").unwrap_or(0) as usize;
    let mut rows = vec![row(
        Key::TranslateTo,
        "將網頁翻譯成",
        "從 Wisp 選單選擇「翻譯此網頁」。網頁內容只在這台電腦處理",
        choice(&targets, Some(chosen)),
    )];
    if models > 0 {
        rows.push(row(
            Key::TranslateData,
            "翻譯資料",
            "第一次翻譯某種語言時從 Mozilla 下載",
            button(&format!("刪除　{} MB", models.div_ceil(1_000_000))),
        ));
    }
    rows
}
#[cfg(not(windows))]
fn translation(_: &Tabs, _: u64) -> Vec<Row> {
    vec![]
}

#[cfg(windows)]
fn isolation(tabs: &Tabs) -> Vec<Row> {
    let wanted = crate::engine::sandbox::wanted(&tabs.db);
    let mut rows = vec![Row {
        enabled: !crate::browser::private::on(),
        ..row(
            Key::Isolate,
            "在沙箱中執行網頁",
            "惡意網頁較難接觸你的檔案，每頁多用約 6 MB 記憶體",
            Control::Switch(wanted),
        )
    }];
    if wanted != crate::engine::sandbox::on() {
        rows.push(row(
            Key::IsolateNow,
            "重新啟動後生效",
            "目前的分頁會重新開啟",
            button("立即重新啟動"),
        ));
    }
    rows
}

#[derive(Default)]
pub(crate) struct Settings {
    section: usize,
    query: String,
    sub: Option<Sub>,
    /// Clearing the history takes a second click.
    clearing: bool,
    pub cleared: bool,
    pub site_data: SitePanel,
    fonts: FontPanel,
    #[cfg(windows)]
    saved: Option<Vec<(crate::browser::credentials::Site, String)>>,
    address: String,
    address_error: bool,
    pub users: Vec<User>,
    form: Form,
    pub library: Library,
    pub scripts: crate::browser::scripts::Scripts,
    /// How much the models of the translation take.
    models: u64,
    /// Why the ad rules could not be fetched.
    pub rules: Option<String>,
    #[cfg(windows)]
    pub updates: Option<crate::browser::updates::Updates>,
    #[cfg(windows)]
    pub sync: crate::browser::sync::Status,
}

impl Settings {
    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.form.busy
    }
    pub fn load_users(&mut self) {
        self.users = users::list();
    }
    /// The user of this window.
    pub fn user(&self) -> User {
        let mut list = self.users.iter();
        list.find(|u| u.id == users::current())
            .cloned()
            .unwrap_or_else(|| User {
                id: users::current().into(),
                name: "Wisp".into(),
                color: 0,
            })
    }
    fn enter(&mut self, page: Page) -> Option<Action> {
        self.form = Form::new(page, &self.users);
        self.sub = Some(Sub::User(page));
        None
    }
    /// The result of something that was started on one of the user pages.
    pub fn report(&mut self, ctx: &egui::Context, done: bool, notice: String) {
        if done {
            // Passwords are not needed any longer.
            Form::forget(ctx);
            self.form = Form::default();
            if matches!(self.sub, Some(Sub::User(_))) {
                self.sub = None;
            }
        }
        self.form.busy = false;
        self.form.notice = notice;
        self.load_users();
    }
    pub fn chosen(&mut self, name: String, content: std::sync::Arc<Vec<u8>>) {
        if self.sub == Some(Sub::User(Page::Import)) {
            self.form.chosen(name, content);
        }
    }
    #[cfg(windows)]
    pub fn synced_folder(&mut self, folder: std::path::PathBuf, used: bool) {
        self.form.busy = false;
        if self.sub == Some(Sub::User(Page::Sync)) {
            self.form.place(folder, used);
        }
    }
    /// The answer to something the user asked for. The page stays.
    #[cfg(windows)]
    pub fn synced(&mut self, ctx: &egui::Context, done: Result<(), String>) {
        if self.sub != Some(Sub::User(Page::Sync)) {
            return;
        }
        match done {
            Ok(()) => {
                Form::forget(ctx);
                self.form = Form::new(Page::Sync, &[]);
            }
            Err(e) => {
                self.form.busy = false;
                self.form.notice = e;
            }
        }
    }
    #[cfg(windows)]
    fn sync_row(&self) -> Row {
        let (detail, label) = match &self.sync {
            s if s.folder.is_none() => (
                "用你自己的雲端硬碟，讓多台電腦的設定與書籤保持一致".into(),
                "設定…",
            ),
            s => match (&s.error, s.last) {
                (Some(e), _) => (e.clone(), "管理…"),
                (None, Some(at)) => (format!("上次同步：{}", super::users::moment(at)), "管理…"),
                (None, None) => ("已開啟".into(), "管理…"),
            },
        };
        row(Key::Sync, "雲端資料夾同步", &detail, button(label))
    }
    fn people(&self) -> Vec<Group> {
        let group = |title, rows| Group {
            title,
            themes: false,
            rows,
        };
        if crate::browser::private::on() {
            let text = Control::Text("請在一般視窗中管理".into());
            return vec![group(
                "使用者",
                vec![row(Key::Nothing, "使用者與備份", "", text)],
            )];
        }
        let (mut own, mut others) = (vec![], vec![]);
        for (i, user) in self.users.iter().enumerate() {
            if user.id == users::current() {
                own.push(row(Key::User(i), &user.name, "這個視窗", button("編輯")));
            } else {
                let both = choice(&["開啟", "管理"], None);
                others.push(row(Key::User(i), &user.name, "", both));
            }
        }
        others.push(row(
            Key::NewUser,
            "新增使用者",
            "有自己的設定、書籤、密碼與登入狀態",
            button("新增…"),
        ));
        vec![
            group("目前的使用者", own),
            group("其他使用者", others),
            #[cfg(windows)]
            group("同步", vec![self.sync_row()]),
            group(
                "備份",
                vec![
                    row(
                        Key::Export,
                        "匯出備份",
                        "把設定、書籤與紀錄存成一個加密檔案",
                        button("匯出…"),
                    ),
                    row(
                        Key::Import,
                        "從備份還原",
                        "換電腦或重裝後取回資料",
                        button("還原…"),
                    ),
                ],
            ),
        ]
    }

    /// What the page shows may have changed elsewhere.
    pub fn refresh(&mut self) {
        self.load_users();
        self.library.refresh();
        #[cfg(windows)]
        {
            self.saved = None;
            self.models = crate::engine::translate::stored();
        }
    }

    pub fn open(&mut self, section: usize, ctx: &egui::Context) {
        self.library.reset();
        Form::forget(ctx);
        self.form = Form::default();
        self.section = section;
        self.sub = None;
        self.query.clear();
        self.clearing = false;
        self.cleared = false;
        self.address.clear();
        self.address_error = false;
        self.refresh();
    }

    /// Right at the page about scripts, where one waits for a decision.
    pub fn show_scripts(&mut self, ctx: &egui::Context) {
        self.open(1, ctx);
        self.sub = Some(Sub::Scripts);
    }

    fn groups(&self, section: usize, tabs: &Tabs, layout: &Layout, engine: usize) -> Vec<Group> {
        let group = |title, rows| Group {
            title,
            themes: false,
            rows,
        };
        match section {
            0 => self.people(),
            1 => {
                let sidebar = Row {
                    enabled: !layout.horizontal,
                    ..row(
                        Key::Sidebar,
                        "側邊欄",
                        "頁籤在左側時的顯示方式",
                        choice(
                            &["固定", "只留圖示", "自動隱藏"],
                            Some(match layout.sidebar {
                                Sidebar::Open => 0,
                                Sidebar::Rail => 1,
                                Sidebar::Auto => 2,
                            }),
                        ),
                    )
                };
                #[cfg(windows)]
                let default = crate::browser::default_app::active();
                #[cfg(not(windows))]
                let default = false;
                let place = tabs.downloads.place().unwrap_or_default();
                let resume = tabs.db.option("startup") == Some(1);
                vec![
                    group(
                        "啟動",
                        vec![
                            row(
                                Key::Startup,
                                "啟動時",
                                "接續時，背景分頁先休眠，點選後才載入",
                                choice(&["開新分頁", "接續上次的分頁"], Some(usize::from(resume))),
                            ),
                            row(
                                Key::Default,
                                "預設瀏覽器",
                                if default {
                                    "其他程式的連結會在 Wisp 開啟"
                                } else {
                                    "在 Windows 設定中選擇 Wisp 後生效"
                                },
                                if default {
                                    Control::Text("使用中".into())
                                } else {
                                    button("設為預設…")
                                },
                            ),
                        ],
                    ),
                    group(
                        "搜尋與網址列",
                        vec![
                            row(
                                Key::Engine,
                                "搜尋引擎",
                                "在網址列輸入文字時使用",
                                choice(&["DuckDuckGo", "Google", "Bing"], Some(engine)),
                            ),
                            row(
                                Key::Spotlight,
                                "浮動搜尋框",
                                "按 Ctrl + L 時在畫面中央開啟",
                                Control::Switch(layout.spotlight),
                            ),
                        ],
                    ),
                    group(
                        "頁籤",
                        vec![
                            row(
                                Key::Position,
                                "頁籤位置",
                                "顯示在側邊欄，或視窗頂端",
                                choice(&["左側", "上方"], Some(usize::from(layout.horizontal))),
                            ),
                            sidebar,
                        ],
                    ),
                    group(
                        "擴充",
                        vec![row(
                            Key::Scripts,
                            "使用者腳本",
                            "從 Greasy Fork 等網站開啟 .user.js 即可安裝",
                            button(&match self.scripts.list.len() {
                                0 => "管理".to_owned(),
                                n => format!("管理　{n}"),
                            }),
                        )],
                    ),
                    group("翻譯", translation(tabs, self.models)),
                    group(
                        "下載",
                        vec![
                            row(
                                Key::Folder,
                                "存放位置",
                                &place.display().to_string(),
                                choice(&["變更…", "開啟", "預設"], None),
                            ),
                            row(
                                Key::Downloads,
                                "下載管理",
                                "暫停、繼續或取消這次的下載",
                                button("開啟"),
                            ),
                        ],
                    ),
                ]
            }
            2 => {
                let fonts = fonts::user_fonts();
                let name = |name: &str| if name.is_empty() { "自動" } else { name }.to_owned();
                vec![
                    Group {
                        title: "主題",
                        themes: true,
                        rows: vec![],
                    },
                    group(
                        "介面",
                        vec![row(
                            Key::Icons,
                            "網站圖示保留原色",
                            "關閉後圖示改為單色",
                            Control::Switch(layout.color_icons),
                        )],
                    ),
                    group(
                        "網頁",
                        vec![row(
                            Key::Dark,
                            "使用深色主題時的網頁",
                            "全部深色時，可從 Wisp 選單讓個別網站維持原色",
                            choice(
                                &["維持淺色", "由網站決定", "全部深色"],
                                Some(dark::mode(&tabs.db) as usize),
                            ),
                        )],
                    ),
                    group(
                        "網頁字型",
                        vec![
                            row(
                                Key::Font(false),
                                "一般文字",
                                "網頁內文使用的字型",
                                Control::Button(name(&fonts.text)),
                            ),
                            row(
                                Key::Font(true),
                                "等寬文字",
                                "程式碼使用的字型",
                                Control::Button(name(&fonts.monospace)),
                            ),
                            row(
                                Key::Everywhere,
                                "也取代網站指定的字型",
                                "圖示字型除外。已開啟的頁面重新整理後套用",
                                Control::Switch(fonts.everywhere),
                            ),
                        ],
                    ),
                ]
            }
            BOOKMARKS => {
                let detail = "整理書籤，或從其他瀏覽器匯入";
                let open = button("開啟");
                vec![group(
                    "書籤",
                    vec![row(Key::Section(section), "管理書籤", detail, open)],
                )]
            }
            HISTORY => {
                let detail = "搜尋或刪除一部分紀錄";
                let open = button("開啟");
                vec![group(
                    "歷史紀錄",
                    vec![row(Key::Section(section), "管理歷史紀錄", detail, open)],
                )]
            }
            5 => {
                let filter = &tabs.filter;
                let allowed = filter.sites().len();
                let known = tabs.permissions.list().len();
                let count = |n: usize| {
                    if n == 0 {
                        "管理".into()
                    } else {
                        format!("管理　{n}")
                    }
                };
                vec![
                    group(
                        "廣告",
                        vec![
                            Row {
                                enabled: filter.easylist.get(),
                                ..row(
                                    Key::Block,
                                    "攔截廣告",
                                    if filter.easylist.get() {
                                        "使用 EasyList 規則"
                                    } else {
                                        "尚未安裝 EasyList 規則"
                                    },
                                    Control::Switch(filter.enabled.get()),
                                )
                            },
                            self.rules_row(),
                            row(
                                Key::Allowed,
                                "允許清單",
                                "不攔截廣告的網站",
                                Control::Button(count(allowed)),
                            ),
                        ],
                    ),
                    group(
                        "網站",
                        vec![
                            row(
                                Key::Permissions,
                                "網站權限",
                                "位置、通知與讀取剪貼簿",
                                Control::Button(count(known)),
                            ),
                            row(
                                Key::Data,
                                "網站資料",
                                "Cookie、快取與網站儲存的內容",
                                button("管理"),
                            ),
                        ],
                    ),
                    #[cfg(windows)]
                    group("網頁隔離", isolation(tabs)),
                    group(
                        "瀏覽紀錄",
                        vec![
                            row(
                                Key::Clear,
                                "清除瀏覽紀錄",
                                if self.cleared {
                                    "已清除"
                                } else if self.clearing {
                                    "全部紀錄都會刪除，無法復原"
                                } else {
                                    "書籤與密碼會保留"
                                },
                                button(if self.clearing {
                                    "確定清除"
                                } else {
                                    "清除…"
                                }),
                            ),
                            row(
                                Key::Private,
                                "無痕視窗",
                                "關閉後不留下紀錄與登入狀態",
                                button("開啟"),
                            ),
                        ],
                    ),
                ]
            }
            PASSWORDS => {
                #[cfg(windows)]
                let rows: Vec<Row> = self
                    .saved
                    .iter()
                    .flatten()
                    .enumerate()
                    .map(|(i, (site, user))| row(Key::Saved(i), site.label(), user, button("管理")))
                    .collect();
                #[cfg(not(windows))]
                let rows = vec![];
                vec![group("已儲存的密碼", rows)]
            }
            7 => {
                let minutes = SLEEP.map(|m| format!("{m} 分鐘"));
                let mut groups = vec![group(
                    "分頁休眠",
                    vec![row(
                        Key::Sleep,
                        "閒置多久後休眠",
                        "休眠的分頁會釋放記憶體，點選後恢復",
                        Control::Choice(
                            minutes.to_vec(),
                            SLEEP.iter().position(|m| tabs.delay.as_secs() == m * 60),
                        ),
                    )],
                )];
                if cfg!(windows) {
                    groups.push(group(
                        "受保護的影片",
                        vec![row(
                            Key::Drm,
                            "使用系統元件播放",
                            "只用於需要授權的影音網站",
                            Control::Switch(tabs.drm.get()),
                        )],
                    ));
                }
                groups
            }
            8 => SHORTCUTS
                .iter()
                .map(|(title, keys)| {
                    group(
                        title,
                        keys.iter()
                            .map(|(name, keys)| {
                                row(Key::Nothing, name, "", Control::Text((*keys).into()))
                            })
                            .collect(),
                    )
                })
                .collect(),
            _ => vec![group(
                "Wisp",
                vec![
                    row(
                        Key::Nothing,
                        "版本",
                        "",
                        Control::Text(crate::browser::install::version().into()),
                    ),
                    self.update_row(),
                    self.automatic_row(),
                    Row {
                        enabled: crate::browser::install::licenses().is_some(),
                        ..row(
                            Key::Licenses,
                            "授權條款",
                            "Wisp 使用的開放原始碼元件",
                            button("開啟"),
                        )
                    },
                    Row {
                        enabled: crate::engine::report::folder().is_some_and(|f| f.is_dir()),
                        ..row(
                            Key::Reports,
                            "網站問題回報",
                            "從主選單建立，只存在這台電腦，不會傳送",
                            button("開啟"),
                        )
                    },
                    row(Key::Nothing, "網頁引擎", "", Control::Text("Servo".into())),
                    row(
                        Key::Nothing,
                        "開啟中的分頁",
                        "",
                        Control::Text(tabs.items.len().to_string()),
                    ),
                ],
            )],
        }
    }

    #[cfg(not(windows))]
    fn rules_row(&self) -> Row {
        row(Key::Nothing, "廣告規則", "", Control::Text(String::new()))
    }
    #[cfg(not(windows))]
    fn update_row(&self) -> Row {
        row(Key::Nothing, "更新", "", Control::Text(String::new()))
    }
    #[cfg(not(windows))]
    fn automatic_row(&self) -> Row {
        row(Key::Nothing, "自動更新", "", Control::Text(String::new()))
    }
    #[cfg(windows)]
    fn rules_row(&self) -> Row {
        let busy = self
            .updates
            .as_ref()
            .is_some_and(|u| u.rules.load(std::sync::atomic::Ordering::Relaxed));
        let age = crate::engine::net_interceptor::rules_age();
        let days = age
            .filter(|age| *age != std::time::Duration::MAX)
            .map(|age| age.as_secs() / 86400);
        let detail = match (&self.rules, days) {
            (Some(problem), _) => problem.clone(),
            (None, None) => "尚未下載".into(),
            (None, Some(0)) => "今天已更新，之後每 4 天更新一次".into(),
            (None, Some(days)) => format!("{days} 天前更新，每 4 天更新一次"),
        };
        let control = if busy {
            Control::Text("正在下載…".into())
        } else {
            button("立即更新")
        };
        row(Key::Rules, "廣告規則", &detail, control)
    }
    #[cfg(windows)]
    fn update_row(&self) -> Row {
        use crate::browser::updates::Status;
        if crate::browser::install::place().is_none() && !cfg!(test) {
            let detail = "這份 Wisp 不是由安裝程式安裝，不會自動更新";
            return row(Key::Nothing, "更新", detail, Control::Text(String::new()));
        }
        let status = self
            .updates
            .as_ref()
            .map_or(Status::Idle, |updates| updates.status());
        let detail = match &status {
            Status::Idle => "".into(),
            Status::Checking => "正在檢查…".into(),
            Status::Newest => "已是最新版本".into(),
            Status::Loading(percent) => format!("正在下載　{percent}%"),
            Status::Installing => "正在安裝…".into(),
            Status::Ready(version) => format!("{version} 已準備好，重新啟動後使用"),
            Status::Broken(version) => {
                format!("{version} 無法在這台電腦啟動，已回到目前版本，等待下一版")
            }
            Status::Failed(reason) => reason.clone(),
        };
        let control = match &status {
            status if status.busy() => Control::Text("請稍候".into()),
            Status::Ready(_) => button("重新啟動"),
            _ => button("檢查更新"),
        };
        row(Key::Update, "更新", &detail, control)
    }
    #[cfg(windows)]
    fn automatic_row(&self) -> Row {
        let on = self
            .updates
            .as_ref()
            .is_some_and(|u| u.automatic.load(std::sync::atomic::Ordering::Relaxed));
        Row {
            enabled: crate::browser::install::place().is_some() || cfg!(test),
            ..row(
                Key::Automatic,
                "自動更新",
                "在背景下載並檢查簽章，重新啟動後使用",
                Control::Switch(on),
            )
        }
    }

    fn apply(&mut self, key: Key, value: usize, layout: &mut Layout) -> Option<Action> {
        match key {
            Key::Licenses => return Some(Action::Licenses),
            Key::Reports => return Some(Action::Reports),
            #[cfg(windows)]
            Key::Rules => return Some(Action::RenewRules),
            #[cfg(windows)]
            Key::Update => {
                use crate::browser::updates::Status;
                let status = self.updates.as_ref()?.status();
                return Some(if matches!(status, Status::Ready(_)) {
                    Action::Restart
                } else {
                    Action::CheckUpdate
                });
            }
            #[cfg(windows)]
            Key::Automatic => {
                let on = &self.updates.as_ref()?.automatic;
                let on = on.load(std::sync::atomic::Ordering::Relaxed);
                return Some(Action::AutoUpdate(!on));
            }
            Key::Startup => return Some(Action::Startup(value == 1)),
            Key::Folder => return Some(Action::DownloadFolder(value)),
            Key::Section(section) => return Some(Action::Section(section)),
            #[cfg(windows)]
            Key::Default => return Some(Action::DefaultBrowser),
            _ => {}
        }
        if key != Key::Clear {
            self.clearing = false;
        }
        match key {
            Key::Engine => return Some(Action::Engine(value)),
            Key::Dark => return Some(Action::DarkPages(value as u64)),
            Key::Spotlight => layout.spotlight = !layout.spotlight,
            Key::Position => {
                return (layout.horizontal != (value == 1)).then_some(Action::Switch);
            }
            Key::Sidebar => {
                layout.sidebar = [Sidebar::Open, Sidebar::Rail, Sidebar::Auto][value];
            }
            Key::Downloads => return Some(Action::Downloads),
            Key::Icons => layout.color_icons = !layout.color_icons,
            Key::Font(monospace) => self.sub = Some(Sub::Font(monospace)),
            Key::Everywhere => {
                let mut fonts = fonts::user_fonts().clone();
                fonts.everywhere = !fonts.everywhere;
                return Some(Action::SetFonts(fonts));
            }
            Key::Block => return Some(Action::Filter),
            Key::Allowed => self.sub = Some(Sub::Allowed),
            Key::Scripts => self.sub = Some(Sub::Scripts),
            Key::TranslateTo => return Some(Action::TranslateTo(value as u64)),
            #[cfg(windows)]
            Key::TranslateData => return Some(Action::ClearTranslate),
            #[cfg(not(windows))]
            Key::TranslateData => {}
            Key::Permissions => self.sub = Some(Sub::Permissions),
            Key::Data => {
                self.sub = Some(Sub::Data);
                return Some(Action::SiteData);
            }
            Key::Clear if self.clearing => {
                self.clearing = false;
                self.cleared = true;
                return Some(Action::Clear);
            }
            Key::Clear => {
                self.clearing = true;
                self.cleared = false;
            }
            Key::Private => return Some(Action::Private),
            #[cfg(windows)]
            Key::Saved(i) => {
                return self
                    .saved
                    .as_ref()
                    .and_then(|list| list.get(i))
                    .map(|(site, _)| Action::Passwords(site.clone()));
            }
            Key::Sleep => return Some(Action::Delay(SLEEP[value] * 60)),
            Key::Isolate => return Some(Action::Isolate),
            Key::IsolateNow => return Some(Action::Restart),
            Key::Drm => return Some(Action::Drm),
            Key::User(i) => {
                let user = self.users.get(i)?;
                if value == 0 && user.id != users::current() {
                    return Some(Action::OpenUser(user.id.clone()));
                }
                return self.enter(Page::Edit(Some(i)));
            }
            Key::NewUser => return self.enter(Page::Edit(None)),
            Key::Export => return self.enter(Page::Export),
            Key::Import => return self.enter(Page::Import),
            Key::Sync => return self.enter(Page::Sync),
            _ => {}
        }
        None
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        page: Rect,
        pal: &Palette,
        tabs: &Tabs,
        bookmarks: &[Bookmark],
        layout: &mut Layout,
        engine: usize,
    ) -> Option<Action> {
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(page));
        ui.set_clip_rect(page);
        let ui = &mut ui;
        let p = ui.painter().clone();
        // One step away from the window, so the page reads as its own surface.
        let ground = if pal.dark {
            pal.start.lerp_to_gamma(pal.panel, 0.45)
        } else {
            Color::from_rgb(247, 249, 250)
        };
        p.rect_filled(page, 0, ground);

        let wide = page.width() >= 640.;
        let nav = Rect::from_min_size(page.min, vec2(if wide { 226. } else { 60. }, page.height()));
        p.vline(
            nav.right(),
            page.y_range(),
            Stroke::new(1., pal.line.gamma_multiply(0.7)),
        );
        let mut y = page.top() + 28.;
        if wide {
            pal.text(
                ui,
                Rect::from_min_size(pos2(nav.left() + 24., y), vec2(180., 30.)),
                "設定",
                strong(22.),
                pal.ink,
            );
            y += 48.;
            let field = Rect::from_min_size(pos2(nav.left() + 14., y), vec2(198., 36.));
            p.rect_filled(field, 8, pal.well);
            icons::draw(
                &p,
                field.left_center() + vec2(19., 0.),
                Icon::Search,
                pal.muted,
                false,
            );
            let edit = ui.place(
                Rect::from_min_max(field.min + vec2(36., 8.), field.max - vec2(10., 8.)),
                egui::TextEdit::singleline(&mut self.query)
                    .id(Id::unique("settings-search"))
                    .frame(egui::Frame::NONE)
                    .font(FontId::proportional(14.))
                    .text_color(pal.ink)
                    .char_limit(40)
                    .hint_text(egui::RichText::new("搜尋設定").color(pal.muted))
                    .desired_width(150.),
            );
            if edit.changed() {
                self.sub = None;
                self.clearing = false;
            }
            y += 52.;
        }
        let query = self.query.trim().to_lowercase();
        // Short windows show every section too.
        let step = ((page.bottom() - 8. - y) / SECTIONS.len() as f32).clamp(24., 40.);
        for (i, (icon, name)) in SECTIONS.iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(nav.left() + 10., y + i as f32 * step),
                vec2(nav.width() - 20., step - 2.),
            );
            let here = query.is_empty() && self.section == i;
            let response = ui
                .interact(r, Id::unique(("settings", i)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if here {
                p.rect_filled(
                    r,
                    8,
                    if pal.dark {
                        pal.card
                    } else {
                        Color::from_rgb(219, 230, 226)
                    },
                );
            } else if response.hovered() {
                p.rect_filled(r, 8, pal.hover);
            }
            if response.has_focus() {
                p.rect_stroke(r, 8, Stroke::new(1., pal.ink), StrokeKind::Inside);
            }
            let color = if here { pal.ink } else { pal.muted };
            icons::draw(&p, r.left_center() + vec2(20., 0.), *icon, color, false);
            if wide {
                pal.label(
                    ui,
                    Rect::from_min_max(r.min + vec2(42., 0.), r.max),
                    name,
                    14.,
                    color,
                );
            }
            if response.clicked() {
                self.open(i, ui.ctx());
            }
            if !wide {
                response.on_hover_text(*name);
            }
        }

        let side = if page.width() >= 820. { 44. } else { 20. };
        let area = Rect::from_min_max(pos2(nav.right() + side, page.top()), page.max);
        let width = (area.width() - side).clamp(1., 680.);
        let left = area.left() + ((area.width() - side - width) / 2.).max(0.);
        let area = Rect::from_min_max(pos2(left, page.top()), page.max);

        if let Some(sub) = self.sub.filter(|_| query.is_empty()) {
            return self.sub_page(ui, pal, tabs, sub, area, width);
        }
        if query.is_empty() && matches!(self.section, BOOKMARKS | HISTORY) {
            let body = Rect::from_min_size(area.min, vec2(width, area.height() - 12.));
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(body));
            return if self.section == BOOKMARKS {
                self.library.bookmarks(&mut ui, pal, bookmarks)
            } else {
                self.library.history(&mut ui, pal, &tabs.db)
            };
        }
        #[cfg(windows)]
        if self.section == PASSWORDS && self.saved.is_none() {
            self.saved = Some(crate::browser::credentials::saved().unwrap_or_default());
        }
        let groups = if query.is_empty() {
            self.groups(self.section, tabs, layout, engine)
        } else {
            (0..SECTIONS.len())
                .filter(|i| *i != PASSWORDS)
                .flat_map(|i| self.groups(i, tabs, layout, engine))
                .filter_map(|mut g| {
                    let whole = g.title.to_lowercase().contains(&query);
                    g.rows.retain(|r| {
                        whole
                            || r.title.to_lowercase().contains(&query)
                            || r.detail.to_lowercase().contains(&query)
                    });
                    g.themes &= whole;
                    (g.themes || !g.rows.is_empty()).then_some(g)
                })
                .collect()
        };
        let mut hit = None;
        let mut action = None;
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(area));
        egui::ScrollArea::vertical()
            .id_salt(("settings-list", self.section, query.is_empty()))
            .auto_shrink([false, false])
            .show(&mut list, |ui| {
                ui.set_max_width(width);
                ui.spacing_mut().item_spacing.y = 0.;
                ui.add_space(30.);
                let (r, _) = ui.allocate_exact_size(vec2(width, 28.), Sense::hover());
                let title = if query.is_empty() {
                    SECTIONS[self.section].1
                } else {
                    "搜尋結果"
                };
                pal.text(ui, r, title, strong(20.), pal.ink);
                ui.add_space(18.);
                if query.is_empty() && self.section == 0 && !self.form.notice.is_empty() {
                    let text = egui::RichText::new(&self.form.notice).color(pal.ink);
                    ui.add(egui::Label::new(text).wrap());
                    ui.add_space(14.);
                }
                if groups.is_empty() {
                    let (r, _) = ui.allocate_exact_size(vec2(width, 40.), Sense::hover());
                    pal.label(ui, r, "找不到符合的設定", 14., pal.muted);
                }
                for g in &groups {
                    let (r, _) = ui.allocate_exact_size(vec2(width, 28.), Sense::hover());
                    pal.label(
                        ui,
                        Rect::from_min_max(r.min + vec2(2., 0.), r.max),
                        g.title,
                        13.,
                        pal.muted,
                    );
                    ui.add_space(4.);
                    if g.themes {
                        themes(ui, pal, width, layout);
                    }
                    if !g.rows.is_empty()
                        && let Some(found) = card(ui, pal, width, &g.rows, &self.users)
                    {
                        hit = Some(found);
                    }
                    ui.add_space(22.);
                }
                if cfg!(windows) && query.is_empty() && self.section == PASSWORDS {
                    action = self.vault(ui, pal, width);
                }
                ui.add_space(24.);
            });
        if let Some((key, value)) = hit {
            action = self.apply(key, value, layout);
            ui.ctx().request_repaint();
        }
        action
    }

    #[cfg(not(windows))]
    fn vault(&mut self, _: &mut Ui, _: &Palette, _: f32) -> Option<Action> {
        None
    }
    #[cfg(windows)]
    fn vault(&mut self, ui: &mut Ui, pal: &Palette, width: f32) -> Option<Action> {
        if self.saved.as_ref().is_none_or(Vec::is_empty) {
            let (r, _) = ui.allocate_exact_size(vec2(width, 30.), Sense::hover());
            pal.label(ui, r, "目前沒有儲存任何密碼。", 14., pal.ink);
            ui.add_space(14.);
        }
        let mut action = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.;
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.address)
                    .id(Id::unique("vault-site"))
                    .hint_text("example.com")
                    .margin(vec2(10., 6.))
                    .desired_width((width - 140.).clamp(80., 300.)),
            );
            if edit.changed() {
                self.address_error = false;
            }
            if ui.button("新增密碼…").clicked()
                || edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                let raw = self.address.trim();
                let site = url::Url::parse(raw)
                    .or_else(|_| url::Url::parse(&format!("https://{raw}")))
                    .ok()
                    .as_ref()
                    .and_then(crate::browser::credentials::Site::from_url);
                self.address_error = site.is_none();
                action = site.map(Action::Passwords);
            }
        });
        ui.add_space(8.);
        let (r, _) = ui.allocate_exact_size(vec2(width, 24.), Sense::hover());
        pal.label(
            ui,
            r,
            if self.address_error {
                "請輸入 HTTPS 網站的網址，例如 example.com"
            } else {
                "密碼由 Windows 認證管理員保存。也會在你登入網站時詢問是否儲存。"
            },
            12.5,
            pal.muted,
        );
        action
    }

    fn sub_page(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        tabs: &Tabs,
        sub: Sub,
        area: Rect,
        width: f32,
    ) -> Option<Action> {
        let title = match sub {
            Sub::Font(false) => "一般文字的字型",
            Sub::Font(true) => "等寬文字的字型",
            Sub::Allowed => "允許清單",
            Sub::Scripts => "使用者腳本",
            Sub::Permissions => "網站權限",
            Sub::Data => "網站資料",
            Sub::User(Page::Edit(None)) => "新增使用者",
            Sub::User(Page::Edit(_)) => "編輯使用者",
            Sub::User(Page::Export) => "匯出備份",
            Sub::User(Page::Import) => "從備份還原",
            Sub::User(Page::Sync) => "雲端資料夾同步",
        };
        let head = Rect::from_min_size(area.min + vec2(0., 28.), vec2(width, 32.));
        if pal.button(
            ui,
            head.left_center() + vec2(14., 0.),
            Icon::Back,
            "回到上一層",
            true,
            false,
        ) {
            self.sub = None;
            Form::forget(ui.ctx());
            self.form = Form::default();
            return None;
        }
        pal.text(
            ui,
            Rect::from_min_max(head.min + vec2(40., 0.), head.max),
            title,
            strong(20.),
            pal.ink,
        );
        let body = Rect::from_min_max(
            pos2(area.left(), head.bottom() + 18.),
            pos2(area.left() + width, area.bottom() - 16.),
        );
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(body));
        let ui = &mut ui;
        match sub {
            Sub::Font(monospace) => self.fonts.show(ui, monospace),
            Sub::Data => self.site_data.show(ui),
            #[cfg(windows)]
            Sub::User(Page::Sync) => self.form.sync(ui, pal, &self.sync),
            Sub::User(page) => self.form.show(ui, pal, page, &self.users),
            Sub::Permissions => tools::permissions(ui, tabs),
            Sub::Scripts => tools::scripts(ui, pal, &self.scripts),
            Sub::Allowed => {
                let sites = tabs.filter.sites();
                ui.label("這些網站不會攔截廣告。在網站上打開 Wisp 選單即可加入。");
                ui.add_space(10.);
                if sites.is_empty() {
                    ui.label("目前沒有網站。");
                }
                let mut action = None;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for site in sites {
                            tools::entry(ui, &site, "", "移除", || {
                                action = Some(Action::AllowAds(site.clone()));
                            });
                        }
                    });
                action
            }
        }
    }
}

/// Rows in one bordered card. Returns the row that was used and the chosen value.
fn card(
    ui: &mut Ui,
    pal: &Palette,
    width: f32,
    rows: &[Row],
    users: &[User],
) -> Option<(Key, usize)> {
    let font = FontId::proportional(13.5);
    let measure = |ui: &Ui, text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), pal.ink)
            .size()
            .x
    };
    // A wide control moves below its title when the page is narrow.
    let sizes: Vec<(f32, bool)> = rows
        .iter()
        .map(|r| {
            let control = match &r.control {
                Control::Switch(_) => 40.,
                Control::Choice(names, _) => {
                    names.iter().map(|n| measure(ui, n) + 24.).sum::<f32>()
                        + 2. * (names.len() - 1) as f32
                        + 6.
                }
                Control::Button(name) => (measure(ui, name) + 28.).min(220.),
                Control::Text(text) => measure(ui, text),
            };
            (control, control > width * 0.5)
        })
        .collect();
    let height = |r: &Row, below: bool| {
        (if r.detail.is_empty() { 48. } else { 64. }) + if below { 42. } else { 0. }
    };
    let total = rows.iter().zip(&sizes).map(|(r, s)| height(r, s.1)).sum();
    let (outer, _) = ui.allocate_exact_size(vec2(width, total), Sense::hover());
    let p = ui.painter().clone();
    pal.flat(&p, outer, 12, pal.panel);
    let mut hit = None;
    let mut top = outer.top();
    for (i, (r, (size, below))) in rows.iter().zip(sizes).enumerate() {
        let tall = height(r, below);
        let line = Rect::from_min_size(pos2(outer.left(), top), vec2(width, tall));
        top += tall;
        if i > 0 {
            p.hline(
                line.left() + 1. ..=line.right() - 1.,
                line.top(),
                Stroke::new(1., pal.line.gamma_multiply(0.8)),
            );
        }
        let text_height = if below { tall - 42. } else { tall };
        let end = if below {
            line.right() - 18.
        } else {
            line.right() - 34. - size
        };
        let user = match r.key {
            Key::User(i) => users.get(i).map(|user| (i, user)),
            _ => None,
        };
        let mut start = 18.;
        if let Some((_, user)) = user {
            let at = line.min + vec2(34., text_height / 2.);
            avatar(&p, at, 15., user);
            start = 62.;
        }
        let text = Rect::from_min_max(
            line.min + vec2(start, 0.),
            pos2(end.max(line.left() + 60.), line.top() + text_height),
        );
        let ink = if r.enabled {
            pal.ink
        } else {
            pal.ink.gamma_multiply(0.5)
        };
        if r.detail.is_empty() {
            pal.label(ui, text, &r.title, 14., ink);
        } else {
            let half = text.center().y;
            pal.label(
                ui,
                Rect::from_min_max(pos2(text.left(), half - 21.), pos2(text.right(), half)),
                &r.title,
                14.,
                ink,
            );
            pal.label(
                ui,
                Rect::from_min_max(pos2(text.left(), half + 1.), pos2(text.right(), half + 21.)),
                &r.detail,
                12.5,
                if r.enabled {
                    pal.muted
                } else {
                    pal.muted.gamma_multiply(0.6)
                },
            );
        }
        let control = Rect::from_min_size(
            if below {
                pos2(line.left() + 18., line.bottom() - 46.)
            } else {
                pos2(line.right() - 18. - size, line.center().y - 17.)
            },
            vec2(size.min(width - 36.), 34.),
        );
        let sense = if r.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        // Users may have any name, also that of a setting.
        let id = match user {
            Some((i, _)) => Id::unique(("user", i)),
            None => Id::unique(("setting", r.title.as_str())),
        };
        match &r.control {
            Control::Text(text) => pal.label(ui, control, text, 13.5, pal.muted),
            Control::Switch(on) => {
                // The whole row turns the switch.
                let response = ui.interact(line, id, sense);
                if response.hovered() && r.enabled {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let mut place = response.clone();
                place.rect = control;
                pal.switch(ui, &place, *on, r.enabled);
                if response.clicked() {
                    hit = Some((r.key, 0));
                }
            }
            Control::Button(name) => {
                let response = ui.interact(control, id, sense);
                let over = response.hovered() && r.enabled;
                p.rect_filled(
                    control,
                    8,
                    if over {
                        pal.panel.lerp_to_gamma(pal.ink, 0.08)
                    } else {
                        pal.panel
                    },
                );
                p.rect_stroke(
                    control,
                    8,
                    Stroke::new(
                        1.,
                        if response.has_focus() {
                            pal.ink
                        } else {
                            pal.line
                        },
                    ),
                    StrokeKind::Inside,
                );
                pal.label(ui, control.shrink2(vec2(14., 0.)), name, 13.5, ink);
                if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    hit = Some((r.key, 0));
                }
            }
            Control::Choice(names, chosen) => {
                p.rect_filled(control, 10, pal.well);
                let text: f32 = names.iter().map(|n| measure(ui, n)).sum();
                let gaps = 2. * (names.len() - 1) as f32 + 6.;
                let pad = ((control.width() - gaps - text) / names.len() as f32).clamp(6., 24.);
                let mut x = control.left() + 3.;
                for (n, name) in names.iter().enumerate() {
                    let w = measure(ui, name) + pad;
                    let cell = Rect::from_min_size(pos2(x, control.top() + 3.), vec2(w, 28.));
                    x += w + 2.;
                    let response = ui.interact(cell, id.with(n), sense);
                    let on = *chosen == Some(n);
                    if on {
                        pal.flat(&p, cell, 7, pal.card);
                    } else if response.hovered() && r.enabled {
                        p.rect_filled(cell, 7, pal.hover);
                    }
                    if response.has_focus() {
                        p.rect_stroke(cell, 7, Stroke::new(1., pal.ink), StrokeKind::Inside);
                    }
                    let color = if on || !r.enabled { ink } else { pal.muted };
                    pal.label(
                        ui,
                        cell.shrink2(vec2(pad / 2. - 0.5, 0.)),
                        name,
                        13.5,
                        color,
                    );
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        hit = Some((r.key, n));
                    }
                }
            }
        }
    }
    hit
}

/// Small pictures of the window in each theme.
fn themes(ui: &mut Ui, pal: &Palette, width: f32, layout: &mut Layout) {
    let dark = Palette::new(true, false);
    let light = Palette::new(false, false);
    let black = Palette::new(true, true);
    let options = [
        (Theme::Dark, "墨岩", &dark, &dark),
        (Theme::Light, "晨霧", &light, &light),
        (Theme::Obsidian, "曜石黑", &black, &black),
        (Theme::System, "跟隨系統", &light, &dark),
    ];
    let cols = if width >= 520. { 4 } else { 2 };
    let cell = (width - 14. * (cols - 1) as f32) / cols as f32;
    let rows = options.len().div_ceil(cols);
    let (area, _) = ui.allocate_exact_size(vec2(width, rows as f32 * 128. - 14.), Sense::hover());
    let p = ui.painter().clone();
    for (i, (theme, name, a, b)) in options.into_iter().enumerate() {
        let at = area.min + vec2((i % cols) as f32 * (cell + 14.), (i / cols) as f32 * 128.);
        let r = Rect::from_min_size(at, vec2(cell, 84.));
        let hit = Rect::from_min_size(at, vec2(cell, 114.));
        let response = ui
            .interact(hit, Id::unique(("theme", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let chosen = layout.theme == theme;
        for (half, look) in [(0, a), (1, b)] {
            let clip = Rect::from_min_size(
                r.min + vec2(half as f32 * cell / 2., 0.),
                vec2(cell / 2., r.height()),
            );
            let p = p.with_clip_rect(clip.intersect(ui.clip_rect()));
            p.rect_filled(r, 10, look.start);
            for (n, long) in [0.18, 0.12, 0.15].into_iter().enumerate() {
                p.rect_filled(
                    Rect::from_min_size(
                        r.min + vec2(9., 14. + n as f32 * 11.),
                        vec2(cell * long, 4.),
                    ),
                    2,
                    look.muted,
                );
            }
            let page = Rect::from_min_max(r.min + vec2(cell * 0.28, 9.), r.max - vec2(8., 8.));
            look.flat(&p, page, 6, look.panel);
            p.rect_filled(
                Rect::from_min_size(page.min + vec2(10., 12.), vec2(cell * 0.3, 5.)),
                2,
                look.ink,
            );
            p.rect_filled(
                Rect::from_min_size(page.min + vec2(10., 24.), vec2(cell * 0.44, 4.)),
                2,
                look.muted.gamma_multiply(0.6),
            );
            p.rect_filled(
                Rect::from_min_size(page.min + vec2(10., 38.), vec2(26., 11.)),
                4,
                look.accent,
            );
        }
        let (w, edge) = if chosen {
            (2., pal.accent)
        } else if response.hovered() || response.has_focus() {
            (1., pal.muted)
        } else {
            (1., pal.line)
        };
        p.rect_stroke(r, 10, Stroke::new(w, edge), StrokeKind::Outside);
        pal.label(
            ui,
            Rect::from_min_size(pos2(r.left() + 2., r.bottom() + 6.), vec2(cell - 4., 22.)),
            name,
            13.5,
            if chosen { pal.ink } else { pal.muted },
        );
        if response.clicked() {
            layout.theme = theme;
            ui.ctx().request_repaint();
        }
    }
}
