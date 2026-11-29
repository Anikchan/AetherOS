//! Pointer routing into the Slint scene (P3-T02 → P4).
//!
//! The layer host is one Slint scene split across five surfaces, so a
//! `wl_pointer` event arrives in the coordinates of *one* surface while Slint
//! works in the coordinates of the whole composed window. This module is that
//! translation plus the dispatch: `surface-local + the surface's placement =
//! window position`, then `PointerMoved` / `PointerPressed` / `PointerReleased`
//! / `PointerExited` into the window. Because the handlers behind those events
//! are the ones the design system already wires (`clicked` on the dock tiles,
//! the tray buttons, the launcher rows), a click over the socket reaches the
//! same code a click in the composed desktop does.
//!
//! [`crate::wayland`] feeds the events it reads off `wl_pointer` into
//! [`PointerRouter::route`]; `shell/tests/pointer_click.rs` drives the same
//! function with a synthetic dock click, so the host and the test share one
//! path. The compositor's headless hook (`AETHER_COMPOSITOR_INJECT_POINTER`)
//! replays a single action per run — one motion, optionally with a click — so
//! the motion-then-press-then-release sequence is covered here at the router
//! boundary, where [`PointerGesture`] decides it.

use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition};

use crate::ShellRoot;

/// Linux input event button codes (`BTN_LEFT`, `BTN_RIGHT`, `BTN_MIDDLE`).
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;

/// One pointer event, in the terms the host reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerKind {
    /// The pointer entered the surface (no button).
    Enter,
    /// Movement inside the surface (no button).
    Motion,
    /// A button was pressed (`BTN_*`).
    Press(u32),
    /// A button was released (`BTN_*`).
    Release(u32),
    /// The pointer left the surface.
    Leave,
}

/// One pointer event addressed to a shell surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerEvent {
    /// Layer-surface namespace the event arrived on.
    pub surface: &'static str,
    /// Surface-local logical position.
    pub local: (f64, f64),
    /// Where that surface sits in the composed window (logical pixels).
    pub placement: (i32, i32),
    pub kind: PointerKind,
}

impl PointerEvent {
    /// Position in the composed window Slint lays out.
    pub fn window(&self) -> (f64, f64) {
        (
            self.placement.0 as f64 + self.local.0,
            self.placement.1 as f64 + self.local.1,
        )
    }

    /// `AETHER_SHELL_POINTER: surface=<ns> x=<n> y=<n> button=<n|none>` plus
    /// the press/release state and the window position.
    pub fn line(&self) -> String {
        let (button, state) = match self.kind {
            PointerKind::Enter => ("none".to_string(), "enter"),
            PointerKind::Motion => ("none".to_string(), "motion"),
            PointerKind::Press(button) => (button.to_string(), "press"),
            PointerKind::Release(button) => (button.to_string(), "release"),
            PointerKind::Leave => ("none".to_string(), "leave"),
        };
        let (x, y) = self.window();
        format!(
            "AETHER_SHELL_POINTER: surface={} x={} y={} button={button} state={state} window={},{}",
            self.surface, self.local.0 as i32, self.local.1 as i32, x as i32, y as i32
        )
    }
}

/// Slint's button for a `wl_pointer.button` value.
///
/// The protocol carries the Linux input button code (`BTN_LEFT` = 0x110 = 272),
/// but test hooks and some tools pass the X11/evdev-injection convention `1` =
/// left, `2` = middle, `3` = right, so both spellings are accepted.
pub fn slint_button(button: u32) -> PointerEventButton {
    match button {
        BTN_RIGHT | 3 => PointerEventButton::Right,
        BTN_MIDDLE | 2 => PointerEventButton::Middle,
        _ => PointerEventButton::Left,
    }
}

/// Movement (in window logical pixels) beyond which a press becomes a drag.
///
/// A press that travels further than this no longer activates on release: it
/// is a click-and-move, not a click. 4 px leaves room for hand jitter.
pub const DRAG_THRESHOLD: f64 = 4.0;

