//! PDF documents. A page of Wisp's own takes the place of the response and asks
//! for one rendered page at a time. Windows reads and draws the document.
use super::delegate::Event;
use bytes::Bytes;
use libservo::WebViewId;
use libservo::protocol_handler::{
    DoneChannel, FetchContext, HttpStatus, NetworkError, ProtocolHandler, Request,
    ResourceFetchTiming, Response, ResponseBody,
};
use net::wisp_downloads::{Download, Page};
use std::{
    collections::HashMap,
    io,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex as Turn, mpsc::channel, watch};
use url::Url;
use windows::{
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Storage::Streams::{
        DataReader, DataWriter, IRandomAccessStream, InMemoryRandomAccessStream, InputStreamOptions,
    },
    core::{GUID, HSTRING, Interface},
};
use windows_future::IAsyncOperation;
use winit::event_loop::EventLoopProxy;

pub const SCHEME: &str = "wisp-pdf";
/// The whole file stays in memory while it is open. Larger files are saved.
const LARGEST: u64 = 256 << 20;
const BMP: GUID = GUID::from_u128(0x69be8bb4_d66d_47c8_865a_ed1589433782);
/// HRESULT of ERROR_WRONG_PASSWORD.
const LOCKED: i32 = 0x8007052B_u32 as i32;

/// An opened document. Sizes are in units of 1/96 inch.
pub struct Sheets {
    pdf: PdfDocument,
    pub sizes: Vec<(f32, f32)>,
}

impl std::fmt::Debug for Sheets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} pages", self.sizes.len())
    }
}

#[derive(Clone)]
enum State {
    Loading,
    Locked { wrong: bool },
    Failed { whole: bool },
    Ready(Arc<Sheets>),
}

struct Doc {
    webview: Option<WebViewId>,
    order: u64,
    framed: bool,
    /// The tab has shown its address.
    shown: AtomicBool,
    url: Url,
    name: Option<String>,
    downgraded: bool,
    total: Option<u64>,
    got: AtomicU64,
    file: InMemoryRandomAccessStream,
    state: watch::Sender<State>,
    /// Only one page is drawn at a time, which bounds the memory in use.
    turn: Turn<()>,
}

type Docs = Arc<Mutex<HashMap<String, Arc<Doc>>>>;

#[derive(Clone)]
pub struct Shelf {
    docs: Docs,
    proxy: EventLoopProxy<Event>,
}

impl Shelf {
    pub fn new(proxy: EventLoopProxy<Event>) -> Self {
        Self {
            docs: Docs::default(),
            proxy,
        }
    }
    /// Forget the documents of closed and hibernated tabs.
    pub fn keep(&self, open: impl Fn(WebViewId) -> bool) {
        let mut docs = self.docs.lock().unwrap();
        docs.retain(|_, doc| doc.webview.is_some_and(&open));
    }
    /// A tab shows `now`. A document that is still loading has no address yet.
    pub fn moved(&self, view: WebViewId, now: &Url) {
        let mut docs = self.docs.lock().unwrap();
        let top = |doc: &Doc| doc.webview == Some(view) && !doc.framed;
        let current = docs
            .values()
            .filter(|doc| top(doc) && same(&doc.url, now))
            .max_by_key(|doc| doc.order)
            .cloned();
        if let Some(doc) = &current {
            doc.shown.store(true, Ordering::Relaxed);
        }
        let from = current.map(|doc| doc.order);
        docs.retain(|_, doc| {
            !top(doc)
                || match from {
                    Some(from) => doc.order >= from,
                    None => !doc.shown.load(Ordering::Relaxed),
                }
        });
    }
    /// The tab began another page, so frames of the last one are gone.
    pub fn started(&self, view: WebViewId) {
        let mut docs = self.docs.lock().unwrap();
        docs.retain(|_, doc| doc.webview != Some(view) || !doc.framed);
    }
    /// The document that fills the tab.
    pub fn sheets(&self, view: WebViewId, url: &Url) -> Option<Arc<Sheets>> {
        let docs = self.docs.lock().unwrap();
        let doc = docs
            .values()
            .filter(|doc| doc.webview == Some(view) && !doc.framed && same(&doc.url, url))
            .max_by_key(|doc| doc.order)?;
        doc.sheets()
    }
    pub fn is_empty(&self) -> bool {
        self.docs.lock().unwrap().is_empty()
    }

