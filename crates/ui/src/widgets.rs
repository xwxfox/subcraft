//! Shared building blocks: sections, property rows, icon / tool buttons, list rows and editors.

use egui::{Align, Color32, CornerRadius, Layout, Rect, Response, RichText, Sense, Stroke, Ui, UiBuilder, Vec2};
use subcraft_core::{ChannelKind, ChannelValue};

use crate::icons;
use crate::theme::{self, ACCENT, ACCENT_SOFT, BG_3, BG_4, BORDER_SOFT, CONTROL_H, LABEL_SIZE, LABEL_WIDTH, PAD, RAIL, ROW_HEIGHT, SP_M, SP_S, SP_XS, TEXT, TEXT_DIM, TEXT_FAINT, VALUE_W};

/// Result of an editor: `changed` this frame, `done` when an interaction finished.
#[derive(Clone, Copy, Default)]
pub struct Edit {
    pub changed: bool,
    pub done: bool,
}

impl Edit {
    pub fn from(r: &egui::Response) -> Self {
        Self { changed: r.changed(), done: r.drag_stopped() || r.lost_focus() || crate::reset_row::was_reset(r) }
    }
    pub fn or(self, o: Edit) -> Edit {
        Edit { changed: self.changed || o.changed, done: self.done || o.done }
    }
}

/// Whether this frame's pointer is driven by a touch or pen contact. egui-winit emits the
/// contact's pointer events right after its `Event::Touch` at the same position, so a synthetic
/// touch matches the pointer; a mouse never does.
pub fn touch_pointer(ui: &Ui) -> bool {
    ui.input(|i| {
        let Some(pos) = i.pointer.interact_pos() else { return false };
        i.events.iter().any(|e| matches!(e, egui::Event::Touch { pos: p, .. } if p.distance(pos) <= 0.5))
    })
}

/// Whether Settings > General > Touch-friendly controls is on for this UI.
pub fn touch_friendly(ui: &Ui) -> bool {
    crate::theme::touch_friendly(ui.ctx())
}

/// Sense of a list row that a mouse can drag (reorder, drag onto another row) but a touch drag
/// scrolls: while a contact drives the pointer the row keeps its click (selection, context menu)
/// and the enclosing `ScrollArea` gets the drag. A mouse keeps `click_and_drag` exactly.
pub fn list_row_drag_sense(ui: &Ui) -> Sense {
    if touch_pointer(ui) { Sense::click() } else { Sense::click_and_drag() }
}

/// A finger dragging over a row scrolls the enclosing [`scroll_area`] by the pointer movement.
/// The row keeps a plain click sense while touched, so egui does not report it as dragged; this
/// turns that drag into scroll delta for the `ScrollArea`, and mouse rows keep their reorder drag.
pub fn touch_drag_scroll(ui: &Ui, response: &Response) -> bool {
    if !response.is_pointer_button_down_on() || !touch_pointer(ui) {
        return false;
    }
    let delta = ui.input(|i| i.pointer.delta());
    if delta == Vec2::ZERO || !delta.is_finite() {
        return false;
    }
    ui.scroll_with_delta(delta);
    true
}

/// The app's vertical scroll area. Egui's `DragScroll::OnTouch` only starts dragging after an
/// earlier frame has seen a touch event (the press of the very first touch resolves against the
/// previous frame's widgets, before the scroll area registered its drag region), so every
/// scrollable panel enables drag-to-scroll up front. Rows and controls on top keep their own
/// mouse drags and clicks; dragging empty content scrolls with touch or mouse.
pub fn scroll_area() -> egui::ScrollArea {
    egui::ScrollArea::vertical().scroll_source(egui::scroll_area::ScrollSource {
        drag: egui::scroll_area::DragScroll::Always,
        ..Default::default()
    })
}

/// Make sliders, combo boxes and text fields in `ui` stretch to the available width.
pub fn fill_width(ui: &mut Ui) {
    let w = ui.available_width();
    let s = ui.spacing_mut();
    s.slider_width = (w - VALUE_W - s.item_spacing.x).max(48.0);
    s.combo_width = w.max(60.0);
    s.text_edit_width = w.max(60.0);
}

/// Make the numeric field next to a slider a quiet, fixed-width inset instead of a raised button.
fn quiet_value_field(ui: &mut Ui) {
    ui.spacing_mut().interact_size.x = VALUE_W;
    // The theme's roomy button padding would make the box wider than VALUE_W and push sliders past the panel edge.
    ui.spacing_mut().button_padding.x = 4.0;
    let w = &mut ui.visuals_mut().widgets;
    for state in [&mut w.inactive, &mut w.hovered, &mut w.active] {
        state.weak_bg_fill = RAIL();
    }
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT_DIM());
}

/// Edit a channel value: linear color picker for color channels, encoded RGB for normals,
/// a slider for scalars (Height is signed).
pub fn channel_value(ui: &mut Ui, kind: ChannelKind, v: &mut ChannelValue) -> Edit {
    if kind.components() == 3 {
        // SubCraft's picker (with the eyedropper), on the linear value.
        crate::color_picker::swatch_edit(ui, &mut v.0)
    } else {
        let range = if kind.is_signed() { -1.0..=1.0 } else { 0.0..=1.0 };
        let mut x = v.0[0];
        let r = ui
            .scope(|ui| {
                quiet_value_field(ui);
                fill_width(ui);
                ui.add(typed_slider(egui::Slider::new(&mut x, range).max_decimals(3)))
            })
            .inner;
        if r.changed() {
            *v = ChannelValue::scalar(x);
        }
        Edit::from(&r)
    }
}

/// Panel body with the standard padding.
pub fn panel<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new().inner_margin(egui::Margin::same(PAD)).show(ui, add).inner
}

/// Small uppercase caption.
pub fn caption(text: &str) -> RichText {
    RichText::new(text.to_uppercase()).font(theme::font_strong(10.5)).color(TEXT_FAINT())
}

/// Faint helper text, wrapped.
pub fn hint(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).small().color(TEXT_FAINT())).wrap());
}

/// Static section header: caption with a hairline under it.
pub fn header(ui: &mut Ui, text: &str) {
    ui.add_space(SP_XS);
    ui.label(caption(text));
    divider(ui);
}

/// Full-width hairline.
pub fn divider(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, BORDER_SOFT()));
}

