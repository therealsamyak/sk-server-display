//! Single-line text input for the style picker.

use std::ops::Range;

use gpui::{
    Bounds, ClickEvent, ClipboardItem, Context, CursorStyle, ElementInputHandler,
    EntityInputHandler, FocusHandle, IntoElement, KeyDownEvent, Pixels, Point, Render, Role,
    ShapedLine, SharedString, TextAlign, TextRun, UTF16Selection, Window, canvas, div, fill, point,
    prelude::*, px, rgb, size,
};
use unicode_segmentation::UnicodeSegmentation as _;

use super::controls::{PICKER_BORDER, PICKER_FOCUS, PICKER_MUTED, PICKER_SURFACE, PICKER_TEXT};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InputKind {
    Text,
    Digits,
}

pub(super) struct PickerInput {
    focus: FocusHandle,
    label: &'static str,
    placeholder: &'static str,
    kind: InputKind,
    text: String,
    /// The selection goes from `anchor` to `cursor`, in bytes.
    cursor: usize,
    anchor: usize,
    /// Text that an input method still composes.
    marked: Option<Range<usize>>,
    layout: Option<(ShapedLine, Point<Pixels>)>,
}

impl PickerInput {
    pub(super) fn new(
        label: &'static str,
        placeholder: &'static str,
        kind: InputKind,
        text: String,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            label,
            placeholder,
            kind,
            cursor: text.len(),
            anchor: text.len(),
            text,
            marked: None,
            layout: None,
        }
    }

    pub(super) fn picker_input_text(&self) -> &str {
        &self.text
    }

    pub(super) fn set_picker_input(&mut self, text: String, cx: &mut Context<Self>) {
        self.text = text;
        self.marked = None;
        self.move_cursor(self.text.len(), false);
        cx.notify();
    }

    pub(super) fn focus_picker_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    fn move_cursor(&mut self, cursor: usize, extend_selection: bool) {
        self.cursor = cursor;
        if !extend_selection {
            self.anchor = cursor;
        }
    }

    fn index_at_point(&self, point: Point<Pixels>) -> Option<usize> {
        let (line, origin) = self.layout.as_ref()?;
        let index = line.closest_index_for_x(point.x - origin.x);
        // An empty field shows its placeholder, which can be longer than the text.
        Some(if index < self.text.len() {
            previous_grapheme_boundary(&self.text, index + 1)
        } else {
            self.text.len()
        })
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    fn byte_offset(&self, index: usize) -> usize {
        let mut units = 0;
        for (offset, character) in self.text.char_indices() {
            if units >= index {
                return offset;
            }
            units += character.len_utf16();
        }
        self.text.len()
    }

    fn utf16_offset(&self, index: usize) -> usize {
        self.text[..index].encode_utf16().count()
    }

    fn utf8_range(&self, range: Range<usize>) -> Range<usize> {
        self.byte_offset(range.start)..self.byte_offset(range.end.max(range.start))
    }

    fn utf16_range(&self, range: Range<usize>) -> Range<usize> {
        self.utf16_offset(range.start)..self.utf16_offset(range.end)
    }

    fn replace(&mut self, range: Option<Range<usize>>, text: &str) -> Range<usize> {
        let range = range
            .map(|range| self.utf8_range(range))
            .or(self.marked.take())
            .unwrap_or_else(|| self.selection());
        let insertion = text
            .chars()
            .filter(|character| match self.kind {
                InputKind::Digits => character.is_ascii_digit(),
                InputKind::Text => !character.is_control(),
            })
            .collect::<String>();
        let inserted = range.start..range.start + insertion.len();
        self.text.replace_range(range, &insertion);
        self.move_cursor(inserted.end, false);
        inserted
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let command = key.modifiers.control || key.modifiers.platform;
        let previous = previous_grapheme_boundary(&self.text, self.cursor);
        let next = next_grapheme_boundary(&self.text, self.cursor);
        let selection = self.selection();
        match (key.key.as_str(), command) {
            ("a", true) => {
                self.anchor = 0;
                self.cursor = self.text.len();
            }
            ("c" | "x", true) => {
                if !selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.text[selection].to_owned(),
                    ));
                    if key.key == "x" {
                        self.replace_text_in_range(None, "", window, cx);
                    }
                }
            }
            ("v", true) => {
                if let Some(item) = cx.read_from_clipboard() {
                    self.paste(item, window, cx);
                }
            }
            ("backspace" | "delete", false) => {
                if selection.is_empty() {
                    self.anchor = if key.key == "backspace" {
                        previous
                    } else {
                        next
                    };
                }
                self.replace_text_in_range(None, "", window, cx);
            }
            ("left" | "right" | "home" | "end", _) => {
                let collapse = !key.modifiers.shift && !selection.is_empty();
                let cursor = match key.key.as_str() {
                    "home" => 0,
                    "left" if command => 0,
                    "left" if collapse => selection.start,
                    "left" => previous,
                    "right" if !command && collapse => selection.end,
                    "right" if !command => next,
                    _ => self.text.len(),
                };
                self.move_cursor(cursor, key.modifiers.shift);
            }
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn click(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_picker_input(window, cx);
        if !matches!(event, ClickEvent::Keyboard(_))
            && let Some(index) = self.index_at_point(event.position())
        {
            self.move_cursor(index, event.modifiers().shift);
        }
        cx.notify();
    }
}

