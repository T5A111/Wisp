//! Translation of pages on this computer. The models come from Mozilla, once for each
//! language, and run in a hidden page. The text of a page never leaves the computer.
use super::delegate::Event;
use libservo::protocol_handler::{
    DoneChannel, FetchContext, ProtocolHandler, Request, ResourceFetchTiming, Response,
};
use libservo::{JSValue, WebView, WebViewDelegate, WebViewId};
use serde::Deserialize;
use std::{
    future::Future,
    io,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use url::Url;
use winit::event_loop::EventLoopProxy;

pub const SCHEME: &str = "wisp-translate";
const LIST: &str = "https://firefox.settings.services.mozilla.com/v1/buckets/main/collections/translations-models-v2/records";
const FILES: &str = "https://firefox-settings-attachments.cdn.mozilla.net/";
const PAGE: &str = include_str!("translate/page.js");
/// The engine takes about 300 MB, so it does not stay longer than needed.
const REST: Duration = Duration::from_secs(45);
/// How often a translated page is asked for new text.
const LOOK: Duration = Duration::from_millis(1000);
const KINDS: [&str; 5] = ["model", "lex", "vocab", "srcvocab", "trgvocab"];

/// Languages that Wisp translates into.
pub const TARGETS: [(&str, &str); 2] = [("zh-Hant", "繁體中文"), ("en", "English")];

/// From one language into another.
pub type Pair = (String, String);
/// The number of a text in its page, and the text.
type Texts = Vec<(u64, String)>;

#[derive(Debug)]
pub enum Step {
    Detected(WebViewId, String),
    Progress(u64, u64),
    Fetched(Result<(), String>),
    /// What the page of the engine says about itself.
    Engine(String),
    Crashed,
    /// A page wants these translated. Nothing if it did not answer.
    Asked(WebViewId, Option<Texts>),
    Done(WebViewId, Option<Texts>),
}

#[derive(Deserialize)]
struct List {
    data: Vec<Record>,
}
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Record {
    name: String,
    version: String,
    file_type: String,
    architecture: String,
    source_language: String,
    target_language: String,
    attachment: Attachment,
}
#[derive(Deserialize, Clone)]
struct Attachment {
    hash: String,
    size: u64,
    location: String,
}

/// The files of the best model that this version of Wisp can run.
fn choose(records: &[Record], pair: &Pair) -> Vec<Record> {
    let rank = |record: &Record| {
        // Versions with letters are for tests.
        let parts: Option<Vec<u32>> = record.version.split('.').map(|n| n.parse().ok()).collect();
        let parts = parts.filter(|parts| parts.first() == Some(&3))?;
        let size = ["tiny", "base", "base-memory"]
            .iter()
            .position(|a| *a == record.architecture)?;
        Some((size, parts))
    };
    let ours = |r: &&Record| r.source_language == pair.0 && r.target_language == pair.1;
    let Some(best) = records.iter().filter(ours).filter_map(rank).max() else {
        return vec![];
    };
    let same = |record: &&Record| rank(record).as_ref() == Some(&best);
    let files: Vec<_> = records.iter().filter(ours).filter(same).cloned().collect();
    let has = |kind: &str| files.iter().any(|file| file.file_type == kind);
    let whole = has("model") && (has("vocab") || has("srcvocab") && has("trgvocab"));
    if whole { files } else { vec![] }
}

/// Which models lead from one language to the other. English is between all others.
fn route(from: &str, to: &str) -> Vec<Pair> {
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    match (from, to) {
        // Only the characters differ.
        ("zh-Hans", "zh-Hant") | ("zh-Hant", "zh-Hans") => vec![],
        (_, "en") => vec![pair(from, "en")],
        ("en", _) => vec![pair("en", to)],
        _ => vec![pair(from, "en"), pair("en", to)],
    }
}

fn folder() -> Option<PathBuf> {
    // Tests keep them, because fetching them takes a while.
    #[cfg(test)]
    if let Some(path) = std::env::var_os("WISP_TEST_TRANSLATE") {
        return Some(path.into());
    }
    // All users of Wisp share them.
    Some(crate::browser::users::root()?.join("Translate"))
}
fn place(folder: &Path, pair: &Pair) -> PathBuf {
    folder.join(format!("{}-{}", pair.0, pair.1))
}

/// How much the fetched models take.
pub fn stored() -> u64 {
    let Some(folder) = folder() else { return 0 };
    let files = |path: PathBuf| path.read_dir().into_iter().flatten().flatten();
    files(folder)
        .flat_map(|pair| files(pair.path()))
        .filter_map(|file| Some(file.metadata().ok()?.len()))
        .sum()
}

fn problem(error: reqwest::Error) -> io::Error {
    io::Error::other(error.without_url().to_string())
}

async fn fetch(pairs: Vec<Pair>, proxy: EventLoopProxy<Event>) -> io::Result<()> {
    let folder = folder().ok_or(io::ErrorKind::NotFound)?;
    let client = reqwest::Client::builder()
        .user_agent("Wisp")
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(problem)?;
    let list = client.get(LIST).send().await.map_err(problem)?;
    let list = list
        .error_for_status()
        .map_err(problem)?
        .bytes()
        .await
        .map_err(problem)?;
    let list: List = serde_json::from_slice(&list)?;
    let mut wanted = vec![];
    for pair in pairs {
        let files = choose(&list.data, &pair);
        if files.is_empty() {
            return Err(io::Error::other("目前沒有這個語言的翻譯資料"));
        }
        wanted.push((pair, files));
    }
    let total = wanted
        .iter()
        .flat_map(|(_, files)| files)
        .map(|file| file.attachment.size)
        .sum();
    let mut got = 0;
    let mut told = Instant::now();
    let _ = proxy.send_event(Event::Translate(Step::Progress(0, total)));
    for (pair, files) in wanted {
        std::fs::create_dir_all(&folder)?;
        let part = tempfile::Builder::new()
            .prefix(".part")
            .tempdir_in(&folder)?;
        for file in &files {
            let Some(kind) = KINDS.iter().find(|kind| **kind == file.file_type) else {
                continue;
            };
            let url = format!("{FILES}{}", file.attachment.location);
            let mut response = client.get(url).send().await.map_err(problem)?;
            response = response.error_for_status().map_err(problem)?;
            let mut data = Vec::with_capacity(file.attachment.size.min(100 << 20) as usize);
            while let Some(chunk) = response.chunk().await.map_err(problem)? {
                got += chunk.len() as u64;
                data.extend_from_slice(&chunk);
                if data.len() as u64 > file.attachment.size {
                    break;
                }
                if told.elapsed() > Duration::from_millis(300) {
                    told = Instant::now();
                    let _ = proxy.send_event(Event::Translate(Step::Progress(got, total)));
                }
            }
            let hash = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &data);
            let hash: String = hash
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            if hash != file.attachment.hash {
                return Err(io::Error::other("下載的資料不完整"));
            }
            std::fs::write(part.path().join(kind), data)?;
            if *kind == "model" {
                std::fs::write(part.path().join("name"), &file.name)?;
            }
        }
        let place = place(&folder, &pair);
        if !place.exists() {
            std::fs::rename(part.path(), place)?;
        }
    }
    Ok(())
}

