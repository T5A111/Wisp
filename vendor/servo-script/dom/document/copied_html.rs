/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Wisp: the selection as HTML for the clipboard. Only what other programs and editors make use
//! of: structure, links, pictures and emphasis. It reads the page and never clones it, as cloned
//! custom elements would run scripts.

use js::context::JSContext;
use layout_api::QueryMsg;
use script_bindings::codegen::GenericBindings::SelectionBinding::SelectionMethods;
use script_bindings::inheritance::Castable;
use servo_base::text::{RangeAny, Utf16CodeUnits};
use style::values::computed::UserSelect;

use crate::dom::bindings::codegen::Bindings::NodeBinding::NodeMethods;
use crate::dom::bindings::codegen::Bindings::RangeBinding::RangeMethods;
use crate::dom::characterdata::CharacterData;
use crate::dom::element::Element;
use crate::dom::range::Range;
use crate::dom::text::Text;
use crate::dom::{Document, Node};

/// More than this only makes the other program slow.
const LONGEST: usize = 4 << 20;

const INLINE: &[&str] = &[
    "a", "abbr", "b", "code", "del", "em", "i", "ins", "kbd", "mark", "q", "s", "small", "strong",
    "sub", "sup", "u", "var",
];
const BLOCK: &[&str] = &[
    "blockquote", "caption", "dd", "div", "dl", "dt", "figcaption", "figure", "h1", "h2", "h3",
    "h4", "h5", "h6", "li", "ol", "p", "pre", "table", "tbody", "td", "tfoot", "th", "thead", "tr",
    "ul",
];
const SECTION: &[&str] = &["address", "article", "aside", "footer", "header", "main", "nav", "section"];
const SKIPPED: &[&str] = &[
    "audio", "button", "canvas", "embed", "head", "iframe", "input", "noscript", "object",
    "script", "select", "style", "svg", "template", "textarea", "video",
];

impl Document {
    pub(crate) fn copied_html(&self, cx: &mut JSContext) -> Option<String> {
        let selection = self.selection()?;
        self.window().layout_reflow(cx, QueryMsg::StyleQuery);
        let range = selection.GetRangeAt(cx, 0).ok()?;
        if range.collapsed() {
            return None;
        }
        let top = range.CommonAncestorContainer();
        let mut html = String::new();
        self.write_html(cx, &top, &range, &mut html);
        // A part of a link or of a bold text stays one.
        let mut outer = top.GetParentNode();
        while let Some(node) = outer {
            if let Some(element) = node.downcast::<Element>() &&
                let Some(name) = tag(element).filter(|name| INLINE.contains(name))
            {
                html = format!("<{name}{}>{html}</{name}>", self.kept_attributes(element, name));
            }
            outer = node.GetParentNode();
        }
        (!html.is_empty() && html.len() <= LONGEST).then_some(html)
    }

    fn write_html(&self, cx: &mut JSContext, node: &Node, range: &Range, html: &mut String) {
        if html.len() > LONGEST || !range.IntersectsNode(cx.no_gc(), node) {
            return;
        }
        if let Some(text) = node.downcast::<Text>() {
            let data = text.upcast::<CharacterData>();
            let content = data.data();
            let at = |offset| Utf16CodeUnits(offset).to_utf32_code_units_in(&content);
            let part = RangeAny::new(
                (*range.start_container() == *node).then(|| at(range.start_offset())),
                (*range.end_container() == *node).then(|| at(range.end_offset())),
            );
            if let Some(text) = data.rendered_text(part) {
                escape(&text, html);
            }
            return;
        }
        let mut close = None;
        if let Some(element) = node.downcast::<Element>() {
            let name = element.local_name().to_string();
            if SKIPPED.contains(&&*name) ||
                element
                    .style_without_reflow()
                    .is_some_and(|style| style.get_box().display.is_none()) ||
                element.computed_user_select() == Some(UserSelect::None)
            {
                return;
            }
            match &*name {
                "br" | "hr" => {
                    html.push_str(&format!("<{name}>"));
                    return;
                },
                "img" => {
                    html.push_str(&format!("<img{}>", self.kept_attributes(element, "img")));
                    return;
                },
                _ => {},
            }
            if let Some(name) = tag(element) {
                html.push_str(&format!("<{name}{}>", self.kept_attributes(element, name)));
                close = Some(name);
            }
        }
        for child in node.children() {
            self.write_html(cx, &child, range, html);
        }
        if let Some(name) = close {
            html.push_str(&format!("</{name}>"));
        }
    }

    fn kept_attributes(&self, element: &Element, name: &str) -> String {
        let (addresses, others): (&[&str], &[&str]) = match name {
            "a" => (&["href"], &[]),
            "img" => (&["src"], &["alt", "width", "height"]),
            "td" | "th" => (&[], &["colspan", "rowspan"]),
            "ol" => (&[], &["start", "type"]),
            _ => return String::new(),
        };
        let mut text = String::new();
        for wanted in addresses.iter().chain(others) {
            let Some(mut value) =
                element.with_attribute_by_name(&(*wanted).into(), |attr| attr.value().to_string())
            else {
                continue;
            };
            if addresses.contains(wanted) {
                let Ok(url) = self.base_url().join(&value) else {
                    continue;
                };
                if !matches!(url.scheme(), "http" | "https" | "mailto" | "data") {
                    continue;
                }
                value = url.to_string();
            }
            text.push_str(&format!(" {wanted}=\""));
            escape(&value, &mut text);
            text.push('"');
        }
        text
    }
}

fn tag(element: &Element) -> Option<&'static str> {
    let name: &str = element.local_name();
    if SECTION.contains(&name) {
        return Some("div");
    }
    let mut kept = INLINE.iter().chain(BLOCK).copied();
    kept.find(|other| *other == name)
}

fn escape(text: &str, html: &mut String) {
    for c in text.chars() {
        match c {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '"' => html.push_str("&quot;"),
            '\u{a0}' => html.push_str("&nbsp;"),
            _ => html.push(c),
        }
    }
}
