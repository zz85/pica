//! Develops small pictures on the GPU and looks at the pixels that come back.

use pica_edit::{
    Channel, Crop, Curve, Developer, Edit, Frame, Gpu, Histogrammer, Pixels, Place, Slider, Tilt,
    looks,
};
use std::sync::LazyLock;

static DEVELOPER: LazyLock<Developer> =
    LazyLock::new(|| Developer::new(&Gpu::new().unwrap(), wgpu::TextureFormat::Rgba8UnormSrgb));

fn develop_at(pixels: &Pixels, edit: &Edit, size: (u32, u32)) -> Pixels {
    let original = DEVELOPER.load(pixels).unwrap();
    DEVELOPER.develop(&original, edit, size).unwrap()
}

fn develop(pixels: &Pixels, edit: &Edit) -> Pixels {
    let size = edit.frame.size((pixels.width, pixels.height));
    develop_at(pixels, edit, size)
}

fn edit(changes: &[(Slider, f32)]) -> Edit {
    let mut edit = Edit::default();
    for &(slider, value) in changes {
        edit.adjust.set(slider, value);
    }
    edit
}

fn gray(width: u32) -> Pixels {
    Pixels::from_fn(width, 64, |x, _| [(x * 255 / (width - 1)) as u8; 3])
}

fn flat(color: [u8; 3]) -> Pixels {
    Pixels::from_fn(64, 64, |_, _| color)
}

/// The average color, so that dithering and grain don't matter.
fn mean(pixels: &Pixels) -> [f32; 3] {
    let count = (pixels.width * pixels.height) as f32;
    [0, 1, 2].map(|c| {
        pixels.rgba[c..]
            .iter()
            .step_by(4)
            .map(|&v| v as f32)
            .sum::<f32>()
            / count
    })
}

fn flat_with(color: [u8; 3], changes: &[(Slider, f32)]) -> [f32; 3] {
    mean(&develop(&flat(color), &edit(changes)))
}

fn noise(width: u32, height: u32) -> Pixels {
    Pixels::from_fn(width, height, |x, y| {
        let hash = (x * 7919 + y * 104_729).wrapping_mul(2_654_435_761);
        [hash as u8, (hash >> 8) as u8, (hash >> 16) as u8]
    })
}

#[test]
fn without_an_edit_every_pixel_stays_exactly_the_same() {
    let photo = noise(301, 207);
    assert_eq!(develop(&photo, &Edit::default()).rgba, photo.rgba);

    // Turning and mirroring move pixels but don't change them.
    let mut turned = Edit::default();
    turned.frame.turn_right();
    let result = develop(&photo, &turned);
    assert_eq!((result.width, result.height), (207, 301));
    for (x, y) in [(0, 0), (206, 0), (13, 250), (206, 300)] {
        assert_eq!(result.at(x, y), photo.at(y, 206 - x));
    }
    turned.frame.mirror();
    let result = develop(&photo, &turned);
    assert_eq!(result.at(13, 250), photo.at(250, 13));

    // So does a crop, when it falls between whole pixels.
    let cropped = Edit {
        frame: Frame {
            crop: Crop {
                x: (40.0 + 50.0) / 301.0,
                y: (30.0 + 25.0) / 207.0,
                width: 100.0 / 301.0,
                height: 50.0 / 207.0,
            },
            ..Default::default()
        },
        ..Default::default()
    };
    let result = develop(&photo, &cropped);
    assert_eq!((result.width, result.height), (100, 50));
    for (x, y) in [(0, 0), (99, 49), (31, 7)] {
        let (got, want) = (result.at(x, y), photo.at(x + 40, y + 30));
        assert!(
            (0..3).all(|c| got[c].abs_diff(want[c]) <= 1),
            "{got:?} {want:?}"
        );
    }
}

#[test]
fn shrinking_keeps_brightness_and_enlarging_keeps_edges() {
    let checks = Pixels::from_fn(512, 512, |x, y| [if (x + y) % 2 == 0 { 255 } else { 0 }; 3]);
    let small = develop_at(&checks, &Edit::default(), (100, 100));
    // Half the light of white, not half of its number.
    for (x, y) in [(3, 3), (50, 50), (80, 20)] {
        assert!(small.at(x, y)[0].abs_diff(188) <= 2, "{:?}", small.at(x, y));
    }
    let edge = Pixels::from_fn(40, 40, |x, _| [if x < 20 { 40 } else { 200 }; 3]);
    let large = develop_at(&edge, &Edit::default(), (400, 400));
    assert!(large.at(190, 200)[0] < 60 && large.at(210, 200)[0] > 180);
}