/// What [`PointerGesture`] decides for one event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerDecision {
    /// Forward as a hover move (`PointerMoved`).
    Hover,
    /// Forward the press.
    Press,
    /// Forward the release; Slint's own hit test decides whether it clicks.
    Release,
    /// Drop the in-flight press without activating: the router sends one
    /// `PointerExited` so the scene clears its pressed/hover state.
    Cancel,
    /// The pointer left the surface: `PointerExited` and clear hover.
    Leave,
    /// Nothing to forward (a release with no press, or repeated cancels).
    Ignore,
}

/// A press the gesture is still tracking.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PressState {
    surface: &'static str,
    origin: (f64, f64),
    button: u32,
}

/// Pure pointer state machine: hover, press, drag threshold and release.
///
/// Kept free of Slint so `/tests` can assert the decisions directly:
///
/// ```text
/// Idle   --enter/motion--> Hover
/// Hover  --press---------> Press   (surface + origin + button remembered)
/// Press  --motion ≤ 4 px-> Hover   (jitter inside the widget, click still valid)
/// Press  --motion > 4 px-> Cancel  (drag: the press is abandoned once)
/// Press  --release same--> Release (Slint still rejects an off-widget release)
/// Press  --release other-> Cancel  (released over another surface)
/// Press  --leave---------> Leave   (gone: no click on a later release)
/// Cancel --release-------> Ignore  (a drag never activates)
/// ```
#[derive(Debug, Default)]
pub struct PointerGesture {
    press: Option<PressState>,
    dragging: bool,
    cancelled: bool,
}

impl PointerGesture {
    pub fn new() -> PointerGesture {
        PointerGesture::default()
    }

    /// True while a press is in flight (for diagnostics and tests).
    pub fn pressed(&self) -> bool {
        self.press.is_some()
    }

    pub fn dragging(&self) -> bool {
        self.dragging
    }

    /// Consume one event and decide what the scene should receive.
    pub fn decide(&mut self, event: PointerEvent) -> PointerDecision {
        let (x, y) = event.window();
        match event.kind {
            PointerKind::Enter => {
                // A fresh surface: forget any press from the previous one.
                self.reset();
                PointerDecision::Hover
            }
            PointerKind::Motion => match self.press {
                Some(press) if !self.dragging => {
                    let dx = x - press.origin.0;
                    let dy = y - press.origin.1;
                    if dx * dx + dy * dy > DRAG_THRESHOLD * DRAG_THRESHOLD {
                        self.dragging = true;
                        self.cancelled = true;
                        return PointerDecision::Cancel;
                    }
                    PointerDecision::Hover
                }
                // Once cancelled the move is only hover again: the press is
                // already abandoned, so no second cancel is needed.
                _ => PointerDecision::Hover,
            },
            PointerKind::Press(button) => {
                self.press = Some(PressState {
                    surface: event.surface,
                    origin: (x, y),
                    button,
                });
                self.dragging = false;
                self.cancelled = false;
                PointerDecision::Press
            }
            PointerKind::Release(button) => {
                let Some(press) = self.press.take() else {
                    return PointerDecision::Ignore;
                };
                let was_drag = std::mem::replace(&mut self.dragging, false);
                let already_cancelled = std::mem::replace(&mut self.cancelled, false);
                let owned = press.surface == event.surface && press.button == button;
                // A release far from the press is a drag even when no motion
                // event arrived in between (a fast flick can skip one).
                let dx = x - press.origin.0;
                let dy = y - press.origin.1;
                let moved = dx * dx + dy * dy > DRAG_THRESHOLD * DRAG_THRESHOLD;
                if was_drag || moved {
                    // The threshold already sent the one cancel for this press.
                    return if already_cancelled {
                        PointerDecision::Ignore
                    } else {
                        PointerDecision::Cancel
                    };
                }
                if !owned {
                    return PointerDecision::Cancel;
                }
                PointerDecision::Release
            }
            PointerKind::Leave => {
                self.reset();
                PointerDecision::Leave
            }
        }
    }

    fn reset(&mut self) {
        self.press = None;
        self.dragging = false;
        self.cancelled = false;
    }
}

