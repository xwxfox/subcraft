//! Native touchscreen input: multi-finger gestures over the 3D / 2D views and pointer
//! arbitration between single-finger UI touches and view gestures.
//!
//! egui-winit turns one touch into pointer events. Outside the 3D view a single finger reaches
//! egui unchanged, so clicks, drags, sliders, scrolling and the 2D tools work. In the 3D view a
//! single finger is camera navigation and never paints; the pencil is for painting. With
//! Settings > General > Touch-friendly controls on, a single finger in the 2D view pans that
//! view as well instead of driving the painting tool. When a touch gesture starts over a view,
//! TouchInput releases the pointer that the finger was driving (if any), then suppresses the
//! touch-generated pointer events until every finger of that gesture has lifted. That keeps a
//! pinch / pan / rotate from painting or dragging widgets underneath.
//!
//! Views register their rectangle and layer each frame ([`TouchInput::add_view`]), the same way
//! [`crate::panel_scroll`] does, and consume [`TouchInput::gesture`] while they draw.

use std::collections::HashMap;

use egui::{Event, LayerId, Modifiers, PointerButton, Pos2, Rect, TouchPhase, Vec2};

/// The view a touch gesture is bound to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TouchView {
    View3d,
    View2d,
}

/// Phase of one frame's gesture report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchGesturePhase {
    Began,
    Changed,
    Ended,
    Cancelled,
}

/// One frame's delta of a multi-finger gesture over a view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchGesture {
    /// Centroid of the gesture's contacts (window points).
    pub center: egui::Pos2,
    /// Centroid movement since the previous computation.
    pub translation: egui::Vec2,
    /// Spread ratio: average distance from the centroid now divided by the previous spread
    /// (> 1 pinches out). 1.0 on a finger-count change or the first frame.
    pub zoom: f32,
    /// Signed screen angle change in radians (positive clockwise, y down). 0 on a finger-count
    /// change or the first frame.
    pub rotation: f32,
    /// Number of fingers currently down.
    pub fingers: usize,
    pub phase: TouchGesturePhase,
}

type ContactKey = (u64, u64);

#[derive(Clone, Copy, Debug)]
struct ViewEntry {
    view: TouchView,
    rect: Rect,
    layer: LayerId,
}

#[derive(Clone, Copy, Debug)]
enum SegmentKind {
    Touch(ContactKey),
    Tablet,
    Mouse,
}

#[derive(Clone, Debug)]
struct ActiveGesture {
    view: TouchView,
    /// Contact positions at the last computation / baseline reset, sorted by key.
    prev: Vec<(ContactKey, Pos2)>,
    /// Centroid of the contacts at the last computation.
    last_center: Pos2,
}

#[derive(Clone, Copy, Debug)]
struct FrameGesture {
    phase: Option<TouchGesturePhase>,
    translation: Vec2,
    zoom: f32,
    rotation: f32,
    center: Pos2,
    fingers: usize,
}

impl Default for FrameGesture {
    fn default() -> Self {
        Self {
            phase: None,
            translation: Vec2::ZERO,
            zoom: 1.0,
            rotation: 0.0,
            center: Pos2::ZERO,
            fingers: 0,
        }
    }
}

pub struct TouchInput {
    /// Views registered for the previous frame (the ones used for hit-testing this frame).
    views: Vec<ViewEntry>,
    /// Views registered so far in this frame.
    next_views: Vec<ViewEntry>,
    /// Active non-tablet touch contacts: latest position.
    contacts: HashMap<ContactKey, Pos2>,
    /// Contact keys in the order they went down.
    order: Vec<ContactKey>,
    /// Target view of the first contact of the current contact sequence.
    sequence_view: Option<TouchView>,
    /// Active multi-finger gesture (contacts >= 2 over a view).
    gesture: Option<ActiveGesture>,
    /// View whose gesture lock is active until all its fingers lift.
    lock_view: Option<TouchView>,
    /// Last known gesture center while a lock lingers after the gesture ended.
    lock_last_center: Pos2,
    /// This frame's accumulating report per view (View3d = 0, View2d = 1).
    frames: [FrameGesture; 2],
    /// Finalized output for this frame.
    output: [Option<TouchGesture>; 2],
    /// Settings > General > Touch-friendly controls: a single finger in the 2D view pans it
    /// instead of painting or using the active tool (the pen still paints).
    touch_friendly: bool,
    /// The pointer is currently driven by a touchscreen contact (not a mouse or tablet pen).
    pointer_is_touch: bool,
    /// Primary button state as seen by egui (only events actually passed/synthesized count).
    primary_down: bool,
    /// The primary press currently down came from a touchscreen touch.
    touch_primary_down: bool,
    /// Contact that pressed the current touch primary pointer.
    primary_touch: Option<ContactKey>,
    /// Last known pointer position of the touch primary press.
    primary_pos: Pos2,
    /// Pointer cleanup events produced by [`TouchInput::reset`], emitted by the next fix.
    pending_cleanup: Vec<Event>,
}

impl Default for TouchInput {
    fn default() -> Self {
        Self {
            views: Vec::new(),
            next_views: Vec::new(),
            contacts: HashMap::new(),
            order: Vec::new(),
            sequence_view: None,
            gesture: None,
            lock_view: None,
            lock_last_center: Pos2::ZERO,
            frames: [FrameGesture::default(), FrameGesture::default()],
            output: [None, None],
            touch_friendly: false,
            pointer_is_touch: false,
            primary_down: false,
            touch_primary_down: false,
            primary_touch: None,
            primary_pos: Pos2::ZERO,
            pending_cleanup: Vec::new(),
        }
    }
}

const EPS_POS: f32 = 1e-4;

fn view_index(view: TouchView) -> usize {
    match view {
        TouchView::View3d => 0,
        TouchView::View2d => 1,
    }
}

fn view_from_index(index: usize) -> TouchView {
    if index == 0 { TouchView::View3d } else { TouchView::View2d }
}

fn view_name(view: TouchView) -> &'static str {
    match view {
        TouchView::View3d => "3d",
        TouchView::View2d => "2d",
    }
}

fn primary_release_event(pos: Pos2) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }
}

fn centroid(points: &[(ContactKey, Pos2)]) -> Option<Pos2> {
    if points.is_empty() {
        return None;
    }
    let mut sum = Vec2::ZERO;
    for (_, p) in points {
        sum += p.to_vec2();
    }
    Some(Pos2::new(sum.x / points.len() as f32, sum.y / points.len() as f32))
}

fn spread(points: &[(ContactKey, Pos2)], center: Pos2) -> f32 {
    if points.is_empty() {
        return 0.0;
    }
    let c = center.to_vec2();
    let total: f32 = points.iter().map(|(_, p)| (p.to_vec2() - c).length()).sum();
    total / points.len() as f32
}

