/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! What the user does in an editing host (`contenteditable`). The commands of
//! `execCommand` change the document. This adds what they do not know about: the events
//! with their data and ranges, the caret, input methods and the clipboard.

use std::cell::RefCell;
use std::rc::Rc;

use app_units::Au;
use embedder_traits::{
    EditingAction, EditingDirection, EditingMotion, EmbedderControlRequest, InputMethodRequest,
    InputMethodType, ModifySelection,
};
use euclid::default::{Point2D, Rect};
use js::context::JSContext;
use script_bindings::codegen::GenericBindings::DocumentBinding::DocumentMethods;
use script_bindings::codegen::GenericBindings::SelectionBinding::SelectionMethods;
use script_bindings::codegen::GenericBindings::WindowBinding::WindowMethods;
use script_bindings::inheritance::Castable;
use servo_base::text::Utf16CodeUnits;
use servo_base::{Rope, RopeMovement};
use style::Atom;
use style::computed_values::white_space_collapse::T as WhiteSpaceCollapse;

use crate::dom::bindings::codegen::Bindings::CharacterDataBinding::CharacterDataMethods;
use crate::dom::bindings::codegen::Bindings::ElementBinding::ScrollLogicalPosition;
use crate::dom::bindings::codegen::Bindings::HTMLElementBinding::HTMLElementMethods;
use crate::dom::bindings::codegen::Bindings::NodeBinding::NodeMethods;
use crate::dom::bindings::codegen::Bindings::WindowBinding::ScrollBehavior;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::DOMString;
use crate::dom::characterdata::CharacterData;
use crate::dom::comment::Comment;
use crate::dom::datatransfer::DataTransfer;
use crate::dom::document::Document;
use crate::dom::document::document_embedder_controls::ControlElement;
use crate::dom::document::focus::FocusableArea;
use crate::dom::element::Element;
use crate::dom::event::Event;
use crate::dom::event::compositionevent::CompositionEvent;
use crate::dom::event::inputevent::{InputEvent, InputEventFlags};
use crate::dom::execcommand::basecommand::CommandName;
use crate::dom::execcommand::execcommands::bump_selection_out_of_invalid_node;
use crate::dom::html::htmlelement::HTMLElement;
use crate::dom::iterators::ShadowIncluding;
use crate::dom::node::{Node, NodeTraits};
use crate::dom::processinginstruction::ProcessingInstruction;
use crate::dom::selection::Selection;
use crate::dom::staticrange::StaticRange;
use crate::dom::text::Text;
use crate::dom::types::HTMLBRElement;
use crate::dom::window::scrolling_box::{ScrollAxisState, ScrollRequirement};
use crate::layout_dom::WANTED_CHARACTERS;
use crate::drag::drag_data_store::{DragDataStore, Kind, Mode};

type Position = (DomRoot<Node>, u32);

thread_local! {
    /// What was last copied from a page, and the same with one line for each paragraph.
    static COPIED: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
}

/// One change that the user makes.
struct Change<'a> {
    command: CommandName,
    kind: &'a str,
    /// The text for the command.
    value: &'a str,
    /// The text for the events, if they carry one.
    data: Option<&'a str>,
    /// What is replaced, if that is not the selection.
    range: Option<(Position, Position)>,
    pasted: bool,
}

/// A place that ends a walk between two positions.
struct Leaf {
    node: DomRoot<Node>,
    /// The way to it has left or entered a block, so it is on another line.
    other_block: bool,
}

/// A piece of a line on the screen, with the text node or line break that made it.
struct Piece {
    node: DomRoot<Node>,
    rect: Rect<Au>,
}

fn move_in_text(node: &Node, offset: u32, by: RopeMovement, amount: isize) -> Option<u32> {
    let text = node.downcast::<Text>()?.data().to_owned();
    let rope = Rope::new(text);
    let at = rope.utf8_offset_to_rope_index(
        rope.utf16_offset_to_utf8_offset(Utf16CodeUnits(offset)),
    );
    let there = rope.index_to_utf16_offset(rope.move_by(at, by, amount)).0;
    (there != offset).then_some(there)
}

/// Nothing inside of it can be edited, so the caret goes around it.
fn is_atom(node: &Node) -> bool {
    node.is::<HTMLBRElement>() ||
        node.downcast::<Element>().is_some_and(Element::is_void) ||
        node.downcast::<HTMLElement>()
            .is_some_and(|element| element.ContentEditable().str() == "false")
}

fn place_of(node: &Node, after: bool) -> Option<Position> {
    Some((node.GetParentNode()?, node.index() + u32::from(after)))
}

