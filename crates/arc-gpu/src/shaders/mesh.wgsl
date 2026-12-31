// Instanced meshes with camera-relative translations and reversed-Z depth (CORE-GPU-007), their
// feature edges (CORE-GPU-014), highlight tint and mask (CORE-GPU-023) and identifiers
// (CORE-GPU-022).

struct View {
    // Reversed-Z projection times the view rotation; no translation.
    view_proj: mat4x4<f32>,
    // xyz: direction toward the headlight (world); w: ambient term.
    light: vec4<f32>,
    // width, height, paper factor, line smoothing.
    viewport: vec4<f32>,
    // x: 0 unlit, 1 headlight, 2 soft light; y: face opacity; z: 1 when edges use `edge_color`; w: pick tolerance.
    shading: vec4<f32>,
    edge_color: vec4<f32>,
    // The tint color; alpha is the tint strength.
    highlight: vec4<f32>,
    // x: the highlight mask code.
    codes: vec4<u32>,
    background: vec4<f32>,
    paper: vec4<f32>,
    // x: 1 when lineweights are displayed; y: pixels per item unit at clip w = 1; z: 1 for a
    // perspective view; w: the ink of drawings (0 as authored, 1 on dark, 2 on light).
    draft: vec4<f32>,
    // Section: x plane count, y 1 when the box clips, z 1 when caps are drawn, w 1 when the caps
    // are hatched.
    section: vec4<f32>,
    section_color: vec4<f32>,
    // Planes (unit normal, distance) relative to the translation origin: a fragment is removed
    // when dot(normal, relative) > distance.
    planes: array<vec4<f32>, 6>,
    box_min: vec4<f32>,
    box_max: vec4<f32>,
    // The hatch of caps: x, y the normal of the lines in pixels, z the spacing and w the width
    // of a line, both in pixels.
    section_hatch: vec4<f32>,
    // The hatch color; alpha is 1.
    section_hatch_color: vec4<f32>,
    // x: 1 when faces with an opacity below 1 are drawn in a second pass; y: 1 in the
    // identifier pass; z: 1 when the draw's object style replaces the category styles.
    over: vec4<f32>,
    // The object style of the draw (see `styles`).
    object_color: vec4<f32>,
    object_params: vec4<f32>,
    // Category styles: per category a color (w = 1 replaces the instance color) and
    // (opacity, hidden, ghost, 0).
    styles: array<vec4<f32>, 32>,
    // From positions relative to the translation origin to the shadow image.
    shadow: mat4x4<f32>,
    // xyz: toward the sun; w: the darkness of shadows, 0 without any.
    sun: vec4<f32>,
    // x: 1 for sun and sky light; y, z: the strengths of sun and sky; w: the size of a pixel of the
    // shadow image in model units.
    tone: vec4<f32>,
    // The strength and radius of darker corners; z, w: the terms that turn a depth into a distance.
    corners: vec4<f32>,
    // x, y, z: the distances where fading starts and ends, and its strength; w: the exposure of
    // realistic light, 0 for the automatic one.
    fade: vec4<f32>,
};

@group(0) @binding(0) var<uniform> view: View;
// The scene as the sun sees it, and the depth of what the view shows.
@group(0) @binding(1) var shadow_image: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;
@group(0) @binding(3) var seen_depth: texture_depth_2d;

// Set for the fragment stage of a pipeline whose items have a mirrored instance: the rasterizer does
// not cull their back faces, so the fragments of back faces are discarded here instead.
override fragment_cull: bool = false;

// Edges are moved toward the eye by this relative depth offset so they are not hidden by the
// faces they bound.
const EDGE_DEPTH_SCALE: f32 = 1.000244140625;
// Half of the edge allowance, on the logarithmic scale (its square is about the edge scale).
const FILL_DEPTH_SCALE: f32 = 1.0001220703125;

struct VertexIn {
    @builtin(instance_index) instance: u32,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) row0: vec4<f32>,
    @location(3) row1: vec4<f32>,
    @location(4) row2: vec4<f32>,
    @location(5) color: vec4<f32>,
    // material, flags, identifier slot, reserved.
    @location(6) misc: vec4<u32>,
    @location(7) translation: vec3<f32>,
};

