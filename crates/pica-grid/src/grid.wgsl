// Photos are numbered by address: their position in the list, plus an offset that
// changes when the list does. So most keep their address when others are added.
struct Layer {
    viewport: vec2f,
    origin: vec2f,      // top left of the first drawn row, relative to the viewport
    first: u32,         // address of the first drawn photo
    cols: u32,
    cell: f32,
    gap: f32,
    alpha: f32,
    radius: f32,
    time: f32,          // milliseconds
    page: f32,          // page edge in texels
    base: Tiles,        // always covers the screen
    fine: Tiles,        // covers fine_first..fine_end
    fine_first: u32,
    fine_end: u32,
    list_first: u32,    // address of the first entry in sharp and marks
    flags: u32,         // SHARP, MARKED, PLACED, SCATTERED
    badge: f32,         // size of a badge, or zero if cells are too small for them
    outline: f32,       // width of the border around selected photos
    row: f32,           // from one row of squares to the next
    first_place: u32,   // where the first drawn photo is in places
}

const SHARP = 1u;
const MARKED = 2u;
const PLACED = 4u;      // whole photos, each where places says
// They're from anywhere in the list. After its place, each has the slot of its tile,
// or less than zero, then its alpha and the width of its shadow.
const SCATTERED = 8u;

// What's in a mark. The lowest three bits are the number of stars.
const PICK = 8u;
const REJECT = 16u;
const EDITED = 32u;
const SELECTED = 64u;
const DOUBTFUL = 128u;

struct Tiles {
    size: f32,          // tile edge in texels
    per_row: u32,
    per_page: u32,
    capacity: u32,
}

// Two pictures of a photo, and when each was loaded. The first is better.
struct Sharp { now: u32, now_since: f32, old: u32, old_since: f32 }

// A picture is a layer with the middle square of a photo. Or else it's all of it,
// and this is where its shape, its width in texels and its layers are in pieces.
const WHOLE = 0x80000000u;
const SMALLER = 0x40000000u;    // it's in sharp_old, not in sharp_now
const NUMBER = 0x3fffffffu;
const NOWHERE = 0xffffffffu;

@group(0) @binding(0) var<uniform> layer: Layer;
@group(0) @binding(1) var linear_clamp: sampler;
@group(0) @binding(2) var base_tiles: texture_2d_array<f32>;
@group(0) @binding(3) var fine_tiles: texture_2d_array<f32>;
@group(0) @binding(4) var sharp_now: texture_2d_array<f32>;
@group(0) @binding(5) var sharp_old: texture_2d_array<f32>;
@group(0) @binding(6) var<storage, read> sharp: array<Sharp>;
@group(0) @binding(7) var<storage, read> marks: array<u32>;  // one byte each
@group(0) @binding(8) var<storage, read> pieces: array<u32>;
@group(0) @binding(9) var<storage, read> places: array<vec4f>;  // with the gap

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) photo: u32,
    @location(2) @interpolate(flat) size: vec2f,
    @location(3) @interpolate(flat) fade: vec2f,  // now, old
    @location(4) @interpolate(flat) pictures: vec2u,
    @location(5) @interpolate(flat) mark: u32,
    @location(6) @interpolate(flat) alpha: f32,
    @location(7) @interpolate(flat) shadow: f32,
}

