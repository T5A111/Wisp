//! Printing. Windows asks for the printer. Servo only lays out for screens, so
//! a web page takes the size of the paper for a moment and is copied sheet by
//! sheet. Sheets of a PDF document are drawn directly.
use super::{delegate::Event, pdf::Sheets};
use euclid::Scale;
use libservo::{JSValue, RgbaImage, WebView};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, SyncSender, sync_channel},
};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{ERROR_CANCELLED, GetLastError, GlobalFree},
    Graphics::Gdi::*,
    Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage},
    UI::Controls::Dialogs::*,
};
use winit::{dpi::PhysicalSize, event_loop::EventLoopProxy};

/// The message that Wisp's `window.print()` sends.
pub const MESSAGE: &str = "wisp:print";
const SCRIPT: &str = include_str!("print.js");
const MARGIN: f32 = 10. / 25.4;
const MOST: usize = 1000;
/// Pictures that never arrive must not hold up the page for ever.
const PATIENCE: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub enum Step {
    /// The user chose a printer. Sheets of a web page go to `sheets`.
    Ready(Plan),
    Asked(String),
    Again,
    Picture(Option<RgbaImage>),
    Sheet(usize),
    Done(Result<(), String>),
}

#[derive(Debug)]
pub struct Plan {
    /// Printable part of the paper in units of 1/96 inch.
    area: (f32, f32),
    range: (usize, usize),
    sheets: SyncSender<Sheet>,
}

/// Rows from bottom to top, 24 bits per pixel, as every printer driver accepts.
#[derive(Debug)]
struct Sheet {
    width: i32,
    height: i32,
    rows: Vec<u8>,
    /// Size on paper in units of 1/96 inch.
    size: (f32, f32),
}

pub struct Job {
    pub id: u64,
    pub text: String,
    stop: Arc<AtomicBool>,
    view: Option<WebView>,
    shot: Option<Shot>,
}

struct Shot {
    plan: Plan,
    scale: f32,
    before: (PhysicalSize<u32>, f32, f32),
    y: f64,
    sheet: usize,
    /// Top and height of the sheet inside the view, and the length of the page.
    cut: (f64, f64, f64),
    since: Instant,
}