struct VertexOut {
    // Invariant so the tint pass reproduces the depth of the faces exactly.
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) relative: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // One value per instance. Interpolated, an alpha of 1 comes out a hair below 1 in places, and
    // the pass of opaque faces would leave holes there.
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) misc: vec4<u32>,
    // The instance's index in the instance pool.
    @location(4) @interpolate(flat) instance: u32,
    // The override opacity (see `opacity`).
    @location(5) @interpolate(flat) fade: f32,
    // The normal of the second face of a silhouette edge.
    @location(6) @interpolate(flat) other: vec3<f32>,
    // The sign of the determinant of the instance's linear part: negative for a mirrored instance,
    // whose triangles wind the other way.
    @location(7) @interpolate(flat) det: f32,
    // The position in the geometry.
    @location(8) local: vec3<f32>,
    // The normal in the geometry; w: 1 when a display style replaces the color.
    @location(9) face: vec4<f32>,
};

fn transform(in: VertexIn) -> VertexOut {
    let local = vec4<f32>(in.position, 1.0);
    // Position relative to the eye: instance transform, then the item's translation.
    let relative = vec3<f32>(dot(in.row0, local), dot(in.row1, local), dot(in.row2, local)) + in.translation;
    // Normals transform by the cofactor matrix of the linear part.
    let c0 = vec3<f32>(in.row0.x, in.row1.x, in.row2.x);
    let c1 = vec3<f32>(in.row0.y, in.row1.y, in.row2.y);
    let c2 = vec3<f32>(in.row0.z, in.row1.z, in.row2.z);
    let normal = in.normal.x * cross(c1, c2) + in.normal.y * cross(c2, c0) + in.normal.z * cross(c0, c1);
    var out: VertexOut;
    out.clip = view.view_proj * vec4<f32>(relative, 1.0);
    out.relative = relative;
    out.local = in.position;
    out.face = vec4<f32>(in.normal, 0.0);
    out.normal = normal;
    out.color = in.color;
    out.misc = in.misc;
    out.other = vec3<f32>(0.0);
    out.det = dot(cross(c0, c1), c2);
    // Display overrides: the object's style, or the style of the instance's category.
    let category = (in.misc.y >> 24u) & 15u;
    let category_params = view.styles[category * 2u + 1u];
    var style_color = view.styles[category * 2u];
    var style_params = category_params;
    if (view.over.z > 0.5) {
        style_color = view.object_color;
        style_params = view.object_params;
    }
    if (style_color.w > 0.5) {
        out.color = vec4<f32>(style_color.rgb, in.color.a);
        out.face.w = 1.0;
    }
    out.fade = style_params.x;
    // An instance is hidden when its category or the object's style hides it; a ghost is hidden
    // in the identifier pass. The collapse lies outside the depth range.
    let hidden = category_params.y > 0.5 || style_params.y > 0.5;
    if (hidden || (style_params.z > 0.5 && view.over.y > 0.5)) {
        out.clip = vec4<f32>(0.0, 0.0, -1.0, 1.0);
    }
    return out;
}