#[test]
fn nothing_jumps_while_zooming_past_actual_size() {
    let photo = noise(600, 400);
    let contrast = |width: u32| {
        let height = (width as f32 * 2.0 / 3.0).round() as u32;
        let seen = develop_at(&photo, &Edit::default(), (width, height));
        let [middle, ..] = mean(&seen);
        let away = |v: &u8| (*v as f32 - middle).powi(2);
        let greens = seen.rgba.iter().skip(1).step_by(4);
        (greens.map(away).sum::<f32>() / (width * height) as f32).sqrt()
    };
    let steps: Vec<f32> = (400..660).step_by(3).map(contrast).collect();
    let jumps = steps.windows(2).map(|pair| (pair[1] - pair[0]).abs());
    let most = jumps.fold(0.0, f32::max);
    // It was 28 where one way of reading took over from the other.
    assert!(most < 2.0, "{most} {steps:?}");
}

#[test]
fn light() {
    // One stop is twice the light: from 0.1 to 0.2.
    let [dark, ..] = flat_with([89; 3], &[(Slider::EXPOSURE, 1.0)]);
    assert!((dark - 124.0).abs() < 2.0, "{dark}");
    let [darker, ..] = flat_with([124; 3], &[(Slider::EXPOSURE, -1.0)]);
    assert!((darker - 89.0).abs() < 2.0, "{darker}");
    assert!(flat_with([255; 3], &[(Slider::EXPOSURE, 2.0)])[0] > 254.0);

    for (slider, value) in [
        (Slider::EXPOSURE, 2.0),
        (Slider::CONTRAST, 1.0),
        (Slider::CONTRAST, -1.0),
        (Slider::SHADOWS, 1.0),
        (Slider::SHADOWS, -1.0),
        (Slider::HIGHLIGHTS, -1.0),
        (Slider::HIGHLIGHTS, 1.0),
        (Slider::WHITES, 1.0),
        (Slider::BLACKS, -1.0),
        (Slider::FILL_LIGHT, 1.0),
        (Slider::FADE, 1.0),
    ] {
        // Flat patches: a wide ramp would count as texture.
        let levels: Vec<f32> = (0..=16)
            .map(|i| flat_with([(i * 255 / 16) as u8; 3], &[(slider, value)])[1])
            .collect();
        let rises = levels.windows(2).all(|p| p[1] >= p[0] - 0.6);
        assert!(rises, "{} {value}: {levels:?}", slider.key());
        let change = |i: usize| levels[i] - (i * 255 / 16) as f32;
        let name = slider.key();
        match (slider, value > 0.0) {
            (Slider::SHADOWS, true) | (Slider::FILL_LIGHT, _) => {
                assert!(
                    change(3) > 25.0 && change(3) > 2.5 * change(13),
                    "{name} {levels:?}"
                )
            }
            (Slider::SHADOWS, false) => assert!(change(3) < -12.0 && change(14) > -2.0),
            (Slider::HIGHLIGHTS, false) => {
                assert!(
                    change(13) < -25.0 && change(3).abs() < 6.0,
                    "{name} {levels:?}"
                )
            }
            (Slider::HIGHLIGHTS, true) => assert!(change(13) > 8.0 && change(3) < 3.0),
            (Slider::CONTRAST, up) => {
                assert!((change(4) < 0.0) == up && (change(12) > 0.0) == up);
                assert!(change(8).abs() < 1.5);
            }
            (Slider::FADE, _) => assert!(levels[0] > 15.0 && levels[16] < 205.0),
            _ => {}
        }
        if slider != Slider::FADE {
            assert!(levels[0] < 1.0 && levels[16] > 254.0, "{name} {levels:?}");
        }
    }
}