impl Job {
    pub fn start(
        id: u64,
        owner: isize,
        title: String,
        view: WebView,
        sheets: Option<Arc<Sheets>>,
        proxy: EventLoopProxy<Event>,
    ) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let whole = sheets.is_some();
        std::thread::Builder::new()
            .name("Print".into())
            .spawn(move || {
                let result = work(id, owner, &title, sheets, &proxy, &stopped);
                let _ = proxy.send_event(Event::Print(id, Step::Done(result)));
            })
            .ok()?;
        Some(Self {
            id,
            text: "正在選擇印表機…".into(),
            stop,
            view: (!whole).then_some(view),
            shot: None,
        })
    }
    pub fn cancel(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.finish();
    }
    /// The page is laid out for paper and must not be shown.
    pub fn covers(&self) -> bool {
        self.shot.is_some()
    }
    pub fn view(&self) -> Option<&WebView> {
        self.view.as_ref()
    }
    pub fn step(
        &mut self,
        step: Step,
        proxy: &EventLoopProxy<Event>,
        runtime: &tokio::runtime::Runtime,
    ) {
        match step {
            Step::Ready(plan) => self.begin(plan, proxy),
            Step::Again => self.ask(proxy),
            Step::Asked(answer) => self.asked(&answer, proxy, runtime),
            Step::Picture(image) => self.picture(image, proxy),
            Step::Sheet(_) if self.shot.is_some() => self.next(proxy),
            Step::Sheet(n) => self.text = format!("正在列印第 {n} 頁…"),
            Step::Done(_) => {}
        }
    }
    fn script(&self, call: String, proxy: &EventLoopProxy<Event>) {
        let (id, proxy) = (self.id, proxy.clone());
        if let Some(view) = &self.view {
            view.evaluate_javascript(format!("{SCRIPT}({call})"), move |result| {
                let text = match result {
                    Ok(JSValue::String(text)) => text,
                    _ => "failed".into(),
                };
                let _ = proxy.send_event(Event::Print(id, Step::Asked(text)));
            });
        }
    }
    fn begin(&mut self, plan: Plan, proxy: &EventLoopProxy<Event>) {
        let Some(view) = self.view.clone() else {
            return;
        };
        let size = view.size();
        let before = (
            PhysicalSize::new(size.width as u32, size.height as u32),
            view.hidpi_scale_factor().get(),
            view.page_zoom(),
        );
        // Three pixels per unit are 288 dpi on paper.
        let scale = (4800. / plan.area.0.max(plan.area.1)).min(3.);
        self.shot = Some(Shot {
            scale,
            before,
            y: 0.,
            sheet: 1,
            cut: (0., 0., 0.),
            since: Instant::now(),
            plan,
        });
        self.text = "正在準備第 1 頁…".into();
        self.script("'begin'".into(), proxy);
    }
    fn ask(&mut self, proxy: &EventLoopProxy<Event>) {
        if let Some(shot) = &self.shot {
            let (w, h) = shot.plan.area;
            self.script(format!("'cut',{},[{w},{h}]", shot.y), proxy);
        }
    }
    fn asked(
        &mut self,
        answer: &str,
        proxy: &EventLoopProxy<Event>,
        runtime: &tokio::runtime::Runtime,
    ) {
        let (Some(shot), Some(view)) = (&mut self.shot, &self.view) else {
            return;
        };
        let id = self.id;
        if answer == "ok" {
            let (w, h) = shot.plan.area;
            view.set_page_zoom(1.);
            view.set_hidpi_scale_factor(Scale::new(shot.scale));
            view.resize(PhysicalSize::new(
                (w * shot.scale).round() as u32,
                (h * shot.scale).round() as u32,
            ));
            shot.since = Instant::now();
            return self.ask(proxy);
        }
        if answer == "wait" && shot.since.elapsed() < PATIENCE {
            let proxy = proxy.clone();
            runtime.spawn(async move {
                tokio::time::sleep(Duration::from_millis(30)).await;
                let _ = proxy.send_event(Event::Print(id, Step::Again));
            });
            return;
        }
        let mut numbers = answer.split(',').map(|n| n.parse::<f64>().ok());
        let (Some(Some(top)), Some(Some(height)), Some(Some(total))) =
            (numbers.next(), numbers.next(), numbers.next())
        else {
            return self.finish();
        };
        shot.cut = (top, height, total);
        if shot.sheet < shot.plan.range.0 {
            return self.next(proxy);
        }
        // The answer comes once fonts and pictures have arrived.
        let sender = proxy.clone();
        view.take_screenshot(None, move |image| {
            let _ = sender.send_event(Event::Print(id, Step::Picture(image.ok())));
        });
    }
    fn picture(&mut self, image: Option<RgbaImage>, proxy: &EventLoopProxy<Event>) {
        let Some(shot) = &mut self.shot else { return };
        let Some(image) = image else {
            return self.finish();
        };
        let (top, height, _) = shot.cut;
        let scale = shot.scale as f64;
        let from = (top.max(0.) * scale).round() as u32;
        let rows = ((height * scale).round() as u32).min(image.height().saturating_sub(from));
        let sheet = Sheet::new(image.as_raw(), image.width(), from, rows, shot.scale);
        drop(image);
        // The printer reports when it is ready for another sheet.
        if sheet.is_none_or(|sheet| shot.plan.sheets.send(sheet).is_err()) {
            self.finish();
        }
    }
    fn next(&mut self, proxy: &EventLoopProxy<Event>) {
        let Some(shot) = &mut self.shot else { return };
        shot.y += shot.cut.1;
        shot.sheet += 1;
        if shot.y >= shot.cut.2 - 1.
            || shot.sheet > shot.plan.range.1.min(MOST)
            || self.stop.load(Ordering::Relaxed)
        {
            return self.finish();
        }
        shot.since = Instant::now();
        self.text = format!("正在準備第 {} 頁…", shot.sheet);
        self.ask(proxy);
    }
    /// Give the page its window back. Dropping the plan ends the document.
    fn finish(&mut self) {
        let Some(shot) = self.shot.take() else { return };
        if let Some(view) = &self.view {
            let (size, scale, zoom) = shot.before;
            view.set_hidpi_scale_factor(Scale::new(scale));
            view.set_page_zoom(zoom);
            view.resize(size);
            view.evaluate_javascript(format!("{SCRIPT}('end')"), |_| {});
        }
    }
}