/// Height of a section header row.
pub const SECTION_HEIGHT: f32 = 32.0;

/// Collapsible section: a full-width header row (caret + title + optional right-side
/// widgets) with a soft separator under it. Open state persists per `id`.
pub fn section(ui: &mut Ui, id: &str, title: &str, default_open: bool, body: impl FnOnce(&mut Ui)) {
    section_with(ui, id, title, default_open, |_| {}, body);
}

pub fn section_with(ui: &mut Ui, id: &str, title: &str, default_open: bool, right: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui)) {
    let id = ui.make_persistent_id(("section", id));
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
    let open = state.is_open();
    // Group gap: sections are further apart than rows.
    ui.add_space(SP_XS);
    let section_height = if touch_friendly(ui) { 40.0 } else { SECTION_HEIGHT };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), section_height), Sense::click());
    if resp.clicked() {
        state.toggle(ui);
    }
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(theme::radius()), theme::BG_2());
    }
    let fg = if resp.hovered() { TEXT() } else { TEXT_DIM() };
    let caret = if open { icons::CARET_DOWN } else { icons::CARET_RIGHT };
    painter.text(rect.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, caret, theme::font(12.0), TEXT_FAINT());
    // Painter-style: bold capitals, no icon.
    painter.text(rect.left_center() + egui::vec2(27.0, 0.0), egui::Align2::LEFT_CENTER, title.to_uppercase(), theme::font_strong(11.5), fg);
    painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, BORDER_SOFT()));
    // The header already owns this rectangle. A layout scope would advance the parent cursor
    // a second time (even when empty), allowing the first body widget to overlap the header.
    let mut actions = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(egui::vec2(4.0, 2.0))).layout(Layout::right_to_left(Align::Center)));
    right(&mut actions);
    state.store(ui.ctx());
    if open {
        ui.add_space(SP_XS);
        body(ui);
        ui.add_space(SP_M);
    }
}

/// Dimmed, small row label.
pub fn row_label(text: &str) -> RichText {
    RichText::new(text).font(theme::font(LABEL_SIZE)).color(TEXT_DIM())
}

/// Labelled property row: a dimmed label column, then the editor filling the rest at a
/// consistent control height. The label column shrinks in narrow panels.
pub fn prop_row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    prop_row_labelled(ui, label, add).1
}

/// [`prop_row`] that also returns the label's response (`None` without a label); the label takes clicks,
/// for the reset gestures of [`crate::reset_row`].
fn prop_row_labelled<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> (Option<Response>, R) {
    // Narrow panels: the label goes on its own line so the control keeps the full width.
    if ui.available_width() < STACK_BELOW && !label.is_empty() {
        return ui
            .scope(|ui| {
                ui.spacing_mut().item_spacing.y = SP_XS;
                let l = ui.add(egui::Label::new(row_label(label)).truncate().sense(Sense::click()));
                fill_width(ui);
                let r = ui.horizontal(|ui| {
                    ui.set_min_height(CONTROL_H);
                    add(ui)
                })
                .inner;
                (Some(l), r)
            })
            .inner;
    }
    let label_w = (ui.available_width() * 0.38).clamp(56.0, LABEL_WIDTH);
    ui.horizontal(|ui| {
        ui.set_min_height(CONTROL_H);
        let l = ui.allocate_ui_with_layout(egui::vec2(label_w, CONTROL_H), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(label_w);
            (!label.is_empty()).then(|| ui.add(egui::Label::new(row_label(label)).truncate().sense(Sense::click())))
        })
        .inner;
        fill_width(ui);
        (l, add(ui))
    })
    .inner
}

/// A [`prop_row`] whose setting goes back to `default` with the gestures of [`crate::reset_row`]: a dot
/// before the label while it differs, Ctrl+click on the label or the control, right-click on the label.
/// `add` draws the control for the value and returns its response; on a reset the value is set to
/// `default` and the returned response is marked changed, so callers that test `changed()` see it.
pub fn prop_row_reset<T: PartialEq + Clone>(ui: &mut Ui, label: &str, value: &mut T, default: T, add: impl FnOnce(&mut Ui, &mut T) -> Response) -> Response {
    let (l, mut r) = prop_row_labelled(ui, label, |ui| add(ui, value));
    if crate::reset_row::reset(ui, l.as_ref().unwrap_or(&r), &r, value, &default) {
        r.mark_changed();
    }
    r
}

/// A checkbox [`prop_row_reset`]: `text` beside the box, `label` in the label column (either may be empty).
pub fn check_row_reset(ui: &mut Ui, label: &str, text: &str, value: &mut bool, default: bool) -> Response {
    prop_row_reset(ui, label, value, default, |ui, v| ui.checkbox(v, text))
}

/// The response of a composite editor that reports an [`Edit`] (a colour swatch with its picker, a
/// value field): the area it covers, marked changed when the editor changed. For the `add` closure of
/// [`prop_row_reset`].
pub fn edit_response(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> Edit) -> Response {
    let ir = ui.scope(add);
    let mut r = ir.response;
    if ir.inner.changed {
        r.mark_changed();
    }
    r
}

/// Resets `value` to `default` with the gestures of [`crate::reset_row`], using `r` as both the label and
/// the control (a checkbox with its own text, a lone dropdown). Marks `r` changed on a reset.
/// Ctrl+click on `r` puts `default` back, without the change dot and right-click menu of
/// [`reset_on`]: for the compact controls of toolbar popups, where a nested menu would close the popup.
pub fn ctrl_reset<T: PartialEq + Clone>(ui: &Ui, mut r: Response, value: &mut T, default: T) -> Response {
    if crate::reset_row::ctrl_clicked(ui, &r) && *value != default {
        *value = default;
        r.mark_changed();
    }
    r
}

pub fn reset_on<T: PartialEq + Clone>(ui: &Ui, mut r: Response, value: &mut T, default: T) -> Response {
    if crate::reset_row::reset(ui, &r, &r, value, &default) {
        r.mark_changed();
    }
    r
}

/// Below this panel width, property labels stack above their controls.
const STACK_BELOW: f32 = 300.0;

/// Slider property row: label on its own line, the slider beneath at full width with a quiet
/// numeric field at the right edge.
pub fn slider_row(ui: &mut Ui, label: &str, slider: egui::Slider<'_>) -> Response {
    slider_row_with(ui, label, slider, |_| {})
}