/// Routes pointer events into the composed Slint scene and remembers what the
/// pointer is over, so a release after leaving a widget does not click it.
#[derive(Debug, Default)]
pub struct PointerRouter {
    /// Surface the pointer is currently on, and its window position.
    last: Option<(&'static str, (f64, f64))>,
    /// Hover/press/drag decisions, unit-tested without a scene.
    gesture: PointerGesture,
}

impl PointerRouter {
    pub fn new() -> PointerRouter {
        PointerRouter::default()
    }

    /// Deliver one event to the scene; returns the marker line to publish.
    pub fn route(&mut self, ui: &ShellRoot, event: PointerEvent) -> String {
        let (x, y) = event.window();
        let position = LogicalPosition::new(x as f32, y as f32);
        let decision = self.gesture.decide(event);
        match decision {
            PointerDecision::Hover => {
                self.last = Some((event.surface, (x, y)));
                ui.window()
                    .dispatch_event(WindowEvent::PointerMoved { position });
            }
            PointerDecision::Press => {
                self.last = Some((event.surface, (x, y)));
                let PointerKind::Press(code) = event.kind else {
                    unreachable!("a Press decision comes from a press event");
                };
                ui.window().dispatch_event(WindowEvent::PointerPressed {
                    position,
                    button: slint_button(code),
                });
            }
            PointerDecision::Release => {
                self.last = Some((event.surface, (x, y)));
                let PointerKind::Release(code) = event.kind else {
                    unreachable!("a Release decision comes from a release event");
                };
                // Slint only treats it as a click when the release lands on the
                // widget that was pressed; moving away in between cancels it.
                ui.window().dispatch_event(WindowEvent::PointerReleased {
                    position,
                    button: slint_button(code),
                });
            }
            PointerDecision::Cancel => {
                // Drop the press without a release: `PointerExited` clears the
                // scene's hover/grab state, so no `clicked` fires.
                ui.window().dispatch_event(WindowEvent::PointerExited);
            }
            PointerDecision::Leave => {
                self.last = None;
                ui.window().dispatch_event(WindowEvent::PointerExited);
            }
            PointerDecision::Ignore => {}
        }
        event.line()
    }

    /// What the pointer is over, if anything (`AETHER_SHELL_POINTER_STATE`).
    pub fn current(&self) -> Option<(&'static str, (f64, f64))> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: PointerKind) -> PointerEvent {
        PointerEvent {
            surface: "aether-shell-dock",
            local: (261.0, 32.0),
            placement: (600, 1016),
            kind,
        }
    }

    #[test]
    fn surface_local_coordinates_become_window_coordinates() {
        // The dock sits at 600,1016 on a 1920x1080 output; a tile at 261,32 in
        // the surface is at 861,1048 in the composed window.
        let moved = event(PointerKind::Motion);
        assert_eq!(moved.window(), (861.0, 1048.0));
        assert_eq!(
            moved.line(),
            "AETHER_SHELL_POINTER: surface=aether-shell-dock x=261 y=32 button=none \
             state=motion window=861,1048"
        );
        assert_eq!(
            event(PointerKind::Press(BTN_LEFT)).line(),
            "AETHER_SHELL_POINTER: surface=aether-shell-dock x=261 y=32 button=272 \
             state=press window=861,1048"
        );
        assert!(event(PointerKind::Leave).line().starts_with(
            "AETHER_SHELL_POINTER: surface=aether-shell-dock x=261 y=32 button=none state=leave"
        ));
    }

    fn at(x: f64, y: f64, kind: PointerKind) -> PointerEvent {
        PointerEvent {
            surface: "aether-shell-dock",
            local: (x, y),
            placement: (0, 0),
            kind,
        }
    }

    #[test]
    fn a_clean_press_and_release_is_a_click() {
        let mut gesture = PointerGesture::new();
        assert_eq!(
            gesture.decide(at(20.0, 20.0, PointerKind::Enter)),
            PointerDecision::Hover
        );
        assert_eq!(
            gesture.decide(at(20.0, 20.0, PointerKind::Press(BTN_LEFT))),
            PointerDecision::Press
        );
        assert!(gesture.pressed());
        // Hand jitter inside the threshold is still the same click.
        assert_eq!(
            gesture.decide(at(22.0, 21.0, PointerKind::Motion)),
            PointerDecision::Hover
        );
        assert_eq!(
            gesture.decide(at(22.0, 21.0, PointerKind::Release(BTN_LEFT))),
            PointerDecision::Release
        );
        assert!(!gesture.pressed());
        assert!(!gesture.dragging());
    }

