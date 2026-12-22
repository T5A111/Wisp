/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::cell::{DomRefCell, Ref};
use script_bindings::reflector::reflect_dom_object;

use crate::dom::bindings::codegen::Bindings::SourceBufferListBinding::SourceBufferListMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::eventtarget::EventTarget;
use crate::dom::globalscope::GlobalScope;
use crate::dom::media::mediasource::queue_event;
use crate::dom::media::sourcebuffer::SourceBuffer;

/// <https://w3c.github.io/media-source/#sourcebufferlist>
#[dom_struct]
pub(crate) struct SourceBufferList {
    eventtarget: EventTarget,
    buffers: DomRefCell<Vec<Dom<SourceBuffer>>>,
}

impl SourceBufferList {
    pub(crate) fn new(cx: &mut JSContext, global: &GlobalScope) -> DomRoot<SourceBufferList> {
        reflect_dom_object(
            cx,
            Box::new(SourceBufferList {
                eventtarget: EventTarget::new_inherited(),
                buffers: DomRefCell::new(Vec::new()),
            }),
            global,
        )
    }

    pub(crate) fn buffers(&self) -> Ref<'_, [Dom<SourceBuffer>]> {
        Ref::map(self.buffers.borrow(), |buffers| &**buffers)
    }

    pub(crate) fn contains(&self, buffer: &SourceBuffer) -> bool {
        self.buffers.borrow().iter().any(|entry| &**entry == buffer)
    }

    pub(crate) fn add(&self, buffer: &SourceBuffer) {
        self.buffers.borrow_mut().push(Dom::from_ref(buffer));
        queue_event(self.upcast(), "addsourcebuffer");
    }

    pub(crate) fn remove(&self, buffer: &SourceBuffer) {
        if self.contains(buffer) {
            self.buffers.borrow_mut().retain(|entry| &**entry != buffer);
            queue_event(self.upcast(), "removesourcebuffer");
        }
    }

    pub(crate) fn clear(&self) {
        if !self.buffers.borrow().is_empty() {
            self.buffers.borrow_mut().clear();
            queue_event(self.upcast(), "removesourcebuffer");
        }
    }
}

impl SourceBufferListMethods<crate::DomTypeHolder> for SourceBufferList {
    /// <https://w3c.github.io/media-source/#dom-sourcebufferlist-length>
    fn Length(&self) -> u32 {
        self.buffers.borrow().len() as u32
    }

    /// <https://w3c.github.io/media-source/#dfn-sourcebufferlist-getter>
    fn IndexedGetter(&self, index: u32) -> Option<DomRoot<SourceBuffer>> {
        self.buffers
            .borrow()
            .get(index as usize)
            .map(|buffer| DomRoot::from_ref(&**buffer))
    }

    // https://w3c.github.io/media-source/#dom-sourcebufferlist-onaddsourcebuffer
    event_handler!(
        addsourcebuffer,
        GetOnaddsourcebuffer,
        SetOnaddsourcebuffer
    );

    // https://w3c.github.io/media-source/#dom-sourcebufferlist-onremovesourcebuffer
    event_handler!(
        removesourcebuffer,
        GetOnremovesourcebuffer,
        SetOnremovesourcebuffer
    );
}
