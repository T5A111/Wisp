//! Hands navigation responses that should be saved, not shown, to the embedder.
//! The response keeps the cookies, referrer and origin of the page's own request.

use std::io;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use bytes::Bytes;
use content_security_policy::percent_encoding::percent_decode_str;
use futures::TryStreamExt;
use http::{HeaderMap, HeaderValue, StatusCode, header};
use net_traits::http_status::HttpStatus;
use net_traits::request::{Destination, Origin, Request, RequestMode};
use net_traits::response::{Response, ResponseBody};
use parking_lot::Mutex;
use servo_base::id::WebViewId;
use servo_url::ServoUrl;
use tokio::sync::mpsc::{Receiver, Sender, channel};

use crate::async_runtime::spawn_task;
use crate::decoder::Decoder;
use crate::fetch::methods::{Data, DoneChannel};

/// Fragment that Wisp's page script adds to the target of an `<a download>`.
pub const MARKER: &str = "wisp-download=";
/// How long a download requested by the user may take to reach the network.
const EXPECTED_FOR: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct Download {
    pub webview: Option<WebViewId>,
    /// The final URL, after redirects.
    pub url: url::Url,
    /// Untrusted name from the page or the server. It may contain anything.
    pub name: Option<String>,
    pub mime: Option<String>,
    pub total: Option<u64>,
    /// The user asked for this download in the browser's own interface.
    pub requested: bool,
    /// The document belongs to a frame inside a page.
    pub framed: bool,
    /// A secure page or link led to an insecure response.
    pub downgraded: bool,
    /// How to ask for the rest later, if the server can do that.
    pub resume: Option<Resume>,
    /// Dropping the receiver stops the transfer.
    pub body: Receiver<io::Result<Bytes>>,
}

/// What a request for the remaining bytes needs. The headers can hold cookies, so
/// they only go to the address they were made for.
#[derive(Clone)]
pub struct Resume {
    pub url: url::Url,
    pub headers: HeaderMap,
    /// Proves that the file did not change meanwhile.
    pub validator: HeaderValue,
}

impl std::fmt::Debug for Resume {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Resume")
    }
}

impl Resume {
    pub fn new(url: url::Url, request: &HeaderMap, response: &HeaderMap) -> Option<Self> {
        let ranges = response.get(header::ACCEPT_RANGES)?;
        if !ranges.as_bytes().eq_ignore_ascii_case(b"bytes") ||
            response.contains_key(header::CONTENT_ENCODING)
        {
            return None;
        }
        let strong = response
            .get(header::ETAG)
            .filter(|tag| tag.as_bytes().starts_with(b"\""));
        let validator = strong.or_else(|| response.get(header::LAST_MODIFIED))?;
        let mut headers = request.clone();
        for name in [
            header::ACCEPT_ENCODING,
            header::CONNECTION,
            header::CONTENT_LENGTH,
            header::HOST,
            header::IF_MODIFIED_SINCE,
            header::IF_NONE_MATCH,
            header::IF_RANGE,
            header::RANGE,
            header::TRANSFER_ENCODING,
            header::UPGRADE,
        ] {
            headers.remove(name);
        }
        Some(Self {
            url,
            headers,
            validator: validator.clone(),
        })
    }
}

type Sink = Box<dyn Fn(Download) + Send + Sync>;
static SINK: OnceLock<Sink> = OnceLock::new();
/// Gives the page that shows a document, or returns the document to be saved.
type Viewer = Box<dyn Fn(Download) -> Result<Page, Download> + Send + Sync>;
static VIEWER: OnceLock<Viewer> = OnceLock::new();
static EXPECTED: Mutex<Vec<(Instant, url::Url)>> = Mutex::new(Vec::new());

/// Without a sink, every response is handled as upstream does.
pub fn set_sink(sink: Sink) -> bool {
    SINK.set(sink).is_ok()
}

/// Without a viewer, a PDF is saved like any other file.
pub fn set_viewer(viewer: Viewer) -> bool {
    VIEWER.set(viewer).is_ok()
}

/// A page shown in place of a response that Servo cannot display.
pub struct Page {
    pub html: String,
    /// Content-Security-Policy of the page.
    pub policy: String,
}

/// Save the next navigation to `url` whatever its type.
pub fn expect(mut url: url::Url) {
    url.set_fragment(None);
    let mut expected = EXPECTED.lock();
    expected.retain(|(since, _)| since.elapsed() < EXPECTED_FOR);
    expected.push((Instant::now(), url));
}

