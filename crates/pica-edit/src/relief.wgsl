// A photo that isn't flat: looked at from somewhere else, what's near moves further than
// what's far away.
//
// Places go from 0 to 1, to the right and down, on the photo as it looks with its edit.
// Depths go from 0 for the farthest to 1 for the nearest.

struct Seen {
    place: vec4f,       // of the photo on its target: left, top, width and height, in pixels
    aside: vec2f,       // how far the nearest moves against the farthest, in photos
    closer: f32,        // and how much it grows against that
    pivot: f32,         // the depth of what stays where it is
    part: f32,          // how much there is of it
    step: f32,          // a pixel of the depths, in photos
    turn: vec2f,        // how far around it somebody is, and how far above, in radians
    around: vec2f,      // the place on the photo that stays where it is then
    thick: f32,         // how far the nearest is from the farthest, in lengths of the photo
    framed: f32,        // how much it covers, or 0 if it goes on beyond its edges
    rim: f32,           // the depth of its edges then
}

@group(0) @binding(0) var<uniform> seen: Seen;
@group(0) @binding(1) var smooth_clamp: sampler;
@group(0) @binding(2) var photo: texture_2d<f32>;
@group(0) @binding(3) var depths: texture_2d<f32>;

// How many pixels of the depths things are wider than they seem.
const SPREAD = 4.0;