// The color of a drawing's line, adapted to the background: the lightness (in display values) is
// turned over on a light one, and on both a gain keeps the middle tones away from the strongest.
fn ink(color: vec4<f32>, kind: f32) -> vec4<f32> {
    if (kind < 0.5) {
        return color;
    }
    let c = pow(max(color.rgb, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
    let lightness = 0.5 * (max(c.r, max(c.g, c.b)) + min(c.r, min(c.g, c.b)));
    let light = kind > 1.5;
    let t = select(lightness, 1.0 - lightness, light);
    let k = select(1.8, 0.35, light);
    let target_lightness = t / (t + k * (1.0 - t));
    let adapted = clamp(c + vec3<f32>(target_lightness - lightness), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(pow(adapted, vec3<f32>(2.2)), color.a);
}

// Whether a fragment at `relative` is removed by the section planes or box.
fn clipped(relative: vec3<f32>) -> bool {
    let count = u32(view.section.x);
    for (var i = 0u; i < 6u; i++) {
        if (i < count && dot(view.planes[i].xyz, relative) > view.planes[i].w) {
            return true;
        }
    }
    return view.section.y > 0.5
        && (any(relative < view.box_min.xyz) || any(relative > view.box_max.xyz));
}

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    var out = transform(in);
    // Read in the entry point: the DirectX 12 backend adds the first instance of the draw only
    // to an instance index that an entry point reads directly.
    out.instance = in.instance;
    // Painted masks and paper lie in the plane of the drawing. Their depth is moved back by the
    // edge allowance so that coplanar lines drawn over them win on every backend: mesh and line
    // positions are computed by different shaders and need not agree to the last bit. Fills of
    // drawings are moved back by half of it (lines win, masks stay behind), and glyphs of
    // outline text toward the eye by all of it, so text wins over the fills it lies on. Ground
    // is moved back like a mask, so what lies on it in the same plane wins.
    if ((in.misc.y & (PAINT_BACKGROUND | PAINT_PAPER | GROUND)) != 0u) {
        out.clip.z = out.clip.z / EDGE_DEPTH_SCALE;
    } else if ((in.misc.y & DRAFT_FILL) != 0u) {
        out.clip.z = out.clip.z / FILL_DEPTH_SCALE;
    } else if ((in.misc.y & DRAFT_TEXT) != 0u) {
        out.clip.z = min(out.clip.z * EDGE_DEPTH_SCALE, out.clip.w);
    }
    // Fills of drawings only turn over: on dark they are already quieter than the lines.
    if ((in.misc.y & DRAFT_TEXT) != 0u
        || ((in.misc.y & DRAFT_FILL) != 0u && view.draft.w > 1.5)) {
        out.color = ink(out.color, view.draft.w);
    }
    return out;
}

// The depth of an edge: moved toward the eye by the relative allowance and by one and a half
// pixels of the image, so a face at a slant, whose depth changes from pixel to pixel, does not cut
// its own edge into dots. Never in front of the near plane.
fn edge_depth(clip: vec4<f32>) -> f32 {
    let pixel = 1.5 / max(view.draft.y, 1e-6);
    // Reversed-Z: nearer is greater. The depth is linear in the distance for a parallel view and
    // its inverse in perspective.
    let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let near = select(clip.z + length(along) * pixel, clip.z * (1.0 + pixel), view.draft.z > 0.5);
    return min(max(clip.z * EDGE_DEPTH_SCALE, near), clip.w);
}

@vertex
fn vs_edge(in: VertexIn) -> VertexOut {
    var out = transform(in);
    out.instance = in.instance;
    out.clip.z = edge_depth(out.clip);
    return out;
}

struct SilhouetteIn {
    @builtin(instance_index) instance: u32,
    @location(0) position: vec3<f32>,
    // The unit normals of the two faces of the edge.
    @location(1) normal: vec3<f32>,
    @location(8) other: vec3<f32>,
    @location(2) row0: vec4<f32>,
    @location(3) row1: vec4<f32>,
    @location(4) row2: vec4<f32>,
    @location(5) color: vec4<f32>,
    @location(6) misc: vec4<u32>,
    @location(7) translation: vec3<f32>,
};

@vertex
fn vs_silhouette(in: SilhouetteIn) -> VertexOut {
    var v: VertexIn;
    v.instance = in.instance;
    v.position = in.position;
    v.normal = in.normal;
    v.row0 = in.row0;
    v.row1 = in.row1;
    v.row2 = in.row2;
    v.color = in.color;
    v.misc = in.misc;
    v.translation = in.translation;
    var out = transform(v);
    out.instance = in.instance;
    let c0 = vec3<f32>(in.row0.x, in.row1.x, in.row2.x);
    let c1 = vec3<f32>(in.row0.y, in.row1.y, in.row2.y);
    let c2 = vec3<f32>(in.row0.z, in.row1.z, in.row2.z);
    out.other = in.other.x * cross(c1, c2) + in.other.y * cross(c2, c0) + in.other.z * cross(c0, c1);
    out.clip.z = edge_depth(out.clip);
    return out;
}

// The soft light: sky from above, a key light over the viewer's left shoulder, a little from the
// eye. Each face of a corner gets its own tone, the darkest about two thirds of the lightest.
fn soft(normal: vec3<f32>) -> f32 {
    let eye = view.light.xyz;
    let n = select(normal, -normal, dot(normal, eye) < 0.0);
    // Toward the viewer's right, level; seen from straight above, along x.
    let across = vec3<f32>(-eye.y, eye.x, 0.0);
    let reach = length(across);
    let right = select(vec3<f32>(1.0, 0.0, 0.0), across / max(reach, 1e-6), reach > 1e-3);
    let key = normalize(0.55 * eye - 0.6 * right + vec3<f32>(0.0, 0.0, 0.75));
    let sky = 0.5 + 0.5 * n.z;
    return 0.46 + 0.2 * sky + 0.14 * dot(n, eye) + 0.28 * max(dot(n, key), 0.0);
}

// The headlight model with two-sided Lambert shading plus an ambient term, or the soft light;
// shading modes set whether it is lit and the face opacity.
fn shade(base: vec4<f32>, normal: vec3<f32>, relative: vec3<f32>, pixel: vec2<f32>) -> vec4<f32> {
    let plain = shade_plain(base, normal);
    if (view.sun.w <= 0.0 && view.tone.x < 0.5 && view.corners.x <= 0.0) {
        return plain;
    }
    // The side of the face that is seen.
    let to_eye = select(view.light.xyz, normalize(-relative), view.draft.z > 0.5);
    let n = select(normal, -normal, dot(normal, to_eye) < 0.0);
    // Faces along the light go dark gradually, where the shadow image is too coarse for them.
    let slant = dot(n, view.sun.xyz);
    let facing = smoothstep(0.0, 0.1, slant);
    var reached = 1.0;
    if (view.sun.w > 0.0 && facing > 0.0) {
        reached = sunlit(relative, n);
    }
    var rgb = plain.rgb;
    if (view.tone.x > 0.5 && view.shading.x > 0.5) {
        let sky = view.tone.z * (0.24 + 0.1 * n.z + 0.06 * max(dot(n, to_eye), 0.0));
        let direct = view.tone.y * 0.8 * max(slant, 0.0) * mix(1.0, reached, view.sun.w);
        rgb = base.rgb * (sky + direct);
    } else {
        rgb *= 1.0 - 0.55 * view.sun.w * (1.0 - facing * reached);
    }
    if (view.corners.x > 0.0) {
        rgb *= 1.0 - view.corners.x * enclosed(relative, n, pixel);
    }
    return vec4<f32>(min(rgb, vec3<f32>(1.0)), plain.a);
}

// How much of the sun reaches a point of a face with the normal `n` toward the sun: 0 to 1.
fn sunlit(relative: vec3<f32>, n: vec3<f32>) -> f32 {
    // Moved off the face by more than a pixel of the image, so a face does not shade itself.
    let start = relative + (1.5 * n + view.sun.xyz) * view.tone.w;
    let at = view.shadow * vec4<f32>(start, 1.0);
    let place = vec2<f32>(0.5 + 0.5 * at.x, 0.5 - 0.5 * at.y);
    let step = 1.0 / vec2<f32>(textureDimensions(shadow_image));
    var sum = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let offset = vec2<f32>(f32(x), f32(y)) * step;
            sum += textureSampleCompareLevel(shadow_image, shadow_sampler, place + offset, at.z);
        }
    }
    return sum / 9.0;
}

