// What a photo would look like through a large lens: what isn't as near as what's in focus
// becomes blurred, the more the further from that it is.
//
// Places go from 0 to 1 on the original. Depths go from 0 for the farthest to 1 for the
// nearest, in such a way that the same step always means the same change of blur.

struct Lens {
    size: vec2f,        // of this picture, in pixels
    focus: f32,         // the depth that's sharp
    most: f32,          // how large a dot gets that's as far from that as it can be, in pixels
    level: f32,         // log2 of how many pixels of the original there are for each
    spare: f32,
}

@group(0) @binding(0) var<uniform> lens: Lens;
@group(0) @binding(1) var smooth_clamp: sampler;
@group(0) @binding(2) var photo: texture_2d<f32>;
@group(0) @binding(3) var depths: texture_2d<f32>;

// Somebody isn't flat. This much to both sides of what's in focus is just as sharp.
const SHARP = 0.06;
// How many places around a pixel are looked at, and how many to find out how far that has to go.
const MANY = 112;
const FEW = 24;
const GOLDEN = 2.3999632;   // a turn by this never comes back to where it was

@vertex
fn vertex(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4f {
    return vec4f(f32(corner & 1u) * 4.0 - 1.0, f32(corner >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

fn near_at(at: vec2f) -> f32 { return textureSampleLevel(depths, smooth_clamp, at, 0.0).r; }

// The radius of the dot that something this near becomes.
fn dot_of(near: f32) -> f32 { return max(abs(near - lens.focus) - SHARP, 0.0) * lens.most; }

// Lamps and the sun are brighter than white, which is what makes dots of them.
fn weight(light: vec3f) -> f32 {
    let bright = dot(light, vec3f(0.23, 0.69, 0.08));
    return 1.0 + 6.0 * smoothstep(0.75, 1.0, bright);
}

// The blurred photo, and how many pixels wide the blur is.
@fragment
fn blur(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = position.xy / lens.size;
    let near = near_at(at);
    let own = dot_of(near);
    // What's in front of it may become so large that it covers this.
    var reach = own;
    let front = dot_of(1.0) * f32(lens.focus < 1.0 - SHARP);
    if front > own {
        for (var i = 0; i < FEW; i++) {
            let far = front * sqrt((f32(i) + 0.5) / f32(FEW));
            let angle = f32(i) * GOLDEN;
            let other = near_at(at + far * vec2f(cos(angle), sin(angle)) / lens.size);
            if other > lens.focus { reach = max(reach, min(dot_of(other), front)); }
        }
    }
    let here = textureSampleLevel(photo, smooth_clamp, at, max(lens.level, 0.0)).rgb;
    if reach < 0.5 { return vec4f(here, 0.0); }

    // From one place to the next, in pixels. What's between them isn't left out.
    let apart = reach * sqrt(3.1415927 / f32(MANY));
    let level = max(lens.level + log2(max(0.7 * apart, 1.0)), 0.0);
    var sum = here * weight(here);
    var total = weight(here);
    var covers = 0.0;
    for (var i = 0; i < MANY; i++) {
        let far = reach * sqrt((f32(i) + 0.5) / f32(MANY));
        let angle = f32(i) * GOLDEN;
        let other = at + far * vec2f(cos(angle), sin(angle)) / lens.size;
        let other_near = near_at(other);
        var size = dot_of(other_near);
        // What's behind this can't come over its edge.
        if other_near < near { size = min(size, own); }
        let there = smoothstep(far - 0.5 * apart - 0.5, far + 0.5 * apart + 0.5, size);
        let light = textureSampleLevel(photo, smooth_clamp, other, level).rgb;
        let counts = weight(light);
        // What doesn't reach this place is like what's been found so far.
        sum += mix(sum / total, light, there) * counts;
        total += counts;
        covers += there * f32(other_near > near + SHARP) / f32(MANY);
    }
    return vec4f(sum / total, max(own, 16.0 * covers));
}
