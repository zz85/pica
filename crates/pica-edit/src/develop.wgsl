// Turns an original into what the user made of it. The only place where edits
// become pixels: on screen, in thumbnails and in exported files.
//
// Pictures are Display P3. "Light" is linear, "tone" has sRGB's curve.

struct Settings {
    right: vec2f,           // from the result, 0 to 1, to the original, 0 to 1
    down: vec2f,
    origin: vec2f,
    original: vec2f,        // size in pixels
    place: vec4f,           // left, top, width and height in the target
    viewport: vec2f,
    detail: f32,            // log2 of original pixels per target pixel
    flags: u32,
    light: mat3x3f,         // white balance and exposure
    bend: f32,
    gain: f32,              // what `light` does to gray
    fill: f32,
    highlights: f32,
    shadows: f32,
    clarity: f32,
    saturation: f32,
    vibrance: f32,
    shadow_tint: vec2f,
    highlight_tint: vec2f,
    balance: f32,
    vignette: f32,
    grain: f32,
    part: f32,              // below 1, this much is added to what's there
    seen: vec4f,            // left, top, width and height of what's seen of the result
    // One pixel to the right on the photo, and one down: how far that is to the right,
    // down, and away. The last is in distances of the eye.
    across: vec3f,
    round: f32,             // radius of the corners in pixels
    along: vec3f,
    soft: f32,              // pixels of the photo below one of a soft edge, or 0
    eye: vec2f,             // the place in the target that it's in front of
    back: f32,              // how far the photo is behind the target
    lit: f32,               // how much light falls on it
    mirror: f32,            // how much of its height is seen again below it
    steep: f32,             // from 0 to 1, how different its pixels are in size
    globe: u32,             // what it has of everything around the camera: see below
    behind: f32,            // how far the eye is behind the middle of the globe, up to 1
    // From the middle of what's seen to its right edge, to the bottom, and ahead.
    gaze_right: vec3f,
    gaze_down: vec3f,
    gaze_ahead: vec3f,
    // The middle of each lens, its scale, and how that bends. With only one, the second has
    // the angle where that ends, and how long before that it gets darker.
    glasses: array<vec4f, 2>,
}


// What a photo may need that most don't. Reads that aren't wanted are done for each pixel
// anyway on some systems, so there are pipelines without, see `Needs`.
override GLOBES = true;
override TURNS = true;
override EDITS = true;

const LIGHT = 1u;
const LOCAL = 2u;
const CURVES = 4u;
const COLOR = 8u;
const VIGNETTE = 16u;
const GRAIN = 32u;
const HAZE = 64u;

const TABLE = 1024.0;
const KNEE = 0.5;
const NEARLY = 0.5;         // `detail` of a photo not much larger than it's shown
const GRAINS = 1800.0;      // along the longest side
const FLOOR = 0.22;         // light that a shiny floor throws back

// Kinds of globes.
const MAP = 1u;             // like a map of the world
const LENSES = 2u;          // two circles, as two lenses saw it
const DOME = 3u;            // one circle, as a lens saw it that looks up
const BELOW = 16u;          // reads for what's below a camera that looks up
const SEAM = 0.05;          // how far to both sides one lens gives way to the other

@group(0) @binding(0) var<uniform> settings: Settings;
@group(0) @binding(1) var smooth_clamp: sampler;
@group(0) @binding(2) var original: texture_2d<f32>;
@group(0) @binding(3) var surroundings: texture_2d<f32>;
@group(0) @binding(4) var tables: texture_2d<f32>;
@group(0) @binding(6) var steep_clamp: sampler;
@group(0) @binding(7) var steep_round: sampler;
@group(0) @binding(8) var haze: texture_2d<f32>;

fn luma(light: vec3f) -> f32 {
    return dot(light, vec3f(0.2289746, 0.6917385, 0.0792869));
}

fn to_tone(light: vec3f) -> vec3f {
    let high = 1.055 * pow(max(light, vec3f(0.0031308)), vec3f(1.0 / 2.4)) - 0.055;
    return select(high, light * 12.92, light <= vec3f(0.0031308));
}

