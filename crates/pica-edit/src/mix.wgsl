// Ways for one picture to become the next. Both are there as they'd be on screen, and
// each way is a fragment shader of its own.
//
// Colors are in tone, as they are in both pictures. Places go from 0 to 1, to the right
// and up. Going back, left and right are swapped, and so a way only has to know one.

struct Mixing {
    corner: vec2f,      // where they go in the target, in pixels
    size: vec2f,
    progress: f32,      // from 0 to 1
    ratio: f32,         // width for each unit of height
    way: f32,           // 1 for the next one, and -1 for the one before
    seed: f32,          // another number each time
    light: f32,
    swing: f32,         // of what hangs on the clothesline
    part: f32,          // how much of a backdrop there is
    spare: f32,
    hole: vec4f,        // where a backdrop isn't seen: left, top, right and bottom, in pixels
}

@group(0) @binding(0) var<uniform> mixing: Mixing;
@group(0) @binding(1) var smooth_clamp: sampler;
@group(0) @binding(2) var before: texture_2d<f32>;
@group(0) @binding(3) var after: texture_2d<f32>;

const PI = 3.141592653589793;

@vertex
fn vertex(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4f {
    return vec4f(f32(corner & 1u) * 4.0 - 1.0, f32(corner >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

// ---- What they share ----

fn start(position: vec4f) -> vec2f {
    let at = (position.xy - mixing.corner) / mixing.size;
    return vec2f(select(at.x, 1.0 - at.x, mixing.way < 0.0), 1.0 - at.y);
}

fn finish(tone: vec3f) -> vec4f {
    let t = clamp(tone, vec3f(0.0), vec3f(1.0));
    let high = pow((max(t, vec3f(0.04045)) + 0.055) / 1.055, vec3f(2.4));
    let light = select(high, t / 12.92, t <= vec3f(0.04045));
    return vec4f(light * mixing.light, 1.0);
}

fn in_picture(at: vec2f) -> vec2f {
    return vec2f(select(at.x, 1.0 - at.x, mixing.way < 0.0), 1.0 - at.y);
}

fn old_at(at: vec2f) -> vec3f {
    return textureSampleLevel(before, smooth_clamp, in_picture(at), 0.0).rgb;
}

fn new_at(at: vec2f) -> vec3f {
    return textureSampleLevel(after, smooth_clamp, in_picture(at), 0.0).rgb;
}

// Half of how wide an edge is that looks smooth, in heights of the screen.
fn edge() -> f32 { return 0.75 / mixing.size.y; }

fn luma(tone: vec3f) -> f32 { return dot(tone, vec3f(0.299, 0.587, 0.114)); }

// The rest of a division, which is never negative.
fn rest(a: f32, b: f32) -> f32 { return a - b * floor(a / b); }

// What's beyond an edge is seen in a mirror there.
fn mirror(at: vec2f) -> vec2f { return 1.0 - abs(1.0 - (at - 2.0 * floor(at / 2.0))); }

fn hash(at: vec2f) -> f32 {
    var p = fract(vec3f(at.xyx) * 0.1031);
    p += dot(p, p.yzx + 33.33);
    return fract((p.x + p.y) * p.z);
}

// From 0 to 1, without steps.
fn noise(at: vec2f) -> f32 {
    let cell = floor(at);
    let f = at - cell;
    let t = f * f * (3.0 - 2.0 * f);
    let low = mix(hash(cell), hash(cell + vec2f(1.0, 0.0)), t.x);
    let high = mix(hash(cell + vec2f(0.0, 1.0)), hash(cell + 1.0), t.x);
    return mix(low, high, t.y);
}

// The same with finer parts in it.
fn clouds(at: vec2f) -> f32 {
    let turned = vec2f(0.8 * at.x - 0.6 * at.y, 0.6 * at.x + 0.8 * at.y);
    return 0.57 * noise(at) + 0.29 * noise(turned * 2.03 + 7.1) + 0.14 * noise(at * 4.1 + 3.7);
}

// How far a place is outside of a box with round corners around the middle.
fn outside(at: vec2f, half_size: vec2f, round: f32) -> f32 {
    let d = abs(at) - half_size + round;
    return length(max(d, vec2f(0.0))) + min(max(d.x, d.y), 0.0) - round;
}

@fragment
fn fade(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = start(position);
    return finish(mix(old_at(at), new_at(at), smoothstep(0.0, 1.0, mixing.progress)));
}

// What's behind a photo that doesn't fill the screen: itself, very small, and smooth
// enough that nobody sees that. `before` is the small one.
@fragment
fn backdrop(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let hole = mixing.hole;
    if all(position.xy > hole.xy) && all(position.xy < hole.zw) { discard; }
    let size = vec2f(textureDimensions(before));
    let pixel = (position.xy - mixing.corner) / mixing.size * size - 0.5;
    let cell = floor(pixel);
    let f = pixel - cell;
    // Sixteen pixels in four reads, as a B-spline.
    let w0 = (1.0 - f) * (1.0 - f) * (1.0 - f) / 6.0;
    let w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    let w3 = f * f * f / 6.0;
    let w2 = 1.0 - w0 - w1 - w3;
    let low = (cell - 0.5 + w1 / (w0 + w1)) / size;
    let high = (cell + 1.5 + w3 / (w2 + w3)) / size;
    let share = w2 + w3;
    let top = mix(textureSampleLevel(before, smooth_clamp, vec2f(low.x, low.y), 0.0).rgb,
        textureSampleLevel(before, smooth_clamp, vec2f(high.x, low.y), 0.0).rgb, share.x);
    let bottom = mix(textureSampleLevel(before, smooth_clamp, vec2f(low.x, high.y), 0.0).rgb,
        textureSampleLevel(before, smooth_clamp, vec2f(high.x, high.y), 0.0).rgb, share.x);
    let noisy = (hash(position.xy) + hash(position.yx + 17.0) - 1.0) / 255.0;
    let color = finish(mix(top, bottom, share.y) * 0.5 + noisy).rgb;
    // Like a photo: a part of it is added to what's there.
    return vec4f(color * mixing.part, select(0.0, 1.0, mixing.part >= 1.0));
}

// ---- Photos that run into each other ----

// Both are seen through the same lens: the closer the change is, the closer that goes,
// until it's over and goes back with the next one.
fn through(at: vec2f, part: f32) -> vec3f {
    let last = old_at((at - 0.5) * mix(1.0, 0.25, part) + 0.5);
    let next = new_at((at - 0.5) * mix(0.25, 1.0, part) + 0.5);
    return mix(last, next, part);
}

// From the bottom to the top.
@fragment
fn rise(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = start(position);
    return finish(through(at, smoothstep(0.0, 1.0, 1.8 * mixing.progress - 0.8 * at.y)));
}

// From the middle to the corners, with an edge like that of a drop.
@fragment
fn bloom(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = start(position);
    let from_middle = (at - 0.5) * vec2f(mixing.ratio, 1.0);
    let corner = 0.5 * length(vec2f(mixing.ratio, 1.0));
    let wave = clouds(from_middle * 3.5 + mixing.seed) - 0.5;
    let soft = 0.45;
    let front = mixing.progress * (1.0 + soft + 0.2) - 0.1;
    let far = length(from_middle) / corner + 0.2 * wave;
    return finish(through(at, smoothstep(0.0, 1.0, (front - far) / soft)));
}

// From right to left, like something poured over it.
@fragment
fn sweep(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = start(position);
    let wave = clouds(vec2f(at.x * mixing.ratio, at.y) * 2.5 + mixing.seed) - 0.5;
    let soft = 0.7;
    let front = mixing.progress * (1.0 + soft + 0.24) - 0.12;
    let part = smoothstep(0.0, 1.0, (front - (1.0 - at.x) + 0.24 * wave) / soft);
    return finish(through(at, part * part * (2.0 - part)));
}

// What's light in one of them pushes the other up.
@fragment
fn melt(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = start(position);
    let part = smoothstep(0.0, 1.0, mixing.progress);
    let push = 0.35;
    let last = old_at(mirror(at - vec2f(0.0, part * push * luma(new_at(at)))));
    let next = new_at(mirror(at + vec2f(0.0, (1.0 - part) * push * luma(old_at(at)))));
    return finish(mix(last, next, part));
}

// A current carries one away and brings the other.
@fragment
fn liquid(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = start(position);
    let place = vec2f(at.x * mixing.ratio, at.y) * 2.2 + mixing.seed;
    let curl = vec2f(clouds(place), clouds(place + 19.7));
    let flow = (curl + 0.35 * clouds(place + 4.0 * curl)) * vec2f(1.0 / mixing.ratio, 1.0);
    let part = smoothstep(0.0, 1.0, mixing.progress);
    let last = old_at(mirror(at + 0.9 * part * flow));
    let next = new_at(mirror(at - 0.9 * (1.0 - part) * flow));
    return finish(mix(last, next, smoothstep(0.2, 0.8, part)));
}

// Through glass with flutes from top to bottom, each of them a lens.
@fragment
fn fluted_glass(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = start(position);
    let count = floor(24.0 * mixing.ratio + 0.5);
    let across = fract(at.x * count) - 0.5;
    let part = smoothstep(0.0, 1.0, mixing.progress);
    // More of the photo in each flute the further it is.
    let bend = across * (1.0 - 0.6 * across * across);
    let last = old_at(mirror(at + vec2f(0.28 * part * bend, 0.0)));
    let next = new_at(mirror(at + vec2f(0.28 * (1.0 - part) * bend, 0.0)));
    let there = sin(PI * part);
    let shade = 1.0 + there * (0.22 * across - 0.5 * pow(2.0 * abs(across), 6.0));
    return finish(mix(last, next, smoothstep(0.15, 0.85, part)) * shade);
}

// Pulled apart from the middle up and down, in threads of different length.
@fragment
fn stretch(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let at = start(position);
    let part = smoothstep(0.0, 1.0, mixing.progress);
    let thread = noise(vec2f(at.x * mixing.ratio * 90.0 + mixing.seed, 0.5))
        + noise(vec2f(at.x * mixing.ratio * 14.0, mixing.seed));
    let from_middle = at.y - 0.5;
    let pull = (0.55 + 0.45 * thread) * 1.1;
    let last = old_at(vec2f(at.x, 0.5 + from_middle * (1.0 - min(pull * part, 0.97))));
    let next = new_at(vec2f(at.x, 0.5 + from_middle * (1.0 - min(pull * (1.0 - part), 0.97))));
    return finish(mix(last, next, smoothstep(0.25, 0.75, part)));
}

// ---- From GL Transitions ----
//
// These are from https://gl-transitions.com, under the MIT license in
// LICENSE-gl-transitions. Who made which is said there.

fn cross2(a: vec2f, b: vec2f) -> f32 { return a.x * b.y - a.y * b.x; }

const BOOK_CURL = 0.45;

// The nearest point of a page that's seen from `eye`: how far that is, where on the page,
// and its angle there. A page is straight at first and then bends. From the side, it's
// seen as a line, in distances from the spine and from the table.
fn hit_page(eye: vec2f, dir: vec2f, a: f32, k: f32, straight: f32, c: vec2f, w: f32) -> vec3f {
    var best = vec3f(-1.0, 0.0, 0.0);
    let d = vec2f(cos(a), sin(a));
    let den = cross2(d, dir);
    if abs(den) > 1e-7 {
        let u = cross2(eye, dir) / den;
        let t = cross2(eye, d) / den;
        if t > 0.0 && u >= 0.0 && u <= straight { best = vec3f(t, u, a); }
    }
    if k != 0.0 {
        let r = 1.0 / k;
        let oc = eye - c;
        let qa = dot(dir, dir);
        let qb = dot(oc, dir);
        let disc = qb * qb - qa * (dot(oc, oc) - r * r);
        if disc >= 0.0 {
            let sq = sqrt(disc);
            for (var i = 0; i < 2; i++) {
                let t = (-qb + select(sq, -sq, i == 0)) / qa;
                if t > 0.0 && (best.x < 0.0 || t < best.x) {
                    let v = (oc + t * dir) * k;
                    var db = atan2(v.x, -v.y) - a;
                    db -= 2.0 * PI * floor((db + PI) / (2.0 * PI));
                    let s = db / k;
                    if s >= 0.0 && s <= w - straight { best = vec3f(t, straight + s, a + db); }
                }
            }
        }
    }
    return best;
}

@fragment
fn book_flip(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let p = mixing.progress;
    let shading = 0.6;
    let light = vec2f(-0.447214, 0.894427);
    let a = PI * p * (0.35 + p * (1.95 - 1.3 * p));
    let lift = sin(a);
    let w = 0.5 * mixing.ratio;
    let x = uv.x * mixing.ratio - w;
    let dist = w * 4.0;
    let eye = vec2f(0.0, dist);
    let dir = vec2f(x, -dist);

    let d = vec2f(cos(a), sin(a));
    var k = -0.5 * lift / (BOOK_CURL * w);
    if abs(k) * BOOK_CURL * w <= 1e-4 { k = 0.0; }
    let bent = k != 0.0;
    let straight = select(w, (1.0 - BOOK_CURL) * w, bent);
    let r = 1.0 / select(1.0, k, bent);
    let c = straight * d + vec2f(-d.y, d.x) * r;
    let bend = straight * d;
    let half_way = a + 0.5 * k * (w - straight);
    let end = a + k * (w - straight);
    let middle = select(bend, c + vec2f(sin(half_way), -cos(half_way)) * r, bent);
    let last = select(bend, c + vec2f(sin(end), -cos(end)) * r, bent);

    let aa = 2.0 * edge() * min(20.0 * lift, 1.0);
    var page = vec3f(0.0);
    var m = 0.0;
    let hit = hit_page(eye, dir, a, k, straight, c, w);
    if hit.x > 0.0 {
        let u = hit.y;
        let b = hit.z;
        let pt = eye + hit.x * dir;
        let y = clamp(0.5 + (uv.y - 0.5) * hit.x, 0.0, 1.0);
        let edge_x = last.x * dist / max(dist - last.y, 1e-4);
        m = 1.0;
        if aa > 0.0 && u > select(0.5 * w, straight, bent) {
            m = clamp(abs(x - edge_x) / aa, 0.0, 1.0);
        }
        let normal = vec2f(-sin(b), cos(b));
        let front = dot(normal, eye - pt) > 0.0;
        if front {
            page = old_at(vec2f(clamp(w + u, w, mixing.ratio) / mixing.ratio, y));
        } else {
            page = new_at(vec2f(clamp(w - u, 0.0, w) / mixing.ratio, y));
        }
        let diffuse = max(dot(select(-normal, normal, front), light), 0.0) / light.y;
        var shade = mix(1.0, 0.25 + 0.75 * diffuse, shading);
        shade *= 1.0 - 0.35 * shading * lift * exp(-u / (0.04 * w));
        page *= shade;
        if m >= 1.0 { return finish(page); }
    }

    var color = new_at(uv);
    if x < 0.0 { color = old_at(uv); }
    let to_edge = last - vec2f(x, 0.0);
    let cos_edge = to_edge.x / max(length(to_edge), 1e-6);
    let blocked = 0.5 * abs(select(-1.0, 1.0, x < 0.0) - cos_edge);
    let slope = -light.x / light.y;
    let reach = vec3f(bend.x, middle.x, last.x) + slope * vec3f(bend.y, middle.y, last.y);
    let lo = min(0.0, min(reach.x, min(reach.y, reach.z)));
    let hi = max(0.0, max(reach.x, max(reach.y, reach.z)));
    let soft = max(0.25 * last.y, 1e-5);
    let thrown = clamp(min(x - lo, hi - x) / soft + 0.5, 0.0, 1.0) * min(4.0 * lift, 1.0);
    let shadow = max(0.5 * blocked * blocked * (3.0 - 2.0 * blocked), 0.85 * thrown);
    color *= 1.0 - shading * shadow;
    return finish(mix(color, page, m));
}

@fragment
fn card_swipe(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let p = mixing.progress;
    let round = 0.045;
    // The card goes to the left, where the next one comes from the right.
    let d = vec2f(-0.970143, 0.242536);
    let frame = vec2f(mixing.ratio, 1.0);
    let q = (uv - 0.5) * frame;
    let b = 0.5 * frame;
    let aa = 1.5 * edge();

    let h = clamp((p - 0.2) / 0.8, 0.0, 1.0);
    let k = 1.0 - h * h * (3.0 - 2.0 * h);
    let scale = 1.0 - 0.15 * k;
    let below = outside(q, b * scale, round * min(1.0, 12.0 * k));
    let there = clamp(0.5 - below / max(aa * min(1.0, 40.0 * k), 1e-6), 0.0, 1.0);
    let next = new_at(clamp(0.5 + (uv - 0.5) / scale, vec2f(0.0), vec2f(1.0)));
    var color = mix(vec3f(0.06, 0.06, 0.07), next * (1.0 - 0.35 * k * k), there);

    let t = clamp(p / 0.75, 0.0, 1.0);
    let lift = smoothstep(0.0, 0.15, p);
    let u = min(t / 0.7, 1.0);
    let a = 0.65 * u * u * (3.0 - 2.0 * u);
    let pivot = vec2f(0.0, -1.1);
    let ca = cos(a);
    let sa = sin(a);
    let swung = pivot + mat2x2f(ca, sa, -sa, ca) * -pivot;
    let far = 2.0 * length(b) + length(swung) + 0.3;
    let shift = d * far * t * t * (0.4 + 0.6 * t);
    let unrotate = mat2x2f(ca, -sa, sa, ca);
    let r = unrotate * (q - shift - pivot) + pivot;

    let dark = 0.6 * lift * (1.0 - t);
    if dark > 0.0 {
        let rs = unrotate * (q - (0.03 * d + vec2f(0.0, -0.03)) * lift - shift - pivot) + pivot;
        color *= 1.0 - dark * (1.0 - smoothstep(-0.05, 0.08, outside(rs, b, round * lift)));
    }
    let above = outside(r, b, round * lift);
    let cover = clamp(0.5 - above / max(aa * min(1.0, 40.0 * lift), 1e-6), 0.0, 1.0);
    return finish(mix(color, old_at(clamp(r / frame + 0.5, vec2f(0.0), vec2f(1.0))), cover));
}

const ROPE = 0.0055;
const PIN = vec2f(0.021, 0.072);
const PIN_Y = -0.01;
const PIN_X = 0.32;
const WALL = 0.14;

// Where a ray meets a print that hangs at `cx` and is swung back by `psi` around its top
// edge: how far across, how far down from that edge, and how long the ray is.
fn hit_print(o: vec3f, d: vec3f, cx: f32, psi: f32) -> vec3f {
    let down = vec3f(0.0, -cos(psi), -sin(psi));
    let n = vec3f(0.0, sin(psi), -cos(psi));
    let p0 = vec3f(cx, 0.5, 0.0);
    let t = dot(p0 - o, n) / dot(d, n);
    let q = o + d * t - p0;
    return vec3f(q.x, dot(q, down), t);
}

fn bend_shift(v: f32, bend: f32) -> f32 {
    let h = clamp(v, 0.0, 1.0);
    return bend * h * (0.6 + 0.4 * h);
}

fn off_paper(uv: vec2f, bend: f32) -> f32 {
    let q = abs(vec2f(uv.x - bend_shift(uv.y, bend), uv.y - 0.5)) - vec2f(0.5 * mixing.ratio, 0.5);
    return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0);
}

fn off_pin(uv: vec2f) -> f32 {
    return outside(vec2f(abs(uv.x) - PIN_X * mixing.ratio, uv.y - PIN_Y), PIN, 0.012);
}

fn hang(under: vec3f, h: vec3f, is_old: bool, bend: f32, psi: f32, aa: f32, vis: f32) -> vec3f {
    let lp = h.xy;
    let cover = clamp(0.5 - off_paper(lp, bend) / (h.z * aa), 0.0, 1.0);
    if cover <= 0.0 { return under; }
    let st = clamp(vec2f((lp.x - bend_shift(lp.y, bend)) / mixing.ratio + 0.5, 1.0 - lp.y),
        vec2f(0.0), vec2f(1.0));
    var c = new_at(st);
    if is_old { c = old_at(st); }
    var shade = 1.0 - 1.2 * abs(sin(psi)) * lp.y - 0.35 * abs(bend) * lp.y;
    shade -= 0.35 * vis * (1.0 - smoothstep(-0.004, 0.012, off_pin(lp - vec2f(0.006, 0.01))));
    return mix(under, c * clamp(shade, 0.0, 1.0), cover);
}

fn pin(under: vec3f, h: vec3f, aa: f32, vis: f32) -> vec3f {
    let lp = h.xy;
    let cover = vis * clamp(0.5 - off_pin(lp) / (h.z * aa), 0.0, 1.0);
    if cover <= 0.0 { return under; }
    let k = clamp((abs(lp.x) - PIN_X * mixing.ratio) / PIN.x, -1.0, 1.0);
    let bulge = sqrt(1.0 - k * k);
    let y = lp.y - PIN_Y;
    let spring = 1.0 - smoothstep(0.004, 0.007, abs(y + 0.02));
    var c = mix(vec3f(0.84, 0.68, 0.47) * (0.62 + 0.45 * bulge),
        vec3f(0.3, 0.31, 0.33) * (0.6 + 0.8 * bulge), spring);
    c *= 1.0 - 0.3 * (1.0 - smoothstep(0.002, 0.005, abs(y - 0.012)));
    return mix(under, c, cover);
}

@fragment
fn clothesline(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let p = mixing.progress;
    let toward_light = vec3f(-0.28, 0.48, 0.83);
    let focal = 2.0;

    let back = smoothstep(0.0, 0.3, p) * (1.0 - smoothstep(0.6, 1.0, p));
    let zoom = mix(1.0, 0.72, back);
    let vis = smoothstep(0.0, 0.35, back);
    let o = vec3f(0.0, 0.05 * back, focal / zoom);
    let d = vec3f((uv - 0.5) * vec2f(mixing.ratio, 1.0), -focal);
    let aa = max(1.5 * edge() * min(1.0, 40.0 * back), 1e-6);

    let u = clamp((p - 0.1) / 0.76, 0.0, 1.0);
    let m = u * u * u * (u * (u * 6.0 - 15.0) + 10.0);
    let speed = 16.0 * u * u * (1.0 - u) * (1.0 - u);
    let spacing = mixing.ratio + 0.35;
    let old_x = -spacing * m;
    let new_x = spacing * (1.0 - m);
    let bend = 0.325 * mixing.swing;
    let psi = 0.225 * speed;
    let hit_old = hit_print(o, d, old_x, psi);
    let hit_new = hit_print(o, d, new_x, psi);

    var col = vec3f(0.86, 0.84, 0.8);
    let covered = max(clamp(0.5 - off_paper(hit_old.xy, bend) / (hit_old.z * aa), 0.0, 1.0),
        clamp(0.5 - off_paper(hit_new.xy, bend) / (hit_new.z * aa), 0.0, 1.0));
    col *= mix(1.0, back, covered);
    if back > 0.0 {
        let w = o + d * ((o.z + WALL) / focal);
        let of_old = hit_print(w, toward_light, old_x, psi);
        let of_new = hit_print(w, toward_light, new_x, psi);
        var sh = 1.0 - smoothstep(-0.025, 0.025,
            min(off_paper(of_old.xy, bend), off_paper(of_new.xy, bend)));
        sh = max(sh, 1.0 - smoothstep(-0.012, 0.02, min(off_pin(of_old.xy), off_pin(of_new.xy))));
        let ry = w.y + toward_light.y * (WALL / toward_light.z) - (0.5 - 0.012);
        sh = max(sh, 0.8 * (1.0 - smoothstep(0.0, 0.012, abs(ry))));
        let fall = 0.1 * clamp(length(w.xy - vec2f(-0.4 * mixing.ratio, 0.6))
            / (1.2 * mixing.ratio + 0.6), 0.0, 1.0);
        col *= (1.0 - 0.42 * vis * sh) * (1.0 - fall * vis);
    }
    col = hang(col, hit_old, true, bend, psi, aa, vis);
    col = hang(col, hit_new, false, bend, psi, aa, vis);
    if vis > 0.0 {
        let tl = (o.z - 0.004) / focal;
        let ly = o.y + d.y * tl - (0.5 - 0.012);
        let cover = vis * clamp(0.5 - (abs(ly) - ROPE) / (tl * aa), 0.0, 1.0);
        if cover > 0.0 {
            let k = clamp(ly / ROPE, -1.0, 1.0);
            let lx = o.x + d.x * tl + spacing * m;
            let strand = 0.88 + 0.12 * sin((lx + ly * 0.6) * 360.0);
            let rope = vec3f(0.42, 0.34, 0.26) * (0.7 + 0.45 * sqrt(1.0 - k * k) + 0.15 * k) * strand;
            col = mix(col, rope, cover);
        }
        col = pin(col, hit_old, aa, vis);
        col = pin(col, hit_new, aa, vis);
    }
    return finish(col);
}

const KNOCK = 0.2;
const LEAN = 0.8;
const NEAR = 0.8;

// From 0, standing, to 1, lying flat.
fn fall_time(j: f32, n: f32) -> f32 {
    let d = 1.0 / (1.0 + (n - 1.0) * KNOCK);
    return clamp((mixing.progress - j * KNOCK * d) / d, 0.0, 1.0);
}

// Where a slat is seen at a place: across it, how high on it, how far it fell, and its
// angle. That's below 0 where it isn't seen.
fn slat_point(j: f32, n: f32, w: f32, xc: f32, y: f32) -> vec4f {
    let none = vec4f(0.0, 0.0, -1.0, 0.0);
    if j < 0.0 || j > n - 1.0 { return none; }
    let t = fall_time(j, n);
    if t >= 1.0 { return none; }
    let a = 0.5 * PI * t * (0.2 + 0.8 * t);
    let c = cos(a);
    let s = sin(a);
    let eye = vec3f((j + 0.5) * w, 0.5 * c, -1.0 / NEAR);
    let dir = vec3f(xc, y, 0.0) - eye;
    let den = dir.z * c - dir.y * s;
    if den <= 0.0 { return none; }
    let r = (eye.y * s - eye.z * c) / den;
    let hit = eye + r * dir;
    let h = hit.y * c + hit.z * s;
    if r <= 0.0 || h < 0.0 { return none; }
    let side = LEAN * w * min(t / KNOCK, 1.0) * h;
    return vec4f(hit.x - side - j * w, h, t, a);
}

fn slat(under: vec3f, j: f32, pt: vec4f, front: vec4f, w: f32) -> vec3f {
    let t = pt.z;
    if t < 0.0 { return under; }
    let s = sin(pt.w);
    let d = min(pt.x, w - pt.x);
    var m = select(0.0, 1.0, d >= 0.0 && pt.y <= 1.0);
    if t > 0.0 {
        let e = 2.0 * edge() * min(10.0 * t, 1.0) * (1.0 + NEAR * pt.y * s);
        m = clamp(d / e + 0.5, 0.0, 1.0)
            * clamp((1.0 - pt.y) * max(cos(pt.w), 0.05) / e + 0.5, 0.0, 1.0);
    }
    if m <= 0.0 { return under; }
    // The next photo comes from the right, so that's where it starts.
    let sx = (j * w + clamp(pt.x, 0.0, w)) / mixing.ratio;
    let img = old_at(vec2f(1.0 - sx, min(pt.y, 1.0)));
    var shade = 1.0 - 0.6 * s * (0.4 + 0.6 * pt.y);
    if front.z >= 0.0 && front.z < t && front.x < 0.0 {
        let reach = clamp(1.0 - (front.y - 1.0) / 0.05, 0.0, 1.0);
        shade *= 1.0 - 0.36 * exp(front.x / (0.15 * w)) * reach * min((t - front.z) / KNOCK, 1.0);
    }
    return mix(under, img * shade, m);
}

@fragment
fn domino_fall(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let n = 12.0;
    let w = mixing.ratio / n;
    let xc = (1.0 - uv.x) * mixing.ratio;
    let col = clamp(floor(xc / w), 0.0, n - 1.0);
    let t0 = fall_time(col, n);
    var color = new_at(uv) * (1.0 - 1.44 * t0 * (1.0 - t0) * exp(-40.0 * uv.y));
    let here = slat_point(col, n, w, xc, uv.y);
    color = slat(color, col - 1.0, slat_point(col - 1.0, n, w, xc, uv.y), here, w);
    color = slat(color, col, here, slat_point(col + 1.0, n, w, xc, uv.y), w);
    return finish(color);
}

const ECHOES = 4.0;
const TRAIL = 0.25;

fn past(s: f32, x: f32) -> f32 {
    let inside = clamp((s - x) / (2.0 * edge() / mixing.ratio) + 0.5, 0.0, 1.0);
    return select(select(inside, 0.0, x >= 1.0), 1.0, x <= 0.0);
}

fn edge_at(t: f32) -> f32 { return smoothstep(0.0, 1.0, t); }

fn echo_step(uv: vec2f, s: f32, shift: vec2f, j: f32, t0: f32) -> vec3f {
    let lag = TRAIL / ECHOES;
    let e0 = edge_at(t0 + j * lag);
    let e1 = edge_at(t0 + (j + 1.0) * lag);
    let a = old_at(mirror(uv - shift * e0));
    let b = new_at(mirror(uv - shift * (e1 - 1.0)));
    let c = mix(b, a, pow((j + 0.5) / ECHOES, 1.5));
    return c * (1.0 - 0.25 * exp(-max(e1 - s, 0.0) / 0.02) * min((e1 - e0) / 0.02, 1.0));
}

@fragment
fn echo_slide(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let p = mixing.progress;
    let shift = vec2f(-1.0, 0.0);
    // Along the way: 0 is where the next one comes from.
    let s = 1.0 - uv.x;
    let lag = TRAIL / ECHOES;
    let t0 = select(p * (1.0 + TRAIL) - TRAIL, 1.0, p >= 1.0);
    let coming = edge_at(t0);
    let leaving = edge_at(t0 + TRAIL);
    let w_in = 1.0 - past(s, coming);
    let w_out = past(s, leaving);
    let gap = max(1.0 - w_in - w_out, 0.0);
    var c = vec3f(0.0);
    if gap > 0.0 {
        var jf = 0.0;
        for (var m = 1.0; m < ECHOES; m += 1.0) { jf += past(s, edge_at(t0 + m * lag)); }
        let j = floor(jf);
        c = echo_step(uv, s, shift, j, t0);
        if jf > j { c = mix(c, echo_step(uv, s, shift, j + 1.0, t0), jf - j); }
        c *= gap;
    }
    if w_in > 0.0 { c += w_in * new_at(mirror(uv - shift * (coming - 1.0))); }
    if w_out > 0.0 { c += w_out * old_at(mirror(uv - shift * leaving)); }
    return finish(c);
}

fn hash1(n: f32) -> f32 {
    var m = fract(n * 0.1031);
    m *= m + 33.33;
    m *= m + m;
    return fract(m);
}

// The four shapes of a glider, in 4 by 4 cells. Every four steps, it has moved one cell to
// the right and down.
fn alive(cell: vec2f, phase: f32) -> f32 {
    if any(cell < vec2f(0.0)) || any(cell > vec2f(3.0)) { return 0.0; }
    var shapes = array<u32, 4>(1858u, 9808u, 25920u, 27680u);
    let bit = u32(cell.y + 0.5) * 4u + u32(cell.x + 0.5);
    return f32((shapes[u32(phase + 0.5)] >> bit) & 1u);
}

@fragment
fn gliders(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let p = mixing.progress;
    let rows = 12.0;
    let cols = floor(rows * mixing.ratio + 0.5);
    let cell = vec2f(min(floor(uv.x * cols), cols - 1.0),
        rows - 1.0 - min(floor(uv.y * rows), rows - 1.0));
    let f = fract(uv * vec2f(cols, rows));
    let lane = 4.0 * floor((cell.x - cell.y + 2.0) / 4.0);
    let m = select(-lane - 4.0, -4.0, lane >= 0.0);
    let b0 = vec2f(lane + m, m);
    let begin = 0.17 * hash1(lane + 11.0 + floor(mixing.seed * 7.0));
    let gens = 4.0 * min(cols, rows) + 22.0;
    let gen = 3.0 + (p - begin) / (0.95 - begin) * (gens - 3.0);

    var born = 1e4;
    for (var j = 0; j < 4; j++) {
        let k = cell.y - b0.y - 3.0 + f32(j);
        for (var q = 0; q < 4; q++) {
            if k >= 0.0 && alive(cell - b0 - k, f32(q)) > 0.5 {
                born = min(born, 4.0 * k + f32(q));
            }
        }
    }
    let gc = floor(gen);
    let kc = floor(gc / 4.0);
    var live = 0.0;
    if gen >= 0.0 { live = alive(cell - b0 - kc, gc - 4.0 * kc); }
    let env = smoothstep(0.0, 0.04, p) * (1.0 - smoothstep(0.94, 1.0, p));

    var col = old_at(uv);
    if born <= gen { col = new_at(uv); }
    let age = clamp((gen - born) / 12.0, 0.0, 1.0);
    col *= 1.0 + 0.35 * (1.0 - age) * step(born, gen) * env;
    let size = vec2f(mixing.ratio / cols, 1.0 / rows) * 1080.0;
    let e = min(f, 1.0 - f) * size;
    col *= 1.0 - 0.25 * env * clamp(1.2 - min(e.x, e.y), 0.0, 1.0);
    let inner = abs(f - 0.5) * size;
    let sq = clamp(0.5 / rows * 1080.0 * 0.86 - max(inner.x, inner.y), 0.0, 1.0);
    let glow = mix(vec3f(1.0, 0.95, 0.7), col * 1.8, 0.25);
    return finish(mix(col, glow, 0.85 * live * sq * env));
}

fn box_shadow(p: vec2f, half_size: vec2f, blur: f32) -> f32 {
    return 1.0 - smoothstep(-blur, blur, outside(p, half_size, 0.0));
}

@fragment
fn grid_flip(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let p = mixing.progress;
    let pause = 0.1;
    let light = vec2f(-0.45, 0.3);
    let grid = vec2f(max(floor(4.0 * mixing.ratio + 0.5), 2.0), 4.0);
    let frame = vec2f(mixing.ratio, 1.0);
    let tile = frame / grid;
    let cell = clamp(floor(uv * grid), vec2f(0.0), grid - 1.0);
    let pos = uv * frame;
    let open = smoothstep(0.0, pause, p) * (1.0 - smoothstep(1.0 - pause, 1.0, p));
    let small = min(tile.x, tile.y);
    let gap = 0.05 * small * open;
    let half_tile = 0.5 * tile - gap;
    let eye = 2.2 * max(tile.x, tile.y);
    let pp = 0.6 * pause;
    let turned = clamp((p - pp) / (1.0 - 2.0 * pp), 0.0, 1.0);
    let soft = 1.2 * edge();

    var c1 = vec3f(0.0);
    var c2 = vec3f(0.0);
    var m1 = 0.0;
    var m2 = 0.0;
    var z1 = 1e9;
    var z2 = 1e9;
    var rest1 = true;
    var rest2 = true;
    var on_back = 0.0;
    var on_tiles = 0.0;
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let nc = cell + vec2f(f32(i), f32(j));
            if any(nc < vec2f(0.0)) || any(nc > grid - 1.0) { continue; }
            // From the upper right, where the next photo comes from, with some disorder.
            let wave = (grid.x - 1.0 - nc.x + grid.y - 1.0 - nc.y) / (grid.x + grid.y - 2.0);
            let order = mix(wave, hash(nc + 7.31 + mixing.seed), 0.12);
            let x = clamp((turned - order * 0.55) / 0.45, 0.0, 1.0);
            let t = mix(x, x * x * (3.0 - 2.0 * x), 0.7);
            let is_still = t <= 0.0 || t >= 1.0;
            var ca = cos(PI * t);
            var sa = sin(PI * t);
            if is_still {
                ca = select(-1.0, 1.0, t <= 0.0);
                sa = 0.0;
            }
            let center = (nc + 0.5) * tile;
            let q = pos - center;
            let lift = 0.05 * open * small + 0.35 * half_tile.x * sa;
            let sh = box_shadow(q + light * lift, vec2f(half_tile.x * abs(ca) + 0.5 * lift, half_tile.y),
                0.01 * small + 0.5 * lift + 1e-5);
            on_back = 1.0 - (1.0 - on_back) * (1.0 - 0.45 * open * sh);
            on_tiles = max(on_tiles, 0.45 * sa * sa * sh);

            let den = eye * ca - q.x * sa;
            if abs(den) < 1e-6 { continue; }
            let s = eye * ca / den;
            if s <= 0.0 { continue; }
            let hit = vec3f(s * q.x, s * q.y, eye * (1.0 - s));
            let u = hit.x * ca - hit.z * sa;
            let xa = half_tile.x * ca * eye / (eye + half_tile.x * sa);
            let xb = -half_tile.x * ca * eye / (eye - half_tile.x * sa);
            let dx = min(q.x - min(xa, xb), max(xa, xb) - q.x);
            let dy = (half_tile.y - abs(hit.y)) / s;
            let e = max(min(soft, gap), soft * min(8.0 * sa, 1.0));
            let m = clamp(min(dx, dy) / max(2.0 * e, 1e-6) + 0.5, 0.0, 1.0);
            if m <= 0.0 { continue; }
            let front = ca > 0.0;
            let src = (center + vec2f(select(-u, u, front), hit.y)) / frame;
            var col = new_at(src);
            if front { col = old_at(src); }
            if !is_still {
                let lit = abs(ca) + select(-sa, sa, front) * light.x;
                col *= mix(0.35, 1.0, clamp(lit, 0.0, 1.0)) + 0.25 * max(lit - 1.0, 0.0);
                col += 0.12 * sa * (1.0 - smoothstep(0.0, 3.0 * soft, min(dx, dy)));
            }
            if s < z1 {
                c2 = c1; m2 = m1; z2 = z1; rest2 = rest1;
                c1 = col; m1 = m; z1 = s; rest1 = is_still;
            } else if s < z2 {
                c2 = col; m2 = m; z2 = s; rest2 = is_still;
            }
        }
    }
    if rest2 { c2 *= 1.0 - on_tiles; }
    if rest1 { c1 *= 1.0 - on_tiles; }
    return finish(mix(mix(vec3f(0.0), c2, m2), c1, m1));
}

fn beat(t0: f32, d: f32) -> f32 {
    let bounce = 0.9;
    let x = clamp((mixing.progress - t0) / d, 0.0, 1.0) - 1.0;
    return 1.0 + x * x * ((1.0 + bounce) * x + bounce);
}

// From the smaller versions of the last photo.
fn old_small(at: vec2f, level: f32) -> vec3f {
    return textureSampleLevel(before, smooth_clamp, in_picture(at), level).rgb;
}

@fragment
fn multitude(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let progress = mixing.progress;
    let e = beat(0.04, 0.17) + beat(0.22, 0.17) + beat(0.42, 0.17) + beat(0.62, 0.16);
    let settle = clamp((1.0 - progress) / 0.17, 0.0, 1.0);
    let punch = 0.05 * smoothstep(0.77, 0.83, progress) * settle * settle * settle;
    let p = (uv - 0.5) * (1.0 - punch) + 0.5;

    // Three times as many each way keeps the one in the middle whole.
    let s = exp(e * log(3.0));
    let g = (p - 0.5) * s + 0.5;
    let n = floor(g - 0.5);
    var w = g - 0.5 - n;
    w = mix(smoothstep(vec2f(0.1), vec2f(0.9), w), w, smoothstep(2.0, 4.0, e));

    let a = old_small(fract(g), max(log2(s), 0.0));
    var b = vec3f(0.0);
    for (var j = 0; j < 4; j++) {
        for (var i = 0; i < 4; i++) {
            let o = vec2f(f32(i), f32(j));
            let q = 0.5 * mix(1.0 - w, w, step(vec2f(1.5), o));
            b += q.x * q.y * new_at(1.0 - abs(1.0 - abs((n - 0.25 + 0.5 * o) / s + 0.5)));
        }
    }
    let m = old_small(vec2f(0.5), 20.0);
    var d = (a - m) * mix(1.0, 0.35, smoothstep(2.0, 4.0, e));
    d = mix(d, vec3f(luma(d)), 0.4);
    var c = mix(a, b + d, smoothstep(0.3, 2.0, e));
    c = mix(c, new_at(1.0 - abs(1.0 - abs(p))), smoothstep(0.78, 0.86, progress));
    return finish(c);
}

// `gen` is how often it has been copied, from 0 to 1.
fn copy_of(uv: vec2f, gen: f32, k: f32, is_new: bool) -> vec3f {
    let toner = vec3f(0.07, 0.07, 0.08);
    let frame = vec2f(mixing.ratio, 1.0);
    let a = (hash(vec2f(k, 3.0)) - 0.5) * 0.09 * gen;
    let off = (vec2f(hash(vec2f(k, 7.0)), hash(vec2f(k, 9.0))) - 0.5) * 0.07 * gen;
    let z = 1.0 - 0.05 * gen;
    let p = mat2x2f(cos(a), sin(a), -sin(a), cos(a)) * ((uv - 0.5) * frame) / z;
    let s = p / frame + 0.5 + off;
    var c = old_at(mirror(s));
    if is_new { c = new_at(mirror(s)); }
    let o = max(-s, s - 1.0);
    let beyond = smoothstep(-0.004, 0.004, max(o.x, o.y));
    let w = mix(0.5, 0.07, gen);
    let cell = uv * frame;
    let grain = hash(floor(cell * 420.0) + k) - 0.5;
    let bw = smoothstep(0.52 - w, 0.52 + w, luma(c) + 0.18 * gen * grain);
    var col = mix(c, mix(toner, vec3f(0.97, 0.97, 0.95), bw), smoothstep(0.0, 0.7, gen));
    col = mix(col, toner, beyond * smoothstep(0.0, 0.3, gen));
    col = mix(col, toner, step(1.0 - 0.012 * gen, hash(floor(cell * 260.0) + k * 13.0)));
    let streak = smoothstep(0.985, 1.0, hash(vec2f(floor(uv.x * 400.0), k))) * gen;
    return mix(col, toner, 0.6 * streak);
}

@fragment
fn photocopy(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let p = mixing.progress;
    let n = 4.0;
    let s = p * 2.0 * n;
    let k = floor(s);
    let f = fract(s);
    let stepped = (k + smoothstep(0.0, 0.25, f)) / n;
    let is_new = p >= 0.5;
    let gen = min(select(stepped, 2.0 - stepped, is_new) * 0.8, 1.0);
    let col = copy_of(uv, gen, select(k + 1.0, 2.0 * n - k, is_new), is_new);
    let flash = (1.0 - smoothstep(0.0, 0.25, f)) * smoothstep(0.0, 0.03, f) * sin(PI * p);
    return finish(mix(col, vec3f(0.86, 1.0, 0.9), 0.55 * flash));
}

const FOOT = 0.12;
const LANES = 9.0;

fn rainbow(x: f32) -> vec3f {
    var c = mix(vec3f(0.46, 0.13, 0.83), vec3f(0.1, 0.68, 0.94), clamp(x * 3.0, 0.0, 1.0));
    c = mix(c, vec3f(0.2, 0.76, 0.36), clamp(x * 6.0 - 2.0, 0.0, 1.0));
    c = mix(c, vec3f(1.0, 0.84, 0.16), clamp(x * 6.0 - 3.0, 0.0, 1.0));
    return mix(c, vec3f(0.94, 0.17, 0.24), clamp(x * 3.0 - 2.0, 0.0, 1.0));
}

fn delay(id: f32) -> f32 { return 0.55 * id / LANES + 0.45 * fract(id * 0.618 + 0.3); }

fn lane(id: f32, width: f32, r: f32, a: f32, span: vec2f, last: vec3f, next: vec3f) -> vec3f {
    let aa = 2.0 * edge();
    let clear = 0.08;
    let streak = 0.8;
    let mid = (id + 0.5) * width;
    let h = width * 0.5;
    let side = r - mid;
    let s = 0.7 * 0.45;
    let clock = mixing.progress * (1.0 - s + s * (span.y - span.x));
    let t = clamp((clock - s * (clamp(delay(id), span.x, span.y) - span.x)) / (1.0 - s), 0.0, 1.0);
    let e = t * (0.6 + t * (0.7 - 0.3 * t));
    let enter = max(asin(min(FOOT / (mid + h + aa), 1.0)),
        acos(min(0.5 * mixing.ratio / max(mid - h - aa, 1e-3), 1.0))) - 0.02 - aa / mid;
    let trail = max(2.0 * streak * (1.0 - clear), 1.1 * h / mid);
    let head = enter + e * (PI - 2.0 * enter + trail);
    let along = (a - head) * mid + h;
    let cap = length(vec2f(max(along, 0.0), side)) - h + min(along, 0.0);
    let m = 1.0 - smoothstep(-aa, aa, cap);
    let tail = clamp(1.0 + (a - head) / (2.0 * streak), 0.0, 1.0);
    let paint = smoothstep(clear, 0.7, tail);
    let col = rainbow(id / (LANES - 1.0)) * (1.06 - 0.24 * side * side / (h * h));
    let glaze = mix(col * (0.45 + 0.9 * luma(next)), col, smoothstep(0.5, 1.0, tail));
    return mix(last, mix(next, glaze, paint), m);
}

@fragment
fn rainbow_lanes(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let p = (uv - vec2f(0.5, -FOOT)) * vec2f(mixing.ratio, 1.0);
    let width = length(vec2f(0.5 * mixing.ratio, 1.0 + FOOT)) / LANES;
    let r = length(p);
    // From the right, over the top.
    let a = atan2(p.y, p.x);
    var span = vec2f(1.0, 0.0);
    for (var j = 0.0; j < LANES; j += 1.0) {
        if (j + 0.5) * width > FOOT {
            let k = delay(j);
            span = vec2f(min(span.x, k), max(span.y, k));
        }
    }
    let last = old_at(uv);
    let next = new_at(uv);
    let x = r / width;
    let id = min(floor(x), LANES - 1.0);
    let f = x - id;
    let other = clamp(id + select(1.0, -1.0, f < 0.5), 0.0, LANES - 1.0);
    let blend = 0.5 - 0.5 * smoothstep(0.0, 2.0 * edge(), min(f, 1.0 - f) * width);
    var c = lane(id, width, r, a, span, last, next);
    if blend > 0.0 { c = mix(c, lane(other, width, r, a, span, last, next), blend); }
    return finish(c);
}

@fragment
fn ribbon_twist(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let spread = 0.8;
    let near = 0.4;
    // It travels from the right.
    let t = smoothstep(0.0, 1.0, (mixing.progress * (1.0 + spread) - (1.0 - uv.x)) / spread);
    let front = t < 0.5;
    let angle = PI * select(t - 1.0, t, front);
    let c = cos(angle);
    let s = sin(angle);
    let w = 2.0 * uv.y - 1.0;
    let den = c + near * w * s;
    if den <= 0.0 { return finish(vec3f(0.0)); }
    let v = w / den;
    if abs(v) >= 1.0 { return finish(vec3f(0.0)); }
    let soft = max(2.0 * edge() * min(1.0, 20.0 * abs(s)), 1e-4);
    let top = c / (1.0 - near * s);
    let bottom = -c / (1.0 + near * s);
    let cover = clamp(min(top - w, w - bottom) * 0.5 / soft, 0.0, 1.0);
    let at = vec2f(uv.x, 0.5 + 0.5 * v);
    var img = new_at(at);
    if front { img = old_at(at); }
    return finish(img * mix(0.4, 1.0, clamp(c - 0.25 * s, 0.0, 1.0)) * cover);
}

@fragment
fn snake_blocks(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = start(position);
    let grid = vec2f(max(floor(6.0 * mixing.ratio + 0.5), 2.0), 6.0);
    let cell = min(floor(vec2f(1.0 - uv.x, 1.0 - uv.y) * grid), grid - 1.0);
    let along = select(cell.x, grid.x - 1.0 - cell.x, rest(cell.y, 2.0) > 0.5);
    // Each takes as long as this many of them.
    let w = 3.0;
    let n = grid.x * grid.y;
    let m = clamp((mixing.progress * (n - 1.0 + w) - cell.y * grid.x - along) / w, 0.0, 1.0);
    return finish(mix(old_at(uv), new_at(uv), smoothstep(0.0, 1.0, m)));
}
