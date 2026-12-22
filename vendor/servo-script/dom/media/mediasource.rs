/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::sync::Arc;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::HandleObject;
use script_bindings::reflector::reflect_dom_object_with_proto;
use servo_media::player::mse::{Container, MediaSourceData};
use servo_media::{ServoMedia, SupportsMediaType};
use stylo_atoms::Atom;

use crate::dom::bindings::codegen::Bindings::MediaSourceBinding::{
    EndOfStreamError, MediaSourceMethods, MediaSourceReadyState,
};
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::eventtarget::EventTarget;
use crate::dom::html::htmlmediaelement::HTMLMediaElement;
use crate::dom::media::sourcebuffer::SourceBuffer;
use crate::dom::media::sourcebufferlist::SourceBufferList;
use crate::dom::window::Window;

/// Chromium allows this many as well.
const MOST_BUFFERS: usize = 16;

/// Queues a task that fires a simple event.
pub(crate) fn queue_event(target: &EventTarget, name: &'static str) {
    let trusted = Trusted::new(target);
    target
        .global()
        .task_manager()
        .media_element_task_source()
        .queue(task!(fire_media_source_event: move |cx| {
            trusted.root().fire_event(cx, Atom::from(name));
        }));
}

/// The container of a media type that pages may append, if everything in it
/// can be played.
pub(crate) fn container_of(media_type: &str) -> Option<Container> {
    let mut parts = media_type.split(';');
    let container = match parts.next()?.trim().to_ascii_lowercase().as_str() {
        "video/mp4" | "audio/mp4" => Container::Mp4,
        "video/webm" | "audio/webm" => Container::WebM,
        _ => return None,
    };
    // Pages ask for impossible values to see whether an answer means anything.
    for part in parts {
        let Some((name, value)) = part.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"').to_ascii_lowercase();
        let number = || value.parse::<f64>().unwrap_or(f64::INFINITY);
        let fine = match name.trim().to_ascii_lowercase().as_str() {
            "width" => number() <= 7680.,
            "height" => number() <= 4320.,
            "framerate" => number() <= 120.,
            "bitrate" => number() <= 200_000_000.,
            "channels" => number() <= 8.,
            // Bright pictures would need a conversion for normal screens.
            "eotf" => value == "bt709",
            "cryptoblockformat" => false,
            // The second profile has more than eight bits.
            "codecs" => !value.split(',').any(|codec| {
                let codec = codec.trim();
                codec.starts_with("vp09.02") || codec.starts_with("vp09.03")
            }),
            _ => true,
        };
        if !fine {
            return None;
        }
    }
    (ServoMedia::get().can_play_type(media_type) == SupportsMediaType::Probably)
        .then_some(container)
}

/// <https://w3c.github.io/media-source/#mediasource>
#[dom_struct]
pub(crate) struct MediaSource {
    eventtarget: EventTarget,
    #[no_trace]
    #[ignore_malloc_size_of = "Shared with the player"]
    data: Arc<MediaSourceData>,
    ready_state: Cell<MediaSourceReadyState>,
    source_buffers: MutNullableDom<SourceBufferList>,
    active_source_buffers: MutNullableDom<SourceBufferList>,
    element: MutNullableDom<HTMLMediaElement>,
    live_range: Cell<Option<(f64, f64)>>,
}

impl MediaSource {
    pub(crate) fn data(&self) -> &Arc<MediaSourceData> {
        &self.data
    }

    pub(crate) fn element(&self) -> Option<DomRoot<HTMLMediaElement>> {
        self.element.get()
    }

    pub(crate) fn is_open(&self) -> bool {
        self.ready_state.get() == MediaSourceReadyState::Open
    }

    /// <https://w3c.github.io/media-source/#mediasource-attach>
    pub(crate) fn attach(&self, element: &HTMLMediaElement) -> bool {
        if self.ready_state.get() != MediaSourceReadyState::Closed {
            return false;
        }
        self.data.open();
        self.element.set(Some(element));
        self.ready_state.set(MediaSourceReadyState::Open);
        queue_event(self.upcast(), "sourceopen");
        true
    }