/// What the page of the engine may load. Its address contains a secret.
#[derive(Clone, Default)]
pub struct Desk(Arc<Mutex<(String, Vec<Pair>)>>);

impl Desk {
    fn open(&self, route: &[Pair]) -> Option<Url> {
        let token = super::pdf::secret()?;
        let url = Url::parse(&format!("{SCHEME}://{token}/engine")).ok()?;
        *self.0.lock().unwrap() = (token, route.to_vec());
        Some(url)
    }
    fn close(&self) {
        *self.0.lock().unwrap() = Default::default();
    }
    fn answer(&self, url: &Url) -> Option<(&'static str, Vec<u8>)> {
        let route = {
            let desk = self.0.lock().unwrap();
            if desk.0.is_empty() || url.host_str() != Some(&desk.0) {
                return None;
            }
            desk.1.clone()
        };
        let unpack = |data: &[u8]| zstd::decode_all(data).ok();
        const BYTES: &str = "application/octet-stream";
        let path: Vec<&str> = url.path_segments()?.collect();
        match path[..] {
            ["engine"] => {
                let glue = format!("<script>{}</script>", include_str!("translate/bergamot.js"));
                let page = include_str!("translate/engine.html")
                    .replace("<script src=\"bergamot.js\"></script>", &glue);
                Some(("text/html", page.into_bytes()))
            }
            ["engine.wasm"] => Some((
                BYTES,
                unpack(include_bytes!("translate/bergamot.wasm.zst"))?,
            )),
            ["models"] => {
                let folder = folder()?;
                let models: Vec<_> = route
                    .iter()
                    .enumerate()
                    .map(|(i, pair)| {
                        let place = place(&folder, pair);
                        let name = std::fs::read_to_string(place.join("name")).unwrap_or_default();
                        let files = KINDS.iter().filter(|kind| place.join(kind).is_file());
                        let alpha = !name.ends_with("intgemm8.bin");
                        serde_json::json!({
                            "pair": i,
                            "from": pair.0,
                            "to": pair.1,
                            "files": files.collect::<Vec<_>>(),
                            "precision": if alpha { "int8shiftAlphaAll" } else { "int8shiftAll" },
                        })
                    })
                    .collect();
                Some(("application/json", serde_json::to_vec(&models).ok()?))
            }
            ["model", pair, kind] => {
                let pair = route.get(pair.parse::<usize>().ok()?)?;
                let kind = KINDS.iter().find(|known| **known == kind)?;
                let data = std::fs::read(place(&folder()?, pair).join(kind)).ok()?;
                Some((BYTES, unpack(&data)?))
            }
            _ => None,
        }
    }
}

