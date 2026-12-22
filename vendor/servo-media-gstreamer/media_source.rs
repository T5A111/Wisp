/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Wisp: plays what a page appended to a `MediaSource`.
//!
//! The element has one `appsrc` for sound and one for the picture. A thread
//! reads coded frames from the shared [`MediaSourceData`] and hands them on
//! while the decoders have room.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use glib::subclass::prelude::*;
use gstreamer::prelude::*;
use gstreamer::subclass::prelude::*;
use servo_media_player::PlayerError;
use servo_media_player::mse::{Codec, MediaSourceData, Read, TrackId, TrackInfo};

pub const URI: &str = "wispmediasource://";

/// How much coded data waits inside the pipeline, per track.
const QUEUE_TIME: u64 = 1_000_000_000;
const QUEUE_BYTES: u64 = 4 * 1024 * 1024;
/// How often playback is compared with the data that is there.
const WATCH_INTERVAL: Duration = Duration::from_millis(40);
const IDLE_INTERVAL: Duration = Duration::from_millis(500);

struct Bytes(Arc<[u8]>);

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

struct Feed {
    id: TrackId,
    video: bool,
    appsrc: gstreamer_app::AppSrc,
    state: Mutex<FeedState>,
}

struct FeedState {
    /// The pipeline asked for data at least once.
    started: bool,
    /// A seek is going through the pipeline, which empties the queues.
    held: bool,
    ended: bool,
    fresh: bool,
    info: Option<Arc<TrackInfo>>,
}

struct Shared {
    data: Arc<MediaSourceData>,
    feeds: Vec<Feed>,
    last_seek: Mutex<Option<gstreamer::Seqnum>>,
    stopped: AtomicBool,
    /// Held while the player is used, which must not outlive `stop`.
    watching: Mutex<()>,
}

/// What the player does while data is being fed.
pub trait Watcher: Send {
    /// Compares the position with the data. `true` while time is running.
    fn watch(&mut self) -> bool;
    /// The stream was declared complete and then went on. Whether a seek to
    /// the present position is on its way.
    fn restart(&mut self) -> bool;
}

impl Shared {
    fn seek(&self, event: &gstreamer::Event) -> bool {
        let gstreamer::EventView::Seek(seek) = event.view() else {
            return false;
        };
        // The pipeline may ask once for sound and once for the picture.
        let mut last_seek = self.last_seek.lock().unwrap();
        if last_seek.replace(event.seqnum()) == Some(event.seqnum()) {
            return true;
        }
        let (_, _, _, start, _, _) = seek.get();
        let gstreamer::GenericFormattedValue::Time(Some(start)) = start else {
            return false;
        };
        for feed in &self.feeds {
            feed.state.lock().unwrap().held = true;
        }
        let mut done = true;
        for feed in &self.feeds {
            done &= feed
                .appsrc
                .static_pad("src")
                .is_some_and(|pad| pad.send_event(event.clone()));
        }
        for feed in &self.feeds {
            let mut state = feed.state.lock().unwrap();
            self.data.seek_track(feed.id, start.nseconds() as i64);
            state.held = false;
            state.ended = false;
            state.fresh = true;
        }
        self.data.wake();
        done
    }

    /// Fills one queue. Whether the page went on after it had declared the
    /// end, which the pipeline only accepts after a seek.
    fn fill(&self, feed: &Feed) -> bool {
        loop {
            let mut state = feed.state.lock().unwrap();
            if !state.started || state.held || self.stopped.load(Ordering::Acquire) {
                return false;
            }
            if state.ended {
                return !self.data.ended();
            }
            if feed.appsrc.property::<u64>("current-level-time") >= QUEUE_TIME ||
                feed.appsrc.current_level_bytes() >= QUEUE_BYTES
            {
                return false;
            }
            let frame = match self.data.read(feed.id) {
                Read::Frame(frame) => frame,
                Read::Wait => return false,
                Read::End => {
                    state.ended = true;
                    let _ = feed.appsrc.end_of_stream();
                    return false;
                },
            };
            if frame.hidden && !feed.video {
                continue;
            }
            if state
                .info
                .as_ref()
                .is_none_or(|info| !Arc::ptr_eq(info, &frame.info) && *info != frame.info)
            {
                feed.appsrc.set_caps(caps(&frame.info).as_ref());
                state.info = Some(frame.info.clone());
            }
            let mut buffer = gstreamer::Buffer::from_slice(Bytes(frame.data));
            if let Some(buffer) = buffer.get_mut() {
                buffer.set_pts(gstreamer::ClockTime::from_nseconds(frame.pts.max(0) as u64));
                if frame.dts >= 0 {
                    buffer.set_dts(gstreamer::ClockTime::from_nseconds(frame.dts as u64));
                }
                if frame.duration > 0 {
                    buffer.set_duration(gstreamer::ClockTime::from_nseconds(
                        frame.duration as u64,
                    ));
                }
                let mut flags = gstreamer::BufferFlags::empty();
                flags.set(gstreamer::BufferFlags::DELTA_UNIT, !frame.key);
                flags.set(gstreamer::BufferFlags::DECODE_ONLY, frame.hidden);
                flags.set(gstreamer::BufferFlags::DISCONT, state.fresh);
                buffer.set_flags(flags);
            }
            state.fresh = false;
            if feed.appsrc.push_buffer(buffer).is_err() {
                return false;
            }
        }
    }

