//! Uses the app by itself and reports how evenly frames arrived.

use crate::{
    slides::{Choice, Effect},
    wall::Kind,
    window::Pica,
};
use gpui::Context;
use pica_edit::Slider;
use pica_grid::Style;
use std::time::Instant;

const PHASES: [(&str, f64); 19] = [
    ("scrolling", 3.0),
    ("flicking", 3.0),
    ("zooming", 4.0),
    ("whole library", 3.0),
    ("gallery", 3.0),
    ("opening photos", 3.0),
    ("next photo", 3.0),
    ("dragging a slider", 4.0),
    ("changing the focus", 4.0),
    ("zooming a photo", 3.0),
    ("slideshow", 4.0),
    ("slideshow in 3D", 4.0),
    ("going around photos", 4.0),
    ("cover flow", 4.0),
    ("photo wall", 4.0),
    ("photo wall from afar", 4.0),
    ("3D wall", 4.0),
    ("flying along a wall", 4.0),
    ("every change", 20.0),
];
const WARM_UP: f64 = 1.0;

/// Takes the next step. Returns false when done.
pub fn step(started: Instant, pica: &mut Pica, cx: &mut Context<Pica>) -> bool {
    let elapsed = started.elapsed().as_secs_f64() - WARM_UP;
    let mut phase = None;
    let mut start = 0.0;
    for (name, seconds) in PHASES {
        if (start..start + seconds).contains(&elapsed) {
            phase = Some((name, elapsed - start));
        }
        start += seconds;
    }
    let Some((name, at)) = phase else {
        if elapsed < 0.0 {
            let camera = &mut pica.stage.borrow_mut().grid.camera;
            camera.jump_to(camera.count() / 3);
            return true;
        }
        report(started, &pica.stage.borrow().frames);
        return false;
    };
    match name {
        "opening photos" => {
            // Back and forth, twice a second.
            let open = pica.current().is_some();
            if at < 0.1 {
                pica.stage
                    .borrow_mut()
                    .grid
                    .camera
                    .set_style(Style::Squares);
                pica.stage.borrow_mut().grid.camera.set_level(6);
            } else if ((at / 0.5) as u32).is_multiple_of(2) != open {
                match open {
                    true => pica.close_photo(cx),
                    false => pica.open_selected(cx),
                }
            }
        }
        "next photo" => {
            if pica.current().is_none() {
                pica.open_selected(cx);
            } else if ((at * 120.0) as u32).is_multiple_of(12) {
                pica.turn_page(1, cx);
            }
        }
        "dragging a slider" => {
            if !pica.stage.borrow().panel.is_on() {
                pica.toggle_panel(cx);
            }
            let value = (at * 2.0).sin() as f32;
            pica.change(cx, |edit| {
                edit.adjust.set(Slider::EXPOSURE, value * 0.5);
                edit.adjust.set(Slider::CONTRAST, value);
                edit.adjust.set(Slider::CLARITY, value);
                edit.adjust.set(Slider::VIBRANCE, value);
            });
        }
        // Without the model, nothing is blurred.
        "changing the focus" => pica.change(cx, |edit| {
            *edit = Default::default();
            edit.adjust.set(Slider::BLUR, 1.0);
            edit.adjust.set(Slider::FOCUS, (at * 2.0).sin() as f32);
        }),
        "zooming a photo" => {
            pica.change(cx, |edit| *edit = Default::default());
            let mut stage = pica.stage.borrow_mut();
            let (width, height) = (stage.room.photo.width, stage.room.photo.height);
            if let Some(viewer) = &mut stage.viewer {
                let factor = if at < 1.5 { 1.015 } else { 1.0 / 1.015 };
                viewer.lens.zoom_by(factor, (width * 0.4, height * 0.6));
            }
        }
        "slideshow"
        | "slideshow in 3D"
        | "going around photos"
        | "cover flow"
        | "photo wall"
        | "3D wall"
        | "every change" => {
            let effect = match name {
                "slideshow" | "slideshow in 3D" => Effect::KenBurns,
                "going around photos" => Effect::Perspective,
                "cover flow" => Effect::CoverFlow,
                "photo wall" => Effect::Wall(Kind::High),
                "3D wall" => Effect::Wall(Kind::Long),
                _ => Effect::Surprise,
            };
            if !pica.is_showing() {
                pica.close_photo(cx);
                pica.play(cx);
            }
            if at < 0.1 {
                let choice = Choice {
                    effect,
                    // It's in the middle of a change almost half of the time.
                    seconds: 1.0,
                    shuffled: false,
                    // Without the model, it's flat.
                    deep: matches!(name, "slideshow in 3D" | "going around photos"),
                };
                pica.with_show(cx, |show| show.choose(choice));
            }
        }
        "photo wall from afar" => pica.with_show(cx, |show| {
            show.stand_back();
            show.look((0.5 + 0.5 * (2.0 * at).sin(), 0.5 + 0.5 * (3.0 * at).cos()));
            show.scroll((0.0, 0.006 * (1.3 * at).sin()));
        }),
        // Back and forth, as fast as somebody can swipe.
        "flying along a wall" => pica.with_show(cx, |show| {
            show.stand_back();
            show.look((0.5, 0.5));
            show.scroll((0.06 * (2.0 * at).sin(), 0.0));
        }),
        _ => {
            let camera = &mut pica.stage.borrow_mut().grid.camera;
            match name {
                "scrolling" => camera.scroll_by(-24.0),
                "flicking" => camera.scroll_by(-500.0),
                "gallery" => {
                    camera.set_style(Style::Rows);
                    camera.scroll_by(-60.0);
                }
                "zooming" => {
                    let direction = if at < 2.5 { -1.0 } else { 1.0 };
                    camera.zoom_by((direction * 0.02f64).exp(), 900.0, 600.0);
                }
                _ => {
                    camera.set_level(0);
                    camera.scroll_by(-300.0);
                }
            }
        }
    }
    true
}

fn report(started: Instant, frames: &[(Instant, f64)]) {
    let mut from = WARM_UP;
    for (name, seconds) in PHASES {
        let inside = |t: &Instant| {
            let at = (*t - started).as_secs_f64();
            // Leave out the first moments of a phase, when it changes view.
            at > from + 0.1 && at < from + seconds
        };
        let frames: Vec<_> = frames.iter().filter(|f| inside(&f.0)).collect();
        let mut gaps: Vec<f64> = frames
            .windows(2)
            .map(|w| (w[1].0 - w[0].0).as_secs_f64() * 1e3)
            .collect();
        let mut work: Vec<f64> = frames.iter().map(|f| f.1).collect();
        gaps.sort_by(f64::total_cmp);
        work.sort_by(f64::total_cmp);
        let count = gaps.len().max(1) as f64;
        let at = |v: &[f64], p: f64| {
            v.get((v.len().saturating_sub(1) as f64 * p) as usize)
                .copied()
                .unwrap_or(0.0)
        };
        let late = gaps.iter().filter(|&&gap| gap > 1.5 * at(&gaps, 0.5));
        println!(
            "{name:<18} {:>5.1} fps, {:>4.1}% of frames late, {:.0} ms the longest | drawing: {:.1} ms median, {:.1} 99th, {:.1} worst",
            1000.0 / (gaps.iter().sum::<f64>() / count),
            late.count() as f64 * 100.0 / count,
            at(&gaps, 1.0),
            at(&work, 0.5),
            at(&work, 0.99),
            at(&work, 1.0)
        );
        from += seconds;
    }
}
