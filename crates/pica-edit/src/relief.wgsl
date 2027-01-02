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
    spare: vec2f,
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

// Where the photo is hit by a line of sight that's at this depth.
fn sight(at: vec2f, depth: f32) -> vec2f {
    let from_pivot = depth - seen.pivot;
    return (at - 0.5) * (1.0 - seen.closer * from_pivot) + 0.5 + seen.aside * from_pivot;
}

fn near_at(at: vec2f) -> f32 { return textureSampleLevel(depths, smooth_clamp, at, 0.0).r; }

const STEPS = 24;

@fragment
fn relief(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = (position.xy - seen.place.xy) / seen.place.zw;
    // From the eye into the photo, until something is in the way.
    var above = 1.0;
    var below = 0.0;
    for (var j = 1; j <= STEPS; j++) {
        let depth = 1.0 - f32(j) / f32(STEPS);
        if near_at(sight(at, depth)) >= depth {
            below = depth;
            break;
        }
        above = depth;
    }
    for (var j = 0; j < 6; j++) {
        let depth = 0.5 * (above + below);
        if near_at(sight(at, depth)) >= depth { below = depth; } else { above = depth; }
    }
    let depth = 0.5 * (above + below);
    let hit = sight(at, depth);
    // Not by how far its neighbors are on the photo, which can be very far at an edge.
    let size = vec2f(textureDimensions(photo));
    let detail = log2(max(size.x / seen.place.z, 1.0));
    var color = textureSampleLevel(photo, smooth_clamp, hit, detail).rgb;

    // It's the side of something, which the photo doesn't show, if that's higher further on.
    // What's behind it has to be there instead.
    let along = sight(at, 1.0) - sight(at, 0.0);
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
        color = mix(color, textureSampleLevel(photo, smooth_clamp, next, level).rgb, side);
    }
    return vec4f(color * seen.part, select(0.0, 1.0, seen.part >= 1.0));
}
