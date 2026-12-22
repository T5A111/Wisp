/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::realm::CurrentRealm;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use servo_media::player::mse::decodes_on_hardware;
use servo_media::{ServoMedia, SupportsMediaType};

use crate::dom::bindings::codegen::Bindings::MediaCapabilitiesBinding::{
    MediaCapabilitiesInfo, MediaCapabilitiesMethods, MediaDecodingConfiguration, MediaDecodingType,
};
use crate::dom::bindings::error::Error;
use crate::dom::bindings::root::DomRoot;
use crate::dom::globalscope::GlobalScope;
use crate::dom::media::mediasource::container_of;
use crate::dom::promise::{Promise, RootedPromise};

/// Every picture passes through main memory on its way to the page.
const MOST_PIXELS: f64 = 3840. * 2160. * 60.;

/// <https://w3c.github.io/media-capabilities/#mediacapabilities>
#[dom_struct]
pub(crate) struct MediaCapabilities {
    reflector_: Reflector,
}

impl MediaCapabilities {
    pub(crate) fn new(cx: &mut JSContext, global: &GlobalScope) -> DomRoot<MediaCapabilities> {
        reflect_dom_object(
            cx,
            Box::new(MediaCapabilities {
                reflector_: Reflector::new(),
            }),
            global,
        )
    }
}

/// The codecs of a type for `kind`, or nothing if it is no such type. A type
/// may name one codec at most, and needs it unless it can only hold one.
fn codec_of(content_type: &str, kind: &str) -> Option<String> {
    let mut parts = content_type.split(';');
    let (family, name) = parts.next()?.trim().split_once('/')?;
    if name.is_empty() || !(family.eq_ignore_ascii_case(kind) || family == "application") {
        return None;
    }
    let mut codecs = String::new();
    for (index, part) in parts.enumerate() {
        let (name, value) = part.split_once('=')?;
        if index > 0 || !name.trim().eq_ignore_ascii_case("codecs") {
            return None;
        }
        codecs = value.trim().trim_matches('"').trim().to_owned();
    }
    (!codecs.contains(',')).then_some(codecs)
}

impl MediaCapabilitiesMethods<crate::DomTypeHolder> for MediaCapabilities {
    /// <https://w3c.github.io/media-capabilities/#dom-mediacapabilities-decodinginfo>
    fn DecodingInfo(
        &self,
        cx: &mut CurrentRealm,
        configuration: &MediaDecodingConfiguration,
    ) -> RootedPromise {
        let promise = Promise::new_in_realm(cx);
        let video = configuration.parent.video.as_ref();
        let audio = configuration.parent.audio.as_ref();
        let picture = video.map(|video| video.contentType.to_string());
        let sound = audio.map(|audio| audio.contentType.to_string());
        let codecs = [(&picture, "video"), (&sound, "audio")].map(|(content_type, kind)| {
            content_type
                .as_ref()
                .map(|content_type| codec_of(content_type, kind))
        });
        let rate = video.map_or(1., |video| *video.framerate);
        if (video.is_none() && audio.is_none()) || codecs.contains(&Some(None)) || rate <= 0. {
            promise.reject_error(cx, Error::Type(c"Invalid media configuration".to_owned()));
            return promise;
        }

        let playable = |content_type: &String| match configuration.type_ {
            MediaDecodingType::File => {
                ServoMedia::get().can_play_type(content_type) == SupportsMediaType::Probably ||
                    // Such a type says everything without a codec.
                    (!content_type.contains(';') &&
                        content_type != "video/mp4" &&
                        content_type != "video/webm" &&
                        ServoMedia::get().can_play_type(content_type) !=
                            SupportsMediaType::No)
            },
            MediaDecodingType::Media_source => container_of(content_type).is_some(),
            MediaDecodingType::Webrtc => false,
        };
        let bright = video.is_some_and(|video| {
            video.hdrMetadataType.is_some() ||
                video
                    .transferFunction
                    .as_ref()
                    .is_some_and(|name| *name.str() != *"srgb")
        });
        let supported = configuration.keySystemConfiguration.is_none() &&
            !bright &&
            picture.iter().chain(&sound).all(playable);
        let smooth = supported &&
            video.is_none_or(|video| {
                f64::from(video.width) * f64::from(video.height) * rate <= MOST_PIXELS
            });
        let [codec, _] = codecs;
        let hardware = codec
            .flatten()
            .is_none_or(|codec| decodes_on_hardware(&codec));
        promise.resolve_native(
            cx,
            &MediaCapabilitiesInfo {
                supported,
                smooth,
                powerEfficient: smooth && hardware,
            },
        );
        promise
    }
}