#[test]
fn lifting_shadows_leaves_no_halo() {
    // A dark wall in front of a bright sky.
    let scene = Pixels::from_fn(600, 400, |x, _| [if x < 300 { 45 } else { 210 }; 3]);
    let result = develop(
        &scene,
        &edit(&[(Slider::SHADOWS, 0.8), (Slider::CLARITY, 1.0)]),
    );
    let row: Vec<i32> = (0..600).map(|x| result.at(x, 200)[1] as i32).collect();
    let (wall, sky) = (row[20], row[580]);
    assert!(wall > 80 && (sky - 210).abs() < 12, "{wall} {sky}");
    let near = |x: usize, want: i32| (row[x] - want).abs();
    let worst = (0..296)
        .map(|x| near(x, wall))
        .chain((304..600).map(|x| near(x, sky)));
    let worst = worst.max().unwrap();
    assert!(worst <= 12, "off by {worst}: {:?}", &row[280..320]);
}

#[test]
fn clarity_brings_out_texture_only() {
    let scene = Pixels::from_fn(400, 400, |x, y| {
        [if (x / 4 + y / 4) % 2 == 0 { 120 } else { 134 }; 3]
    });
    let contrast = |clarity: f32| {
        let result = develop(&scene, &edit(&[(Slider::CLARITY, clarity)]));
        let of = |x: u32| result.at(x, 201)[0] as i32;
        (of(205) - of(201)).abs()
    };
    let (soft, none, clear) = (contrast(-1.0), contrast(0.0), contrast(1.0));
    assert!(
        soft < 8 && none == 14 && clear > 24,
        "{soft} {none} {clear}"
    );
}

#[test]
fn color() {
    let skin = [217, 166, 135];
    let [r, g, b] = flat_with([128; 3], &[(Slider::TEMPERATURE, 0.5)]);
    assert!(r > g + 4.0 && g > b + 8.0, "{r} {g} {b}");
    let [r, g, b] = flat_with([128; 3], &[(Slider::TINT, 0.5)]);
    assert!(r > g + 3.0 && b > g + 3.0, "{r} {g} {b}");

    let [r, g, b] = flat_with(skin, &[(Slider::SATURATION, -1.0)]);
    assert!(
        (r - g).abs() < 0.7 && (g - b).abs() < 0.7 && (160.0..190.0).contains(&g),
        "{r} {g} {b}"
    );
    let spread = |c: [f32; 3]| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
    let more = |color, slider| {
        let color: [u8; 3] = color;
        spread(flat_with(color, &[(slider, 0.6)])) / spread(color.map(f32::from))
    };
    assert!(more(skin, Slider::SATURATION) > 1.4);
    // Vibrance does more for dull colors, and less for skin.
    let (dull, vivid) = ([110, 128, 146], [40, 110, 230]);
    let (dull, vivid) = (more(dull, Slider::VIBRANCE), more(vivid, Slider::VIBRANCE));
    assert!(
        dull > 1.35 && vivid < 1.15 && more(skin, Slider::VIBRANCE) < dull,
        "{dull} {vivid}"
    );

    // The mixer turns blue only.
    let mixer = [(Slider::mixer(5, 1), -1.0)];
    let [r, g, b] = flat_with([110, 160, 225], &mixer);
    assert!(spread([r, g, b]) < 25.0, "{r} {g} {b}");
    let green = [90, 140, 60];
    for (got, want) in flat_with(green, &mixer).into_iter().zip(green) {
        assert!((got - want as f32).abs() < 1.0);
    }
    let sky = flat_with([110, 160, 225], &[(Slider::mixer(5, 2), -1.0)]);
    assert!(sky[1] < 125.0 && spread(sky) > 60.0, "{sky:?}");

    // Teal shadows, orange highlights.
    let toning = [
        (Slider::SHADOW_HUE, 0.54),
        (Slider::SHADOW_TINT, 0.5),
        (Slider::HIGHLIGHT_HUE, 0.16),
        (Slider::HIGHLIGHT_TINT, 0.5),
    ];
    let (dark, light) = (flat_with([50; 3], &toning), flat_with([200; 3], &toning));
    assert!(
        dark[2] > dark[0] + 8.0 && light[0] > light[2] + 8.0,
        "{dark:?} {light:?}"
    );
}

