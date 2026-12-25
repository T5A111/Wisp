use egui::{Rect, pos2};
use std::{fs, path::PathBuf};
use winit::dpi::PhysicalSize;

pub const TOOLBAR_HEIGHT: f32 = 48.;
pub const TAB_HEIGHT: f32 = 40.;
pub const RAIL: f32 = 48.;
pub const GAP: f32 = 8.;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sidebar {
    Open,
    Rail,
    Auto,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Theme {
    System,
    Light,
    Dark,
    Obsidian,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Layout {
    pub horizontal: bool,
    pub width: f32,
    pub sidebar: Sidebar,
    pub theme: Theme,
    pub color_icons: bool,
    pub spotlight: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            horizontal: false,
            width: 240.,
            sidebar: Sidebar::Open,
            theme: Theme::Dark,
            color_icons: true,
            spotlight: true,
        }
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Viewport {
    pub x: u32,
    pub y: u32,
    pub size: PhysicalSize<u32>,
}

impl Viewport {
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x as f32
            && y >= self.y as f32
            && x < (self.x + self.size.width) as f32
            && y < (self.y + self.size.height) as f32
    }
    pub fn logical(self, scale: f32) -> Rect {
        Rect::from_min_max(
            pos2(self.x as f32 / scale, self.y as f32 / scale),
            pos2(
                (self.x + self.size.width) as f32 / scale,
                (self.y + self.size.height) as f32 / scale,
            ),
        )
    }
}

impl Layout {
    /// Whether the theme is a dark one now.
    pub fn dark(&self, window: &winit::window::Window) -> bool {
        match self.theme {
            Theme::Light => false,
            Theme::Dark | Theme::Obsidian => true,
            Theme::System => window.theme() == Some(winit::window::Theme::Dark),
        }
    }
    pub fn viewport(self, size: PhysicalSize<u32>, scale: f32, immersive: bool) -> Viewport {
        if immersive {
            return Viewport { x: 0, y: 0, size };
        }
        let left = if self.horizontal {
            GAP
        } else if self.sidebar == Sidebar::Open {
            self.panel_width(size.width as f32 / scale)
        } else if self.sidebar == Sidebar::Rail {
            RAIL
        } else {
            GAP
        };
        let top = self.bar_height();
        let px = |n: f32| (n * scale).round() as u32;
        let (x, y) = (px(left), px(top));
        Viewport {
            x,
            y,
            size: PhysicalSize::new(
                size.width.saturating_sub(x + px(GAP)).max(1),
                size.height.saturating_sub(y + px(GAP)).max(1),
            ),
        }
    }
    pub fn panel_width(self, width: f32) -> f32 {
        self.width.min((width - 376.).max(RAIL))
    }
    pub fn bar_height(self) -> f32 {
        TOOLBAR_HEIGHT + if self.horizontal { TAB_HEIGHT } else { 0. }
    }
    pub fn collapse(&mut self) {
        self.horizontal = false;
        self.sidebar = if self.sidebar == Sidebar::Open {
            Sidebar::Rail
        } else {
            Sidebar::Open
        };
    }
    pub const FILE: &str = "appearance.txt";
    fn path() -> Option<PathBuf> {
        use crate::browser::users;
        users::folder(users::current()).map(|dir| dir.join(Self::FILE))
    }
    pub fn load() -> Self {
        if cfg!(test) {
            return Self::default();
        }
        let Some(raw) = Self::path().and_then(|p| fs::read_to_string(p).ok()) else {
            return Self::default();
        };
        Self::parse(&raw)
    }
    pub fn parse(raw: &str) -> Self {
        let mut it = raw.split_whitespace();
        Self {
            horizontal: it.next() == Some("true"),
            width: it
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(240)
                .clamp(184, 420) as f32,
            sidebar: match it.next() {
                Some("Rail") => Sidebar::Rail,
                Some("Auto") => Sidebar::Auto,
                _ => Sidebar::Open,
            },
            theme: match it.next() {
                Some("Light") => Theme::Light,
                Some("Dark") => Theme::Dark,
                Some("Obsidian") => Theme::Obsidian,
                _ => Theme::System,
            },
            color_icons: it.next() == Some("true"),
            spotlight: it.next() != Some("false"),
        }
    }
    pub fn text(self) -> String {
        format!(
            "{} {:.0} {:?} {:?} {} {}",
            self.horizontal, self.width, self.sidebar, self.theme, self.color_icons, self.spotlight
        )
    }
    pub fn save(self) {
        if cfg!(test) || crate::browser::private::on() {
            return;
        }
        if let Some(path) = Self::path() {
            if let Err(e) = fs::create_dir_all(path.parent().unwrap())
                .and_then(|_| fs::write(path, self.text()))
            {
                eprintln!("Wisp appearance: {e}");
            }
        }
    }
}

#[test]
fn bounds_follow_dpi_and_layout() {
    let mut layout = Layout::default();
    let size = PhysicalSize::new(1800, 1200);
    let v = layout.viewport(size, 1.5, false);
    assert!(v.contains(360., 72.));
    assert!(!v.contains(359., 72.));
    assert!(!v.contains(360., 71.));
    layout.collapse();
    assert_eq!(layout.viewport(size, 1.5, false).x, 72);
    layout.horizontal = true;
    assert_eq!(layout.viewport(size, 1.5, false).y, 132);
}
