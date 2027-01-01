// What's around the photos of a collage: the page, white frames, soft shadows and
// words. Everything is an area of one color.

struct Sheet {
    color: vec4f,           // light, and how much of it covers what's below
    middle: vec2f,          // in pixels, as is everything else
    size: vec2f,
    viewport: vec2f,
    turn: vec2f,            // sine and cosine
    words: vec2f,           // how large they are in the texture, if it's words
    round: f32,
    soft: f32,              // how far from its edge a shadow ends
    row: f32,               // where words start in the texture with all of them
}

@group(0) @binding(0) var<storage, read> sheets: array<Sheet>;
@group(0) @binding(1) var words: texture_2d<f32>;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) from_middle: vec2f,
    @location(1) @interpolate(flat) sheet: u32,
}

@vertex
fn vertex(@builtin(vertex_index) corner: u32, @builtin(instance_index) index: u32) -> Vertex {
    let sheet = sheets[index];
    let edge = select(1.0 + sheet.soft, select(0.0, 1.0, sheet.turn.x != 0.0), sheet.words.x > 0.0);
    let from_middle = (vec2f(f32(corner & 1u), f32(corner >> 1u)) - 0.5) * (sheet.size + 2.0 * edge);
    let turned = from_middle * sheet.turn.y + vec2f(-from_middle.y, from_middle.x) * sheet.turn.x;
    let pixel = sheet.middle + turned;
    var out: Vertex;
    out.position = vec4f(pixel / sheet.viewport * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    out.from_middle = from_middle;
    out.sheet = index;
    return out;
}

// How much of a pixel some words cover, or nothing beside them.
fn ink(sheet: Sheet, at: vec2i) -> f32 {
    if any(at < vec2i(0)) || any(at >= vec2i(sheet.words)) {
        return 0.0;
    }
    return textureLoad(words, at + vec2i(0, i32(sheet.row)), 0).r;
}

@fragment
fn fragment(in: Vertex) -> @location(0) vec4f {
    let sheet = sheets[in.sheet];
    var there: f32;
    if sheet.words.x > 0.0 {
        // Between four of them, if they're turned, or larger while a photo moves.
        let place = (in.from_middle / sheet.size + 0.5) * sheet.words - 0.5;
        let corner = vec2i(floor(place + 0.001));
        let part = clamp(place - vec2f(corner), vec2f(0.0), vec2f(1.0));
        let above = mix(ink(sheet, corner), ink(sheet, corner + vec2i(1, 0)), part.x);
        let below = mix(ink(sheet, corner + vec2i(0, 1)), ink(sheet, corner + vec2i(1, 1)), part.x);
        there = mix(above, below, part.y);
    } else {
        let beyond = abs(in.from_middle) - 0.5 * sheet.size + sheet.round;
        let away = length(max(beyond, vec2f(0.0))) + min(max(beyond.x, beyond.y), 0.0) - sheet.round;
        there = clamp(0.5 - away, 0.0, 1.0);
        if sheet.soft > 0.0 {
            there = 1.0 - smoothstep(-sheet.soft, sheet.soft, away);
        }
    }
    let cover = sheet.color.a * there;
    return vec4f(sheet.color.rgb * cover, cover);
}
