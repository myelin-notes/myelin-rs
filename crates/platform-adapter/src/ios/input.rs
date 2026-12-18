//! UITouch and UIPress → gpui input and the pen stream. View coordinates are gpui's window
//! coordinates: the view is fullscreen at the window origin, and points are gpui `Pixels`.

use std::time::Duration;

use gpui::{
    Capslock, KeyDownEvent, KeyUpEvent, ModifiersChangedEvent, Pixels, PlatformInput, Point,
    TouchEvent, TouchId, TouchPhase, point, px,
};
use objc2::MainThreadMarker;
use objc2_core_foundation::CGPoint;
use objc2_ui_kit::{UIEvent, UIPress, UIPressPhase, UITouch, UITouchPhase, UITouchType};

use super::{
    convert::{
        ALPHA_SHIFT, azimuth, coalesced_phase, keystroke, modifier_key_flags, modifiers,
        normalized_force,
    },
    window::WindowState,
};
use crate::{
    pen::{self, PenSample},
    touch::{self, Route},
};

fn position(at: CGPoint) -> Point<Pixels> {
    point(px(at.x as f32), px(at.y as f32))
}

impl WindowState {
    pub(super) fn touch(&self, touch: &UITouch, event: Option<&UIEvent>) {
        let phase = match touch.phase() {
            UITouchPhase::Began => TouchPhase::Started,
            UITouchPhase::Moved => TouchPhase::Moved,
            UITouchPhase::Ended => TouchPhase::Ended,
            UITouchPhase::Cancelled => TouchPhase::Cancelled,
            _ => return,
        };
        let view = Some(&*self.view);
        let key = touch as *const UITouch as usize;
        let contact = if phase == TouchPhase::Started {
            let stylus = touch.r#type() == UITouchType::Pencil;
            let at = position(touch.preciseLocationInView(view));
            let route = touch::route(stylus, &self.hovered_hitboxes(at));
            self.contacts.borrow_mut().start(key, route)
        } else {
            let Some(contact) = self.contacts.borrow().get(key) else {
                return;
            };
            contact
        };
        if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.contacts.borrow_mut().end(key);
        }

        match contact.route {
            Route::Pen => return self.pen_samples(contact.id, phase, touch, event),
            Route::Touch => {
                return touch::TOUCHES.emit(TouchEvent {
                    id: contact.id,
                    phase,
                    position: position(touch.locationInView(view)),
                    predicted_position: None,
                    force: None,
                });
            }
            Route::Gpui => {}
        }
        let predicted = event
            .filter(|_| phase == TouchPhase::Moved)
            .and_then(|event| event.predictedTouchesForTouch(touch))
            .and_then(|touches| touches.lastObject());
        self.dispatch(PlatformInput::Touch(TouchEvent {
            id: contact.id,
            phase,
            position: position(touch.locationInView(view)),
            predicted_position: predicted.map(|touch| position(touch.locationInView(view))),
            force: normalized_force(touch.force(), touch.maximumPossibleForce()),
        }));
    }

    /// Every hardware sample of a captured pen contact: coalesced ones, then predicted ones.
    fn pen_samples(
        &self,
        id: TouchId,
        phase: TouchPhase,
        touch: &UITouch,
        event: Option<&UIEvent>,
    ) {
        let view = Some(&*self.view);
        let sample = |touch: &UITouch, phase, predicted| PenSample {
            id,
            phase,
            position: position(touch.preciseLocationInView(view)),
            // Pencil always reports force; full pressure if some stylus doesn't.
            pressure: normalized_force(touch.force(), touch.maximumPossibleForce())
                .unwrap_or(1.0),
            altitude: touch.altitudeAngle() as f32,
            azimuth: azimuth(touch.azimuthAngleInView(view)),
            eraser: false,
            predicted,
            timestamp: Duration::from_secs_f64(touch.timestamp()),
        };
        let coalesced = event
            .and_then(|event| event.coalescedTouchesForTouch(touch))
            .map(|touches| touches.to_vec())
            .filter(|touches| !touches.is_empty());
        match coalesced {
            Some(touches) => {
                for (index, touch) in touches.iter().enumerate() {
                    let phase = coalesced_phase(phase, index, touches.len());
                    pen::SAMPLES.emit(sample(touch, phase, false));
                }
            }
            None => pen::SAMPLES.emit(sample(touch, phase, false)),
        }
        if matches!(phase, TouchPhase::Started | TouchPhase::Moved)
            && let Some(predicted) =
                event.and_then(|event| event.predictedTouchesForTouch(touch))
        {
            for touch in predicted.to_vec() {
                pen::SAMPLES.emit(sample(&touch, TouchPhase::Moved, true));
            }
        }
    }

    pub(super) fn press(&self, press: &UIPress) -> bool {
        let down = match press.phase() {
            UIPressPhase::Began => true,
            UIPressPhase::Ended | UIPressPhase::Cancelled => false,
            _ => return false,
        };
        let Some(key) = press.key(MainThreadMarker::from(&*self.view)) else {
            return false;
        };
        let hid = key.keyCode().0;
        let reported = key.modifierFlags().0;
        let modifier_key = modifier_key_flags(hid, down, reported);
        let flags = modifier_key.unwrap_or(reported);
        self.modifiers.set(modifiers(flags));
        self.capslock.set(Capslock {
            on: flags & ALPHA_SHIFT != 0,
        });
        let input = if modifier_key.is_some() {
            PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                modifiers: self.modifiers.get(),
                capslock: self.capslock.get(),
            })
        } else {
            let keystroke = keystroke(
                hid,
                flags,
                &key.characters().to_string(),
                &key.charactersIgnoringModifiers().to_string(),
            );
            if down {
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke,
                    is_held: false,
                    prefer_character_input: false,
                })
            } else {
                PlatformInput::KeyUp(KeyUpEvent { keystroke })
            }
        };
        self.dispatch(input)
    }
}
