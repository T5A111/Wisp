/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::reflect_dom_object;

use crate::dom::bindings::codegen::Bindings::MediaSourceBinding::EndOfStreamError;
use crate::dom::bindings::codegen::Bindings::SourceBufferBinding::{
    AppendMode, SourceBufferMethods,
};
use crate::dom::bindings::codegen::UnionTypes::ArrayBufferViewOrArrayBuffer;
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::eventtarget::EventTarget;
use crate::dom::globalscope::GlobalScope;
use crate::dom::media::mediasource::{MediaSource, container_of, queue_event};
use crate::dom::timeranges::{TimeRanges, TimeRangesContainer};

/// <https://w3c.github.io/media-source/#sourcebuffer>
#[dom_struct]
pub(crate) struct SourceBuffer {
    eventtarget: EventTarget,
    /// Empty once the buffer was removed.
    source: MutNullableDom<MediaSource>,
    id: Cell<u32>,
    mode: Cell<AppendMode>,
    updating: Cell<bool>,
    removing: Cell<bool>,
    /// Counts operations, so that one that was aborted does nothing.
    operation: Cell<u32>,
    append_window_start: Cell<f64>,
    append_window_end: Cell<f64>,
}

impl SourceBuffer {
    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        source: &MediaSource,
        id: u32,
    ) -> DomRoot<SourceBuffer> {
        reflect_dom_object(
            cx,
            Box::new(SourceBuffer {
                eventtarget: EventTarget::new_inherited(),
                source: MutNullableDom::new(Some(source)),
                id: Cell::new(id),
                mode: Cell::new(AppendMode::Segments),
                updating: Cell::new(false),
                removing: Cell::new(false),
                operation: Cell::new(0),
                append_window_start: Cell::new(0.),
                append_window_end: Cell::new(f64::INFINITY),
            }),
            global,
        )
    }

    pub(crate) fn id(&self) -> u32 {
        self.id.get()
    }

    pub(crate) fn is_updating(&self) -> bool {
        self.updating.get()
    }

    pub(crate) fn forget_source(&self) {
        self.updating.set(false);
        self.operation.set(self.operation.get() + 1);
        self.source.set(None);
    }

    /// Gives up the running operation.
    pub(crate) fn stop_updating(&self) {
        if self.updating.replace(false) {
            self.removing.set(false);
            self.operation.set(self.operation.get() + 1);
            queue_event(self.upcast(), "abort");
            queue_event(self.upcast(), "updateend");
        }
    }

    fn source(&self) -> Fallible<DomRoot<MediaSource>> {
        self.source.get().ok_or_else(|| {
            Error::InvalidState(Some("The buffer was removed from its source".into()))
        })
    }

    /// The source, if nothing is going on in this buffer.
    fn idle_source(&self) -> Fallible<DomRoot<MediaSource>> {
        let source = self.source()?;
        if self.updating.get() {
            return Err(Error::InvalidState(Some(
                "The buffer is still updating".into(),
            )));
        }
        Ok(source)
    }

    /// Runs `work` later and reports it with events.
    fn update(
        &self,
        work: impl FnOnce(&SourceBuffer, &MediaSource) -> Result<(), ()> + Send + 'static,
    ) {
        self.updating.set(true);
        self.operation.set(self.operation.get() + 1);
        let operation = self.operation.get();
        queue_event(self.upcast(), "updatestart");

        let trusted = Trusted::new(self);
        self.global()
            .task_manager()
            .media_element_task_source()
            .queue(task!(update_source_buffer: move |cx| {
                let this = trusted.root();
                if this.operation.get() != operation {
                    return;
                }
                let Some(source) = this.source.get() else {
                    return;
                };
                let result = work(&this, &source);
                if result.is_ok() {
                    if source.data().received_init(this.id()) {
                        source.activate(cx, &this);
                    }
                    source.changed(cx);
                }
                this.removing.set(false);
                this.updating.set(false);
                if result.is_ok() {
                    queue_event(this.upcast(), "update");
                    queue_event(this.upcast(), "updateend");
                } else {
                    // https://w3c.github.io/media-source/#sourcebuffer-append-error
                    source.data().reset_parser(this.id());
                    queue_event(this.upcast(), "error");
                    queue_event(this.upcast(), "updateend");
                    source.end(cx, Some(EndOfStreamError::Decode));
                }
            }));
    }

    fn set_window(&self, source: &MediaSource) {
        source.data().set_append_window(
            self.id(),
            self.append_window_start.get(),
            self.append_window_end.get(),
        );
    }
}