    /// Runs on a network thread, before the body arrives.
    pub fn open(&self, download: Download) -> Result<Page, Download> {
        if download.total.is_some_and(|total| total > LARGEST) {
            return Err(download);
        }
        let (Some(token), Some(nonce), Ok(file)) =
            (secret(), secret(), InMemoryRandomAccessStream::new())
        else {
            return Err(download);
        };
        let title = title(&download);
        let Download {
            webview,
            url,
            name,
            total,
            framed,
            downgraded,
            mut body,
            ..
        } = download;
        static ORDER: AtomicU64 = AtomicU64::new(0);
        let doc = Arc::new(Doc {
            webview,
            order: ORDER.fetch_add(1, Ordering::Relaxed),
            framed,
            shown: AtomicBool::new(false),
            url,
            name,
            downgraded,
            total,
            got: AtomicU64::new(0),
            file,
            state: watch::channel(State::Loading).0,
            turn: Turn::new(()),
        });
        let weak = Arc::downgrade(&doc);
        self.docs.lock().unwrap().insert(token.clone(), doc);
        tokio::spawn(async move {
            // Dropping the document stops its transfer.
            while let Some(chunk) = body.recv().await {
                let Some(doc) = weak.upgrade() else { return };
                let stored = match chunk {
                    Ok(chunk) => doc.store(&chunk),
                    Err(_) => false,
                };
                if !stored {
                    let _ = doc.state.send_replace(State::Failed { whole: false });
                    return;
                }
            }
            let Some(doc) = weak.upgrade() else { return };
            if doc
                .total
                .is_some_and(|total| total != doc.got.load(Ordering::Relaxed))
            {
                let _ = doc.state.send_replace(State::Failed { whole: false });
                return;
            }
            let _ = tokio::task::spawn_blocking(move || doc.read(None)).await;
        });
        let html = include_str!("pdf.html")
            .replace("{{token}}", &token)
            .replace("{{nonce}}", &nonce)
            .replace("{{title}}", &escape(&title));
        let policy = format!(
            "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}' 'unsafe-inline'; connect-src {SCHEME}:; base-uri 'none'; form-action 'none'"
        );
        Ok(Page { html, policy })
    }
}

fn same(a: &Url, b: &Url) -> bool {
    a[..url::Position::AfterQuery] == b[..url::Position::AfterQuery]
}

pub(super) fn secret() -> Option<String> {
    let mut bytes = [0; 16];
    let random = rustls::crypto::aws_lc_rs::default_provider().secure_random;
    random.fill(&mut bytes).ok()?;
    Some(format!("{:032x}", u128::from_ne_bytes(bytes)))
}