/// The next leaf in this direction. Text that is not shown is passed over.
fn next_leaf(cx: &mut JSContext, host: &Node, from: &Position, forward: bool) -> Option<Leaf> {
    let (mut node, mut offset) = from.clone();
    let mut other_block = false;
    loop {
        let index = if forward {
            Some(offset)
        } else {
            offset.checked_sub(1)
        };
        let child = index
            .filter(|_| !node.is::<CharacterData>())
            .and_then(|index| node.children().nth(index as usize));
        let Some(child) = child else {
            if &*node == host {
                return None;
            }
            other_block |= node.is_block_node(cx);
            (node, offset) = place_of(&node, forward)?;
            continue;
        };
        let hidden = child.is::<Comment>() ||
            child.is::<ProcessingInstruction>() ||
            child
                .downcast::<Text>()
                .is_some_and(|text| text.is_collapsed_whitespace_node(cx)) ||
            child
                .downcast::<Element>()
                .is_some_and(|element| !element.has_css_layout_box() && !is_atom(&child));
        if hidden {
            (node, offset) = place_of(&child, forward)?;
            continue;
        }
        if child.is::<Text>() || is_atom(&child) {
            return Some(Leaf {
                node: child,
                other_block,
            });
        }
        other_block |= child.is_block_node(cx);
        offset = if forward { 0 } else { child.len() };
        node = child;
    }
}

/// Before a line break: at the end of its text, or on an empty line.
fn before_break(cx: &mut JSContext, host: &Node, line_break: &Node) -> Option<Position> {
    let place = place_of(line_break, false)?;
    match next_leaf(cx, host, &place, false) {
        Some(leaf) if !leaf.other_block && leaf.node.is::<Text>() => {
            let end = leaf.node.len();
            Some((leaf.node, end))
        },
        _ => Some(place),
    }
}

/// Where the caret gets with one press of a key.
fn step(cx: &mut JSContext, host: &Node, from: &Position, forward: bool) -> Option<Position> {
    let amount = if forward { 1 } else { -1 };
    if let Some(offset) = move_in_text(&from.0, from.1, RopeMovement::Grapheme, amount) {
        return Some((from.0.clone(), offset));
    }
    let mut at = from.clone();
    let mut other_block = false;
    loop {
        let leaf = next_leaf(cx, host, &at, forward)?;
        other_block |= leaf.other_block;
        let node = leaf.node;
        if node.is::<Text>() {
            let edge = if forward { 0 } else { node.len() };
            let offset = if other_block {
                edge
            } else {
                move_in_text(&node, edge, RopeMovement::Grapheme, amount).unwrap_or(edge)
            };
            return Some((node, offset));
        }
        if !node.is::<HTMLBRElement>() {
            return place_of(&node, forward != other_block);
        }
        if !forward {
            return before_break(cx, host, &node);
        }
        let after = place_of(&node, true)?;
        if other_block {
            return place_of(&node, false);
        }
        if !node.is_collapsed_line_break(cx) {
            return match next_leaf(cx, host, &after, true) {
                Some(leaf) if !leaf.other_block && leaf.node.is::<Text>() => Some((leaf.node, 0)),
                _ => Some(after),
            };
        }
        // The break at the end of a block takes no room of its own.
        at = after;
    }
}

fn step_word(cx: &mut JSContext, host: &Node, from: &Position, forward: bool) -> Option<Position> {
    let amount = if forward { 1 } else { -1 };
    if let Some(offset) = move_in_text(&from.0, from.1, RopeMovement::Word, amount) {
        return Some((from.0.clone(), offset));
    }
    let next = step(cx, host, from, forward)?;
    if next.0.is::<Text>() &&
        !next_leaf(cx, host, from, forward).is_some_and(|leaf| leaf.other_block)
    {
        let offset = move_in_text(&next.0, next.1, RopeMovement::Word, amount);
        return Some((next.0, offset.unwrap_or(next.1)));
    }
    Some(next)
}

/// The boxes of these characters of a text node.
pub(crate) fn text_rects(cx: &mut JSContext, text: &Node, start: u32, end: u32) -> Vec<Rect<Au>> {
    let Some(data) = text.downcast::<CharacterData>().map(|text| text.data().to_string()) else {
        return vec![];
    };
    let characters =
        |offset: u32| Utf16CodeUnits(offset).to_utf32_code_units_in(data.as_str());
    WANTED_CHARACTERS.set(Some((characters(start), characters(end))));
    let boxes = text.border_boxes(cx);
    WANTED_CHARACTERS.set(None);
    // Layout has a piece for each word.
    let mut out: Vec<Rect<Au>> = vec![];
    for rect in boxes.iter().map(|rect| rect.to_untyped()) {
        match out.last_mut() {
            Some(last)
                if last.min_y() == rect.min_y() &&
                    last.max_y() == rect.max_y() &&
                    (last.max_x() - rect.min_x()).abs() < Au(4) =>
            {
                last.size.width = rect.max_x() - last.min_x();
            },
            _ => out.push(rect),
        }
    }
    out
}