    fn run(self: Arc<Self>, mut watcher: Box<dyn Watcher>) {
        let mut version = 0;
        while !self.stopped.load(Ordering::Acquire) && !self.data.is_closed() {
            let mut restart = false;
            for feed in &self.feeds {
                restart |= self.fill(feed);
            }
            let watching = self.watching.lock().unwrap();
            if self.stopped.load(Ordering::Acquire) {
                return;
            }
            if restart {
                let hold = |held| {
                    for feed in &self.feeds {
                        feed.state.lock().unwrap().held = held;
                    }
                };
                hold(true);
                if !watcher.restart() {
                    hold(false);
                }
            }
            let running = watcher.watch();
            drop(watching);
            version = self.data.wait(
                version,
                if running {
                    WATCH_INTERVAL
                } else {
                    IDLE_INTERVAL
                },
            );
        }
    }
}

/// The description that lets GStreamer choose a decoder.
fn caps(info: &TrackInfo) -> Option<gstreamer::Caps> {
    let data = || gstreamer::Buffer::from_slice(info.config.clone());
    let picture = |name: &str| {
        let mut caps = gstreamer::Caps::builder(name);
        if info.width > 0 && info.height > 0 {
            caps = caps
                .field("width", info.width as i32)
                .field("height", info.height as i32);
        }
        caps
    };
    let sound = |name: &str| {
        let mut caps = gstreamer::Caps::builder(name);
        if info.rate > 0 && info.channels > 0 {
            caps = caps
                .field("rate", info.rate as i32)
                .field("channels", info.channels as i32);
        }
        caps
    };
    Some(match info.codec {
        Codec::H264 { in_band } => picture("video/x-h264")
            .field("stream-format", if in_band { "avc3" } else { "avc" })
            .field("alignment", "au")
            .field("codec_data", data())
            .build(),
        Codec::H265 { in_band } => picture("video/x-h265")
            .field("stream-format", if in_band { "hev1" } else { "hvc1" })
            .field("alignment", "au")
            .field("codec_data", data())
            .build(),
        Codec::Vp8 => picture("video/x-vp8").build(),
        Codec::Vp9 => picture("video/x-vp9").build(),
        Codec::Av1 => {
            let mut caps = picture("video/x-av1")
                .field("stream-format", "obu-stream")
                .field("alignment", "tu");
            if !info.config.is_empty() {
                caps = caps.field("codec_data", data());
            }
            caps.build()
        },
        Codec::Aac => sound("audio/mpeg")
            .field("mpegversion", 4i32)
            .field("framed", true)
            .field("stream-format", "raw")
            .field("codec_data", data())
            .build(),
        Codec::Mp3 => sound("audio/mpeg")
            .field("mpegversion", 1i32)
            .field("layer", 3i32)
            .field("parsed", true)
            .build(),
        Codec::Opus => {
            let head = &info.config;
            let channels = head.get(9).copied().unwrap_or(info.channels as u8).max(1);
            let family = head.get(18).copied().unwrap_or(0);
            let caps = gstreamer::Caps::builder("audio/x-opus")
                .field("rate", 48000i32)
                .field("channels", i32::from(channels))
                .field("channel-mapping-family", i32::from(family));
            let mut caps = if family == 0 {
                caps.field("stream-count", 1i32)
                    .field("coupled-count", i32::from(channels) - 1)
            } else {
                let mapping = head.get(21..21 + usize::from(channels))?;
                caps.field("stream-count", i32::from(head[19]))
                    .field("coupled-count", i32::from(head[20]))
                    .field(
                        "channel-mapping",
                        gstreamer::Array::new(mapping.iter().map(|place| i32::from(*place))),
                    )
            };
            if !head.is_empty() {
                caps = caps.field("streamheader", gstreamer::Array::new([data()]));
            }
            caps.build()
        },
        Codec::Vorbis => sound("audio/x-vorbis")
            .field(
                "streamheader",
                gstreamer::Array::new(
                    vorbis_headers(&info.config)?.map(|header| {
                        gstreamer::Buffer::from_slice(header.to_vec())
                    }),
                ),
            )
            .build(),
        Codec::Flac => {
            let mut header = b"\x7fFLAC\x01\x00\x00\x00fLaC".to_vec();
            header.extend(&info.config);
            sound("audio/x-flac")
                .field("framed", true)
                .field(
                    "streamheader",
                    gstreamer::Array::new([gstreamer::Buffer::from_slice(header)]),
                )
                .build()
        },
        Codec::Ac3 => sound("audio/x-ac3").field("framed", true).build(),
        Codec::Eac3 => sound("audio/x-eac3").field("framed", true).build(),
    })
}

