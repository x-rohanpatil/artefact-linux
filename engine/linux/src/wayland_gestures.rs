//! Native Wayland two-finger pinch-to-zoom via `zwp_pointer_gestures_v1`.
//!
//! `winit 0.30.13` only emits `WindowEvent::PinchGesture` on macOS/iOS, not Linux.
//! This module attaches to the existing `wl_display` handle on a **dedicated** `EventQueue`
//! so `winit` keeps reading the socket and dispatching its own events untouched, while a
//! lightweight non-blocking Slint timer dispatches pinch events on the main UI thread.
//!
//! On X11 or compositors without `zwp_pointer_gestures_v1`, attachment is a silent no-op.

use std::ffi::c_void;

use wayland_client::backend::Backend;
use wayland_client::protocol::{wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::pointer_gestures::zv1::client::{
    zwp_pointer_gesture_pinch_v1, zwp_pointer_gestures_v1,
};

#[derive(Clone, Copy, Debug)]
pub enum PinchEvent {
    Begin { fingers: u32 },
    Update { scale: f32 },
    End { cancelled: bool },
}

pub struct WaylandPinch {
    conn: Connection,
    queue: EventQueue<PinchState>,
    state: PinchState,
}

struct PinchState {
    seat: Option<wl_seat::WlSeat>,
    pointer: Option<wl_pointer::WlPointer>,
    gestures: Option<zwp_pointer_gestures_v1::ZwpPointerGesturesV1>,
    pinch: Option<zwp_pointer_gesture_pinch_v1::ZwpPointerGesturePinchV1>,
    window_surface: Option<*mut c_void>,
    active_on_window: bool,
    pending: Vec<PinchEvent>,
}

impl PinchState {
    fn try_bind_pinch(&mut self, qh: &QueueHandle<Self>) {
        if self.pinch.is_some() {
            return;
        }
        if let (Some(gestures), Some(pointer)) = (self.gestures.as_ref(), self.pointer.as_ref()) {
            self.pinch = Some(gestures.get_pinch_gesture(pointer, qh, ()));
        }
    }
}

impl WaylandPinch {
    /// Attach to a foreign `wl_display` pointer owned by `winit`.
    ///
    /// # Safety
    /// `wl_display` must be a valid live `wl_display*` that outlives the returned `WaylandPinch`,
    /// and `wl_surface` (when provided) must be the window's `wl_surface*`.
    pub unsafe fn from_raw_wayland(
        wl_display: *mut c_void,
        wl_surface: Option<*mut c_void>,
    ) -> Option<Self> {
        if wl_display.is_null() {
            return None;
        }
        let backend = unsafe { Backend::from_foreign_display(wl_display.cast()) };
        let conn = Connection::from_backend(backend);
        let queue = conn.new_event_queue::<PinchState>();
        let qh = queue.handle();
        let display = conn.display();
        let _registry = display.get_registry(&qh, ());
        let _ = conn.flush();

        Some(Self {
            conn,
            queue,
            state: PinchState {
                seat: None,
                pointer: None,
                gestures: None,
                pinch: None,
                window_surface: wl_surface,
                active_on_window: false,
                pending: Vec::new(),
            },
        })
    }

    /// Non-blockingly drain queued pinch events that `winit` has already read into our queue.
    pub fn poll(&mut self, out: &mut Vec<PinchEvent>) {
        let _ = self.conn.flush();
        if self.queue.dispatch_pending(&mut self.state).is_err() {
            return;
        }
        if !self.state.pending.is_empty() {
            out.append(&mut self.state.pending);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for PinchState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_seat" if state.seat.is_none() => {
                    let v = version.min(5).max(1);
                    let seat = registry.bind::<wl_seat::WlSeat, _, _>(name, v, qh, ());
                    state.seat = Some(seat);
                }
                "zwp_pointer_gestures_v1" if state.gestures.is_none() => {
                    let v = version.min(3).max(1);
                    let g = registry
                        .bind::<zwp_pointer_gestures_v1::ZwpPointerGesturesV1, _, _>(
                            name, v, qh, (),
                        );
                    state.gestures = Some(g);
                    state.try_bind_pinch(qh);
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for PinchState {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                let ptr = seat.get_pointer(qh, ());
                state.pointer = Some(ptr);
                state.try_bind_pinch(qh);
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for PinchState {
    fn event(
        _: &mut Self,
        _: &wl_pointer::WlPointer,
        _: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Pointer motion/button/scroll events are handled directly by winit/Slint.
    }
}

impl Dispatch<zwp_pointer_gestures_v1::ZwpPointerGesturesV1, ()> for PinchState {
    fn event(
        _: &mut Self,
        _: &zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
        _: zwp_pointer_gestures_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_pointer_gesture_pinch_v1::ZwpPointerGesturePinchV1, ()> for PinchState {
    fn event(
        state: &mut Self,
        _: &zwp_pointer_gesture_pinch_v1::ZwpPointerGesturePinchV1,
        event: zwp_pointer_gesture_pinch_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_pointer_gesture_pinch_v1::Event::Begin {
                surface, fingers, ..
            } => {
                let matches_window = match state.window_surface {
                    Some(expected) => surface.id().as_ptr().cast::<c_void>() == expected,
                    None => true,
                };
                if fingers == 2 && matches_window {
                    state.active_on_window = true;
                    state.pending.push(PinchEvent::Begin { fingers });
                } else {
                    state.active_on_window = false;
                }
            }
            zwp_pointer_gesture_pinch_v1::Event::Update { scale, .. } => {
                if state.active_on_window && scale.is_finite() && scale > 0.0 {
                    state.pending.push(PinchEvent::Update {
                        scale: scale as f32,
                    });
                }
            }
            zwp_pointer_gesture_pinch_v1::Event::End { cancelled, .. } => {
                if state.active_on_window {
                    state.active_on_window = false;
                    state.pending.push(PinchEvent::End {
                        cancelled: cancelled != 0,
                    });
                }
            }
            _ => {}
        }
    }
}