/// Like [`slider_row`], with small secondary actions (Image..., reset) aligned to the right end of the
/// label line. `actions` runs in a right-to-left layout.
pub fn slider_row_with(ui: &mut Ui, label: &str, slider: egui::Slider<'_>, actions: impl FnOnce(&mut Ui)) -> Response {
    slider_row_boxed(ui, label, slider, VALUE_W, actions)
}

/// [`slider_row_with`] for sliders whose number carries a long suffix ("% width"): the value box is `box_w` wide
/// and the slider shrinks to match, so the row still fits its container.
pub fn slider_row_boxed(ui: &mut Ui, label: &str, slider: egui::Slider<'_>, box_w: f32, actions: impl FnOnce(&mut Ui)) -> Response {
    slider_row_inner(ui, label, typed_slider(slider), box_w, actions)
}

/// [`slider_row`] for a slider that brings its own `custom_parser` (a value shown in other units). The typed text
/// is still kept as it is until Enter or focus loss.
pub fn slider_row_own_parser(ui: &mut Ui, label: &str, slider: egui::Slider<'_>) -> Response {
    slider_row_inner(ui, label, slider.update_while_editing(false), VALUE_W, |_| {})
}

/// [`slider_row_boxed`] that goes back to `default` like [`slider_row_reset`].
pub fn slider_row_boxed_reset<T: PartialEq + Copy>(ui: &mut Ui, label: &str, value: &mut T, default: T, slider: impl FnOnce(&mut T) -> egui::Slider<'_>, box_w: f32) -> Response {
    let (l, mut r) = slider_row_labelled(ui, label, typed_slider(slider(value)), box_w, |_| {});
    if crate::reset_row::reset(ui, l.as_ref().unwrap_or(&r), &r, value, &default) {
        r.mark_changed();
    }
    r
}

/// [`slider_row_own_parser`] that goes back to `default` like [`slider_row_reset`].
pub fn slider_row_own_parser_reset<T: PartialEq + Copy>(ui: &mut Ui, label: &str, value: &mut T, default: T, slider: impl FnOnce(&mut T) -> egui::Slider<'_>) -> Response {
    let (l, mut r) = slider_row_labelled(ui, label, slider(value).update_while_editing(false), VALUE_W, |_| {});
    if crate::reset_row::reset(ui, l.as_ref().unwrap_or(&r), &r, value, &default) {
        r.mark_changed();
    }
    r
}

fn slider_row_inner(ui: &mut Ui, label: &str, slider: egui::Slider<'_>, box_w: f32, actions: impl FnOnce(&mut Ui)) -> Response {
    slider_row_labelled(ui, label, slider, box_w, actions).1
}

/// [`slider_row_inner`] that also returns the label's response (`None` without a label).
fn slider_row_labelled(ui: &mut Ui, label: &str, slider: egui::Slider<'_>, box_w: f32, actions: impl FnOnce(&mut Ui)) -> (Option<Response>, Response) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = SP_XS;
        quiet_value_field(ui);
        let mut l = None;
        if !label.is_empty() {
            let w = ui.available_width();
            ui.allocate_ui_with_layout(egui::vec2(w, 18.0), Layout::right_to_left(Align::Center), |ui| {
                actions(ui);
                l = Some(ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(row_label(label)).truncate().sense(Sense::click()))).inner);
            });
        }
        fill_width(ui);
        if box_w != VALUE_W {
            let sp = ui.spacing().item_spacing.x;
            let w = ui.available_width();
            ui.spacing_mut().interact_size.x = box_w;
            ui.spacing_mut().slider_width = (w - box_w - sp).max(48.0);
        }
        (l, ui.add(slider))
    })
    .inner
}

/// A [`slider_row`] that goes back to `default` with the gestures of [`crate::reset_row`] (dot before the
/// label while changed, Ctrl+click on the label or the slider, right-click on the label). `slider` builds the
/// slider for the value. On a reset the returned response is marked changed.
pub fn slider_row_reset<T: PartialEq + Copy>(ui: &mut Ui, label: &str, value: &mut T, default: T, slider: impl FnOnce(&mut T) -> egui::Slider<'_>) -> Response {
    slider_row_reset_with(ui, label, value, default, slider, |_| {})
}

/// [`slider_row_reset`] with the right-aligned label-line `actions` of [`slider_row_with`].
pub fn slider_row_reset_with<T: PartialEq + Copy>(ui: &mut Ui, label: &str, value: &mut T, default: T, slider: impl FnOnce(&mut T) -> egui::Slider<'_>, actions: impl FnOnce(&mut Ui)) -> Response {
    let (l, mut r) = slider_row_labelled(ui, label, typed_slider(slider(value)), VALUE_W, actions);
    if crate::reset_row::reset(ui, l.as_ref().unwrap_or(&r), &r, value, &default) {
        r.mark_changed();
    }
    r
}