fn to_light(tone: vec3f) -> vec3f {
    let high = pow((max(tone, vec3f(0.04045)) + 0.055) / 1.055, vec3f(2.4));
    return select(high, tone / 12.92, tone <= vec3f(0.04045));
}

fn tone1(light: f32) -> f32 { return to_tone(vec3f(light)).x; }
fn light1(tone: f32) -> f32 { return to_light(vec3f(tone)).x; }

// Whatever is left of a hash of three numbers, from 0 to 1.
fn random(at: vec3u) -> vec3f {
    var v = at * 1664525u + 1013904223u;
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    v ^= v >> vec3u(16u);
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    return vec3f(v) / 4294967295.0;
}

// ---- Reading the original ----

fn read(at: vec2f, level: f32) -> vec3f {
    return textureSampleLevel(original, smooth_clamp, at, level).rgb;
}

// Four pixels next to each other, from one left of `at`.
fn read_row(at: vec2i, weights: vec4f) -> vec3f {
    let last = vec2i(settings.original) - 1;
    let x = clamp(at.x + vec4i(-1, 0, 1, 2), vec4i(0), vec4i(last.x));
    let y = clamp(at.y, 0, last.y);
    return textureLoad(original, vec2i(x.x, y), 0).rgb * weights.x
        + textureLoad(original, vec2i(x.y, y), 0).rgb * weights.y
        + textureLoad(original, vec2i(x.z, y), 0).rgb * weights.z
        + textureLoad(original, vec2i(x.w, y), 0).rgb * weights.w;
}

// Catmull-Rom, which keeps edges crisp when enlarging or turning. Exact where
// pixels line up. Nine reads between pixels would do, but without a graphics card, those
// take several times as long as these sixteen.
fn read_sharp(at: vec2f) -> vec3f {
    let pixel = at * settings.original - 0.5;
    let f = fract(pixel);
    let first = vec2i(floor(pixel));
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let across = vec4f(w0.x, w1.x, w2.x, w3.x);
    let sum = read_row(first + vec2i(0, -1), across) * w0.y
        + read_row(first, across) * w1.y
        + read_row(first + vec2i(0, 1), across) * w2.y
        + read_row(first + vec2i(0, 2), across) * w3.y;
    return clamp(sum, vec3f(0.0), vec3f(1.0));
}

// `at` is a place in the result.
fn read_original(at: vec2f) -> vec3f {
    let place = settings.origin + at.x * settings.right + at.y * settings.down;
    var sharp = vec3f(0.0);
    if settings.detail < NEARLY {
        sharp = read_sharp(place);
        if settings.detail < 0.01 {
            return sharp;
        }
    }
    // Four reads from a sharper copy, spread over the pixel.
    let level = max(settings.detail - 1.0, 0.0);
    let x = settings.right * settings.seen.z / settings.place.z;
    let y = settings.down * settings.seen.w / settings.place.w;
    let soft = 0.25 * (read(place + 0.125 * x + 0.375 * y, level)
        + read(place - 0.375 * x + 0.125 * y, level)
        + read(place - 0.125 * x - 0.375 * y, level)
        + read(place + 0.375 * x - 0.125 * y, level));
    if settings.detail >= NEARLY {
        return soft;
    }
    // From one to the other bit by bit, or a slow zoom would show where it changes.
    return mix(sharp, soft, settings.detail / NEARLY);
}

// ---- Developing ----

// Pulls colors that can't be shown towards gray of the same luminance.
fn fit(light: vec3f) -> vec3f {
    let y = clamp(luma(light), 0.0, 1.0);
    let away = light - y;
    let most = max(max(away.x, away.y), away.z);
    let least = min(min(away.x, away.y), away.z);
    let scale = min((1.0 - y) / max(most, 1.0 - y + 1e-6), y / max(-least, y + 1e-6));
    return clamp(y + away * scale, vec3f(0.0), vec3f(1.0));
}