/// Angle change between two corresponding contact sets, as a circular average of each
/// contact's angular movement around the centroid. Falls back to the two-finger angle when no
/// contact is far enough from the centroid.
fn rotation_step(prev: &[(ContactKey, Pos2)], prev_center: Pos2, cur: &[(ContactKey, Pos2)], cur_center: Pos2) -> f32 {
    let mut sin_sum = 0.0f64;
    let mut cos_sum = 0.0f64;
    let mut used = 0usize;
    for &(key, p) in prev {
        let Some(&(_, c)) = cur.iter().find(|(k, _)| *k == key) else { continue };
        let pv = p - prev_center;
        let cv = c - cur_center;
        if pv.length_sq() > EPS_POS * EPS_POS && cv.length_sq() > EPS_POS * EPS_POS {
            let a0 = (pv.y as f64).atan2(pv.x as f64);
            let a1 = (cv.y as f64).atan2(cv.x as f64);
            let d = a1 - a0;
            sin_sum += d.sin();
            cos_sum += d.cos();
            used += 1;
        }
    }
    if used > 0 && sin_sum * sin_sum + cos_sum * cos_sum > 1e-12 {
        return sin_sum.atan2(cos_sum) as f32;
    }
    let mut pairs = Vec::new();
    for &(key, p) in prev {
        if let Some(&(_, c)) = cur.iter().find(|(k, _)| *k == key) {
            pairs.push((p, c));
            if pairs.len() == 2 {
                break;
            }
        }
    }
    if pairs.len() == 2 {
        let a0 = ((pairs[1].0.y - pairs[0].0.y) as f64).atan2((pairs[1].0.x - pairs[0].0.x) as f64);
        let a1 = ((pairs[1].1.y - pairs[0].1.y) as f64).atan2((pairs[1].1.x - pairs[0].1.x) as f64);
        let d = a1 - a0;
        return d.sin().atan2(d.cos()) as f32;
    }
    0.0
}

fn compute_step(prev: &[(ContactKey, Pos2)], cur: &[(ContactKey, Pos2)]) -> (Vec2, f32, f32) {
    let (Some(pc), Some(cc)) = (centroid(prev), centroid(cur)) else {
        return (Vec2::ZERO, 1.0, 0.0);
    };
    let translation = cc - pc;
    let prev_spread = spread(prev, pc);
    let cur_spread = spread(cur, cc);
    let zoom = if prev_spread > EPS_POS && prev_spread.is_finite() && cur_spread.is_finite() {
        cur_spread / prev_spread
    } else {
        1.0
    };
    let rotation = rotation_step(prev, pc, cur, cc);
    (translation, zoom, rotation)
}

fn touch_parts(event: &Event) -> Option<(egui::TouchDeviceId, egui::TouchId, TouchPhase, Pos2)> {
    match event {
        Event::Touch { device_id, id, phase, pos, .. } => Some((*device_id, *id, *phase, *pos)),
        _ => None,
    }
}

fn input_log_enabled() -> bool {
    crate::pen_input::input_log_enabled()
}

fn log_gesture(view: TouchView, g: &TouchGesture) {
    if !input_log_enabled() || !matches!(g.phase, TouchGesturePhase::Began | TouchGesturePhase::Ended | TouchGesturePhase::Cancelled) {
        return;
    }
    log::info!(
        target: "subcraft::input",
        "touch gesture {:?} view={} fingers={} center=({:.1},{:.1}) delta=({:.1},{:.1}) zoom={:.3} rot={:.3}",
        g.phase, view_name(view), g.fingers, g.center.x, g.center.y,
        g.translation.x, g.translation.y, g.zoom, g.rotation,
    );
}

fn log_recovery(reason: &str, contacts: usize, gesture: bool, lock: bool) {
    if input_log_enabled() {
        log::info!(
            target: "subcraft::input",
            "touch recovery: {reason}; cleared {contacts} contact(s), gesture={gesture}, lock={lock}",
        );
    }
}

impl TouchInput {
    /// Start of a frame: the views registered during the last one become the ones that block,
    /// and last frame's gesture reports are cleared.
    pub fn begin_frame(&mut self) {
        self.views = std::mem::take(&mut self.next_views);
        self.output = [None, None];
        for frame in &mut self.frames {
            *frame = FrameGesture::default();
        }
    }

    /// A view drawn this frame keeps multi-finger gestures for itself next frame.
    pub fn add_view(&mut self, view: TouchView, rect: egui::Rect, layer: egui::LayerId) {
        self.next_views.push(ViewEntry { view, rect, layer });
    }

    /// Rewrite this frame's raw input events (see the module documentation).
    pub fn fix(&mut self, events: &mut Vec<Event>, layer_at: &dyn Fn(egui::Pos2) -> Option<egui::LayerId>) {
        self.output = [None, None];
        for frame in &mut self.frames {
            *frame = FrameGesture::default();
        }
        let input = std::mem::take(events);
        let mut out = Vec::with_capacity(input.len() + 8);
        if !self.pending_cleanup.is_empty() {
            out.extend(self.pending_cleanup.drain(..));
        }
        let mut i = 0;
        while i < input.len() {
            if matches!(&input[i], Event::Touch { .. }) {
                let touch = input[i].clone();
                let mut j = i + 1;
                while j < input.len()
                    && matches!(&input[j], Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone)
                {
                    j += 1;
                }
                let seg = &input[i + 1..j];
                let seg_has_release = seg.iter().any(|e| {
                    matches!(e, Event::PointerButton { button: PointerButton::Primary, pressed: false, .. })
                });
                let seg_has_gone = seg.iter().any(|e| matches!(e, Event::PointerGone));
                let seg_kind = touch_parts(&touch).map_or(SegmentKind::Mouse, |(device, id, _, _)| {
                    if device == crate::tablet::TABLET_DEVICE {
                        SegmentKind::Tablet
                    } else {
                        SegmentKind::Touch((device.0, id.0))
                    }
                });
                let suppress = self.handle_touch(&touch, seg_has_release, seg_has_gone, layer_at, &mut out);
                if !suppress {
                    for event in seg {
                        out.push(event.clone());
                        self.note_pointer_event(event, seg_kind);
                    }
                }
                i = j;
            } else if matches!(&input[i], Event::WindowFocused(false)) {
                let event = input[i].clone();
                out.push(event);
                self.on_focus_lost(&mut out);
                i += 1;
            } else {
                let event = input[i].clone();
                out.push(event.clone());
                self.note_pointer_event(&event, SegmentKind::Mouse);
                i += 1;
            }
        }
        *events = out;
        self.finalize_output();
    }

    /// This frame's gesture report for `view`, if a gesture changed in it this frame.
    pub fn gesture(&self, view: TouchView) -> Option<TouchGesture> {
        self.output[view_index(view)]
    }

    /// Set Settings > General > Touch-friendly controls (single-finger 2D panning).
    pub fn set_touch_friendly(&mut self, on: bool) {
        self.touch_friendly = on;
    }

    /// The pointer is currently driven by a touchscreen contact (not a mouse or tablet pen).
    pub fn pointer_is_touch(&self) -> bool {
        self.pointer_is_touch
    }

    /// A multi-finger gesture is currently active.
    pub fn gesture_active(&self) -> bool {
        self.gesture.is_some()
    }