/// Every piece of the lines below this node.
fn pieces(cx: &mut JSContext, root: &Node) -> Vec<Piece> {
    let nodes: Vec<_> = root
        .traverse_preorder(ShadowIncluding::No)
        .filter(|node| node.is::<Text>() || node.is::<HTMLBRElement>())
        .collect();
    let mut out = vec![];
    for node in nodes {
        let mut rects: Vec<Rect<Au>> = vec![];
        if node.is::<Text>() {
            let boxes = node.border_boxes(cx);
            rects.extend(boxes.iter().map(|rect| rect.to_untyped()));
        } else if let Some(at) = place_of(&node, false) &&
            next_leaf(cx, root, &at, false).is_none_or(|leaf| {
                leaf.other_block || leaf.node.is::<HTMLBRElement>()
            })
        {
            rects.extend(empty_line(cx, &node));
        }
        out.extend(rects.into_iter().map(|rect| Piece {
            node: node.clone(),
            rect,
        }));
    }
    out
}

/// The room of a line that has nothing but this break.
fn empty_line(cx: &mut JSContext, line_break: &Node) -> Option<Rect<Au>> {
    let own = line_break.border_box(cx).map(|rect| rect.to_untyped());
    if let Some(own) = own.filter(|rect| rect.size.height > Au(0)) {
        return Some(own);
    }
    let block = line_break.block_node_of(cx)?;
    let mut rect = block.border_box(cx)?.to_untyped();
    rect.size.width = Au(0);
    Some(rect)
}

fn middle(rect: &Rect<Au>) -> Au {
    rect.origin.y + rect.size.height / 2
}
fn same_line(a: &Rect<Au>, b: &Rect<Au>) -> bool {
    let inside = |a: &Rect<Au>, b: &Rect<Au>| (a.min_y()..a.max_y()).contains(&middle(b));
    inside(a, b) && inside(b, a)
}

impl Document {
    /// The editing host that receives what the user types.
    fn edited_host(&self, cx: &mut JSContext) -> Option<(DomRoot<Selection>, DomRoot<Node>)> {
        let selection = self.GetSelection(cx)?;
        let range = selection.active_range(cx)?;
        let host = range.start_container().editing_host_of()?;
        if range.end_container().editing_host_of().as_ref() != Some(&host) {
            return None;
        }
        // The selection stays where it was while a button has the focus.
        let focus = match &*self.focus_handler().focused_area() {
            FocusableArea::Node { node, .. } => Some(DomRoot::from_ref(&**node)),
            FocusableArea::IFrameViewport { .. } => return None,
            FocusableArea::Viewport => None,
        };
        let has_focus = focus.is_none_or(|node| {
            node == host || node.editing_host_of().as_ref() == Some(&host)
        });
        has_focus.then_some((selection, host))
    }

    fn send_input_event(
        &self,
        cx: &mut JSContext,
        host: &Node,
        name: Atom,
        change: &Change,
        flags: InputEventFlags,
    ) -> bool {
        let window = self.window();
        let transfer = change.pasted.then(|| {
            let mut store = DragDataStore::new();
            store.set_mode(Mode::ReadWrite);
            let _ = store.add(Kind::Text {
                data: change.value.into(),
                type_: DOMString::from_static("text/plain"),
            });
            store.set_mode(Mode::ReadOnly);
            DataTransfer::new(cx, window, Rc::new(RefCell::new(Some(store))))
        });
        let mut ranges = vec![];
        if name == atom!("beforeinput") {
            let selected = || {
                let range = self.selection()?.active_range(cx)?;
                Some((
                    (range.start_container(), range.start_offset()),
                    (range.end_container(), range.end_offset()),
                ))
            };
            if let Some((start, end)) = change.range.clone().or_else(selected) {
                let range = StaticRange::new(cx, self, &start.0, start.1, &end.0, end.1);
                ranges.push(Dom::from_ref(&*range));
            }
        }
        let event = InputEvent::new(
            cx,
            window,
            None,
            name,
            flags | InputEventFlags::BUBBLES,
            Some(window),
            0,
            change.data.map(DOMString::from),
            change.kind.into(),
        );
        event.set_change(transfer.as_deref(), ranges);
        let event = event.upcast::<Event>();
        event.set_trusted(true);
        event.set_composed(true);
        event.fire(cx, host.upcast())
    }

    /// Ask the page, change the document and tell the page. Returns false if this is not
    /// in an editing host. A page that does the change itself has handled the key too.
    fn change(&self, cx: &mut JSContext, change: Change) -> bool {
        let Some((_, host)) = self.edited_host(cx) else {
            return false;
        };
        let cancelable = InputEventFlags::CANCELABLE;
        if !self.send_input_event(cx, &host, atom!("beforeinput"), &change, cancelable) {
            return true;
        }
        // The page may have changed everything in the meantime.
        let Some((selection, host)) = self.edited_host(cx) else {
            return true;
        };
        if let Some((start, end)) = &change.range &&
            host.is_inclusive_ancestor_of(cx.no_gc(), &start.0) &&
            host.is_inclusive_ancestor_of(cx.no_gc(), &end.0)
        {
            let _ = selection.SetBaseAndExtent(cx, &start.0, start.1, &end.0, end.1);
        }
        let Some(selection) = self.selection_if_command_is_enabled(cx, change.command) else {
            return true;
        };
        if bump_selection_out_of_invalid_node(cx, &selection).is_err() {
            return true;
        }
        let done = if change.pasted {
            self.insert_lines(cx, &selection, change.value);
            true
        } else {
            change
                .command
                .execute(cx, self, &selection, change.value.into())
        };
        if done {
            let none = InputEventFlags::empty();
            self.send_input_event(cx, &host, atom!("input"), &change, none);
            self.show_caret(cx);
        }
        true
    }