// Bends highlights so that the brightest possible value lands on white.
fn bend(light: vec3f) -> vec3f {
    let over = light - KNEE;
    return select(light, KNEE + over / (1.0 + settings.bend * over), over > vec3f(0.0));
}

// How bright surroundings should be instead. Always rises, and keeps both ends.
fn relight(tone: f32) -> f32 {
    var b = tone;
    b += settings.fill * 1.5 * b * (1.0 - b) * (1.0 - b);
    let s = settings.shadows;
    b += s * select(0.9, 2.0, s > 0.0) * b * pow(1.0 - b, 3.0);
    let h = settings.highlights;
    b += h * select(2.0, 0.9, h > 0.0) * (1.0 - b) * b * b * b;
    return b;
}

fn relight_locally(light: vec3f, original_light: vec3f, at_original: vec2f) -> vec3f {
    let filtered = textureSampleLevel(surroundings, smooth_clamp, at_original, 0.0).rg;
    var around = clamp(filtered.x * tone1(luma(original_light)) + filtered.y, 0.0, 1.0);
    if (settings.flags & LIGHT) != 0u {
        around = tone1(bend(vec3f(light1(around) * settings.gain)).x);
    }
    let own = tone1(luma(light));
    let target_tone = relight(around);
    // Lifting shadows brings out texture in them, but not all of the noise.
    let lifted = sqrt(clamp((target_tone + 0.01) / (around + 0.01), 0.25, 4.0));
    let middle = 4.0 * around * (1.0 - around);
    let texture_gain = lifted * (1.0 + settings.clarity * select(0.8, 1.6, settings.clarity > 0.0) * middle);
    let wanted = max(target_tone + (own - around) * texture_gain, 0.0);
    let tiny = 0.0005;
    return light * (light1(wanted) + tiny) / (light1(own) + tiny);
}

fn apply_curves(tone: vec3f) -> vec3f {
    let x = (clamp(tone, vec3f(0.0), vec3f(1.0)) * (TABLE - 1.0) + 0.5) / TABLE;
    return vec3f(
        textureSampleLevel(tables, smooth_clamp, vec2f(x.r, 0.25), 0.0).r,
        textureSampleLevel(tables, smooth_clamp, vec2f(x.g, 0.25), 0.0).g,
        textureSampleLevel(tables, smooth_clamp, vec2f(x.b, 0.25), 0.0).b,
    );
}

// Works in Oklab, where turning a hue or fading a color doesn't change how light it looks.
fn apply_color(light: vec3f) -> vec3f {
    let to_cones = mat3x3f(
        0.4813799, 0.2288319, 0.0839458,
        0.4621184, 0.6532168, 0.2241653,
        0.0565018, 0.1179512, 0.6918890,
    );
    let to_lab = mat3x3f(
        0.2104543, 1.9779985, 0.0259040,
        0.7936178, -2.4285922, 0.7827718,
        -0.0040720, 0.4505937, -0.8086758,
    );
    let from_lab = mat3x3f(
        1.0, 1.0, 1.0,
        0.3963378, -0.1055613, -0.0894842,
        0.2158038, -0.0638542, -1.2914855,
    );
    let from_cones = mat3x3f(
        3.1277690, -1.0910090, -0.0260108,
        -2.2571358, 2.4133318, -0.5080413,
        0.1293668, -0.3223227, 1.5340521,
    );
    let lab = to_lab * pow(max(to_cones * light, vec3f(0.0)), vec3f(1.0 / 3.0));
    var lightness = lab.x;
    var chroma = length(lab.yz);
    let hue = atan2(lab.z, lab.y);

    let turn = fract(hue / 6.2831853);
    let mixer = textureSampleLevel(tables, smooth_clamp,
        vec2f((turn * (TABLE - 1.0) + 0.5) / TABLE, 0.75), 0.0).rgb;
    // Grays have no hue to go by.
    let colorful = smoothstep(0.01, 0.08, chroma);
    lightness *= 1.0 + 0.45 * mixer.z * colorful;
    let new_hue = hue + mixer.x;
    // Vibrance leaves alone what's colorful already, and is careful with skin.
    let unlike_skin = smoothstep(0.0, 0.5, abs(hue - 0.9)) + smoothstep(0.1, 0.2, chroma);
    let skin = 0.5 + 0.5 * min(unlike_skin, 1.0);
    let dull = 1.0 - smoothstep(0.02, 0.24, chroma);
    chroma *= (1.0 + mixer.y) * (1.0 + settings.saturation)
        * (1.0 + settings.vibrance * dull * select(1.0, skin, settings.vibrance > 0.0));

    var ab = chroma * vec2f(cos(new_hue), sin(new_hue));
    let bright = smoothstep(0.0, 1.0, clamp(lightness + 0.4 * settings.balance, 0.0, 1.0));
    ab += settings.shadow_tint * (1.0 - bright) + settings.highlight_tint * bright;
    let cones = from_lab * vec3f(lightness, ab);
    return fit(from_cones * (cones * cones * cones));
}

