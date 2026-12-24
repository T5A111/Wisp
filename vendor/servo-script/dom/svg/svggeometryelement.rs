/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use html5ever::{LocalName, Prefix};
use js::context::JSContext;
use kurbo::{BezPath, ParamCurve, ParamCurveArclen};
use stylo_dom::ElementState;

use crate::dom::bindings::codegen::Bindings::SVGGeometryElementBinding::SVGGeometryElementMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::root::DomRoot;
use crate::dom::document::Document;
use crate::dom::dompoint::DOMPoint;
use crate::dom::element::Element;
use crate::dom::node::NodeTraits;
use crate::dom::node::virtualmethods::VirtualMethods;
use crate::dom::svg::svggraphicselement::SVGGraphicsElement;

#[dom_struct]
pub(crate) struct SVGGeometryElement {
    svggraphicselement: SVGGraphicsElement,
}

impl SVGGeometryElement {
    pub(crate) fn new_inherited(
        tag_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
    ) -> SVGGeometryElement {
        SVGGeometryElement::new_inherited_with_state(
            ElementState::empty(),
            tag_name,
            prefix,
            document,
        )
    }

    pub(crate) fn new_inherited_with_state(
        state: ElementState,
        tag_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
    ) -> SVGGeometryElement {
        SVGGeometryElement {
            svggraphicselement: SVGGraphicsElement::new_inherited_with_state(
                state, tag_name, prefix, document,
            ),
        }
    }
}

impl SVGGeometryElement {
    /// Wisp: <https://svgwg.org/svg2-draft/paths.html#TermEquivalentPath>, from the
    /// attributes.
    fn equivalent_path(&self) -> BezPath {
        let element = self.upcast::<Element>();
        let text = |name: &str| {
            element
                .get_attribute_string_value(&LocalName::from(name))
                .unwrap_or_default()
        };
        let number = |name: &str| {
            text(name)
                .trim()
                .trim_end_matches("px")
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
        };
        let or_zero = |name: &str| number(name).unwrap_or(0.);
        let path = match &**element.local_name() {
            "path" => text("d"),
            "line" => format!(
                "M{} {}L{} {}",
                or_zero("x1"),
                or_zero("y1"),
                or_zero("x2"),
                or_zero("y2")
            ),
            name @ ("polyline" | "polygon") => {
                let points = text("points");
                if points.trim().is_empty() {
                    String::new()
                } else {
                    format!("M{points}{}", if name == "polygon" { "Z" } else { "" })
                }
            },
            name @ ("circle" | "ellipse") => {
                let (rx, ry) = if name == "circle" {
                    (or_zero("r"), or_zero("r"))
                } else {
                    let (rx, ry) = (number("rx"), number("ry"));
                    (rx.or(ry).unwrap_or(0.), ry.or(rx).unwrap_or(0.))
                };
                if rx <= 0. || ry <= 0. {
                    return BezPath::new();
                }
                let (x, y) = (or_zero("cx"), or_zero("cy"));
                format!(
                    "M{} {y}A{rx} {ry} 0 0 1 {} {y}A{rx} {ry} 0 0 1 {} {y}Z",
                    x + rx,
                    x - rx,
                    x + rx
                )
            },
            "rect" => {
                let (x, y) = (or_zero("x"), or_zero("y"));
                let (w, h) = (or_zero("width"), or_zero("height"));
                if w <= 0. || h <= 0. {
                    return BezPath::new();
                }
                let (rx, ry) = (number("rx"), number("ry"));
                let rx_used = rx.or(ry).unwrap_or(0.).clamp(0., w / 2.);
                let ry_used = ry.or(rx).unwrap_or(0.).clamp(0., h / 2.);
                if rx_used == 0. || ry_used == 0. {
                    format!("M{x} {y}h{w}v{h}h{}Z", -w)
                } else {
                    let (rx, ry) = (rx_used, ry_used);
                    let (across, down) = (w - 2. * rx, h - 2. * ry);
                    format!(
                        "M{} {y}h{across}a{rx} {ry} 0 0 1 {rx} {ry}v{down}\
                         a{rx} {ry} 0 0 1 {} {ry}h{}a{rx} {ry} 0 0 1 {} {}v{}\
                         a{rx} {ry} 0 0 1 {rx} {}Z",
                        x + rx,
                        -rx,
                        -across,
                        -rx,
                        -ry,
                        -down,
                        -ry
                    )
                }
            },
            _ => String::new(),
        };
        BezPath::from_svg(&path).unwrap_or_default()
    }
}

/// How exact lengths are, in user units.
const ACCURACY: f64 = 0.01;

impl SVGGeometryElementMethods<crate::DomTypeHolder> for SVGGeometryElement {
    /// <https://svgwg.org/svg2-draft/types.html#__svg__SVGGeometryElement__getTotalLength>
    fn GetTotalLength(&self) -> Finite<f32> {
        let length: f64 = self
            .equivalent_path()
            .segments()
            .map(|segment| segment.arclen(ACCURACY))
            .sum();
        Finite::new(length as f32).unwrap_or_default()
    }

    /// <https://svgwg.org/svg2-draft/types.html#__svg__SVGGeometryElement__getPointAtLength>
    fn GetPointAtLength(&self, cx: &mut JSContext, distance: Finite<f32>) -> DomRoot<DOMPoint> {
        let path = self.equivalent_path();
        let mut left = f64::from(*distance).max(0.);
        let mut point = path
            .segments()
            .next()
            .map(|segment| segment.start())
            .unwrap_or_default();
        for segment in path.segments() {
            let length = segment.arclen(ACCURACY);
            if left <= length {
                point = segment.eval(if length > 0. {
                    segment.inv_arclen(left, ACCURACY)
                } else {
                    0.
                });
                break;
            }
            left -= length;
            point = segment.end();
        }
        DOMPoint::new(cx, &self.owner_global(), point.x, point.y, 0., 1.)
    }
}

impl VirtualMethods for SVGGeometryElement {
    fn super_type(&self) -> Option<&dyn VirtualMethods> {
        Some(self.upcast::<SVGGraphicsElement>() as &dyn VirtualMethods)
    }
}