/// Parse a number typed into a value box: `.25`, `-.5`, `+3`, `25`, `1e-2`, `0,25` (decimal comma) and the
/// typographic minus all work; whitespace is ignored. Empty, non-finite or other text gives `None`.
pub fn parse_number(text: &str) -> Option<f64> {
    let mut t: String = text.chars().filter(|c| !c.is_whitespace()).map(|c| if c == '\u{2212}' { '-' } else { c }).collect();
    if !t.contains('.') && t.matches(',').count() == 1 {
        t = t.replace(',', ".");
    }
    let t = t.strip_prefix('+').unwrap_or(&t);
    // Rust also accepts "inf" / "nan"; a value box never wants those.
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | 'e' | 'E' | '+')) {
        return None;
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// A slider whose number box keeps the text exactly as typed while it has focus (issue #140): the value is parsed
/// with [`parse_number`] on Enter or focus loss, and Escape reverts. egui's default re-applies the value on every
/// keystroke, and when the value comes back changed (rounded, stored in other units) the box is rewritten under
/// the caret, so `.25` turned into `0.52`.
pub fn typed_slider(slider: egui::Slider<'_>) -> egui::Slider<'_> {
    slider.update_while_editing(false).custom_parser(parse_number)
}

/// [`typed_slider`] for a bare `DragValue`.
pub fn typed_drag(drag: egui::DragValue<'_>) -> egui::DragValue<'_> {
    drag.update_while_editing(false).custom_parser(parse_number)
}

/// A small outlined toggle chip (channel toggles). `selected` shows the accent outline.
pub fn chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), theme::font(12.0), TEXT());
    let height = if touch_friendly(ui) { 28.0 } else { 22.0 };
    let size = egui::vec2((galley.size().x + 18.0).max(if height > 22.0 { 40.0 } else { 36.0 }), height);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered() && ui.is_enabled();
    let (fill, stroke, fg) = if selected {
        (ACCENT_SOFT(), ACCENT().gamma_multiply(0.75), TEXT())
    } else if hovered {
        (BG_3(), theme::BORDER_STRONG(), TEXT())
    } else {
        (Color32::TRANSPARENT, theme::BORDER_STRONG().gamma_multiply(0.8), TEXT_DIM())
    };
    ui.painter().rect(rect, CornerRadius::same(theme::radius()), fill, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let color = if ui.is_enabled() { fg } else { TEXT_FAINT() };
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Square frameless icon button.
pub fn icon_button(ui: &mut Ui, icon: &str, tooltip: &str) -> Response {
    icon_toggle(ui, icon, false, tooltip)
}

/// Square icon button that shows a selected state in the accent color.
pub fn icon_toggle(ui: &mut Ui, icon: &str, selected: bool, tooltip: &str) -> Response {
    let touch = touch_friendly(ui);
    let size = Vec2::splat(if touch { 32.0 } else { 26.0 });
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let (bg, fg) = if selected {
        (ACCENT_SOFT(), ACCENT())
    } else if resp.hovered() && enabled {
        (BG_4(), TEXT())
    } else {
        (Color32::TRANSPARENT, if enabled { TEXT_DIM() } else { TEXT_FAINT().gamma_multiply(0.6) })
    };
    ui.painter().rect_filled(rect, CornerRadius::same(theme::radius()), bg);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon, theme::font(if touch { 17.0 } else { 15.0 }), fg);
    let resp = resp.on_hover_text(tooltip);
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// Large tool button for the tool rail: accent bar on the left when selected.
pub fn tool_button(ui: &mut Ui, icon: &str, selected: bool, tooltip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(if touch_friendly(ui) { 44.0 } else { 40.0 }), Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, CornerRadius::ZERO, ACCENT_SOFT());
        painter.rect_filled(Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height())), CornerRadius::ZERO, ACCENT());
    } else if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::ZERO, BG_3());
    }
    let fg = if selected { ACCENT() } else if resp.hovered() { TEXT() } else { TEXT_DIM() };
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, icon, theme::font(19.0), fg);
    resp.on_hover_text(tooltip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Filled accent button for the main action of an area.
pub fn primary_button(ui: &mut Ui, text: impl Into<String>) -> Response {
    let text = RichText::new(text.into()).font(theme::font_strong(13.0)).color(Color32::from_rgb(24, 14, 8));
    let fill = if ui.is_enabled() { ACCENT() } else { BG_3() };
    let h = button_height(ui);
    ui.add(egui::Button::new(text).fill(fill).stroke(Stroke::NONE).corner_radius(theme::radius()).min_size(egui::vec2(0.0, h)))
}

/// Outline button (secondary action).
pub fn secondary_button(ui: &mut Ui, text: impl Into<String>) -> Response {
    let h = button_height(ui);
    ui.add(egui::Button::new(RichText::new(text.into()).color(TEXT_DIM())).fill(BG_3()).stroke(Stroke::NONE).corner_radius(theme::radius()).min_size(egui::vec2(0.0, h)))
}

/// Calm secondary action: a compact icon, readable hit target, soft corners and no hard outline.
pub fn quiet_button(ui: &mut Ui, icon: &str, text: &str) -> Response {
    let h = button_height(ui);
    ui.add(egui::Button::new(RichText::new(format!("{icon}  {text}")).font(theme::font(12.0)).color(TEXT_DIM()))
        .fill(theme::BG_2()).stroke(Stroke::NONE).corner_radius(theme::radius()).min_size(egui::vec2(0.0, h)))
}

/// Minimum height of a text button: roomy for fingers in touch-friendly mode.
fn button_height(ui: &Ui) -> f32 {
    if touch_friendly(ui) { 32.0 } else { 28.0 }
}

/// Joined segmented control with rounded outer corners; returns true when the value changed.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    let last = options.len().saturating_sub(1);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for (i, (v, label)) in options.iter().enumerate() {
            let selected = *value == *v;
            let text = RichText::new(*label).color(if selected { ACCENT() } else { TEXT_DIM() });
            let r = theme::radius();
            let radius = CornerRadius { nw: if i == 0 { r } else { 0 }, sw: if i == 0 { r } else { 0 }, ne: if i == last { r } else { 0 }, se: if i == last { r } else { 0 } };
            let h = if touch_friendly(ui) { 30.0 } else { CONTROL_H };
            let b = egui::Button::new(text).fill(if selected { ACCENT_SOFT() } else { BG_3() }).stroke(Stroke::NONE).corner_radius(radius).min_size(egui::vec2(0.0, h));
            if ui.add(b).clicked() && !selected {
                *value = *v;
                changed = true;
            }
        }
    });
    changed
}

/// [`segmented`] that returns the response of the whole button row, marked changed when the value
/// changed: for the `add` closure of [`prop_row_reset`].
pub fn segmented_response<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> Response {
    let ir = ui.scope(|ui| segmented(ui, value, options));
    let mut r = ir.response;
    if ir.inner {
        r.mark_changed();
    }
    r
}

