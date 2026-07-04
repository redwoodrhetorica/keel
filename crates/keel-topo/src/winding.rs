//! Generalized winding number (M6b): the robust, surface-type-agnostic
//! point classifier the `d-booleans-tolerant.md` design mandate calls
//! for ("the most robust and most composable classification strategy
//! known"). For an outward-oriented closed boundary `S`,
//! `w(p) = (1/4pi) * sum of signed solid angles` is ~1 inside the
//! solid, ~0 outside, and varies continuously through ~0.5 across the
//! surface (graceful degradation where ray-cast PMC is fragile).

use crate::body::Body;
use keel_math::vec::Vec3;

/// Signed solid angle of triangle (a, b, c) seen from `p`
/// (Van Oosterom-Strackee). Positive when (a, b, c) winds
/// counterclockwise as seen from `p` (i.e. the outward face is toward
/// p's exterior). Zero when p is coplanar within the triangle.
/// Winding number of `p` over a precomputed outer-boundary triangle
/// set (see `Body::boundary_triangles`).
pub(crate) fn gwn_over(tris: &[[Vec3; 3]], p: Vec3) -> f64 {
    let _prof = crate::profile::Scope::new(&crate::profile::GWN_NS);
    crate::profile::count(&crate::profile::GWN_CALLS);
    let mut total = 0.0f64;
    for tri in tris {
        total += tri_solid_angle(p, tri[0], tri[1], tri[2]);
    }
    total / (4.0 * core::f64::consts::PI)
}

pub fn tri_solid_angle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> f64 {
    let (x, y, z) = (a - p, b - p, c - p);
    let (xl, yl, zl) = (x.norm(), y.norm(), z.norm());
    if xl == 0.0 || yl == 0.0 || zl == 0.0 {
        return 0.0;
    }
    let num = x.dot(y.cross(z));
    let den = xl * yl * zl + x.dot(y) * zl + y.dot(z) * xl + z.dot(x) * yl;
    2.0 * num.atan2(den)
}

impl Body {
    /// Is `face` an interior partition wall: a double-sided face whose
    /// BOTH sides bound solid material (the non-regularized boolean's
    /// numReg=2 interface, item 29)? Such a face separates two solid
    /// cells and contributes no net boundary flux: the volume / winding
    /// integrals over the OUTER boundary alone are the body's.
    pub(crate) fn is_interior_wall(&self, face: crate::entity::FaceKey) -> bool {
        let Some(f) = self.faces.get(face) else {
            return false;
        };
        self.regions.get(f.front_region).map(|r| r.solid) == Some(true)
            && self.regions.get(f.back_region).map(|r| r.solid) == Some(true)
    }

    /// Generalized winding number of `p` against this body's boundary:
    /// `(1/4pi) * sum_triangles signed_solid_angle`. ~1 inside, ~0
    /// outside, ~0.5 on the boundary. Surface-type-agnostic (works on
    /// periodic faces with no pcurve dependency). Interior partition
    /// walls (both sides solid) are not part of the OUTER boundary and
    /// are skipped.
    pub fn generalized_winding_number(&self, p: Vec3) -> f64 {
        gwn_over(&self.boundary_triangles(), p)
    }

    /// The OUTER-boundary tessellation (interior partition walls
    /// skipped): the triangle set every winding evaluation integrates
    /// over. Hot loops that probe MANY points against one immutably
    /// borrowed body (classification, containment probes) compute this
    /// ONCE and call `gwn_over` per probe (OPT-M4: each probe
    /// re-tessellated the whole body, 44.5k tessellations in the
    /// curved benchmark; the immutable borrow makes the precomputed
    /// set fresh by construction, no cache invalidation class).
    pub(crate) fn boundary_triangles(&self) -> Vec<[Vec3; 3]> {
        let mut tris = Vec::new();
        for face in self.face_keys() {
            if self.is_interior_wall(face) {
                continue;
            }
            tris.extend(self.tessellate_face(face));
        }
        tris
    }