    /// A long text arrives at once, not one character after the other.
    fn insert_lines(&self, cx: &mut JSContext, selection: &Selection, text: &str) {
        for (i, line) in text.split('\n').enumerate() {
            let line = line.trim_end_matches('\r');
            if i > 0 {
                CommandName::InsertParagraph.execute(cx, self, selection, DOMString::new());
            }
            self.insert_line(cx, selection, line);
        }
    }

    fn insert_line(&self, cx: &mut JSContext, selection: &Selection, line: &str) {
        let Some(first) = line.chars().next() else {
            // This still removes what was selected.
            CommandName::InsertText.execute(cx, self, selection, DOMString::new());
            return;
        };
        // The command finds or makes the text node. The rest only follows.
        let first = DOMString::from(first.to_string());
        CommandName::InsertText.execute(cx, self, selection, first);
        let rest = &line[line.chars().next().map_or(0, char::len_utf8)..];
        if rest.is_empty() {
            return;
        }
        let Some(range) = selection.active_range(cx) else {
            return;
        };
        let (node, offset) = (range.end_container(), range.end_offset());
        let Some(data) = node.downcast::<CharacterData>() else {
            CommandName::InsertText.execute(cx, self, selection, rest.into());
            return;
        };
        let keeps_spaces = node
            .GetParentElement()
            .and_then(|parent| parent.style(cx))
            .is_some_and(|style| {
                let collapse = style.get_inherited_text().white_space_collapse;
                collapse != WhiteSpaceCollapse::Collapse &&
                    collapse != WhiteSpaceCollapse::PreserveBreaks
            });
        // Spaces next to each other would be shown as one.
        let rest = if keeps_spaces {
            rest.to_owned()
        } else {
            rest.replace('\t', "    ").replace("  ", " \u{a0}")
        };
        let length = rest.encode_utf16().count() as u32;
        if data.InsertData(cx, offset, rest.into()).is_ok() {
            let _ = selection.Collapse(cx, Some(&node), offset + length);
        }
    }

    pub(crate) fn perform_editing_action(
        &self,
        cx: &mut JSContext,
        editing_action: &EditingAction,
    ) -> bool {
        if !servo_config::pref!(dom_exec_command_enabled) {
            return false;
        }
        let plain = |command, kind| Change {
            command,
            kind,
            value: "",
            data: None,
            range: None,
            pasted: false,
        };
        let change = match editing_action {
            EditingAction::MoveCursor(direction, motion, select) => {
                return self.move_caret(cx, *direction, *motion, *select);
            },
            EditingAction::StartComposition => return self.start_composition(cx),
            EditingAction::InsertCompositionText(text) => return self.compose(cx, text),
            EditingAction::EndComposition => return self.end_composition(cx),
            EditingAction::SetCompositionCursor(..) |
            EditingAction::DeleteSurroundingBefore(..) |
            EditingAction::DeleteSurroundingAfter(..) => return false,
            EditingAction::SelectAll | EditingAction::Clipboard(_) => {
                unreachable!("Should have been handled before this point.")
            },
            EditingAction::InsertNewline => plain(CommandName::InsertLineBreak, "insertLineBreak"),
            EditingAction::InsertParagraph => {
                plain(CommandName::InsertParagraph, "insertParagraph")
            },
            EditingAction::Backspace(motion) => {
                let kind = match motion {
                    EditingMotion::Word => "deleteWordBackward",
                    EditingMotion::Line => "deleteSoftLineBackward",
                    _ => "deleteContentBackward",
                };
                self.deletion(cx, plain(CommandName::Delete, kind), *motion, false)
            },
            EditingAction::Delete => self.deletion(
                cx,
                plain(CommandName::ForwardDelete, "deleteContentForward"),
                EditingMotion::Grapheme,
                true,
            ),
            EditingAction::InsertText(text) => Change {
                value: text,
                data: Some(text),
                ..plain(CommandName::InsertText, "insertText")
            },
        };
        self.change(cx, change)
    }