@vertex
fn vertex(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4f {
    return vec4f(f32(corner & 1u) * 4.0 - 1.0, f32(corner >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

// ---- Once for each photo ----

// `seen.place` is where the finer depths are on their target, which is all of it.

// Gives depths the edges of the photo. `depths` has those of the model, which are coarse.
@fragment
fn refine(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = position.xy / seen.place.zw;
    let coarse = vec2f(textureDimensions(depths));
    let fine = vec2f(textureDimensions(photo));
    let level = log2(max(fine.x / coarse.x, 1.0));
    let here = sqrt(textureSampleLevel(photo, smooth_clamp, at, max(level - 1.0, 0.0)).rgb);
    var sum = 0.0;
    var weights = 1e-5;
    var low = 1.0;
    var high = 0.0;
    for (var y = -3; y <= 3; y++) {
        for (var x = -3; x <= 3; x++) {
            let away = vec2f(f32(x), f32(y));
            let other = at + away / coarse;
            let depth = textureSampleLevel(depths, smooth_clamp, other, 0.0).r;
            let color = sqrt(textureSampleLevel(photo, smooth_clamp, other, level).rgb);
            let apart = color - here;
            let weight = exp(-dot(apart, apart) * 90.0 - dot(away, away) * 0.14) + 1e-5;
            sum += depth * weight;
            weights += weight;
            low = min(low, depth);
            high = max(high, depth);
        }
    }
    let depth = sum / weights;
    // Nothing is halfway between what's near and what's behind that.
    let range = high - low;
    let part = (depth - low) / max(range, 1e-4);
    let sharp = low + range * smoothstep(0.3, 0.7, part);
    return vec4f(mix(depth, sharp, smoothstep(0.08, 0.2, range)), 0.0, 0.0, 1.0);
}

// Takes what's near a bit further, because the edges of things in a photo are never where
// they should be, and a seam of what's in front would stay behind otherwise.
@fragment
fn spread(@builtin(position) position: vec4f) -> @location(0) vec4f {
    const AROUND = 12;
    let step = 1.0 / seen.place.zw;
    let at = position.xy * step;
    var near = textureSampleLevel(depths, smooth_clamp, at, 0.0).r;
    for (var j = 0; j < AROUND; j++) {
        let angle = f32(j) * (6.2831853 / f32(AROUND));
        let way = vec2f(cos(angle), sin(angle)) * step;
        for (var far = 2.0; far <= SPREAD; far += 2.0) {
            near = max(near, textureSampleLevel(depths, smooth_clamp, at + far * way, 0.0).r);
        }
    }
    return vec4f(near, 0.0, 0.0, 1.0);
}

// ---- For each picture ----

// How far the eye is that goes around a photo, in lengths of the photo.
const EYE = 1.35;

// A line of sight: where it is at the depth that stays where it is, and how much further for
// what's nearer.
struct Sight {
    at: vec2f,
    slope: vec2f,
}

// `View::sight` is the same.
fn sight_of(at: vec2f) -> Sight {
    var sight = Sight(at, seen.aside - seen.closer * (at - 0.5));
    if all(seen.turn == vec2f(0.0)) { return sight; }
    let size = seen.place.zw / max(seen.place.z, seen.place.w);
    let apart = (at - seen.around) * size;
    let s = sin(seen.turn);
    let c = cos(seen.turn);
    // The photo's own directions, as seen from there: to the right, down, and away.
    let right = vec3f(c.x, -s.x * s.y, s.x * c.y);
    let down = vec3f(0.0, c.y, s.y);
    let away = vec3f(-s.x, -c.x * s.y, c.x * c.y);
    let ahead = vec3f(apart, EYE);
    let slope = vec2f(dot(ahead, right), dot(ahead, down)) / dot(ahead, away);
    let eye = -EYE * vec3f(right.z, down.z, away.z);
    sight.at = seen.around + (eye.xy - slope * eye.z) / size;
    // From the front, it has to be the photo.
    sight.slope -= (slope - apart / EYE) * seen.thick / size;
    return sight;
}

fn at_depth(sight: Sight, depth: f32) -> vec2f {
    return sight.at + sight.slope * (depth - seen.pivot);
}

// Beyond its edges, a photo is there once more the other way around, which hardly anybody
// sees while it moves. So it doesn't have to be much larger than the screen.
fn folded(at: vec2f) -> vec2f { return 1.0 - abs(1.0 - abs(at)); }

fn near_at(at: vec2f) -> f32 {
    return textureSampleLevel(depths, smooth_clamp, folded(at), 0.0).r;
}

fn color_at(at: vec2f, level: f32) -> vec3f {
    // With less detail further out.
    let beyond = length(max(abs(at - 0.5) - 0.5, vec2f(0.0))) * vec2f(textureDimensions(photo)).x;
    let least = log2(1.0 + 0.2 * beyond);
    return textureSampleLevel(photo, smooth_clamp, folded(at), max(level, least)).rgb;
}

// Whether a place is on the photo, with edges that are as smooth as a pixel allows.
fn inside(at: vec2f) -> f32 {
    let far = (0.5 - abs(at - 0.5)) / max(fwidth(at), vec2f(1e-6));
    let parts = clamp(far + 0.5, vec2f(0.0), vec2f(1.0));
    return parts.x * parts.y;
}

// The fewest and the most steps into a photo, and how many pixels each can be.
const FEWEST = 24.0;
const MOST = 72.0;
const PIXELS = 4.0;

@fragment
fn relief(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = (position.xy - seen.place.xy) / seen.place.zw;
    let sight = sight_of(at);
    let steps = i32(clamp(length(sight.slope * seen.place.zw) / PIXELS, FEWEST, MOST));
    // From the eye into the photo, until something is in the way.
    var above = 1.0;
    var below = 0.0;
    for (var j = 1; j <= steps; j++) {
        let depth = 1.0 - f32(j) / f32(steps);
        if near_at(at_depth(sight, depth)) >= depth {
            below = depth;
            break;
        }
        above = depth;
    }
    for (var j = 0; j < 6; j++) {
        let depth = 0.5 * (above + below);
        if near_at(at_depth(sight, depth)) >= depth { below = depth; } else { above = depth; }
    }
    let depth = 0.5 * (above + below);
    let hit = at_depth(sight, depth);
    // Not by how far its neighbors are on the photo, which can be very far at an edge.
    let size = vec2f(textureDimensions(photo));
    let detail = log2(max(size.x / seen.place.z, 1.0));
    var color = color_at(hit, detail);

    // It's the side of something, which the photo doesn't show, if that's higher further on.
    // What's behind it has to be there instead.
    let along = sight.slope;
    let far_moves = length(along * seen.place.zw);
    let long = length(along);
    let way = -along / max(long, 1e-6) * seen.step;
    let top = near_at(hit + 2.0 * way);
    let low = min(near_at(hit - (SPREAD + 2.0) * way), depth);
    let side = smoothstep(0.02, 0.08, top - depth) * smoothstep(1.0, 5.0, far_moves * (top - low));
    if side > 0.0 {
        // It goes on like what can be seen next to it, with less and less detail.
        let into = (depth - low) * long / seen.step;
        let blur = 0.5 * into;
        let foot = SPREAD * (depth - low) / max(top - low, 1e-4);
        let level = max(log2(max(blur * seen.step * max(size.x, size.y), 1.0)), detail);
        let next = hit - (foot + blur) * way;
        color = mix(color, color_at(next, level), side);
    }
    if seen.framed == 0.0 {
        return vec4f(color * seen.part, select(0.0, 1.0, seen.part >= 1.0));
    }
    // It's seen through a window, which turns with it.
    return vec4f(color * seen.part, seen.framed) * inside(at_depth(sight, seen.rim));
}