    /// The boundary tessellation from the EDGE-FIRST conforming path
    /// (tessellate_face_watertight): shared per-edge polylines, so adjacent
    /// faces emit identical chords and the soup has (near-)zero cracks. The
    /// gate's volume/openness witnesses consume THIS mesh (Add 338): flux
    /// volumes are only trustworthy on a closed soup, and the non-conforming
    /// per-face mesh cracks on plane/cylinder junctions by design.
    pub(crate) fn boundary_triangles_watertight(&self) -> Vec<[Vec3; 3]> {
        let mut tris = Vec::new();
        for face in self.face_keys() {
            if self.is_interior_wall(face) {
                continue;
            }
            tris.extend(self.tessellate_face_watertight(face, None));
        }
        tris
    }

    /// `tessellated_volume` over the conforming (watertight) boundary mesh.
    pub(crate) fn tessellated_volume_conforming(&self) -> f64 {
        let mut r: Option<Vec3> = None;
        let mut v = 0.0f64;
        for tri in self.boundary_triangles_watertight() {
            let rr = *r.get_or_insert(tri[0]);
            v += (tri[0] - rr).dot((tri[1] - rr).cross(tri[2] - rr)) / 6.0;
        }
        v
    }

    /// `tessellated_volume` at an explicit chord tolerance: the REFINED
    /// witness for the gate's recovery row (Add 340). At a fine chord the
    /// flux volume converges to the true B-rep volume (chordal sag AND crack
    /// widths shrink together), so a body whose DEFAULT-tol witness sits just
    /// outside the 2% band from coarseness alone confirms here, while a
    /// genuinely wrong body converges to its wrong value and still declines.
    pub(crate) fn tessellated_volume_tol(&self, chord_tol: f64) -> f64 {
        let mut r: Option<Vec3> = None;
        let mut v = 0.0f64;
        for face in self.face_keys() {
            if self.is_interior_wall(face) {
                continue;
            }
            for tri in self.tessellate_face_tol(face, chord_tol) {
                let rr = *r.get_or_insert(tri[0]);
                v += (tri[0] - rr).dot((tri[1] - rr).cross(tri[2] - rr)) / 6.0;
            }
        }
        v
    }

    /// `mesh_open_ratio` over the conforming (watertight) boundary mesh.
    pub(crate) fn mesh_open_ratio_conforming(&self) -> f64 {
        let mut net = Vec3::ZERO;
        let mut area2 = 0.0;
        for t in self.boundary_triangles_watertight() {
            let n = (t[1] - t[0]).cross(t[2] - t[0]);
            net = net + n;
            area2 += n.norm();
        }
        if area2 <= 1e-30 {
            return 0.0;
        }
        net.norm() / area2
    }

    /// Diagnostic (env KEEL_CRACK_DEBUG): attribute unmatched mesh edges to
    /// the face class that emitted them. A crack is a tessellation edge used
    /// an odd number of times across the whole boundary mesh (quantized at
    /// 1e-6): the two incident faces meshed their shared topological edge
    /// with different polylines. The histogram names WHICH surface classes
    /// crack -- the cracked-flux decline family's triage signal.
    pub(crate) fn crack_report(&self) {
        use keel_geom::surface::Surface3;
        use std::collections::HashMap;
        let q = |p: Vec3| -> (i64, i64, i64) {
            (
                (p.x * 1e6).round() as i64,
                (p.y * 1e6).round() as i64,
                (p.z * 1e6).round() as i64,
            )
        };
        type K = ((i64, i64, i64), (i64, i64, i64));
        let mut uses: HashMap<K, i32> = HashMap::new();
        let mut emitter: HashMap<K, &'static str> = HashMap::new();
        for face in self.face_keys() {
            if self.is_interior_wall(face) {
                continue;
            }
            let kind = match self.face_surface3(face) {
                Some(Surface3::Plane(_)) => "plane",
                Some(Surface3::Cylinder(_)) => "cylinder",
                Some(Surface3::Cone(_)) => "cone",
                Some(Surface3::Sphere(_)) => "sphere",
                Some(Surface3::Torus(_)) => "torus",
                None => "nurbs-surface",
            };
            for t in self.tessellate_face_watertight(face, None) {
                for k in 0..3 {
                    let (a, b) = (q(t[k]), q(t[(k + 1) % 3]));
                    if a == b {
                        continue;
                    }
                    let key = if a <= b { (a, b) } else { (b, a) };
                    *uses.entry(key).or_insert(0) += 1;
                    emitter.entry(key).or_insert(kind);
                }
            }
        }
        let mut hist: HashMap<&'static str, (usize, Option<Vec3>)> = HashMap::new();
        for (key, n) in &uses {
            if n % 2 != 0 {
                let e = hist.entry(emitter[key]).or_insert((0, None));
                e.0 += 1;
                if e.1.is_none() {
                    let (a, _) = key;
                    e.1 = Some(Vec3::new(
                        a.0 as f64 / 1e6,
                        a.1 as f64 / 1e6,
                        a.2 as f64 / 1e6,
                    ));
                }
            }
        }
        let mut rows: Vec<_> = hist.into_iter().collect();
        rows.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
        for (kind, (n, at)) in rows {
            eprintln!("  CRACK {kind}: {n} odd-use mesh edges (e.g. near {at:?})");
        }
    }

