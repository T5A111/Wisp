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

pub enum Action {
    #[cfg(windows)]
    Passwords,
    SiteData,
    RemoveData(Option<String>),
    Permissions,
    Forget(String, crate::browser::permissions::Feature),
    Private,
    #[cfg(windows)]
    Fill,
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
    Drm,
    Filter(bool),
    Engine(usize),
    Fonts,
    SetFonts(fonts::UserFonts),
    Delay(u64),
    Clear(bool),
    Find,
    Print,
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
    Settings,
    Dismiss,
    Search,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Dialog {
    Page,
    ConfirmExit,
    RecoverSession,
    Passwords,
    SiteData,
    Permissions,
    Fonts,
    Downloads,
    Web(Pos2),
    Spaces,
    Center(bool),
    Find,
    Tab(u64, Pos2),
    Name(u64, bool),
    Site,
    History,
    Menu(Pos2),
    Search,
    Settings,
}

pub struct Chrome {
    #[cfg(test)]
    pub test_dpi: Option<f32>,
    #[cfg(windows)]
    passwords: super::passwords::Passwords,
    #[cfg(windows)]
    pub password_copy: Option<crate::browser::credentials::CopyLease>,
    /// The saved name that the current page can be filled with.
    #[cfg(windows)]
    pub fill: Option<String>,
    pub site_data: super::tools::SitePanel,
    font_panel: super::tools::FontPanel,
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
    pub bookmarks: Vec<(Url, String)>,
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

/// Map a system font instead of copying it. Only the glyphs in use become
/// resident, and Windows shares those pages with other programs.
fn system_font(path: &'static str) -> Option<&'static [u8]> {
    type Mapped = Vec<(&'static str, Option<&'static [u8]>)>;
    static MAPPED: std::sync::Mutex<Mapped> = std::sync::Mutex::new(Vec::new());
    let mut mapped = MAPPED.lock().ok()?;
    if let Some((_, bytes)) = mapped.iter().find(|(known, _)| *known == path) {
        return *bytes;
    }
    let bytes = std::fs::File::open(path).ok().and_then(|file| {
        // SAFETY: Windows refuses to write to or truncate a file while a view
        // of it is mapped, so the bytes cannot change underneath the slice.
        let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
        // Fonts stay in use until the program ends.
        Some(&**Box::leak(Box::new(map)))
    });
    mapped.push((path, bytes));
    bytes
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
        for (name, path) in [
            ("JhengHei", r"C:\Windows\Fonts\msjh.ttc"),
            ("Segoe UI Emoji", r"C:\Windows\Fonts\seguiemj.ttf"),
            ("Segoe UI Symbol", r"C:\Windows\Fonts\seguisym.ttf"),
        ] {
            let Some(bytes) = system_font(path) else {
                continue;
            };
            fonts
                .font_data
                .insert(name.into(), egui::FontData::from_static(bytes).into());
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .push(name.into());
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
            site_data: Default::default(),
            font_panel: Default::default(),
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
        }
        if self.dialog == Some(Dialog::Page) {
            super::prompts::forget(&self.gui.egui_ctx);
        }
        self.home.focus = false;
        self.context_links = [None, None];
        self.site_data = Default::default();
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
            Action::Center => self.dialog = Some(Dialog::Center(false)),
            #[cfg(windows)]
            Action::Passwords => self.dialog = Some(Dialog::Passwords),
            Action::SiteData => self.dialog = Some(Dialog::SiteData),
            Action::Permissions => self.dialog = Some(Dialog::Permissions),
            Action::Fonts => self.dialog = Some(Dialog::Fonts),
            Action::RemoveData(_) | Action::Forget(..) | Action::Private => {
                unreachable!("host site data")
            }
            #[cfg(windows)]
            Action::Fill => unreachable!("host page"),
            Action::Clear(false) => self.dialog = Some(Dialog::Center(true)),
            Action::Match(_)
            | Action::Clear(true)
            | Action::Drm
            | Action::Filter(_)
            | Action::Engine(_)
            | Action::SetFonts(_)
            | Action::Delay(_)
            | Action::Zoom(_)
            | Action::Print
            | Action::Fullscreen => unreachable!("host command"),
            Action::Settings => self.dialog = Some(Dialog::Settings),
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
        let is_home = tabs.current().home;
        if !is_home && !tabs.items.iter().any(|t| t.home && t.live().is_some()) {
            self.home.release_wallpaper();
        }
        let current = if is_home {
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
        let dark = match layout.theme {
            Theme::Light => false,
            Theme::Dark | Theme::Obsidian => true,
            Theme::System => window.theme() == Some(winit::window::Theme::Dark),
        };
        let pal = Palette::new(dark, layout.theme == Theme::Obsidian);
        let selection = Color::from_gray(if dark { 104 } else { 192 });
        let style = self.gui.egui_ctx.global_style();
        if style.visuals.dark_mode != dark || style.visuals.selection.bg_fill != selection {
            let mut visuals = if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            };
            visuals.selection.bg_fill = selection;
            visuals.selection.stroke = Stroke::new(1.5, pal.ink);
            visuals.hyperlink_color = pal.ink;
            self.gui.egui_ctx.set_visuals(visuals);
        }
        let expanded = &mut self.expanded;
        let bookmarks = &self.bookmarks;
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
            if is_home {
                if modal.is_some() {
                    p.rect_filled(page, 0, Color::BLACK);
                }
                let (r, next) = home.page(ui, page, &pal, &tabs.db);
                center = Some(r);
                action = next;
            }
            if !immersive {
                pal.background(root, page);
            }
            let btn = |x, y, icon, label, enabled, active| {
                pal.button(ui, pos2(x, y), icon, label, enabled, active)
            };
            let strip =
                |home: &super::home::Home, r, h| super::tabs::strip(ui, &pal, tabs, home, r, h);
            let y = bar - 21.;
            let nav_end = if horizontal { w - 6. } else { w - 159. };
            let extras = if horizontal || !show_side { 105. } else { 37. };
            let field = Rect::from_min_max(pos2(150., y - 15.), pos2(nav_end - extras, y + 15.));
            if toolbar {
                if immersive {
                    pal.pane(
                        &p,
                        Rect::from_min_max(pos2(-3., -3.), pos2(w + 3., bar)),
                        4,
                        pal.start,
                    );
                }
                let title_y = if horizontal { 18. } else { 21. };
                let drag_left = if horizontal {
                    if btn(23., 18., Icon::Logo, "Wisp 選單", true, false) {
                        action = Some(Action::Menu(pos2(9., 37.)));
                    }
                    p.vline(46., 8. ..=28., Stroke::new(1., pal.hover));
                    let end = (w - 180.).min(92. + tabs.visible().len() as f32 * 242.);
                    if let Some(a) = strip(
                        home,
                        Rect::from_min_max(pos2(56., 3.), pos2(end, 33.)),
                        true,
                    ) {
                        action = Some(a);
                    }
                    end
                } else {
                    nav_end
                };
                let drag = Rect::from_min_max(pos2(drag_left, 4.), pos2(w - 103., 34.));
                let titlebar = ui.interact(drag, Id::unique("drag"), Sense::click_and_drag());
                if titlebar.double_clicked() {
                    window.set_maximized(!window.is_maximized());
                }
                if titlebar.drag_started() {
                    let _ = window.drag_window();
                }
                if crate::browser::private::on() {
                    let badge = Rect::from_center_size(pos2(w - 133., title_y), vec2(38., 22.));
                    p.rect_filled(badge, 7, pal.ink);
                    p.text(
                        badge.center(),
                        egui::Align2::CENTER_CENTER,
                        "無痕",
                        FontId::proportional(12.),
                        pal.start,
                    );
                }
                p.vline(
                    w - 106.,
                    title_y - 10. ..=title_y + 10.,
                    Stroke::new(1., pal.hover),
                );
                if btn(w - 87., title_y, Icon::Min, "最小化", true, false) {
                    window.set_minimized(true);
                }
                if btn(
                    w - 53.,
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
                if btn(w - 19., title_y, Icon::Close, "關閉 Wisp", true, false) {
                    action = Some(Action::Close);
                }
                if btn(
                    23.,
                    y,
                    Icon::Layout,
                    "切換頁籤排列  Ctrl+Shift+L",
                    true,
                    horizontal,
                ) {
                    action = Some(Action::Switch);
                }
                p.vline(44., y - 9. ..=y + 9., Stroke::new(1., pal.hover));
                if btn(
                    65.,
                    y,
                    Icon::Back,
                    "上一頁  Alt+←",
                    tabs.current().native() || view.can_go_back(),
                    false,
                ) {
                    action = Some(Action::Back);
                }
                if btn(
                    97.,
                    y,
                    Icon::Forward,
                    "下一頁  Alt+→",
                    tabs.current().native() || view.can_go_forward(),
                    false,
                ) {
                    action = Some(Action::Forward);
                }
                if btn(129., y, Icon::Reload, "重新整理  Ctrl+R", true, false) {
                    action = Some(Action::Reload);
                }
                let lifted = ui.ctx().animate_bool_with_time(
                    Id::unique("field-lift"),
                    *editing && !search && !is_home,
                    0.14,
                );
                let fill = pal.start.lerp_to_gamma(pal.card, 0.68 + lifted * 0.32);
                pal.pane(&p, field.expand(lifted), 14, fill);
                if lifted > 0. {
                    p.rect_stroke(
                        field.expand(lifted),
                        15,
                        Stroke::new(1., pal.ink.gamma_multiply(lifted * 0.7)),
                        StrokeKind::Inside,
                    );
                }
                if !is_home && (view.page_zoom() - 1.).abs() > 0.01 && field.width() > 200. {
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
                let saved = bookmarks.iter().any(|(u, _)| Some(u) == url.as_ref());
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
                if btn(
                    field.right() + 21.,
                    y,
                    Icon::Expand,
                    "沉浸模式  Ctrl+Shift+F",
                    true,
                    immersive,
                ) {
                    action = Some(Action::Immersive);
                }
                if horizontal || !show_side {
                    if btn(
                        nav_end - 52.,
                        y,
                        Icon::Books,
                        if horizontal && bookmarks.is_empty() {
                            "尚無書籤  Ctrl+D"
                        } else {
                            "切換側欄"
                        },
                        !horizontal || *expanded || !bookmarks.is_empty(),
                        *expanded,
                    ) {
                        if horizontal || immersive {
                            *expanded = !*expanded;
                            window.request_redraw();
                        } else {
                            action = Some(Action::Collapse);
                        }
                    }
                    if horizontal {
                        if btn(nav_end - 18., y, Icon::Settings, "設定中心", true, false) {
                            action = Some(Action::Center);
                        }
                    } else if btn(nav_end - 18., y, Icon::Logo, "工具列選單", true, false) {
                        action = Some(Action::Menu(pos2(nav_end - 262., bar + 2.)));
                    }
                }
                if btn(
                    field.left() + 17.,
                    y,
                    Icon::Sliders,
                    "搜尋或輸入網址  Ctrl+L",
                    true,
                    false,
                ) {
                    action = Some(Action::Focus);
                }
            }
            if visible > 1. {
                let left = visible - side;
                let r = Rect::from_min_max(pos2(left, base), pos2(visible, h));
                if *expanded || visible > page.left() + 1. {
                    pal.pane(&p, r, 7, pal.start);
                }
                let divider = |dy| {
                    p.hline(
                        left + 15. ..=visible - 15.,
                        base + dy,
                        Stroke::new(1., pal.hover),
                    );
                };
                if !horizontal && btn(left + 27., base + 27., Icon::Logo, "側欄選單", true, false)
                {
                    action = Some(Action::Menu(pos2(10., base + 48.)));
                }
                if !horizontal && !immersive {
                    if btn(
                        visible - 55.,
                        base + 27.,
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
                        visible - 23.,
                        base + 27.,
                        Icon::Fold,
                        "收合側欄  Ctrl+Shift+B",
                        true,
                        false,
                    ) {
                        action = Some(Action::Collapse);
                    }
                } else if btn(
                    visible - 23.,
                    base + 27.,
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
                divider(60. + favorites_height);
                let offset = if !horizontal {
                    let top = base + 71. + favorites_height;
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
                    (bottom - base).min(107. + favorites_height + tabs.visible().len() as f32 * 42.)
                } else {
                    60. + favorites_height
                };
                let area = Rect::from_min_max(
                    pos2(left + 12., base + offset + 16.),
                    pos2(visible - 13., h - 50.),
                );
                if !bookmarks.is_empty() && area.height() > 0. {
                    let mut list = ui.new_child(egui::UiBuilder::new().max_rect(area));
                    egui::ScrollArea::vertical().show(&mut list, |ui| {
                        for (link, name) in bookmarks {
                            let (rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 31.),
                                Sense::click(),
                            );
                            if response.hovered() {
                                ui.painter().rect_filled(rect, 7, pal.hover);
                            }
                            icons::draw(
                                ui.painter(),
                                rect.left_center() + vec2(14., 0.),
                                Icon::Star,
                                pal.ink,
                                false,
                            );
                            pal.label(
                                ui,
                                Rect::from_min_max(rect.min + vec2(32., 0.), rect.max),
                                name,
                                13.,
                                pal.ink,
                            );
                            if response.on_hover_text(link.as_str()).clicked() {
                                action = Some(Action::Go(link.clone()));
                            }
                        }
                    });
                }
                let btn = |x, y, icon, label, enabled, active| {
                    pal.button(ui, pos2(x, y), icon, label, enabled, active)
                };
                divider(h - base - 49.);
                if ui
                    .interact(
                        Rect::from_min_max(pos2(left + 7., h - 45.), pos2(visible - 108., h - 6.)),
                        Id::unique("space"),
                        Sense::click(),
                    )
                    .on_hover_text("切換工作空間  Ctrl+Shift+S")
                    .clicked()
                {
                    action = Some(Action::Spaces);
                }
                icons::draw(
                    &p,
                    pos2(left + 24., h - 25.),
                    Icon::Profile,
                    pal.muted,
                    false,
                );
                pal.label(
                    ui,
                    Rect::from_min_max(pos2(left + 40., h - 42.), pos2(visible - 103., h - 8.)),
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
                    Icon::Search,
                    "快速搜尋  Ctrl+K",
                    true,
                    false,
                ) {
                    action = Some(Action::Search);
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
                    "側欄設定中心",
                    true,
                    false,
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
                if btn(23., 73., Icon::Unfold, "展開側欄  Ctrl+Shift+B", true, true) {
                    action = Some(Action::Collapse);
                }
                if let Some(a) = strip(
                    home,
                    Rect::from_min_max(pos2(6., 96.), pos2(42., h - 6.)),
                    false,
                ) {
                    action = Some(a);
                }
            }

            let mut inline = field.shrink2(vec2(34., 5.));
            // The page cannot draw here, so this is where a warning is reliable.
            if toolbar
                && !is_home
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
            if !is_home && (view.page_zoom() - 1.).abs() > 0.01 && field.width() > 200. {
                inline.max.x -= 52.;
            }
            #[cfg(windows)]
            if toolbar
                && !is_home
                && modal.is_none()
                && !*editing
                && let Some(user) = &self.fill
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
                    .on_hover_text(format!("填入 {user} 的帳號與密碼"))
                    .clicked()
                {
                    action = Some(Action::Fill);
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
            } else if modal == Some(Dialog::Passwords) {
                #[cfg(windows)]
                {
                    let site = url
                        .as_ref()
                        .filter(|_| {
                            !tabs.current().native()
                                && !is_home
                                && pane.is_none()
                                && view.load_status() == libservo::LoadStatus::Complete
                        })
                        .and_then(crate::browser::credentials::Site::from_url);
                    action = self
                        .passwords
                        .show(root, &pal, window, site, &mut self.password_copy);
                }
            } else if modal == Some(Dialog::Page) {
                if let Some((prompt, area)) = &mut prompt {
                    action = super::prompts::show(root, &pal, prompt, area.logical(scale), scale);
                }
            } else if modal == Some(Dialog::RecoverSession) {
                action = super::tools::recover_session(root, &pal, tabs);
            } else if modal == Some(Dialog::SiteData) {
                action = self.site_data.show(root, &pal);
            } else if modal == Some(Dialog::Permissions) {
                action = super::tools::permissions(root, &pal, tabs);
            } else if modal == Some(Dialog::Fonts) {
                action = self.font_panel.show(root, &pal);
            } else if matches!(modal, Some(Dialog::Downloads | Dialog::ConfirmExit)) {
                action =
                    super::tools::downloads(root, &pal, tabs, modal == Some(Dialog::ConfirmExit));
            } else if let Some(Dialog::Center(confirm)) = modal {
                action = super::tools::settings(root, &pal, tabs, self.engine, confirm);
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
                    if dialog == Dialog::History {
                        &self.history
                    } else {
                        bookmarks
                    },
                    candidates.len(),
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
                        Color::from_gray(218),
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
                        .text_color(if central { Color::WHITE } else { pal.ink })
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