// How much of the surroundings of a point of a face is taken by other faces: 0 to 1. Points of the
// half sphere over the face are looked up in the depth of the image.
fn enclosed(relative: vec3<f32>, n: vec3<f32>, pixel: vec2<f32>) -> f32 {
    let radius = view.corners.y;
    let size = vec2<f32>(textureDimensions(seen_depth));
    let side = normalize(select(cross(n, vec3<f32>(0.0, 0.0, 1.0)), vec3<f32>(1.0, 0.0, 0.0), abs(n.z) > 0.99));
    let other = cross(n, side);
    // Another turn per pixel in a pattern of its own, so that no rings show.
    let turn = fract(52.9829189 * fract(dot(floor(pixel), vec2<f32>(0.06711056, 0.00583715)))) * 6.2831853;
    var taken = 0.0;
    for (var i = 0; i < 16; i++) {
        let part = (f32(i) + 0.5) / 16.0;
        let angle = f32(i) * 2.3999632 + turn;
        let flat = sqrt(part);
        let way = flat * (cos(angle) * side + sin(angle) * other) + sqrt(1.0 - part) * n;
        let reach = mix(0.15, 1.0, fract(f32(i) * 0.618034 + 0.3));
        let point = relative + (0.03 * n + reach * way) * radius;
        let clip = view.view_proj * vec4<f32>(point, 1.0);
        if (clip.w <= 0.0) {
            continue;
        }
        let place = clip.xy / clip.w;
        let at = vec2<f32>(0.5 + 0.5 * place.x, 0.5 - 0.5 * place.y) * size;
        if (any(at < vec2<f32>(0.0)) || any(at >= size)) {
            continue;
        }
        let depth = textureLoad(seen_depth, vec2<i32>(at), 0);
        if (depth <= 0.0) {
            continue;
        }
        let behind = distance_along(point) - depth_distance(depth);
        // What is far in front does not enclose the point.
        if (behind > 0.02 * radius) {
            taken += 1.0 - smoothstep(0.5 * radius, 2.0 * radius, behind);
        }
    }
    return taken / 16.0;
}