    /// Volume enclosed by the boundary tessellation (signed sum of
    /// tetrahedra from the origin; positive for an outward-oriented
    /// closed surface). Surface-type-agnostic, so it gives a positive
    /// volume for curved results (lenses) where the exact trimmed
    /// mass-properties integral is not yet available; for planar results
    /// it equals the exact volume. Coarse for spheres (the tessellation
    /// is coarse), so it is a guard + approximate oracle, not the exact
    /// mass-properties value.
    pub fn tessellated_volume(&self) -> f64 {
        // Recenter on a local reference (the first triangle vertex): the raw
        // world-origin divergence form has catastrophic cancellation far from
        // the origin (see mesh_volume), reading a flat offset body ~13% low.
        let mut r: Option<Vec3> = None;
        let mut v = 0.0f64;
        for face in self.face_keys() {
            if self.is_interior_wall(face) {
                continue;
            }
            for tri in self.tessellate_face(face) {
                let rr = *r.get_or_insert(tri[0]);
                v += (tri[0] - rr).dot((tri[1] - rr).cross(tri[2] - rr)) / 6.0;
            }
        }
        v
    }

    /// DIRECT topological watertightness (dossier 77 Part 1): no face-
    /// bounding edge may be RADIAL-1 (exactly one incident fin) -- the
    /// signature of an open sheet's boundary. A closed 2-manifold edge is
    /// radial-2; keel's first-class non-manifold junctions (an interior
    /// partition wall meeting the outer walls) are radial-3+ and LEGAL, so
    /// the predicate is the minimal one that cannot cancel: radial >= 2.
    /// (A strict forward/backward balance is TOO strong here: legitimate
    /// non-regularized T-junctions carry odd radial counts.) Unlike the
    /// signed net-area-vector `mesh_open_ratio`, which returned WATERTIGHT
    /// on a body with nine radial-1 edges (the 73-FINDINGS seed-719 open
    /// protrusion, whose opposite walls' area vectors cancelled), a count
    /// cannot cancel.
    /// Env KEEL_RADIAL_DEBUG: dump every radial-1 edge (endpoints, curve
    /// kind, the lone fin's face surface) -- the open-sheet forensics probe.
    pub(crate) fn dump_radial_ones(&self) {
        use keel_geom::surface::Surface3;
        for (ek, e) in self.edges.iter() {
            if e.radial.len() != 1 {
                continue;
            }
            let (a, b) = (
                self.vertices.get(e.bounds.0).map(|v| v.point),
                self.vertices.get(e.bounds.1).map(|v| v.point),
            );
            let ck = e.curve.and_then(|(k, _)| self.curves.get(k));
            let kind = match ck {
                Some(keel_geom::curve::Curve3::Line(_)) => "line",
                Some(keel_geom::curve::Curve3::Circle(_)) => "circle",
                Some(keel_geom::curve::Curve3::Ellipse(_)) => "ellipse",
                Some(keel_geom::curve::Curve3::Nurbs(n)) if n.degree() <= 1 => "seg",
                Some(keel_geom::curve::Curve3::Nurbs(_)) => "nurbs",
                None => "none",
            };
            let surf = e
                .radial
                .first()
                .and_then(|&fk| self.fins.get(fk))
                .and_then(|f| self.loops.get(f.owner))
                .map(|l| l.face)
                .map(|face| match self.face_surface3(face) {
                    Some(Surface3::Plane(_)) => "plane",
                    Some(Surface3::Cylinder(_)) => "cylinder",
                    Some(Surface3::Cone(_)) => "cone",
                    Some(Surface3::Sphere(_)) => "sphere",
                    Some(Surface3::Torus(_)) => "torus",
                    None => "nurbs-surf",
                })
                .unwrap_or("?");
            eprintln!("  RADIAL1 {ek:?} {kind} on {surf}: {a:?} -> {b:?}");
        }
    }