    /// Name what is deleted when nothing is selected.
    fn deletion<'a>(
        &self,
        cx: &mut JSContext,
        change: Change<'a>,
        motion: EditingMotion,
        forward: bool,
    ) -> Change<'a> {
        let range = (|| {
            let (selection, host) = self.edited_host(cx)?;
            let range = selection.active_range(cx)?;
            if !selection.collapsed() {
                return None;
            }
            let from = (range.start_container(), range.start_offset());
            let to = match motion {
                EditingMotion::Word => step_word(cx, &host, &from, forward)?,
                _ => step(cx, &host, &from, forward)?,
            };
            // The commands know best how blocks and line breaks are joined.
            let in_text = from.0.is::<Text>() && from.0 == to.0;
            in_text.then_some(if forward { (from, to) } else { (to, from) })
        })();
        Change { range, ..change }
    }

    /// The selected text for the clipboard.
    pub(crate) fn copied_text(&self, cx: &mut JSContext) -> Option<String> {
        let selection = self.selection()?;
        let text = selection.text(cx, true).to_string();
        let lines = text
            .contains("\n\n")
            .then(|| selection.text(cx, false).to_string());
        COPIED.replace(lines.map(|lines| (text.clone(), lines)));
        Some(text).filter(|text| !text.is_empty())
    }

    pub(crate) fn paste_into_host(&self, cx: &mut JSContext, text: &str) {
        // The blank lines between paragraphs are not empty paragraphs.
        let copied = COPIED.with_borrow(|copied| {
            let (whole, lines) = copied.as_ref()?;
            (text.replace("\r\n", "\n") == *whole).then(|| lines.clone())
        });
        let text = copied.as_deref().unwrap_or(text);
        self.change(
            cx,
            Change {
                command: CommandName::InsertText,
                kind: "insertFromPaste",
                value: text,
                data: None,
                range: None,
                pasted: true,
            },
        );
    }

    pub(crate) fn cut_from_host(&self, cx: &mut JSContext) {
        self.change(
            cx,
            Change {
                command: CommandName::Delete,
                kind: "deleteByCut",
                value: "",
                data: None,
                range: None,
                pasted: false,
            },
        );
    }

    pub(crate) fn selection_is_editable(&self) -> bool {
        servo_config::pref!(dom_exec_command_enabled) &&
            self.selection()
                .and_then(|selection| selection.composed_anchor_position())
                .is_some_and(|anchor| anchor.container.editing_host_of().is_some())
    }

    /// Everything in the editing host, but not the rest of the page.
    pub(crate) fn select_all_in_host(&self, cx: &mut JSContext) -> bool {
        if !servo_config::pref!(dom_exec_command_enabled) {
            return false;
        }
        let Some((selection, host)) = self.edited_host(cx) else {
            return false;
        };
        let start = next_leaf(cx, &host, &(host.clone(), 0), true).map(|leaf| leaf.node);
        let end = next_leaf(cx, &host, &(host.clone(), host.len()), false).map(|leaf| leaf.node);
        match (start, end) {
            (Some(start), Some(end)) if start.is::<Text>() && end.is::<Text>() => {
                let _ = selection.SetBaseAndExtent(cx, &start, 0, &end, end.len());
            },
            _ => {
                let _ = selection.SelectAllChildren(cx, &host);
            },
        }
        true
    }

    // Input methods. What is being composed is always the text before the caret, so it is
    // found again after a page has built its nodes anew.

    fn send_composition_event(&self, cx: &mut JSContext, host: &Node, name: Atom, data: &str) {
        let window = self.window();
        let event =
            CompositionEvent::new(cx, window, name, true, false, Some(window), 0, data.into());
        let event = event.upcast::<Event>();
        event.set_trusted(true);
        event.set_composed(true);
        event.fire(cx, host.upcast());
    }

    fn start_composition(&self, cx: &mut JSContext) -> bool {
        let Some((selection, host)) = self.edited_host(cx) else {
            return false;
        };
        // The list of candidates belongs next to the caret.
        if let Some(rect) = self.caret_rect(cx, &host) {
            self.offer_input_method(cx, &host, Some(rect));
        }
        let selected = String::from(selection.Stringifier(cx));
        self.send_composition_event(cx, &host, atom!("compositionstart"), &selected);
        selection.set_composition(Some(String::new()));
        true
    }

    fn compose(&self, cx: &mut JSContext, text: &str) -> bool {
        let Some((selection, host)) = self.edited_host(cx) else {
            return false;
        };
        let Some(old) = selection.composition() else {
            return false;
        };
        if old.is_empty() && text.is_empty() {
            return true;
        }
        let change = Change {
            command: CommandName::InsertText,
            kind: "insertCompositionText",
            value: text,
            data: Some(text),
            range: self.composed_range(cx, &selection, &old),
            pasted: false,
        };
        let composing = InputEventFlags::COMPOSING;
        self.send_input_event(cx, &host, atom!("beforeinput"), &change, composing);
        self.send_composition_event(cx, &host, atom!("compositionupdate"), text);
        let Some((selection, host)) = self.edited_host(cx) else {
            return true;
        };
        match self.composed_range(cx, &selection, &old) {
            Some(((node, start), (_, end))) if !text.is_empty() => {
                let data = node.downcast::<CharacterData>().expect("It is a text");
                if data.ReplaceData(cx, start, end - start, text.into()).is_ok() {
                    let length = text.encode_utf16().count() as u32;
                    let _ = selection.Collapse(cx, Some(&node), start + length);
                }
            },
            Some((start, end)) => {
                let _ = selection.SetBaseAndExtent(cx, &start.0, start.1, &end.0, end.1);
                CommandName::Delete.execute(cx, self, &selection, DOMString::new());
            },
            None => self.insert_line(cx, &selection, text),
        }
        selection.set_composition(Some(text.to_owned()));
        self.send_input_event(cx, &host, atom!("input"), &change, composing);
        self.show_caret(cx);
        true
    }

    fn composed_range(
        &self,
        cx: &mut JSContext,
        selection: &Selection,
        text: &str,
    ) -> Option<(Position, Position)> {
        let range = selection.active_range(cx)?;
        let (node, end) = (range.end_container(), range.end_offset());
        let start = end.checked_sub(text.encode_utf16().count() as u32)?;
        if text.is_empty() || !selection.collapsed() {
            return None;
        }
        let same = {
            let data = node.downcast::<Text>()?.data();
            let units = data.encode_utf16().skip(start as usize);
            units.take((end - start) as usize).eq(text.encode_utf16())
        };
        same.then(|| ((node.clone(), start), (node, end)))
    }

    pub(crate) fn end_composition(&self, cx: &mut JSContext) -> bool {
        let Some(text) = self.selection().and_then(|selection| {
            let text = selection.composition();
            selection.set_composition(None);
            text
        }) else {
            return false;
        };
        let host = self.edited_host(cx).map(|(_, host)| host);
        if let Some(host) = host {
            self.send_composition_event(cx, &host, atom!("compositionend"), &text);
        }
        true
    }

    /// Let the user type with an input method. This is asked for with the focus.
    pub(crate) fn offer_input_method(
        &self,
        cx: &mut JSContext,
        host: &Node,
        near: Option<Rect<Au>>,
    ) {
        if !servo_config::pref!(dom_exec_command_enabled) {
            return;
        }
        let Some(element) = host.downcast::<HTMLElement>() else {
            return;
        };
        self.embedder_controls().show_embedder_control(
            cx,
            ControlElement::Ime(Dom::from_ref(element)),
            EmbedderControlRequest::InputMethod(InputMethodRequest {
                input_method_type: InputMethodType::Text,
                text: String::new(),
                insertion_point: None,
                multiline: true,
                allow_virtual_keyboard: self.window().has_sticky_activation(),
            }),
            near.map(|rect| euclid::Point2D::from_untyped(Point2D::new(rect.min_x(), rect.max_y()))),
        );
    }

    // The caret.

    /// Where a click beside the text of an editing host puts the caret.
    pub(crate) fn position_for_click(
        &self,
        cx: &mut JSContext,
        node: &Node,
        point: Point2D<Au>,
    ) -> Option<Position> {
        if !servo_config::pref!(dom_exec_command_enabled) {
            return None;
        }
        let host = node.editing_host_of()?;
        let lines = pieces(cx, &host);
        let nearest = (0..lines.len()).min_by_key(|at| {
            let rect = &lines[*at].rect;
            let below = (rect.min_y() - point.y).max(point.y - rect.max_y());
            let beside = (rect.min_x() - point.x).max(point.x - rect.max_x());
            (below.max(Au(0)), beside.max(Au(0)))
        })?;
        self.position_in(cx, &lines, nearest, point.x)
    }

    /// The position nearest to this place on the line of a piece.
    fn position_in(
        &self,
        cx: &mut JSContext,
        lines: &[Piece],
        at: usize,
        x: Au,
    ) -> Option<Position> {
        let piece = &lines[at];
        if !piece.node.is::<Text>() {
            return place_of(&piece.node, false);
        }
        // The very edge of a piece may belong to the next one.
        let edge = Au::from_f32_px(0.25);
        let x = x.min(piece.rect.max_x() - edge).max(piece.rect.min_x() + edge);
        let point = euclid::Point2D::from_untyped(Point2D::new(x, middle(&piece.rect)));
        let window = self.window();
        let (node, offset) = window.text_index_query_on_node_for_event(cx, &piece.node, point)?;
        let offset = servo_base::text::Utf32CodeUnitsOrNodeOffset(offset.0);
        let offset = node.to_sibling_or_utf16_offset(offset);
        // A space where the line breaks is not shown. What is typed at the end of the line
        // belongs before it.
        let places = text_rects(cx, &node, offset, offset);
        if let [here, .., next] = &places[..] &&
            !same_line(here, next) &&
            same_line(here, &piece.rect) &&
            node.downcast::<CharacterData>().is_some_and(|text| {
                let text = text.data().to_string();
                text.encode_utf16().nth(offset as usize - 1) == Some(u16::from(b' '))
            })
        {
            return Some((node, offset - 1));
        }
        Some((node, offset))
    }

    /// The piece where the caret is shown, and its place there.
    fn piece_of_caret(
        &self,
        cx: &mut JSContext,
        lines: &[Piece],
        caret: &Position,
    ) -> Option<(usize, Au)> {
        let mut caret = caret.clone();
        if !caret.0.is::<Text>() {
            let line_break = lines.iter().position(|piece| {
                !piece.node.is::<Text>() && place_of(&piece.node, false).as_ref() == Some(&caret)
            });
            if let Some(at) = line_break {
                return Some((at, lines[at].rect.min_x()));
            }
            // Next to a text is the same as at its edge.
            let host = self.caret_root(&caret.0)?;
            let mut text = |forward| {
                next_leaf(cx, &host, &caret, forward)
                    .filter(|leaf| !leaf.other_block && leaf.node.is::<Text>())
            };
            caret = if let Some(after) = text(true) {
                (after.node, 0)
            } else {
                let before = text(false)?.node;
                let end = before.len();
                (before, end)
            };
        }
        // Where a line breaks inside of a text, its end is also the start of the next line.
        let places = text_rects(cx, &caret.0, caret.1, caret.1);
        let at_line_end = self.selection()?.caret_at_line_end();
        let there = *if at_line_end { places.first() } else { places.last() }?;
        let at = lines.iter().position(|piece| {
            piece.node == caret.0 &&
                same_line(&piece.rect, &there) &&
                piece.rect.min_x() <= there.min_x() &&
                there.min_x() <= piece.rect.max_x()
        })?;
        Some((at, there.min_x()))
    }

    /// The caret has come to a place at this height. If its position is on two lines, show it
    /// on the one that is there.
    pub(crate) fn show_caret_at(&self, cx: &mut JSContext, y: Au) {
        let Some((selection, (node, offset))) = self.selection().zip(self.caret(cx)) else {
            return;
        };
        if !node.is::<Text>() || node.editing_host_of().is_none() {
            return;
        }
        let places = text_rects(cx, &node, offset, offset);
        let has = |rect: Option<&Rect<Au>>| {
            rect.is_some_and(|rect| rect.min_y() <= y && y < rect.max_y())
        };
        selection.set_caret_at_line_end(has(places.first()) && !has(places.last()));
    }

    fn caret(&self, cx: &mut JSContext) -> Option<Position> {
        let selection = self.selection()?;
        let node = selection.GetFocusNode(cx)?;
        Some((node, selection.FocusOffset(cx)))
    }

    fn caret_rect(&self, cx: &mut JSContext, host: &Node) -> Option<Rect<Au>> {
        let caret = self.caret(cx)?;
        let root = if caret.0.is::<Text>() {
            caret.0.clone()
        } else {
            DomRoot::from_ref(host)
        };
        let lines = pieces(cx, &root);
        let Some((i, x)) = self.piece_of_caret(cx, &lines, &caret) else {
            let mut rect = caret.0.border_box(cx)?.to_untyped();
            rect.size.width = Au(0);
            return Some(rect);
        };
        let mut rect = lines[i].rect;
        rect.origin.x = x;
        rect.size.width = Au(0);
        Some(rect)
    }

    fn move_caret(
        &self,
        cx: &mut JSContext,
        direction: EditingDirection,
        motion: EditingMotion,
        select: ModifySelection,
    ) -> bool {
        let Some((selection, host)) = self.edited_host(cx) else {
            return false;
        };
        let forward = direction == EditingDirection::Forward;
        let extends = select == ModifySelection::Yes;
        self.move_caret_in(cx, &selection, &host, forward, motion, extends)
    }

    /// <https://w3c.github.io/selection-api/#dom-selection-modify>
    pub(crate) fn modify_selection(
        &self,
        cx: &mut JSContext,
        selection: &Selection,
        alter: &str,
        direction: &str,
        granularity: &str,
    ) {
        let extends = match alter {
            "extend" => true,
            "move" => false,
            _ => return,
        };
        let motion = match granularity {
            "character" => EditingMotion::Grapheme,
            "word" => EditingMotion::Word,
            "line" => EditingMotion::Line,
            "lineboundary" => EditingMotion::LineStartOrEnd,
            "documentboundary" => EditingMotion::DocumentStartOrEnd,
            _ => return,
        };
        let Some((focus, _)) = self.caret(cx) else {
            return;
        };
        let is_rtl = focus
            .inclusive_ancestors(ShadowIncluding::No)
            .find_map(DomRoot::downcast::<Element>)
            .and_then(|element| element.style(cx))
            .is_some_and(|style| !style.writing_mode.is_bidi_ltr());
        let forward = match direction {
            "forward" => true,
            "backward" => false,
            "right" => !is_rtl,
            "left" => is_rtl,
            _ => return,
        };
        let Some(root) = self.caret_root(&focus) else {
            return;
        };
        self.move_caret_in(cx, selection, &root, forward, motion, extends);
    }

    /// The part of the page in which the caret at this node can move.
    fn caret_root(&self, node: &Node) -> Option<DomRoot<Node>> {
        node.editing_host_of()
            .or_else(|| self.GetBody().map(DomRoot::upcast))
    }

    fn move_caret_in(
        &self,
        cx: &mut JSContext,
        selection: &Selection,
        host: &DomRoot<Node>,
        forward: bool,
        motion: EditingMotion,
        extends: bool,
    ) -> bool {
        let Some(from) = self.caret(cx) else {
            return false;
        };
        let mut line = None;
        let mut column = None;
        let there = match motion {
            // The caret goes to the edge of what was selected.
            EditingMotion::Character | EditingMotion::Grapheme
                if !extends && !selection.collapsed() =>
            {
                selection.active_range(cx).map(|range| {
                    if forward {
                        (range.end_container(), range.end_offset())
                    } else {
                        (range.start_container(), range.start_offset())
                    }
                })
            },
            EditingMotion::Character | EditingMotion::Grapheme => {
                step(cx, host, &from, forward)
            },
            EditingMotion::Word => step_word(cx, host, &from, forward),
            EditingMotion::DocumentStartOrEnd => self.edge(cx, host, forward),
            EditingMotion::LineStartOrEnd => {
                self.edge_of_line(cx, host, &from, forward, &mut line)
            },
            EditingMotion::Line => {
                column = selection.caret_column();
                self.other_line(cx, host, &from, forward, Au(0), &mut line, &mut column)
            },
            EditingMotion::Page => {
                let page = self.window().InnerHeight() * 4 / 5;
                let page = Au::from_px(page);
                column = selection.caret_column();
                self.other_line(cx, host, &from, forward, page, &mut line, &mut column)
            },
        };
        if let Some((node, offset)) = there {
            let _ = if extends {
                selection.Extend(cx, &node, offset)
            } else {
                selection.Collapse(cx, Some(&node), offset)
            };
            match line {
                Some(line) => self.show_caret_at(cx, line),
                None => selection.set_caret_at_line_end(false),
            }
            selection.set_caret_column(column);
            self.show_caret(cx);
        }
        true
    }

    fn edge(&self, cx: &mut JSContext, host: &DomRoot<Node>, forward: bool) -> Option<Position> {
        let from = (host.clone(), if forward { host.len() } else { 0 });
        let leaf = next_leaf(cx, host, &from, !forward)?.node;
        if !leaf.is::<Text>() {
            return place_of(&leaf, forward && !leaf.is::<HTMLBRElement>());
        }
        let offset = if forward { leaf.len() } else { 0 };
        Some((leaf, offset))
    }

    fn edge_of_line(
        &self,
        cx: &mut JSContext,
        host: &Node,
        from: &Position,
        forward: bool,
        line_height: &mut Option<Au>,
    ) -> Option<Position> {
        let lines = pieces(cx, host);
        let (at, _) = self.piece_of_caret(cx, &lines, from)?;
        let line = (0..lines.len()).filter(|i| same_line(&lines[*i].rect, &lines[at].rect));
        let (last, x) = if forward {
            let last = line.max_by_key(|i| lines[*i].rect.max_x())?;
            (last, lines[last].rect.max_x())
        } else {
            let last = line.min_by_key(|i| lines[*i].rect.min_x())?;
            (last, lines[last].rect.min_x())
        };
        *line_height = Some(middle(&lines[last].rect));
        self.position_in(cx, &lines, last, x)
    }

    #[expect(clippy::too_many_arguments)]
    fn other_line(
        &self,
        cx: &mut JSContext,
        host: &DomRoot<Node>,
        from: &Position,
        forward: bool,
        distance: Au,
        line: &mut Option<Au>,
        column: &mut Option<Au>,
    ) -> Option<Position> {
        let lines = pieces(cx, host);
        let (at, x) = self.piece_of_caret(cx, &lines, from)?;
        let x = *column.get_or_insert(x);
        let here = lines[at].rect;
        let away = |piece: &&Piece| {
            let gap = middle(&piece.rect) - middle(&here);
            if forward { gap } else { -gap }
        };
        let others = lines
            .iter()
            .filter(|piece| !same_line(&piece.rect, &here) && away(piece) > Au(0));
        let next = if distance > Au(0) {
            others
                .filter(|piece| away(piece) <= distance)
                .max_by_key(away)
        } else {
            others.min_by_key(away)
        };
        let Some(next) = next else {
            return self.edge(cx, host, forward);
        };
        let nearest = (0..lines.len())
            .filter(|i| same_line(&lines[*i].rect, &next.rect))
            .min_by_key(|i| {
                let rect = &lines[*i].rect;
                (rect.min_x() - x).max(x - rect.max_x()).max(Au(0))
            })?;
        *line = Some(middle(&lines[nearest].rect));
        self.position_in(cx, &lines, nearest, x)
    }

    /// Scroll if the caret has left the part that is shown.
    fn show_caret(&self, cx: &mut JSContext) {
        let Some((node, _)) = self.caret(cx) else {
            return;
        };
        let element = node
            .inclusive_ancestors(ShadowIncluding::No)
            .find_map(DomRoot::downcast::<Element>);
        let Some((element, host)) = element.zip(node.editing_host_of()) else {
            return;
        };
        let Some(caret) = self.caret_rect(cx, &host) else {
            return;
        };
        let Some(own) = element.upcast::<Node>().content_box(cx) else {
            return;
        };
        let inner = caret.translate(-own.to_untyped().origin.to_vector());
        let axis = ScrollAxisState {
            position: ScrollLogicalPosition::Nearest,
            requirement: ScrollRequirement::IfNotVisible,
        };
        element.scroll_into_view_with_options(
            cx,
            ScrollBehavior::Auto,
            axis,
            axis,
            None,
            Some(euclid::Rect::from_untyped(&inner)),
        );
    }
}