fn distance_along(relative: vec3<f32>) -> f32 {
    return -dot(relative, view.light.xyz);
}

fn depth_distance(depth: f32) -> f32 {
    return select(
        (view.corners.w - depth) / view.corners.z,
        view.corners.w / (depth + view.corners.z),
        view.draft.z > 0.5,
    );
}

// Fading toward the background with the distance.
fn faded_by_depth(color: vec3<f32>, relative: vec3<f32>) -> vec3<f32> {
    if (view.fade.z <= 0.0) {
        return color;
    }
    let along = (distance_along(relative) - view.fade.x) / max(view.fade.y - view.fade.x, 1e-6);
    return mix(color, view.background.rgb, clamp(along, 0.0, 1.0) * view.fade.z);
}

// The light of the shading mode.
fn shade_plain(base: vec4<f32>, normal: vec3<f32>) -> vec4<f32> {
    if (view.shading.x > 1.5) {
        return vec4<f32>(min(base.rgb * soft(normal), vec3<f32>(1.0)), base.a * view.shading.y);
    }
    let lambert = abs(dot(normal, view.light.xyz));
    let ambient = view.light.w;
    let lit = base.rgb * (ambient + (1.0 - ambient) * lambert);
    return vec4<f32>(mix(base.rgb, lit, view.shading.x), base.a * view.shading.y);
}

// Instance flags: bits 24 to 27 are the category of display overrides (see `transform`).
// Bit 4 marks a closed solid whose cut a section caps.
const SOLID: u32 = 16u;
// Instance flags: bit 0 paints the background color, bit 1 the paper color, both unlit
// (wipeout masks and sheet backgrounds).
const PAINT_BACKGROUND: u32 = 1u;
const PAINT_PAPER: u32 = 2u;
// Bit 2 marks a fill of a drawing and bit 3 a glyph of outline text; they only move the depth.
const DRAFT_FILL: u32 = 4u;
const DRAFT_TEXT: u32 = 8u;
// Bit 5 marks ground that coplanar faces lie on.
const GROUND: u32 = 32u;

// The opacity faces blend with: the override opacity times the alpha of the instance color. The
// colors of drawings (paint, fills, text) are drawn in the opaque pass whatever their alpha.
fn opacity(in: VertexOut) -> f32 {
    let drawing = (in.misc.y & (PAINT_BACKGROUND | PAINT_PAPER | DRAFT_FILL | DRAFT_TEXT)) != 0u;
    return select(in.color.a, 1.0, drawing) * in.fade;
}

// The place of an image on its geometry: the rows of the map to texture coordinates. `across.w` is
// 1 for an image that covers faces.
struct ImagePlace {
    across: vec4<f32>,
    down: vec4<f32>,
};
@group(1) @binding(0) var<uniform> image_place: ImagePlace;
@group(1) @binding(1) var image_pixels: texture_2d<f32>;
@group(1) @binding(2) var image_sampler: sampler;

// The base color of a face: the image that covers it, or the color of the instance. The image runs
// level along the face and up its slope, on level faces along x and y.
fn covered(in: VertexOut) -> vec4<f32> {
    if (image_place.across.w < 0.5) {
        return in.color;
    }
    // A flat face has one normal; a curved one takes that of its triangle, or the image would
    // stand still along the curve.
    let bend = fwidth(in.face.xyz);
    var n = in.face.xyz;
    if (dot(n, n) < 1e-12 || dot(bend, bend) > 1e-10 * dot(n, n)) {
        let triangle = cross(dpdyCoarse(in.local), dpdxCoarse(in.local));
        n = select(triangle, -triangle, dot(triangle, in.face.xyz) < 0.0);
    }
    n /= max(length(n), 1e-30);
    var at = vec3<f32>(in.local.xy, 1.0);
    let level = length(n.xy);
    if (level > 0.03) {
        let along = vec3<f32>(-n.y, n.x, 0.0) / level;
        at = vec3<f32>(dot(in.local, along), dot(in.local, cross(n, along)), 1.0);
    }
    let place = vec2<f32>(dot(image_place.across.xyz, at), dot(image_place.down.xyz, at));
    let color = textureSample(image_pixels, image_sampler, place);
    return vec4<f32>(select(color.rgb, in.color.rgb, in.face.w > 0.5), in.color.a);
}