    pub(crate) fn radial_balanced(&self) -> bool {
        for (_, e) in self.edges.iter() {
            if e.radial.len() == 1 {
                // Zero-length radial-1 edges are surgery LINT (a collapsed
                // spur remnant), not an open sheet: no area can hang off a
                // point. Only a radial-1 edge of REAL length marks a
                // boundary.
                let (Some(a), Some(b)) = (
                    self.vertices.get(e.bounds.0).map(|v| v.point),
                    self.vertices.get(e.bounds.1).map(|v| v.point),
                ) else {
                    return false;
                };
                if (a - b).norm() > 1e-9 || e.bounds.0 != e.bounds.1 {
                    return false;
                }
            }
        }
        true
    }

    /// INDEPENDENT volume witness (dossier 77 Part 2): a generalized-
    /// winding-number membership volume over the body's tightened AABB,
    /// evaluated on a DETERMINISTIC low-discrepancy (R2) point set -- no
    /// RNG, so results are reproducible run to run. GWN sums signed solid
    /// angles (no divergence/flux reduction), so this is a genuine third
    /// integrator alongside the analytic mass and the signed-tetra mesh:
    /// their agreement is real verification, not one measurement twice.
    /// COST is O(n * triangles): a LAST-RESORT adjudicator for the gate,
    /// invoked only when mass and tessellation already disagree.
    pub(crate) fn gwn_volume(&self, n: usize) -> f64 {
        // The witness integrates over the CONFORMING mesh (Add 338): on the
        // cracked non-conforming soup the winding is ill-defined near cracks.
        let tris = self.boundary_triangles_watertight();
        if tris.is_empty() {
            return 0.0;
        }
        let mut lo = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut hi = Vec3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for t in &tris {
            for p in t {
                lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
                hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
            }
        }
        let ext = hi - lo;
        if !(ext.x > 0.0 && ext.y > 0.0 && ext.z > 0.0) {
            return 0.0;
        }
        // R2 low-discrepancy sequence (Roberts): x_k = frac(k * alpha),
        // alpha = (1/phi3, 1/phi3^2, 1/phi3^3) with phi3 the plastic number.
        const A1: f64 = 0.819_172_513_396_164_4;
        const A2: f64 = 0.671_043_606_703_789_2;
        const A3: f64 = 0.549_700_477_901_960_2;
        let mut hits = 0usize;
        for k in 0..n {
            let kf = (k + 1) as f64;
            let p = Vec3::new(
                lo.x + ext.x * (kf * A1).fract(),
                lo.y + ext.y * (kf * A2).fract(),
                lo.z + ext.z * (kf * A3).fract(),
            );
            if gwn_over(&tris, p) >= 0.5 {
                hits += 1;
            }
        }
        ext.x * ext.y * ext.z * (hits as f64 / n as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keel_geom::surface::Frame3;

    fn box_body(o: Vec3, d: f64) -> Body {
        let mut b = Body::new();
        b.block(o, d, d, d).unwrap();
        b
    }

    fn sphere_body(c: Vec3, r: f64) -> Body {
        let mut b = Body::new();
        b.sphere(Frame3::from_z(c, Vec3::new(0., 0., 1.)).unwrap(), r)
            .unwrap();
        b
    }

    #[test]
    fn mesh_volume_is_offset_robust() {
        // The signed-tetra divergence volume is translation-invariant in exact
        // arithmetic, but the raw world-origin form catastrophically cancels
        // far from the origin: a flat cone ~6+ units out read ~13% low and
        // false-flagged the soak's mass==mesh band. Recentering on a local
        // reference fixes it. (LOG Add. 264.)
        let cone = |z: f64| {
            let mut b = Body::new();
            b.cone(
                Frame3::from_z(Vec3::new(0., 0., z), Vec3::new(0., 0., 1.)).unwrap(),
                3.13,
                0.2,
            )
            .unwrap();
            b
        };
        let pi = core::f64::consts::PI;
        let exact = pi / 3.0 * 3.13 * 3.13 * 0.2;
        let near = cone(0.0).mesh_volume();
        let far = cone(-50.0).mesh_volume();
        assert!(
            (near - exact).abs() < 1e-2 * exact,
            "near {near} vs exact {exact}"
        );
        assert!(
            (far - exact).abs() < 1e-2 * exact,
            "far {far} vs exact {exact}"
        );
        assert!(
            (near - far).abs() < 1e-3 * exact,
            "not translation-invariant: {near} vs {far}"
        );
    }

    // ---- Task 0 (MANDATE): winding-number soundness -------------------

    #[test]
    fn gwn_box_inside_is_one_outside_is_zero() {
        // Magnitude ladder of sizes and positions.
        for &(scale, shift) in &[(1.0, 0.0), (10.0, 0.0), (0.5, 50.0), (3.0, -20.0)] {
            let o = Vec3::new(shift, shift, shift);
            let b = box_body(o, scale);
            let inside = o + Vec3::new(scale * 0.5, scale * 0.5, scale * 0.5);
            let outside = o + Vec3::new(scale * 3.0, 0.0, 0.0);
            let wi = b.generalized_winding_number(inside);
            let wo = b.generalized_winding_number(outside);
            assert!((wi - 1.0).abs() < 1e-3, "box inside w={wi} (scale {scale})");
            assert!(wo.abs() < 1e-3, "box outside w={wo} (scale {scale})");
        }
    }

    #[test]
    fn gwn_sphere_inside_is_one_outside_is_zero() {
        for &(r, shift) in &[(1.0, 0.0), (5.0, 0.0), (2.0, 30.0), (0.5, -10.0)] {
            let c = Vec3::new(shift, -shift, shift * 0.5);
            let b = sphere_body(c, r);
            let wi = b.generalized_winding_number(c); // center
            let wo = b.generalized_winding_number(c + Vec3::new(r * 4.0, 0.0, 0.0));
            assert!((wi - 1.0).abs() < 2e-3, "sphere center w={wi} (r {r})");
            assert!(wo.abs() < 2e-3, "sphere outside w={wo} (r {r})");
        }
    }

    fn cylinder_body(c: Vec3, r: f64, h: f64) -> Body {
        let mut b = Body::new();
        b.cylinder(Frame3::from_z(c, Vec3::new(0., 0., 1.)).unwrap(), r, h)
            .unwrap();
        b
    }

    fn nurbs_sphere_body(c: Vec3, r: f64) -> Body {
        let mut b = Body::new();
        b.nurbs_sphere(Frame3::from_z(c, Vec3::new(0., 0., 1.)).unwrap(), r)
            .unwrap();
        b
    }

    #[test]
    fn gwn_nurbs_sphere_inside_is_one_outside_is_zero() {
        // Task 0 (M7a): NURBS winding sound before classifying on it.
        for &(r, shift) in &[(1.0, 0.0), (4.0, 0.0), (2.0, 20.0), (0.5, -12.0)] {
            let c = Vec3::new(shift, -shift * 0.5, shift);
            let b = nurbs_sphere_body(c, r);
            let wi = b.generalized_winding_number(c); // centre
            let wo = b.generalized_winding_number(c + Vec3::new(r * 4.0, 0.0, 0.0));
            assert!(
                (wi - 1.0).abs() < 3e-3,
                "nurbs sphere centre w={wi} (r {r})"
            );
            assert!(wo.abs() < 3e-3, "nurbs sphere outside w={wo} (r {r})");
        }
    }

    #[test]
    fn gwn_nurbs_sphere_orientation_audit() {
        // Outward (local_geometry normal) gives +1 inside, not -1.
        let b = nurbs_sphere_body(Vec3::ZERO, 1.0);
        let w = b.generalized_winding_number(Vec3::new(0.1, 0.0, 0.0));
        assert!(w > 0.9, "nurbs orientation: inside should be +1, got {w}");
    }

    #[test]
    fn gwn_cylinder_inside_is_one_outside_is_zero() {
        // Task 0 (M6c): cylinder winding sound before classifying on it.
        for &(r, h, shift) in &[
            (1.0, 2.0, 0.0),
            (3.0, 8.0, 0.0),
            (0.5, 1.0, 25.0),
            (2.0, 4.0, -15.0),
        ] {
            let c = Vec3::new(shift, shift * 0.5, -shift);
            let b = cylinder_body(c, r, h);
            let inside = c + Vec3::new(0.0, 0.0, h * 0.5); // on the axis, mid-height
            let outside = c + Vec3::new(r * 4.0, 0.0, h * 0.5);
            let wi = b.generalized_winding_number(inside);
            let wo = b.generalized_winding_number(outside);
            assert!((wi - 1.0).abs() < 2e-3, "cyl inside w={wi} (r {r} h {h})");
            assert!(wo.abs() < 2e-3, "cyl outside w={wo} (r {r} h {h})");
        }
    }

    #[test]
    fn gwn_cylinder_orientation_and_graceful() {
        let b = cylinder_body(Vec3::ZERO, 1.0, 2.0); // axis z, [0,2]
        // Inside is +1 (orientation audit).
        let w = b.generalized_winding_number(Vec3::new(0.0, 0.0, 1.0));
        assert!(w > 0.9, "cyl inside winding should be +1, got {w}");
        // Crossing the lateral wall it is finite throughout and passes
        // through the ~0.5 band (the property ray-cast PMC lacks: it
        // would jump 0->1 with no transition). The coarse curved wall is
        // steep, so no per-step continuity bound is asserted.
        let mut crossed = false;
        for k in 0..=80 {
            let x = -2.0 + 4.0 * k as f64 / 80.0;
            let wx = b.generalized_winding_number(Vec3::new(x, 0.0, 1.0));
            assert!(wx.is_finite(), "cyl winding NaN at x={x}");
            assert!(
                (-0.5..=1.5).contains(&wx),
                "cyl winding {wx} blew up at x={x}"
            );
            if (wx - 0.5).abs() < 0.25 {
                crossed = true;
            }
        }
        assert!(crossed, "cyl winding never passed ~0.5 crossing the wall");
    }

    #[test]
    fn gwn_orientation_audit_is_positive_inside() {
        // A consistently outward boundary gives +1 inside, not -1: this
        // cross-checks the M3 face-side conventions (as M4 mass props
        // did) on a fresh, independent computation.
        let b = box_body(Vec3::ZERO, 2.0);
        let w = b.generalized_winding_number(Vec3::new(1.0, 1.0, 1.0));
        assert!(w > 0.9, "orientation: inside winding should be +1, got {w}");
    }

    #[test]
    fn gwn_degrades_gracefully_across_a_face() {
        // Crossing a face, w transitions continuously through ~0.5 with
        // no jumps or NaN (the property ray-cast PMC lacks).
        let b = box_body(Vec3::ZERO, 2.0); // [0,2]^3, face x=2
        let mut prev = b.generalized_winding_number(Vec3::new(-1.0, 1.0, 1.0));
        let mut crossed_half = false;
        for k in 0..=40 {
            let x = -1.0 + 4.0 * k as f64 / 40.0; // -1 .. 3 through x in [0,2]
            let w = b.generalized_winding_number(Vec3::new(x, 1.0, 1.0));
            assert!(w.is_finite(), "w NaN at x={x}");
            assert!((w - prev).abs() < 0.6, "winding jump at x={x}: {prev}->{w}");
            if (w - 0.5).abs() < 0.2 {
                crossed_half = true;
            }
            prev = w;
        }
        assert!(
            crossed_half,
            "winding never passed through ~0.5 crossing the face"
        );
    }

    #[test]
    fn gwn_is_deterministic() {
        let b = sphere_body(Vec3::ZERO, 1.0);
        let p = Vec3::new(0.1, 0.2, 0.3);
        assert_eq!(
            b.generalized_winding_number(p).to_bits(),
            b.generalized_winding_number(p).to_bits()
        );
    }
}