fn title(download: &Download) -> String {
    let last = download
        .url
        .path_segments()
        .and_then(|mut parts| parts.next_back())
        .unwrap_or_default();
    let decoded = percent_encoding::percent_decode_str(last).decode_utf8_lossy();
    let name = download.name.as_deref().unwrap_or(&decoded);
    if name.trim().is_empty() {
        "PDF".into()
    } else {
        name.chars().filter(|c| !c.is_control()).take(200).collect()
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

static USED: AtomicBool = AtomicBool::new(false);

/// End the process, once nothing is left to save. After it has drawn a page, the
/// PDF component of Windows fails while its libraries unload, and Windows would
/// report every normal exit as a crash.
pub fn leave(error: Option<&dyn std::error::Error>) {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    if USED.load(Ordering::Relaxed) {
        if let Some(error) = error {
            eprintln!("Error: {error}");
        }
        // SAFETY: The handle of the current process is always valid.
        unsafe { TerminateProcess(GetCurrentProcess(), error.is_some().into()) };
    }
}

fn open(
    file: &InMemoryRandomAccessStream,
    password: Option<&str>,
) -> windows::core::Result<Sheets> {
    USED.store(true, Ordering::Relaxed);
    let file = file.CloneStream()?;
    file.Seek(0)?;
    let pdf = match password {
        None => PdfDocument::LoadFromStreamAsync(&file)?.join()?,
        Some(key) => {
            PdfDocument::LoadFromStreamWithPasswordAsync(&file, &HSTRING::from(key))?.join()?
        }
    };
    let sizes = (0..pdf.PageCount()?)
        .map(|i| {
            let page = pdf.GetPage(i)?;
            let size = page.Size()?;
            let _ = page.Close();
            Ok((size.Width.max(1.), size.Height.max(1.)))
        })
        .collect::<windows::core::Result<Vec<_>>>()?;
    Ok(Sheets { pdf, sizes })
}

impl Doc {
    fn sheets(&self) -> Option<Arc<Sheets>> {
        match &*self.state.borrow() {
            State::Ready(sheets) => Some(sheets.clone()),
            _ => None,
        }
    }
    fn store(&self, chunk: &[u8]) -> bool {
        let got = self.got.load(Ordering::Relaxed) + chunk.len() as u64;
        if got > LARGEST {
            return false;
        }
        let stored = (|| {
            let writer = DataWriter::CreateDataWriter(&self.file)?;
            writer.WriteBytes(chunk)?;
            writer
                .StoreAsync()?
                .cast::<IAsyncOperation<u32>>()?
                .join()?;
            writer.DetachStream()
        })();
        self.got.store(got, Ordering::Relaxed);
        stored.is_ok()
    }
    fn read(&self, password: Option<&str>) {
        let opened = open(&self.file, password);
        let state = match opened {
            Ok(sheets) if !sheets.sizes.is_empty() => State::Ready(Arc::new(sheets)),
            Err(error) if error.code().0 == LOCKED => State::Locked {
                wrong: password.is_some(),
            },
            _ => State::Failed { whole: true },
        };
        self.state.send_replace(state);
    }
    /// The whole file in pieces, as a download.
    fn save(self: &Arc<Self>) -> Option<Download> {
        if matches!(
            *self.state.borrow(),
            State::Loading | State::Failed { whole: false }
        ) {
            return None;
        }
        let (sender, body) = channel(4);
        let total = self.got.load(Ordering::Relaxed);
        let doc = self.clone();
        tokio::spawn(async move {
            let mut at = 0;
            while at < total {
                let size = (total - at).min(1 << 20);
                let piece = bytes_at(&doc.file, at, size as u32)
                    .map(Bytes::from)
                    .map_err(|error| io::Error::other(error.message()));
                let failed = piece.is_err();
                if sender.send(piece).await.is_err() || failed {
                    return;
                }
                at += size;
            }
        });
        Some(Download {
            webview: self.webview,
            url: self.url.clone(),
            name: self.name.clone(),
            mime: Some("application/pdf".into()),
            total: Some(total),
            requested: true,
            framed: self.framed,
            downgraded: self.downgraded,
            resume: None,
            body,
        })
    }
}

fn bytes_at(
    stream: &InMemoryRandomAccessStream,
    at: u64,
    size: u32,
) -> windows::core::Result<Vec<u8>> {
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(at)?)?;
    reader.SetInputStreamOptions(InputStreamOptions::None)?;
    reader
        .LoadAsync(size)?
        .cast::<IAsyncOperation<u32>>()?
        .join()?;
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

impl Sheets {
    #[cfg(test)]
    pub fn load(bytes: &[u8]) -> windows::core::Result<Self> {
        let file = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&file)?;
        writer.WriteBytes(bytes)?;
        writer
            .StoreAsync()?
            .cast::<IAsyncOperation<u32>>()?
            .join()?;
        writer.DetachStream()?;
        open(&file, None)
    }
    /// Draw a page `width` pixels wide. Returns RGBA rows from top to bottom
    /// after `head` unused bytes.
    pub fn draw(&self, page: usize, width: u32, head: usize) -> Option<(u32, u32, Vec<u8>)> {
        let bitmap = (|| {
            let page = self.pdf.GetPage(page as u32)?;
            let options = PdfPageRenderOptions::new()?;
            options.SetDestinationWidth(width)?;
            options.SetBitmapEncoderId(BMP)?;
            options.SetIsIgnoringHighContrast(true)?;
            let stream = InMemoryRandomAccessStream::new()?;
            let target: IRandomAccessStream = stream.cast()?;
            page.RenderWithOptionsToStreamAsync(&target, &options)?
                .join()?;
            let _ = page.Close();
            let size = u32::try_from(stream.Size()?).unwrap_or(0);
            bytes_at(&stream, 0, size)
        })()
        .ok()?;
        rows(&bitmap, head)
    }
}

/// Decode the uncompressed 32-bit bitmap that Windows writes.
fn rows(bitmap: &[u8], head: usize) -> Option<(u32, u32, Vec<u8>)> {
    let number = |at: usize| Some(i32::from_le_bytes(bitmap.get(at..at + 4)?.try_into().ok()?));
    if bitmap.get(..2)? != b"BM" || bitmap.get(28..30)? != [32, 0] {
        return None;
    }
    let start = usize::try_from(number(10)?).ok()?;
    let width = usize::try_from(number(18)?).ok()?;
    let height = number(22)?;
    let lines = height.unsigned_abs() as usize;
    let stride = width.checked_mul(4)?;
    let size = stride.checked_mul(lines)?;
    let pixels = bitmap.get(start..start.checked_add(size)?)?;
    if size == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(head + size);
    out.resize(head, 0);
    let mut line = |row: &[u8]| {
        for pixel in row.as_chunks::<4>().0 {
            out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
        }
    };
    if height > 0 {
        pixels.chunks_exact(stride).rev().for_each(&mut line);
    } else {
        pixels.chunks_exact(stride).for_each(&mut line);
    }
    Some((width as u32, lines as u32, out))
}

impl ProtocolHandler for Shelf {
    fn load<'a>(
        &'a self,
        request: &'a mut Request,
        _: &mut DoneChannel,
        _: &FetchContext,
    ) -> Pin<Box<dyn Future<Output = Response> + Send + 'a>> {
        let url = request.current_url();
        let timing = ResourceFetchTiming::new(request.timing_type());
        let key = request
            .headers
            .get("x-key")
            .and_then(|key| key.to_str().ok())
            .map(|key| {
                percent_encoding::percent_decode_str(key)
                    .decode_utf8_lossy()
                    .into_owned()
            });
        let (token, rest) = url
            .path()
            .split_once('/')
            .map_or(("", String::new()), |(token, rest)| (token, rest.into()));
        let doc = self.docs.lock().unwrap().get(token).cloned();
        let width = url.query().and_then(|query| query.parse().ok());
        Box::pin(async move {
            let Some(doc) = doc else {
                return reply(url, timing, 404, "text/plain", vec![]);
            };
            if rest == "info" {
                let text = doc.info(key).await;
                return reply(url, timing, 200, "application/json", text.into_bytes());
            }
            if let Some(page) = rest.strip_prefix("page/") {
                let (Ok(page), Some(width), Some(sheets)) =
                    (page.parse::<usize>(), width, doc.sheets())
                else {
                    return reply(url, timing, 400, "text/plain", vec![]);
                };
                let _turn = doc.turn.lock().await;
                let width = u32::clamp(width, 1, 5000);
                let drawn = tokio::task::spawn_blocking(move || sheets.draw(page, width, 8)).await;
                let Ok(Some((w, h, mut pixels))) = drawn else {
                    return reply(url, timing, 500, "text/plain", vec![]);
                };
                pixels[..4].copy_from_slice(&w.to_le_bytes());
                pixels[4..8].copy_from_slice(&h.to_le_bytes());
                return reply(url, timing, 200, "application/octet-stream", pixels);
            }
            let event = match rest.as_str() {
                "save" => doc.save().map(Event::Download),
                "print" => doc
                    .sheets()
                    .zip(doc.webview)
                    .map(|(sheets, view)| Event::PrintSheets(view, sheets)),
                _ => None,
            };
            let sent = event.is_some_and(|event| self.proxy.send_event(event).is_ok());
            let status = if sent { 200 } else { 409 };
            reply(url, timing, status, "text/plain", vec![])
        })
    }
    fn is_fetchable(&self) -> bool {
        // An address contains a secret that only the viewer knows.
        true
    }
    fn is_secure(&self) -> bool {
        true
    }
}