impl Sheet {
    /// Copy some rows of an RGBA picture. Transparent parts become paper.
    fn new(pixels: &[u8], width: u32, from: u32, rows: u32, scale: f32) -> Option<Self> {
        let line = width as usize * 4;
        let start = from as usize * line;
        let used = pixels.get(start..start + rows as usize * line)?;
        if used.is_empty() {
            return None;
        }
        let stride = (width as usize * 3).next_multiple_of(4);
        let mut out = Vec::with_capacity(stride * rows as usize);
        for row in used.chunks_exact(line).rev() {
            let end = out.len() + stride;
            for p in row.as_chunks::<4>().0 {
                let paper = 255 - p[3];
                let over = |c: u8| c.saturating_add(paper);
                out.extend_from_slice(&[over(p[2]), over(p[1]), over(p[0])]);
            }
            out.resize(end, 0);
        }
        Some(Self {
            width: width as i32,
            height: rows as i32,
            rows: out,
            size: (width as f32 / scale, rows as f32 / scale),
        })
    }
}

/// The part of the paper that the printer reaches, in its own pixels.
struct Paper {
    dc: HDC,
    dpi: (f32, f32),
    size: (f32, f32),
}

impl Drop for Paper {
    fn drop(&mut self) {
        // SAFETY: This value owns the device context.
        unsafe { DeleteDC(self.dc) };
    }
}