impl ProtocolHandler for Desk {
    fn load<'a>(
        &'a self,
        request: &'a mut Request,
        _: &mut DoneChannel,
        _: &FetchContext,
    ) -> Pin<Box<dyn Future<Output = Response> + Send + 'a>> {
        let url = request.current_url();
        let timing = ResourceFetchTiming::new(request.timing_type());
        let desk = self.clone();
        Box::pin(async move {
            let asked = url.as_url().clone();
            let answer = tokio::task::spawn_blocking(move || desk.answer(&asked)).await;
            match answer.ok().flatten() {
                Some((kind, body)) => super::pdf::reply(url, timing, 200, kind, body),
                None => super::pdf::reply(url, timing, 404, "text/plain", vec![]),
            }
        })
    }
    fn is_fetchable(&self) -> bool {
        true
    }
    fn is_secure(&self) -> bool {
        true
    }
}

/// The page of the engine shows nothing and asks for nothing.
pub struct Quiet(pub EventLoopProxy<Event>);
impl WebViewDelegate for Quiet {
    fn notify_crashed(&self, _: WebView, _: String, _: Option<String>) {
        let _ = self.0.send_event(Event::Translate(Step::Crashed));
    }
}

#[derive(PartialEq, Debug)]
enum State {
    Detecting,
    /// Until the models are there.
    Fetching,
    /// Ask the page at this time.
    Look(Instant),
    /// The page is thinking.
    Page,
    Waiting(Texts),
    Engine,
    Answered(Texts),
}
struct Job {
    view: WebViewId,
    host: Option<String>,
    from: String,
    to: String,
    state: State,
}
struct Engine {
    view: WebView,
    route: Vec<Pair>,
    ready: bool,
    busy: bool,
    /// Used the last time, or asked whether it is ready.
    at: Instant,
}

pub struct Translator {
    proxy: EventLoopProxy<Event>,
    desk: Desk,
    jobs: Vec<Job>,
    engine: Option<Engine>,
}

/// JSON from a page, which may hold anything.
fn texts(result: Result<JSValue, libservo::JavaScriptEvaluationError>) -> Option<Texts> {
    let text = match result {
        Ok(JSValue::String(text)) => text,
        other => {
            eprintln!("Translation: {other:?}");
            return None;
        }
    };
    let texts: Texts = serde_json::from_str(&text).ok()?;
    (texts.iter().map(|(_, text)| text.len()).sum::<usize>() < 1 << 18).then_some(texts)
}

/// Chinese text has full-width punctuation, which the models do not always write.
fn punctuate(text: &str) -> String {
    let mut last = ' ';
    text.chars()
        .map(|c| {
            let after_han = ('\u{4e00}'..='\u{9fff}').contains(&last);
            last = c;
            match c {
                ',' if after_han => '，',
                '?' if after_han => '？',
                '!' if after_han => '！',
                ':' if after_han => '：',
                _ => c,
            }
        })
        .collect()
}

