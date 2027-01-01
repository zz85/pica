//! Small pictures of the open photo in every look.

use crate::{editing::Images, window::Pica};
use gpui::{AppContext as _, Context, RenderImage, Task};
use pica_edit::{Edit, Look, Pixels, looks};
use std::sync::Arc;

/// Longest side in pixels.
const SIZE: u32 = 200;

#[derive(Default)]
pub struct Previews {
    images: Images,
    /// What they were made from.
    of: Option<(u32, Edit)>,
    /// The looks they were made for, even if that didn't work.
    looks: Vec<looks::Preset>,
    making: Option<Task<()>>,
    /// How often they were made.
    #[cfg(feature = "shot")]
    pub rounds: u32,
}

impl Previews {
    /// Whether they're being made.
    #[cfg(feature = "shot")]
    pub fn is_busy(&self) -> bool {
        self.making.is_some()
    }

    /// A picture of a look, or of the photo without one.
    pub fn get(&self, look: &str) -> Option<Arc<RenderImage>> {
        self.images.get(look).cloned()
    }
}

impl Pica {
    /// Every look there is, with its kind. The user's own come last.
    pub fn all_looks(&self) -> Vec<(&'static str, looks::Preset)> {
        let own = self.library.looks().into_iter();
        let built_in = looks::film().iter().cloned();
        built_in.chain(own.map(|look| ("Mine", look))).collect()
    }

    /// Makes new previews if the photo or its edit is another one now. Only one
    /// set at a time, or they'd pile up while a slider is dragged.
    pub fn make_previews(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.current() else { return };
        if !self.stage.borrow().panel.is_on() {
            return;
        }
        let looks: Vec<_> = self.all_looks().into_iter().map(|look| look.1).collect();
        let without = Edit {
            look: None,
            ..self.editing.now.clone()
        };
        let of = Some((photo, without.clone()));
        let previews = &mut self.editing.previews;
        if previews.making.is_some() || previews.of == of && previews.looks == looks {
            return;
        }
        previews.of = of;
        previews.looks = looks.clone();
        let mut names = vec![String::new()];
        let mut edits = vec![without.clone()];
        for preset in looks {
            let look: Option<Look> = Some(preset.look(1.0));
            names.push(preset.name);
            edits.push(Edit {
                look,
                ..without.clone()
            });
        }
        let make = self.library.previewer();
        let work = cx.background_spawn(async move {
            let pictures = make(photo, &edits, SIZE)?;
            anyhow::Ok(
                names
                    .into_iter()
                    .zip(pictures.into_iter().map(image))
                    .collect(),
            )
        });
        previews.making = Some(cx.spawn(async move |this, cx| {
            let made: anyhow::Result<Images> = work.await;
            let _ = this.update(cx, |this, cx| {
                let previews = &mut this.editing.previews;
                previews.making = None;
                #[cfg(feature = "shot")]
                {
                    previews.rounds += 1;
                }
                // Without a picture there's still the name.
                let new = made.unwrap_or_default();
                for (_, old) in std::mem::replace(&mut previews.images, new) {
                    cx.drop_image(old, None);
                }
                // A lot may have happened since.
                this.make_previews(cx);
                cx.notify();
            });
        }));
    }
}

/// GPUI wants blue first.
pub fn image(mut pixels: Pixels) -> Arc<RenderImage> {
    for pixel in pixels.rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let picture = image::RgbaImage::from_raw(pixels.width, pixels.height, pixels.rgba);
    let picture = picture.expect("four bytes for every pixel");
    Arc::new(RenderImage::new(vec![image::Frame::new(picture)]))
}
