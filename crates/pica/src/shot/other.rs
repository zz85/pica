//! Linux and Windows draw nothing for a window that's nowhere. So it's on a screen, which
//! should be one that nobody looks at, such as that of Xvfb.

use super::Deed;
use anyhow::Result;
use gpui::{
    AsyncWindowContext, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, PlatformInput, Point, Window,
};
use image::RgbaImage;

pub fn hide(_: &Window) {}

/// Everything but the photos.
#[cfg(windows)]
pub async fn interface(cx: &mut AsyncWindowContext) -> Result<RgbaImage> {
    cx.update(|window, _| window.render_to_image())?
}

/// Everything but the photos, from the next frame that's drawn to the window.
#[cfg(target_os = "linux")]
pub async fn interface(cx: &mut AsyncWindowContext) -> Result<RgbaImage> {
    use anyhow::Context as _;
    use gpui_renderer_wgpu::backdrop;
    use std::time::Duration;
    let interface = backdrop::ask_for_interface();
    for _ in 0..500 {
        cx.update(|window, _| window.refresh())?;
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
        if let Ok(texture) = interface.try_recv() {
            let shared = backdrop::context().context("no graphics card")?;
            return crate::stage::read(&shared.device, &shared.queue, &texture);
        }
    }
    anyhow::bail!("the window was never drawn")
}

/// Presses, drags and releases the left button.
pub struct Mouse {
    /// Keys.
    held: Modifiers,
}

impl Mouse {
    pub fn new(_: &Window, held: Modifiers) -> Result<Self> {
        Ok(Self { held })
    }

    pub fn send(
        &self,
        deed: Deed,
        at: Point<Pixels>,
        clicks: usize,
        cx: &mut AsyncWindowContext,
    ) -> Result<()> {
        let (button, modifiers) = (MouseButton::Left, self.held);
        let input = match deed {
            Deed::Press => PlatformInput::MouseDown(MouseDownEvent {
                button,
                position: at,
                modifiers,
                click_count: clicks,
                first_mouse: false,
            }),
            Deed::Drag => PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: Some(button),
                modifiers,
            }),
            Deed::LetGo => PlatformInput::MouseUp(MouseUpEvent {
                button,
                position: at,
                modifiers,
                click_count: clicks,
            }),
        };
        cx.update(|window, cx| window.dispatch_event(input, cx))?;
        Ok(())
    }
}