    /// Clear all touch state, reporting a Cancelled gesture for a view that was mid-gesture.
    pub fn reset(&mut self) {
        let contacts = self.contacts.len();
        let had_lock = self.lock_view.is_some();
        let had_gesture = self.gesture.is_some();
        let release_pos = self
            .primary_touch
            .and_then(|key| self.contacts.get(&key).copied())
            .unwrap_or(self.primary_pos);
        let mut pending = Vec::new();
        if let Some(gesture) = self.gesture.take() {
            let center = gesture.last_center;
            let cancelled = TouchGesture {
                center,
                translation: Vec2::ZERO,
                zoom: 1.0,
                rotation: 0.0,
                fingers: 0,
                phase: TouchGesturePhase::Cancelled,
            };
            self.output[view_index(gesture.view)] = Some(cancelled);
            log_gesture(gesture.view, &cancelled);
        }
        if contacts > 0 || had_lock || had_gesture {
            log_recovery("reset", contacts, had_gesture, had_lock);
        }
        if self.primary_down && self.touch_primary_down {
            pending.push(primary_release_event(release_pos));
            self.primary_down = false;
            self.touch_primary_down = false;
            self.primary_touch = None;
            pending.push(Event::PointerGone);
        } else if had_lock {
            pending.push(Event::PointerGone);
        }
        self.contacts.clear();
        self.order.clear();
        self.sequence_view = None;
        self.lock_view = None;
        self.pointer_is_touch = false;
        for frame in &mut self.frames {
            *frame = FrameGesture::default();
        }
        self.pending_cleanup.extend(pending);
    }

    fn view_at(&self, pos: Pos2, layer_at: &dyn Fn(Pos2) -> Option<LayerId>) -> Option<TouchView> {
        let layer = layer_at(pos);
        self.views
            .iter()
            .rev()
            .find(|entry| entry.rect.contains(pos) && Some(entry.layer) == layer)
            .map(|entry| entry.view)
    }

    fn snapshot(&self) -> Vec<(ContactKey, Pos2)> {
        let mut points: Vec<_> = self.contacts.iter().map(|(key, pos)| (*key, *pos)).collect();
        points.sort_by_key(|(key, _)| *key);
        points
    }

    fn sync_last_center(&mut self, view: TouchView, center: Pos2) {
        self.lock_last_center = center;
        let frame = &mut self.frames[view_index(view)];
        frame.center = center;
        frame.fingers = self.contacts.len();
    }

    fn rebase_gesture(&mut self) {
        let Some(mut gesture) = self.gesture.take() else { return };
        let points = self.snapshot();
        gesture.prev = points;
        if let Some(center) = centroid(&gesture.prev) {
            gesture.last_center = center;
        }
        let view = gesture.view;
        let center = gesture.last_center;
        self.gesture = Some(gesture);
        self.sync_last_center(view, center);
        let frame = &mut self.frames[view_index(view)];
        if frame.phase != Some(TouchGesturePhase::Began) {
            frame.phase = Some(TouchGesturePhase::Changed);
        }
    }

    fn accumulate_move(&mut self) {
        let Some(mut gesture) = self.gesture.take() else { return };
        let points = self.snapshot();
        let same_contacts = points.len() == gesture.prev.len()
            && points.iter().zip(gesture.prev.iter()).all(|((a, _), (b, _))| a == b);
        let (translation, zoom, rotation) = if same_contacts {
            compute_step(&gesture.prev, &points)
        } else {
            (Vec2::ZERO, 1.0, 0.0)
        };
        let center = centroid(&points);
        gesture.prev = points;
        if let Some(center) = center {
            gesture.last_center = center;
        }
        let view = gesture.view;
        let fingers = gesture.prev.len();
        let center = gesture.last_center;
        self.gesture = Some(gesture);
        self.lock_last_center = center;
        let frame = &mut self.frames[view_index(view)];
        frame.translation += translation;
        if zoom.is_finite() {
            frame.zoom *= zoom;
        }
        frame.rotation += rotation;
        frame.fingers = fingers;
        frame.center = center;
        if frame.phase != Some(TouchGesturePhase::Began) {
            frame.phase = Some(TouchGesturePhase::Changed);
        }
    }

    fn cancel_active_gesture(&mut self) {
        let Some(gesture) = self.gesture.take() else { return };
        self.lock_last_center = gesture.last_center;
        let frame = &mut self.frames[view_index(gesture.view)];
        *frame = FrameGesture {
            phase: Some(TouchGesturePhase::Cancelled),
            translation: Vec2::ZERO,
            zoom: 1.0,
            rotation: 0.0,
            center: gesture.last_center,
            fingers: 0,
        };
    }

    fn release_for_gesture(&mut self, release_pos: Pos2, out: &mut Vec<Event>) {
        if self.primary_down && self.touch_primary_down {
            out.push(primary_release_event(release_pos));
            out.push(Event::PointerGone);
            self.primary_down = false;
            self.touch_primary_down = false;
            self.primary_touch = None;
        }
    }

    fn clear_touch_state(&mut self, cancel_active: bool, reason: Option<&str>) -> bool {
        let had_lock = self.lock_view.is_some();
        let had_gesture = self.gesture.is_some();
        let contacts = self.contacts.len();
        let lock_view = self.lock_view;
        if cancel_active {
            self.cancel_active_gesture();
        }
        if let Some(reason) = reason {
            if contacts > 0 || had_lock || had_gesture {
                log_recovery(reason, contacts, had_gesture, had_lock);
            }
        }
        self.contacts.clear();
        self.order.clear();
        self.sequence_view = None;
        self.lock_view = None;
        self.pointer_is_touch = false;
        if let Some(view) = lock_view {
            let frame = &mut self.frames[view_index(view)];
            if !had_gesture && frame.phase == Some(TouchGesturePhase::Ended) {
                frame.fingers = 0;
            }
        }
        had_lock
    }

    /// Emit the cleanup events after [`Self::clear_touch_state`]: release a stuck touch primary
    /// if it can still be pressed, and finish a gesture lock with PointerGone.
    fn emit_after_clear(
        &mut self,
        out: &mut Vec<Event>,
        had_lock: bool,
        suppress_segment: bool,
        seg_has_release: bool,
        seg_has_gone: bool,
        release_pos: Pos2,
    ) {
        let mut emitted_gone = false;
        if self.primary_down && self.touch_primary_down && (had_lock || suppress_segment || !seg_has_release) {
            out.push(primary_release_event(release_pos));
            self.primary_down = false;
            self.touch_primary_down = false;
            self.primary_touch = None;
            if had_lock || suppress_segment || !seg_has_gone {
                out.push(Event::PointerGone);
                emitted_gone = true;
            }
        }
        if had_lock && !emitted_gone {
            out.push(Event::PointerGone);
        }
    }