fn value_noise(at: vec2f, layer: u32) -> f32 {
    let cell = floor(at);
    let f = at - cell;
    let t = f * f * (3.0 - 2.0 * f);
    let c = vec2u(vec2i(cell) + 32768);
    let low = mix(random(vec3u(c, layer)).x, random(vec3u(c + vec2u(1u, 0u), layer)).x, t.x);
    let high = mix(random(vec3u(c + vec2u(0u, 1u), layer)).x, random(vec3u(c + 1u, layer)).x, t.x);
    return mix(low, high, t.y) - 0.5;
}

// Grain sticks to the photo, so it looks the same in every size. What's too
// fine to see at this one averages out.
fn apply_grain(tone: vec3f, at_original: vec2f) -> vec3f {
    let longest = max(settings.original.x, settings.original.y);
    let at = at_original * settings.original / longest * GRAINS;
    let turned = vec2f(0.8 * at.x - 0.6 * at.y, 0.6 * at.x + 0.8 * at.y);
    let noise = value_noise(at, 1u) + 0.7 * value_noise(turned * 1.9, 2u);
    let per_pixel = exp2(settings.detail) * GRAINS / longest;
    let visible = 1.0 / max(1.0, per_pixel);
    let y = dot(tone, vec3f(0.23, 0.69, 0.08));
    let middle = 0.35 + 0.65 * 4.0 * y * (1.0 - y);
    return tone + noise * visible * middle * settings.grain * 0.22;
}

// The same for a photo that's turned in space, where every pixel has another size.
// `steps` are the ways to the next ones, to the right and down.
fn read_steep(at: vec2f, steps: mat2x2f) -> vec3f {
    let place = settings.origin + at.x * settings.right + at.y * settings.down;
    let to_original = mat2x2f(settings.right, settings.down);
    let x = to_original * steps[0];
    let y = to_original * steps[1];
    let steep = textureSampleGrad(original, steep_clamp, place, x, y).rgb;
    if settings.steep >= 1.0 {
        return steep;
    }
    // It's as sharp as any other when it comes to rest.
    return mix(read_original(at), steep, settings.steep);
}

// What a place in the original looks like if it isn't in focus. It's `source` if it is.
fn blurred(source: vec3f, place: vec2f) -> vec3f {
    let hazy = textureSampleLevel(haze, smooth_clamp, place, 0.0);
    // The haze has fewer pixels than the original, which it can't show a small blur with.
    let wide = hazy.a * settings.original.x / f32(textureDimensions(haze).x);
    let little = read(place, max(log2(1.0 + wide), settings.detail));
    let light = mix(source, little, smoothstep(0.0, 0.5, hazy.a));
    return mix(light, hazy.rgb, smoothstep(0.5, 1.6, hazy.a));
}

// ---- Looking around ----

