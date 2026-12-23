//! Feature edges: boundary edges and sharp edges (CORE-MESH-024).
//!
//! Vertices at exactly equal positions are welded first, so a mesh whose vertices are split
//! for normals or texture seams gives the same edges as the welded mesh. Triangles that are
//! degenerate at the linear tolerance have no normal and are ignored.

use std::collections::HashMap;

use arc_base::math::{Point3, Vector3};
use arc_base::{Error, Limits, Result, Tolerance};

use crate::TriMesh;
use crate::error::codes;
use crate::topo::{check_mesh, exact_canon, get};
use crate::{angle_between, ensure_tolerance, normals};

/// An edge of the welded mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FeatureEdge {
    /// The end vertices as indices of the input mesh: the lowest index of the vertices at each
    /// end position, in increasing order.
    pub vertices: [u32; 2],
    /// The lowest-numbered triangle using the edge.
    pub triangle: u32,
    /// The second-lowest triangle using the edge, if any.
    pub other: Option<u32>,
    /// The number of triangles using the edge.
    pub triangle_count: u32,
    /// The angle between the outward normals of the two triangles in [0, π] (zero for a flat
    /// edge, π/2 for the edge of a box); zero for boundary and non-manifold edges.
    pub angle: f64,
}

/// The classified edges of a mesh, each list ordered by vertex indices.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeatureEdges {
    /// Edges used by exactly one triangle.
    pub boundary: Vec<FeatureEdge>,
    /// Edges used by exactly two triangles whose normals differ by more than the threshold.
    pub sharp: Vec<FeatureEdge>,
    /// Edges used by more than two triangles.
    pub non_manifold: Vec<FeatureEdge>,
}

/// Extracts boundary, sharp and non-manifold edges.
///
/// An edge of two triangles is sharp when the angle between their normals, taken as if the
/// triangles were wound consistently across the edge (so the result does not depend on the
/// winding of either triangle), is greater than `threshold` radians. An angle equal to the
/// threshold is not sharp.
///
/// # Errors
///
/// `mesh.crease.invalid` when `threshold` is not in [0, π]; `mesh.tolerance.invalid` for an
/// invalid tolerance; `mesh.limit.exceeded` beyond `limits`.
pub fn feature_edges(
    mesh: &TriMesh,
    threshold: f64,
    tolerance: &Tolerance,
    limits: &Limits,
) -> Result<FeatureEdges> {
    ensure_tolerance(tolerance)?;
    if !(0.0..=std::f64::consts::PI).contains(&threshold) {
        return Err(Error::new(codes::CREASE_INVALID));
    }
    check_mesh(mesh, limits, 160)?;
    let canon = exact_canon(&mesh.positions);
    let normal_of: Vec<Option<arc_base::math::Vector3>> = mesh
        .triangles
        .iter()
        .map(|&t| normals::face(&mesh.positions, t, tolerance.linear).map(|f| f.normal))
        .collect();
    let edges = crate::topo::Edges::build((0..).zip(&mesh.triangles).filter_map(|(i, t)| {
        get(&normal_of, i as usize).map(|_| (i, t.map(|v| get(&canon, v as usize))))
    }));
    let mut out = FeatureEdges::default();
    for g in edges.groups() {
        let Some(first) = g.first() else { continue };
        let mut edge = FeatureEdge {
            vertices: [first.lo, first.hi],
            triangle: first.tri,
            other: g.get(1).map(|e| e.tri),
            triangle_count: u32::try_from(g.len()).unwrap_or(u32::MAX),
            angle: 0.0,
        };
        match g {
            [_] => out.boundary.push(edge),
            [a, b] => {
                let (Some(na), Some(nb)) = (
                    get(&normal_of, a.tri as usize),
                    get(&normal_of, b.tri as usize),
                ) else {
                    continue;
                };
                // Triangles running the edge the same way disagree on which side is outside.
                let nb = if a.forward == b.forward { -nb } else { nb };
                edge.angle = angle_between(&na, &nb);
                if edge.angle > threshold {
                    out.sharp.push(edge);
                }
            }
            _ => out.non_manifold.push(edge),
        }
    }
    Ok(out)
}

/// The most edges of one line that are compared; more are given as they are.
const MAX_COLLINEAR: usize = 64;

/// A face at an edge: its normal, and the direction in it away from the edge.
#[derive(Debug, Clone, Copy)]
struct Side {
    normal: Vector3,
    inward: Vector3,
}

/// An edge along its line, from `from` to `to`, with the vertices there and its faces.
struct Run {
    from: f64,
    to: f64,
    ends: [u32; 2],
    sides: Vec<Side>,
}