/// Why a navigation is a download.
#[derive(Default)]
struct Claim {
    requested: bool,
    name: Option<String>,
    /// Nobody asked to save it. It only has no way to be shown.
    unshown: bool,
}

fn is_navigation(request: &Request) -> bool {
    matches!(request.mode, RequestMode::Navigate) &&
        matches!(
            request.destination,
            Destination::Document | Destination::IFrame | Destination::Frame
        )
}

/// The page script or the user asked to save this request.
fn forced(request: &Request) -> Option<Claim> {
    let mut url = request.url().into_url();
    let marked = url
        .fragment()
        .and_then(|fragment| fragment.strip_prefix(MARKER))
        .map(|name| percent_decode_str(name).decode_utf8_lossy().into_owned());
    url.set_fragment(None);
    if let Some(name) = marked {
        // Only the page itself can name its files. As for `<a download>`, another
        // origin has to opt in with Content-Disposition.
        let Origin::Origin(origin) = &request.origin else {
            return None;
        };
        if *origin != request.url().origin() {
            return None;
        }
        return Some(Claim {
            requested: false,
            name: (!name.is_empty()).then_some(name),
            unshown: false,
        });
    }
    let mut expected = EXPECTED.lock();
    expected.retain(|(since, _)| since.elapsed() < EXPECTED_FOR);
    let index = expected.iter().position(|(_, other)| *other == url)?;
    expected.remove(index);
    Some(Claim {
        requested: true,
        name: None,
        unshown: false,
    })
}

fn claim(request: &Request, headers: &HeaderMap) -> Option<Claim> {
    if SINK.get().is_none() || !is_navigation(request) {
        return None;
    }
    let disposition = headers
        .get(header::CONTENT_DISPOSITION)
        .and_then(|value| parse_disposition(value.as_bytes()));
    if let Some(mut claim) = forced(request) {
        // The server's name wins, as other browsers do.
        if let Some((_, Some(name))) = disposition {
            claim.name = Some(name);
        }
        return Some(claim);
    }
    if let Some((attachment, name)) = disposition {
        if attachment {
            return Some(Claim {
                requested: false,
                name,
                unshown: false,
            });
        }
        return (!displayable(headers)).then_some(Claim {
            requested: false,
            name,
            unshown: true,
        });
    }
    (!displayable(headers)).then(|| Claim {
        unshown: true,
        ..Claim::default()
    })
}

/// Types that Servo can show as a document. A missing type is left to sniffing.
fn displayable(headers: &HeaderMap) -> bool {
    let Some(mime) = mime(headers) else {
        return true;
    };
    let Some((kind, subtype)) = mime.split_once('/') else {
        return true;
    };
    match kind {
        "text" => !matches!(subtype, "csv" | "calendar" | "vcard" | "x-vcard"),
        "image" | "audio" | "video" | "multipart" => true,
        "application" => {
            subtype.ends_with("+xml") ||
                subtype.ends_with("+json") ||
                matches!(
                    subtype,
                    "xml" | "json" | "javascript" | "x-javascript" | "ecmascript" | "ogg"
                )
        },
        _ => false,
    }
}

fn mime(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::CONTENT_TYPE)?.to_str().ok()?;
    let mime = value.split(';').next()?.trim().to_ascii_lowercase();
    (!mime.is_empty()).then_some(mime)
}

/// Split at `separator`, but not inside a quoted string.
fn split_unquoted(value: &[u8], separator: u8) -> Vec<&[u8]> {
    let (mut parts, mut start) = (vec![], 0);
    let (mut quoted, mut escaped) = (false, false);
    for (i, &byte) in value.iter().enumerate() {
        if escaped {
            escaped = false;
        } else if quoted && byte == b'\\' {
            escaped = true;
        } else if byte == b'"' {
            quoted = !quoted;
        } else if byte == separator && !quoted {
            parts.push(&value[start..i]);
            start = i + 1;
        }
    }
    parts.push(&value[start..]);
    parts
}