// The color of the cut face of a solid that a section opened.
fn cap(in: VertexOut) -> vec4<f32> {
    // Lines where the screen position, measured across the lines, is within the width of a
    // multiple of the spacing. Screen positions are the same on every backend.
    if (view.section.w > 0.5) {
        let across = dot(in.clip.xy, view.section_hatch.xy) / view.section_hatch.z;
        if (fract(across) < view.section_hatch.w / view.section_hatch.z) {
            return vec4<f32>(view.section_hatch_color.rgb, in.color.a);
        }
    }
    return vec4<f32>(view.section_color.rgb, in.color.a);
}

// The face color: the section cap color for a back face of a closed solid that the section
// cut open, otherwise the shaded color. `faded` selects the pass of faces with an
// opacity below 1.
fn face_color(in: VertexOut, front: bool, faded: bool) -> vec4<f32> {
    // Derivatives are taken before any discard, in uniform control flow.
    let face = cross(dpdx(in.relative), dpdy(in.relative));
    let base = covered(in);
    if (clipped(in.relative) || (fragment_cull && !front)) {
        discard;
    }
    // Two-pass transparency: faded faces are left to the blended pass, and only they draw there.
    if (view.over.x > 0.5 && (opacity(in) < 1.0) != faded) {
        discard;
    }
    if ((in.misc.y & PAINT_BACKGROUND) != 0u) {
        return vec4<f32>(view.background.rgb, 1.0);
    }
    if ((in.misc.y & PAINT_PAPER) != 0u) {
        return vec4<f32>(view.paper.rgb, 1.0);
    }
    var result: vec4<f32>;
    if (view.section.z > 0.5 && !front && (in.misc.y & SOLID) != 0u) {
        result = cap(in);
    } else {
        // Meshes without normals use the face normal from screen-space derivatives.
        let smooth_length = length(in.normal);
        var normal = face / max(length(face), 1e-30);
        if (smooth_length > 1e-12) {
            normal = in.normal / smooth_length;
        }
        result = shade(base, normal, in.relative, in.clip.xy);
    }
    return vec4<f32>(faded_by_depth(result.rgb, in.relative), result.a * in.fade);
}

// A mirrored instance (negative determinant) winds its triangles the other way, so a face is
// front when its winding is front for a positive determinant and back otherwise.
@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) facing: bool) -> @location(0) vec4<f32> {
    return face_color(in, facing == (in.det > 0.0), false);
}

// The blended pass of faces with an opacity below 1.
@fragment
fn fs_fade(in: VertexOut, @builtin(front_facing) facing: bool) -> @location(0) vec4<f32> {
    return face_color(in, facing == (in.det > 0.0), true);
}

// Realistic light. Colors are linear: a sun of the finish's microfacet highlights over diffuse
// light, a sky that lights from everywhere and shows in reflections, and a neutral tone curve.

const PI: f32 = 3.14159265;
// The irradiance of a sun of strength 1 and its color.
const SUN_LIGHT: vec3<f32> = vec3<f32>(3.0, 2.85, 2.6);
// The depth of the relief of a bump strength of 1, in model units (metres).
const RELIEF: f32 = 0.012;

// What a mirror shows in a direction: a blue zenith, a bright horizon and warm ground. A rough
// surface sees it spread out.
fn sky_seen(way: vec3<f32>, roughness: f32) -> vec3<f32> {
    let above = mix(
        vec3<f32>(0.90, 0.90, 0.90),
        vec3<f32>(0.34, 0.46, 0.70),
        sqrt(max(way.z, 0.0)),
    );
    let below = mix(vec3<f32>(0.50, 0.45, 0.38), vec3<f32>(0.20, 0.17, 0.14), clamp(-way.z, 0.0, 1.0));
    let edge = 0.02 + roughness;
    let sharp = mix(below, above, smoothstep(-edge, edge, way.z));
    return mix(sharp, sky_light(way), roughness * roughness);
}

// The light from everywhere that falls on a face of the normal `n`, per unit of its color.
fn sky_light(n: vec3<f32>) -> vec3<f32> {
    return mix(vec3<f32>(0.24, 0.20, 0.16), vec3<f32>(0.46, 0.55, 0.74), 0.5 + 0.5 * n.z);
}

// The share of light a surface reflects head on (`f0`) as the angle gets flat.
fn fresnel(f0: vec3<f32>, cosine: f32, most: f32) -> vec3<f32> {
    let flat = pow(1.0 - clamp(cosine, 0.0, 1.0), 5.0);
    return f0 + (max(vec3<f32>(most), f0) - f0) * flat;
}

