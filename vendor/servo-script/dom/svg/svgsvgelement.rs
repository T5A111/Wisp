/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use atomic_refcell::AtomicRefCell;
use base64::Engine as _;
use cssparser::Parser;
use dom_struct::dom_struct;
use html5ever::{LocalName, Prefix, QualName, local_name, ns};
use js::context::{JSContext, NoGC};
use js::rust::HandleObject;
use layout_api::SVGElementData;
use script_bindings::cell::DomRefCell;
use servo_url::ServoUrl;
use style::attr::{AttrValue, parse_double};
use style::color::AbsoluteColor;
use style::parser::ParserContext;
use style::properties::{ComputedValues, LonghandId, PropertyDeclarationId};
use style::str::char_is_whitespace;
use style::stylesheets::Origin;
use style::values::computed::{SVGPaint, SVGPaintKind};
use style::values::specified::LengthPercentage;
use style_traits::{ParsingMode, ToCss};
use uuid::Uuid;
use xml5ever::serialize::TraversalScope;

use crate::dom::bindings::codegen::Bindings::DocumentBinding::DocumentMethods;
use crate::dom::bindings::codegen::Bindings::NodeBinding::NodeMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{DomRoot, LayoutDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::console::Console;
use crate::dom::document::Document;
use crate::dom::element::attributes::storage::AttrRef;
use crate::dom::element::{
    AttributeMutation, CustomElementCreationMode, Element, ElementCreator,
};
use crate::dom::iterators::ShadowIncluding;
use crate::dom::node::virtualmethods::VirtualMethods;
use crate::dom::node::{
    ChildrenMutation, CloneChildrenFlag, Node, NodeDamage, NodeTraits, UnbindContext,
};
use crate::dom::svg::svggraphicselement::SVGGraphicsElement;

#[dom_struct]
pub(crate) struct SVGSVGElement {
    svggraphicselement: SVGGraphicsElement,
    #[no_trace]
    uuid: Uuid,
    viewbox_ratio: Cell<Option<f32>>,
    // The XML source of subtree rooted at this SVG element, serialized into
    // a base64 encoded `data:` url. This is cached to avoid recomputation
    // on each layout and must be invalidated when the subtree changes.
    #[no_trace]
    cached_serialized_data_url: AtomicRefCell<Option<Result<ServoUrl, ()>>>,
    /// Wisp: The colors of this element and its children when they were last compared.
    paint: DomRefCell<String>,
}

/// Wisp: What the serialized copy cannot inherit from the surrounding document.
fn paint_attributes(
    style: &ComputedValues,
    is_dark: bool,
) -> [(&'static str, Option<String>, &'static str); 7] {
    let color = style.get_inherited_text().color.clone();
    let css = |color: AbsoluteColor| {
        let mut color = color.into_srgb_legacy();
        // As layout does it with text.
        if is_dark && pixels::dark::on() {
            let [r, g, b] = pixels::dark::ink([color.components.0, color.components.1, color.components.2]);
            color = AbsoluteColor::srgb_legacy(
                (r * 255.).round() as u8,
                (g * 255.).round() as u8,
                (b * 255.).round() as u8,
                color.alpha,
            );
        }
        color.to_css_string()
    };
    let paint = |paint: &SVGPaint| match &paint.kind {
        SVGPaintKind::None => Some("none".to_owned()),
        SVGPaintKind::Color(value) => Some(css(value.resolve_to_absolute(&color))),
        // The copy finds gradients by the original attribute.
        _ => None,
    };
    let text = |id| Some(style.computed_value_to_string(PropertyDeclarationId::Longhand(id)));
    let svg = style.get_inherited_svg();
    [
        ("color", Some(css(color)), "rgb(0, 0, 0)"),
        ("fill", paint(&svg.fill), "rgb(0, 0, 0)"),
        ("stroke", paint(&svg.stroke), "none"),
        ("stroke-width", text(LonghandId::StrokeWidth), "1px"),
        ("fill-opacity", text(LonghandId::FillOpacity), "1"),
        ("stroke-opacity", text(LonghandId::StrokeOpacity), "1"),
        ("fill-rule", text(LonghandId::FillRule), "nonzero"),
    ]
}

impl SVGSVGElement {
    fn new_inherited(
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
    ) -> SVGSVGElement {
        SVGSVGElement {
            svggraphicselement: SVGGraphicsElement::new_inherited(local_name, prefix, document),
            uuid: Uuid::new_v4(),
            viewbox_ratio: Default::default(),
            cached_serialized_data_url: Default::default(),
            paint: Default::default(),
        }
    }

    #[cfg_attr(crown, allow(crown::unrooted_must_root))]
    pub(crate) fn new(
        cx: &mut js::context::JSContext,
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
        proto: Option<HandleObject>,
    ) -> DomRoot<SVGSVGElement> {
        Node::reflect_weak_referenceable_node_with_proto(
            cx,
            Rc::new(SVGSVGElement::new_inherited(local_name, prefix, document)),
            document,
            proto,
        )
    }

    pub(crate) fn needs_serialization(&self) -> bool {
        self.cached_serialized_data_url.borrow().is_none()
    }

    /// Wisp: Drop the serialized copy when the colors differ from the last time. Returns
    /// whether they do.
    pub(crate) fn update_paint(&self, no_gc: &NoGC) -> bool {
        let is_dark = self.owner_window().is_dark();
        let mut paint = String::new();
        let mut add = |element: &Element| {
            if let Some(style) = element.style_without_reflow() {
                for (_, value, _) in paint_attributes(&style, is_dark) {
                    paint.push_str(value.as_deref().unwrap_or("-"));
                    paint.push(';');
                }
            }
        };
        add(self.upcast());
        for child in self.upcast::<Node>().children().take(16) {
            if let Some(child) = child.downcast::<Element>() {
                add(child);
            }
        }
        let previous = std::mem::replace(&mut *self.paint.borrow_mut(), paint);
        let changed = !previous.is_empty() && previous != *self.paint.borrow();
        if changed && !self.needs_serialization() {
            self.invalidate_cached_serialized_subtree_and_rasterization_result(no_gc);
        }
        changed
    }

    /// Wisp: Give the copy the computed colors of this element.
    fn copy_paint(&self, cx: &mut JSContext, copy: &Element) {
        let is_dark = self.owner_window().is_dark();
        let Some(style) = self.upcast::<Element>().style_without_reflow() else {
            return;
        };
        for (name, value, initial) in paint_attributes(&style, is_dark) {
            let Some(value) = value else { continue };
            let name = LocalName::from(name);
            let author = copy
                .has_attribute(&name)
                .then(|| copy.get_string_attribute(&name));
            // Variables are not supported here. The script resolves them.
            let skip = match &author {
                Some(author) => author.str().trim_start().starts_with("var("),
                None => value == initial,
            };
            if !skip {
                copy.set_string_attribute(cx, &name, value.into());
            }
        }
    }

    /// Give the children in the copy their computed colors. Only the direct children have
    /// a style, as nothing in an `<svg>` is displayed on its own. svg_color.js does this
    /// for deeper elements, but it cannot see those in shadow trees.
    fn copy_paint_of_children(&self, cx: &mut JSContext, copy: &Node) {
        let Some(own) = self.upcast::<Element>().style_without_reflow() else {
            return;
        };
        let is_dark = self.owner_window().is_dark();
        let inherited = paint_attributes(&own, is_dark);
        let children: Vec<_> = std::iter::zip(self.upcast::<Node>().children(), copy.children())
            .filter_map(|(child, copy)| {
                Some((
                    DomRoot::downcast::<Element>(child)?,
                    DomRoot::downcast::<Element>(copy)?,
                ))
            })
            .collect();
        for (child, copy) in children {
            let Some(style) = child.style_without_reflow() else {
                continue;
            };
            if std::ptr::eq(style.get_inherited_svg(), own.get_inherited_svg()) &&
                std::ptr::eq(style.get_inherited_text(), own.get_inherited_text())
            {
                continue;
            }
            for ((name, value, _), (_, inherited, _)) in
                std::iter::zip(paint_attributes(&style, is_dark), &inherited)
            {
                let name = LocalName::from(name);
                let is_variable = || {
                    copy.get_string_attribute(&name)
                        .str()
                        .trim_start()
                        .starts_with("var(")
                };
                if let Some(value) = value &&
                    Some(&value) != inherited.as_ref() &&
                    !is_variable()
                {
                    copy.set_string_attribute(cx, &name, value.into());
                }
            }
        }
    }

    pub(crate) fn serialize_and_cache_subtree(&self, cx: &mut js::context::JSContext) {
        let document_fragment = self.owner_document().CreateDocumentFragment(cx);
        let cloned_node = Node::clone(
            cx,
            self.upcast(),
            None,
            CloneChildrenFlag::CloneChildren,
            None,
        );
        if document_fragment
            .upcast::<Node>()
            .AppendChild(cx, &cloned_node)
            .is_err()
        {
            error!("Unable to clone SVG tree");
            *self.cached_serialized_data_url.borrow_mut() = Some(Err(()));
            return;
        }

        if let Some(copy) = cloned_node.downcast::<Element>() {
            self.copy_paint(cx, copy);
        }
        self.copy_paint_of_children(cx, &cloned_node);
        self.process_use_elements(cx, &cloned_node);

        let Ok(xml_source) = cloned_node.xml_serialize(TraversalScope::IncludeNode) else {
            *self.cached_serialized_data_url.borrow_mut() = Some(Err(()));
            return;
        };

        let xml_source: String = xml_source.into();
        let base64_encoded_source = base64::engine::general_purpose::STANDARD.encode(xml_source);
        let data_url = format!("data:image/svg+xml;base64,{base64_encoded_source}");
        match ServoUrl::parse(&data_url) {
            Ok(url) => *self.cached_serialized_data_url.borrow_mut() = Some(Ok(url)),
            Err(error) => error!("Unable to parse serialized SVG data url: {error}"),
        };
    }

    fn process_use_elements(&self, cx: &mut JSContext, root_node: &Node) {
        // Wisp: The copies go into a `<defs>`, so that only the `<use>` elements draw them.
        let mut definitions = None;
        let mut copied = HashSet::new();
        let mut elements = use_elements(root_node);
        while let Some(element) = elements.pop() {
            // The copy can have such elements as well.
            if let Some(copy) = self.process_single_use_element(
                cx,
                &element,
                root_node,
                &mut definitions,
                &mut copied,
            ) {
                elements.extend(use_elements(&copy));
            }
        }
    }

    fn process_single_use_element(
        &self,
        cx: &mut JSContext,
        use_element: &Element,
        root_node: &Node,
        definitions: &mut Option<DomRoot<Element>>,
        copied: &mut HashSet<String>,
    ) -> Option<DomRoot<Node>> {
        let href = use_href(use_element)?;
        let href = href.trim();

        let document = self.upcast::<Node>().owner_doc();
        let (source, file, id) = if let Some(id) = href.strip_prefix('#') {
            (document, None, id.to_owned())
        } else {
            let mut url = document.base_url().join(href).ok()?;
            let id = url.fragment()?.to_owned();
            url.as_mut_url().set_fragment(None);
            // From <https://svgwg.org/svg2-draft/struct.html#UseElement>: the file has to be
            // from the same origin.
            if !matches!(url.scheme(), "http" | "https") ||
                url.origin() != *document.origin().immutable()
            {
                return None;
            }
            set_use_href(cx, use_element, format!("#{id}"));
            (document.svg_resource(&url, self)?, Some(url), id)
        };
        if copied.contains(&id) {
            return None;
        }

        let referenced_element = source.GetElementById(cx, DOMString::from(id.as_str()))?;
        let referenced_node = referenced_element.upcast::<Node>();

        // Don't use this node if it doesn't have an `<svg>` ancestor.
        if !referenced_node
            .inclusive_ancestors_unrooted(cx.no_gc(), ShadowIncluding::No)
            .any(|ancestor| ancestor.is::<SVGSVGElement>())
        {
            return None;
        };

        // Don't use this node if it already exists within the same `<svg>` element.
        if referenced_node
            .inclusive_ancestors_unrooted(cx.no_gc(), ShadowIncluding::No)
            .any(|ancestor| *ancestor == self.upcast())
        {
            return None;
        };
        copied.insert(id);

        let cloned_node = Node::clone(
            cx,
            referenced_node,
            None,
            CloneChildrenFlag::CloneChildren,
            None,
        );
        // References inside a file are to that file.
        if let Some(file) = file {
            for element in use_elements(&cloned_node) {
                if let Some(inner) = use_href(&element).filter(|inner| inner.starts_with('#')) {
                    set_use_href(cx, &element, format!("{}{inner}", file.as_str()));
                }
            }
        }

        let definitions = definitions.get_or_insert_with(|| {
            let element = Element::create(
                cx,
                QualName::new(None, ns!(svg), LocalName::from("defs")),
                None,
                &self.owner_document(),
                ElementCreator::ScriptCreated,
                CustomElementCreationMode::Asynchronous,
                None,
            );
            let _ = root_node.AppendChild(cx, element.upcast());
            element
        });
        let _ = definitions
            .upcast::<Node>()
            .AppendChild(cx, &cloned_node);
        Some(cloned_node)
    }

    pub(crate) fn invalidate_cached_serialized_subtree_and_rasterization_result(&self, no_gc: &NoGC) {
        let owner_window = self.owner_window();
        owner_window
            .image_cache()
            .evict_rasterized_image(&self.uuid);
        if let Some(Ok(url)) = &*self.cached_serialized_data_url.borrow() {
            owner_window.layout_mut().remove_cached_image(url);
            owner_window.image_cache().evict_completed_image(
                url,
                owner_window.origin().immutable(),
                &None,
            );
        }

        *self.cached_serialized_data_url.borrow_mut() = None;
        self.upcast::<Node>().dirty(no_gc, NodeDamage::Other);
    }

    /// <https://www.w3.org/TR/SVG11/coords.html#ViewBoxAttribute>
    pub fn ratio_from_view_box(&self, view_box: Option<&DOMString>) -> Option<f32> {
        let view_box = view_box?;

        let view_box_str = view_box.str();
        let mut iter = view_box_str
            .split(|c| char_is_whitespace(c) || c == ',')
            .filter(|part| !part.is_empty());
        let _min_x = iter.next().and_then(|string| parse_double(string).ok())?;
        let _min_y = iter.next().and_then(|string| parse_double(string).ok())?;

        let width = iter.next().and_then(|string| parse_double(string).ok())?;
        if width == 0f64 {
            return None;
        }
        let height = iter.next().and_then(|string| parse_double(string).ok())?;
        if height == 0f64 {
            return None;
        }
        if width < 0f64 || height < 0f64 {
            Console::error_to_console(
                &self.global(),
                "ViewBox does not have valid dimension".into(),
            );
            return None;
        }

        if iter.next().is_none() {
            Some(width as f32 / height as f32)
        } else {
            None
        }
    }
}

fn use_elements(root: &Node) -> Vec<DomRoot<Element>> {
    root.traverse_preorder(ShadowIncluding::No)
        .filter_map(DomRoot::downcast::<Element>)
        .filter(|element| element.local_name() == &local_name!("use"))
        .collect()
}

/// `href` wins over `xlink:href`.
fn use_href(element: &Element) -> Option<String> {
    let name = local_name!("href");
    element
        .get_attribute_string_value(&name)
        .or_else(|| element.get_attribute_string_value_with_namespace(&ns!(xlink), &name))
}

fn set_use_href(cx: &mut JSContext, element: &Element, href: String) {
    element.remove_attribute(cx, &ns!(xlink), &local_name!("href"));
    element.set_string_attribute(cx, &local_name!("href"), href.into());
}

impl<'dom> LayoutDom<'dom, SVGSVGElement> {
    pub(crate) fn data(self) -> SVGElementData<'dom> {
        let svg_id = self.unsafe_get().uuid;
        let element = self.upcast::<Element>();
        let width = element.get_attr_for_layout(&ns!(), &local_name!("width"));
        let height = element.get_attr_for_layout(&ns!(), &local_name!("height"));
        let view_box_ratio = self.unsafe_get().viewbox_ratio.get();
        SVGElementData {
            source: self
                .unsafe_get()
                .cached_serialized_data_url
                .borrow()
                .clone(),
            width,
            height,
            view_box_ratio,
            svg_id,
        }
    }
}

