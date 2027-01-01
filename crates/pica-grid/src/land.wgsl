// The world below the photos of the map: areas made of triangles, and lines.
struct View {
    color: vec4f,       // linear, not multiplied by its alpha
    viewport: vec2f,    // in pixels
    center: vec2f,      // what's in the middle, in a world that's 1 wide
    rest: vec2f,        // the part of that which is too small to be in it
    zoom: f32,          // how wide the world is in pixels
    half: f32,          // half of how wide a line is in pixels
}

@group(0) @binding(0) var<uniform> view: View;

fn in_view(at: vec2f) -> vec2f {
    return ((at - view.center) - view.rest) * view.zoom + view.viewport * 0.5;
}

fn on_screen(pixel: vec2f) -> vec4f {
    return vec4f(pixel / view.viewport * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
}

@vertex
fn area(@location(0) at: vec2f) -> @builtin(position) vec4f {
    return on_screen(in_view(at));
}

@fragment
fn fill() -> @location(0) vec4f {
    return vec4f(view.color.rgb * view.color.a, view.color.a);
}

struct Edge {
    @builtin(position) position: vec4f,
    @location(0) aside: f32,
}

@vertex
fn line(@builtin(vertex_index) corner: u32, @location(0) ends: vec4f) -> Edge {
    let start = in_view(ends.xy);
    let end = in_view(ends.zw);
    let far = max(length(end - start), 1e-4);
    let along = (end - start) / far;
    let aside = (f32(corner & 1u) * 2.0 - 1.0) * (view.half + 0.5);
    // Beyond its ends, so that there are no gaps where two meet.
    let on = select(-view.half, far + view.half, corner > 1u);
    let pixel = start + along * on + vec2f(-along.y, along.x) * aside;
    return Edge(on_screen(pixel), aside);
}

@fragment
fn stroke(in: Edge) -> @location(0) vec4f {
    let alpha = view.color.a * clamp(view.half + 0.5 - abs(in.aside), 0.0, 1.0);
    return vec4f(view.color.rgb * alpha, alpha);
}