/// Between simplified and traditional characters.
fn convert(text: &str, to: &str) -> String {
    use windows_sys::Win32::Globalization as win;
    let way = if to == "zh-Hant" {
        win::LCMAP_TRADITIONAL_CHINESE
    } else {
        win::LCMAP_SIMPLIFIED_CHINESE
    };
    let text: Vec<u16> = text.encode_utf16().collect();
    let locale: Vec<u16> = "zh-CN\0".encode_utf16().collect();
    let Ok(length) = i32::try_from(text.len()) else {
        return String::new();
    };
    // Each character stays one character.
    let mut out = vec![0u16; text.len()];
    // SAFETY: Both buffers have `length` units and the name ends with a zero.
    let count = unsafe {
        win::LCMapStringEx(
            locale.as_ptr(),
            way,
            text.as_ptr(),
            length,
            out.as_mut_ptr(),
            length,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    String::from_utf16_lossy(&out[..usize::try_from(count).unwrap_or(0)])
}

/// What the user is told.
type Note = Option<String>;

impl Translator {
    pub fn new(proxy: EventLoopProxy<Event>, desk: Desk) -> Self {
        Self {
            proxy,
            desk,
            jobs: vec![],
            engine: None,
        }
    }
    pub fn translates(&self, view: WebViewId) -> bool {
        self.jobs.iter().any(|job| job.view == view)
    }
    /// The user wants this page translated, or its own text again.
    pub fn toggle(&mut self, view: &WebView, to: &str) {
        let id = view.id();
        if let Some(i) = self.jobs.iter().position(|job| job.view == id) {
            self.jobs.remove(i);
            view.evaluate_javascript(format!("{PAGE}('stop')"), |_| {});
            return;
        }
        self.jobs.push(Job {
            view: id,
            host: view.url().and_then(|url| url.host_str().map(Into::into)),
            from: String::new(),
            to: to.into(),
            state: State::Detecting,
        });
        let proxy = self.proxy.clone();
        view.evaluate_javascript(format!("{PAGE}('detect')"), move |result| {
            let language = match result {
                Ok(JSValue::String(language)) => language,
                _ => String::new(),
            };
            let _ = proxy.send_event(Event::Translate(Step::Detected(id, language)));
        });
    }
    /// Models can only be removed while nothing uses them.
    pub fn clear(&mut self) -> io::Result<()> {
        self.jobs.clear();
        self.end();
        match folder().map(std::fs::remove_dir_all) {
            Some(Err(error)) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
    fn end(&mut self) {
        self.engine = None;
        self.desk.close();
    }
    fn drop_jobs(&mut self, message: String) -> Note {
        self.jobs.clear();
        self.end();
        Some(message)
    }

    pub fn step(&mut self, step: Step, runtime: &tokio::runtime::Runtime) -> Note {
        let now = Instant::now();
        let job = |jobs: &mut Vec<Job>, id| jobs.iter().position(|job: &Job| job.view == id);
        match step {
            Step::Detected(id, from) => {
                let i = job(&mut self.jobs, id)?;
                let known = (2..=8).contains(&from.len())
                    && from.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-');
                if !known || from == self.jobs[i].to {
                    let same = known;
                    self.jobs.remove(i);
                    return Some(if same {
                        "這個網頁已經是要翻譯成的語言，可在「設定 → 一般」變更".into()
                    } else {
                        "這個網頁沒有可以翻譯的文字".into()
                    });
                }
                self.jobs[i].from = from;
                let folder = folder()?;
                let mut missing = route(&self.jobs[i].from, &self.jobs[i].to);
                missing.retain(|pair| !place(&folder, pair).is_dir());
                if missing.is_empty() {
                    self.jobs[i].state = State::Look(now);
                    return Some("正在翻譯…".into());
                }
                let others = self.jobs.iter().any(|job| job.state == State::Fetching);
                self.jobs[i].state = State::Fetching;
                if others {
                    // Its own models may still be missing afterwards, so it is asked again.
                    return Some("正在下載翻譯資料…".into());
                }
                self.fetch(missing, runtime);
                Some("正在準備翻譯資料…".into())
            }
            Step::Progress(got, total) => {
                let waits = self.jobs.iter().any(|job| job.state == State::Fetching);
                let part = |bytes: u64| bytes as f64 / 1e6;
                waits.then(|| {
                    format!(
                        "正在從 Mozilla 下載翻譯資料　{:.0} / {:.0} MB（只需一次）",
                        part(got),
                        part(total)
                    )
                })
            }
            Step::Fetched(result) => {
                if let Err(error) = result {
                    self.jobs.retain(|job| job.state != State::Fetching);
                    return Some(format!("無法下載翻譯資料：{error}"));
                }
                let folder = folder()?;
                let mut missing = vec![];
                for job in self
                    .jobs
                    .iter_mut()
                    .filter(|job| job.state == State::Fetching)
                {
                    let mut left = route(&job.from, &job.to);
                    left.retain(|pair| !place(&folder, pair).is_dir());
                    if left.is_empty() {
                        job.state = State::Look(now);
                    }
                    missing.extend(left);
                }
                if !missing.is_empty() {
                    self.fetch(missing, runtime);
                }
                Some("正在翻譯…".into())
            }
            Step::Engine(state) => {
                let engine = self.engine.as_mut()?;
                engine.busy = false;
                if state == "ready" {
                    engine.ready = true;
                } else if state.starts_with("failed") {
                    eprintln!("Translation: {state}");
                    return self.drop_jobs("無法啟動翻譯引擎".into());
                }
                None
            }
            Step::Crashed => self.drop_jobs("翻譯引擎意外結束，請再試一次".into()),
            Step::Asked(id, asked) => {
                let i = job(&mut self.jobs, id)?;
                let job = &mut self.jobs[i];
                if job.state != State::Page {
                    return None;
                }
                job.state = match asked {
                    Some(texts) if !texts.is_empty() => State::Waiting(texts),
                    _ => State::Look(now + LOOK),
                };
                None
            }
            Step::Done(id, done) => {
                if let Some(engine) = &mut self.engine {
                    engine.busy = false;
                    engine.at = now;
                }
                let i = job(&mut self.jobs, id)?;
                let Some(mut done) = done else {
                    return self.drop_jobs("翻譯時發生錯誤".into());
                };
                if self.jobs[i].to.starts_with("zh") {
                    done.iter_mut()
                        .for_each(|(_, text)| *text = punctuate(text));
                }
                self.jobs[i].state = State::Answered(done);
                None
            }
        }
    }
    /// Do what can be done now. Returns when to come back.
    pub fn poll<'a>(
        &mut self,
        page: impl Fn(WebViewId) -> Option<&'a WebView>,
        shows: impl Fn(WebViewId) -> bool,
        make: impl FnOnce(Url) -> WebView,
    ) -> Option<Instant> {
        if self.jobs.is_empty() && self.engine.is_none() {
            return None;
        }
        let now = Instant::now();
        let mut due: Option<Instant> = None;
        let mut soon = |at: Instant| due = Some(due.map_or(at, |due| due.min(at)));
        // A page of another site is not translated without being asked for.
        self.jobs.retain(|job| {
            let url = page(job.view).and_then(WebView::url);
            url.is_some_and(|url| url.host_str() == job.host.as_deref())
        });
        for job in &mut self.jobs {
            let answers = match &mut job.state {
                State::Look(at) if !shows(job.view) => {
                    // Hidden pages wait. Showing one wakes the loop.
                    *at = now;
                    continue;
                }
                State::Look(at) if *at > now => {
                    soon(*at);
                    continue;
                }
                State::Look(_) => vec![],
                State::Answered(texts) => std::mem::take(texts),
                State::Waiting(texts) if route(&job.from, &job.to).is_empty() => {
                    let mut texts = std::mem::take(texts);
                    texts
                        .iter_mut()
                        .for_each(|(_, text)| *text = convert(text, &job.to));
                    texts
                }
                _ => continue,
            };
            job.state = State::Page;
            let (id, proxy) = (job.view, self.proxy.clone());
            let answers = serde_json::to_string(&answers).unwrap_or_default();
            let script = format!("{PAGE}('next','{}','{}',{answers})", job.from, job.to);
            if let Some(view) = page(id) {
                view.evaluate_javascript(script, move |result| {
                    let _ = proxy.send_event(Event::Translate(Step::Asked(id, texts(result))));
                });
            }
        }
        let waiting = |job: &&mut Job| matches!(job.state, State::Waiting(_));
        let Some(job) = self.jobs.iter_mut().find(waiting) else {
            let rests = |engine: &mut Engine| !engine.busy && engine.at + REST <= now;
            if self.engine.take_if(rests).is_some() {
                self.desk.close();
            }
            if let Some(engine) = &self.engine {
                soon(engine.at + REST);
            }
            return due;
        };
        let wanted = route(&job.from, &job.to);
        if self
            .engine
            .as_ref()
            .is_some_and(|e| e.route != wanted && !e.busy)
        {
            self.engine = None;
        }
        let Some(engine) = &mut self.engine else {
            if let Some(url) = self.desk.open(&wanted) {
                let view = make(url);
                self.engine = Some(Engine {
                    view,
                    route: wanted,
                    ready: false,
                    busy: false,
                    at: now,
                });
                soon(now + Duration::from_millis(100));
            }
            return due;
        };
        if engine.busy {
            return due;
        }
        let proxy = self.proxy.clone();
        if engine.ready {
            let State::Waiting(asked) = std::mem::replace(&mut job.state, State::Engine) else {
                return due;
            };
            let id = job.view;
            let script = format!(
                "translate({})",
                serde_json::to_string(&asked).unwrap_or_default()
            );
            engine.view.evaluate_javascript(script, move |result| {
                let _ = proxy.send_event(Event::Translate(Step::Done(id, texts(result))));
            });
            engine.busy = true;
        } else if engine.at + Duration::from_millis(100) <= now {
            engine.at = now;
            engine.busy = true;
            let script = "typeof state==='string'?state:''";
            engine.view.evaluate_javascript(script, move |result| {
                let state = match result {
                    Ok(JSValue::String(state)) => state,
                    _ => String::new(),
                };
                let _ = proxy.send_event(Event::Translate(Step::Engine(state)));
            });
        } else {
            soon(engine.at + Duration::from_millis(100));
        }
        due
    }
    fn fetch(&self, pairs: Vec<Pair>, runtime: &tokio::runtime::Runtime) {
        let proxy = self.proxy.clone();
        runtime.spawn(async move {
            let result = fetch(pairs, proxy.clone())
                .await
                .map_err(|error| error.to_string());
            let _ = proxy.send_event(Event::Translate(Step::Fetched(result)));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_are_chosen() {
        let file = |version: &str, architecture: &str, kind: &str| Record {
            name: format!("{version}{architecture}"),
            version: version.into(),
            file_type: kind.into(),
            architecture: architecture.into(),
            source_language: "ja".into(),
            target_language: "en".into(),
            attachment: Attachment {
                hash: String::new(),
                size: 1,
                location: String::new(),
            },
        };
        let pair = ("ja".to_owned(), "en".to_owned());
        let mut list = vec![];
        for (version, architecture) in [
            ("3.0", "base"),
            ("3.1", "base-memory"),
            ("3.0", "base-memory"),
            ("4.0", "base-memory"),
            ("3.2a1", "base-memory"),
        ] {
            list.extend(["model", "lex", "vocab"].map(|kind| file(version, architecture, kind)));
        }
        let names: Vec<_> = choose(&list, &pair)
            .into_iter()
            .map(|file| file.name)
            .collect();
        assert_eq!(names, ["3.1base-memory"; 3]);
        list.retain(|file| file.file_type != "vocab");
        assert!(choose(&list, &pair).is_empty());
        assert_eq!(route("ja", "zh-Hant").len(), 2);
        assert_eq!(
            route("en", "zh-Hant"),
            [("en".to_owned(), "zh-Hant".to_owned())]
        );
    }

    #[test]
    fn chinese_text_is_adjusted() {
        assert_eq!(
            convert("这是<b id=\"1\">简体</b>中文", "zh-Hant"),
            "這是<b id=\"1\">簡體</b>中文"
        );
        assert_eq!(convert("這是繁體", "zh-Hans"), "这是繁体");
        assert_eq!(
            punctuate("擴大,人們 1,000 ok, 好?"),
            "擴大，人們 1,000 ok, 好？"
        );
    }
}