impl VirtualMethods for SVGSVGElement {
    fn super_type(&self) -> Option<&dyn VirtualMethods> {
        Some(self.upcast::<SVGGraphicsElement>() as &dyn VirtualMethods)
    }

    fn attribute_mutated(
        &self,
        cx: &mut js::context::JSContext,
        attr: AttrRef<'_>,
        mutation: AttributeMutation,
    ) {
        self.super_type()
            .unwrap()
            .attribute_mutated(cx, attr, mutation);

        // Wisp: Not when the attribute is parsed, which a clone skips.
        if *attr.local_name() == local_name!("viewBox") {
            let value = mutation
                .new_value(attr)
                .map(|value| DOMString::from(&**value));
            self.viewbox_ratio
                .set(self.ratio_from_view_box(value.as_ref()));
        }

        self.invalidate_cached_serialized_subtree_and_rasterization_result(cx.no_gc());
    }

    fn attribute_affects_presentational_hints(&self, attr: AttrRef<'_>) -> bool {
        match attr.local_name() {
            &local_name!("width") | &local_name!("height") => true,
            _ => self
                .super_type()
                .unwrap()
                .attribute_affects_presentational_hints(attr),
        }
    }

    fn parse_plain_attribute(&self, name: &LocalName, value: DOMString) -> AttrValue {
        match *name {
            local_name!("width") | local_name!("height") => {
                let value = &value.str();
                let parser = &mut Parser::new(value);
                let doc = self.owner_document();
                let url = doc.url().into_url().into();
                let context = ParserContext::new(
                    Origin::Author,
                    &url,
                    None,
                    ParsingMode::ALLOW_UNITLESS_LENGTH,
                    doc.quirks_mode(),
                    /* namespaces = */ Default::default(),
                    None,
                    None,
                    /* attr_taint = */ Default::default(),
                );
                let val = LengthPercentage::parse_quirky(
                    &context,
                    parser,
                    style::values::specified::AllowQuirks::Always,
                );
                AttrValue::LengthPercentage(value.to_string(), val.ok())
            },

            _ => self
                .super_type()
                .unwrap()
                .parse_plain_attribute(name, value),
        }
    }

    fn children_changed(&self, cx: &mut JSContext, mutation: &ChildrenMutation) {
        if let Some(super_type) = self.super_type() {
            super_type.children_changed(cx, mutation);
        }

        self.invalidate_cached_serialized_subtree_and_rasterization_result(cx.no_gc());
    }

    fn unbind_from_tree(&self, cx: &mut js::context::JSContext, context: &UnbindContext<'_>) {
        if let Some(s) = self.super_type() {
            s.unbind_from_tree(cx, context);
        }

        self.invalidate_cached_serialized_subtree_and_rasterization_result(cx.no_gc());
    }
}