@vertex
fn vertex(@builtin(vertex_index) corner: u32, @builtin(instance_index) instance: u32) -> Vertex {
    let at = vec2f(f32(corner & 1u), f32(corner >> 1u));
    var start: vec2f;
    var end: vec2f;
    var more = vec4f(0.0, 1.0, 0.0, 0.0);
    if (layer.flags & SCATTERED) != 0u {
        let place = places[instance * 2u];
        more = places[instance * 2u + 1u];
        start = place.xy;
        end = place.xy + place.zw;
    } else if (layer.flags & PLACED) != 0u {
        let place = places[layer.first_place + instance];
        start = place.xy;
        end = place.xy + place.zw;
    } else {
        let cell = vec2f(f32(instance % layer.cols), f32(instance / layer.cols));
        start = layer.origin + cell * vec2f(layer.cell, layer.row);
        end = layer.origin + vec2f((cell.x + 1.0) * layer.cell, cell.y * layer.row + layer.cell);
    }
    // Whole pixels keep the gaps even at any cell size.
    let top_left = round(start);
    let bottom_right = max(round(end) - layer.gap, top_left + 1.0);
    let pixel = mix(top_left - more.z, bottom_right + more.z, at);

    var out: Vertex;
    out.position = vec4f(pixel / layer.viewport * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    out.uv = (pixel - top_left) / (bottom_right - top_left);
    out.photo = layer.first + instance;
    out.size = bottom_right - top_left;
    out.alpha = layer.alpha * more.y;
    out.shadow = more.z;
    let entry = out.photo - layer.list_first;
    if (layer.flags & SCATTERED) != 0u {
        out.photo = select(NOWHERE, u32(more.x), more.x >= 0.0);
    }
    if (layer.flags & SHARP) != 0u {
        let s = sharp[entry];
        out.fade = clamp((layer.time - vec2f(s.now_since, s.old_since)) / 120.0, vec2f(0.0), vec2f(1.0));
        out.pictures = vec2u(s.now, s.old);
    }
    if (layer.flags & MARKED) != 0u {
        out.mark = (marks[entry / 4u] >> (entry % 4u * 8u)) & 0xffu;
    }
    return out;
}

// Where something is in the middle square of a photo that has this shape. Beyond
// its edges, it's mirrored: until the rest has loaded, that's what looks most
// like it.
fn in_square(uv: vec2f, shape: f32) -> vec2f {
    let at = (uv - 0.5) * vec2f(max(shape, 1.0), max(1.0 / shape, 1.0)) + 0.5;
    return 1.0 - abs(1.0 - (at - 2.0 * floor(at / 2.0)));
}

fn picture_color(picture: u32, uv: vec2f, shape: f32) -> vec3f {
    let size = f32(select(textureDimensions(sharp_now).x, textureDimensions(sharp_old).x, (picture & SMALLER) != 0u));
    var number = picture & NUMBER;
    var at = in_square(uv, shape);
    if (picture & WHOLE) != 0u {
        let whole = bitcast<f32>(pieces[number]);
        let width = f32(pieces[number + 1u]);
        // As much of it as fits.
        at = (uv - 0.5) * vec2f(min(shape / whole, 1.0), min(whole / shape, 1.0)) + 0.5;
        // Neighbors share two columns.
        let x = at.x * width;
        let last = max(ceil((width - 2.0) / (size - 2.0)) - 1.0, 0.0);
        let piece = clamp(floor((x - 1.0) / (size - 2.0)), 0.0, last);
        let left = piece * (size - 2.0);
        at.x = clamp(x - left, 0.5, min(width - left, size) - 0.5) / size;
        number = pieces[number + 2u + u32(piece)];
    }
    if (picture & SMALLER) != 0u {
        return textureSampleLevel(sharp_old, linear_clamp, at, number, 0.0).rgb;
    }
    return textureSampleLevel(sharp_now, linear_clamp, at, number, 0.0).rgb;
}

fn tile_color(texture: texture_2d_array<f32>, tiles: Tiles, photo: u32, uv: vec2f) -> vec3f {
    let slot = photo % tiles.capacity;
    let in_page = slot % tiles.per_page;
    let corner = vec2f(f32(in_page % tiles.per_row), f32(in_page / tiles.per_row)) * tiles.size;
    // Half a texel in from the edge, so neighbors in the page don't bleed in.
    let texel = corner + clamp(uv * tiles.size, vec2f(0.5), vec2f(tiles.size - 0.5));
    let color = textureSampleLevel(texture, linear_clamp, texel / layer.page, slot / tiles.per_page, 0.0);
    // A tile that was never written is transparent.
    return color.rgb + vec3f(0.0176) * (1.0 - color.a);
}

// Distances to shapes, in pixels. Negative is inside. Down is positive.

fn line_distance(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let along = b - a;
    return length(p - a - along * clamp(dot(p - a, along) / dot(along, along), 0.0, 1.0));
}

// By Inigo Quilez.
fn star_distance(at: vec2f, radius: f32) -> f32 {
    let k = vec2f(0.809016994, -0.587785252);
    var p = vec2f(abs(at.x), -at.y);
    p -= 2.0 * max(dot(k, p), 0.0) * k;
    p -= 2.0 * max(dot(vec2f(-k.x, k.y), p), 0.0) * vec2f(-k.x, k.y);
    p = vec2f(abs(p.x), p.y - radius);
    let edge = 0.45 * vec2f(-k.y, k.x) - vec2f(0.0, 1.0);
    let h = clamp(dot(p, edge) / dot(edge, edge), 0.0, radius);
    return length(p - edge * h) * sign(p.y * edge.x - p.x * edge.y);
}

// Paints a shape, on a soft shadow so it can be seen on any photo.
fn paint(color: vec3f, ink: vec3f, distance: f32) -> vec3f {
    let shadow = 0.55 * (1.0 - smoothstep(0.0, layer.badge * 0.3, distance));
    return mix(color * (1.0 - shadow), ink, clamp(0.5 - distance, 0.0, 1.0));
}

fn badges(photo: vec3f, mark: u32, at: vec2f, size: vec2f) -> vec3f {
    var color = photo;
    let unit = layer.badge;
    let far = unit * 0.95;
    let white = vec3f(0.9);
    let first = at - far;
    if (mark & PICK) != 0u && max(first.x, first.y) < unit {
        // A check on #34c759.
        color = paint(color, vec3f(0.129, 0.553, 0.133), length(first) - unit * 0.5);
        let tick = min(
            line_distance(first, unit * vec2f(-0.23, 0.02), unit * vec2f(-0.06, 0.19)),
            line_distance(first, unit * vec2f(-0.06, 0.19), unit * vec2f(0.23, -0.16)));
        color = mix(color, white, clamp(0.5 + unit * 0.065 - tick, 0.0, 1.0));
    }
    if (mark & REJECT) != 0u && max(first.x, first.y) < unit {
        color = paint(color, vec3f(0.09), length(first) - unit * 0.5);
        let cross = min(
            line_distance(first, unit * vec2f(-0.17), unit * vec2f(0.17)),
            line_distance(first, unit * vec2f(-0.17, 0.17), unit * vec2f(0.17, -0.17)));
        color = mix(color, white, clamp(0.5 + unit * 0.065 - cross, 0.0, 1.0));
    }
    if (mark & DOUBTFUL) != 0u && max(first.x, first.y) < unit {
        // #ff9f0a in Display P3, with a minus.
        color = paint(color, vec3f(0.884, 0.369, 0.045), length(first) - unit * 0.5);
        let minus = line_distance(first, unit * vec2f(-0.2, 0.0), unit * vec2f(0.2, 0.0));
        color = mix(color, white, clamp(0.5 + unit * 0.065 - minus, 0.0, 1.0));
    }
    let stars = f32(mark & 7u);
    let below = at.y - (size.y - far);
    if stars > 0.0 && below > -unit {
        // The nearest one is enough.
        let which = clamp(round((at.x - far) / unit), 0.0, stars - 1.0);
        let star = vec2f(at.x - far - which * unit, below - unit * 0.03);
        color = paint(color, white, star_distance(star, unit * 0.52));
    }
    let last = at - (size - far);
    if (mark & EDITED) != 0u && min(last.x, last.y) > -unit {
        // A circle, half of it full.
        let edge = length(last) - unit * 0.4;
        let ring = abs(edge) - unit * 0.05;
        color = paint(color, white, min(ring, max(edge, last.x)));
    }
    return color;
}

@fragment
fn fragment(in: Vertex) -> @location(0) vec4f {
    let shape = select(1.0, in.size.x / in.size.y, (layer.flags & (PLACED | SCATTERED)) != 0u);
    // Around it is its shadow.
    let uv = clamp(in.uv, vec2f(0.0), vec2f(1.0));
    var color = vec3f(0.0);
    if in.fade.x < 1.0 {
        let at = in_square(uv, shape);
        if in.photo == NOWHERE {
            color = vec3f(0.0176);
        } else if in.photo >= layer.fine_first && in.photo < layer.fine_end {
            color = tile_color(fine_tiles, layer.fine, in.photo, at);
        } else {
            color = tile_color(base_tiles, layer.base, in.photo, at);
        }
        if in.fade.y > 0.0 {
            color = mix(color, picture_color(in.pictures.y, uv, shape), in.fade.y);
        }
    }
    if in.fade.x > 0.0 {
        color = mix(color, picture_color(in.pictures.x, uv, shape), in.fade.x);
    }

    var alpha = in.alpha;
    var dark = 0.0;
    let half = in.size * 0.5;
    let p = abs(in.uv * in.size - half);
    if layer.radius > 0.0 || in.shadow > 0.0 {
        let q = p - half + layer.radius;
        let edge = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - layer.radius;
        let inside = clamp(0.5 - edge, 0.0, 1.0);
        if in.shadow > 0.0 {
            let near = 1.0 - clamp(edge / in.shadow, 0.0, 1.0);
            dark = 0.7 * near * near * (1.0 - inside) * in.alpha;
        }
        alpha *= inside;
    }
    if (in.mark & REJECT) != 0u {
        color *= 0.22;
    } else if (in.mark & DOUBTFUL) != 0u {
        color *= 0.5;
    }
    if layer.badge > 0.0 && in.mark != 0u {
        color = badges(color, in.mark, in.uv * in.size, in.size);
    }
    if (in.mark & SELECTED) != 0u {
        // #0084ff in Display P3. Small cells have no room for a border.
        let accent = vec3f(0.041, 0.223, 0.928);
        let inset = min(half.x - p.x, half.y - p.y);
        let border = clamp(layer.outline - inset, 0.0, 1.0);
        color = mix(color, accent, max(border, select(0.0, 0.5, layer.cell < 48.0)));
    }
    return vec4f(color * alpha, alpha + dark);
}