/// <https://www.rfc-editor.org/rfc/rfc6266>. Returns whether the response is an
/// attachment and the name given for it.
fn parse_disposition(value: &[u8]) -> Option<(bool, Option<String>)> {
    let mut parts = split_unquoted(value, b';').into_iter();
    let kind = parts.next()?.trim_ascii();
    let (mut plain, mut extended) = (None, None);
    for part in parts {
        let Some(at) = part.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let key = part[..at].trim_ascii();
        let raw = part[at + 1..].trim_ascii();
        if key.eq_ignore_ascii_case(b"filename*") {
            let raw = String::from_utf8_lossy(raw);
            let mut fields = raw.trim_matches('"').splitn(3, '\'');
            let (Some(charset), Some(_), Some(text)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let bytes: Vec<u8> = percent_decode_str(text).collect();
            extended = if charset.eq_ignore_ascii_case("utf-8") {
                String::from_utf8(bytes).ok()
            } else {
                Some(bytes.into_iter().map(char::from).collect())
            };
        } else if key.eq_ignore_ascii_case(b"filename") {
            let text = match raw.strip_prefix(b"\"") {
                Some(inner) => {
                    let inner = inner.strip_suffix(b"\"").unwrap_or(inner);
                    let mut text = Vec::with_capacity(inner.len());
                    let mut bytes = inner.iter();
                    while let Some(&byte) = bytes.next() {
                        text.push(match byte {
                            b'\\' => *bytes.next().unwrap_or(&b'\\'),
                            _ => byte,
                        });
                    }
                    text
                },
                None => raw.to_vec(),
            };
            // Servers send raw UTF-8 or percent escapes despite the grammar.
            let text = String::from_utf8(text)
                .unwrap_or_else(|error| error.into_bytes().into_iter().map(char::from).collect());
            plain = Some(match percent_decode_str(&text).decode_utf8() {
                Ok(decoded) => decoded.into_owned(),
                Err(_) => text.clone(),
            });
        }
    }
    let name = extended.or(plain).filter(|name| !name.trim().is_empty());
    Some((!kind.eq_ignore_ascii_case(b"inline"), name))
}

fn deliver(
    request: &Request,
    url: &ServoUrl,
    headers: &HeaderMap,
    claim: Claim,
    total: Option<u64>,
) -> (Sender<io::Result<Bytes>>, Option<Page>) {
    // A slow disk then slows the connection down instead of filling memory.
    let (sender, body) = channel(16);
    let secure = |url: &ServoUrl| url.scheme() == "https";
    let from_secure_page =
        matches!(&request.origin, Origin::Origin(origin) if origin.is_potentially_trustworthy());
    let downgraded = url.scheme() == "http" &&
        !url.is_potentially_trustworthy() &&
        (from_secure_page || request.url_list.iter().any(|url| secure(&url.url())));
    let mut url = url.clone().into_url();
    url.set_fragment(None);
    // Only a plain request can be repeated.
    let resume = (request.method == http::Method::GET &&
        matches!(url.scheme(), "http" | "https"))
    .then(|| Resume::new(url.clone(), &request.headers, headers))
    .flatten();
    let mut download = Download {
        webview: request.target_webview_id,
        url,
        name: claim.name,
        mime: mime(headers),
        total,
        requested: claim.requested,
        framed: !matches!(request.destination, Destination::Document),
        downgraded,
        resume,
        body,
    };
    if claim.unshown &&
        matches!(
            download.mime.as_deref(),
            Some("application/pdf" | "application/x-pdf")
        ) &&
        let Some(viewer) = VIEWER.get()
    {
        match viewer(download) {
            Ok(page) => return (sender, Some(page)),
            Err(back) => download = back,
        }
    }
    if let Some(sink) = SINK.get() {
        sink(download);
    }
    (sender, None)
}

/// Show `page` instead of the response, under the same address.
fn show(response: &mut Response, page: Page) {
    // The site still decides who may embed the document.
    let frame_options = response.headers.get(header::X_FRAME_OPTIONS).cloned();
    let ancestors: Vec<HeaderValue> = response
        .headers
        .get_all(header::CONTENT_SECURITY_POLICY)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split([';', ',']))
        .map(str::trim)
        .filter(|part| {
            part.get(..16)
                .is_some_and(|name| name.eq_ignore_ascii_case("frame-ancestors "))
        })
        .filter_map(|part| HeaderValue::from_str(part).ok())
        .collect();
    response.status = HttpStatus::from(StatusCode::OK);
    response.headers.clear();
    let headers = &mut response.headers;
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if let Some(value) = frame_options {
        headers.insert(header::X_FRAME_OPTIONS, value);
    }
    if let Ok(value) = HeaderValue::from_str(&page.policy) {
        headers.append(header::CONTENT_SECURITY_POLICY, value);
    }
    for value in ancestors {
        headers.append(header::CONTENT_SECURITY_POLICY, value);
    }
    response.body = servo_arc::Arc::new(Mutex::new(ResponseBody::Done(page.html.into_bytes())));
}