    /// <https://w3c.github.io/media-source/#mediasource-detach>
    pub(crate) fn detach(&self) {
        self.element.set(None);
        self.live_range.set(None);
        self.ready_state.set(MediaSourceReadyState::Closed);
        if let Some(list) = self.source_buffers.get() {
            for buffer in list.buffers().iter() {
                buffer.forget_source();
            }
            list.clear();
        }
        if let Some(list) = self.active_source_buffers.get() {
            list.clear();
        }
        self.data.close();
        queue_event(self.upcast(), "sourceclose");
    }

    /// Appending after the end opens the source again.
    pub(crate) fn reopen(&self) {
        if self.ready_state.get() == MediaSourceReadyState::Ended {
            self.ready_state.set(MediaSourceReadyState::Open);
            self.data.set_ended(false);
            queue_event(self.upcast(), "sourceopen");
        }
    }

    /// The buffers or the duration changed.
    pub(crate) fn changed(&self, cx: &mut JSContext) {
        if let Some(element) = self.element.get() {
            element.media_source_changed(cx);
        }
    }

    pub(crate) fn activate(&self, cx: &mut JSContext, buffer: &SourceBuffer) {
        let list = self.ActiveSourceBuffers(cx);
        if !list.contains(buffer) {
            list.add(buffer);
        }
    }

    fn is_updating(&self) -> bool {
        self.source_buffers
            .get()
            .is_some_and(|list| list.buffers().iter().any(|buffer| buffer.is_updating()))
    }

    /// <https://w3c.github.io/media-source/#htmlmediaelement-extensions-seekable>
    pub(crate) fn seekable(&self) -> Option<(f64, f64)> {
        let duration = self.data.duration();
        if duration.is_nan() {
            return None;
        }
        if duration.is_finite() {
            return Some((0., duration));
        }
        let buffered = self.data.buffered();
        let ends = buffered
            .first()
            .zip(buffered.last())
            .map(|(first, last)| (first.start, last.end));
        match (self.live_range.get(), ends) {
            (Some(live), Some(ends)) => Some((live.0.min(ends.0), live.1.max(ends.1))),
            (Some(live), None) => Some(live),
            (None, Some(ends)) => Some((0., ends.1)),
            (None, None) => None,
        }
    }

    /// <https://w3c.github.io/media-source/#end-of-stream-algorithm>
    pub(crate) fn end(&self, cx: &mut JSContext, error: Option<EndOfStreamError>) {
        self.ready_state.set(MediaSourceReadyState::Ended);
        queue_event(self.upcast(), "sourceended");
        match error {
            None => {
                let end = self.data.highest_end();
                if end > 0. {
                    self.data.set_duration(end);
                }
                self.data.set_ended(true);
                self.changed(cx);
            },
            Some(error) => {
                if let Some(element) = self.element.get() {
                    element.media_source_failed(cx, error == EndOfStreamError::Network);
                }
            },
        }
    }
}