#[test]
fn curves_and_looks() {
    let mut edit = Edit::default();
    edit.adjust
        .set_curve(Channel::Rgb, Curve::new(&[(0.0, 1.0), (1.0, 0.0)]));
    let result = develop(&gray(256), &edit);
    for x in [0, 60, 200, 255] {
        assert!((result.at(x, 9)[0] as i32 - (255 - x as i32)).abs() <= 1);
    }
    edit.adjust.set_curve(Channel::Rgb, Curve::default());
    edit.adjust.set_curve(
        Channel::Blue,
        Curve::new(&[(0.0, 0.0), (0.5, 0.75), (1.0, 1.0)]),
    );
    let [r, g, b] = mean(&develop(&flat([128; 3]), &edit));
    assert!((r - 128.0).abs() < 1.0 && (g - 128.0).abs() < 1.0 && (b - 191.0).abs() < 1.5);

    // Every look does something, more of it at a higher amount, and black and
    // white ones have no color.
    let photo = Pixels::from_fn(96, 96, |x, y| [(x * 2) as u8 + 40, (y * 2) as u8 + 30, 120]);
    assert_eq!(looks::film().len(), 24);
    for (kind, look) in looks::film() {
        let at = |amount: f32| {
            let edit = Edit {
                look: Some(look.look(amount)),
                ..Default::default()
            };
            develop(&photo, &edit)
        };
        let differs = |a: &Pixels| {
            let pairs = a.rgba.iter().zip(&photo.rgba);
            pairs.map(|(a, b)| a.abs_diff(*b) as f32).sum::<f32>() / a.rgba.len() as f32
        };
        let (half, full) = (differs(&at(0.5)), differs(&at(1.0)));
        assert!(
            full > 2.0 && half < full && half > full * 0.25,
            "{} {half} {full}",
            look.name
        );
        assert!(differs(&at(0.0)) < 0.5);
        if *kind == "Black & White" && look.name != "Sepia Tone" {
            let [r, g, b] = at(1.0).at(80, 20).map(i32::from);
            assert!((r - g).abs() <= 2 && (g - b).abs() <= 2, "{}", look.name);
        }
    }
}