impl Doc {
    async fn info(self: Arc<Self>, key: Option<String>) -> String {
        if let Some(key) = key
            && matches!(*self.state.borrow(), State::Locked { .. })
        {
            let doc = self.clone();
            let _ = tokio::task::spawn_blocking(move || doc.read(Some(&key))).await;
        }
        let mut state = self.state.subscribe();
        if matches!(*state.borrow(), State::Loading) {
            let _ = tokio::time::timeout(Duration::from_millis(300), state.changed()).await;
        }
        let text = match &*state.borrow() {
            State::Loading => format!(
                r#"{{"state":"loading","got":{},"total":{}}}"#,
                self.got.load(Ordering::Relaxed),
                self.total.unwrap_or(0)
            ),
            State::Locked { wrong } => format!(r#"{{"state":"locked","wrong":{wrong}}}"#),
            State::Failed { whole } => format!(r#"{{"state":"failed","whole":{whole}}}"#),
            State::Ready(sheets) => {
                let pages: Vec<String> = sheets
                    .sizes
                    .iter()
                    .map(|(w, h)| format!("[{w},{h}]"))
                    .collect();
                format!(r#"{{"state":"ready","pages":[{}]}}"#, pages.join(","))
            }
        };
        text
    }
}

pub(super) fn reply(
    url: servo_url::ServoUrl,
    timing: ResourceFetchTiming,
    status: u16,
    kind: &'static str,
    body: Vec<u8>,
) -> Response {
    let Ok(code) = http::StatusCode::from_u16(status) else {
        return Response::network_error(NetworkError::UnsupportedScheme);
    };
    let mut response = Response::new(url, timing);
    response.status = HttpStatus::from(code);
    response.headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static(kind),
    );
    response.headers.insert(
        http::header::CACHE_CONTROL,
        http::HeaderValue::from_static("no-store"),
    );
    *response.body.lock() = ResponseBody::Done(body);
    response
}

#[test]
fn bitmaps_are_checked() {
    let mut bmp = vec![0; 54];
    bmp[..2].copy_from_slice(b"BM");
    bmp[10] = 54;
    bmp[18] = 1;
    bmp[22] = 2;
    bmp[28] = 32;
    assert!(rows(&bmp, 0).is_none());
    bmp.extend([1, 2, 3, 0, 4, 5, 6, 0]);
    let (w, h, pixels) = rows(&bmp, 1).unwrap();
    assert_eq!((w, h), (1, 2));
    assert_eq!(pixels, [0, 6, 5, 4, 255, 3, 2, 1, 255]);
    bmp[18..22].copy_from_slice(&(-1i32).to_le_bytes());
    assert!(rows(&bmp, 0).is_none());
}