/// The edges of `mesh` to draw, as vertex pairs in increasing order: the boundary, sharp and
/// non-manifold edges of [`feature_edges`], without the seams of bodies that touch.
///
/// A mesh may hold several closed bodies that share faces or parts of faces, such as a wall raised
/// in bands. Where edges lie on one line, the faces at each stretch of it are taken together: two
/// faces of touching bodies that lie on each other cancel out, and what is left is no edge when it
/// is one flat face. An edge may therefore be given in parts; every part ends at vertices.
///
/// # Errors
///
/// As [`feature_edges`].
pub fn outline_edges(
    mesh: &TriMesh,
    threshold: f64,
    tolerance: &Tolerance,
    limits: &Limits,
) -> Result<Vec<[u32; 2]>> {
    let found = feature_edges(mesh, threshold, tolerance, limits)?;
    let mut out = Vec::new();
    // Edges by the line they lie on, rounded: its direction and its point nearest the origin of
    // the mesh. Lines that round apart are not compared, which leaves a seam and loses no edge.
    let origin = mesh.positions.first().map_or_else(Point3::origin, |p| *p);
    let mut lines: HashMap<[i64; 6], (Vector3, Vec<[u32; 2]>)> = HashMap::new();
    for e in found
        .boundary
        .iter()
        .chain(&found.sharp)
        .chain(&found.non_manifold)
    {
        let [a, b] = e.vertices.map(|v| mesh.positions.get(v as usize));
        let (Some(a), Some(b)) = (a, b) else { continue };
        let along = b - a;
        let length = along.norm();
        if !length.is_finite() || length <= tolerance.linear {
            out.push(e.vertices);
            continue;
        }
        let mut d = along / length;
        if [d.x, d.y, d.z]
            .into_iter()
            .find(|c| c.abs() > 1e-9)
            .is_some_and(|c| c < 0.0)
        {
            d = -d;
        }
        let r = a - origin;
        let foot = r - d * r.dot(&d);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a rounded key; a cast of a larger value saturates"
        )]
        let key = [d.x, d.y, d.z, foot.x, foot.y, foot.z].map(|c| (c * 1e5).round() as i64);
        lines
            .entry(key)
            .or_insert_with(|| (d, Vec::new()))
            .1
            .push(e.vertices);
    }
    if lines.values().all(|(_, edges)| edges.len() < 2) && found.non_manifold.is_empty() {
        out.extend(lines.into_values().flat_map(|(_, edges)| edges));
        out.sort_unstable();
        return Ok(out);
    }
    let sides = sides_of(mesh, tolerance);
    for (direction, edges) in lines.into_values() {
        let compared = edges.len() > 1 || edges.iter().any(|e| sides_at(&sides, *e).len() > 2);
        if !compared || edges.len() > MAX_COLLINEAR {
            out.extend(edges);
            continue;
        }
        let at = |v: u32| {
            mesh.positions
                .get(v as usize)
                .map_or(0.0, |p| (p - origin).dot(&direction))
        };
        let runs: Vec<Run> = edges
            .iter()
            .map(|&[a, b]| {
                let (ta, tb) = (at(a), at(b));
                let (from, to, ends) = if ta <= tb {
                    (ta, tb, [a, b])
                } else {
                    (tb, ta, [b, a])
                };
                Run {
                    from,
                    to,
                    ends,
                    sides: sides_at(&sides, [a, b]).to_vec(),
                }
            })
            .collect();
        stretches(&runs, threshold, tolerance.linear, &mut out);
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// The faces at every edge of the welded mesh, by its end vertices.
fn sides_of(mesh: &TriMesh, tolerance: &Tolerance) -> HashMap<[u32; 2], Vec<Side>> {
    let canon = exact_canon(&mesh.positions);
    let mut out: HashMap<[u32; 2], Vec<Side>> = HashMap::new();
    for &t in &mesh.triangles {
        let Some(face) = normals::face(&mesh.positions, t, tolerance.linear) else {
            continue;
        };
        for (i, j) in [(0, 1), (1, 2), (2, 0)] {
            let (Some(&a), Some(&b)) = (t.get(i), t.get(j)) else {
                continue;
            };
            let (Some(pa), Some(pb)) = (
                mesh.positions.get(a as usize),
                mesh.positions.get(b as usize),
            ) else {
                continue;
            };
            let (ca, cb) = (get(&canon, a as usize), get(&canon, b as usize));
            let inward = face.normal.cross(&(pb - pa));
            out.entry([ca.min(cb), ca.max(cb)]).or_default().push(Side {
                normal: face.normal,
                inward: inward / inward.norm().max(f64::MIN_POSITIVE),
            });
        }
    }
    out
}

fn sides_at(sides: &HashMap<[u32; 2], Vec<Side>>, [a, b]: [u32; 2]) -> &[Side] {
    sides.get(&[a.min(b), a.max(b)]).map_or(&[], Vec::as_slice)
}

/// Adds the stretches of the line of `runs` that are edges.
fn stretches(runs: &[Run], threshold: f64, linear: f64, out: &mut Vec<[u32; 2]>) {
    let mut cuts: Vec<(f64, u32)> = runs
        .iter()
        .flat_map(|r| [(r.from, r.ends[0]), (r.to, r.ends[1])])
        .collect();
    cuts.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    cuts.dedup_by(|b, a| b.0 - a.0 <= linear);
    let mut open: Option<[u32; 2]> = None;
    for pair in cuts.windows(2) {
        let [(from, a), (to, b)] = *pair else {
            continue;
        };
        let middle = f64::midpoint(from, to);
        let mut left: Vec<Side> = runs
            .iter()
            .filter(|r| r.from < middle && middle < r.to)
            .flat_map(|r| r.sides.iter().copied())
            .collect();
        let drawn = !left.is_empty() && {
            cancel(&mut left);
            is_edge(&left, threshold)
        };
        if drawn {
            open = Some(open.map_or([a, b], |[start, _]| [start, b]));
        } else {
            out.extend(open.take());
        }
    }
    out.extend(open);
}

/// Removes the pairs of faces that lie on each other and look opposite ways.
fn cancel(sides: &mut Vec<Side>) {
    let mut i = 0;
    while let Some(&a) = sides.get(i) {
        let other = sides.iter().skip(i + 1).position(|b| {
            a.normal.dot(&b.normal) < -0.999_999 && a.inward.dot(&b.inward) > 0.999_999
        });
        if let Some(k) = other {
            sides.swap_remove(i + 1 + k);
            sides.swap_remove(i);
        } else {
            i += 1;
        }
    }
}

/// Whether the faces left at a stretch make an edge: none do when they are gone or when two of
/// them go on flat.
fn is_edge(sides: &[Side], threshold: f64) -> bool {
    match sides {
        [] => false,
        [a, b] => a.inward.dot(&b.inward) > 0.0 || angle_between(&a.normal, &b.normal) > threshold,
        _ => true,
    }
}

#[cfg(test)]
#[allow(clippy::cast_precision_loss, reason = "test values are small")]
mod tests {
    use arc_base::math::Point3;
    use std::f64::consts::{FRAC_PI_2, PI};

    use super::*;
    use crate::NormalWeighting;
    use crate::testing::{cube, sphere};

    const TOL: Tolerance = Tolerance::DEFAULT;
    const LIMITS: Limits = Limits::DEFAULT;

    #[test]
    fn box_has_twelve_sharp_edges_below_a_right_angle_and_none_above() {
        for degrees in [0.0_f64, 1.0, 45.0, 89.0, 89.999] {
            let f = feature_edges(&cube(), degrees.to_radians(), &TOL, &LIMITS).unwrap();
            assert_eq!(f.sharp.len(), 12, "{degrees}");
            assert!(f.boundary.is_empty() && f.non_manifold.is_empty());
            assert!(f.sharp.iter().all(|e| (e.angle - FRAC_PI_2).abs() < 1e-12));
        }
        for threshold in [FRAC_PI_2, 91.0_f64.to_radians(), PI] {
            let f = feature_edges(&cube(), threshold, &TOL, &LIMITS).unwrap();
            assert!(f.sharp.is_empty(), "{threshold}");
        }
    }

    #[test]
    fn winding_of_a_triangle_does_not_change_the_edges() {
        let reference = feature_edges(&cube(), 0.5, &TOL, &LIMITS).unwrap();
        let mut triangles = cube().triangles().to_vec();
        for t in triangles.iter_mut().step_by(3) {
            t.swap(1, 2);
        }
        let flipped = TriMesh::new(cube().positions().to_vec(), triangles, &LIMITS).unwrap();
        let f = feature_edges(&flipped, 0.5, &TOL, &LIMITS).unwrap();
        assert_eq!(f.sharp.len(), reference.sharp.len());
    }

    #[test]
    fn open_grid_has_only_boundary() {
        let n = 5_u32;
        let positions = (0..=n * (n + 1) + n)
            .map(|i| Point3::new(f64::from(i % (n + 1)), f64::from(i / (n + 1)), 0.0))
            .collect();
        let mut triangles = Vec::new();
        for y in 0..n {
            for x in 0..n {
                let a = y * (n + 1) + x;
                triangles.push([a, a + 1, a + n + 2]);
                triangles.push([a, a + n + 2, a + n + 1]);
            }
        }
        let grid = TriMesh::new(positions, triangles, &LIMITS).unwrap();
        for threshold in [0.0, 0.3, PI] {
            let f = feature_edges(&grid, threshold, &TOL, &LIMITS).unwrap();
            assert_eq!(f.boundary.len(), 4 * n as usize);
            assert!(f.sharp.is_empty() && f.non_manifold.is_empty());
            assert!(f.boundary.iter().all(|e| e.other.is_none()));
        }
    }

    #[test]
    fn split_normals_give_the_same_edges_as_the_welded_mesh() {
        let welded = sphere(Point3::origin(), 1.0, 8, 16);
        let split = welded
            .with_normals(NormalWeighting::Flat, 0.0, &TOL, &LIMITS)
            .unwrap();
        assert!(split.vertex_count() > welded.vertex_count());
        let a = feature_edges(&welded, 0.3, &TOL, &LIMITS).unwrap();
        let b = feature_edges(&split, 0.3, &TOL, &LIMITS).unwrap();
        assert_eq!(a.sharp.len(), b.sharp.len());
        assert_eq!(a.boundary.len(), b.boundary.len());
        assert!(b.boundary.is_empty());
        // Same positions at the end points.
        let pos = |m: &TriMesh, e: &FeatureEdge| e.vertices.map(|v| m.positions()[v as usize]);
        let mut pa: Vec<_> = a.sharp.iter().map(|e| pos(&welded, e)).collect();
        let mut pb: Vec<_> = b.sharp.iter().map(|e| pos(&split, e)).collect();
        let key = |p: &[Point3; 2]| p.map(|q| [q.x.to_bits(), q.y.to_bits(), q.z.to_bits()]);
        pa.sort_by_key(key);
        pb.sort_by_key(key);
        assert_eq!(pa, pb);
    }

    #[test]
    fn non_manifold_edges_are_reported_separately_and_input_is_validated() {
        let fin = TriMesh::new(
            vec![
                Point3::new(0.0, 0.0, 0.0),
                Point3::new(1.0, 0.0, 0.0),
                Point3::new(0.0, 1.0, 0.0),
                Point3::new(0.0, -1.0, 0.0),
                Point3::new(0.0, 0.0, 1.0),
            ],
            vec![[0, 1, 2], [0, 1, 3], [0, 1, 4]],
            &LIMITS,
        )
        .unwrap();
        let f = feature_edges(&fin, 0.1, &TOL, &LIMITS).unwrap();
        assert_eq!(f.non_manifold.len(), 1);
        assert_eq!(f.non_manifold[0].triangle_count, 3);
        assert_eq!(f.boundary.len(), 6);
        for bad in [-0.1, PI + 0.1, f64::NAN] {
            assert_eq!(
                feature_edges(&cube(), bad, &TOL, &LIMITS)
                    .unwrap_err()
                    .code(),
                "mesh.crease.invalid"
            );
        }
        let bad_tol = Tolerance {
            linear: f64::NAN,
            ..TOL
        };
        assert_eq!(
            feature_edges(&cube(), 0.1, &bad_tol, &LIMITS)
                .unwrap_err()
                .code(),
            "mesh.tolerance.invalid"
        );
    }

    /// `parts` as one mesh of several bodies.
    fn together(parts: &[TriMesh]) -> TriMesh {
        let (mut positions, mut triangles) = (Vec::new(), Vec::new());
        for p in parts {
            let first = u32::try_from(positions.len()).unwrap();
            positions.extend_from_slice(p.positions());
            triangles.extend(p.triangles().iter().map(|t| t.map(|v| v + first)));
        }
        TriMesh::new(positions, triangles, &LIMITS).unwrap()
    }

    #[test]
    fn touching_bodies_have_no_seam_and_keep_the_edge_where_only_one_is() {
        let edges = |m: &TriMesh| outline_edges(m, 0.5, &TOL, &LIMITS).unwrap();
        let block = |lo, hi| crate::boolean::tests::cuboid(lo, hi);
        assert_eq!(edges(&cube()).len(), 12);
        // Two blocks on each other are one block, whose upright edges come in two parts each.
        let low = block([0.0, 0.0, 0.0], [4.0, 1.0, 1.0]);
        let high = block([0.0, 0.0, 1.0], [4.0, 1.0, 2.0]);
        let whole = together(&[low.clone(), high]);
        let at_seam = |m: &TriMesh| -> Vec<(f64, f64)> {
            edges(m)
                .into_iter()
                .map(|e| e.map(|v| m.positions()[v as usize]))
                .filter(|[a, b]| a.z == 1.0 && b.z == 1.0 && a.y == 0.0 && b.y == 0.0)
                .map(|[a, b]| (a.x.min(b.x), a.x.max(b.x)))
                .collect()
        };
        assert_eq!(edges(&whole).len(), 12);
        assert_eq!(at_seam(&whole), []);
        // A block over a part of the long one: the seam goes, the rest of the edge stays.
        let part = together(&[low, block([1.0, 0.0, 1.0], [2.5, 1.0, 2.0])]);
        let mut seam = at_seam(&part);
        seam.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(seam, [(0.0, 1.0), (2.5, 4.0)]);
    }
}