    fn handle_touch(
        &mut self,
        touch: &Event,
        seg_has_release: bool,
        seg_has_gone: bool,
        layer_at: &dyn Fn(Pos2) -> Option<LayerId>,
        out: &mut Vec<Event>,
    ) -> bool {
        let Some((device_id, id, phase, pos)) = touch_parts(touch) else {
            out.push(touch.clone());
            return false;
        };
        out.push(touch.clone());
        if device_id == crate::tablet::TABLET_DEVICE {
            return false;
        }
        let key = (device_id.0, id.0);
        let lock_before = self.lock_view;
        let release_pos = self
            .primary_touch
            .and_then(|key| self.contacts.get(&key).copied())
            .unwrap_or(self.primary_pos);
        match phase {
            TouchPhase::Start => self.handle_start(key, pos, lock_before, release_pos, seg_has_release, seg_has_gone, layer_at, out),
            TouchPhase::Move => self.handle_move(key, pos, lock_before),
            TouchPhase::End => self.handle_end(key, lock_before, release_pos, seg_has_release, seg_has_gone, out),
            TouchPhase::Cancel => self.handle_cancel(lock_before, release_pos, seg_has_release, seg_has_gone, out),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_start(
        &mut self,
        key: ContactKey,
        pos: Pos2,
        lock_before: Option<TouchView>,
        release_pos: Pos2,
        seg_has_release: bool,
        seg_has_gone: bool,
        layer_at: &dyn Fn(Pos2) -> Option<LayerId>,
        out: &mut Vec<Event>,
    ) -> bool {
        if self.contacts.contains_key(&key) {
            let had_lock = self.clear_touch_state(true, Some("reused touch id"));
            self.emit_after_clear(out, had_lock, false, seg_has_release, seg_has_gone, release_pos);
        }
        let target = self.view_at(pos, layer_at);
        if self.contacts.is_empty() {
            if self.lock_view.take().is_some() {
                log_recovery("stale lock on new contact", 0, false, true);
                self.pointer_is_touch = false;
            }
            self.sequence_view = target;
        }
        self.contacts.insert(key, pos);
        if !self.order.contains(&key) {
            self.order.push(key);
        }
        self.pointer_is_touch = true;
        let count = self.contacts.len();
        if count < 2 {
            let single_finger_navigation = target.filter(|view| {
                *view == TouchView::View3d || (self.touch_friendly && *view == TouchView::View2d)
            });
            if count == 1 && let Some(view) = single_finger_navigation {
                // A single finger in the 3D view always drives the camera, never the active
                // painting tool: the pencil is the painting tool there. With touch-friendly
                // controls it also pans the 2D view. Starting the gesture on contact makes the
                // whole drag a navigation move and keeps any pointer press from reaching the
                // tools or UI underneath.
                self.lock_view = Some(view);
                let points = self.snapshot();
                let center = centroid(&points).unwrap_or(pos);
                self.gesture = Some(ActiveGesture { view, prev: points, last_center: center });
                self.lock_last_center = center;
                self.frames[view_index(view)] = FrameGesture {
                    phase: Some(TouchGesturePhase::Began),
                    translation: Vec2::ZERO,
                    zoom: 1.0,
                    rotation: 0.0,
                    center,
                    fingers: 1,
                };
                self.release_for_gesture(release_pos, out);
                return true;
            }
            return false;
        }
        let mut suppress = lock_before.is_some();
        if self.gesture.is_none() {
            // A fresh gesture needs every current contact to start over the same view; a
            // finger resting on a panel or outside the viewport must not be folded into it.
            let bound = self.lock_view.or_else(|| {
                let first = self.sequence_view?;
                let all_in_view = self.snapshot().iter().all(|(_, p)| self.view_at(*p, layer_at) == Some(first));
                all_in_view.then_some(first)
            });
            if let Some(view) = bound {
                self.lock_view = Some(view);
                let points = self.snapshot();
                let center = centroid(&points).unwrap_or(pos);
                self.gesture = Some(ActiveGesture { view, prev: points, last_center: center });
                self.lock_last_center = center;
                self.frames[view_index(view)] = FrameGesture {
                    phase: Some(TouchGesturePhase::Began),
                    translation: Vec2::ZERO,
                    zoom: 1.0,
                    rotation: 0.0,
                    center,
                    fingers: count,
                };
                self.release_for_gesture(release_pos, out);
                suppress = true;
            }
        } else {
            self.rebase_gesture();
            suppress = true;
        }
        if self.lock_view.is_some() {
            suppress = true;
        }
        suppress
    }

    fn handle_move(&mut self, key: ContactKey, pos: Pos2, lock_before: Option<TouchView>) -> bool {
        if let Some(slot) = self.contacts.get_mut(&key) {
            *slot = pos;
            if self.primary_touch == Some(key) && self.primary_down {
                self.primary_pos = pos;
            }
            self.pointer_is_touch = true;
            if self.gesture.is_some() {
                self.accumulate_move();
            }
        }
        lock_before.is_some()
    }

    fn handle_end(
        &mut self,
        key: ContactKey,
        lock_before: Option<TouchView>,
        release_pos: Pos2,
        seg_has_release: bool,
        seg_has_gone: bool,
        out: &mut Vec<Event>,
    ) -> bool {
        let suppress = lock_before.is_some();
        if self.contacts.remove(&key).is_some() {
            self.order.retain(|k| *k != key);
            if self.gesture.is_some() {
                let remaining = self.contacts.len();
                if remaining >= 2 {
                    self.rebase_gesture();
                } else {
                    let gesture = self.gesture.take().expect("gesture was present");
                    let final_center = gesture.last_center;
                    self.lock_last_center = final_center;
                    let frame = &mut self.frames[view_index(gesture.view)];
                    frame.phase = Some(TouchGesturePhase::Ended);
                    frame.center = final_center;
                    frame.fingers = remaining;
                }
            }
            if self.contacts.is_empty() {
                let locked_view = self.lock_view.take();
                self.sequence_view = None;
                self.pointer_is_touch = false;
                if let Some(view) = locked_view {
                    let center = self.lock_last_center;
                    let frame = &mut self.frames[view_index(view)];
                    if frame.phase == Some(TouchGesturePhase::Ended) {
                        frame.fingers = 0;
                        frame.center = center;
                    }
                    if self.primary_down && self.touch_primary_down {
                        out.push(primary_release_event(release_pos));
                        self.primary_down = false;
                        self.touch_primary_down = false;
                        self.primary_touch = None;
                    }
                    out.push(Event::PointerGone);
                } else if self.primary_down && self.touch_primary_down && !seg_has_release {
                    out.push(primary_release_event(release_pos));
                    self.primary_down = false;
                    self.touch_primary_down = false;
                    self.primary_touch = None;
                    if !seg_has_gone {
                        out.push(Event::PointerGone);
                    }
                }
            } else {
                self.pointer_is_touch = true;
            }
            return suppress;
        }
        // An End for an id we never saw Start: possibly a lost Start or a mismatched id. Clear
        // stale contacts instead of leaving a gesture locked forever.
        let had_state = !self.contacts.is_empty() || self.gesture.is_some() || self.lock_view.is_some();
        if had_state {
            let had_lock = self.clear_touch_state(true, Some("mismatched touch end"));
            self.emit_after_clear(out, had_lock, suppress, seg_has_release, seg_has_gone, release_pos);
        }
        suppress
    }

    fn handle_cancel(
        &mut self,
        lock_before: Option<TouchView>,
        release_pos: Pos2,
        seg_has_release: bool,
        seg_has_gone: bool,
        out: &mut Vec<Event>,
    ) -> bool {
        let suppress = lock_before.is_some();
        let had_lock = self.clear_touch_state(true, None);
        self.emit_after_clear(out, had_lock, suppress, seg_has_release, seg_has_gone, release_pos);
        suppress
    }

    fn on_focus_lost(&mut self, out: &mut Vec<Event>) {
        let had_state = !self.contacts.is_empty() || self.gesture.is_some() || self.lock_view.is_some();
        self.pointer_is_touch = false;
        if !had_state {
            return;
        }
        let release_pos = self
            .primary_touch
            .and_then(|key| self.contacts.get(&key).copied())
            .unwrap_or(self.primary_pos);
        let had_lock = self.clear_touch_state(true, Some("window focus lost"));
        self.emit_after_clear(out, had_lock, true, false, false, release_pos);
    }

    fn note_pointer_event(&mut self, event: &Event, kind: SegmentKind) {
        match event {
            Event::PointerButton { pos, button: PointerButton::Primary, pressed, .. } => {
                if *pressed {
                    self.primary_down = true;
                    self.primary_pos = *pos;
                    match kind {
                        SegmentKind::Touch(key) => {
                            self.touch_primary_down = true;
                            self.primary_touch = Some(key);
                        }
                        SegmentKind::Tablet | SegmentKind::Mouse => {
                            self.touch_primary_down = false;
                            self.primary_touch = None;
                        }
                    }
                } else {
                    self.primary_down = false;
                    self.touch_primary_down = false;
                    self.primary_touch = None;
                }
                if matches!(kind, SegmentKind::Tablet | SegmentKind::Mouse) {
                    self.pointer_is_touch = false;
                }
            }
            Event::PointerMoved(pos) => {
                if let SegmentKind::Touch(key) = kind {
                    if self.primary_touch == Some(key) && self.primary_down {
                        self.primary_pos = *pos;
                    }
                } else {
                    self.pointer_is_touch = false;
                }
            }
            Event::PointerGone => {
                if matches!(kind, SegmentKind::Tablet | SegmentKind::Mouse) {
                    self.pointer_is_touch = false;
                }
            }
            _ => {}
        }
    }

    fn finalize_output(&mut self) {
        for index in 0..2 {
            self.output[index] = None;
            let frame = self.frames[index];
            let Some(phase) = frame.phase else { continue };
            let (translation, zoom, rotation) = match phase {
                TouchGesturePhase::Began | TouchGesturePhase::Cancelled => (Vec2::ZERO, 1.0, 0.0),
                TouchGesturePhase::Changed | TouchGesturePhase::Ended => (frame.translation, frame.zoom, frame.rotation),
            };
            let gesture = TouchGesture {
                center: frame.center,
                translation,
                zoom,
                rotation,
                fingers: frame.fingers,
                phase,
            };
            log_gesture(view_from_index(index), &gesture);
            self.output[index] = Some(gesture);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Id, Order, TouchDeviceId, TouchId, pos2, vec2};

    fn view_layer() -> LayerId {
        LayerId::new(Order::Background, Id::new("view"))
    }

    fn window_layer() -> LayerId {
        LayerId::new(Order::Middle, Id::new("window"))
    }

    fn view_rect() -> Rect {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 200.0))
    }

    fn touch_event(device: u64, id: u64, phase: TouchPhase, pos: Pos2) -> Event {
        Event::Touch { device_id: TouchDeviceId(device), id: TouchId(id), phase, pos, force: None }
    }

    fn touch(id: u64, phase: TouchPhase, pos: Pos2) -> Event {
        touch_event(0, id, phase, pos)
    }

    fn press(pos: Pos2) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }
    }

    fn release(pos: Pos2) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }
    }

    fn setup() -> TouchInput {
        let mut input = TouchInput::default();
        input.add_view(TouchView::View3d, view_rect(), view_layer());
        input.begin_frame();
        input
    }

    fn fix_on(input: &mut TouchInput, layer: LayerId, events: Vec<Event>) -> Vec<Event> {
        let mut events = events;
        input.fix(&mut events, &|_| Some(layer));
        events
    }

    fn fix(input: &mut TouchInput, events: Vec<Event>) -> Vec<Event> {
        fix_on(input, view_layer(), events)
    }

    fn frame_fix(input: &mut TouchInput, events: Vec<Event>) -> Vec<Event> {
        // A real frame draws the view again before the next raw_input_hook.
        input.add_view(TouchView::View3d, view_rect(), view_layer());
        input.begin_frame();
        fix(input, events)
    }

    #[test]
    fn single_touch_outside_the_view_passes_through_unchanged() {
        let mut input = setup();
        let start = vec![touch(1, TouchPhase::Start, pos2(250.0, 50.0)), Event::PointerMoved(pos2(250.0, 50.0)), press(pos2(250.0, 50.0))];
        assert_eq!(fix(&mut input, start.clone()), start);
        assert!(input.pointer_is_touch());
        assert!(input.gesture(TouchView::View3d).is_none());
        assert!(!input.gesture_active());
        let r#move = vec![touch(1, TouchPhase::Move, pos2(260.0, 55.0)), Event::PointerMoved(pos2(260.0, 55.0))];
        assert_eq!(frame_fix(&mut input, r#move.clone()), r#move);
        assert!(input.pointer_is_touch());
        let end = vec![touch(1, TouchPhase::End, pos2(260.0, 55.0)), release(pos2(260.0, 55.0)), Event::PointerGone];
        assert_eq!(frame_fix(&mut input, end.clone()), end);
        assert!(!input.pointer_is_touch());
        assert!(!input.gesture_active());
        assert!(input.gesture(TouchView::View3d).is_none());
    }

    #[test]
    fn single_touch_in_the_3d_view_orbits_and_never_presses_the_pointer() {
        let mut input = setup();
        let start = vec![touch(1, TouchPhase::Start, pos2(50.0, 50.0)), Event::PointerMoved(pos2(50.0, 50.0)), press(pos2(50.0, 50.0))];
        let out = fix(&mut input, start);
        assert!(out.iter().all(|e| matches!(e, Event::Touch { .. })), "a 3D finger never presses the pointer: {out:?}");
        let g = input.gesture(TouchView::View3d).expect("one finger begins a camera gesture");
        assert_eq!((g.phase, g.fingers), (TouchGesturePhase::Began, 1));
        assert_eq!(g.center, pos2(50.0, 50.0));
        assert!(input.gesture_active());
        assert!(input.pointer_is_touch());

        let r#move = vec![touch(1, TouchPhase::Move, pos2(60.0, 55.0)), Event::PointerMoved(pos2(60.0, 55.0))];
        let out = frame_fix(&mut input, r#move);
        assert!(out.iter().all(|e| matches!(e, Event::Touch { .. })), "movement is camera-only: {out:?}");
        let g = input.gesture(TouchView::View3d).unwrap();
        assert_eq!(g.phase, TouchGesturePhase::Changed);
        assert_eq!(g.fingers, 1);
        assert!((g.translation - vec2(10.0, 5.0)).length() < 1e-4);
        assert_eq!((g.zoom, g.rotation), (1.0, 0.0));

        let end = vec![touch(1, TouchPhase::End, pos2(60.0, 55.0)), release(pos2(60.0, 55.0)), Event::PointerGone];
        let out = frame_fix(&mut input, end);
        assert!(out.iter().all(|e| !matches!(e, Event::PointerButton { .. } | Event::PointerMoved(_))), "no pointer release leaks out: {out:?}");
        let g = input.gesture(TouchView::View3d).expect("the gesture ends");
        assert_eq!(g.phase, TouchGesturePhase::Ended);
        assert!(!input.gesture_active());
        assert!(!input.pointer_is_touch());
    }

    #[test]
    fn touch_outside_a_view_or_under_a_window_is_not_a_gesture() {
        let mut input = setup();
        let _ = fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(250.0, 50.0))]);
        // Outside the view rectangle: no gesture, no suppression.
        let moves = vec![
            touch(2, TouchPhase::Start, pos2(260.0, 50.0)),
            touch(1, TouchPhase::Move, pos2(255.0, 55.0)),
            touch(2, TouchPhase::Move, pos2(265.0, 55.0)),
        ];
        let out = frame_fix(&mut input, moves.clone());
        assert_eq!(out, moves);
        assert!(input.gesture(TouchView::View3d).is_none());
        assert!(!input.gesture_active());
        let _ = frame_fix(&mut input, vec![touch(1, TouchPhase::End, pos2(255.0, 55.0)), touch(2, TouchPhase::End, pos2(265.0, 55.0))]);

        // Inside the rectangle but covered by a floating window layer: not the view.
        let mut input = TouchInput::default();
        input.add_view(TouchView::View3d, view_rect(), view_layer());
        input.begin_frame();
        let _ = fix_on(&mut input, window_layer(), vec![touch(1, TouchPhase::Start, pos2(50.0, 50.0))]);
        let events = vec![
            touch(2, TouchPhase::Start, pos2(80.0, 50.0)),
            Event::PointerMoved(pos2(80.0, 50.0)),
        ];
        let out = fix_on(&mut input, window_layer(), events.clone());
        assert_eq!(out, events, "a window over the view must not start a view gesture");
        assert!(input.gesture(TouchView::View3d).is_none());
    }

    #[test]
    fn topmost_registered_view_wins() {
        let mut input = TouchInput::default();
        let rect = view_rect();
        let layer = view_layer();
        input.add_view(TouchView::View3d, rect, layer);
        input.add_view(TouchView::View2d, rect, layer);
        input.begin_frame();
        let _ = fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(40.0, 40.0))]);
        let _ = fix(
            &mut input,
            vec![
                touch(2, TouchPhase::Start, pos2(100.0, 40.0)),
                touch(1, TouchPhase::Move, pos2(35.0, 40.0)),
                touch(2, TouchPhase::Move, pos2(105.0, 40.0)),
            ],
        );
        assert!(input.gesture(TouchView::View2d).is_some());
        assert!(input.gesture(TouchView::View3d).is_none());
    }

    #[test]
    fn gesture_begins_changes_and_ends_with_accumulated_deltas() {
        let mut input = setup();
        let start = vec![
            touch(1, TouchPhase::Start, pos2(40.0, 100.0)),
            Event::PointerMoved(pos2(40.0, 100.0)),
            press(pos2(40.0, 100.0)),
            touch(2, TouchPhase::Start, pos2(60.0, 100.0)),
            Event::PointerMoved(pos2(60.0, 100.0)),
            press(pos2(60.0, 100.0)),
        ];
        let out = fix(&mut input, start);
        assert_eq!(out.len(), 2, "only the two Touch events pass: {out:?}");
        assert!(out.iter().all(|e| matches!(e, Event::Touch { .. })));

        let g = input.gesture(TouchView::View3d).expect("gesture began");
        assert_eq!(g.phase, TouchGesturePhase::Began);
        assert_eq!(g.fingers, 2);
        assert_eq!(g.center, pos2(50.0, 100.0));
        assert_eq!(g.translation, vec2(0.0, 0.0));
        assert_eq!(g.zoom, 1.0);
        assert_eq!(g.rotation, 0.0);
        assert!(input.gesture_active());

        // Two movement events in one frame accumulate total translation / zoom / rotation.
        let moved = frame_fix(
            &mut input,
            vec![
                touch(1, TouchPhase::Move, pos2(40.0, 100.0)),
                Event::PointerMoved(pos2(40.0, 100.0)),
                touch(2, TouchPhase::Move, pos2(80.0, 100.0)),
                Event::PointerMoved(pos2(80.0, 100.0)),
            ],
        );
        assert!(!moved.iter().any(|e| matches!(e, Event::PointerButton { .. } | Event::PointerMoved(_) | Event::PointerGone)), "gesture pointer events suppressed: {moved:?}");
        let g = input.gesture(TouchView::View3d).unwrap();
        assert_eq!(g.phase, TouchGesturePhase::Changed);
        assert_eq!(g.fingers, 2);
        assert_eq!(g.center, pos2(60.0, 100.0));
        assert_eq!(g.translation, vec2(10.0, 0.0));
        assert_eq!(g.zoom, 2.0, "spread doubled from 10 to 20");
        assert_eq!(g.rotation, 0.0);

        // Lifting one finger ends the gesture but keeps the lock on the remaining finger.
        let end = frame_fix(&mut input, vec![touch(1, TouchPhase::End, pos2(40.0, 100.0)), Event::PointerMoved(pos2(40.0, 100.0)), release(pos2(40.0, 100.0)), Event::PointerGone]);
        let g = input.gesture(TouchView::View3d).expect("gesture ended");
        assert_eq!(g.phase, TouchGesturePhase::Ended);
        assert_eq!(g.fingers, 1);
        assert!(!input.gesture_active());
        assert!(input.pointer_is_touch());
        assert!(!end.iter().any(|e| matches!(e, Event::PointerButton { .. } | Event::PointerMoved(_) | Event::PointerGone)));
        let _ = end;

        // Remaining finger moves: still suppressed, no fresh gesture report.
        let move_remaining = frame_fix(&mut input, vec![touch(2, TouchPhase::Move, pos2(90.0, 100.0)), Event::PointerMoved(pos2(90.0, 100.0))]);
        assert!(move_remaining.iter().all(|e| matches!(e, Event::Touch { .. })));
        assert!(input.gesture(TouchView::View3d).is_none());
        assert!(!input.gesture_active());

        // Last finger lifts: lock clears with a final PointerGone, still suppressed release.
        let last = frame_fix(&mut input, vec![touch(2, TouchPhase::End, pos2(90.0, 100.0)), release(pos2(90.0, 100.0)), Event::PointerGone]);
        assert_eq!(last.iter().filter(|e| matches!(e, Event::PointerGone)).count(), 1);
        assert!(!last.iter().any(|e| matches!(e, Event::PointerButton { .. })));
        assert!(input.gesture(TouchView::View3d).is_none());
        assert!(!input.pointer_is_touch());
    }

    #[test]
    fn pinch_zoom_pan_and_clockwise_rotation_math() {
        let mut input = setup();
        let _ = fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(100.0, 100.0))]);
        let _ = frame_fix(&mut input, vec![touch(2, TouchPhase::Start, pos2(120.0, 100.0))]);

        // Translate right/down by (5, 3).
        let _ = frame_fix(
            &mut input,
            vec![
                touch(1, TouchPhase::Move, pos2(105.0, 103.0)),
                touch(2, TouchPhase::Move, pos2(125.0, 103.0)),
            ],
        );
        let g = input.gesture(TouchView::View3d).unwrap();
        assert_eq!(g.phase, TouchGesturePhase::Changed);
        assert_eq!(g.center, pos2(115.0, 103.0));
        assert!((g.translation - vec2(5.0, 3.0)).length() < 1e-3);
        assert!((g.zoom - 1.0).abs() < 1e-3);
        assert!(g.rotation.abs() < 1e-3);

        // Rotate clockwise 90 degrees on screen (y down): horizontal pair becomes vertical down.
        // From positions (105,103),(125,103) with center (115,103), rotate to center (115,110) + vertical.
        let _ = frame_fix(
            &mut input,
            vec![
                touch(1, TouchPhase::Move, pos2(115.0, 100.0)),
                touch(2, TouchPhase::Move, pos2(115.0, 120.0)),
            ],
        );
        let g = input.gesture(TouchView::View3d).unwrap();
        assert!((g.rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-3, "clockwise is positive: {}", g.rotation);
        assert!((g.translation - vec2(0.0, 7.0)).length() < 1e-3);
        assert!((g.zoom - 1.0).abs() < 1e-3);

        // Counter-clockwise from vertical to horizontal-left-ish: negative rotation.
        let _ = frame_fix(&mut input, vec![touch(1, TouchPhase::Move, pos2(100.0, 110.0)), touch(2, TouchPhase::Move, pos2(130.0, 110.0))]);
        let g = input.gesture(TouchView::View3d).unwrap();
        assert!(g.rotation < -1.0, "counter-clockwise is negative: {}", g.rotation);
        assert!((g.zoom - 1.5).abs() < 1e-3, "spread grew from 10 to 15");

        // Pinch in: spread shrinks from 15 to 7.5 around the same center.
        let _ = frame_fix(&mut input, vec![touch(1, TouchPhase::Move, pos2(107.5, 110.5)), touch(2, TouchPhase::Move, pos2(122.5, 109.5))]);
        let g = input.gesture(TouchView::View3d).unwrap();
        assert!((g.zoom - 0.5).abs() < 1e-2, "zoom in (spread ratio 0.5): {}", g.zoom);
    }

    #[test]
    fn finger_count_change_resets_baselines_without_jump() {
        let mut input = setup();
        let _ = fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(100.0, 100.0))]);
        let _ = frame_fix(&mut input, vec![touch(2, TouchPhase::Start, pos2(120.0, 100.0))]);
        // Move, then add a third finger: centroid jumps from (110,100) to (110+...); no jump.
        let _ = frame_fix(&mut input, vec![touch(1, TouchPhase::Move, pos2(110.0, 100.0)), touch(2, TouchPhase::Move, pos2(130.0, 100.0))]);
        let _ = frame_fix(&mut input, vec![touch(3, TouchPhase::Start, pos2(300.0, 300.0))]);
        let g = input.gesture(TouchView::View3d).unwrap();
        assert_eq!(g.phase, TouchGesturePhase::Changed);
        assert_eq!(g.fingers, 3);
        assert_eq!(g.center, pos2(180.0, 500.0 / 3.0));
        assert_eq!(g.translation, vec2(0.0, 0.0));
        assert_eq!(g.zoom, 1.0);
        assert_eq!(g.rotation, 0.0);

        // Movement after adding the third finger is measured from the reset baseline.
        let _ = frame_fix(&mut input, vec![touch(3, TouchPhase::Move, pos2(300.0, 303.0))]);
        let g = input.gesture(TouchView::View3d).unwrap();
        assert!((g.translation - vec2(0.0, 1.0)).length() < 1e-4);
        assert_eq!(g.fingers, 3);

        // Removing the third finger back to two resets again, no centroid jump.
        let _ = frame_fix(&mut input, vec![touch(3, TouchPhase::End, pos2(300.0, 303.0))]);
        let g = input.gesture(TouchView::View3d).unwrap();
        assert_eq!(g.phase, TouchGesturePhase::Changed);
        assert_eq!(g.fingers, 2);
        assert_eq!(g.translation, vec2(0.0, 0.0));
        assert_eq!(g.zoom, 1.0);
        assert_eq!(g.rotation, 0.0);
    }

    #[test]
    fn cancel_and_window_focus_loss_cancel_the_gesture_and_unlock() {
        let mut input = setup();
        let _ = fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(40.0, 100.0))]);
        let _ = frame_fix(&mut input, vec![touch(2, TouchPhase::Start, pos2(60.0, 100.0))]);
        let out = frame_fix(&mut input, vec![touch(1, TouchPhase::Cancel, pos2(40.0, 100.0)), Event::PointerGone]);
        let g = input.gesture(TouchView::View3d).expect("cancelled report");
        assert_eq!(g.phase, TouchGesturePhase::Cancelled);
        assert_eq!(g.fingers, 0);
        assert!(out.iter().any(|e| matches!(e, Event::Touch { phase: TouchPhase::Cancel, .. })));
        assert!(out.iter().any(|e| matches!(e, Event::PointerGone)));
        assert!(!input.gesture_active());
        assert!(!input.pointer_is_touch());
        // A later touch works as a single 3D camera gesture again.
        let later = vec![touch(3, TouchPhase::Start, pos2(50.0, 50.0)), Event::PointerMoved(pos2(50.0, 50.0)), press(pos2(50.0, 50.0))];
        let out = frame_fix(&mut input, later);
        assert!(out.iter().all(|e| matches!(e, Event::Touch { .. })));
        let g = input.gesture(TouchView::View3d).expect("a later single touch starts a fresh gesture");
        assert_eq!((g.phase, g.fingers), (TouchGesturePhase::Began, 1));
        let _ = frame_fix(&mut input, vec![touch(3, TouchPhase::End, pos2(50.0, 50.0)), release(pos2(50.0, 50.0)), Event::PointerGone]);

        // Window focus loss during a gesture cancels and releases/unlocks.
        let _ = frame_fix(&mut input, vec![touch(4, TouchPhase::Start, pos2(80.0, 80.0)), Event::PointerMoved(pos2(80.0, 80.0)), press(pos2(80.0, 80.0))]);
        let _ = frame_fix(&mut input, vec![touch(5, TouchPhase::Start, pos2(100.0, 80.0))]);
        assert!(input.gesture_active());
        let out = frame_fix(&mut input, vec![Event::WindowFocused(false)]);
        let g = input.gesture(TouchView::View3d).expect("focus loss cancels gesture");
        assert_eq!(g.phase, TouchGesturePhase::Cancelled);
        assert!(out.contains(&Event::WindowFocused(false)));
        assert!(out.iter().any(|e| matches!(e, Event::PointerGone)));
        assert!(!input.gesture_active());
        assert!(!input.pointer_is_touch());
    }

    #[test]
    fn reset_cancels_and_clears_stale_contacts() {
        let mut input = setup();
        let _ = fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(40.0, 100.0))]);
        let _ = frame_fix(&mut input, vec![touch(2, TouchPhase::Start, pos2(60.0, 100.0))]);
        input.reset();
        let g = input.gesture(TouchView::View3d).expect("reset reports cancellation");
        assert_eq!(g.phase, TouchGesturePhase::Cancelled);
        assert!(!input.gesture_active());
        assert!(!input.pointer_is_touch());
        // Next fix emits the cleanup pointer events and starts clean.
        let out = frame_fix(&mut input, vec![touch(3, TouchPhase::Start, pos2(250.0, 20.0))]);
        assert!(out.iter().any(|e| matches!(e, Event::PointerGone)));
        assert_eq!(out.iter().filter(|e| matches!(e, Event::Touch { .. })).count(), 1);
        assert!(input.gesture(TouchView::View3d).is_none());
        let _ = frame_fix(&mut input, vec![touch(3, TouchPhase::End, pos2(250.0, 20.0))]);
    }

    #[test]
    fn lost_end_and_reused_ids_do_not_wedge_touch_state() {
        // Reused id: a Start for an id that never reported End clears the stale contact and
        // gesture, releasing the stuck pointer instead of keeping the lock forever.
        let mut input = setup();
        let _ = fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(40.0, 100.0)), Event::PointerMoved(pos2(40.0, 100.0)), press(pos2(40.0, 100.0))]);
        let _ = frame_fix(&mut input, vec![touch(2, TouchPhase::Start, pos2(60.0, 100.0))]);
        assert!(input.gesture_active());
        let out = frame_fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(70.0, 70.0))]);
        assert!(out.iter().any(|e| matches!(e, Event::PointerGone)));
        let g = input.gesture(TouchView::View3d).expect("the reused id starts a fresh single contact");
        assert_eq!((g.phase, g.fingers), (TouchGesturePhase::Began, 1));
        let out = frame_fix(&mut input, vec![touch(1, TouchPhase::Move, pos2(72.0, 72.0)), Event::PointerMoved(pos2(72.0, 72.0))]);
        assert!(out.iter().all(|e| matches!(e, Event::Touch { .. })));
        let _ = frame_fix(&mut input, vec![touch(1, TouchPhase::End, pos2(72.0, 72.0)), Event::PointerGone]);

        // Mismatched End clears stale contacts too.
        let mut input = setup();
        let _ = fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(40.0, 100.0))]);
        let _ = frame_fix(&mut input, vec![touch(2, TouchPhase::Start, pos2(60.0, 100.0))]);
        assert!(input.gesture_active());
        let out = frame_fix(&mut input, vec![touch(9, TouchPhase::End, pos2(30.0, 30.0))]);
        assert!(out.iter().any(|e| matches!(e, Event::Touch { phase: TouchPhase::End, .. })));
        assert!(out.iter().any(|e| matches!(e, Event::PointerGone)));
        assert!(!input.gesture_active());
        let out = frame_fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(50.0, 50.0))]);
        assert!(out.iter().all(|e| matches!(e, Event::Touch { .. })));
        assert!(input.gesture(TouchView::View3d).is_some());
        let _ = frame_fix(&mut input, vec![touch(1, TouchPhase::End, pos2(50.0, 50.0)), Event::PointerGone]);

        // Unknown Moves are ignored and cannot wedge state.
        let mut input = setup();
        let events = vec![touch(42, TouchPhase::Move, pos2(10.0, 10.0))];
        assert_eq!(frame_fix(&mut input, events.clone()), events);
        assert!(!input.gesture_active());
    }

    #[test]
    fn single_touch_end_with_missing_pointer_events_does_not_leave_primary_stuck() {
        let mut input = setup();
        let _ = fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(250.0, 40.0)), press(pos2(250.0, 40.0))]);
        let out = frame_fix(&mut input, vec![touch(1, TouchPhase::End, pos2(250.0, 40.0))]);
        assert!(out.iter().any(|e| matches!(e, Event::PointerButton { button: PointerButton::Primary, pressed: false, pos, .. } if *pos == pos2(250.0, 40.0))));
        assert!(out.iter().any(|e| matches!(e, Event::PointerGone)));
        assert_eq!(out.iter().filter(|e| matches!(e, Event::PointerButton { .. })).count(), 1);
    }

    #[test]
    fn tablet_device_is_ignored_and_force_some_touchscreens_count() {
        let mut input = setup();
        let tablet = |id, phase, pos| Event::Touch { device_id: crate::tablet::TABLET_DEVICE, id: TouchId(id), phase, pos, force: Some(0.7) };
        let events = vec![tablet(1, TouchPhase::Start, pos2(40.0, 100.0)), tablet(2, TouchPhase::Start, pos2(60.0, 100.0))];
        assert_eq!(fix(&mut input, events.clone()), events);
        assert!(input.gesture(TouchView::View3d).is_none());
        assert!(!input.gesture_active());
        assert!(!input.pointer_is_touch());

        // A touchscreen reporting force Some is still a normal touch contact.
        let mut input = setup();
        let force_touch = |id, phase, pos| Event::Touch { device_id: TouchDeviceId(7), id: TouchId(id), phase, pos, force: Some(0.4) };
        let _ = fix(&mut input, vec![force_touch(1, TouchPhase::Start, pos2(40.0, 100.0))]);
        let _ = frame_fix(&mut input, vec![force_touch(2, TouchPhase::Start, pos2(60.0, 100.0))]);
        let g = input.gesture(TouchView::View3d).expect("force Some touch continues the gesture");
        assert!(matches!(g.phase, TouchGesturePhase::Began | TouchGesturePhase::Changed));
        assert_eq!(g.fingers, 2);
    }

    #[test]
    fn multiple_devices_track_contacts_independently() {
        let mut input = setup();
        let _ = fix(&mut input, vec![touch_event(1, 1, TouchPhase::Start, pos2(40.0, 100.0))]);
        let _ = frame_fix(&mut input, vec![touch_event(2, 1, TouchPhase::Start, pos2(60.0, 100.0))]);
        let g = input.gesture(TouchView::View3d).expect("two devices two fingers");
        assert_eq!(g.fingers, 2);
        assert_eq!(g.center, pos2(50.0, 100.0));
        // Moving device 2's contact moves only that contact.
        let _ = frame_fix(&mut input, vec![touch_event(2, 1, TouchPhase::Move, pos2(80.0, 100.0))]);
        let g = input.gesture(TouchView::View3d).unwrap();
        assert_eq!(g.center, pos2(60.0, 100.0));
        assert!((g.translation - vec2(10.0, 0.0)).length() < 1e-4);
        assert!((g.zoom - 2.0).abs() < 1e-4);
        // Lifting one device's contact ends the gesture.
        let _ = frame_fix(&mut input, vec![touch_event(1, 1, TouchPhase::End, pos2(40.0, 100.0))]);
        let g = input.gesture(TouchView::View3d).unwrap();
        assert_eq!(g.phase, TouchGesturePhase::Ended);
    }

    #[test]
    fn views_registered_this_frame_block_starting_next_frame() {
        let mut input = TouchInput::default();
        input.add_view(TouchView::View3d, view_rect(), view_layer());
        // Not moved by begin_frame yet: this frame does not know the view.
        let events = vec![touch(1, TouchPhase::Start, pos2(40.0, 100.0)), touch(2, TouchPhase::Start, pos2(60.0, 100.0))];
        assert_eq!(fix(&mut input, events.clone()), events);
        assert!(input.gesture(TouchView::View3d).is_none());
        // begin_frame promotes it; a frame without add_view drops it again.
        input.begin_frame();
        let _ = fix(&mut input, vec![touch(1, TouchPhase::Cancel, pos2(40.0, 100.0))]);
        let _ = fix(&mut input, vec![touch(3, TouchPhase::Start, pos2(40.0, 100.0))]);
        let _ = fix(&mut input, vec![touch(4, TouchPhase::Start, pos2(60.0, 100.0))]);
        assert!(input.gesture(TouchView::View3d).is_some());
        input.begin_frame();
        let _ = fix(&mut input, vec![touch(3, TouchPhase::Cancel, pos2(40.0, 100.0))]);
        let _ = fix(&mut input, vec![touch(5, TouchPhase::Start, pos2(40.0, 100.0))]);
        let _ = fix(&mut input, vec![touch(6, TouchPhase::Start, pos2(60.0, 100.0))]);
        assert!(input.gesture(TouchView::View3d).is_none());
    }

    #[test]
    fn pointer_is_touch_follows_mouse_and_touch() {
        let mut input = setup();
        let _ = fix(&mut input, vec![Event::PointerMoved(pos2(10.0, 10.0))]);
        assert!(!input.pointer_is_touch());
        let _ = fix(&mut input, vec![touch(1, TouchPhase::Start, pos2(50.0, 50.0)), Event::PointerMoved(pos2(50.0, 50.0))]);
        assert!(input.pointer_is_touch());
        let _ = frame_fix(&mut input, vec![touch(1, TouchPhase::End, pos2(50.0, 50.0)), Event::PointerGone]);
        assert!(!input.pointer_is_touch());
        assert!(!input.gesture_active());
        let _ = frame_fix(&mut input, vec![Event::PointerMoved(pos2(12.0, 12.0))]);
        assert!(!input.pointer_is_touch());
    }
}