impl MediaSourceMethods<crate::DomTypeHolder> for MediaSource {
    /// <https://w3c.github.io/media-source/#dom-mediasource-constructor>
    fn Constructor(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
    ) -> DomRoot<MediaSource> {
        reflect_dom_object_with_proto(
            cx,
            Box::new(MediaSource {
                eventtarget: EventTarget::new_inherited(),
                data: Default::default(),
                ready_state: Cell::new(MediaSourceReadyState::Closed),
                source_buffers: Default::default(),
                active_source_buffers: Default::default(),
                element: Default::default(),
                live_range: Default::default(),
            }),
            window,
            proto,
        )
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-sourcebuffers>
    fn SourceBuffers(&self, cx: &mut JSContext) -> DomRoot<SourceBufferList> {
        self.source_buffers
            .or_init(|| SourceBufferList::new(cx, &self.global()))
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-activesourcebuffers>
    fn ActiveSourceBuffers(&self, cx: &mut JSContext) -> DomRoot<SourceBufferList> {
        self.active_source_buffers
            .or_init(|| SourceBufferList::new(cx, &self.global()))
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-readystate>
    fn ReadyState(&self) -> MediaSourceReadyState {
        self.ready_state.get()
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-duration>
    fn Duration(&self) -> f64 {
        if self.ready_state.get() == MediaSourceReadyState::Closed {
            f64::NAN
        } else {
            self.data.duration()
        }
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-duration>
    fn SetDuration(&self, cx: &mut JSContext, value: f64) -> ErrorResult {
        if value.is_nan() || value < 0. {
            return Err(Error::Type(c"The duration is not a positive number".into()));
        }
        if !self.is_open() || self.is_updating() {
            return Err(Error::InvalidState(Some(
                "The duration cannot change now".into(),
            )));
        }
        if self.data.duration() == value {
            return Ok(());
        }
        if value < self.data.highest_start() {
            return Err(Error::InvalidState(Some(
                "Remove the data behind the new end first".into(),
            )));
        }
        self.data.set_duration(value.max(self.data.highest_end()));
        self.changed(cx);
        Ok(())
    }

    // https://w3c.github.io/media-source/#dom-mediasource-onsourceopen
    event_handler!(sourceopen, GetOnsourceopen, SetOnsourceopen);

    // https://w3c.github.io/media-source/#dom-mediasource-onsourceended
    event_handler!(sourceended, GetOnsourceended, SetOnsourceended);

    // https://w3c.github.io/media-source/#dom-mediasource-onsourceclose
    event_handler!(sourceclose, GetOnsourceclose, SetOnsourceclose);

    /// <https://w3c.github.io/media-source/#dom-mediasource-addsourcebuffer>
    fn AddSourceBuffer(
        &self,
        cx: &mut JSContext,
        type_: DOMString,
    ) -> Fallible<DomRoot<SourceBuffer>> {
        if type_.is_empty() {
            return Err(Error::Type(c"The type is empty".into()));
        }
        let Some(container) = container_of(&type_.str()) else {
            return Err(Error::NotSupported(Some(format!(
                "Cannot play {}",
                &*type_.str()
            ))));
        };
        let list = self.SourceBuffers(cx);
        // Playback has begun with the tracks that were there.
        if list.buffers().len() >= MOST_BUFFERS || self.data.overview().is_some() {
            return Err(Error::QuotaExceeded {
                quota: None,
                requested: None,
            });
        }
        if !self.is_open() {
            return Err(Error::InvalidState(Some("The source is not open".into())));
        }
        let buffer = SourceBuffer::new(cx, &self.global(), self, self.data.add_buffer(container));
        list.add(&buffer);
        Ok(buffer)
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-removesourcebuffer>
    fn RemoveSourceBuffer(&self, cx: &mut JSContext, buffer: &SourceBuffer) -> ErrorResult {
        let list = self.SourceBuffers(cx);
        if !list.contains(buffer) {
            return Err(Error::NotFound(Some("Not a buffer of this source".into())));
        }
        buffer.stop_updating();
        if let Some(active) = self.active_source_buffers.get() {
            active.remove(buffer);
        }
        list.remove(buffer);
        self.data.remove_buffer(buffer.id());
        buffer.forget_source();
        self.changed(cx);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-endofstream>
    fn EndOfStream(&self, cx: &mut JSContext, error: Option<EndOfStreamError>) -> ErrorResult {
        if !self.is_open() || self.is_updating() {
            return Err(Error::InvalidState(Some("The source is busy".into())));
        }
        self.end(cx, error);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-setliveseekablerange>
    fn SetLiveSeekableRange(&self, start: Finite<f64>, end: Finite<f64>) -> ErrorResult {
        if !self.is_open() {
            return Err(Error::InvalidState(Some("The source is not open".into())));
        }
        if *start < 0. || *start > *end {
            return Err(Error::Type(c"Not a range".into()));
        }
        self.live_range.set(Some((*start, *end)));
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-clearliveseekablerange>
    fn ClearLiveSeekableRange(&self) -> ErrorResult {
        if !self.is_open() {
            return Err(Error::InvalidState(Some("The source is not open".into())));
        }
        self.live_range.set(None);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-mediasource-istypesupported>
    fn IsTypeSupported(_: &Window, type_: DOMString) -> bool {
        container_of(&type_.str()).is_some()
    }
}