/// The three headers that WebM packs into one.
fn vorbis_headers(packed: &[u8]) -> Option<[&[u8]; 3]> {
    let (2, mut rest) = packed.split_first()? else {
        return None;
    };
    let mut sizes = [0usize; 2];
    for size in &mut sizes {
        loop {
            let (byte, tail) = rest.split_first()?;
            rest = tail;
            *size += usize::from(*byte);
            if *byte != 255 {
                break;
            }
        }
    }
    let (first, rest) = rest.split_at_checked(sizes[0])?;
    let (second, third) = rest.split_at_checked(sizes[1])?;
    Some([first, second, third])
}

mod imp {
    use std::sync::LazyLock;

    use super::*;

    #[derive(Default)]
    pub struct WispMediaSourceSrc {
        pub(super) shared: Mutex<Option<Arc<Shared>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for WispMediaSourceSrc {
        const NAME: &'static str = "WispMediaSourceSrc";
        type Type = super::WispMediaSourceSrc;
        type ParentType = gstreamer::Bin;
        type Interfaces = (gstreamer::URIHandler,);
    }

    impl ObjectImpl for WispMediaSourceSrc {}
    impl GstObjectImpl for WispMediaSourceSrc {}

    impl ElementImpl for WispMediaSourceSrc {
        fn metadata() -> Option<&'static gstreamer::subclass::ElementMetadata> {
            static METADATA: LazyLock<gstreamer::subclass::ElementMetadata> = LazyLock::new(|| {
                gstreamer::subclass::ElementMetadata::new(
                    "Wisp Media Source",
                    "Source/Audio/Video",
                    "Plays data appended by a page",
                    "Wisp",
                )
            });
            Some(&METADATA)
        }

        fn pad_templates() -> &'static [gstreamer::PadTemplate] {
            static TEMPLATES: LazyLock<Vec<gstreamer::PadTemplate>> = LazyLock::new(|| {
                gstreamer::PadTemplate::new(
                    "src_%u",
                    gstreamer::PadDirection::Src,
                    gstreamer::PadPresence::Sometimes,
                    &gstreamer::Caps::new_any(),
                )
                .into_iter()
                .collect()
            });
            &TEMPLATES
        }

        fn send_event(&self, event: gstreamer::Event) -> bool {
            if event.type_() == gstreamer::EventType::Seek {
                let shared = self.shared.lock().unwrap().clone();
                return shared.is_some_and(|shared| shared.seek(&event));
            }
            self.parent_send_event(event)
        }
    }

    impl BinImpl for WispMediaSourceSrc {}

    impl URIHandlerImpl for WispMediaSourceSrc {
        const URI_TYPE: gstreamer::URIType = gstreamer::URIType::Src;

        fn protocols() -> &'static [&'static str] {
            &["wispmediasource"]
        }

        fn uri(&self) -> Option<String> {
            Some(URI.to_owned())
        }

        fn set_uri(&self, uri: &str) -> Result<(), glib::Error> {
            if uri.starts_with("wispmediasource:") {
                return Ok(());
            }
            Err(glib::Error::new(
                gstreamer::URIError::BadUri,
                "Not a media source",
            ))
        }
    }
}

glib::wrapper! {
    pub struct WispMediaSourceSrc(ObjectSubclass<imp::WispMediaSourceSrc>)
        @extends gstreamer::Bin, gstreamer::Element, gstreamer::Object, @implements gstreamer::URIHandler;
}

