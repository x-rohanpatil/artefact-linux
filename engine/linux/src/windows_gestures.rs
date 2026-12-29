//! Native Windows pinch-to-zoom gesture tracking.
//!
//! Handles two input paths inside `winit`'s window event hook:
//! 1. Two-finger touchscreen pinch via `WindowEvent::Touch` (Windows sends `WM_TOUCH`
//!    because `winit` calls `RegisterTouchWindow`).
//! 2. `WindowEvent::PinchGesture` for any backend/driver that emits native pinch deltas.
//!
//! Windows Precision Touchpad two-finger pinch gestures are delivered by Windows as fine
//! `Ctrl + WM_MOUSEWHEEL` deltas, which flow through the smooth `on_viewer_zoom_at` handler.

use std::collections::HashMap;

use slint::winit_030::winit::event::{DeviceId, Touch, TouchPhase};

const MIN_PINCH_SPAN_PX: f32 = 8.0;

#[derive(Clone, Copy, Debug)]
pub enum PinchEvent {
    Begin { center_win: Option<(f32, f32)> },
    Update { scale: f32, center_win: Option<(f32, f32)> },
    End { cancelled: bool },
}

#[derive(Default)]
pub struct WindowsPinch {
    touches: HashMap<(DeviceId, u64), (f32, f32)>,
    touch_active: bool,
    touch_start_dist: f32,
    gesture_active: bool,
    gesture_scale: f32,
}

impl WindowsPinch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a `WindowEvent::Touch`. Returns `(event, prevent_default)`.
    /// When a two-finger pinch is active, `prevent_default` is `true` so Slint does not
    /// simultaneously start text selection or single-finger panning.
    pub fn on_touch(&mut self, touch: &Touch, scale_factor: f64) -> (Option<PinchEvent>, bool) {
        let logical = touch.location.to_logical::<f64>(scale_factor.max(0.5));
        let pos = (logical.x as f32, logical.y as f32);
        let key = (touch.device_id, touch.id);

        match touch.phase {
            TouchPhase::Started | TouchPhase::Moved => {
                self.touches.insert(key, pos);
                if self.touches.len() == 2 {
                    let Some((dist, mid)) = two_finger_metrics(&self.touches) else {
                        return (None, false);
                    };
                    if !self.touch_active {
                        if dist >= MIN_PINCH_SPAN_PX {
                            self.touch_active = true;
                            self.touch_start_dist = dist;
                            return (Some(PinchEvent::Begin { center_win: Some(mid) }), true);
                        }
                        return (None, true);
                    }
                    if self.touch_start_dist >= MIN_PINCH_SPAN_PX && dist.is_finite() && dist > 0.0 {
                        let scale = (dist / self.touch_start_dist).clamp(0.1, 10.0);
                        return (Some(PinchEvent::Update { scale, center_win: Some(mid) }), true);
                    }
                    (None, true)
                } else {
                    (None, self.touch_active)
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.touches.remove(&key);
                if self.touch_active && self.touches.len() < 2 {
                    self.touch_active = false;
                    self.touch_start_dist = 0.0;
                    let cancelled = matches!(touch.phase, TouchPhase::Cancelled);
                    return (Some(PinchEvent::End { cancelled }), true);
                }
                (None, false)
            }
        }
    }

    /// Feed a `WindowEvent::PinchGesture` delta (if emitted by the active backend/driver).
    pub fn on_pinch_gesture(&mut self, delta: f64, phase: TouchPhase) -> Option<PinchEvent> {
        let step = (1.0 + delta as f32).max(0.01);
        match phase {
            TouchPhase::Started => {
                self.gesture_active = true;
                self.gesture_scale = step.clamp(0.1, 10.0);
                Some(PinchEvent::Begin { center_win: None })
            }
            TouchPhase::Moved => {
                if !self.gesture_active {
                    return None;
                }
                if delta.is_finite() {
                    self.gesture_scale = (self.gesture_scale * step).clamp(0.1, 10.0);
                }
                Some(PinchEvent::Update { scale: self.gesture_scale, center_win: None })
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if !self.gesture_active {
                    return None;
                }
                self.gesture_active = false;
                self.gesture_scale = 1.0;
                Some(PinchEvent::End { cancelled: matches!(phase, TouchPhase::Cancelled) })
            }
        }
    }
}

fn two_finger_metrics(touches: &HashMap<(DeviceId, u64), (f32, f32)>) -> Option<(f32, (f32, f32))> {
    let mut it = touches.values();
    let &(x0, y0) = it.next()?;
    let &(x1, y1) = it.next()?;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let dist = dx.hypot(dy);
    let mid = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    Some((dist, mid))
}
