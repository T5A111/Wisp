/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::{Reflector, reflect_dom_object};

use crate::dom::bindings::codegen::Bindings::PerformanceBinding::PerformanceMethods;
use crate::dom::bindings::codegen::Bindings::VideoPlaybackQualityBinding::VideoPlaybackQualityMethods;
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::root::DomRoot;
use crate::dom::window::Window;

/// <https://w3c.github.io/media-playback-quality/#the-videoplaybackquality-interface>
#[dom_struct]
pub(crate) struct VideoPlaybackQuality {
    reflector_: Reflector,
    creation_time: f64,
    total: u32,
}

impl VideoPlaybackQuality {
    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        total: u32,
    ) -> DomRoot<VideoPlaybackQuality> {
        let creation_time = *window.Performance(cx).Now();
        reflect_dom_object(
            cx,
            Box::new(VideoPlaybackQuality {
                reflector_: Reflector::new(),
                creation_time,
                total,
            }),
            window,
        )
    }
}

impl VideoPlaybackQualityMethods<crate::DomTypeHolder> for VideoPlaybackQuality {
    fn CreationTime(&self) -> Finite<f64> {
        Finite::wrap(self.creation_time)
    }

    /// Late pictures are left out before they are counted.
    fn DroppedVideoFrames(&self) -> u32 {
        0
    }

    fn TotalVideoFrames(&self) -> u32 {
        self.total
    }

    fn CorruptedVideoFrames(&self) -> u32 {
        0
    }
}