impl Paper {
    fn new(dc: HDC) -> Self {
        // SAFETY: `dc` is a printer context that this value now owns.
        let cap = |index: u32| unsafe { GetDeviceCaps(dc, index as i32) }.max(1) as f32;
        Self {
            dc,
            dpi: (cap(LOGPIXELSX as u32), cap(LOGPIXELSY as u32)),
            size: (cap(HORZRES as u32), cap(VERTRES as u32)),
        }
    }
    /// Left, top, width and height inside the margins.
    fn margins(&self) -> [f32; 4] {
        // SAFETY: `dc` is owned by this value.
        let cap = |index: u32| unsafe { GetDeviceCaps(self.dc, index as i32) }.max(0) as f32;
        let side = |margin: f32, offset: f32, whole: f32, reach: f32| {
            let start = (margin - offset).clamp(0., reach / 4.);
            let end = (whole - margin - offset).clamp(reach * 0.75, reach);
            (start, end - start)
        };
        let (x, w) = side(
            MARGIN * self.dpi.0,
            cap(PHYSICALOFFSETX as u32),
            cap(PHYSICALWIDTH as u32),
            self.size.0,
        );
        let (y, h) = side(
            MARGIN * self.dpi.1,
            cap(PHYSICALOFFSETY as u32),
            cap(PHYSICALHEIGHT as u32),
            self.size.1,
        );
        [x, y, w, h]
    }
    fn put(&self, sheet: &Sheet, x: f32, y: f32, w: f32, h: f32) -> bool {
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: sheet.width,
            biHeight: sheet.height,
            biPlanes: 1,
            biBitCount: 24,
            biCompression: BI_RGB,
            ..Default::default()
        };
        // SAFETY: `rows` holds exactly the padded rows the header describes, and
        // every pointer is valid during its call.
        unsafe {
            if StartPage(self.dc) <= 0 {
                return false;
            }
            SetStretchBltMode(self.dc, HALFTONE);
            let done = StretchDIBits(
                self.dc,
                x.round() as i32,
                y.round() as i32,
                w.round() as i32,
                h.round() as i32,
                0,
                0,
                sheet.width,
                sheet.height,
                sheet.rows.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            EndPage(self.dc) > 0 && done != 0
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().filter(|c| *c != 0).chain([0]).collect()
}

/// A printer and a file that tests use instead of the dialog.
#[cfg(test)]
pub static TARGET: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

/// Ask for a printer. `None` when the user cancels.
fn choose(owner: isize, pages: Option<usize>) -> Option<(Paper, (usize, usize))> {
    #[cfg(test)]
    if TARGET.lock().unwrap().is_some() {
        let name = wide("Microsoft Print to PDF");
        // SAFETY: The name is terminated and outlives the call.
        let dc = unsafe {
            CreateDCW(
                std::ptr::null(),
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        return (!dc.is_null()).then(|| (Paper::new(dc), (1, pages.unwrap_or(MOST))));
    }
    let last = pages.unwrap_or(MOST).min(u16::MAX as usize) as u16;
    let mut dialog = PRINTDLGW {
        lStructSize: size_of::<PRINTDLGW>() as u32,
        hwndOwner: owner as _,
        Flags: PD_RETURNDC | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE,
        nFromPage: 1,
        nToPage: last,
        nMinPage: 1,
        nMaxPage: last,
        nCopies: 1,
        ..Default::default()
    };
    // SAFETY: The structure is complete, and Windows hands over the memory
    // handles and the context that it returns.
    unsafe {
        let chosen = PrintDlgW(&mut dialog) != 0;
        for handle in [dialog.hDevMode, dialog.hDevNames] {
            if !handle.is_null() {
                GlobalFree(handle);
            }
        }
        if !chosen || dialog.hDC.is_null() {
            return None;
        }
    }
    let range = if dialog.Flags & PD_PAGENUMS != 0 {
        (dialog.nFromPage as usize, dialog.nToPage as usize)
    } else {
        (1, last as usize)
    };
    Some((Paper::new(dialog.hDC), range))
}

fn work(
    id: u64,
    owner: isize,
    title: &str,
    sheets: Option<Arc<Sheets>>,
    proxy: &EventLoopProxy<Event>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let Some((paper, range)) = choose(owner, sheets.as_ref().map(|s| s.sizes.len())) else {
        return Ok(());
    };
    let name = wide(&title.chars().take(100).collect::<String>());
    #[cfg(test)]
    let output = TARGET
        .lock()
        .unwrap()
        .as_ref()
        .map(|path| wide(&path.to_string_lossy()));
    #[cfg(not(test))]
    let output: Option<Vec<u16>> = None;
    let info = DOCINFOW {
        cbSize: size_of::<DOCINFOW>() as i32,
        lpszDocName: name.as_ptr(),
        lpszOutput: output
            .as_ref()
            .map_or(std::ptr::null(), |path| path.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Every string in `info` is terminated and outlives the call. A
    // printer that writes a file may ask for its name here.
    if unsafe { StartDocW(paper.dc, &info) } <= 0 {
        // SAFETY: Reads the error of the call above on the same thread.
        return match unsafe { GetLastError() } {
            ERROR_CANCELLED => Ok(()),
            code => Err(format!("印表機無法開始列印（{code}）")),
        };
    }
    let result = match sheets {
        Some(sheets) => document(id, &paper, &sheets, range, proxy, stop),
        None => page(id, &paper, range, proxy, stop),
    };
    // SAFETY: The document was started on this context.
    unsafe {
        if result.is_ok() && !stop.load(Ordering::Relaxed) {
            if EndDoc(paper.dc) <= 0 {
                return Err("印表機沒有完成列印".into());
            }
        } else {
            AbortDoc(paper.dc);
        }
    }
    result
}

const FAILED: &str = "印表機沒有接受這一頁";

fn page(
    id: u64,
    paper: &Paper,
    range: (usize, usize),
    proxy: &EventLoopProxy<Event>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let [x, y, w, h] = paper.margins();
    let (sheets, incoming): (_, Receiver<Sheet>) = sync_channel(1);
    let plan = Plan {
        area: (
            (w / paper.dpi.0 * 96.).floor(),
            (h / paper.dpi.1 * 96.).floor(),
        ),
        range,
        sheets,
    };
    if proxy
        .send_event(Event::Print(id, Step::Ready(plan)))
        .is_err()
    {
        return Ok(());
    }
    let mut count = 0;
    for sheet in incoming {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let size = (
            sheet.size.0 / 96. * paper.dpi.0,
            sheet.size.1 / 96. * paper.dpi.1,
        );
        if !paper.put(&sheet, x, y, size.0.min(w), size.1.min(h)) {
            return Err(FAILED.into());
        }
        count += 1;
        let _ = proxy.send_event(Event::Print(id, Step::Sheet(count)));
    }
    if count == 0 && !stop.load(Ordering::Relaxed) {
        return Err("網頁無法排版成紙張".into());
    }
    Ok(())
}

fn document(
    id: u64,
    paper: &Paper,
    sheets: &Sheets,
    range: (usize, usize),
    proxy: &EventLoopProxy<Event>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let (reach_w, reach_h) = (paper.size.0 / paper.dpi.0, paper.size.1 / paper.dpi.1);
    for n in range.0.max(1)..=range.1.min(sheets.sizes.len()) {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let _ = proxy.send_event(Event::Print(id, Step::Sheet(n)));
        let (w, h) = sheets.sizes[n - 1];
        let (w, h) = (w / 96., h / 96.);
        // A wide page on tall paper is turned, so that it keeps its size.
        let turn = (w > h) != (reach_w > reach_h) && (w - h).abs() > 0.05;
        let dpi = paper.dpi.0.min(300.);
        let fits = |w: f32, h: f32| (reach_w / w).min(reach_h / h).min(1.);
        let scale = if turn { fits(h, w) } else { fits(w, h) };
        let pixels = (w * scale * dpi)
            .min(6000.)
            .min((36e6 * w / h).sqrt())
            .max(1.);
        let (mut width, mut height, mut rows) = sheets
            .draw(n - 1, pixels as u32, 0)
            .ok_or_else(|| format!("第 {n} 頁無法讀取"))?;
        let (mut w, mut h) = (w * scale, h * scale);
        if turn {
            rows = turned(&rows, width as usize, height as usize);
            (width, height, w, h) = (height, width, h, w);
        }
        let sheet = Sheet::new(&rows, width, 0, height, 1.).ok_or(FAILED)?;
        drop(rows);
        let put = paper.put(
            &sheet,
            (reach_w - w) / 2. * paper.dpi.0,
            (reach_h - h) / 2. * paper.dpi.1,
            w * paper.dpi.0,
            h * paper.dpi.1,
        );
        if !put {
            return Err(FAILED.into());
        }
    }
    Ok(())
}

/// Turn a picture a quarter to the left.
fn turned(pixels: &[u8], width: usize, height: usize) -> Vec<u8> {
    let pixels = pixels.as_chunks::<4>().0;
    let mut out = Vec::with_capacity(pixels.len() * 4);
    for x in (0..width).rev() {
        for y in 0..height {
            out.extend_from_slice(&pixels[y * width + x]);
        }
    }
    out
}

#[test]
fn sheets_are_padded_and_turned() {
    let pixels = [[1, 2, 3, 255], [4, 5, 6, 255], [7, 8, 9, 255], [0, 0, 0, 0]].concat();
    let sheet = Sheet::new(&pixels, 2, 0, 2, 2.).unwrap();
    assert_eq!(
        sheet.rows,
        [9, 8, 7, 255, 255, 255, 0, 0, 3, 2, 1, 6, 5, 4, 0, 0]
    );
    assert_eq!(sheet.size, (1., 1.));
    assert!(Sheet::new(&pixels, 2, 1, 2, 1.).is_none());
    let left = turned(&pixels, 2, 2);
    assert_eq!(left[..8], [4, 5, 6, 255, 0, 0, 0, 0]);
}