/// Small rectangular tag.
pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_uppercase(), theme::font_strong(9.5), color);
    let size = galley.size() + egui::vec2(10.0, 4.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_stroke(rect, CornerRadius::same(3), Stroke::new(1.0, color.gamma_multiply(0.55)), egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp
}

/// A full-width selectable list row. `content` lays out left-to-right inside the row; widgets
/// added there take clicks before the row does.
pub fn list_row(ui: &mut Ui, selected: bool, content: impl FnOnce(&mut Ui)) -> Response {
    list_row_sense(ui, selected, Sense::click(), content)
}

/// A list row that can also accept a drag, while its child buttons keep their own clicks.
pub fn list_row_sense(ui: &mut Ui, selected: bool, sense: Sense, content: impl FnOnce(&mut Ui)) -> Response {
    list_row_background(ui, selected, sense, None, content)
}

/// Full-width list row with stable visible-order striping. Selection/hover take priority.
pub fn striped_list_row(ui: &mut Ui, index: usize, selected: bool, sense: Sense, content: impl FnOnce(&mut Ui)) -> Response {
    striped_list_row_height(ui, index, selected, ROW_HEIGHT, sense, content)
}

/// A shared selection/hover contract with heights suited to material and effect rows.
pub fn striped_list_row_height(ui: &mut Ui, index: usize, selected: bool, height: f32, sense: Sense, content: impl FnOnce(&mut Ui)) -> Response {
    list_row_sized(ui, selected, sense, Some(theme::ROW_BANDS()[index % 2]), height, content)
}

/// A list row with its own band color and height (folder rows, compact sub-rows).
pub fn tree_row(ui: &mut Ui, height: f32, band: Option<Color32>, selected: bool, sense: Sense, content: impl FnOnce(&mut Ui)) -> Response {
    list_row_sized(ui, selected, sense, band, height, content)
}

fn list_row_background(ui: &mut Ui, selected: bool, sense: Sense, band: Option<Color32>, content: impl FnOnce(&mut Ui)) -> Response {
    list_row_sized(ui, selected, sense, band, ROW_HEIGHT, content)
}

fn list_row_sized(ui: &mut Ui, selected: bool, sense: Sense, band: Option<Color32>, height: f32, content: impl FnOnce(&mut Ui)) -> Response {
    list_row_tinted(ui, selected, sense, band, height, None, content)
}

/// [`tree_row`] with a colour `tint` laid over the row's background and under its content (a
/// layer's colour tag, #780).
pub fn list_row_tinted(ui: &mut Ui, selected: bool, sense: Sense, band: Option<Color32>, height: f32, tint: Option<Color32>, content: impl FnOnce(&mut Ui)) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), sense);
    let touch_scrolling = touch_drag_scroll(ui, &resp);
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, CornerRadius::ZERO, ACCENT_SOFT());
        painter.rect_filled(Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height())), CornerRadius::ZERO, ACCENT());
    } else if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::ZERO, if band.is_some() { BG_3() } else { theme::BG_2() });
    } else if let Some(color) = band {
        painter.rect_filled(rect, CornerRadius::ZERO, color);
    }
    if let Some(tint) = tint {
        painter.rect_filled(rect, CornerRadius::ZERO, tint);
    }
    if band.is_some() {
        // Painter splits stacked rows with a dark hairline instead of striping them.
        painter.hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0, theme::ROW_SEPARATOR()));
    }
    let inner = rect.shrink2(egui::vec2(8.0, 0.0));
    ui.scope_builder(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        content(ui);
    });
    if touch_scrolling { resp } else { resp.on_hover_cursor(egui::CursorIcon::PointingHand) }
}

/// Fixed footer beneath a scrollable asset/layer list. Size is a UI preference, not document data.
pub fn preview_size_footer(ui: &mut Ui, value: &mut u32, range: std::ops::RangeInclusive<u32>) -> Response {
    *value = (*value).clamp(*range.start(), *range.end());
    divider(ui);
    egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Preview size").font(theme::font(10.5)).color(TEXT_DIM()));
            ui.spacing_mut().slider_width = (ui.available_width() - 36.0).clamp(36.0, 110.0);
            let response = ui.add(egui::Slider::new(value, range).show_value(false));
            ui.label(RichText::new(format!("{}", *value)).small().color(TEXT_FAINT()));
            response.on_hover_text("Preview size in UI points; texture resolution stays unchanged")
        }).inner
    }).inner
}

/// Text that is dim unless `strong`.
pub fn row_text(text: &str, strong: bool) -> RichText {
    if strong { RichText::new(text).color(TEXT()) } else { RichText::new(text).color(TEXT_DIM()) }
}

/// Empty-state message centered in the remaining space.
pub fn empty_state(ui: &mut Ui, icon: &str, text: &str) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(icon).font(theme::font(28.0)).color(TEXT_FAINT()));
        ui.add_space(4.0);
        ui.label(RichText::new(text).color(TEXT_FAINT()));
    });
}

/// A card for one stacked block (a channel, a mask effect): a soft raised surface with a faint
/// outline and a group gap above it. Returns the card's response; the accent bar is painted for you.
pub fn card<R>(ui: &mut Ui, accent: egui::Color32, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    ui.add_space(SP_S);
    let response = egui::Frame::new()
        .fill(crate::theme::CARD())
        .stroke(egui::Stroke::new(1.0, crate::theme::CARD_BORDER()))
        .corner_radius(6)
        .inner_margin(egui::Margin { left: 16, right: 12, top: 10, bottom: 12 })
        .show(ui, add);
    card_accent(ui, response.response.rect, accent);
    response
}

/// The coloured bar on a card's left edge.
pub fn card_accent(ui: &Ui, rect: egui::Rect, color: egui::Color32) {
    let bar = egui::Rect::from_min_max(rect.min, egui::pos2(rect.min.x + 4.0, rect.max.y));
    ui.painter().rect_filled(bar, egui::CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 }, color);
}

/// Header line of a card: name on the left, a thin rule under it.
pub fn card_header_rule(ui: &mut Ui) {
    ui.add(egui::Separator::default().spacing(SP_S));
}

/// A window that can never grow past the screen: its width is capped (long text wraps) and its
/// height is capped with a vertical scroll, so buttons and titles cannot end up off-screen.
pub fn window<'a>(ctx: &egui::Context, title: impl Into<egui::WidgetText>) -> egui::Window<'a> {
    let screen = ctx.content_rect();
    let (max_w, max_h) = window_limits(screen.size());
    egui::Window::new(title).max_width(max_w).max_height(max_h)
}

/// Largest window size for a screen of this size.
pub fn window_limits(screen: Vec2) -> (f32, f32) {
    ((screen.x - 24.0).max(280.0), (screen.y - 48.0).max(200.0))
}

#[cfg(test)]
mod tests {
    use super::parse_number;