impl SourceBufferMethods<crate::DomTypeHolder> for SourceBuffer {
    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-mode>
    fn Mode(&self) -> AppendMode {
        self.mode.get()
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-mode>
    fn SetMode(&self, value: AppendMode) -> ErrorResult {
        let source = self.idle_source()?;
        source.reopen();
        source
            .data()
            .set_sequence(self.id(), value == AppendMode::Sequence);
        self.mode.set(value);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-updating>
    fn Updating(&self) -> bool {
        self.updating.get()
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-buffered>
    fn GetBuffered(&self, cx: &mut JSContext) -> Fallible<DomRoot<TimeRanges>> {
        let source = self.source()?;
        let mut ranges = TimeRangesContainer::default();
        for range in source.data().buffered_in(self.id()) {
            let _ = ranges.add(range.start, range.end);
        }
        Ok(TimeRanges::new(cx, self.global().as_window(), ranges))
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-timestampoffset>
    fn TimestampOffset(&self) -> Finite<f64> {
        Finite::wrap(
            self.source
                .get()
                .map_or(0., |source| source.data().timestamp_offset(self.id())),
        )
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-timestampoffset>
    fn SetTimestampOffset(&self, value: Finite<f64>) -> ErrorResult {
        let source = self.idle_source()?;
        source.reopen();
        source.data().set_timestamp_offset(self.id(), *value);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-appendwindowstart>
    fn AppendWindowStart(&self) -> Finite<f64> {
        Finite::wrap(self.append_window_start.get())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-appendwindowstart>
    fn SetAppendWindowStart(&self, value: Finite<f64>) -> ErrorResult {
        let source = self.idle_source()?;
        if *value < 0. || *value >= self.append_window_end.get() {
            return Err(Error::Type(c"Not before the end of the window".into()));
        }
        self.append_window_start.set(*value);
        self.set_window(&source);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-appendwindowend>
    fn AppendWindowEnd(&self) -> f64 {
        self.append_window_end.get()
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-appendwindowend>
    fn SetAppendWindowEnd(&self, value: f64) -> ErrorResult {
        let source = self.idle_source()?;
        if value.is_nan() || value <= self.append_window_start.get() {
            return Err(Error::Type(c"Not after the start of the window".into()));
        }
        self.append_window_end.set(value);
        self.set_window(&source);
        Ok(())
    }

    // https://w3c.github.io/media-source/#dom-sourcebuffer-onupdatestart
    event_handler!(updatestart, GetOnupdatestart, SetOnupdatestart);

    // https://w3c.github.io/media-source/#dom-sourcebuffer-onupdate
    event_handler!(update, GetOnupdate, SetOnupdate);

    // https://w3c.github.io/media-source/#dom-sourcebuffer-onupdateend
    event_handler!(updateend, GetOnupdateend, SetOnupdateend);

    // https://w3c.github.io/media-source/#dom-sourcebuffer-onerror
    event_handler!(error, GetOnerror, SetOnerror);

    // https://w3c.github.io/media-source/#dom-sourcebuffer-onabort
    event_handler!(abort, GetOnabort, SetOnabort);

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-appendbuffer>
    fn AppendBuffer(&self, _cx: &mut JSContext, data: ArrayBufferViewOrArrayBuffer) -> ErrorResult {
        let source = self.idle_source()?;
        if source
            .element()
            .is_none_or(|element| element.in_error_state())
        {
            return Err(Error::InvalidState(Some("Playback has failed".into())));
        }
        let data = match data {
            ArrayBufferViewOrArrayBuffer::ArrayBufferView(view) => view.to_vec(),
            ArrayBufferViewOrArrayBuffer::ArrayBuffer(buffer) => buffer.to_vec(),
        }
        .ok_or_else(|| Error::Type(c"The buffer was given away".into()))?;
        source.reopen();
        if !source.data().make_room(self.id(), data.len()) {
            return Err(Error::QuotaExceeded {
                quota: None,
                requested: None,
            });
        }
        self.update(move |this, source| {
            source
                .data()
                .append(this.id(), &data)
                .map_err(|error| warn!("Could not append media data: {error:?}"))
        });
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-abort>
    fn Abort(&self) -> ErrorResult {
        let source = self.source()?;
        if !source.is_open() {
            return Err(Error::InvalidState(Some("The source is not open".into())));
        }
        if self.removing.get() {
            return Err(Error::InvalidState(Some("Data is being removed".into())));
        }
        self.stop_updating();
        source.data().reset_parser(self.id());
        self.append_window_start.set(0.);
        self.append_window_end.set(f64::INFINITY);
        self.set_window(&source);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-changetype>
    fn ChangeType(&self, type_: DOMString) -> ErrorResult {
        if type_.is_empty() {
            return Err(Error::Type(c"The type is empty".into()));
        }
        let source = self.idle_source()?;
        let Some(container) = container_of(&type_.str()) else {
            return Err(Error::NotSupported(Some(format!(
                "Cannot play {}",
                &*type_.str()
            ))));
        };
        source.reopen();
        source.data().change_type(self.id(), container);
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-remove>
    fn Remove(&self, start: Finite<f64>, end: f64) -> ErrorResult {
        let source = self.idle_source()?;
        let duration = source.data().duration();
        if duration.is_nan() || *start < 0. || *start > duration || end.is_nan() || end <= *start {
            return Err(Error::Type(c"Not a range of the media".into()));
        }
        source.reopen();
        self.removing.set(true);
        let start = *start;
        self.update(move |this, source| {
            source.data().remove(this.id(), start, end);
            Ok(())
        });
        Ok(())
    }
}
