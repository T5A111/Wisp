use super::{
    glass::Palette,
    icons::{self, Icon},
    layout::{Layout, RAIL, Sidebar, Theme, Viewport},
};
use egui::{Color32 as Color, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use egui_glow::EguiGlow;
use libservo::{RenderingContext, WebView, WindowRenderingContext};
use url::Url;
use winit::{event::WindowEvent, event_loop::ActiveEventLoop, window::Window};
use zeroize::Zeroizing;

pub enum Action {
    #[cfg(windows)]
    Passwords(crate::browser::credentials::Site),
    /// The list of users.
    Users,
    ManageUsers,
    OpenUser(String),
    /// Change a user, or create one.
    SaveUser(Option<String>, String, usize),
    RemoveUser(String),
    Export {
        password: Zeroizing<String>,
        passwords: bool,
        history: bool,
    },
    PickBackup,
    /// Into a new user, or into the current one.
    Import(std::sync::Arc<Vec<u8>>, Zeroizing<String>, bool),
    /// Choose the folder of the synchronization.
    PickSync,
    #[cfg(windows)]
    Sync(crate::browser::sync::Command),
    SiteData,
    RemoveData(Option<String>),
    Forget(String, crate::browser::permissions::Feature),
    Private,
    #[cfg(windows)]
    Fill(String),
    /// Choose between the accounts saved for a page.
    #[cfg(windows)]
    Accounts(Pos2),
    WebMenu(Pos2, Option<Url>, Option<Url>),
    OpenUrl(Url),
    CopyLink(Url),
    Download(Url),
    AllowDownloads,
    Downloads,
    ConfirmExit,
    ExitNow,
    Answer(crate::engine::prompts::Reply),
    RecoverSession,
    DiscardSession,
    Spaces,
    Space(usize),
    MoveSpace(u64, usize),
    Pane(Url, bool),
    EndPane,
    Ratio(f32),
    Promote,
    Center,
    /// One section of the settings.
    Section(usize),
    Library(super::library::Change),
    Mute(u64),
    #[cfg(windows)]
    CheckUpdate,
    #[cfg(windows)]
    RenewRules,
    /// Install new versions in the background, or not.
    #[cfg(windows)]
    AutoUpdate(bool),
    Licenses,
    Restart,
    /// Sandboxed pages, from the next start on.
    Isolate,
    /// Continue with the last tabs at the next start, or not.
    Startup(bool),
    /// Choose, open or reset it.
    DownloadFolder(usize),
    #[cfg(windows)]
    DefaultBrowser,
    Drm,
    Filter,
    /// Block ads on this site, or stop doing so.
    AllowAds(String),
    /// Light, as they want, or all dark.
    DarkPages(u64),
    /// Something about the scripts of the user.
    Scripts(crate::browser::scripts::Command),
    /// Translate the current page, or show its own text again.
    #[cfg(windows)]
    Translate,
    /// Into which language.
    TranslateTo(u64),
    #[cfg(windows)]
    ClearTranslate,
    /// This site stays light, or no longer.
    LightSite(String),
    Engine(usize),
    SetFonts(fonts::UserFonts),
    Delay(u64),
    Clear,
    Find,
    Print,
    /// Keep what is wrong with the current page in a file.
    Report,
    Reports,
    Match(i32),
    Zoom(i8),
    Fullscreen,
    TabMenu(u64, Pos2),
    NameFolder(u64, bool, String),
    Group(u64, String, bool),
    Fold(String),
    Reorder(u64, u64),
    Duplicate(u64),
    CopyUrl(u64),
    Undo,
    New,
    Site(Option<usize>),
    Select(u64),
    CloseTab(u64),
    Pin(u64),
    History,
    Back,
    Forward,
    Reload,
    Go(Url),
    Close,
    Bookmark,
    Switch,
    Collapse,
    Focus,
    Immersive,
    Menu(Pos2),
    Dismiss,
    Search,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Dialog {
    Page,
    ConfirmExit,
    RecoverSession,
    Passwords,
    Downloads,
    Web(Pos2),
    Accounts(Pos2),
    Spaces,
    Users,
    Find,
    Tab(u64, Pos2),
    Name(u64, bool),
    Site,
    History,
    Menu(Pos2),
    Search,
}

pub struct Chrome {
    #[cfg(test)]
    pub test_dpi: Option<f32>,
    #[cfg(windows)]
    passwords: super::passwords::Passwords,
    #[cfg(windows)]
    pub password_copy: Option<crate::browser::credentials::CopyLease>,
    /// The saved names that the current page can be filled with.
    #[cfg(windows)]
    pub fill: Option<Vec<String>>,
    #[cfg(windows)]
    vault_site: Option<crate::browser::credentials::Site>,
    pub settings: super::settings::Settings,
    /// The theme egui's own controls were last styled for.
    styled: Option<(bool, bool)>,
    context_links: [Option<Url>; 2],
    pub find: super::tools::Find,
    pub engine: usize,
    choice: usize,
    pub immersive: bool,
    /// Since when a page fills the window.
    film: Option<std::time::Instant>,
    /// Progress of printing, and whether the page is hidden meanwhile.
    pub printing: Option<(String, bool)>,
    /// A message that disappears by itself.
    pub note: Option<(std::time::Instant, String)>,
    pub reveal_top: bool,
    pub home: super::home::Home,
    dialog: Option<Dialog>,
    painted_side: f32,
    painted_top: f32,
    pub gui: EguiGlow,
    pub layout: Layout,
    pub expanded: bool,
    pub editing: bool,
    focus_requested: bool,
    clear_query: bool,
    address: String,
    name: String,
    pub history: Vec<(Url, String)>,
    pub bookmarks: Vec<crate::browser::storage::Bookmark>,
    /// Folders of bookmarks that are open in the sidebar.
    folders: Vec<String>,
    pub dirty: bool,
}

const NOTE: std::time::Duration = std::time::Duration::from_secs(5);
const FILM_HINT: std::time::Duration = std::time::Duration::from_secs(4);

/// Only problems are shown. A normal secure connection needs no label.
fn warning(url: &Url) -> Option<(&'static str, &'static str)> {
    let host = url.host_str()?;
    match url.scheme() {
        "https" if net::connector::has_exception(host) => Some((
            "憑證無效",
            "你略過了這個網站的憑證警告。他人可能看到或更改你傳送的資料。",
        )),
        "http" if !matches!(host, "localhost" | "127.0.0.1" | "[::1]") => Some((
            "不安全",
            "連線未加密。他人可能看到或更改你在這個網站傳送的資料。",
        )),
        _ => None,
    }
}

fn destination(value: &str) -> Option<Url> {
    let s = value.trim();
    if s.is_empty() {
        return None;
    }
    if s.eq_ignore_ascii_case("about:blank") {
        return Url::parse("about:blank").ok();
    }
    if s.contains("://") {
        return Url::parse(s)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host());
    }
    let host = s.split(['/', '?', '#']).next()?;
    let local = matches!(host.split(':').next(), Some("localhost" | "127.0.0.1"))
        || host.starts_with("[::1]");
    if !host.contains('@')
        && (local || host.contains('.') || host.starts_with('['))
        && !host.contains(char::is_whitespace)
    {
        let scheme = if local { "http" } else { "https" };
        if let Ok(url) = Url::parse(&format!("{scheme}://{s}")) {
            return Some(url);
        }
    }
    let mut url = Url::parse("https://duckduckgo.com/").ok()?;
    url.query_pairs_mut().append_pair("q", s);
    Some(url)
}

fn window_drag(ui: &egui::Ui, window: &Window, area: Rect, id: &str) {
    let bar = ui.interact(area, Id::unique(id), Sense::click_and_drag());
    if bar.double_clicked() {
        window.set_maximized(!window.is_maximized());
    }
    if bar.drag_started() {
        let _ = window.drag_window();
    }
}

/// Map a system font instead of copying it. Only the glyphs in use become
/// resident, and Windows shares those pages with other programs.
fn system_font(name: &'static str) -> Option<&'static [u8]> {
    type Mapped = Vec<(&'static str, Option<&'static [u8]>)>;
    static MAPPED: std::sync::Mutex<Mapped> = std::sync::Mutex::new(Vec::new());
    let mut mapped = MAPPED.lock().ok()?;
    if let Some((_, bytes)) = mapped.iter().find(|(known, _)| *known == name) {
        return *bytes;
    }
    let bytes = std::fs::File::open(std::path::Path::new(r"C:\Windows\Fonts").join(name))
        .ok()
        .and_then(|file| {
            // SAFETY: Windows refuses to write to or truncate a file while a view
            // of it is mapped, so the bytes cannot change underneath the slice.
            let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
            // Fonts stay in use until the program ends.
            Some(&**Box::leak(Box::new(map)))
        });
    mapped.push((name, bytes));
    bytes
}

/// The bookmarks of the sidebar. Folders are closed until they are pressed.
fn marks(
    ui: &mut egui::Ui,
    pal: &Palette,
    list: &[crate::browser::storage::Bookmark],
    open: &mut Vec<String>,
) -> Option<Url> {
    const ROW: f32 = 31.;
    let (top, folders) = super::library::arrange(list);
    let mut rows: Vec<_> = top.into_iter().map(|b| (Ok(b), 0.)).collect();
    for (name, inside) in folders {
        let shown = open.iter().any(|open| open == name);
        rows.push((Err((name, shown)), 0.));
        if shown {
            rows.extend(inside.into_iter().map(|b| (Ok(b), 12.)));
        }
    }
    let mut chosen = None;
    ui.spacing_mut().item_spacing.y = 0.;
    egui::ScrollArea::vertical()
        .id_salt("side-marks")
        .show_rows(ui, ROW, rows.len(), |ui, range| {
            for (row, indent) in &rows[range] {
                let size = vec2(ui.available_width(), ROW);
                let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
                if response.hovered() || response.has_focus() {
                    ui.painter().rect_filled(rect, 7, pal.hover);
                }
                let (icon, name) = match row {
                    Ok(b) => (Icon::Star, b.title.as_str()),
                    Err((name, true)) => (Icon::Down, *name),
                    Err((name, false)) => (Icon::Folder, *name),
                };
                let at = rect.left_center() + vec2(14. + indent, 0.);
                icons::draw(ui.painter(), at, icon, pal.ink, false);
                let text = Rect::from_min_max(rect.min + vec2(32. + indent, 0.), rect.max);
                pal.label(ui, text, name, 13., pal.ink);
                if let Ok(b) = row {
                    response = response.on_hover_text(b.url.as_str());
                }
                if response.clicked() {
                    match row {
                        Ok(b) => chosen = Some(b.url.clone()),
                        Err((name, true)) => open.retain(|open| open != name),
                        Err((name, false)) => open.push((*name).to_owned()),
                    }
                }
            }
        });
    chosen
}

impl Chrome {
    pub fn new(
        events: &ActiveEventLoop,
        window: &Window,
        context: &WindowRenderingContext,
    ) -> Self {
        let gui = EguiGlow::new(
            events,
            context.glow_gl_api(),
            None,
            Some(window.scale_factor() as f32),
            false,
        );
        let ctx = &gui.egui_ctx;
        icons::install(ctx);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        // Later fonts only draw what the earlier ones lack, such as recent emoji in tab titles.
        let mut fonts = egui::FontDefinitions::default();
        use egui::FontFamily::{Name, Proportional};
        let fallback = fonts.families[&Proportional].clone();
        let sets = [
            (Proportional, "segoeui.ttf", "msjh.ttc"),
            (Name("Strong".into()), "seguisb.ttf", "msjhbd.ttc"),
            (Name("Clock".into()), "segoeuil.ttf", "msjhl.ttc"),
        ];
        for (family, latin, chinese) in sets {
            let mut names = vec![];
            for file in [latin, chinese, "seguiemj.ttf", "seguisym.ttf"] {
                let Some(bytes) = system_font(file) else {
                    continue;
                };
                fonts
                    .font_data
                    .entry(file.into())
                    .or_insert_with(|| egui::FontData::from_static(bytes).into());
                names.push(file.to_owned());
            }
            names.extend(fallback.iter().cloned());
            fonts.families.insert(family, names);
        }
        ctx.set_fonts(fonts);
        Self {
            gui,
            #[cfg(test)]
            test_dpi: None,
            context_links: [None, None],
            #[cfg(windows)]
            passwords: Default::default(),
            #[cfg(windows)]
            password_copy: None,
            #[cfg(windows)]
            fill: None,
            #[cfg(windows)]
            vault_site: None,
            settings: Default::default(),
            styled: None,
            find: Default::default(),
            engine: 0,
            choice: 0,
            immersive: false,
            film: None,
            printing: None,
            note: None,
            reveal_top: false,
            dialog: None,
            painted_side: 0.,
            painted_top: 0.,
            home: Default::default(),
            layout: Layout::load(),
            expanded: false,
            editing: false,
            focus_requested: false,
            clear_query: false,
            address: String::new(),
            name: String::new(),
            history: Vec::new(),
            bookmarks: Vec::new(),
            folders: Vec::new(),
            dirty: false,
        }
    }
    pub fn event(&mut self, window: &Window, event: &WindowEvent) {
        if self.gui.on_window_event(window, event).repaint {
            window.request_redraw();
        }
    }
    pub fn open_recovery(&mut self) {
        self.blur();
        self.dialog = Some(Dialog::RecoverSession);
    }
    pub fn open_prompt(&mut self) {
        self.blur();
        self.dialog = Some(Dialog::Page);
    }
    pub fn prompting(&self) -> bool {
        self.dialog == Some(Dialog::Page)
    }
    pub fn recovering(&self) -> bool {
        self.dialog == Some(Dialog::RecoverSession)
    }
    pub fn managing_passwords(&self) -> bool {
        self.dialog == Some(Dialog::Passwords)
    }
    pub fn modal(&self) -> bool {
        self.dialog.is_some()
    }
    pub fn intercepts(&self, x: f32, y: f32, width: f32) -> bool {
        self.modal() || self.film.is_none() && self.covers(x, y, width)
    }
    fn covers(&self, x: f32, y: f32, width: f32) -> bool {
        x < self.painted_side
            || y < self.painted_top
            || (self.expanded && x < self.layout.panel_width(width))
            || (self.immersive && self.reveal_top && y < self.layout.bar_height())
    }
    pub fn pointer(&mut self, x: f32, y: f32, width: f32) -> bool {
        if self.modal() || self.film.is_some() {
            return false;
        }
        let old = (self.expanded, self.reveal_top);
        if self.immersive {
            self.reveal_top =
                y < 6. || (self.reveal_top && y < self.layout.bar_height() + 3.) || self.editing;
        }
        if !self.layout.horizontal && (self.immersive || self.layout.sidebar == Sidebar::Auto) {
            self.expanded = x < 6. || (self.expanded && x < self.layout.panel_width(width));
        }
        old != (self.expanded, self.reveal_top)
    }
    pub fn enter_film(&mut self) {
        self.blur();
        self.expanded = false;
        self.reveal_top = false;
        self.film = Some(std::time::Instant::now());
    }
    pub fn leave_film(&mut self) {
        self.film = None;
    }
    pub fn blur(&mut self) {
        #[cfg(windows)]
        if self.dialog == Some(Dialog::Passwords) {
            self.passwords.close(&self.gui.egui_ctx);
            self.settings.refresh();
        }
        if self.dialog == Some(Dialog::Page) {
            super::prompts::forget(&self.gui.egui_ctx);
        }
        self.home.focus = false;
        self.context_links = [None, None];
        self.choice = 0;
        self.dialog = None;
        self.editing = false;
        self.focus_requested = false;
        self.clear_query = false;
        self.gui
            .egui_ctx
            .memory_mut(|m| m.surrender_focus(Id::unique("address")));
    }
    pub fn act(&mut self, action: Action, view: &WebView) {
        self.blur();
        match action {
            Action::Back => {
                if view.can_go_back() {
                    view.go_back(1);
                }
            }
            Action::Forward => {
                if view.can_go_forward() {
                    view.go_forward(1);
                }
            }
            Action::Reload => view.reload(),
            Action::Immersive => {
                self.immersive = !self.immersive;
                self.expanded = false;
                self.reveal_top = false;
            }
            Action::Menu(anchor) => self.dialog = Some(Dialog::Menu(anchor)),
            Action::Find => {
                self.find.focus = true;
                self.dialog = Some(Dialog::Find);
            }
            #[cfg(windows)]
            Action::Passwords(site) => {
                self.vault_site = Some(site);
                self.dialog = Some(Dialog::Passwords);
            }
            Action::SiteData | Action::RemoveData(_) | Action::Forget(..) | Action::Private => {
                unreachable!("host site data")
            }
            Action::ManageUsers
            | Action::OpenUser(_)
            | Action::SaveUser(..)
            | Action::RemoveUser(_)
            | Action::Export { .. }
            | Action::PickBackup
            | Action::PickSync
            | Action::Import(..) => unreachable!("host users"),
            #[cfg(windows)]
            Action::Translate | Action::ClearTranslate => unreachable!("host page"),
            #[cfg(windows)]
            Action::Sync(_) => unreachable!("host users"),
            #[cfg(windows)]
            Action::Fill(_) => unreachable!("host page"),
            #[cfg(windows)]
            Action::Accounts(at) => self.dialog = Some(Dialog::Accounts(at)),
            #[cfg(windows)]
            Action::DefaultBrowser
            | Action::CheckUpdate
            | Action::RenewRules
            | Action::AutoUpdate(_) => unreachable!("host settings"),
            Action::Match(_)
            | Action::Clear
            | Action::Center
            | Action::Section(_)
            | Action::Library(_)
            | Action::Mute(_)
            | Action::Startup(_)
            | Action::Licenses
            | Action::Restart
            | Action::Isolate
            | Action::DownloadFolder(_)
            | Action::Drm
            | Action::Filter
            | Action::AllowAds(_)
            | Action::DarkPages(_)
            | Action::Scripts(_)
            | Action::TranslateTo(_)
            | Action::LightSite(_)
            | Action::Engine(_)
            | Action::SetFonts(_)
            | Action::Delay(_)
            | Action::Zoom(_)
            | Action::Print
            | Action::Report
            | Action::Reports
            | Action::Fullscreen => unreachable!("host command"),
            Action::Dismiss => {}
            Action::Focus | Action::Search => {
                self.clear_query = matches!(action, Action::Search);
                if self.layout.spotlight || matches!(action, Action::Search) {
                    self.dialog = Some(Dialog::Search);
                } else if self.immersive {
                    self.reveal_top = true;
                }
                self.focus_requested = true;
                self.editing = true;
            }
            Action::Switch => {
                self.layout.horizontal = !self.layout.horizontal;
                self.expanded = false;
                self.dirty = true;
            }
            Action::Collapse => {
                self.immersive = false;
                self.layout.collapse();
                self.expanded = false;
                self.dirty = true;
            }
            Action::Site(index) => {
                self.home
                    .begin(index, view.url().as_ref(), view.page_title());
                self.dialog = Some(Dialog::Site);
            }
            Action::History => self.dialog = Some(Dialog::History),
            Action::Downloads => self.dialog = Some(Dialog::Downloads),
            Action::ConfirmExit => self.dialog = Some(Dialog::ConfirmExit),
            Action::ExitNow
            | Action::Answer(_)
            | Action::RecoverSession
            | Action::DiscardSession => {
                unreachable!("host session")
            }
            Action::Download(_) | Action::AllowDownloads => unreachable!("host download"),
            Action::TabMenu(id, at) => self.dialog = Some(Dialog::Tab(id, at)),
            Action::NameFolder(id, rename, name) => {
                self.name = name;
                self.dialog = Some(Dialog::Name(id, rename));
            }
            Action::WebMenu(at, link, image) => {
                self.context_links = [link, image];
                self.dialog = Some(Dialog::Web(at));
            }
            Action::OpenUrl(_) | Action::CopyLink(_) => unreachable!("host navigation"),
            Action::Spaces => self.dialog = Some(Dialog::Spaces),
            Action::Users => {
                self.settings.load_users();
                self.dialog = Some(Dialog::Users);
            }
            Action::Space(_)
            | Action::MoveSpace(..)
            | Action::Pane(..)
            | Action::EndPane
            | Action::Ratio(_)
            | Action::Promote
            | Action::Group(..)
            | Action::Reorder(..)
            | Action::Fold(_)
            | Action::Duplicate(_)
            | Action::CopyUrl(_)
            | Action::Undo
            | Action::Go(_)
            | Action::Close
            | Action::New
            | Action::Pin(_)
            | Action::Select(_)
            | Action::CloseTab(_)
            | Action::Bookmark => unreachable!("host action"),
        }
    }
    pub fn run(
        &mut self,
        window: &Window,
        view: &WebView,
        viewport: Viewport,
        tabs: &crate::browser::tab_manager::Tabs,
        pane: Option<(super::panes::PaneLayout, String)>,
        mut prompt: Option<(&mut crate::engine::prompts::Prompt, Viewport)>,
    ) -> Option<Action> {
        let scale = window.scale_factor() as f32;
        #[cfg(test)]
        let scale = self.test_dpi.unwrap_or(scale);
        let page = viewport.logical(scale);
        let peek = pane.as_ref().is_some_and(|(v, _)| v.peek);
        let mut action = None;
        let layout = &mut self.layout;
        let before = *layout;
        let address = &mut self.address;
        let url = if tabs.current().native() {
            Some(tabs.current().url.clone())
        } else {
            view.url()
        };
        // Wisp draws the page itself. The new tab page has a search field of its own.
        let internal = tabs.current().home;
        let settings = tabs.current().settings;
        let is_home = internal && !settings;
        if !is_home
            && !tabs
                .items
                .iter()
                .any(|t| t.home && !t.settings && t.live().is_some())
        {
            self.home.release_wallpaper();
        }
        let current = if internal {
            ""
        } else {
            url.as_ref()
                .map(|u| {
                    if u.scheme() == "data" {
                        "data:…"
                    } else {
                        u.as_str()
                    }
                })
                .unwrap_or("")
        };
        if !self.editing || self.focus_requested {
            address.clear();
            if !(std::mem::take(&mut self.clear_query)
                || self.focus_requested && matches!(current, "data:…" | "about:blank"))
            {
                address.push_str(current);
            }
        }
        let horizontal = layout.horizontal;
        let film = self.film;
        let (printing, note) = (&self.printing, &self.note);
        let immersive = self.immersive || film.is_some();
        let modal = self.dialog;
        let search = modal == Some(Dialog::Search);
        let toolbar = film.is_none() && (self.reveal_top || !immersive);
        let home = &mut self.home;
        let painted_side = &mut self.painted_side;
        let painted_top = &mut self.painted_top;
        let dark = layout.dark(window);
        let pal = Palette::new(dark, layout.theme == Theme::Obsidian);
        let look = (dark, layout.theme == Theme::Obsidian);
        if self.styled != Some(look) {
            self.styled = Some(look);
            pal.style(&self.gui.egui_ctx);
        }
        let expanded = &mut self.expanded;
        let bookmarks = &self.bookmarks;
        let open_folders = &mut self.folders;
        let user = self.settings.user();
        let focus = std::mem::take(&mut self.focus_requested) || std::mem::take(&mut home.focus);
        let editing = &mut self.editing;
        self.gui.run(window, |root| {
            let full = root.max_rect();
            let (w, h) = (full.width(), full.height());
            let p = root.painter().clone();

            let bar = layout.bar_height();
            let active_side = if *expanded {
                layout.panel_width(w)
            } else {
                page.left()
            };
            let show_side = active_side > RAIL + 1.;
            let t = root
                .ctx()
                .animate_bool_with_time(Id::unique("side-motion"), show_side, 0.17);
            let side = layout.panel_width(w);
            let visible = side * t;
            *painted_side = visible;
            *painted_top = if toolbar { bar } else { 0. };
            let mut controls = root.new_child(egui::UiBuilder::new().max_rect(full));
            if modal.is_some() || peek {
                controls.disable();
            }
            let ui = &mut controls;
            let base = if immersive && !toolbar { 0. } else { bar };
            let mut center = None;
            // Behind a dialog the page is drawn half transparent. Cover the last frame first.
            if internal && modal.is_some() {
                p.rect_filled(page, 0, pal.start);
            }
            if is_home {
                let (r, next) = home.page(ui, page, &pal, &tabs.db);
                center = Some(r);
                action = next;
            } else if settings {
                action = self
                    .settings
                    .show(ui, page, &pal, tabs, bookmarks, layout, self.engine);
            }
            if !immersive {
                pal.background(root, page);
            }
            let btn = |x, y, icon, label, enabled, active| {
                pal.button(ui, pos2(x, y), icon, label, enabled, active)
            };
            let strip =
                |home: &super::home::Home, r, h| super::tabs::strip(ui, &pal, tabs, home, r, h);
            // The toolbar lies above the page. A sidebar beside the page is as tall as the window.
            let row = bar - super::layout::TOOLBAR_HEIGHT;
            let y = row + super::layout::TOOLBAR_HEIGHT / 2.;
            let title_y = if horizontal { 21. } else { y };
            let floating = layout.sidebar == Sidebar::Auto || immersive;
            let x0 = if horizontal || floating {
                4.
            } else {
                page.left()
            };
            let nav = if !horizontal && floating {
                x0 + 70.
            } else {
                x0
            };
            let private = crate::browser::private::on();
            let right = if horizontal {
                w - 6.
            } else {
                w - 112. - if private { 46. } else { 0. }
            };
            // A narrow window leaves the space to the address.
            let expand = horizontal || w - nav > 420.;
            let tools = if horizontal {
                4.
            } else {
                f32::from(u8::from(expand))
            };
            let room = (nav + 104., right - tools * 34. - 8.);
            let middle = (room.0 + room.1) / 2.;
            let half = ((room.1 - room.0) / 2.).clamp(30., 300.);
            let field =
                Rect::from_min_max(pos2(middle - half, y - 17.), pos2(middle + half, y + 17.));
            if toolbar {
                if immersive {
                    pal.pane(
                        &p,
                        Rect::from_min_max(pos2(-3., -3.), pos2(w + 3., bar)),
                        4,
                        pal.start,
                    );
                }
                // Everything that is not a control moves the window.
                let left = if horizontal || floating { 0. } else { x0 };
                let drag = Rect::from_min_max(pos2(left, 0.), pos2(w, bar));
                window_drag(ui, window, drag, "drag");
                if horizontal {
                    if btn(23., 21., Icon::Logo, "Wisp 選單", true, false) {
                        action = Some(Action::Menu(pos2(9., 41.)));
                    }
                    let end = (w - if private { 226. } else { 180. })
                        .min(88. + tabs.visible().len() as f32 * 242.);
                    if let Some(a) = strip(
                        home,
                        Rect::from_min_max(pos2(46., 5.), pos2(end, 37.)),
                        true,
                    ) {
                        action = Some(a);
                    }
                }
                if private {
                    let badge = Rect::from_center_size(pos2(w - 133., title_y), vec2(40., 22.));
                    p.rect_filled(badge, 7, pal.accent);
                    p.text(
                        badge.center(),
                        egui::Align2::CENTER_CENTER,
                        "無痕",
                        FontId::proportional(12.),
                        pal.on_accent,
                    );
                }
                if btn(w - 89., title_y, Icon::Min, "最小化", true, false) {
                    window.set_minimized(true);
                }
                if btn(
                    w - 55.,
                    title_y,
                    if window.is_maximized() {
                        Icon::Restore
                    } else {
                        Icon::Max
                    },
                    "最大化 / 還原",
                    true,
                    false,
                ) {
                    window.set_maximized(!window.is_maximized());
                }
                if btn(w - 21., title_y, Icon::Close, "關閉 Wisp", true, false) {
                    action = Some(Action::Close);
                }
                if nav > x0 {
                    if btn(x0 + 20., y, Icon::Logo, "工具列選單", true, false) {
                        action = Some(Action::Menu(pos2(10., bar + 2.)));
                    }
                    if btn(x0 + 53., y, Icon::Layout, "切換側欄", true, *expanded) {
                        if immersive {
                            *expanded = !*expanded;
                            window.request_redraw();
                        } else {
                            action = Some(Action::Collapse);
                        }
                    }
                }
                if btn(
                    nav + 18.,
                    y,
                    Icon::Back,
                    "上一頁  Alt+←",
                    tabs.current().native() || view.can_go_back(),
                    false,
                ) {
                    action = Some(Action::Back);
                }
                if btn(
                    nav + 51.,
                    y,
                    Icon::Forward,
                    "下一頁  Alt+→",
                    tabs.current().native() || view.can_go_forward(),
                    false,
                ) {
                    action = Some(Action::Forward);
                }
                if btn(nav + 84., y, Icon::Reload, "重新整理  Ctrl+R", true, false) {
                    action = Some(Action::Reload);
                }
                let lifted = ui.ctx().animate_bool_with_time(
                    Id::unique("field-lift"),
                    *editing && !search && !is_home,
                    0.14,
                );
                p.rect_filled(field, 9, pal.field.lerp_to_gamma(pal.panel, lifted));
                p.rect_stroke(
                    field,
                    9,
                    Stroke::new(
                        1. + 0.5 * lifted,
                        pal.line.lerp_to_gamma(pal.accent, lifted),
                    ),
                    StrokeKind::Inside,
                );
                if !internal && (view.page_zoom() - 1.).abs() > 0.01 && field.width() > 200. {
                    let zone = Rect::from_center_size(pos2(field.right() - 60., y), vec2(47., 26.));
                    pal.label(
                        ui,
                        zone,
                        &format!("{:.0}%", view.page_zoom() * 100.),
                        12.,
                        pal.muted,
                    );
                    if ui
                        .interact(zone, Id::unique("reset-zoom"), Sense::click())
                        .on_hover_text("重設縮放")
                        .clicked()
                    {
                        action = Some(Action::Zoom(0));
                    }
                }
                let saved = bookmarks.iter().any(|b| Some(&b.url) == url.as_ref());
                if btn(
                    field.right() - 18.,
                    y,
                    Icon::Star,
                    "切換書籤  Ctrl+D",
                    url.as_ref()
                        .is_some_and(|u| matches!(u.scheme(), "https" | "http")),
                    saved,
                ) {
                    action = Some(Action::Bookmark);
                }
                if expand
                    && btn(
                        right - 16.,
                        y,
                        Icon::Expand,
                        "沉浸模式  Ctrl+Shift+F",
                        true,
                        immersive,
                    )
                {
                    action = Some(Action::Immersive);
                }
                if horizontal {
                    if btn(right - 50., y, Icon::Settings, "設定  Ctrl+,", true, false) {
                        action = Some(Action::Center);
                    }
                    if btn(
                        right - 84.,
                        y,
                        Icon::Download,
                        "下載管理  Ctrl+J",
                        true,
                        false,
                    ) {
                        action = Some(Action::Downloads);
                    }
                    if btn(
                        right - 118.,
                        y,
                        Icon::Books,
                        if bookmarks.is_empty() {
                            "尚無書籤  Ctrl+D"
                        } else {
                            "書籤與常用網站"
                        },
                        *expanded || !bookmarks.is_empty(),
                        *expanded,
                    ) {
                        *expanded = !*expanded;
                        window.request_redraw();
                    }
                }
                if btn(
                    field.left() + 17.,
                    y,
                    if settings {
                        Icon::Settings
                    } else {
                        Icon::Search
                    },
                    "搜尋或輸入網址  Ctrl+L",
                    true,
                    false,
                ) {
                    action = Some(Action::Focus);
                }
            }
            if visible > 1. {
                let left = visible - side;
                let base = if horizontal { base } else { 0. };
                let r = Rect::from_min_max(pos2(left, base), pos2(visible, h));
                if *expanded || visible > page.left() + 1. {
                    pal.pane(&p, r, 0, pal.start);
                    // Nothing below the panel may be clicked through it.
                    ui.interact(r, Id::unique("side-cover"), Sense::click_and_drag());
                }
                if !horizontal {
                    let head = Rect::from_min_size(r.min, vec2(side, 46.));
                    window_drag(ui, window, head, "side-drag");
                }
                let divider = |dy| {
                    p.hline(
                        left + 15. ..=visible - 15.,
                        base + dy,
                        Stroke::new(1., pal.hover),
                    );
                };
                if !horizontal && btn(left + 25., 24., Icon::Logo, "側欄選單", true, false) {
                    action = Some(Action::Menu(pos2(10., 45.)));
                }
                if !horizontal && !immersive {
                    if btn(
                        visible - 57.,
                        base + 24.,
                        Icon::Pin,
                        "固定或自動隱藏側欄",
                        true,
                        layout.sidebar == Sidebar::Open,
                    ) {
                        layout.sidebar = if layout.sidebar == Sidebar::Auto {
                            Sidebar::Open
                        } else {
                            Sidebar::Auto
                        };
                        *expanded = false;
                    }
                    if btn(
                        visible - 24.,
                        base + 24.,
                        Icon::Fold,
                        "收合側欄  Ctrl+Shift+B",
                        true,
                        false,
                    ) {
                        action = Some(Action::Collapse);
                    }
                } else if btn(
                    visible - 24.,
                    base + 24.,
                    Icon::Fold,
                    "隱藏面板",
                    true,
                    false,
                ) {
                    *expanded = false;
                    window.request_redraw();
                }
                let favorites_height = home.rows() as f32 * 44.;
                if let Some(a) = home.tiles(
                    ui,
                    &pal,
                    &tabs.db,
                    Rect::from_min_size(
                        pos2(left + 10., base + 50.),
                        vec2(side - 20., favorites_height),
                    ),
                    true,
                ) {
                    action = Some(a);
                }
                let offset = if !horizontal {
                    let top = base + 64. + favorites_height;
                    let bottom = (h
                        - 54.
                        - if bookmarks.is_empty() {
                            0.
                        } else {
                            (h * 0.25).min(180.)
                        })
                    .max(top + 78.);
                    let r = Rect::from_min_max(pos2(left + 10., top), pos2(visible - 10., bottom));
                    if let Some(a) = strip(home, r, false) {
                        action = Some(a);
                    }
                    (bottom - base).min(
                        100. + favorites_height + tabs.visible().len() as f32 * super::tabs::STEP,
                    )
                } else {
                    60. + favorites_height
                };
                let area = Rect::from_min_max(
                    pos2(left + 12., base + offset + 16.),
                    pos2(visible - 13., h - 50.),
                );
                if !bookmarks.is_empty() && area.height() > 0. {
                    let mut list = ui.new_child(egui::UiBuilder::new().max_rect(area));
                    if let Some(url) = marks(&mut list, &pal, bookmarks, open_folders) {
                        action = Some(Action::Go(url));
                    }
                }
                let btn = |x, y, icon, label, enabled, active| {
                    pal.button(ui, pos2(x, y), icon, label, enabled, active)
                };
                divider(h - base - 48.);
                if ui
                    .interact(
                        Rect::from_min_max(pos2(left + 44., h - 45.), pos2(visible - 108., h - 6.)),
                        Id::unique("space"),
                        Sense::click(),
                    )
                    .on_hover_text("切換工作空間  Ctrl+Shift+S")
                    .clicked()
                {
                    action = Some(Action::Spaces);
                }
                let face = pos2(left + 25., h - 25.);
                let response = ui
                    .interact(
                        Rect::from_center_size(face, vec2(34., 38.)),
                        Id::unique("user"),
                        Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.hovered() || response.has_focus() {
                    p.circle_filled(face, 16., pal.hover);
                }
                super::users::avatar(&p, face, 12.5, &user);
                if response
                    .on_hover_text(format!("{}　切換使用者", user.name))
                    .clicked()
                {
                    action = Some(Action::Users);
                }
                pal.label(
                    ui,
                    Rect::from_min_max(pos2(left + 49., h - 42.), pos2(visible - 103., h - 8.)),
                    &format!(
                        "{}{}",
                        crate::browser::tab_manager::SPACES[tabs.space],
                        if side < 204. { "" } else { "空間" }
                    ),
                    13.,
                    pal.ink,
                );
                if btn(
                    visible - 91.,
                    h - 24.,
                    Icon::Download,
                    "下載管理  Ctrl+J",
                    true,
                    false,
                ) {
                    action = Some(Action::Downloads);
                }
                if btn(
                    visible - 58.,
                    h - 24.,
                    Icon::History,
                    "歷史紀錄  Ctrl+H",
                    true,
                    false,
                ) {
                    action = Some(Action::History);
                }

                if pal.button(
                    ui,
                    pos2(visible - 25., h - 24.),
                    Icon::Settings,
                    "設定  Ctrl+,",
                    true,
                    settings,
                ) {
                    action = Some(Action::Center);
                }
                let grip = Rect::from_min_max(pos2(visible - 6., base), pos2(visible, h - 6.));
                let resize = ui
                    .interact(grip, Id::unique("sidebar-resize"), Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                if resize.dragged()
                    && let Some(pt) = resize.interact_pointer_pos()
                {
                    layout.width = pt.x.clamp(184., 420.).round();
                }
            } else if !horizontal && !immersive && page.left() > 10. {
                if btn(24., 24., Icon::Logo, "側欄選單", true, false) {
                    action = Some(Action::Menu(pos2(10., 45.)));
                }
                for (dy, icon, label, on, next) in [
                    (
                        58.,
                        Icon::Download,
                        "下載管理  Ctrl+J",
                        false,
                        Action::Downloads,
                    ),
                    (
                        24.,
                        Icon::Settings,
                        "設定  Ctrl+,",
                        settings,
                        Action::Center,
                    ),
                ] {
                    if btn(24., h - dy, icon, label, true, on) {
                        action = Some(next);
                    }
                }
                if btn(
                    24.,
                    60.,
                    Icon::Unfold,
                    "展開側欄  Ctrl+Shift+B",
                    true,
                    false,
                ) {
                    action = Some(Action::Collapse);
                }
                if let Some(a) = strip(
                    home,
                    Rect::from_min_max(pos2(6., 84.), pos2(42., h - 80.)),
                    false,
                ) {
                    action = Some(a);
                }
            }

            let mut inline = field.shrink2(vec2(36., 6.));
            // The page cannot draw here, so this is where a warning is reliable.
            if toolbar
                && !internal
                && let Some((text, hint)) = url.as_ref().and_then(warning)
            {
                let chip = Rect::from_min_size(
                    inline.left_center() - vec2(0., 10.),
                    vec2(text.chars().count() as f32 * 12. + 14., 20.),
                );
                p.rect_filled(chip, 6, pal.hover);
                pal.label(ui, chip.shrink2(vec2(7., 0.)), text, 12., pal.ink);
                ui.interact(chip, Id::unique("connection"), Sense::hover())
                    .on_hover_text(hint);
                inline.min.x = chip.right() + 8.;
            }
            if !internal && (view.page_zoom() - 1.).abs() > 0.01 && field.width() > 200. {
                inline.max.x -= 52.;
            }
            #[cfg(windows)]
            if toolbar
                && !internal
                && modal.is_none()
                && !*editing
                && let Some(users) = &self.fill
                && inline.width() > 260.
            {
                let chip =
                    Rect::from_min_size(inline.right_center() - vec2(70., 11.), vec2(70., 22.));
                let button = ui.interact(chip, Id::unique("fill-login"), Sense::click());
                p.rect_filled(chip, 6, pal.hover);
                let text = Rect::from_center_size(chip.center(), vec2(54., 20.));
                pal.label(ui, text, "填入帳密", 13., pal.ink);
                if button
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(match &users[..] {
                        [user] => format!("填入 {user} 的帳號與密碼"),
                        _ => format!("選擇 {} 個帳號之一", users.len()),
                    })
                    .clicked()
                {
                    action = Some(match &users[..] {
                        [user] => Action::Fill(user.clone()),
                        _ => Action::Accounts(pos2(chip.left(), chip.bottom() + 6.)),
                    });
                }
                inline.max.x = chip.left() - 8.;
            }
            if modal.is_some() && toolbar {
                pal.label(ui, inline, current, 14., pal.muted);
            }
            let mut input = center.unwrap_or(inline);
            if is_home && toolbar && modal.is_none() {
                pal.label(ui, inline, "搜尋或輸入網址", 14., pal.muted);
                if ui
                    .interact(inline, Id::unique("home-nav"), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::Text)
                    .clicked()
                {
                    action = Some(Action::Search);
                }
            }
            if let Some((plan, title)) = &pane {
                let mut region = root.new_child(egui::UiBuilder::new().max_rect(full));
                if modal.is_some() {
                    region.disable();
                }
                if let Some(a) = plan.draw(&region, &pal, title, scale)
                    && modal.is_none()
                {
                    action = Some(a);
                }
            }
            let notice = |text: String, at: Pos2| {
                let galley = p.layout_no_wrap(text, FontId::proportional(14.), Color::WHITE);
                let at = Rect::from_center_size(at, galley.size() + vec2(32., 18.));
                p.rect_filled(at, 9, Color::from_black_alpha(210));
                p.galley(at.center() - galley.size() / 2., galley, Color::WHITE);
            };
            // A page could imitate the browser here, so say who controls it.
            if let Some(since) = film
                && let Some(left) = FILM_HINT.checked_sub(since.elapsed())
            {
                let host = url.as_ref().and_then(Url::host_str).unwrap_or("此網頁");
                notice(
                    format!("{host} 正以全螢幕顯示　按 Esc 離開"),
                    pos2(w / 2., 44.),
                );
                root.ctx().request_repaint_after(left);
            }
            let middle = pos2(w / 2., h / 2.);
            if let Some((text, covers)) = printing {
                if *covers {
                    p.rect_filled(page, 0, pal.start);
                }
                notice(format!("{text}　按 Esc 取消"), middle);
            } else if let Some((since, text)) = note
                && let Some(left) = NOTE.checked_sub(since.elapsed())
            {
                notice(text.clone(), middle);
                root.ctx().request_repaint_after(left);
            }
            if let Some(Dialog::Web(at)) = modal {
                let mut rows = vec![];
                for (i, url) in self.context_links.iter().enumerate() {
                    if let Some(u) = url
                        .as_ref()
                        .filter(|u| matches!(u.scheme(), "https" | "http"))
                    {
                        let label = if i == 0 { "連結" } else { "圖片" };
                        rows.push((format!("在新分頁開啟{label}"), Action::OpenUrl(u.clone())));
                        rows.push((format!("複製{label}網址"), Action::CopyLink(u.clone())));
                        rows.push((format!("下載{label}"), Action::Download(u.clone())));
                        if i == 0 {
                            rows.push(("在右側開啟連結".into(), Action::Pane(u.clone(), false)));
                            rows.push(("快速預覽連結".into(), Action::Pane(u.clone(), true)));
                        }
                    }
                }
                if view.can_go_back() {
                    rows.push(("上一頁".into(), Action::Back));
                }
                if view.can_go_forward() {
                    rows.push(("下一頁".into(), Action::Forward));
                }
                rows.extend([
                    ("重新整理".into(), Action::Reload),
                    ("複製網頁網址".into(), Action::CopyUrl(tabs.active)),
                    ("在頁面中尋找".into(), Action::Find),
                    ("列印…".into(), Action::Print),
                ]);
                action = super::tabs::choices(root, &pal, at, rows);
            } else if let Some(Dialog::Accounts(at)) = modal {
                #[cfg(windows)]
                {
                    let users = self.fill.iter().flatten();
                    let rows = users
                        .map(|user| (user.clone(), Action::Fill(user.clone())))
                        .collect();
                    action = super::tabs::choices(root, &pal, at, rows);
                }
                #[cfg(not(windows))]
                let _ = at;
            } else if modal == Some(Dialog::Spaces) {
                let rows = crate::browser::tab_manager::SPACES
                    .iter()
                    .enumerate()
                    .map(|(i, name)| {
                        let n = tabs.items.iter().filter(|t| t.space == i).count();
                        (
                            format!(
                                "{}  {name}空間　·　{n} 個分頁",
                                if i == tabs.space { "✓" } else { "　" }
                            ),
                            Action::Space(i),
                        )
                    })
                    .collect();
                action = super::tabs::choices(
                    root,
                    &pal,
                    if horizontal {
                        pos2(10., 42.)
                    } else {
                        pos2(10., h - 177.)
                    },
                    rows,
                );
            } else if modal == Some(Dialog::Users) {
                let list = &self.settings.users;
                let mut rows: Vec<_> = list
                    .iter()
                    .map(|u| {
                        let mark = if u.id == user.id { "✓" } else { "　" };
                        (
                            format!("{mark}  {}", u.name),
                            Action::OpenUser(u.id.clone()),
                        )
                    })
                    .collect();
                if !crate::browser::private::on() {
                    rows.push(("　  管理使用者…".into(), Action::ManageUsers));
                }
                let at = if horizontal {
                    pos2(10., 42.)
                } else {
                    pos2(10., h - 66. - rows.len() as f32 * 34.)
                };
                action = super::tabs::choices(root, &pal, at, rows);
            } else if modal == Some(Dialog::Passwords) {
                #[cfg(windows)]
                {
                    if let Some(site) = &self.vault_site {
                        action =
                            self.passwords
                                .show(root, &pal, window, site, &mut self.password_copy);
                    }
                }
            } else if modal == Some(Dialog::Page) {
                if let Some((prompt, area)) = &mut prompt {
                    action = super::prompts::show(root, &pal, prompt, area.logical(scale), scale);
                }
            } else if modal == Some(Dialog::RecoverSession) {
                action = super::tools::recover_session(root, &pal, tabs);
            } else if matches!(modal, Some(Dialog::Downloads | Dialog::ConfirmExit)) {
                action =
                    super::tools::downloads(root, &pal, tabs, modal == Some(Dialog::ConfirmExit));
            } else if modal == Some(Dialog::Find) {
                action = self.find.panel(root, &pal, page);
            } else if let Some(Dialog::Tab(id, at)) = modal {
                action = super::tabs::menu(root, &pal, tabs, id, at);
            } else if let Some(Dialog::Name(id, rename)) = modal {
                action = super::tabs::name(root, &pal, id, rename, &mut self.name);
            } else if modal == Some(Dialog::Site) {
                let tab = tabs.current();
                action = home.editor(
                    root,
                    &pal,
                    &tabs.db,
                    tab.icon.as_ref().map(|ico| (&tab.url, ico)),
                );
            } else if let Some(dialog) = modal {
                let candidates = if search {
                    super::tools::suggestions(
                        tabs,
                        bookmarks,
                        &self.history,
                        if address == current { "" } else { address },
                    )
                } else {
                    vec![]
                };
                let (next, rect) = super::dialogs::show(
                    root,
                    dialog,
                    &pal,
                    layout,
                    &self.history,
                    candidates.len(),
                    tabs,
                );
                if next.is_some() {
                    action = next;
                }
                if let Some(r) = rect {
                    input = r;
                    if let Some(a) =
                        super::tools::results(root, &pal, r, candidates, &mut self.choice)
                    {
                        action = Some(a);
                    }
                }
            } else {
                root.ctx()
                    .animate_bool_with_time(Id::unique("dialog"), false, 0.14);
            }
            if search || (!peek && (toolbar || is_home) && modal.is_none()) {
                let central = is_home && !search;
                if central && *expanded && input.left() < visible {
                    input.min.x = visible + 8.;
                }
                let ui = &mut *root;
                let id = Id::unique("address");
                if focus {
                    ui.memory_mut(|m| m.request_focus(id));
                    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    use egui::text::{CCursor, CCursorRange};
                    state.cursor.set_char_range(Some(CCursorRange::two(
                        CCursor::new(0),
                        CCursor::new(address.chars().count()),
                    )));
                    egui::TextEdit::store_state(ui.ctx(), id, state);
                }
                if central && address.is_empty() {
                    p.text(
                        input.left_center() + vec2(3., 0.),
                        egui::Align2::LEFT_CENTER,
                        "搜尋或輸入網址",
                        FontId::proportional(16.),
                        pal.muted,
                    );
                }
                let edit = ui.place(
                    input,
                    egui::TextEdit::singleline(address)
                        .id(id)
                        .font(FontId::proportional(if search || central {
                            17.
                        } else {
                            14.
                        }))
                        .text_color(pal.ink)
                        .frame(egui::Frame::NONE)
                        .desired_width(input.width())
                        .hint_text(
                            egui::RichText::new(if central { "" } else { "搜尋或輸入網址" })
                                .size(if search || central { 16. } else { 14. })
                                .color(pal.muted),
                        ),
                );
                // Preserve the editing buffer when Windows temporarily deactivates the window.
                *editing = ui.memory(|m| m.has_focus(id));
                if edit.changed() {
                    self.choice = 0;
                    ui.ctx().request_repaint();
                }
                if action.is_none()
                    && edit.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    action = Some(destination(address).map_or(Action::Dismiss, |mut url| {
                        if url.host_str() == Some("duckduckgo.com")
                            && !address.contains("://")
                            && let Some(host) = ["duckduckgo.com", "www.google.com", "www.bing.com"]
                                .get(self.engine)
                            && self.engine != 0
                        {
                            let _ = url.set_host(Some(host));
                            url.set_path("/search");
                        }
                        if let Some(t) = tabs.items.iter().find(|t| {
                            t.id != tabs.active
                                && t.url == url
                                && matches!(url.scheme(), "http" | "https")
                        }) {
                            Action::Select(t.id)
                        } else {
                            Action::Go(url)
                        }
                    }));
                }
                if edit.lost_focus() {
                    ui.ctx().request_repaint();
                }

                if search && edit.lost_focus() && action.is_none() {
                    edit.request_focus();
                    *editing = true;
                }
            }
        });
        if before != *layout {
            self.dirty = true;
            window.request_redraw();
        }
        action
    }
}
impl Drop for Chrome {
    fn drop(&mut self) {
        self.gui.destroy();
        if self.dirty {
            self.layout.save();
        }
    }
}

#[test]
fn resolves_addresses_and_searches() {
    assert_eq!(destination("localhost:8000/a").unwrap().scheme(), "http");
    assert_eq!(
        destination("example.com").unwrap().as_str(),
        "https://example.com/"
    );
    assert_eq!(
        destination("Rust & 中文")
            .unwrap()
            .query_pairs()
            .next()
            .unwrap()
            .1,
        "Rust & 中文"
    );
    assert!(destination("javascript://example.com").is_none());
}