// The sun's highlight: the distribution of the microfacets times their shadowing.
fn highlight(nh: f32, nv: f32, nl: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    let seen = nl * sqrt(nv * nv * (1.0 - a2) + a2) + nv * sqrt(nl * nl * (1.0 - a2) + a2);
    return a2 / (PI * d * d) * 0.5 / max(seen, 1e-5);
}

// A tone curve that keeps the colors of materials and rolls bright light off toward white.
fn tone(color: vec3<f32>) -> vec3<f32> {
    let low = min(color.r, min(color.g, color.b));
    let lift = select(0.04, low - 6.25 * low * low, low < 0.08);
    let c = color - vec3<f32>(lift);
    let peak = max(c.r, max(c.g, c.b));
    let start = 0.76;
    if (peak < start) {
        return c;
    }
    let room = 1.0 - start;
    let top = 1.0 - room * room / (peak + room - start);
    let white = 1.0 - 1.0 / (0.15 * (peak - top) + 1.0);
    return mix(c * (top / peak), vec3<f32>(top), white);
}

// The exposure: the one set, else one that brings a sunlit wall below white.
fn exposure() -> f32 {
    if (view.fade.w > 0.0) {
        return view.fade.w;
    }
    let sun = view.tone.y * max(view.sun.z, 0.0);
    return clamp(1.0 / (0.3 + 0.42 * view.tone.z + 0.48 * sun), 0.6, 2.0);
}

fn real_color(in: VertexOut, front: bool, faded: bool) -> vec4<f32> {
    // Derivatives are taken before any discard, in uniform control flow.
    let across = dpdx(in.relative);
    let down = dpdy(in.relative);
    let base = covered(in);
    let finish = unpack4x8unorm(in.misc.w);
    let height = dot(base.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)) * finish.z * RELIEF;
    let rise = vec2<f32>(dpdx(height), dpdy(height));
    if (clipped(in.relative) || (fragment_cull && !front)) {
        discard;
    }
    if (view.over.x > 0.5 && (opacity(in) < 1.0) != faded) {
        discard;
    }
    if ((in.misc.y & PAINT_BACKGROUND) != 0u) {
        return vec4<f32>(view.background.rgb, 1.0);
    }
    if ((in.misc.y & PAINT_PAPER) != 0u) {
        return vec4<f32>(view.paper.rgb, 1.0);
    }
    if (view.section.z > 0.5 && !front && (in.misc.y & SOLID) != 0u) {
        let cut = cap(in);
        return vec4<f32>(faded_by_depth(cut.rgb, in.relative), cut.a * in.fade);
    }
    let face = cross(across, down);
    var n = face / max(length(face), 1e-30);
    let smooth_length = length(in.normal);
    if (smooth_length > 1e-12) {
        n = in.normal / smooth_length;
    }
    let v = select(view.light.xyz, normalize(-in.relative), view.draft.z > 0.5);
    n = select(n, -n, dot(n, v) < 0.0);
    // Shadows and corners are found with the face as it is; light falls on its relief.
    let flat_normal = n;
    if (finish.z > 0.0) {
        let r1 = cross(down, n);
        let r2 = cross(n, across);
        let det = dot(across, r1);
        let slope = sign(det) * (rise.x * r1 + rise.y * r2);
        let bent = abs(det) * n - slope;
        if (dot(bent, bent) > 0.0) {
            n = normalize(mix(n, normalize(bent), 0.9));
        }
    }
    let roughness = clamp(finish.x, 0.05, 1.0);
    let metallic = finish.y;
    let l = view.sun.xyz;
    let h = normalize(l + v);
    let nv = max(dot(n, v), 1e-4);
    let nl = max(dot(n, l), 0.0);
    let f0 = mix(vec3<f32>(0.04), base.rgb, metallic);
    let diffuse = base.rgb * (1.0 - metallic);

    var reached = smoothstep(0.0, 0.1, dot(flat_normal, l));
    if (view.sun.w > 0.0 && reached > 0.0) {
        reached *= mix(1.0, sunlit(in.relative, flat_normal), view.sun.w);
    }
    var open = 1.0;
    if (view.corners.x > 0.0) {
        open = 1.0 - view.corners.x * enclosed(in.relative, flat_normal, in.clip.xy);
    }

    let sun = SUN_LIGHT * view.tone.y * nl * reached;
    let fs = fresnel(f0, dot(v, h), 1.0);
    var body = (1.0 - fs) * diffuse / PI * sun;
    var gloss = fs * min(highlight(max(dot(n, h), 0.0), nv, nl, roughness), 40.0) * sun;
    // A little light from the eye keeps the faces away from the sun apart.
    body += diffuse * (sky_light(n) + 0.07 * nv) * view.tone.z * open;
    let mirrored = reflect(-v, n);
    let fe = fresnel(f0, nv, 1.0 - roughness);
    gloss += fe * sky_seen(mirrored, roughness) * view.tone.z * open;
    body += base.rgb * finish.w * 4.0;

    var alpha = base.a * view.shading.y;
    var light = body + gloss;
    if (opacity(in) < 1.0) {
        // Glass: what it does not reflect passes, and at a flat angle it reflects nearly all.
        let through = (1.0 - alpha) * (1.0 - fresnel(vec3<f32>(0.04), nv, 1.0).x);
        let covered_part = max(1.0 - through, 1e-4);
        light = (body * alpha + gloss) / covered_part;
        alpha = covered_part;
    }
    let color = tone(max(light * exposure(), vec3<f32>(0.0)));
    return vec4<f32>(faded_by_depth(color, in.relative), alpha * in.fade);
}

