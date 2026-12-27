// The contours of what is seen (CORE-GPU-017): a pixel is marked where the surface it shows ends
// in front of something farther away. Creases, where two surfaces meet, are not marked.

@group(0) @binding(0) var depth: texture_depth_2d;

// A step smaller than this part of the depth is not a contour.
const STEP: f32 = 2e-4;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // One triangle covering the target.
    let x = f32((index << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(index & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.5, 1.0);
}

// The depth at `at`, or `other` outside the image and where nothing is drawn.
fn depth_or(at: vec2<i32>, other: f32) -> f32 {
    if (any(at < vec2<i32>(0)) || any(at >= vec2<i32>(textureDimensions(depth)))) {
        return other;
    }
    let z = textureLoad(depth, at, 0);
    return select(other, z, z > 0.0);
}

// The slope along `d` of the surface at `at` or beside it: of two changes in a row the smaller one,
// so a jump between two surfaces is not taken for a slope.
fn slope_toward(at: vec2<i32>, d: vec2<i32>) -> f32 {
    let z = textureLoad(depth, at, 0);
    let near = depth_or(at + d, z);
    return min(abs(z - near), abs(near - depth_or(at + 2 * d, near)));
}

fn slope_across(at: vec2<i32>, d: vec2<i32>) -> f32 {
    return max(slope_toward(at, d), slope_toward(at, -d));
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) u32 {
    let p = vec2<i32>(floor(position.xy));
    let size = vec2<i32>(textureDimensions(depth));
    // Reversed-Z: nearer is greater, and 0 is where nothing is drawn. The depth of a plane is
    // linear across the image in parallel views and in perspective.
    let here = textureLoad(depth, p, 0);
    if (here <= 0.0) {
        return 0u;
    }
    var steps = array<vec2<i32>, 4>(
        vec2<i32>(1, 0), vec2<i32>(-1, 0), vec2<i32>(0, 1), vec2<i32>(0, -1),
    );
    for (var i = 0u; i < 4u; i++) {
        let d = steps[i];
        let q = p + d;
        // The image border is no contour.
        if (any(q < vec2<i32>(0)) || any(q >= size)) {
            continue;
        }
        let there = textureLoad(depth, q, 0);
        if (there >= here) {
            continue;
        }
        if (there <= 0.0) {
            return 1u;
        }
        let slope = here - depth_or(p - d, here);
        let slope_there = depth_or(q + d, there) - there;
        // Both surfaces continued to the other pixel: they pass each other between the two at a
        // crease, and one stays in front at a contour.
        let at_here = here - (there - slope_there);
        let at_there = here + slope - there;
        // A pixel at the tip of a face has no neighbor of its own face to measure along `d`: what
        // is about as small as the slope across is no contour either.
        let steep = max(
            max(abs(slope), abs(slope_there)),
            max(slope_across(p, d.yx), slope_across(q, d.yx)),
        );
        if (min(at_here, at_there) > STEP * here + 2.0 * steep) {
            return 1u;
        }
    }
    return 0u;
}
