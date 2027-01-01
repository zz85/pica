// Words, and what's behind them.
struct Quad {
    area: vec4f,        // in pixels
    source: vec4f,      // in texels of the atlas. Nothing if it's just a color
    color: vec4f,       // linear, not multiplied by its alpha
    radius: vec4f,      // of its corners. Only the first is used
}

@group(0) @binding(0) var<uniform> viewport: vec4f;
@group(0) @binding(1) var<storage, read> quads: array<Quad>;
@group(0) @binding(2) var atlas: texture_2d<f32>;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) at: vec2f,
    @location(1) @interpolate(flat) quad: u32,
}

@vertex
fn vertex(@builtin(vertex_index) corner: u32, @builtin(instance_index) instance: u32) -> Vertex {
    let quad = quads[instance];
    let at = vec2f(f32(corner & 1u), f32(corner >> 1u)) * quad.area.zw;
    var out: Vertex;
    out.position = vec4f((quad.area.xy + at) / viewport.xy * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    out.at = at;
    out.quad = instance;
    return out;
}

@fragment
fn fragment(in: Vertex) -> @location(0) vec4f {
    let quad = quads[in.quad];
    var alpha = quad.color.a;
    if quad.source.z > 0.0 {
        // Words are never scaled, so each pixel is one texel.
        alpha *= textureLoad(atlas, vec2u(quad.source.xy + in.at), 0).r;
    } else {
        let half = quad.area.zw * 0.5;
        let q = abs(in.at - half) - half + quad.radius.x;
        let edge = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - quad.radius.x;
        alpha *= clamp(0.5 - edge, 0.0, 1.0);
    }
    return vec4f(quad.color.rgb * alpha, alpha);
}