@fragment
fn fs_real(in: VertexOut, @builtin(front_facing) facing: bool) -> @location(0) vec4<f32> {
    return real_color(in, facing == (in.det > 0.0), false);
}

@fragment
fn fs_real_fade(in: VertexOut, @builtin(front_facing) facing: bool) -> @location(0) vec4<f32> {
    return real_color(in, facing == (in.det > 0.0), true);
}

@fragment
fn fs_image(in: VertexOut) -> @location(0) vec4<f32> {
    let at = vec3<f32>(in.local.xy, 1.0);
    let place = vec2<f32>(dot(image_place.across.xyz, at), dot(image_place.down.xyz, at));
    // Sampled before any discard, in uniform control flow.
    let color = textureSample(image_pixels, image_sampler, place);
    if (clipped(in.relative)) {
        discard;
    }
    return vec4<f32>(color.rgb, color.a * in.fade * view.shading.y);
}

@fragment
fn fs_edge(in: VertexOut) -> @location(0) vec4<f32> {
    if (clipped(in.relative)) {
        discard;
    }
    let color = select(in.color, view.edge_color, view.shading.z > 0.5);
    return vec4<f32>(faded_by_depth(color.rgb, in.relative), color.a * in.fade);
}

// A silhouette edge: the two faces of the edge face opposite ways as seen from the eye, which
// is decided per fragment so perspective views give the exact contour.
@fragment
fn fs_silhouette(in: VertexOut) -> @location(0) vec4<f32> {
    if (clipped(in.relative)) {
        discard;
    }
    let to_eye = select(view.light.xyz, normalize(-in.relative), view.draft.z > 0.5);
    if ((dot(in.normal, to_eye) > 0.0) == (dot(in.other, to_eye) > 0.0)) {
        discard;
    }
    let color = select(in.color, view.edge_color, view.shading.z > 0.5);
    return vec4<f32>(faded_by_depth(color.rgb, in.relative), color.a * in.fade);
}

@fragment
fn fs_tint(in: VertexOut) -> @location(0) vec4<f32> {
    if (clipped(in.relative)) {
        discard;
    }
    return view.highlight;
}

// The tint of faces: like `fs_tint`, but back faces are discarded under per-fragment culling.
@fragment
fn fs_tint_faces(in: VertexOut, @builtin(front_facing) facing: bool) -> @location(0) vec4<f32> {
    if (clipped(in.relative) || (fragment_cull && facing != (in.det > 0.0))) {
        discard;
    }
    return view.highlight;
}

@fragment
fn fs_mask(in: VertexOut) -> @location(0) u32 {
    if (clipped(in.relative)) {
        discard;
    }
    return view.codes.x;
}

// The faces that cast shadows and enclose corners: opaque ones of the model.
@fragment
fn fs_cast(in: VertexOut) {
    let drawn = PAINT_BACKGROUND | PAINT_PAPER | DRAFT_FILL | DRAFT_TEXT;
    if (clipped(in.relative) || in.fade < 1.0 || in.color.a < 1.0 || (in.misc.y & drawn) != 0u) {
        discard;
    }
}

@fragment
fn fs_pick(in: VertexOut, @builtin(front_facing) facing: bool) -> @location(0) u32 {
    if (clipped(in.relative) || (fragment_cull && facing != (in.det > 0.0))) {
        discard;
    }
    return in.instance + 1u;
}