// The direction that's seen at a place in the view, in the photo's own terms. The eye is in
// the middle of a globe or behind it, and looks through a flat window at it.
fn direction(at: vec2f) -> vec3f {
    let b = settings.behind;
    let aside = (2.0 * at.x - 1.0) * settings.gaze_right + (2.0 * at.y - 1.0) * settings.gaze_down;
    let square = dot(aside, aside) + (1.0 + b) * (1.0 + b);
    let back = b * (1.0 + b);
    let far = (back + sqrt(back * back - square * (b * b - 1.0))) / square;
    return far * aside + (far * (1.0 + b) - b) * settings.gaze_ahead;
}

// Where that is in the picture. For lenses, `lens` is the one that's asked.
fn on_picture(way: vec3f, lens: u32) -> vec2f {
    if settings.globe == MAP {
        let around = atan2(way.x, way.z) / 6.2831853;
        return vec2f(0.5 + around, acos(clamp(way.y, -1.0, 1.0)) / 3.1415927);
    }
    let glass = settings.glasses[lens];
    let side = select(1.0, -1.0, lens == 1u);
    let aside = max(length(way.xy), 1e-6);
    let angle = atan2(aside, way.z * side);
    let away = glass.z * (angle + glass.w * angle * angle * angle) / aside;
    if settings.globe == DOME {
        return glass.xy + away * vec2f(way.x, -way.y);
    }
    return glass.xy + away * vec2f(0.5 * side * way.y, way.x);
}

struct Seen {
    light: vec3f,
    place: vec2f,           // in the picture
}

fn look(at: vec2f, lens: u32) -> Seen {
    let pixel = 1.0 / settings.place.zw;
    var out: Seen;
    out.place = on_picture(direction(at), lens);
    var x = on_picture(direction(at + vec2f(pixel.x, 0.0)), lens) - out.place;
    var y = on_picture(direction(at + vec2f(0.0, pixel.y)), lens) - out.place;
    if settings.globe == MAP {
        // It goes on at the other side.
        x.x -= round(x.x);
        y.x -= round(y.x);
    }
    out.light = textureSampleGrad(original, steep_round, out.place, x, y).rgb;
    let size = settings.original;
    let step = max(length(x * size), length(y * size));
    let inside = abs(out.place.x - 0.5) * size.x < 0.5 * size.x - 2.0;
    if step < 1.0 && inside {
        out.light = mix(read_sharp(out.place), out.light, smoothstep(0.7, 1.0, step));
    }
    return out;
}

// What's below a camera that only looks up. Nobody knows, so it's what's around that, and
// the less of it can be told the further down it is.
fn below(way: vec3f, beyond: f32) -> Seen {
    let rim = settings.glasses[1];
    let wide = smoothstep(0.0, 3.1415927 - rim.x, beyond);
    let middle = atan2(way.y, way.x);
    let step = 6.2831853 * wide / f32(BELOW);
    // Pixels from one read to the next. All of them have to stay within the circle.
    let size = settings.original.x;
    let apart = max(0.4 * size * step, 0.01 * size);
    let last = rim.x - rim.y - 0.15 * smoothstep(0.0, 0.1, wide);
    var out: Seen;
    for (var i = 0u; i < BELOW; i++) {
        let around = middle + (f32(i) - 0.5 * f32(BELOW - 1u)) * step;
        let place = on_picture(vec3f(sin(last) * vec2f(cos(around), sin(around)), cos(last)), 0u);
        out.light += textureSampleLevel(original, smooth_clamp, place, log2(apart)).rgb / f32(BELOW);
    }
    out.light *= 1.0 - 0.5 * wide;
    out.place = on_picture(vec3f(sin(last) * normalize(way.xy), cos(last)), 0u);
    return out;
}

fn look_around(at: vec2f) -> Seen {
    if settings.globe == MAP {
        return look(at, 0u);
    }
    if settings.globe == DOME {
        let way = direction(at);
        let rim = settings.glasses[1];
        let beyond = atan2(length(way.xy), way.z) - rim.x;
        if beyond >= 0.0 {
            return below(way, beyond);
        }
        var out = look(at, 0u);
        if beyond > -rim.y {
            out.light = mix(out.light, below(way, 0.0).light, smoothstep(-rim.y, 0.0, beyond));
        }
        return out;
    }
    let first = smoothstep(-SEAM, SEAM, direction(at).z);
    if first >= 1.0 {
        return look(at, 0u);
    }
    var out = look(at, 1u);
    if first > 0.0 {
        let other = look(at, 0u);
        out.light = mix(out.light, other.light, first);
        if first > 0.5 {
            out.place = other.place;
        }
    }
    return out;
}

