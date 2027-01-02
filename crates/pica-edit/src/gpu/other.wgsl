// Turns what comes out of a decoder into a picture like any other. `Settings::color` in
// other.rs does the same without a graphics card.

struct Settings {
    across: vec4f,
    down: vec4f,
    numbers: array<vec4f, 3>,
    light: array<vec4f, 3>,
    weights: vec3f,
    curve: u32,
    edges: array<vec4f, 2>,
    reach: vec2f,
    deep: u32,
    rest: u32,
}

@group(0) @binding(0) var<uniform> settings: Settings;
@group(0) @binding(1) var bright: texture_2d<f32>;
@group(0) @binding(2) var colorful: texture_2d<f32>;
@group(0) @binding(3) var between: sampler;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) at: vec2f,
}

@vertex
fn vertex(@builtin(vertex_index) corner: u32) -> Vertex {
    let at = vec2f(f32(corner & 1u), f32(corner >> 1u));
    var out: Vertex;
    out.position = vec4f(at * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    out.at = at;
    return out;
}

fn inside(place: vec2f, edges: vec4f) -> vec2f {
    return clamp(place, edges.xy, max(edges.xy, edges.zw));
}

fn numbers(at: vec2f) -> vec3f {
    let place = vec2f(
        dot(settings.across.xyz, vec3f(at, 1.0)),
        dot(settings.down.xyz, vec3f(at, 1.0)),
    );
    let one = textureSampleLevel(bright, between, inside(place, settings.edges[0]), 0.0);
    let two = textureSampleLevel(colorful, between, inside(place, settings.edges[1]), 0.0);
    if settings.deep == 0u {
        return vec3f(one.x, two.xy);
    }
    let both = vec2f(255.0, 65280.0) / 65535.0;
    return vec3f(dot(one.xy, both), dot(two.xy, both), dot(two.zw, both));
}

fn decoded(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

fn light(c: vec3f) -> vec3f {
    switch settings.curve {
        case 0u: {
            return decoded(c);
        }
        case 1u: {
            return pow(c, vec3f(1.961));
        }
        case 2u: {
            let more = (exp((c - 0.5599107) / 0.1788328) + 0.2846689) / 12.0;
            let all = select(more, c * c / 3.0, c <= vec3f(0.5));
            return all * pow(max(dot(all, settings.weights), 1e-6), -0.15);
        }
        default: {
            let root = pow(c, vec3f(1.0 / 78.84375));
            let more = max(root - 0.8359375, vec3f(0.0)) / (18.8515625 - 18.6875 * root);
            let all = pow(more, vec3f(1.0 / 0.15930176)) * (10000.0 / 202.0);
            let much = max(dot(all, settings.weights), 1e-6);
            let fits = select(1.0 - 0.5 * exp(-(much - 0.5) / 0.57), much, much <= 0.5);
            return all * fits / much;
        }
    }
}

@fragment
fn fragment(vertex: Vertex) -> @location(0) vec4f {
    // Four places are enough down to a fourth of its size.
    let reach = settings.reach;
    let all = 0.25 * (numbers(vertex.at - reach)
        + numbers(vertex.at + reach)
        + numbers(vertex.at + vec2f(reach.x, -reach.y))
        + numbers(vertex.at + vec2f(-reach.x, reach.y)));
    let seen = vec3f(
        dot(settings.numbers[0], vec4f(all, 1.0)),
        dot(settings.numbers[1], vec4f(all, 1.0)),
        dot(settings.numbers[2], vec4f(all, 1.0)),
    );
    let c = light(clamp(seen, vec3f(0.0), vec3f(1.0)));
    return vec4f(
        dot(settings.light[0].xyz, c),
        dot(settings.light[1].xyz, c),
        dot(settings.light[2].xyz, c),
        1.0,
    );
}