// SAFETY: the wrapper owns a thread-safe GstBin reference, and its own state
// is behind a mutex.
unsafe impl Send for WispMediaSourceSrc {}
// SAFETY: shared calls follow the same synchronization rules.
unsafe impl Sync for WispMediaSourceSrc {}

impl WispMediaSourceSrc {
    /// Adds a pad for every track and begins to read at `start` nanoseconds.
    pub fn start(
        &self,
        data: Arc<MediaSourceData>,
        start: i64,
        watcher: Box<dyn Watcher>,
    ) -> Result<(), PlayerError> {
        let failed = |_| PlayerError::SetStreamFailed;
        let duration = data.duration();
        let feeds: Vec<_> = data
            .playable_tracks()
            .into_iter()
            .map(|(id, info)| {
                let appsrc = gstreamer_app::AppSrc::builder()
                    .format(gstreamer::Format::Time)
                    .stream_type(gstreamer_app::AppStreamType::Seekable)
                    .max_bytes(4 * QUEUE_BYTES)
                    .build();
                appsrc.set_caps(caps(&info).as_ref());
                if duration.is_finite() {
                    appsrc.set_property("duration", (duration * 1e9) as u64);
                }
                data.seek_track(id, start);
                Feed {
                    id,
                    video: info.codec.is_video(),
                    appsrc,
                    state: Mutex::new(FeedState {
                        started: false,
                        held: false,
                        ended: false,
                        fresh: true,
                        info: Some(info),
                    }),
                }
            })
            .collect();
        if feeds.is_empty() {
            return Err(PlayerError::SetStreamFailed);
        }
        let shared = Arc::new(Shared {
            data,
            feeds,
            last_seek: Mutex::new(None),
            stopped: AtomicBool::new(false),
            watching: Mutex::new(()),
        });
        *self.imp().shared.lock().unwrap() = Some(shared.clone());
        self.set_element_flags(gstreamer::ElementFlags::SOURCE);

        for (index, feed) in shared.feeds.iter().enumerate() {
            let weak: Weak<Shared> = Arc::downgrade(&shared);
            feed.appsrc.set_callbacks(
                gstreamer_app::AppSrcCallbacks::builder()
                    .need_data(move |_, _| {
                        let Some(shared) = weak.upgrade() else {
                            return;
                        };
                        let mut state = shared.feeds[index].state.lock().unwrap();
                        state.started = true;
                        drop(state);
                        shared.data.wake();
                    })
                    // The reader is moved by whoever sends the event.
                    .seek_data(|_, _| true)
                    .build(),
            );
            self.add(&feed.appsrc).map_err(failed)?;
            let target = feed
                .appsrc
                .static_pad("src")
                .ok_or(PlayerError::SetStreamFailed)?;
            let weak = Arc::downgrade(&shared);
            let template = self
                .pad_template("src_%u")
                .ok_or(PlayerError::SetStreamFailed)?;
            let pad = gstreamer::GhostPad::builder_from_template(&template)
                .name(format!("src_{index}"))
                .event_function(move |pad, parent, event| {
                    if event.type_() == gstreamer::EventType::Seek {
                        return weak.upgrade().is_some_and(|shared| shared.seek(&event));
                    }
                    gstreamer::Pad::event_default(pad, parent, event)
                })
                .build();
            pad.set_target(Some(&target)).map_err(failed)?;
            pad.set_active(true).map_err(failed)?;
            self.add_pad(&pad).map_err(failed)?;
        }
        for feed in &shared.feeds {
            feed.appsrc.sync_state_with_parent().map_err(failed)?;
        }
        self.no_more_pads();

        std::thread::Builder::new()
            .name("MediaSourceFeed".to_owned())
            .spawn(move || shared.run(watcher))
            .map(|_| ())
            .map_err(|_| PlayerError::SetStreamFailed)
    }

    pub fn stop(&self) {
        if let Some(shared) = self.imp().shared.lock().unwrap().take() {
            shared.stopped.store(true, Ordering::Release);
            drop(shared.watching.lock());
            shared.data.wake();
        }
    }

    pub fn set_duration(&self, duration: Option<gstreamer::ClockTime>) {
        if let Some(shared) = &*self.imp().shared.lock().unwrap() {
            for feed in &shared.feeds {
                feed.appsrc.set_property("duration", duration);
            }
        }
    }
}

pub fn register_media_source_src() -> Result<(), glib::BoolError> {
    gstreamer::Element::register(
        None,
        "wispmediasourcesrc",
        gstreamer::Rank::NONE,
        WispMediaSourceSrc::static_type(),
    )
}