fn replace(response: &mut Response, page: Option<Page>) {
    match page {
        Some(page) => show(response, page),
        None => no_content(response),
    }
}

/// "No Content" makes the navigation end with the current page still in place.
fn no_content(response: &mut Response) {
    response.status = HttpStatus::from(StatusCode::NO_CONTENT);
    response.headers.clear();
    response.body = servo_arc::Arc::new(Mutex::new(ResponseBody::Done(vec![])));
}

/// Take over a successful response before its body is read. Nothing of the body is
/// kept for the page or the HTTP cache. Returns the body when it is not a download.
pub(crate) fn divert_stream(
    request: &Request,
    response: &mut Response,
    body: http::Response<Decoder>,
) -> Option<http::Response<Decoder>> {
    if !response.status.is_success() || response.status == StatusCode::NO_CONTENT {
        return Some(body);
    }
    let Some(claim) = claim(request, &response.headers) else {
        return Some(body);
    };
    let total = (!body.body().is_encoded())
        .then(|| {
            let length = response.headers.get(header::CONTENT_LENGTH)?;
            length.to_str().ok()?.parse().ok()
        })
        .flatten();
    let url = request.current_url();
    let (sender, page) = deliver(request, &url, &response.headers, claim, total);
    spawn_task(async move {
        let mut stream = body.into_body();
        loop {
            let chunk = tokio::select! {
                chunk = stream.try_next() => chunk,
                _ = sender.closed() => break,
            };
            let done = !matches!(chunk, Ok(Some(_)));
            if let Some(chunk) = chunk.transpose() &&
                sender.send(chunk).await.is_err()
            {
                break;
            }
            if done {
                break;
            }
        }
    });
    replace(response, page);
    None
}

/// Take over responses that do not pass through [`divert_stream`]: blob and cached
/// data, and requested downloads that failed.
pub(crate) fn divert_response(
    request: &Request,
    response: &mut Response,
    done_chan: &mut DoneChannel,
) {
    if SINK.get().is_none() || !is_navigation(request) {
        return;
    }
    let failure = if response.is_network_error() {
        Some("無法連線".to_owned())
    } else if !response.status.is_success() {
        Some(format!("HTTP {}", response.status.raw_code()))
    } else {
        None
    };
    if let Some(reason) = failure {
        if let Some(claim) = forced(request) {
            let url = request.current_url();
            let (sender, _) = deliver(request, &url, &HeaderMap::new(), claim, None);
            let _ = sender.try_send(Err(io::Error::other(reason)));
            let timing = response.get_resource_timing().inner().clone();
            *response = Response::new(url, timing);
            no_content(response);
            *done_chan = None;
        }
        return;
    }
    if response.status == StatusCode::NO_CONTENT {
        return;
    }
    let headers = response.actual_response().headers.clone();
    let Some(claim) = claim(request, &headers) else {
        return;
    };
    let url = request.current_url();
    let ready = match (&*done_chan, &*response.actual_response().body.lock()) {
        (None, ResponseBody::Done(body)) => Some(Bytes::copy_from_slice(body)),
        _ => None,
    };
    let total = ready.as_ref().map(|body| body.len() as u64);
    let (sender, page) = deliver(request, &url, &headers, claim, total);
    let incoming = done_chan.take();
    spawn_task(async move {
        if let Some(body) = ready {
            let _ = sender.send(Ok(body)).await;
            return;
        }
        let Some((_, mut incoming)) = incoming else {
            return;
        };
        loop {
            let chunk = match incoming.recv().await {
                Some(Data::Payload(bytes, _)) => Ok(bytes),
                Some(Data::ContentLength(_)) => continue,
                Some(Data::Done) => break,
                Some(Data::Cancelled) | Some(Data::Error(_)) | None => {
                    Err(io::ErrorKind::Interrupted.into())
                },
            };
            let failed = chunk.is_err();
            if sender.send(chunk).await.is_err() || failed {
                break;
            }
        }
    });
    let timing = response.get_resource_timing().inner().clone();
    *response = Response::new(url, timing);
    response.headers = headers;
    replace(response, page);
}