struct Developed {
    before_curves: vec3f,   // both in tone
    result: vec3f,
}

fn to_original(at: vec2f) -> vec2f {
    return settings.origin + at.x * settings.right + at.y * settings.down;
}

// Develops the pixel at a place in the result, from 0 to 1, which looks like this in
// the original, and is there.
fn develop(at: vec2f, source: vec3f, at_original: vec2f) -> Developed {
    var light = source;
    if (settings.flags & LIGHT) != 0u {
        light = bend(max(settings.light * light, vec3f(0.0)));
    }
    if (settings.flags & LOCAL) != 0u {
        light = fit(relight_locally(light, source, at_original));
    }
    var out: Developed;
    var tone = to_tone(light);
    out.before_curves = tone;
    if (settings.flags & CURVES) != 0u {
        tone = apply_curves(tone);
    }
    if (settings.flags & COLOR) != 0u {
        tone = to_tone(apply_color(to_light(tone)));
    }
    if (settings.flags & VIGNETTE) != 0u {
        let away = smoothstep(0.2, 0.9, length(at - 0.5)) * settings.vignette
            * select(0.4, 0.75, settings.vignette > 0.0);
        tone = select(1.0 - (1.0 - tone) * (1.0 + away), tone * (1.0 - away), away > 0.0);
    }
    if (settings.flags & GRAIN) != 0u {
        tone = apply_grain(tone, at_original);
    }
    out.result = clamp(tone, vec3f(0.0), vec3f(1.0));
    return out;
}

// ---- Drawing ----

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) at: vec2f,
    @location(1) from_middle: vec2f,    // in pixels, before turning
}

@vertex
fn vertex(@builtin(vertex_index) corner: u32) -> Vertex {
    // A bit more for soft edges, and for what's seen again.
    let size = settings.place.zw + 2.0 * settings.soft;
    var from_middle = (vec2f(f32(corner & 1u), f32(corner >> 1u)) - 0.5) * size;
    from_middle.y += f32(corner >> 1u) * settings.mirror * settings.place.w;
    let there = from_middle.x * settings.across + from_middle.y * settings.along;
    let pixel = settings.place.xy + 0.5 * settings.place.zw + there.xy;
    let away = settings.back + there.z;
    let at = settings.seen.xy + (from_middle / settings.place.zw + 0.5) * settings.seen.zw;
    // What's further away is nearer to where the eye looks.
    let to_clip = vec2f(2.0, -2.0) / settings.viewport;
    let clip = pixel * to_clip + vec2f(-1.0, 1.0);
    let middle = settings.eye * to_clip + vec2f(-1.0, 1.0);
    var out: Vertex;
    out.position = vec4f(clip + middle * away, 0.0, 1.0 + away);
    out.at = at;
    out.from_middle = from_middle;
    return out;
}

// How far a place is outside of the photo, in its pixels.
fn outside(from_middle: vec2f) -> f32 {
    let beyond = abs(from_middle) - 0.5 * settings.place.zw + settings.round;
    return length(max(beyond, vec2f(0.0))) + min(max(beyond.x, beyond.y), 0.0) - settings.round;
}