    #[test]
    fn parses_typed_numbers() {
        for (text, want) in [(".25", 0.25), ("-.5", -0.5), ("25", 25.0), ("1e-2", 0.01), ("+3", 3.0), (" 0.5 ", 0.5), ("0,25", 0.25), ("\u{2212}2", -2.0), ("1 000", 1000.0), ("5.", 5.0), ("2E3", 2000.0)] {
            assert_eq!(parse_number(text), Some(want), "{text:?}");
        }
    }

    #[test]
    fn rejects_non_numbers() {
        for text in ["", " ", ".", "-", "abc", "inf", "NaN", "1e999", "1,2,3", "0x10", "1.2.3"] {
            assert_eq!(parse_number(text), None, "{text:?}");
        }
    }
}

#[cfg(test)]
mod touch_tests {
    use egui::{Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, TouchDeviceId, TouchId, TouchPhase, pos2, vec2};
    use std::cell::{Cell, RefCell};

    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(360.0, 240.0))
    }

    fn touch(id: u64, phase: TouchPhase, pos: Pos2) -> Event {
        Event::Touch { device_id: TouchDeviceId(0), id: TouchId(id), phase, pos, force: None }
    }

    /// The event batch egui-winit emits for one touch contact: `Event::Touch` first, then the
    /// synthesized pointer events at the same position.
    fn touch_start(pos: Pos2) -> Vec<Event> {
        vec![
            touch(1, TouchPhase::Start, pos),
            Event::PointerMoved(pos),
            Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        ]
    }

    fn touch_move(pos: Pos2) -> Vec<Event> {
        vec![touch(1, TouchPhase::Move, pos), Event::PointerMoved(pos)]
    }

    fn touch_end(pos: Pos2) -> Vec<Event> {
        vec![
            touch(1, TouchPhase::End, pos),
            Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
            Event::PointerGone,
        ]
    }

    struct Harness {
        ctx: egui::Context,
        time: f64,
    }

    impl Harness {
        fn new() -> Self {
            let ctx = egui::Context::default();
            crate::theme::apply(&ctx);
            Self { ctx, time: 0.0 }
        }

        fn frame(&mut self, events: Vec<Event>, draw: &mut dyn FnMut(&mut egui::Ui)) -> FullOutput {
            let raw = RawInput { screen_rect: Some(screen()), time: Some(self.time), events, ..Default::default() };
            self.time += 1.0 / 60.0;
            let mut out = self.ctx.run_ui(raw, |ui| draw(ui));
            out.textures_delta.clear();
            out
        }

        fn warm(&mut self, draw: &mut dyn FnMut(&mut egui::Ui)) {
            for _ in 0..2 {
                self.frame(vec![], draw);
            }
        }

        fn tap(&mut self, pos: Pos2, draw: &mut dyn FnMut(&mut egui::Ui)) -> FullOutput {
            self.warm(draw);
            self.frame(touch_start(pos), draw);
            self.frame(touch_end(pos), draw);
            self.frame(vec![], draw)
        }

        fn touch_drag(&mut self, from: Pos2, to: Pos2, steps: usize, draw: &mut dyn FnMut(&mut egui::Ui)) {
            self.warm(draw);
            self.frame(touch_start(from), draw);
            for i in 1..=steps {
                let p = from + (to - from) * (i as f32 / steps as f32);
                self.frame(touch_move(p), draw);
            }
            self.frame(touch_end(to), draw);
        }

        fn mouse_drag(&mut self, from: Pos2, to: Pos2, steps: usize, draw: &mut dyn FnMut(&mut egui::Ui)) {
            self.warm(draw);
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            self.frame(vec![Event::PointerMoved(from), button(from, true)], draw);
            for i in 1..=steps {
                let p = from + (to - from) * (i as f32 / steps as f32);
                self.frame(vec![Event::PointerMoved(p)], draw);
            }
            self.frame(vec![button(to, false)], draw);
        }
    }

    /// Frame the scroll area with tall content; `offset` receives the current scroll offset.
    fn scroll_frame<'a>(offset: &'a Cell<f32>, body: &'a mut dyn FnMut(&mut egui::Ui)) -> impl FnMut(&mut egui::Ui) + 'a {
        move |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let out = crate::widgets::scroll_area().id_salt("touch_test_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    body(ui);
                });
                offset.set(out.state.offset.y);
            });
        }
    }

    fn settle(h: &mut Harness, offset: &Cell<f32>, draw: &mut dyn FnMut(&mut egui::Ui)) {
        let mut last = offset.get();
        for _ in 0..240 {
            h.frame(vec![], draw);
            let now = offset.get();
            if (now - last).abs() < 0.01 {
                break;
            }
            last = now;
        }
    }

    fn text_center(out: &FullOutput, text: &str) -> Pos2 {
        out.shapes.iter().find_map(|s| match &s.shape {
            egui::epaint::Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        }).unwrap_or_else(|| panic!("{text:?} is drawn"))
    }

    #[test]
    fn a_touch_drag_scrolls_empty_content_with_kinetic_motion() {
        let mut h = Harness::new();
        let offset = Cell::new(0.0f32);
        let mut body = |ui: &mut egui::Ui| {
            ui.set_min_height(1000.0);
            for i in 0..30 {
                ui.label(format!("Row {i}"));
            }
        };
        let mut draw = scroll_frame(&offset, &mut body);
        h.warm(&mut draw);
        let from = pos2(120.0, 190.0);
        h.frame(touch_start(from), &mut draw);
        for y in [170.0, 150.0, 130.0, 110.0] {
            h.frame(touch_move(pos2(120.0, y)), &mut draw);
        }
        let at_release = offset.get();
        assert!(at_release > 10.0, "the drag moved the content with the finger: {at_release}");
        h.frame(touch_end(pos2(120.0, 110.0)), &mut draw);
        let after_release = offset.get();
        assert!(after_release > at_release, "the gesture keeps its velocity after release: {at_release} -> {after_release}");
        settle(&mut h, &offset, &mut draw);
        let settled = offset.get();
        assert!(settled > after_release, "kinetic scrolling continues and comes to rest: {after_release} -> {settled}");
        h.frame(vec![], &mut draw);
        assert!((offset.get() - settled).abs() < 0.01, "the scroll settles at rest: {settled} -> {}", offset.get());
    }

    #[test]
    fn touch_drag_on_reorderable_rows_scrolls_while_mouse_drag_still_drags_the_row_and_taps_click() {
        let mut h = Harness::new();
        let offset = Cell::new(0.0f32);
        let clicked = Cell::new(0usize);
        let dragged = Cell::new(false);
        let mut draw = |ui: &mut egui::Ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let out = crate::widgets::scroll_area().id_salt("rows_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    for i in 0..24 {
                        let sense = crate::widgets::list_row_drag_sense(ui);
                        let r = crate::widgets::list_row_tinted(ui, false, sense, Some(egui::Color32::BLACK), 34.0, None, |ui| {
                            ui.label(format!("Row {i}"));
                        });
                        if r.clicked() {
                            clicked.set(clicked.get() + 1);
                        }
                        if r.dragged() {
                            dragged.set(true);
                        }
                    }
                });
                offset.set(out.state.offset.y);
            });
        };
        // A touch drag over the rows scrolls the list and never drags a row.
        h.touch_drag(pos2(120.0, 160.0), pos2(120.0, 80.0), 4, &mut draw);
        settle(&mut h, &offset, &mut draw);
        assert!(offset.get() > 20.0, "touch drag scrolled: {}", offset.get());
        assert!(!dragged.get(), "the row did not take the touch drag");
        assert_eq!(clicked.get(), 0, "a drag is not a click");
        // A mouse drag over the same rows still drags the row (reorder / drag-and-drop).
        dragged.set(false);
        let before_mouse = offset.get();
        h.mouse_drag(pos2(120.0, 120.0), pos2(120.0, 160.0), 4, &mut draw);
        assert!(dragged.get(), "mouse drag still drags the row");
        assert!((offset.get() - before_mouse).abs() < 0.01, "the mouse drag did not scroll: {before_mouse} -> {}", offset.get());
        // A touch tap on a row still selects it.
        h.tap(pos2(120.0, 100.0), &mut draw);
        assert_eq!(clicked.get(), 1, "a touch tap clicks the row");
    }

    #[test]
    fn touch_taps_operate_buttons_checks_radios_tabs_combos_and_focus_text_fields() {
        let mut h = Harness::new();
        let rects: RefCell<std::collections::HashMap<&'static str, Rect>> = RefCell::new(Default::default());
        let button = Cell::new(false);
        let check = Cell::new(false);
        let radio = Cell::new(0u8);
        let tab = Cell::new(false);
        let combo = Cell::new(0u8);
        let text = RefCell::new(String::new());
        let text_id = Cell::new(None);
        let mut draw = |ui: &mut egui::Ui| {
            let mut rects = rects.borrow_mut();
            rects.clear();
            egui::CentralPanel::default().show(ui, |ui| {
                let b = ui.button("Press");
                rects.insert("button", b.rect);
                if b.clicked() {
                    button.set(true);
                }
                let mut c = check.get();
                let r = ui.checkbox(&mut c, "Check");
                check.set(c);
                rects.insert("check", r.rect);
                let mut rv = radio.get();
                let r = ui.radio_value(&mut rv, 1u8, "Radio 1");
                radio.set(rv);
                rects.insert("radio", r.rect);
                let t = ui.selectable_label(tab.get(), "Tab");
                rects.insert("tab", t.rect);
                if t.clicked() {
                    tab.set(true);
                }
                let mut cv = combo.get();
                let co = egui::ComboBox::from_id_salt("combo").selected_text(format!("Choice {cv}")).show_ui(ui, |ui| {
                    for v in 0..3u8 {
                        ui.selectable_value(&mut cv, v, format!("Choice {v}"));
                    }
                });
                combo.set(cv);
                rects.insert("combo", co.response.rect);
                let mut t = text.borrow_mut();
                let te = ui.add(egui::TextEdit::singleline(&mut *t).id_salt("text"));
                rects.insert("text", te.rect);
                text_id.set(Some(te.id));
            });
        };
        h.warm(&mut draw);
        let centers: Vec<(&'static str, Pos2)> = rects.borrow().iter().map(|(k, r)| (*k, r.center())).collect();
        let at = |key: &str| centers.iter().find(|entry| entry.0 == key).unwrap().1;
        h.tap(at("button"), &mut draw);
        assert!(button.get(), "touch tap clicks a Button");
        h.tap(at("check"), &mut draw);
        assert!(check.get(), "touch tap toggles a Checkbox");
        h.tap(at("radio"), &mut draw);
        assert_eq!(radio.get(), 1, "touch tap selects a Radio");
        h.tap(at("tab"), &mut draw);
        assert!(tab.get(), "touch tap activates a selectable tab");
        h.tap(at("text"), &mut draw);
        assert_eq!(h.ctx.memory(|m| m.focused()), text_id.get(), "touch tap focuses a TextEdit");
        h.frame(vec![Event::Text("hi".into())], &mut draw);
        assert_eq!(*text.borrow(), "hi", "the focused text field takes typing");
        // ComboBox: open with a tap, then pick an entry from the popup with a tap.
        let out = h.tap(at("combo"), &mut draw);
        let item = text_center(&out, "Choice 2");
        h.tap(item, &mut draw);
        assert_eq!(combo.get(), 2, "touch tap opens a ComboBox and picks an item");
    }

    #[test]
    fn touch_drags_sliders_and_custom_value_rows_without_scrolling_the_list() {
        let mut h = Harness::new();
        let offset = Cell::new(0.0f32);
        let slider = Cell::new(0.2f32);
        let value = Cell::new(1.0f32);
        let slider_rect = Cell::new(Rect::NOTHING);
        let value_rect = Cell::new(Rect::NOTHING);
        let mut draw = |ui: &mut egui::Ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let out = crate::widgets::scroll_area().id_salt("widgets_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    let mut s = slider.get();
                    slider_rect.set(ui.add(egui::Slider::new(&mut s, 0.0..=1.0).show_value(false)).rect);
                    slider.set(s);
                    ui.spacing_mut().interact_size.x = 60.0;
                    let mut v = value.get();
                    let r = crate::widgets::prop_row_reset(ui, "Value", &mut v, 0.0, |ui, v| {
                        ui.add(egui::DragValue::new(v).range(0.0..=10.0).speed(0.05))
                    });
                    value.set(v);
                    value_rect.set(r.rect);
                    ui.add_space(900.0);
                });
                offset.set(out.state.offset.y);
            });
        };
        h.warm(&mut draw);
        let rail = slider_rect.get();
        let from = pos2(rail.left() + rail.width() * 0.25, rail.center().y);
        let to = pos2(rail.left() + rail.width() * 0.75, rail.center().y);
        h.touch_drag(from, to, 4, &mut draw);
        assert!(slider.get() > 0.55, "touch drag moved the Slider: {}", slider.get());
        assert!(offset.get().abs() < 0.01, "the Slider took the touch drag, not the ScrollArea: {}", offset.get());
        let from = value_rect.get().center();
        let to = from + vec2(70.0, 0.0);
        h.touch_drag(from, to, 5, &mut draw);
        assert!(value.get() > 1.5, "touch drag moved the DragValue row: {}", value.get());
        assert!(offset.get().abs() < 0.01, "the DragValue row took the touch drag: {}", offset.get());
    }

    #[test]
    fn touch_drag_scrolls_a_scroll_area_in_a_window_and_keeps_the_window_in_place() {
        let mut h = Harness::new();
        let offset = Cell::new(0.0f32);
        let window_rect = Cell::new(Rect::NOTHING);
        let mut draw = |ui: &mut egui::Ui| {
            if let Some(w) = egui::Window::new("Dialog").default_pos(pos2(40.0, 30.0)).resizable(false).show(ui.ctx(), |ui| {
                let out = crate::widgets::scroll_area().id_salt("dialog_scroll").max_height(140.0).show(ui, |ui| {
                    for i in 0..30 {
                        ui.label(format!("Line {i}"));
                    }
                });
                offset.set(out.state.offset.y);
            }) {
                window_rect.set(w.response.rect);
            }
        };
        h.warm(&mut draw);
        let start_rect = window_rect.get();
        let item = text_center(&h.frame(vec![], &mut draw), "Line 2");
        h.touch_drag(item, item - vec2(0.0, 70.0), 4, &mut draw);
        assert!(offset.get() > 10.0, "touch drag scrolled the dialog: {}", offset.get());
        assert_eq!(window_rect.get(), start_rect, "the window itself stayed put");
    }

    #[test]
    fn touch_drag_scrolls_a_popup_menu_without_closing_it() {
        let mut h = Harness::new();
        let offset = Cell::new(0.0f32);
        let open_frames = Cell::new(0usize);
        let item_pos = Cell::new(None);
        let mut draw = |ui: &mut egui::Ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.menu_button("Open menu", |ui| {
                    open_frames.set(open_frames.get() + 1);
                    let out = crate::widgets::scroll_area().id_salt("popup_scroll").max_height(110.0).show(ui, |ui| {
                        for i in 0..24 {
                            let r = ui.button(format!("Item {i}"));
                            if i == 2 {
                                item_pos.set(Some(r.rect.center()));
                            }
                        }
                    });
                    offset.set(out.state.offset.y);
                });
            });
        };
        h.warm(&mut draw);
        let out = h.frame(vec![], &mut draw);
        let menu_button = text_center(&out, "Open menu");
        h.tap(menu_button, &mut draw);
        assert!(open_frames.get() > 0, "the menu opened");
        h.warm(&mut draw);
        let start = item_pos.get().expect("menu items are drawn");
        h.frame(touch_start(start), &mut draw);
        for dy in [15.0, 30.0, 45.0, 60.0] {
            h.frame(touch_move(start - vec2(0.0, dy)), &mut draw);
        }
        h.frame(touch_end(start - vec2(0.0, 60.0)), &mut draw);
        assert!(offset.get() > 10.0, "touch drag scrolled the popup menu: {}", offset.get());
        settle(&mut h, &offset, &mut draw);
    }

    #[test]
    fn touch_drag_changes_colour_in_the_picker_without_scrolling() {
        let mut h = Harness::new();
        let offset = Cell::new(0.0f32);
        let rgb = Cell::new([0.5f32, 0.5, 0.5]);
        let recent: RefCell<Vec<[f32; 3]>> = RefCell::new(Vec::new());
        let origin = Cell::new(Pos2::ZERO);
        let mut draw = |ui: &mut egui::Ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let out = crate::widgets::scroll_area().id_salt("picker_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_size(ui.cursor().min, vec2(236.0, 700.0))), |ui| {
                        origin.set(ui.cursor().min);
                        let mut c = rgb.get();
                        let mut rec = recent.borrow_mut();
                        crate::color_picker::inline_picker(ui, "touch", &mut c, &mut rec);
                        rgb.set(c);
                    });
                    ui.add_space(900.0);
                });
                offset.set(out.state.offset.y);
            });
        };
        h.warm(&mut draw);
        // The wheel is the first widget of inline_picker: a 200 px square at its origin.
        let center = origin.get() + vec2(100.0, 100.0);
        h.touch_drag(center + vec2(0.0, -30.0), center + vec2(25.0, 10.0), 4, &mut draw);
        let c = rgb.get();
        assert!(c.iter().zip([0.5, 0.5, 0.5]).any(|(a, b)| (*a - b).abs() > 0.01), "touch drag changed the picker colour: {c:?}");
        assert!(offset.get().abs() < 0.01, "the colour wheel took the drag, not the ScrollArea: {}", offset.get());
    }

    #[test]
    fn touch_drag_on_a_shelf_tile_scrolls_the_grid_instead_of_dragging_the_tile() {
        let mut h = Harness::new();
        let offset = Cell::new(0.0f32);
        let tile_drag = Cell::new(false);
        let mut draw = |ui: &mut egui::Ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let out = crate::widgets::scroll_area().id_salt("tiles_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    for i in 0..20 {
                        let r = crate::panels::shelf::tile(ui, 64.0, None, &format!("Tile {i}"), false, "");
                        if r.dragged() {
                            tile_drag.set(true);
                        }
                    }
                });
                offset.set(out.state.offset.y);
            });
        };
        h.warm(&mut draw);
        let tile_at = text_center(&h.frame(vec![], &mut draw), "Tile 1");
        h.touch_drag(tile_at, tile_at - vec2(0.0, 50.0), 4, &mut draw);
        assert!(offset.get() > 10.0, "touch drag on a Shelf tile scrolled the grid: {}", offset.get());
        assert!(!tile_drag.get(), "the tile did not take the touch drag");
        settle(&mut h, &offset, &mut draw);
    }
}
