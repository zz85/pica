//! A window of AppKit that's never on a screen.

use super::Deed;
use anyhow::{Context as _, Result, ensure};
use gpui::{AsyncWindowContext, Modifiers, Pixels, Point, Window};
use image::RgbaImage;
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView, NSWindow};
use objc2_foundation::{NSPoint, NSProcessInfo};
use std::cell::RefCell;

/// Nobody sees the window, and it never takes the focus.
pub fn hide(window: &Window) {
    if let Ok(window) = native(window) {
        // Should AppKit ever bring it up, it isn't in anyone's way.
        window.setAlphaValue(0.0);
        window.setIgnoresMouseEvents(true);
    }
}

/// Everything but the photos.
pub async fn interface(cx: &mut AsyncWindowContext) -> Result<RgbaImage> {
    cx.update(|window, _| {
        ensure!(!native(window)?.isVisible(), "the window was shown");
        window.render_to_image()
    })?
}

/// Presses, drags and releases like a real mouse: AppKit decides whether they're
/// for GPUI or for the view with the photos below it, and that view gets all of
/// them until the button is let go. A window does the same, but not while it's
/// hidden. This calls back into the app, so it can't be done while the app is
/// borrowed.
pub struct Mouse {
    window: Retained<NSWindow>,
    height: Pixels,
    /// Keys.
    held: NSEventModifierFlags,
    pressed: RefCell<Option<Retained<NSView>>>,
}

fn native(window: &Window) -> Result<Retained<NSWindow>> {
    crate::system::native(window).context("not a window of AppKit")
}

impl Mouse {
    pub fn new(window: &Window, held: Modifiers) -> Result<Self> {
        Ok(Self {
            window: native(window)?,
            height: window.viewport_size().height,
            held: match held.alt {
                true => NSEventModifierFlags::Option,
                false => NSEventModifierFlags::empty(),
            },
            pressed: RefCell::default(),
        })
    }

    pub fn send(
        &self,
        deed: Deed,
        at: Point<Pixels>,
        clicks: usize,
        _: &mut AsyncWindowContext,
    ) -> Result<()> {
        let kind = match deed {
            Deed::Press => NSEventType::LeftMouseDown,
            Deed::Drag => NSEventType::LeftMouseDragged,
            Deed::LetGo => NSEventType::LeftMouseUp,
        };
        // AppKit counts from the bottom.
        let place = NSPoint::new(at.x.into(), (self.height - at.y).into());
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            place,
            self.held,
            NSProcessInfo::processInfo().systemUptime(),
            self.window.windowNumber(),
            None,
            0,
            clicks as isize,
            1.0,
        );
        let event = event.context("not an event of the mouse")?;
        if deed == Deed::Press {
            let content = self.window.contentView();
            // SAFETY: the window is there, and so is what it's made of.
            let all = content.and_then(|content| unsafe { content.superview() });
            let hit = all.context("the window is empty")?.hitTest(place);
            self.pressed.replace(hit);
        }
        let view = self.pressed.borrow().clone();
        let view = view.context("nothing is there")?;
        match deed {
            Deed::Press => view.mouseDown(&event),
            Deed::Drag => view.mouseDragged(&event),
            Deed::LetGo => view.mouseUp(&event),
        }
        Ok(())
    }
}