/// The text, or the placeholder of an `empty` field.
fn shape_input_text(text: SharedString, empty: bool, window: &Window) -> ShapedLine {
    let style = window.text_style();
    let run = TextRun {
        len: text.len(),
        font: style.font(),
        color: if empty {
            rgb(PICKER_MUTED).into()
        } else {
            style.color
        },
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let font_size = style.font_size.to_pixels(window.rem_size());
    let text_system = window.text_system();
    text_system.shape_line(text, font_size, &[run], None)
}

/// Nearest grapheme boundary before `index`, or the start of `text`.
fn previous_grapheme_boundary(text: &str, index: usize) -> usize {
    text.grapheme_indices(true)
        .rev()
        .map(|(start, _)| start)
        .find(|start| *start < index)
        .unwrap_or(0)
}

/// Nearest grapheme boundary after `index`, or the end of `text`.
fn next_grapheme_boundary(text: &str, index: usize) -> usize {
    text.grapheme_indices(true)
        .map(|(start, grapheme)| start + grapheme.len())
        .find(|end| *end > index)
        .unwrap_or(text.len())
}

impl EntityInputHandler for PickerInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.utf8_range(range);
        *adjusted = Some(self.utf16_range(range.clone()));
        Some(self.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.utf16_range(self.selection()),
            reversed: self.cursor < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|range| self.utf16_range(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(range, text);
        self.unmark_text(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inserted = self.replace(range, text);
        if let Some(selection) = selection {
            let units = self.utf16_range(inserted.clone());
            self.anchor = self.byte_offset((units.start + selection.start).min(units.end));
            self.cursor = self.byte_offset((units.start + selection.end).min(units.end));
        }
        self.marked = (!inserted.is_empty()).then_some(inserted);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, origin) = self.layout.as_ref()?;
        let range = self.utf8_range(range);
        Some(Bounds::from_corners(
            point(origin.x + line.x_for_index(range.start), bounds.top()),
            point(origin.x + line.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.index_at_point(point)
            .map(|index| self.utf16_offset(index))
    }
}

impl Render for PickerInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input = cx.entity();
        let empty = self.text.is_empty();
        let text = if empty {
            SharedString::from(self.placeholder)
        } else {
            SharedString::from(self.text.clone())
        };
        let cursor = self.cursor;
        let selection = self.selection();
        let marked = self.marked.clone();
        let focus = self.focus.clone();

        div()
            .id(self.label)
            .role(Role::TextInput)
            .aria_label(self.label)
            .aria_value(self.text.clone())
            .aria_placeholder(self.placeholder)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_click(cx.listener(Self::click))
            .on_key_down(cx.listener(Self::key_down))
            .flex()
            .items_center()
            .h(px(44.))
            .w_full()
            .min_w_0()
            .px_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(PICKER_BORDER))
            .focus(|style| style.border_color(rgb(PICKER_FOCUS)))
            .bg(rgb(PICKER_SURFACE))
            .text_color(rgb(PICKER_TEXT))
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, window, _| {
                        let line = shape_input_text(text, empty, window);
                        let offset =
                            (line.x_for_index(cursor) - bounds.size.width + px(2.)).max(px(0.));
                        (line, point(bounds.left() - offset, bounds.top()))
                    },
                    move |bounds, (line, origin), window, cx| {
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, input.clone()),
                            cx,
                        );
                        let x = |index| origin.x + line.x_for_index(index);
                        let range_bounds = |range: &Range<usize>, y, height| {
                            let left = x(range.start);
                            Bounds::new(point(left, y), size(x(range.end) - left, height))
                        };
                        if focus.is_focused(window) {
                            if !selection.is_empty() {
                                window.paint_quad(fill(
                                    range_bounds(&selection, bounds.top(), bounds.size.height),
                                    rgb(PICKER_BORDER),
                                ));
                            }
                            if let Some(marked) = marked {
                                window.paint_quad(fill(
                                    range_bounds(&marked, bounds.bottom() - px(1.), px(1.)),
                                    rgb(PICKER_FOCUS),
                                ));
                            }
                            if selection.is_empty() {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(x(cursor), bounds.top()),
                                        size(px(1.), bounds.size.height),
                                    ),
                                    rgb(PICKER_FOCUS),
                                ));
                            }
                        }
                        if let Err(error) = line.paint(
                            origin,
                            bounds.size.height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        ) {
                            log::debug!("cannot paint style picker input: {error:#}");
                        }
                        input.update(cx, |input, _| input.layout = Some((line, origin)));
                    },
                )
                .w_full()
                .h(px(22.)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{next_grapheme_boundary, previous_grapheme_boundary};

    #[test]
    fn picker_cursor_moves_over_whole_graphemes() {
        let technologist = "\u{1f469}\u{200d}\u{1f4bb}";
        for grapheme in ["e\u{301}", "\u{e9}", technologist, "7"] {
            let text = format!("1{grapheme}2");
            let (start, end) = (1, 1 + grapheme.len());
            // A native selection can leave the cursor inside.
            for index in start + 1..=end {
                assert_eq!(previous_grapheme_boundary(&text, index), start);
            }
            for index in start..end {
                assert_eq!(next_grapheme_boundary(&text, index), end);
            }
        }
        assert_eq!(previous_grapheme_boundary("", 0), 0);
        assert_eq!(next_grapheme_boundary("e", 1), 1);
    }
}