    #[test]
    fn movement_past_the_threshold_turns_the_press_into_a_drag() {
        let mut gesture = PointerGesture::new();
        gesture.decide(at(20.0, 20.0, PointerKind::Press(BTN_LEFT)));
        // 3-4-5 from the origin: just over 4 px.
        assert_eq!(
            gesture.decide(at(23.0, 24.0, PointerKind::Motion)),
            PointerDecision::Cancel
        );
        assert!(gesture.dragging());
        // Further motion while dragging is hover, not another cancel.
        assert_eq!(
            gesture.decide(at(60.0, 60.0, PointerKind::Motion)),
            PointerDecision::Hover
        );
        // The release of a drag never activates.
        assert_eq!(
            gesture.decide(at(60.0, 60.0, PointerKind::Release(BTN_LEFT))),
            PointerDecision::Ignore
        );
        assert!(!gesture.dragging());
    }

    #[test]
    fn a_fast_release_far_from_the_press_is_a_drag() {
        // No motion event between press and release: the distance alone makes
        // it a click-and-move, not a click.
        let mut gesture = PointerGesture::new();
        gesture.decide(at(20.0, 20.0, PointerKind::Press(BTN_LEFT)));
        assert_eq!(
            gesture.decide(at(40.0, 20.0, PointerKind::Release(BTN_LEFT))),
            PointerDecision::Cancel
        );
    }

    #[test]
    fn a_release_over_another_surface_does_not_click() {
        let mut gesture = PointerGesture::new();
        gesture.decide(at(20.0, 20.0, PointerKind::Press(BTN_LEFT)));
        let release = PointerEvent {
            surface: "aether-shell-launcher",
            ..at(20.0, 20.0, PointerKind::Release(BTN_LEFT))
        };
        assert_eq!(gesture.decide(release), PointerDecision::Cancel);
    }

    #[test]
    fn releasing_a_different_button_does_not_click() {
        let mut gesture = PointerGesture::new();
        gesture.decide(at(20.0, 20.0, PointerKind::Press(BTN_LEFT)));
        assert_eq!(
            gesture.decide(at(20.0, 20.0, PointerKind::Release(BTN_RIGHT))),
            PointerDecision::Cancel
        );
    }

    #[test]
    fn leave_abandons_the_press_and_late_events_are_ignored() {
        let mut gesture = PointerGesture::new();
        gesture.decide(at(20.0, 20.0, PointerKind::Enter));
        gesture.decide(at(20.0, 20.0, PointerKind::Press(BTN_LEFT)));
        assert_eq!(
            gesture.decide(at(20.0, 20.0, PointerKind::Leave)),
            PointerDecision::Leave
        );
        assert!(!gesture.pressed());
        // A stray release after the leave belongs to no press.
        assert_eq!(
            gesture.decide(at(20.0, 20.0, PointerKind::Release(BTN_LEFT))),
            PointerDecision::Ignore
        );
        // Motion without a press is plain hover.
        assert_eq!(
            gesture.decide(at(20.0, 20.0, PointerKind::Motion)),
            PointerDecision::Hover
        );
    }

    #[test]
    fn buttons_map_to_slint_buttons() {
        // Protocol codes (`BTN_*`) and the injected 1/2/3 convention agree.
        assert_eq!(slint_button(BTN_LEFT), PointerEventButton::Left);
        assert_eq!(slint_button(BTN_RIGHT), PointerEventButton::Right);
        assert_eq!(slint_button(BTN_MIDDLE), PointerEventButton::Middle);
        assert_eq!(slint_button(1), PointerEventButton::Left);
        assert_eq!(slint_button(2), PointerEventButton::Middle);
        assert_eq!(slint_button(3), PointerEventButton::Right);
        assert_eq!(slint_button(0x999), PointerEventButton::Left);
    }
}