#[test]
fn a_look_and_adjustments_can_become_one_preset() {
    let photo = Pixels::from_fn(96, 96, |x, y| {
        [x * 255 / 95, y * 255 / 95, (x + y) * 255 / 190].map(|v| v as u8)
    });
    for (_, preset) in looks::film() {
        let mut layered = edit(&[
            (Slider::EXPOSURE, 0.2),
            (Slider::SHADOW_TINT, 0.2),
            (Slider::SHADOW_HUE, 0.6),
        ]);
        let bent = Curve::new(&[(0.0, 0.05), (0.4, 0.35), (1.0, 1.0)]);
        layered.adjust.set_curve(Channel::Rgb, bent.clone());
        layered.adjust.set_curve(Channel::Blue, bent);
        layered.look = Some(preset.look(0.7));
        let flat = Edit {
            adjust: layered.flattened(),
            ..Default::default()
        };
        let (a, b) = (develop(&photo, &layered), develop(&photo, &flat));
        let apart: Vec<u8> = a
            .rgba
            .iter()
            .zip(&b.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .collect();
        let mean = apart.iter().map(|&d| d as f32).sum::<f32>() / apart.len() as f32;
        // Colors at the edge of what the screen can show differ most.
        let most = apart.into_iter().max().unwrap();
        assert!(mean < 0.3 && most <= 12, "{}: {mean}, {most}", preset.name);
    }
    let plain = edit(&[(Slider::TINT, 0.5)]);
    assert_eq!(plain.flattened(), plain.adjust);
}

#[test]
fn effects() {
    let vignette = develop(&flat([128; 3]), &edit(&[(Slider::VIGNETTE, 1.0)]));
    assert!(vignette.at(32, 32)[0] >= 127 && vignette.at(1, 1)[0] < 80);
    let vignette = develop(&flat([128; 3]), &edit(&[(Slider::VIGNETTE, -1.0)]));
    assert!(vignette.at(32, 32)[0] <= 129 && vignette.at(1, 1)[0] > 145);

    let spread = |pixels: &Pixels| {
        let mean = mean(pixels)[0];
        let all = pixels
            .rgba
            .iter()
            .step_by(4)
            .map(|&v| (v as f32 - mean).powi(2));
        (all.sum::<f32>() / (pixels.width * pixels.height) as f32).sqrt()
    };
    let photo = Pixels::from_fn(2000, 1500, |_, _| [128; 3]);
    let grain = edit(&[(Slider::GRAIN, 0.5)]);
    let large = develop(&photo, &grain);
    let ([r, ..], strong) = (mean(&large), spread(&large));
    assert!(
        (r - 128.0).abs() < 1.0 && (4.0..14.0).contains(&strong),
        "{r} {strong}"
    );
    // The same photo, smaller: the same grain, but too fine to see all of it.
    let small = spread(&develop_at(&photo, &grain, (400, 300)));
    assert!(small < strong * 0.4 && small > 0.8, "{small} {strong}");
}

#[test]
fn a_preview_looks_like_the_exported_photo() {
    // Something with light, shade, color and detail.
    let photo = Pixels::from_fn(1600, 1200, |x, y| {
        let wave = ((x as f32 / 90.0).sin() * (y as f32 / 70.0).cos() + 1.0) / 2.0;
        let shade = 0.25 + 0.75 * y as f32 / 1200.0;
        [
            wave * 255.0 * shade,
            200.0 * shade,
            (1.0 - wave) * 230.0 * shade,
        ]
        .map(|v| v as u8)
    });
    let mut edit = edit(&[
        (Slider::EXPOSURE, 0.4),
        (Slider::SHADOWS, 0.5),
        (Slider::HIGHLIGHTS, -0.5),
        (Slider::CLARITY, 0.3),
        (Slider::VIBRANCE, 0.4),
        (Slider::VIGNETTE, 0.5),
    ]);
    edit.look = Some(looks::film()[0].1.look(0.7));
    edit.frame.angle = 4.0;
    let (width, height) = edit.frame.size((1600, 1200));
    let full = develop(&photo, &edit);
    let preview = develop_at(&photo, &edit, (width / 4, height / 4));
    // And from a small copy, which is how thumbnails are made.
    let small = develop_at(&photo, &Edit::default(), (400, 300));
    let thumbnail = develop_at(&small, &edit, (width / 4, height / 4));
    for (x, y) in [(50, 40), (200, 150), (300, 60), (120, 200), (10, 10)] {
        let area = |scale: u32, from: &Pixels| {
            let mut sum = [0.0; 3];
            for (dx, dy) in (0..64).map(|i| (i % 8, i / 8)) {
                let c = from.at((x * 4 + dx) / scale, (y * 4 + dy) / scale);
                (0..3).for_each(|i| sum[i] += c[i] as f32 / 64.0);
            }
            sum
        };
        let want = area(1, &full);
        for (name, got) in [
            ("preview", area(4, &preview)),
            ("thumbnail", area(4, &thumbnail)),
        ] {
            let off = (0..3).map(|c| (got[c] - want[c]).abs()).fold(0.0, f32::max);
            assert!(off < 5.0, "{name} at {x} {y}: {got:?} instead of {want:?}");
        }
    }
}

#[test]
fn the_histogram_counts_what_is_shown() {
    let photo = flat([100; 3]);
    let original = DEVELOPER.load(&photo).unwrap();
    let mut counter = Histogrammer::new(&DEVELOPER);
    let mut edit = edit(&[(Slider::EXPOSURE, 0.0)]);
    edit.adjust.set_curve(
        Channel::Red,
        Curve::new(&[(0.0, 0.0), (0.392, 0.8), (1.0, 1.0)]),
    );
    let mut take = |edit: &Edit| {
        assert!(counter.count(&DEVELOPER, &original, edit));
        assert!(!counter.count(&DEVELOPER, &original, edit));
        loop {
            if let Some(histogram) = counter.take(&DEVELOPER) {
                return histogram;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    let peak = |levels: &[f32]| {
        let most = levels.iter().copied().fold(0.0, f32::max);
        levels.iter().position(|&n| n == most).unwrap()
    };
    let histogram = take(&edit);
    assert!(peak(&histogram.result[0]).abs_diff(204) <= 1);
    assert_eq!(peak(&histogram.result[1]), 100);
    assert_eq!(peak(&histogram.before_curves[0]), 100);
    // Again, to see that it's ready for the next one.
    let histogram = take(&Edit::default());
    assert_eq!(peak(&histogram.result[0]), 100);
    assert_eq!(histogram.result[0].iter().filter(|&&n| n > 0.0).count(), 1);
}

#[test]
fn photos_dissolve_into_each_other() {
    let size = (32, 32);
    let texture = DEVELOPER
        .gpu()
        .device
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
    let exposed = edit(&[(Slider::EXPOSURE, 0.4)]);
    let mut photos = [[200, 60, 20], [20, 60, 200]].map(|color| {
        let original = DEVELOPER.load(&flat(color)).unwrap();
        DEVELOPER.print(&original)
    });
    // The middle pixel after drawing both, each with a part of its light.
    let mut mix = |edit: &Edit, parts: [f32; 2]| {
        let gpu = DEVELOPER.gpu();
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let view = texture.create_view(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            for (print, part) in photos.iter_mut().zip(parts) {
                let place = Place {
                    part,
                    ..Place::all(size.0, size.1)
                };
                DEVELOPER.draw(&mut pass, print, edit, place);
            }
        }
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256 * size.1 as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
        gpu.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let wait = wgpu::PollType::wait_indefinitely();
        gpu.device.poll(wait).unwrap();
        let mapped = buffer.slice(..).get_mapped_range().unwrap();
        let at = 256 * 16 + 4 * 16;
        [mapped[at], mapped[at + 1], mapped[at + 2], mapped[at + 3]]
    };
    let light = |tone: u8| (tone as f32 / 255.0).powf(2.2);
    for edit in [Edit::default(), exposed] {
        // Whole ones cover what's there.
        let (first, second) = (mix(&edit, [1.0, 0.0]), mix(&edit, [1.0, 1.0]));
        assert!(first[0] > second[0] + 100 && second[2] > first[2] + 100);
        for part in [0.25, 0.5, 0.9] {
            let both = mix(&edit, [part, 1.0 - part]);
            for c in 0..3 {
                let wanted = light(first[c]) * part + light(second[c]) * (1.0 - part);
                let got = light(both[c]);
                assert!(
                    (got - wanted).abs() < 0.02,
                    "{part} {both:?} {first:?} {second:?}"
                );
            }
            assert_eq!(both[3], 255);
        }
        // To black, and nothing shines through a part of nothing.
        assert_eq!(mix(&edit, [0.0, 0.0]), [0, 0, 0, 255]);
    }
}

/// A red, a green, a blue and a grey quarter, 80 by 60 pixels, in the middle of 200 by
/// 160 pixels.
fn tilted(edit: &Edit, tilt: Option<Tilt>) -> Pixels {
    let quarters = Pixels::from_fn(320, 240, |x, y| match (x < 160, y < 120) {
        (true, true) => [200, 30, 30],
        (false, true) => [30, 200, 30],
        (true, false) => [30, 30, 200],
        (false, false) => [120; 3],
    });
    let original = DEVELOPER.load(&quarters).unwrap();
    let mut print = DEVELOPER.print(&original);
    let place = Place {
        tilt,
        ..Place::new([60.0, 50.0, 80.0, 60.0], (200, 160))
    };
    let draw = |pass: &mut wgpu::RenderPass| DEVELOPER.draw(pass, &mut print, edit, place);
    DEVELOPER.picture((200, 160), draw).unwrap()
}

fn pixel(picture: &Pixels, x: u32, y: u32) -> [u8; 3] {
    let at = 4 * (y * picture.width + x) as usize;
    [0, 1, 2].map(|c| picture.rgba[at + c])
}

#[test]
fn a_photo_is_turned_in_space() {
    const EYE: [f32; 3] = [100.0, 80.0, 160.0];
    let plain = Edit::default();
    // One that isn't turned after all looks as it does without that.
    let flat = Tilt {
        eye: EYE,
        ..Tilt::default()
    };
    for edit in [plain.clone(), edit(&[(Slider::CONTRAST, 0.3)])] {
        let (there, wanted) = (tilted(&edit, Some(flat)), tilted(&edit, None));
        let both = there.rgba.iter().zip(&wanted.rgba);
        assert!(both.map(|(a, b)| a.abs_diff(*b)).max().unwrap() <= 1);
    }

    // The right side goes away, by 60 degrees.
    let (sin, cos) = 60f32.to_radians().sin_cos();
    let turned = Tilt {
        right: [cos, 0.0, sin],
        ..flat
    };
    let picture = tilted(&plain, Some(turned));
    // Where a place on the photo has to be, from its middle.
    let place = |x: f32, y: f32| {
        let nearer = 1.0 + x * sin / EYE[2];
        let to = |at: f32, eye: f32| (eye + at / nearer).round() as u32;
        (to(x * cos, EYE[0]), to(y, EYE[1]))
    };
    for (corner, color) in [
        ((-1.0, -1.0), [200, 30, 30]),
        ((1.0, -1.0), [30, 200, 30]),
        ((-1.0, 1.0), [30, 30, 200]),
        ((1.0, 1.0), [120; 3]),
    ] {
        for (x, y) in [(36.0, 26.0), (6.0, 26.0), (36.0, 4.0)] {
            let at = place(corner.0 * x, corner.1 * y);
            let there = pixel(&picture, at.0, at.1);
            // Drivers don't agree on how far around a place to look.
            let apart = there.iter().zip(color).map(|(a, b)| a.abs_diff(b)).max();
            assert!(
                apart < Some(20),
                "{x} {y} {at:?} is {there:?} instead of {color:?}"
            );
        }
        for (x, y) in [(36.0, 34.0), (46.0, 26.0)] {
            let at = place(corner.0 * x, corner.1 * y);
            assert_eq!(pixel(&picture, at.0, at.1), [0; 3], "{x} {y} {at:?}");
        }
    }

    // Further away and in less light, it's smaller and darker, around where the eye is.
    let far = Tilt {
        back: 160.0,
        light: 0.5,
        ..flat
    };
    let picture = tilted(&plain, Some(far));
    assert_eq!(pixel(&picture, 78, 80), [0; 3]);
    let [red, ..] = pixel(&picture, 84, 70);
    assert!((140..155).contains(&red), "{red}");
    assert_eq!(pixel(&picture, 100, 63), [0; 3]);
}

#[test]
fn a_photo_is_seen_again_on_the_floor() {
    let shiny = Tilt {
        eye: [100.0, 80.0, 160.0],
        mirror: 0.8,
        ..Tilt::default()
    };
    let picture = tilted(&Edit::default(), Some(shiny));
    let same = tilted(&Edit::default(), None);
    // The photo itself is as it was, and ends where it did.
    for (x, y) in [(62, 52), (138, 52), (62, 107), (138, 107)] {
        assert_eq!(pixel(&picture, x, y), pixel(&same, x, y));
    }
    // Upside down, and darker with every step away from it.
    let [below, further, last] = [112, 125, 145].map(|y| pixel(&picture, 80, y));
    assert!(
        below[2] > 80 && below[2] < 120 && below[0] < 25,
        "{below:?}"
    );
    assert!(further[2] < below[2] && further[2] > 40, "{further:?}");
    assert!(last[0] > last[2], "{last:?}");
    assert!(pixel(&picture, 120, 112)[1] > 40);
    assert_eq!(pixel(&picture, 80, 159), [0; 3]);
    assert_eq!(pixel(&picture, 58, 112), [0; 3]);
}

/// The way macOS hands out the pictures of videos. Those of other systems are tested in
/// `gpu/other.rs`.
#[cfg(target_os = "macos")]
mod videos {
    use super::*;
    use objc2_core_foundation::{CFDictionary, CFNumber};
    use objc2_io_surface::*;
    use pica_edit::{Original, Surface};
    use std::sync::Arc;

    #[test]
    fn a_video_shows_one_picture_after_another() {
        let developer = &*DEVELOPER;
        let size = (150u32, 90u32);
        let (moving, original) = developer.moving(size, None).unwrap();
        let mut print = developer.print(&original);
        let mut look = |(width, height): (u32, u32)| {
            let place = Place::all(width, height);
            let draw = |pass: &mut wgpu::RenderPass| {
                developer.draw(pass, &mut print, &Edit::default(), place);
            };
            developer.picture((width, height), draw).unwrap()
        };
        assert_eq!(look(size).at(70, 40), [0; 3]);
        for shift in [0u32, 90] {
            let color = |x: u32, y: u32| [(x + shift) as u8, (y * 2) as u8, 200 - shift as u8];
            let (surface, owned) = surface(size, color);
            developer.show(&moving, surface).unwrap();
            let seen = look(size);
            // Whatever it was can be used for something else now.
            DEVELOPER
                .gpu()
                .device
                .poll(wgpu::PollType::wait_indefinitely())
                .unwrap();
            assert_eq!(Arc::strong_count(&owned), 1);
            for (x, y) in [(0, 0), (149, 0), (70, 40), (0, 89), (149, 89)] {
                assert_eq!(seen.at(x, y), color(x, y), "{x} {y}");
            }
            // Smaller versions are of the same picture.
            let small = look((30, 18)).at(15, 9);
            for (got, want) in small.into_iter().zip(color(77, 47)) {
                assert!(got.abs_diff(want) <= 3, "{small:?}");
            }
        }
        let (other, _) = surface((90, 90), |_, _| [9; 3]);
        assert!(developer.show(&moving, other).is_err());
    }

    #[test]
    fn what_moves_of_a_photo_has_its_edits() {
        let developer = &*DEVELOPER;
        let size = (150u32, 90u32);
        // Dark on one side, which is what shadows are about.
        let color = |x: u32, _: u32| [if x < 75 { 30 } else { 200 }; 3];
        let photo = developer
            .load(&Pixels::from_fn(size.0, size.1, color))
            .unwrap();
        let edit = edit(&[(Slider::SHADOWS, 1.0)]);
        let look = |original: &Original| {
            let mut print = developer.print(original);
            let draw = |pass: &mut wgpu::RenderPass| {
                developer.draw(pass, &mut print, &edit, Place::all(size.0, size.1));
            };
            developer.picture(size, draw).unwrap()
        };
        let (moving, original) = developer.moving(size, Some(&photo)).unwrap();
        developer.show(&moving, surface(size, color).0).unwrap();
        let (still, moved) = (look(&photo), look(&original));
        assert!(still.at(20, 40)[0] > 50, "{:?}", still.at(20, 40));
        for x in [5, 40, 70, 80, 140] {
            let (still, moved) = (still.at(x, 40), moved.at(x, 40));
            assert!(still[0].abs_diff(moved[0]) <= 1, "{x}: {still:?} {moved:?}");
        }
    }

    /// A picture like those that come from videos, and what's gone once nobody reads it.
    fn surface(
        (width, height): (u32, u32),
        color: impl Fn(u32, u32) -> [u8; 3],
    ) -> (Surface, Arc<()>) {
        let number = |value: u32| CFNumber::new_i64(value.into());
        let bytes_per_row = (width * 4).next_multiple_of(256) + 256;
        let owned = Arc::new(());
        // SAFETY: the keys have the values they're documented to have, and only what's inside
        // of the picture is written to.
        unsafe {
            let about = CFDictionary::from_slices(
                &[
                    kIOSurfaceWidth,
                    kIOSurfaceHeight,
                    kIOSurfaceBytesPerElement,
                    kIOSurfaceBytesPerRow,
                    kIOSurfacePixelFormat,
                ],
                &[
                    &*number(width),
                    &*number(height),
                    &*number(4),
                    &*number(bytes_per_row),
                    &*number(u32::from_be_bytes(*b"BGRA")),
                ],
            );
            let memory = IOSurfaceRef::new(about.as_opaque()).unwrap();
            memory.lock(IOSurfaceLockOptions::empty(), std::ptr::null_mut());
            let start = memory.base_address().cast::<[u8; 4]>();
            for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
                let [r, g, b] = color(x, y);
                let at = memory.bytes_per_row() / 4 * y as usize + x as usize;
                start.add(at).write([b, g, r, 255]);
            }
            memory.unlock(IOSurfaceLockOptions::empty(), std::ptr::null_mut());
            let owner = Box::new(owned.clone());
            (Surface { memory, owner }, owned)
        }
    }
}
