/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Wisp: SVG files that `<use href="file.svg#name">` takes its content from.
//! <https://svgwg.org/svg2-draft/linking.html#processingURL>

use bytes::Bytes;
use js::context::JSContext;
use net_traits::request::{Destination, RequestId};
use net_traits::{FetchMetadata, NetworkError, ResourceFetchTiming};
use script_traits::DocumentActivity;
use servo_url::ServoUrl;

use crate::dom::bindings::codegen::Bindings::DOMParserBinding::SupportedType;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::DOMString;
use crate::dom::csp::Violation;
use crate::dom::document::{Document, HasBrowsingContext, IsHTMLDocument};
use crate::dom::globalscope::GlobalScope;
use crate::dom::performance::performanceresourcetiming::InitiatorType;
use crate::dom::security::csp::GlobalCspReporting;
use crate::dom::servoparser::ServoParser;
use crate::dom::svg::svgsvgelement::SVGSVGElement;
use crate::event_loop::document_loader::DocumentLoader;
use crate::fetch::fetch::{RequestWithGlobalScope, create_a_potential_cors_request};
use crate::fetch::network_listener::{self, FetchResponseListener, ResourceTimingListener};

/// Larger files are not kept.
const MOST_BYTES: usize = 8 * 1024 * 1024;

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
pub(crate) enum SvgResource {
    /// The elements to draw again when the file is here.
    Loading(Vec<Dom<SVGSVGElement>>),
    Loaded(Dom<Document>),
    Failed,
}

impl Document {
    /// The document in the file at `url`, which has no fragment. When it is not here yet
    /// it is requested, and `user` is drawn again later.
    pub(crate) fn svg_resource(
        &self,
        url: &ServoUrl,
        user: &SVGSVGElement,
    ) -> Option<DomRoot<Document>> {
        if let Some(resource) = self.svg_resources().borrow_mut().get_mut(url) {
            return match resource {
                SvgResource::Loaded(document) => Some(document.as_rooted()),
                SvgResource::Loading(users) => {
                    if !users.iter().any(|other| **other == *user) {
                        users.push(Dom::from_ref(user));
                    }
                    None
                },
                SvgResource::Failed => None,
            };
        }

        self.svg_resources().borrow_mut().insert(
            url.clone(),
            SvgResource::Loading(vec![Dom::from_ref(user)]),
        );
        let global = self.window().as_global_scope();
        let request = create_a_potential_cors_request(
            Some(self.webview_id()),
            url.clone(),
            Destination::Image,
            None,
            Some(true),
            global.get_referrer(),
        )
        .with_global_scope(global);
        self.fetch_background(
            request,
            SvgResourceListener {
                document: Trusted::new(self),
                url: url.clone(),
                payload: vec![],
                failed: false,
            },
        );
        None
    }

    fn finish_svg_resource(&self, cx: &mut JSContext, url: &ServoUrl, source: Option<String>) {
        let resource = source.map(|source| self.parse_svg_resource(cx, url, source));
        let users: Vec<DomRoot<SVGSVGElement>> = {
            let mut resources = self.svg_resources().borrow_mut();
            let resource = match &resource {
                Some(document) => SvgResource::Loaded(Dom::from_ref(&**document)),
                None => SvgResource::Failed,
            };
            match resources.insert(url.clone(), resource) {
                Some(SvgResource::Loading(users)) => {
                    users.iter().map(|user| user.as_rooted()).collect()
                },
                _ => vec![],
            }
        };
        if resource.is_some() {
            for user in users {
                user.invalidate_cached_serialized_subtree_and_rasterization_result(cx.no_gc());
            }
        }
    }

    /// Like `DOMParser`: scripts in the file don't run.
    fn parse_svg_resource(
        &self,
        cx: &mut JSContext,
        url: &ServoUrl,
        source: String,
    ) -> DomRoot<Document> {
        let document = Document::new(
            cx,
            self.window(),
            HasBrowsingContext::No,
            Some(url.clone()),
            None,
            self.origin().clone(),
            None,
            IsHTMLDocument::NonHTMLDocument,
            Some(
                SupportedType::Image_svg_xml
                    .as_str()
                    .parse()
                    .expect("Supported type is not a MIME type"),
            ),
            None,
            DocumentActivity::Inactive,
            DocumentLoader::new(&self.loader()),
            None,
            None,
            false,
            false,
            Some(self.insecure_requests_policy()),
            self.has_trustworthy_ancestor_or_current_origin(),
            self.custom_element_reaction_stack(),
            self.creation_sandboxing_flag_set(),
            self.pipeline_id(),
            self.image_cache(),
        );
        ServoParser::parse_xml_document(
            cx,
            &document,
            Some(DOMString::from(source)),
            url.clone(),
            None,
        );
        document
    }
}

struct SvgResourceListener {
    document: Trusted<Document>,
    url: ServoUrl,
    payload: Vec<u8>,
    failed: bool,
}

impl FetchResponseListener for SvgResourceListener {
    fn process_request_body(&mut self, _: &GlobalScope, _: RequestId) {}

    fn process_response(
        &mut self,
        _: &mut JSContext,
        _: &GlobalScope,
        _: RequestId,
        metadata: Result<FetchMetadata, NetworkError>,
    ) {
        self.failed = match metadata {
            Ok(FetchMetadata::Unfiltered(metadata)) => !metadata.status.is_success(),
            Ok(FetchMetadata::Filtered { unsafe_, .. }) => !unsafe_.status.is_success(),
            Err(_) => true,
        };
    }

    fn process_response_chunk(
        &mut self,
        _: &mut JSContext,
        _: &GlobalScope,
        _: RequestId,
        payload: Bytes,
    ) {
        if self.payload.len() + payload.len() > MOST_BYTES {
            self.failed = true;
        }
        if !self.failed {
            self.payload.extend_from_slice(&payload);
        }
    }

    fn process_response_eof(
        mut self,
        cx: &mut JSContext,
        global: &GlobalScope,
        _: RequestId,
        status: Result<(), NetworkError>,
        timing: ResourceFetchTiming,
    ) {
        let payload = std::mem::take(&mut self.payload);
        let source = (status.is_ok() && !self.failed)
            .then(|| String::from_utf8_lossy(&payload).into_owned());
        self.document
            .root()
            .finish_svg_resource(cx, &self.url, source);
        network_listener::submit_timing(cx, global, &self, &status, &timing);
    }

    fn process_csp_violations(
        &mut self,
        cx: &mut JSContext,
        global: &GlobalScope,
        _: RequestId,
        violations: Vec<Violation>,
    ) {
        global.report_csp_violations(cx, violations, None, None);
    }

    fn should_invoke(&self) -> bool {
        true
    }
}

impl ResourceTimingListener for SvgResourceListener {
    fn resource_timing_information(&self) -> (InitiatorType, ServoUrl) {
        (InitiatorType::LocalName("use".into()), self.url.clone())
    }
}