@fragment
fn fragment(in: Vertex) -> @location(0) vec4f {
    // How far it is to the next pixels. Windows has everything around these done for each
    // pixel, whether it's wanted or not, so they're here.
    let steps = mat2x2f(dpdx(in.at), dpdy(in.at));
    let apart = mat2x2f(dpdx(in.from_middle), dpdy(in.from_middle));
    var at = in.at;
    var from_middle = in.from_middle;
    var inside = 1.0;
    var lit = settings.lit;
    if settings.soft == 0.0 {
        let place = settings.origin + at.x * settings.right + at.y * settings.down;
        if any(place < vec2f(-1e-4)) || any(place > vec2f(1.0001)) {
            // Only while cropping, when the area is larger than the photo.
            discard;
        }
    } else {
        // How large one pixel is on the photo there.
        var pixel = vec2f(1.0);
        if TURNS && settings.steep > 0.0 {
            pixel = vec2f(
                length(vec2f(apart[0].x, apart[1].x)),
                length(vec2f(apart[0].y, apart[1].y)),
            );
        }
        let bottom = 0.5 * settings.place.w;
        let below = from_middle.y - bottom;
        if TURNS && settings.mirror > 0.0 {
            // On the floor it gets darker the further down it is.
            let sides = clamp(0.5 - (abs(from_middle.x) - 0.5 * settings.place.z) / pixel.x, 0.0, 1.0);
            let top = clamp(0.5 - (-from_middle.y - bottom) / pixel.y, 0.0, 1.0);
            let left = clamp(1.0 - below / (settings.mirror * settings.place.w), 0.0, 1.0);
            lit *= mix(FLOOR * left * left, 1.0, clamp(0.5 - below / pixel.y, 0.0, 1.0));
            inside = sides * top;
            if below > 0.0 {
                at.y = 2.0 * (settings.seen.y + settings.seen.w) - at.y;
            }
        } else if TURNS && settings.steep > 0.0 {
            // Each edge by itself, because pixels are wider than high or the other way.
            let beyond = (abs(from_middle) - 0.5 * settings.place.zw) / pixel;
            inside = clamp(0.5 - beyond.x, 0.0, 1.0) * clamp(0.5 - beyond.y, 0.0, 1.0);
        } else {
            inside = clamp(0.5 - outside(from_middle), 0.0, 1.0);
        }
    }
    var source: vec3f;
    var place = to_original(at);
    if GLOBES && settings.globe != 0u {
        let seen = look_around(at);
        source = seen.light;
        place = seen.place;
    } else if TURNS && settings.steep > 0.0 {
        source = read_steep(at, steps);
    } else {
        source = read_original(at);
    }
    if EDITS && (settings.flags & HAZE) != 0u {
        source = blurred(source, place);
    }
    var light = source;
    if EDITS && settings.flags != 0u {
        // A little noise hides the steps that stretched tones would have.
        let noise = random(vec3u(vec2u(in.position.xy), 0u));
        let dither = (noise.x + noise.y - 1.0) / 255.0;
        let tone = develop(at, source, place).result + dither;
        light = to_light(clamp(tone, vec3f(0.0), vec3f(1.0)));
    }
    let cover = select(select(0.0, 1.0, settings.part >= 1.0), settings.part, settings.globe != 0u);
    return vec4f(light * settings.part * lit, cover) * inside;
}

// ---- Histogram ----

// Red, green, blue and luminance: 256 counts each, of the result, then of what
// goes into the curves.
@group(0) @binding(5) var<storage, read_write> counts: array<atomic<u32>, 2048>;

fn count(tone: vec3f, first: u32) {
    let bins = vec3u(round(clamp(tone, vec3f(0.0), vec3f(1.0)) * 255.0));
    let y = u32(round(clamp(dot(tone, vec3f(0.23, 0.69, 0.08)), 0.0, 1.0) * 255.0));
    atomicAdd(&counts[first + bins.r], 1u);
    atomicAdd(&counts[first + 256u + bins.g], 1u);
    atomicAdd(&counts[first + 512u + bins.b], 1u);
    atomicAdd(&counts[first + 768u + y], 1u);
}

@compute @workgroup_size(8, 8)
fn histogram(@builtin(global_invocation_id) id: vec3u) {
    if f32(id.x) >= settings.place.z || f32(id.y) >= settings.place.w {
        return;
    }
    let at = (vec2f(id.xy) + 0.5) / settings.place.zw;
    let developed = develop(at, read_original(at), to_original(at));
    count(developed.result, 0u);
    count(developed.before_curves, 1024u);
}
