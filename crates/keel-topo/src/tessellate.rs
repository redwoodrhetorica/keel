//! Coarse boundary tessellation of analytic faces into OUTWARD-oriented
//! triangles, for the generalized winding number (M6b). This is an
//! internal classification aid, not a user-facing facet product: it
//! needs only enough fidelity that the summed solid angle of points
//! well off the surface is robustly ~1 (inside) or ~0 (outside).
//!
//! M6b covers planar and spherical faces (box + sphere booleans).
//! Cylinder/cone/torus tessellation is M6c (block-cylinder booleans).

use crate::body::Body;
use crate::entity::FaceKey;
use keel_geom::surface::Surface3;
use keel_math::vec::Vec3;

/// Number of chord segments to span an `span`-radian arc of radius
/// `radius` so the chord deviates from the arc by at most `tol`
/// (parity item 98, adaptive tessellation). `None` -> the fixed
/// `default` (the legacy density, so the default tessellation -- and the
/// volume oracle -- is unchanged). The chord error of one step d(phi) is
/// radius*(1 - cos(d(phi)/2)) ~ radius*d(phi)^2/8, giving
/// n >= span * sqrt(radius / (8*tol)).
pub(crate) fn arc_segments(span: f64, radius: f64, tol: Option<f64>, default: usize) -> usize {
    match tol {
        Some(t) if t > 0.0 && radius > 0.0 && span > 0.0 => {
            let n = (span.abs() * (radius / (8.0 * t)).sqrt()).ceil() as usize;
            n.clamp(8, 4096)
        }
        _ => default,
    }
}

impl Body {
    /// Outward-oriented triangles covering a face's trimmed region.
    /// Empty for unsupported (non-planar/non-spherical) faces in M6b.
    pub(crate) fn tessellate_face(&self, face: FaceKey) -> Vec<[Vec3; 3]> {
        crate::profile::count(&crate::profile::TESS_FACE_CALLS);
        self.tessellate_face_opt(face, None)
    }

    /// Tessellate the whole body to outward-oriented triangles (parity
    /// item 94): every face's facets at the default density, or refined
    /// to chord tolerance `tol` on curved faces (the item-98 adaptive
    /// machinery). The public body-level facet output; `render_mesh` /
    /// `render_mesh_tol` add edge/silhouette lines on top of this.
    pub fn facets(&self, tol: Option<f64>) -> Vec<[Vec3; 3]> {
        self.face_keys()
            .into_iter()
            .flat_map(|f| self.tessellate_face_opt(f, tol))
            .collect()
    }

    /// Axis-aligned bounding box `(min, max)` of a single face's extent, or
    /// None if the face has no facets. Tessellated to a fine chord (1e-4) so it
    /// is BULGE-SAFE -- it covers the curved surface to within that chord, never
    /// under-reporting the extent by more than 1e-4. The boolean broad phase
    /// uses it to reject NON-overlapping face pairs whose unbounded-surface SSI
    /// would otherwise reach a far / unfittable seam (e.g. a countersink cone vs
    /// a hole across the plate: disjoint faces, no real seam).
    pub(crate) fn face_aabb(&self, face: FaceKey) -> Option<(Vec3, Vec3)> {
        let tris = self.tessellate_face_opt(face, Some(1e-4));
        let mut lo = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut hi = Vec3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for t in &tris {
            for p in t {
                lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
                hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
            }
        }
        lo.x.is_finite().then_some((lo, hi))
    }

    /// Like `tessellate_face`, but tessellate curved analytic faces to a
    /// chord tolerance `tol` (parity item 98). The default-density path
    /// (`tessellate_face`) is unchanged, so the winding/volume oracle is
    /// untouched.
    pub(crate) fn tessellate_face_tol(&self, face: FaceKey, tol: f64) -> Vec<[Vec3; 3]> {
        crate::profile::count(&crate::profile::TESS_FACE_CALLS);
        self.tessellate_face_opt(face, Some(tol))
    }

    fn tessellate_face_opt(&self, face: FaceKey, tol: Option<f64>) -> Vec<[Vec3; 3]> {
        // Re-entrancy guard: boundary-conforming face tessellation samples its
        // edges via edge_polyline_opt, whose arc disambiguation
        // (true_arc_span) tessellates the edge's INCIDENT faces -- including,
        // possibly, the face already being tessellated. The re-entrant call
        // returns empty (true_arc_span treats that as no-info and the OTHER
        // incident face still disambiguates), breaking the recursion.
        thread_local! {
            static IN_PROGRESS: std::cell::RefCell<std::collections::HashSet<FaceKey>> =
                std::cell::RefCell::new(std::collections::HashSet::new());
        }
        if !IN_PROGRESS.with(|s| s.borrow_mut().insert(face)) {
            return Vec::new();
        }
        let out = self.tessellate_face_dispatch(face, tol);
        IN_PROGRESS.with(|s| s.borrow_mut().remove(&face));
        out
    }

    fn tessellate_face_dispatch(&self, face: FaceKey, tol: Option<f64>) -> Vec<[Vec3; 3]> {
        let Some((sk, sense)) = self.faces.get(face).and_then(|f| f.surface) else {
            return Vec::new();
        };
        match self.surfaces.get(sk) {
            Some(crate::entity::SurfaceGeom::Analytic(surf)) => match surf {
                Surface3::Plane(p) => self.tessellate_planar(face, p.frame.z, sense),
                Surface3::Sphere(s) => {
                    self.tessellate_sphere(face, s.frame.origin, s.radius, sense, tol)
                }
                Surface3::Cylinder(c) => self.tessellate_cylinder(face, &c.clone(), sense, tol),
                Surface3::Cone(c) => self.tessellate_cone(face, &c.clone(), sense, tol),
                Surface3::Torus(t) => self.tessellate_torus(face, &t.clone(), sense, tol),
            },
            Some(crate::entity::SurfaceGeom::Nurbs(n)) => {
                self.tessellate_nurbs(face, &n.clone(), sense)
            }
            None => Vec::new(),
        }
    }

    /// EDGE-FIRST (watertight) tessellation for the worker/render mesh: every
    /// face derives its boundary from the SAME shared per-edge polyline
    /// (`edge_polyline_opt`), so two faces meeting along a curved rim emit
    /// IDENTICAL vertices and the welded triangle soup has zero boundary edges.
    ///
    /// This is a SEPARATE path from `tessellate_face` (the GWN/boolean
    /// classifier and the mass==mesh oracle, both left byte-identical): the
    /// clean analytic bands (cylinder/cone, full torus) and all planar faces
    /// conform; spheres, NURBS, and complex-trim analytic faces fall back to the
    /// proven non-conforming tessellation (coverage over watertightness there).
    pub(crate) fn tessellate_face_watertight(
        &self,
        face: FaceKey,
        tol: Option<f64>,
    ) -> Vec<[Vec3; 3]> {
        let Some((sk, sense)) = self.faces.get(face).and_then(|f| f.surface) else {
            return Vec::new();
        };
        let conforming = match self.surfaces.get(sk) {
            Some(crate::entity::SurfaceGeom::Analytic(surf)) => match surf {
                Surface3::Plane(p) => self.tessellate_planar_conforming(face, p.frame.z, sense, tol),
                Surface3::Cylinder(cy) => self
                    .tessellate_lateral_conforming(
                        face, cy.frame.origin, cy.frame.x, cy.frame.y, cy.frame.z, sense, tol,
                    )
                    // Non-wrapping trimmed patch the band path declines (a
                    // fillet band, a clipped-seam bite): the unrolled-earcut
                    // path (Add 336) is conforming BY CONSTRUCTION -- it
                    // builds its boundary from loop_polygon_conforming's
                    // shared per-edge polylines -- so it belongs in the
                    // watertight dispatch, not just the oracle path. The
                    // measured cracked-flux cluster was dominated by exactly
                    // these laterals bailing to the non-conforming grid.
                    .or_else(|| {
                        let u = self.tessellate_cylinder_unrolled(face, cy, sense, tol);
                        if std::env::var("KEEL_CRACK_DEBUG").is_ok() {
                            eprintln!(
                                "WTCYL {face:?}: lateral_conforming=None unrolled={} loops={}",
                                u.is_some(),
                                self.faces.get(face).map(|f| f.loops.len()).unwrap_or(0)
                            );
                        }
                        u
                    })
                    .unwrap_or_default(),
                Surface3::Cone(co) => self
                    .tessellate_lateral_conforming(
                        face, co.frame.origin, co.frame.x, co.frame.y, co.frame.z, sense, tol,
                    )
                    .unwrap_or_default(),
                Surface3::Torus(t) => self
                    .tessellate_torus_conforming(face, t, sense, tol)
                    .unwrap_or_default(),
                Surface3::Sphere(s) => self
                    .tessellate_sphere_cap_conforming(face, s.frame.origin, s.radius, sense, tol)
                    .unwrap_or_default(),
            },
            _ => Vec::new(),
        };
        if conforming.is_empty() {
            // Sphere / NURBS / declined-analytic: keep the proven mesh.
            self.tessellate_face_opt(face, tol)
        } else {
            conforming
        }
    }

    /// Per-fin oriented boundary polylines of a loop, each sampled ONCE from the
    /// shared per-edge `edge_polyline_opt` and reversed when the fin runs the
    /// edge backward. The single source of truth that makes adjacent faces agree
    /// on a shared rim vertex-for-vertex.
    fn fin_ring(
        &self,
        lk: crate::entity::LoopKey,
        tol: Option<f64>,
    ) -> Vec<(crate::entity::EdgeKey, bool, Vec<Vec3>)> {
        let mut out = Vec::new();
        let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
            return out;
        };
        let mut cur = entry;
        while let Some(fin) = self.fins.get(cur) {
            if let Some(mut poly) = self.edge_polyline_opt(fin.edge, tol) {
                if !fin.forward {
                    poly.reverse();
                }
                if poly.len() >= 2 {
                    out.push((fin.edge, fin.forward, poly));
                }
            }
            cur = fin.next;
            if cur == entry {
                break;
            }
        }
        out
    }

    /// A loop's boundary polygon built by concatenating its fins' shared-edge
    /// polylines (the conforming analogue of `loop_polygon`). Straight-edge
    /// loops (box faces) reduce to the corner vertices exactly, so all-planar
    /// bodies stay byte-identical.
    fn loop_polygon_conforming(&self, lk: crate::entity::LoopKey, tol: Option<f64>) -> Vec<Vec3> {
        let mut verts: Vec<Vec3> = Vec::new();
        for (_, _, poly) in self.fin_ring(lk, tol) {
            for p in poly {
                if verts.last().map(|q| (*q - p).norm() > 1e-9).unwrap_or(true) {
                    verts.push(p);
                }
            }
        }
        if verts.len() >= 2 && (verts[0] - verts[verts.len() - 1]).norm() <= 1e-9 {
            verts.pop();
        }
        verts
    }

    /// Conforming planar tessellation: identical machinery to `tessellate_planar`
    /// (ear-clip outer, holed bridge for rings, reversed fan fallback) but the
    /// loop polygons come from the shared per-edge polylines, so a cap's hole
    /// rim matches the bore wall's rim vertex-for-vertex.
    fn tessellate_planar_conforming(
        &self,
        face: FaceKey,
        nz: Vec3,
        sense: bool,
        tol: Option<f64>,
    ) -> Vec<[Vec3; 3]> {
        let outward = if sense { nz } else { nz * -1.0 };
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        if loops.is_empty() {
            return Vec::new();
        }
        if loops.len() > 1 && std::env::var("KEEL_TESS_DEBUG").is_ok() {
            for &lk in &loops {
                for (edge, _f, poly) in self.fin_ring(lk, tol) {
                    let kind = self
                        .edges
                        .get(edge)
                        .and_then(|e| e.curve)
                        .and_then(|(ck, _)| self.curves.get(ck))
                        .map(|c| match c {
                            keel_geom::curve::Curve3::Line(_) => "line",
                            keel_geom::curve::Curve3::Circle(_) => "circle",
                            keel_geom::curve::Curve3::Ellipse(_) => "ellipse",
                            keel_geom::curve::Curve3::Nurbs(_) => "nurbs",
                        })
                        .unwrap_or("none");
                    eprintln!(
                        "  tess_plane {face:?} nz.z={:.3} loop_edge={edge:?} {kind} npts={}",
                        nz.z,
                        poly.len()
                    );
                }
            }
        }
        let polys: Vec<Vec<Vec3>> = loops
            .iter()
            .map(|&lk| self.loop_polygon_conforming(lk, tol))
            .collect();
        if polys.len() > 1
            && polys.iter().all(|p| p.len() >= 3)
            && let Some(tris) =
                Self::triangulate_holed(polys[0].clone(), polys[1..].to_vec(), nz, outward)
        {
            return tris;
        }
        let mut tris = Vec::new();
        for (li, poly) in polys.iter().enumerate() {
            if poly.len() < 3 {
                continue;
            }
            let loop_out = if li == 0 { outward } else { outward * -1.0 };
            if li == 0 {
                for [ia, ib, ic] in earclip_3d(poly, nz) {
                    tris.push(orient([poly[ia], poly[ib], poly[ic]], loop_out));
                }
            } else {
                let n = poly.len();
                let centroid = poly.iter().fold(Vec3::ZERO, |a, p| a + *p) * (1.0 / n as f64);
                for i in 0..n {
                    tris.push(orient([centroid, poly[i], poly[(i + 1) % n]], loop_out));
                }
            }
        }
        tris
    }

    /// Conforming tessellation of a CYLINDER or CONE lateral band: connect the
    /// two circular rim polylines (taken from the shared per-edge sampler) with
    /// an index-proportional ribbon. Returns None (caller falls back to the grid
    /// tessellator) unless the face is a clean axis-perpendicular band -- exactly
    /// two distinct circle-rim heights, every boundary edge a circle or line, no
    /// NURBS/ellipse/tilted trim. Outward is radial*sense (the dominant normal
    /// component; `orient` only needs the correct hemisphere, and the worker
    /// recomputes the flat facet normal from the winding anyway).
    fn tessellate_lateral_conforming(
        &self,
        face: FaceKey,
        origin: Vec3,
        ex: Vec3,
        ey: Vec3,
        ez: Vec3,
        sense: bool,
        tol: Option<f64>,
    ) -> Option<Vec<[Vec3; 3]>> {
        use keel_geom::curve::Curve3;
        let mut heights = self.cyl_circle_heights(face, origin, ez);
        heights.sort_by(f64::total_cmp);
        heights.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        if heights.len() != 2 {
            return None;
        }
        let (hlo, hhi) = (heights[0], heights[1]);
        if hhi - hlo <= 1e-9 {
            return None;
        }
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        let mut lower: Vec<Vec3> = Vec::new();
        let mut upper: Vec<Vec3> = Vec::new();
        for lk in &loops {
            for (edge, _fwd, poly) in self.fin_ring(*lk, tol) {
                let Some((ck, _)) = self.edges.get(edge).and_then(|e| e.curve) else {
                    return None;
                };
                match self.curves.get(ck) {
                    Some(Curve3::Line(_)) => {}
                    Some(Curve3::Nurbs(n)) if n.degree() <= 1 => {}
                    Some(Curve3::Circle(c)) => {
                        let nrm = c.x_axis.cross(c.y_axis);
                        if nrm.dot(ez).abs() < 1.0 - 1e-6 {
                            return None; // tilted rim: leave to the cap-plane grid
                        }
                        let h = (c.center - origin).dot(ez);
                        if (h - hlo).abs() <= (h - hhi).abs() {
                            lower.extend(poly);
                        } else {
                            upper.extend(poly);
                        }
                    }
                    _ => return None,
                }
            }
        }
        if lower.len() < 3 || upper.len() < 3 {
            return None;
        }
        let sgn = if sense { 1.0 } else { -1.0 };
        let angle = |q: Vec3| {
            let w = q - origin;
            w.dot(ey).atan2(w.dot(ex))
        };
        let outward = |q: Vec3| {
            let w = q - origin;
            (w - ez * w.dot(ez)) * sgn
        };
        let (low_ring, low_closed) = order_ring(lower, &angle);
        let (up_ring, up_closed) = order_ring(upper, &angle);
        if low_closed != up_closed {
            return None;
        }
        if std::env::var("KEEL_CRACK_DEBUG").is_ok() {
            eprintln!(
                "LATCONF {face:?}: loops={} closed={} low={} up={}",
                self.faces.get(face).map(|f| f.loops.len()).unwrap_or(0),
                low_closed,
                low_ring.len(),
                up_ring.len()
            );
        }
        Some(orient_outward(
            ribbon(&low_ring, &up_ring, low_closed, &angle),
            &outward,
        ))
    }

    /// Conforming tessellation of a FULL (closed-major) torus band (a bore-rim
    /// fillet): the two circular rims come from the shared per-edge sampler so
    /// they match the neighbouring cap and cylinder, and intermediate tube rows
    /// follow the minor-arc curvature so the mesh volume stays faithful. Returns
    /// None for partial-major tori, tilted/odd rims, or anything but two circle
    /// rims (caller falls back to the grid).
    fn tessellate_torus_conforming(
        &self,
        face: FaceKey,
        torus: &keel_geom::surface::Torus3,
        sense: bool,
        tol: Option<f64>,
    ) -> Option<Vec<[Vec3; 3]>> {
        use keel_geom::curve::Curve3;
        let tau = core::f64::consts::TAU;
        let (c, ex, ey, ez, rmaj, rmin) = (
            torus.frame.origin,
            torus.frame.x,
            torus.frame.y,
            torus.frame.z,
            torus.major,
            torus.minor,
        );
        let sgn = if sense { 1.0 } else { -1.0 };
        let v_of = |p: Vec3| {
            let w = p - c;
            let z = w.dot(ez);
            let d = (w - ez * z).norm();
            z.atan2(d - rmaj)
        };
        let u_angle = |p: Vec3| {
            let w = p - c;
            w.dot(ey).atan2(w.dot(ex))
        };
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        let mut rims: Vec<(f64, Vec<Vec3>)> = Vec::new();
        for lk in &loops {
            for (edge, _fwd, poly) in self.fin_ring(*lk, tol) {
                // No curve = a straight seam edge; skip it (the rims are circles).
                let Some((ck, _)) = self.edges.get(edge).and_then(|e| e.curve) else {
                    continue;
                };
                match self.curves.get(ck) {
                    // The major seam is a meridian minor-arc (a circle whose plane
                    // CONTAINS the bore axis, so its normal is perpendicular to ez)
                    // and straight/low-degree edges are seam connectors: only the
                    // AXIS-PERPENDICULAR circles are the cap/cylinder rims we mesh
                    // between. Skip everything else; reconstruct the tube from the
                    // surface between the two rims.
                    Some(Curve3::Circle(ci))
                        if ci.x_axis.cross(ci.y_axis).dot(ez).abs() >= 1.0 - 1e-6 =>
                    {
                        let v = v_of(ci.center + ci.x_axis * ci.radius);
                        if let Some(slot) = rims.iter_mut().find(|(vv, _)| (*vv - v).abs() < 1e-4) {
                            slot.1.extend(poly);
                        } else {
                            rims.push((v, poly));
                        }
                    }
                    _ => {}
                }
            }
        }
        if rims.len() != 2 {
            return None;
        }
        rims.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut it = rims.into_iter();
        let (v0, ring0) = it.next().unwrap();
        let (v1, ring1) = it.next().unwrap();
        let outward = |q: Vec3| {
            let w = q - c;
            let z = w.dot(ez);
            let radial = w - ez * z;
            let rn = radial.norm();
            let tube_center = if rn > 1e-12 { c + radial * (rmaj / rn) } else { c };
            (q - tube_center) * sgn
        };
        let (b0, c0) = order_ring(ring0, &u_angle);
        let (b1, c1) = order_ring(ring1, &u_angle);
        if !c0 || !c1 {
            return None; // partial-major torus: leave to the grid
        }
        let nv = arc_segments((v1 - v0).abs(), rmin, tol, 16).max(2);
        let nu = b0.len().max(b1.len()).max(8);
        let pt = |u: f64, v: f64| -> Vec3 {
            let radial = ex * u.cos() + ey * u.sin();
            c + radial * (rmaj + rmin * v.cos()) + ez * (rmin * v.sin())
        };
        // Build the whole tube (all v-strips) in the ribbon's natural winding,
        // then orient ONCE: a single vote over the full tube lets the reliable
        // mid-tube triangles fix the global orientation, instead of each thin
        // strip (especially the near-tangent rim strips at v0/v1) voting on its
        // own ambiguous normals.
        let mut tris = Vec::new();
        let mut prev = b0.clone();
        for k in 1..nv {
            let v = v0 + (v1 - v0) * k as f64 / nv as f64;
            let cur: Vec<Vec3> = (0..nu).map(|i| pt(tau * i as f64 / nu as f64, v)).collect();
            tris.extend(ribbon(&prev, &cur, true, &u_angle));
            prev = cur;
        }
        tris.extend(ribbon(&prev, &b1, true, &u_angle));
        Some(orient_outward(tris, &outward))
    }

    /// Grid-tessellate a NURBS face over its parameter domain into
    /// outward-oriented triangles (outward = the surface `local_geometry`
    /// normal, sense-adjusted; the cell-center fallback handles
    /// parameterization singularities like sphere poles). Whole-surface
    /// faces only in M7a; trimmed NURBS fragments are M7a Task 4 /
    /// M7b.
    pub(crate) fn tessellate_nurbs(
        &self,
        face: FaceKey,
        nurbs: &keel_geom::nurbs_surface::NurbsSurface,
        sense: bool,
    ) -> Vec<[Vec3; 3]> {
        let ((u0, u1), (v0, v1)) = nurbs.domain();
        const NU: usize = 40;
        const NV: usize = 28;
        let sgn = if sense { 1.0 } else { -1.0 };
        // A trimmed cap fragment keeps only triangles on the cap side of
        // its bounding SSI circle plane (the NURBS analogue of the sphere
        // cap-side filter); a whole-surface face meshes fully.
        let cap = self.nurbs_cap_trim(face);
        let on_cap = |q: Vec3| -> bool {
            match cap {
                Some((cc, ax, side)) => ((q - cc).dot(ax) * side) >= 0.0,
                None => true,
            }
        };
        let mut tris = Vec::new();
        let pt = |i: usize, n: usize, lo: f64, hi: f64| lo + (hi - lo) * i as f64 / n as f64;
        for i in 0..NU {
            let ua = pt(i, NU, u0, u1);
            let ub = pt(i + 1, NU, u0, u1);
            for j in 0..NV {
                let va = pt(j, NV, v0, v1);
                let vb = pt(j + 1, NV, v0, v1);
                let a = nurbs.point(ua, va);
                let b = nurbs.point(ub, va);
                let c = nurbs.point(ub, vb);
                let d = nurbs.point(ua, vb);
                let (uc, vc) = (0.5 * (ua + ub), 0.5 * (va + vb));
                let outward = nurbs
                    .local_geometry(uc, vc)
                    .ok()
                    .map(|g| g.normal * sgn)
                    .unwrap_or_else(|| (b - a).cross(d - a) * sgn);
                for tri in [[a, b, c], [a, c, d]] {
                    let cen = (tri[0] + tri[1] + tri[2]) * (1.0 / 3.0);
                    if on_cap(cen) {
                        tris.push(orient(tri, outward));
                    }
                }
            }
        }
        tris
    }

    /// If a NURBS `face` is a CAP trimmed by a single CLOSED SSI circle,
    /// return the circle plane (point, unit normal) and the cap-side
    /// sign. A face bounded by TWO OR MORE closed circles is a TUBE or
    /// band (a scaled cylinder/cone lateral, task 43), not a cap: its
    /// whole parameter domain is the face, so it must NOT be cap-trimmed
    /// (trimming to one rim's "apex side" would slice the tube in half).
    fn nurbs_cap_trim(&self, face: FaceKey) -> Option<(Vec3, Vec3, f64)> {
        let mut found: Option<(Vec3, Vec3)> = None;
        for lk in self.faces.get(face).map(|f| f.loops.clone())? {
            let entry = self.loops.get(lk).and_then(|l| l.fin)?;
            let mut cur = entry;
            loop {
                let fin = self.fins.get(cur)?;
                let closed = self.edges.get(fin.edge).map(|e| e.is_closed()) == Some(true);
                if closed
                    && let Some((ck, _)) = self.edges.get(fin.edge).and_then(|e| e.curve)
                    && let Some(cv) = self.curves.get(ck)
                    && let Some((center_c, ax)) = crate::boolean::closed_curve_center_axis(cv)
                {
                    if found.is_some() {
                        return None; // two closed rims: a tube, not a cap
                    }
                    found = Some((center_c, ax));
                }
                cur = fin.next;
                if cur == entry {
                    break;
                }
            }
        }
        let (center_c, ax) = found?;
        let apex = self.face_interior_point(face)?;
        let side = if (apex - center_c).dot(ax) >= 0.0 {
            1.0
        } else {
            -1.0
        };
        Some((center_c, ax, side))
    }

    /// The tube-angle [v_lo, v_hi] span a torus face occupies. The full
    /// tube (0, TAU) when the face covers its whole closed surface (the
    /// torus primitive); otherwise the min/max boundary-vertex tube angle
    /// (a partial-tube patch such as a fillet's quarter-torus ring).
    fn torus_tube_span(&self, face: FaceKey, t: &keel_geom::surface::Torus3) -> (f64, f64) {
        let tau = core::f64::consts::TAU;
        if self.face_covers_closed_surface(face) {
            return (0.0, tau);
        }
        let (c, ez, rmaj) = (t.frame.origin, t.frame.z, t.major);
        // Tube angle v of every boundary vertex. The naive min/max picks the
        // WRONG arc when the face's v-span straddles atan2's branch cut at +-pi
        // (a CONCAVE boss rim occupies v in [pi, 3pi/2], whose 3pi/2 point reads
        // as -pi/2, so min/max would span the complementary 270 deg). Resolve the
        // span the periodic way -- the minimal arc covering the samples, found by
        // the LARGEST GAP (mirrors massprops' projected_rect_bounds), so the
        // mesh trims to the SAME quarter the analytic mass integrates.
        let mut vs: Vec<f64> = Vec::new();
        for &lk in self.faces.get(face).map(|f| &f.loops).into_iter().flatten() {
            let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                continue;
            };
            let mut cur = entry;
            while let Some(fin) = self.fins.get(cur) {
                if let Some(p) = self
                    .fin_end_vertex(cur)
                    .and_then(|vk| self.vertices.get(vk))
                    .map(|v| v.point)
                {
                    let w = (p - c) - ez * (p - c).dot(ez);
                    if let Some(radial) = w.try_normalize() {
                        let d = p - (c + radial * rmaj);
                        vs.push(d.dot(ez).atan2(d.dot(radial)).rem_euclid(tau));
                    }
                }
                cur = fin.next;
                if cur == entry {
                    break;
                }
            }
        }
        if vs.len() < 2 {
            return (0.0, tau);
        }
        vs.sort_by(f64::total_cmp);
        let n = vs.len();
        let mut best_gap = tau - (vs[n - 1] - vs[0]);
        let mut lo = vs[0];
        for i in 1..n {
            let g = vs[i] - vs[i - 1];
            if g > best_gap {
                best_gap = g;
                lo = vs[i];
            }
        }
        // A near-full ring (largest gap explained by sampling density) is the
        // full tube; otherwise the covered arc is [lo, lo + (tau - best_gap)].
        if best_gap <= 1.6 * tau / 64.0 {
            (0.0, tau)
        } else {
            (lo, lo + (tau - best_gap))
        }
    }

    /// Tessellate a ring torus. point(u, v) = c + (R + rr cos v)*
    /// (ex cos u + ey sin u) + ez * rr sin v; outward points away from the
    /// tube centreline, sense-adjusted. Full revolution in u; the tube
    /// angle v is trimmed to the face's span (so a fillet's quarter-torus
    /// ring meshes only its tube quarter).
    fn tessellate_torus(
        &self,
        face: FaceKey,
        torus: &keel_geom::surface::Torus3,
        sense: bool,
        tol: Option<f64>,
    ) -> Vec<[Vec3; 3]> {
        let (c, ex, ey, ez, rmaj, rmin) = (
            torus.frame.origin,
            torus.frame.x,
            torus.frame.y,
            torus.frame.z,
            torus.major,
            torus.minor,
        );
        let tau = core::f64::consts::TAU;
        let sgn = if sense { 1.0 } else { -1.0 };
        let (vlo, vhi) = self.torus_tube_span(face, torus);
        // Adaptive (item 98): major-ring count from the outer radius, tube
        // count from the minor radius. The full major span (tau) is a
        // conservative bound for partial-major patches.
        let nu = arc_segments(tau, rmaj + rmin, tol, 64);
        let nv = arc_segments((vhi - vlo).abs(), rmin, tol, 32);
        let pt = |u: f64, v: f64| -> Vec3 {
            let radial = ex * u.cos() + ey * u.sin();
            c + radial * (rmaj + rmin * v.cos()) + ez * (rmin * v.sin())
        };
        let nrm = |u: f64, v: f64| -> Vec3 {
            let radial = ex * u.cos() + ey * u.sin();
            (radial * v.cos() + ez * v.sin()) * sgn
        };
        let mut tris = Vec::new();
        for i in 0..nu {
            let u0 = tau * i as f64 / nu as f64;
            let u1 = tau * (i + 1) as f64 / nu as f64;
            for j in 0..nv {
                let v0 = vlo + (vhi - vlo) * j as f64 / nv as f64;
                let v1 = vlo + (vhi - vlo) * (j + 1) as f64 / nv as f64;
                let a = pt(u0, v0);
                let b = pt(u0, v1);
                let cc = pt(u1, v1);
                let d = pt(u1, v0);
                tris.push(orient([a, b, cc], nrm(u0 + 0.0, 0.5 * (v0 + v1))));
                tris.push(orient([a, cc, d], nrm(0.5 * (u0 + u1), 0.5 * (v0 + v1))));
            }
        }
        tris
    }

    /// The angular [phi_lo, phi_hi] span a cylindrical face occupies,
    /// in the frame's (ex, ey) basis. Returns the full wrap (0, TAU) when
    /// the face carries a CLOSED circle edge (a whole lateral or SSI-
    /// trimmed band); otherwise the min/max boundary-vertex angle (a
    /// partial-angle patch such as a fillet's quarter-cylinder blend).
    pub(crate) fn cyl_angular_span(
        &self,
        face: FaceKey,
        origin: Vec3,
        ex: Vec3,
        ey: Vec3,
        ez: Vec3,
    ) -> (f64, f64) {
        let tau = core::f64::consts::TAU;
        let Some(f) = self.faces.get(face) else {
            return (0.0, tau);
        };
        // (The old first-arc shortcut that read edge.arc_sweep as an
        // AZIMUTH span is gone: arc_sweep is a CURVE-PARAMETER sweep
        // (the loop_polygon and massprops reading), and the two only
        // coincide for coaxial circles. Wide revolve sectors are
        // handled below: loop_polygon follows swept arcs and the
        // unwrapped cumulative span never crosses the atan2 branch
        // cut. Task 29 semantic reconciliation, step 1.)
        // Closed boundary edge (a full-circle rim): whole revolution.
        for &lk in &f.loops {
            let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                continue;
            };
            let mut cur = entry;
            while let Some(fin) = self.fins.get(cur) {
                if self.edges.get(fin.edge).map(|e| e.is_closed()) == Some(true) {
                    return (0.0, tau);
                }
                cur = fin.next;
                if cur == entry {
                    break;
                }
            }
        }
        // Boundary SAMPLE angles (loop_polygon follows arcs, so the
        // span is right even when the trim is curved), skipping
        // near-axis points (a cone APEX has no angle and previously
        // polluted the span). The span is the complement of the
        // LARGEST angular gap, which is branch-cut-free (a plain
        // min..max breaks when the patch straddles +-pi).
        // A loop whose UNWRAPPED cumulative angle range covers a full
        // turn bounds a full revolution even when no single closed
        // edge survives (a seam imprint splits each rim into arcs):
        // the sample-gap complement below would otherwise eat one
        // sampling step out of the ring (the M5 gate caught exactly
        // this on the drilled-plate lateral: span tau - pi/8, mesh
        // short by 16 percent).
        for &lk in &f.loops {
            let (mut cum, mut prev) = (0.0f64, f64::NAN);
            let (mut clo, mut chi) = (0.0f64, 0.0f64);
            for p in self.loop_polygon(lk) {
                let w = p - origin;
                let w = w - ez * w.dot(ez);
                if w.norm() < 1e-9 * (1.0 + (p - origin).norm()) {
                    continue;
                }
                let a = w.dot(ey).atan2(w.dot(ex));
                if prev.is_nan() {
                    prev = a;
                    continue;
                }
                let mut d = a - prev;
                if d > core::f64::consts::PI {
                    d -= tau;
                }
                if d < -core::f64::consts::PI {
                    d += tau;
                }
                cum += d;
                prev = a;
                clo = clo.min(cum);
                chi = chi.max(cum);
            }
            if chi - clo >= tau - 1e-6 {
                return (0.0, tau);
            }
        }
        // EXACT per-loop azimuth INTERVALS (task 29 metric layer): each
        // loop's continuous unwrapped walk covers [a0+clo, a0+chi],
        // independent of sampling density: the old point-sample gap
        // complement ate one sampling step out of arc-bounded pieces.
        // The span is the complement of the largest gap between the
        // merged intervals.
        let mut intervals: Vec<(f64, f64)> = Vec::new();
        for &lk in &f.loops {
            let (mut cum, mut prev, mut a0) = (0.0f64, f64::NAN, f64::NAN);
            let (mut clo, mut chi) = (0.0f64, 0.0f64);
            for p in self.loop_polygon(lk) {
                let w = p - origin;
                let w = w - ez * w.dot(ez);
                if w.norm() < 1e-9 * (1.0 + (p - origin).norm()) {
                    continue; // on the axis (apex/pole): no angle
                }
                let a = w.dot(ey).atan2(w.dot(ex));
                if prev.is_nan() {
                    prev = a;
                    a0 = a;
                    continue;
                }
                let mut d = a - prev;
                if d > core::f64::consts::PI {
                    d -= tau;
                }
                if d < -core::f64::consts::PI {
                    d += tau;
                }
                cum += d;
                prev = a;
                clo = clo.min(cum);
                chi = chi.max(cum);
            }
            if !a0.is_nan() && chi > clo {
                intervals.push((a0 + clo, a0 + chi));
            }
        }
        if intervals.is_empty() {
            return (0.0, tau);
        }
        if intervals.iter().any(|(lo, hi)| hi - lo >= tau - 1e-6) {
            return (0.0, tau);
        }
        // Merge modulo tau, then take the complement of the widest gap.
        let mut iv: Vec<(f64, f64)> = intervals
            .iter()
            .map(|&(lo, hi)| {
                let l = lo.rem_euclid(tau);
                (l, l + (hi - lo))
            })
            .collect();
        iv.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for (l, h) in iv {
            if let Some(last) = merged.last_mut()
                && l <= last.1 + 1e-9
            {
                last.1 = last.1.max(h);
            } else {
                merged.push((l, h));
            }
        }
        // Wrap-around merge: the last interval may reach past tau into
        // the first.
        if merged.len() > 1
            && let (Some(&(fl, fh)), Some(&(_, lh))) = (merged.first(), merged.last())
            && lh >= fl + tau - 1e-9
        {
            let nh = (lh - tau).max(fh);
            merged[0] = (fl, nh);
            merged.pop();
        }
        if merged.len() == 1 {
            let (l, h) = merged[0];
            if h - l >= tau - 1e-6 {
                return (0.0, tau);
            }
            return (l, h);
        }
        // Several disjoint covered intervals: the face's span is the
        // complement of the WIDEST gap (the contiguous cover holding
        // every interval).
        let m = merged.len();
        let (mut gap, mut gap_at) = (f64::NEG_INFINITY, 0usize);
        for i in 0..m {
            let (l_next, h_this) = (
                if i + 1 < m {
                    merged[i + 1].0
                } else {
                    merged[0].0 + tau
                },
                merged[i].1,
            );
            let g = l_next - h_this;
            if g > gap {
                gap = g;
                gap_at = i;
            }
        }
        let start = if gap_at + 1 < m {
            merged[gap_at + 1].0
        } else {
            merged[0].0
        };
        let end = merged[gap_at].1;
        let width = (end - start).rem_euclid(tau);
        let width = if width <= 1e-9 { tau } else { width };
        (start, start + width)
    }

    /// Lat-band tessellate a cylindrical face. The axial band [hlo,hhi]
    /// is bounded by the face's CLOSED circle edges (the cap circles of
    /// the whole lateral, or the SSI + cap circles of a trimmed band).
    /// A face with no closed circle edge (a partial-angle patch, e.g. a
    /// fillet's quarter-cylinder blend) is ANGULARLY TRIMMED to the
    /// [phi_lo, phi_hi] span of its boundary vertices. Outward = radial.
    fn tessellate_cylinder(
        &self,
        face: FaceKey,
        cyl: &keel_geom::surface::Cylinder3,
        sense: bool,
        tol: Option<f64>,
    ) -> Vec<[Vec3; 3]> {
        let (origin, ex, ey, ez, radius) = (
            cyl.frame.origin,
            cyl.frame.x,
            cyl.frame.y,
            cyl.frame.z,
            cyl.radius,
        );
        // Axial band from the face's circle/arc edges (cap circles and
        // SSI arcs); a vertex-trimmed patch with fewer than two circle
        // heights (the mitre blend, bounded by one cap arc + ellipse
        // sub-arcs) takes its band from the raw boundary vertices.
        let mut heights = self.cyl_circle_heights(face, origin, ez);
        // DISTINCT heights only: a single rim circle reports once per
        // fin, and [h, h] is no band (task 29 keeper fix).
        heights.sort_by(f64::total_cmp);
        heights.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        if heights.len() < 2 {
            // Fin CURVE samples, not just vertices (the vertex-only
            // trap: a crossing-pair bowtie piece has ALL its vertices
            // at one height while its arcs bulge across the band).
            for lk in self
                .faces
                .get(face)
                .map(|f| f.loops.clone())
                .unwrap_or_default()
            {
                let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                    continue;
                };
                let mut cur = entry;
                while let Some(fin) = self.fins.get(cur) {
                    for p in self.fin_curve_samples(cur, 8).unwrap_or_default() {
                        heights.push((p - origin).dot(ez));
                    }
                    if let Some(v) = self.fin_start_vertex(cur)
                        && let Some(x) = self.vertices.get(v)
                    {
                        heights.push((x.point - origin).dot(ez));
                    }
                    cur = fin.next;
                    if cur == entry {
                        break;
                    }
                }
            }
        }
        if heights.len() < 2 {
            return Vec::new();
        }
        let hlo = heights.iter().cloned().fold(f64::INFINITY, f64::min);
        let hhi = heights.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        if hhi - hlo <= 0.0 {
            return Vec::new();
        }
        // NURBS-SEAM trim (cyl/cyl bore, plane/cone hyperbola, non-coaxial
        // quartics): the boundary ovals/branches are NURBS, not planar, so
        // the cap_planes ruling clip cannot bound them. Mesh the FULL ring
        // and keep triangles whose (theta, h) centroid is inside the face by
        // an even-odd ray cast against every loop edge (the general analogue
        // of the planar cap-side / sphere multi-rim clip, LOG Add. 272).
        // Gated to faces carrying a degree>=2 NURBS trim curve, so every
        // planar/conic-trimmed cylinder face is byte-unchanged.
        let nurbs_trimmed = {
            let mut found = false;
            'scan: for lk in self
                .faces
                .get(face)
                .map(|f| f.loops.clone())
                .unwrap_or_default()
            {
                let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                    continue;
                };
                let mut cur = entry;
                loop {
                    if let Some((ck, _)) = self
                        .fins
                        .get(cur)
                        .and_then(|fin| self.edges.get(fin.edge))
                        .and_then(|e| e.curve)
                        && matches!(self.curves.get(ck), Some(keel_geom::curve::Curve3::Nurbs(n)) if n.degree() >= 2)
                    {
                        found = true;
                        break 'scan;
                    }
                    let Some(nx) = self.fins.get(cur).map(|f| f.next) else {
                        break;
                    };
                    cur = nx;
                    if cur == entry {
                        break;
                    }
                }
            }
            found
        };
        // A NURBS-trimmed face still meshes only its OWN angular span: the
        // span derives from boundary samples (NURBS ovals included), so it
        // always covers the trim, and the even-odd centroid clip below then
        // only has to cull the bite -- not three quarters of a phantom ring.
        // Forcing the full ring here made a QUARTER band with a clipped-seam
        // notch mesh the whole cylinder (tess 12.9 / mesh 16.5 against an
        // exact mass 15.714: the notched-fillet-band decline class).
        let (plo, phi_hi) = self.cyl_angular_span(face, origin, ex, ey, ez);
        // A pure WINDOW-DISC cap (single all-NURBS seam loop, no circle rim):
        // fan it to the loop's shared edge samples (watertight with the partner
        // cap) instead of the jagged even-odd grid. Bands/rests keep the grid.
        if nurbs_trimmed
            && self.is_lateral_window_disc(face)
            && let Some(anchor) = self.face_interior_point(face)
        {
            let sgn = if sense { 1.0 } else { -1.0 };
            let rad = move |q: Vec3| -> Vec3 {
                let w = q - origin;
                (w - ez * w.dot(ez)) * sgn
            };
            let proj = move |q: Vec3| -> Vec3 {
                let w = q - origin;
                let v = w.dot(ez);
                let rd = w - ez * v;
                let rn = rd.norm();
                if rn < 1e-12 {
                    q
                } else {
                    origin + rd * (radius / rn) + ez * v
                }
            };
            return self.fan_window_disc(face, anchor, &proj, &rad);
        }
        // Seam-spanning STUB band (a cyl/cyl wrap stub: one NURBS wrap + one
        // CIRCLE rim): strip-zipper the two rims' shared fin_curve_samples so
        // the shared SSI oval meshes to identical points on the mating face
        // (watertight, dossier 69), instead of the even-odd grid's per-face
        // staircase. `tessellate_lateral_band` returns None for anything else
        // (the two-NURBS barrel and the multi-loop window), which keeps the
        // grid -- so this only ever REPLACES a staircased stub with an exact
        // one.
        if nurbs_trimmed
            && let Some(tris) = self.tessellate_lateral_band(face, cyl, sense)
        {
            return tris;
        }
        // NON-WRAPPING NURBS-trimmed patch (a fillet band bitten by a
        // clipped-seam notch): the cylinder is DEVELOPABLE, so unroll the
        // conforming loop polylines to (theta*r, h), ear-clip there, and
        // refine by midpoint subdivision with interior vertices re-projected
        // onto the surface while boundary midpoints stay on the shared 3D
        // chords -- watertight with every neighbor by construction, where the
        // even-odd grid left a staircase crack along the bite.
        if nurbs_trimmed
            && (phi_hi - plo) < core::f64::consts::TAU - 1e-6
            && let Some(tris) = self.tessellate_cylinder_unrolled(face, cyl, sense, tol)
        {
            return tris;
        }
        // Oblique boundary planes (ellipse arcs / tilted circle arcs:
        // a mitre seam or a partial-span stop) clamp each ruling, as in
        // tessellate_cone.
        let mut cap_planes: Vec<(Vec3, Vec3)> = Vec::new();
        for lk in self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default()
        {
            for e in self.ring_edges(lk) {
                let Some((ck, _)) = self.edges.get(e).and_then(|x| x.curve) else {
                    continue;
                };
                match self.curves.get(ck) {
                    Some(keel_geom::curve::Curve3::Ellipse(el)) => {
                        cap_planes.push((el.center, el.x_axis.cross(el.y_axis)));
                    }
                    Some(keel_geom::curve::Curve3::Circle(ci)) => {
                        let n = ci.x_axis.cross(ci.y_axis);
                        if n.dot(ez).abs() < 1.0 - 1e-9 {
                            cap_planes.push((ci.center, n));
                        }
                    }
                    _ => {}
                }
            }
        }
        // Axial count: a NURBS-seam stencil clips by whole cells, so a jagged
        // oval/seam boundary needs finer axial steps to converge the mesh
        // volume to the analytic mass; a planar-trimmed band is exact axially.
        let nv: usize = if nurbs_trimmed { 48 } else { 16 };
        // Adaptive angular count (item 98) from the cylinder radius and the
        // actual angular span; axial NV stays fixed (a cylinder is exact
        // along its axis).
        let np = arc_segments(phi_hi - plo, radius, tol, 64);
        let sgn = if sense { 1.0 } else { -1.0 };
        let pt = |phi: f64, v: f64| -> Vec3 {
            origin + (ex * phi.cos() + ey * phi.sin()) * radius + ez * v
        };
        // Which side of each clipping plane the FACE lives on (task 29
        // metric layer): the closest-extreme heuristic mis-assigned
        // planes near their crossings (the Steinmetz bowtie pinch).
        // The side WITNESS is whichever candidate point (the interior
        // point, or any boundary fin sample) sits FARTHEST from the
        // planes: a band's interior fallback can land exactly ON a
        // bounding curve, but its rim samples have full clearance;
        // the bowtie's rim-less boundary hugs the planes, but its
        // interior point has clearance.
        let p_int = {
            let mut candidates: Vec<Vec3> = Vec::new();
            if let Some(p) = self.face_interior_point(face) {
                candidates.push(p);
            }
            if !cap_planes.is_empty() {
                for lk in self
                    .faces
                    .get(face)
                    .map(|f| f.loops.clone())
                    .unwrap_or_default()
                {
                    let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                        continue;
                    };
                    let mut cur = entry;
                    while let Some(fin) = self.fins.get(cur) {
                        candidates.extend(self.fin_curve_samples(cur, 6).unwrap_or_default());
                        cur = fin.next;
                        if cur == entry {
                            break;
                        }
                    }
                }
            }
            let clearance = |p: &Vec3| -> f64 {
                cap_planes
                    .iter()
                    .map(|(q, n)| ((*p - *q).dot(*n)).abs())
                    .fold(f64::INFINITY, f64::min)
            };
            candidates.into_iter().max_by(|a, b| {
                clearance(a)
                    .partial_cmp(&clearance(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        };
        if std::env::var("KEEL_TESS_DEBUG").is_ok() {
            eprintln!(
                "  tess_cyl {face:?}: {} cap planes {:?} witness {p_int:?}",
                cap_planes.len(),
                cap_planes
                    .iter()
                    .map(|(_, n)| (n.x, n.y, n.z))
                    .collect::<Vec<_>>()
            );
        }
        let ruling_band = |phi: f64| -> (f64, f64) {
            if cap_planes.is_empty() {
                return (hlo, hhi);
            }
            let radial = ex * phi.cos() + ey * phi.sin();
            // A clipping plane REPLACES the vertex band on its end (the
            // mitre ellipse legitimately bulges past the extreme
            // boundary vertices); several planes on ONE end combine to
            // the BINDING innermost one.
            let (mut lo_clip, mut hi_clip): (Option<f64>, Option<f64>) = (None, None);
            for (q, n) in &cap_planes {
                let dv = ez.dot(*n);
                if dv.abs() < 1e-12 {
                    continue;
                }
                let base = (origin + radial * radius - *q).dot(*n);
                let hc = -base / dv;
                let to_lo = match p_int {
                    // The face survives where (h*dv + base) has the
                    // interior's sign: a LOWER bound when that sign and
                    // dv agree.
                    Some(p) => ((p - *q).dot(*n) >= 0.0) == (dv > 0.0),
                    None => (hc - hlo).abs() < (hc - hhi).abs(),
                };
                if to_lo {
                    lo_clip = Some(lo_clip.map_or(hc, |x: f64| x.max(hc)));
                } else {
                    hi_clip = Some(hi_clip.map_or(hc, |x: f64| x.min(hc)));
                }
            }
            let l = lo_clip.unwrap_or(hlo);
            let h = hi_clip.unwrap_or(hhi);
            if l > h { (l, l) } else { (l, h) }
        };
        // (theta, h) trim edges + even-odd membership for the NURBS stencil.
        let wrap_pi = |x: f64| {
            let t = core::f64::consts::TAU;
            let mut a = x % t;
            if a >= core::f64::consts::PI {
                a -= t;
            }
            if a < -core::f64::consts::PI {
                a += t;
            }
            a
        };
        let mut segs: Vec<((f64, f64), (f64, f64))> = Vec::new();
        if nurbs_trimmed {
            for lk in self
                .faces
                .get(face)
                .map(|f| f.loops.clone())
                .unwrap_or_default()
            {
                let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                    continue;
                };
                let mut pts: Vec<(f64, f64)> = Vec::new();
                let mut cur = entry;
                while let Some(fin) = self.fins.get(cur) {
                    for p in self.fin_curve_samples(cur, 32).unwrap_or_default() {
                        let w = p - origin;
                        let wp = w - ez * w.dot(ez);
                        pts.push((wp.dot(ey).atan2(wp.dot(ex)), w.dot(ez)));
                    }
                    cur = fin.next;
                    if cur == entry {
                        break;
                    }
                }
                let m = pts.len();
                for k in 0..m {
                    segs.push((pts[k], pts[(k + 1) % m]));
                }
            }
        }
        // Axial ray from (thc, hc): odd crossing count => inside the face.
        let inside = |thc: f64, hc: f64| -> bool {
            let mut count = 0u32;
            for &((ta, ha), (tb, hb)) in &segs {
                let dab = wrap_pi(tb - ta);
                if dab.abs() < 1e-12 {
                    continue;
                }
                let s = wrap_pi(thc - ta) / dab;
                if !(0.0..1.0).contains(&s) {
                    continue;
                }
                if ha + s * (hb - ha) > hc {
                    count += 1;
                }
            }
            count % 2 == 1
        };
        let keep = |q: Vec3| -> bool {
            if !nurbs_trimmed {
                return true;
            }
            let w = q - origin;
            let wp = w - ez * w.dot(ez);
            inside(wp.dot(ey).atan2(wp.dot(ex)), w.dot(ez))
        };
        let mut tris = Vec::new();
        for j in 0..np {
            let p0 = plo + (phi_hi - plo) * j as f64 / np as f64;
            let p1 = plo + (phi_hi - plo) * (j + 1) as f64 / np as f64;
            let (l0, h0) = ruling_band(p0);
            let (l1, h1) = ruling_band(p1);
            for i in 0..nv {
                let (f0, f1) = (i as f64 / nv as f64, (i + 1) as f64 / nv as f64);
                let a = pt(p0, l0 + (h0 - l0) * f0);
                let b = pt(p0, l0 + (h0 - l0) * f1);
                let c = pt(p1, l1 + (h1 - l1) * f1);
                let d = pt(p1, l1 + (h1 - l1) * f0);
                let rad = |q: Vec3| -> Vec3 {
                    let w = q - origin;
                    (w - ez * w.dot(ez)) * sgn
                };
                let ca = (a + b + c) * (1.0 / 3.0);
                let cd = (a + c + d) * (1.0 / 3.0);
                if keep(ca) {
                    tris.push(orient([a, b, c], rad(ca)));
                }
                if keep(cd) {
                    tris.push(orient([a, c, d], rad(cd)));
                }
            }
        }
        tris
    }

    /// Sample a curved face's trim loops as one 3D boundary polyline from the
    /// loop edges' CANONICAL curve samples (`fin_curve_samples`). Two faces
    /// that meet along a shared NURBS seam edge return the SAME points (one
    /// reversed: a closed seam edge differs only by the fin's `fwd`), so
    /// fanning each to its own interior anchor welds the seam watertight. The
    /// even-odd grid stencil instead snaps the boundary to each face's OWN
    /// (theta, v) grid, leaving two non-matching staircases and an open seam --
    /// the cyl/cone-sphere intersection + window-disc blocker (LOG Add 281+).
    fn window_loop_polyline(&self, face: FaceKey, m: usize) -> Vec<Vec3> {
        let mut pts: Vec<Vec3> = Vec::new();
        for lk in self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default()
        {
            let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                continue;
            };
            let mut cur = entry;
            loop {
                for p in self.fin_curve_samples(cur, m).unwrap_or_default() {
                    if pts
                        .last()
                        .map(|q: &Vec3| (*q - p).norm() > 1e-9)
                        .unwrap_or(true)
                    {
                        pts.push(p);
                    }
                }
                let Some(nx) = self.fins.get(cur).map(|f| f.next) else {
                    break;
                };
                cur = nx;
                if cur == entry {
                    break;
                }
            }
        }
        if pts.len() >= 2 && (pts[0] - pts[pts.len() - 1]).norm() <= 1e-9 {
            pts.pop();
        }
        pts
    }

    /// Triangulate a boolean WINDOW-DISC cap (a curved face whose trim is a
    /// single star-convex seam loop) as concentric rings from the loop's
    /// canonical edge samples (ring 0, the EXACT boundary) inward to an
    /// on-surface `anchor`, each intermediate ring `project`ed back onto the
    /// surface so the cap follows curvature, each triangle oriented by
    /// `outward`. Ring 0 is shared verbatim with the partner cap across the
    /// seam, so the pair is watertight; the interior rings + anchor are
    /// face-private and need not match. The radial subdivision is what brings a
    /// small/thin lens's chordal mesh within the 2% mass gate -- a single fan
    /// ring is too crude there (LOG Add 281+).
    fn fan_window_disc(
        &self,
        face: FaceKey,
        anchor: Vec3,
        project: &dyn Fn(Vec3) -> Vec3,
        outward: &dyn Fn(Vec3) -> Vec3,
    ) -> Vec<[Vec3; 3]> {
        let b = self.window_loop_polyline(face, 192);
        let n = b.len();
        if n < 3 {
            return Vec::new();
        }
        const R: usize = 12; // radial bands; ring 0 = shared boundary, last = anchor
        let mut tris = Vec::with_capacity(n * 2 * R);
        let mut prev = b.clone();
        for r in 1..R {
            // March inward: factor 1 at the boundary, ->0 at the anchor.
            let f = 1.0 - r as f64 / R as f64;
            let cur: Vec<Vec3> = b
                .iter()
                .map(|&p| project(anchor + (p - anchor) * f))
                .collect();
            for k in 0..n {
                let k1 = (k + 1) % n;
                for tri in [[prev[k], prev[k1], cur[k1]], [prev[k], cur[k1], cur[k]]] {
                    let cen = (tri[0] + tri[1] + tri[2]) * (1.0 / 3.0);
                    tris.push(orient(tri, outward(cen)));
                }
            }
            prev = cur;
        }
        for k in 0..n {
            let k1 = (k + 1) % n;
            let cen = (prev[k] + prev[k1] + anchor) * (1.0 / 3.0);
            tris.push(orient([prev[k], prev[k1], anchor], outward(cen)));
        }
        tris
    }

    /// True if `face` is a pure boolean WINDOW-DISC cap on a cylinder/cone
    /// lateral: exactly one trim loop, every edge a degree>=2 NURBS seam (no
    /// circle/line/ellipse rim, so the kept region is the loop interior -- a
    /// small cap, not a band or rest). Such a cap fan-triangulates watertight;
    /// a band/rest (rim present, or >1 loop) keeps the even-odd grid stencil.
    fn is_lateral_window_disc(&self, face: FaceKey) -> bool {
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        if loops.len() != 1 {
            return false;
        }
        let mut any_nurbs = false;
        for e in self.ring_edges(loops[0]) {
            let Some((ck, _)) = self.edges.get(e).and_then(|x| x.curve) else {
                return false;
            };
            match self.curves.get(ck) {
                Some(keel_geom::curve::Curve3::Nurbs(n)) if n.degree() >= 2 => any_nurbs = true,
                _ => return false,
            }
        }
        any_nurbs
    }

    /// Watertight strip mesh for a seam-spanning cylinder BAND: one loop whose
    /// two non-seam rims each ENCIRCLE the axis (at least one a degree>=2 NURBS
    /// wrap, e.g. a cyl/cyl Steinmetz oval). Meshed as a two-pointer azimuth
    /// strip between the two rims' CANONICAL `fin_curve_samples`, so a shared
    /// SSI oval is emitted as the EXACT same 3D points on the partner face
    /// (window hole on the mating cylinder) -- watertight by construction
    /// (dossier 69 Q1.1 step 5), unlike the even-odd grid's per-face staircase.
    /// Returns None if `face` is not this structure. The rim samples are the
    /// shared load-bearing data; the strip diagonals are face-private.
    fn tessellate_lateral_band(
        &self,
        face: FaceKey,
        cyl: &keel_geom::surface::Cylinder3,
        sense: bool,
    ) -> Option<Vec<[Vec3; 3]>> {
        use core::f64::consts::TAU;
        let loops = self.faces.get(face).map(|f| f.loops.clone())?;
        if loops.len() != 1 {
            return None;
        }
        let (o, ex, ey, ez) = (cyl.frame.origin, cyl.frame.x, cyl.frame.y, cyl.frame.z);
        let entry = self.loops.get(loops[0]).and_then(|l| l.fin)?;
        // Collect the non-seam rim polylines (in loop-fin order).
        let mut rims: Vec<Vec<Vec3>> = Vec::new();
        let mut has_nurbs = false;
        let mut cur = entry;
        loop {
            let fin = self.fins.get(cur)?;
            match self
                .edges
                .get(fin.edge)
                .and_then(|x| x.curve)
                .and_then(|(ck, _)| self.curves.get(ck))
            {
                Some(keel_geom::curve::Curve3::Line(_)) | None => {} // seam slit
                Some(keel_geom::curve::Curve3::Nurbs(n)) if n.degree() >= 2 => {
                    has_nurbs = true;
                    rims.push(self.fin_curve_samples(cur, 96)?);
                }
                Some(keel_geom::curve::Curve3::Circle(_)) => {
                    rims.push(self.fin_curve_samples(cur, 96)?);
                }
                _ => return None,
            }
            cur = fin.next;
            if cur == entry {
                break;
            }
        }
        // Exactly two encircling rims: the STUB (one NURBS wrap + one CIRCLE
        // rim) OR the two-NURBS BARREL (both rims SSI wraps, e.g. a tool tube
        // bored through a cylinder -- the entry+exit ovals). Both mesh as an
        // azimuth-merge strip between the two rims' shared fin samples; `prep`
        // below rejects any rim that does not actually encircle.
        if rims.len() != 2 || !has_nurbs {
            return None;
        }
        let az = |p: &Vec3| -> f64 {
            let w = *p - o;
            w.dot(ey).atan2(w.dot(ex)).rem_euclid(TAU)
        };
        // Each rim -> (azimuth, point) sorted ascending in [0, tau), closing
        // duplicate dropped. A full-revolution rim must span most of [0, tau).
        let prep = |mut r: Vec<Vec3>| -> Option<Vec<(f64, Vec3)>> {
            if r.len() >= 2 && (r[0] - r[r.len() - 1]).norm() < 1e-9 {
                r.pop();
            }
            if r.len() < 3 {
                return None;
            }
            let mut v: Vec<(f64, Vec3)> = r.iter().map(|p| (az(p), *p)).collect();
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            // Reject a non-encircling rim (a localized arc, not a wrap): its
            // azimuth span must cover nearly the whole circle.
            let span = v.windows(2).map(|w| w[1].0 - w[0].0).fold(0.0_f64, f64::max);
            let wrap_gap = TAU - v.last()?.0 + v.first()?.0;
            if span.max(wrap_gap) > TAU * 0.5 {
                return None; // biggest gap > half turn => not a full wrap
            }
            Some(v)
        };
        let ra = prep(rims.remove(0))?;
        let rb = prep(rims.remove(0))?;
        let (na, nb) = (ra.len(), rb.len());
        // Rotate rb so its first vertex is azimuthally nearest ra[0] (align the
        // two strip fronts), then walk both by loop-position and advance the
        // rim whose next vertex is azimuthally behind.
        let a0 = ra[0].0;
        let bstart = (0..nb)
            .min_by(|&i, &j| {
                let di = (rb[i].0 - a0).rem_euclid(TAU).min((a0 - rb[i].0).rem_euclid(TAU));
                let dj = (rb[j].0 - a0).rem_euclid(TAU).min((a0 - rb[j].0).rem_euclid(TAU));
                di.total_cmp(&dj)
            })
            .unwrap_or(0);
        let b0 = rb[bstart].0;
        let pos = |theta: f64, start: f64| (theta - start).rem_euclid(TAU);
        let sgn = if sense { 1.0 } else { -1.0 };
        let orient_out = |t: [Vec3; 3]| -> [Vec3; 3] {
            let c = (t[0] + t[1] + t[2]) * (1.0 / 3.0);
            let w = c - o;
            let outward = (w - ez * w.dot(ez)) * sgn;
            let n = (t[1] - t[0]).cross(t[2] - t[0]);
            if n.dot(outward) >= 0.0 { t } else { [t[0], t[2], t[1]] }
        };
        // rb indexed from its aligned start; ra from 0. Both loop-positions are
        // measured from their own (azimuthally coincident) start, so comparable.
        let ai = |i: usize| ra[i % na];
        let bi = |i: usize| rb[(bstart + i) % nb];
        let mut tris = Vec::with_capacity(na + nb);
        let (mut ia, mut ib) = (0usize, 0usize);
        while ia < na || ib < nb {
            let a_cur = ai(ia);
            let b_cur = bi(ib);
            let a_next = pos(ai(ia + 1).0, a0);
            let b_next = pos(bi(ib + 1).0, b0);
            let advance_a = if ia >= na {
                false
            } else if ib >= nb {
                true
            } else {
                a_next <= b_next
            };
            if advance_a {
                tris.push(orient_out([a_cur.1, ai(ia + 1).1, b_cur.1]));
                ia += 1;
            } else {
                tris.push(orient_out([b_cur.1, a_cur.1, bi(ib + 1).1]));
                ib += 1;
            }
        }
        Some(tris)
    }

    /// If `face` is a spherical WINDOW-DISC cap (a single NURBS-seam trim loop
    /// whose enclosed small cap contains the face interior point), return that
    /// on-surface anchor. `tessellate_sphere` carries no NURBS-trim path (only
    /// circle caps), so the disc-fan is the only watertight route for an
    /// SSI-windowed cap; the big-cap REST side (anchor outside the rim cone)
    /// returns None and falls through to the (full-sphere) grid.
    fn sphere_window_disc_anchor(&self, face: FaceKey, center: Vec3) -> Option<Vec3> {
        let loops = self.faces.get(face).map(|f| f.loops.clone())?;
        if loops.len() != 1 {
            return None;
        }
        let mut has_nurbs = false;
        for e in self.ring_edges(loops[0]) {
            if let Some((ck, _)) = self.edges.get(e).and_then(|x| x.curve)
                && matches!(self.curves.get(ck), Some(keel_geom::curve::Curve3::Nurbs(n)) if n.degree() >= 2)
            {
                has_nurbs = true;
            }
        }
        if !has_nurbs {
            return None;
        }
        let anchor = self.face_interior_point(face)?;
        let b = self.window_loop_polyline(face, 32);
        if b.len() < 3 {
            return None;
        }
        // Small-cap test: u = mean rim direction from the centre; the cap is
        // the side subtending < a hemisphere. The anchor is INSIDE that cap iff
        // it is at least as axial (along u) as the least-axial rim sample.
        let dir = |p: Vec3| -> Vec3 {
            let d = p - center;
            d * (1.0 / d.norm())
        };
        let mut u = Vec3::ZERO;
        for &p in &b {
            u = u + dir(p);
        }
        let un = u.norm();
        if un < 1e-9 {
            return None;
        }
        u = u * (1.0 / un);
        let min_rim = b
            .iter()
            .map(|&p| dir(p).dot(u))
            .fold(f64::INFINITY, f64::min);
        if dir(anchor).dot(u) >= min_rim - 1e-9 {
            Some(anchor)
        } else {
            None
        }
    }

    /// Lat-band tessellate a conical face. The axial band is bounded by
    /// the face's CLOSED circle edges and, where the face reaches the
    /// apex, the apex height (radius -> 0). Radius varies linearly with
    /// axial parameter v: r(v) = radius + v*tan(half_angle). Outward is
    /// radial (the dominant component of the cone normal), sense-adjusted.
    fn tessellate_cone(
        &self,
        face: FaceKey,
        cone: &keel_geom::surface::Cone3,
        sense: bool,
        tol: Option<f64>,
    ) -> Vec<[Vec3; 3]> {
        let (origin, ex, ey, ez) = (cone.frame.origin, cone.frame.x, cone.frame.y, cone.frame.z);
        let slope = cone.half_angle.tan();
        if slope == 0.0 {
            return Vec::new();
        }
        let r_at = |v: f64| (cone.radius + v * slope).max(0.0);
        // Band bounds: circle-edge heights, plus the apex if the face
        // reaches it (only one circle edge -> the other end is the apex).
        let mut heights = self.cyl_circle_heights(face, origin, ez);
        let v_apex = -cone.radius / slope;
        let cur_span = heights.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
            - heights.iter().cloned().fold(f64::INFINITY, f64::min);
        // A TIP reaches the APEX (a degenerate v-line, not a circle edge), so
        // the circle heights collapse to the single rim height even when the
        // rim is split into >= 2 arcs (each read as a circle), which leaves a
        // zero-span band and a 0-triangle tessellation (the disconnected-
        // difference cone-tip mesh bug, LOG Add. 254). Enter the raw-vertex /
        // apex fallback whenever the circle heights do not SPAN a band, not
        // only when there are fewer than two of them.
        if heights.len() < 2 || cur_span <= 1e-9 {
            // No (or one) circle rim: take the band from the RAW
            // boundary vertex heights (a vertex-bounded cone patch like
            // the item-48 variable-radius blend face, or a pole-reaching
            // revolve cone whose pole vertex bounds the seam edge). The
            // raw edge bounds, NOT loop_polygon, whose closed-circle
            // fallback would return only rim samples and lose the pole.
            for lk in self
                .faces
                .get(face)
                .map(|f| f.loops.clone())
                .unwrap_or_default()
            {
                for e in self.ring_edges(lk) {
                    if let Some(ed) = self.edges.get(e) {
                        for v in [ed.bounds.0, ed.bounds.1] {
                            if let Some(p) = self.vertices.get(v).map(|x| x.point) {
                                heights.push((p - origin).dot(ez));
                            }
                        }
                    }
                }
            }
            let hl = heights.iter().cloned().fold(f64::INFINITY, f64::min);
            let hh = heights.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            if heights.len() < 2 || hh - hl <= 1e-12 {
                heights.push(v_apex);
            }
        }
        if heights.len() < 2 {
            return Vec::new();
        }
        let hlo = heights.iter().cloned().fold(f64::INFINITY, f64::min);
        let hhi = heights.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        if hhi - hlo <= 0.0 {
            return Vec::new();
        }
        // NURBS-SEAM trim (cone/sphere window quartic): the boundary loop is a
        // NURBS, not a circle/ellipse, so cap_planes cannot bound it. Mesh the
        // FULL ring and keep cells whose (theta, v) centroid is inside the face
        // by an even-odd ray cast (the tessellate_cylinder stencil, LOG Add 272/
        // 280). Gated to a degree>=2 NURBS trim edge so planar/conic cone faces
        // are byte-unchanged.
        let nurbs_trimmed = {
            let mut found = false;
            'scan: for lk in self
                .faces
                .get(face)
                .map(|f| f.loops.clone())
                .unwrap_or_default()
            {
                let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                    continue;
                };
                let mut cur = entry;
                loop {
                    if let Some((ck, _)) = self
                        .fins
                        .get(cur)
                        .and_then(|fin| self.edges.get(fin.edge))
                        .and_then(|e| e.curve)
                        && matches!(self.curves.get(ck), Some(keel_geom::curve::Curve3::Nurbs(n)) if n.degree() >= 2)
                    {
                        found = true;
                        break 'scan;
                    }
                    let Some(nx) = self.fins.get(cur).map(|f| f.next) else {
                        break;
                    };
                    cur = nx;
                    if cur == entry {
                        break;
                    }
                }
            }
            found
        };
        // A pure WINDOW-DISC cap (single all-NURBS seam loop, no circle rim):
        // fan it to the loop's shared edge samples (watertight with the partner
        // cap) instead of the jagged even-odd grid. Bands/rests keep the grid.
        if nurbs_trimmed
            && self.is_lateral_window_disc(face)
            && let Some(anchor) = self.face_interior_point(face)
        {
            let sgn = if sense { 1.0 } else { -1.0 };
            let rad = move |q: Vec3| -> Vec3 {
                let w = q - origin;
                (w - ez * w.dot(ez)) * sgn
            };
            let proj = move |q: Vec3| -> Vec3 {
                let w = q - origin;
                let v = w.dot(ez);
                let rd = w - ez * v;
                let rn = rd.norm();
                let rv = (cone.radius + v * slope).max(0.0);
                if rn < 1e-12 {
                    origin + ez * v
                } else {
                    origin + rd * (rv / rn) + ez * v
                }
            };
            return self.fan_window_disc(face, anchor, &proj, &rad);
        }
        // A partial-angle cone patch (a partial-revolve cone-sector band)
        // has no closed circle edge -> trim to its boundary's phi span,
        // exactly as the cylinder lateral does.
        let (plo, phi_hi) = if nurbs_trimmed {
            (0.0, core::f64::consts::TAU)
        } else {
            self.cyl_angular_span(face, origin, ex, ey, ez)
        };
        // A cone patch bounded by two ELLIPSE arcs (the variable-radius
        // blend face, item 48) ends on TILTED cap planes, not constant-
        // height circles: clamp each ruling to its exact cap-plane
        // intersections (pt(phi, v) is linear in v, so each cap is a
        // scalar linear solve) so the band meets the caps watertight.
        let mut cap_planes: Vec<(Vec3, Vec3)> = Vec::new();
        for lk in self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default()
        {
            for e in self.ring_edges(lk) {
                let Some((ck, _)) = self.edges.get(e).and_then(|x| x.curve) else {
                    continue;
                };
                match self.curves.get(ck) {
                    Some(keel_geom::curve::Curve3::Ellipse(el)) => {
                        cap_planes.push((el.center, el.x_axis.cross(el.y_axis)));
                    }
                    // A TILTED circle boundary (the partial-span blend's
                    // stop arc lies in the plane perpendicular to the
                    // EDGE, not to the cone axis) also bounds the band;
                    // axis-perpendicular rims stay with the height path.
                    Some(keel_geom::curve::Curve3::Circle(ci)) => {
                        let n = ci.x_axis.cross(ci.y_axis);
                        if n.dot(ez).abs() < 1.0 - 1e-9 {
                            cap_planes.push((ci.center, n));
                        }
                    }
                    _ => {}
                }
            }
        }
        // A NURBS-seam stencil clips by whole cells, so a jagged window
        // boundary needs finer axial steps to converge the mesh to the mass.
        let nv: usize = if nurbs_trimmed { 48 } else { 16 };
        // Adaptive angular count (item 98) from the cone's LARGEST band
        // radius and the angular span; the slant (nv) stays fixed (linear).
        let np = arc_segments(phi_hi - plo, r_at(hlo).max(r_at(hhi)), tol, 64);
        let sgn = if sense { 1.0 } else { -1.0 };
        let pt = |phi: f64, v: f64| -> Vec3 {
            origin + (ex * phi.cos() + ey * phi.sin()) * r_at(v) + ez * v
        };
        // Per-ruling height bounds: the legacy constant band, or the
        // exact cap-plane intersections for the two-ellipse blend patch
        // (pt(phi, v) is linear in v, so each cap is a linear solve).
        let ruling_band = |phi: f64| -> (f64, f64) {
            if cap_planes.is_empty() {
                return (hlo, hhi);
            }
            let radial = ex * phi.cos() + ey * phi.sin();
            let (mut l, mut h) = (hlo, hhi);
            for (q, n) in &cap_planes {
                let base = (origin + radial * cone.radius - *q).dot(*n);
                let dv = (radial * slope + ez).dot(*n);
                if dv.abs() < 1e-12 {
                    continue;
                }
                let hc = -base / dv;
                // The plane clamps the band end it is nearer to.
                if (hc - l).abs() < (hc - h).abs() {
                    l = hc;
                } else {
                    h = hc;
                }
            }
            (l.min(h), l.max(h))
        };
        // (theta, v) trim edges + even-odd membership for the NURBS stencil
        // (identical to tessellate_cylinder: it works in (angle, axial) space).
        let wrap_pi = |x: f64| {
            let t = core::f64::consts::TAU;
            let mut a = x % t;
            if a >= core::f64::consts::PI {
                a -= t;
            }
            if a < -core::f64::consts::PI {
                a += t;
            }
            a
        };
        let mut segs: Vec<((f64, f64), (f64, f64))> = Vec::new();
        if nurbs_trimmed {
            for lk in self
                .faces
                .get(face)
                .map(|f| f.loops.clone())
                .unwrap_or_default()
            {
                let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                    continue;
                };
                let mut pts: Vec<(f64, f64)> = Vec::new();
                let mut cur = entry;
                while let Some(fin) = self.fins.get(cur) {
                    for p in self.fin_curve_samples(cur, 32).unwrap_or_default() {
                        let w = p - origin;
                        let v = w.dot(ez);
                        let wp = w - ez * v;
                        // A sample AT the apex has radial ~ 0: its azimuth is
                        // atan2 noise (the steep cone read theta = pi where
                        // the loop sits at theta = 0, minting a phantom
                        // half-turn segment at v ~ apex that parity-flipped
                        // HALF the stencil -- the bored 45-degree lateral
                        // kept 3.5% of its cells). Inherit the previous
                        // sample's azimuth: the slit approaches the apex at
                        // constant theta, so continuity is exact.
                        let th = if wp.norm() <= 1e-9 * (1.0 + v.abs()) {
                            pts.last().map(|q| q.0).unwrap_or(0.0)
                        } else {
                            wp.dot(ey).atan2(wp.dot(ex))
                        };
                        pts.push((th, v));
                    }
                    cur = fin.next;
                    if cur == entry {
                        break;
                    }
                }
                let m = pts.len();
                for k in 0..m {
                    segs.push((pts[k], pts[(k + 1) % m]));
                }
            }
        }
        // APEX PARITY: a full cone lateral closes at the APEX, not at a top
        // rim, so the segs contain NO closing boundary above an interior
        // point -- the upward even-odd ray then counted 0 (even = outside)
        // for every true-interior cell and the stencil kept only the cells
        // under an oval arc (the bored-cone lateral meshed 262 of ~4400
        // cells, INVERTED). The ray exits the face's parameter region
        // through the apex (the collapsed h = v_apex top edge): count that
        // as one crossing whenever the band reaches the apex.
        let apex_top = (hhi - v_apex).abs() <= 1e-9;
        let inside = |thc: f64, hc: f64| -> bool {
            let mut count = 0u32;
            if apex_top && v_apex > hc {
                count += 1;
            }
            for &((ta, ha), (tb, hb)) in &segs {
                let dab = wrap_pi(tb - ta);
                if dab.abs() < 1e-12 {
                    continue;
                }
                let s = wrap_pi(thc - ta) / dab;
                if !(0.0..1.0).contains(&s) {
                    continue;
                }
                if ha + s * (hb - ha) > hc {
                    count += 1;
                }
            }
            count % 2 == 1
        };
        let keep = |q: Vec3| -> bool {
            if !nurbs_trimmed {
                return true;
            }
            let w = q - origin;
            let wp = w - ez * w.dot(ez);
            inside(wp.dot(ey).atan2(wp.dot(ex)), w.dot(ez))
        };
        let mut tris = Vec::new();
        for j in 0..np {
            let p0 = plo + (phi_hi - plo) * j as f64 / np as f64;
            let p1 = plo + (phi_hi - plo) * (j + 1) as f64 / np as f64;
            let (l0, h0) = ruling_band(p0);
            let (l1, h1) = ruling_band(p1);
            for i in 0..nv {
                let (f0, f1) = (i as f64 / nv as f64, (i + 1) as f64 / nv as f64);
                let a = pt(p0, l0 + (h0 - l0) * f0);
                let b = pt(p0, l0 + (h0 - l0) * f1);
                let c = pt(p1, l1 + (h1 - l1) * f1);
                let d = pt(p1, l1 + (h1 - l1) * f0);
                let rad = |q: Vec3| -> Vec3 {
                    let w = q - origin;
                    (w - ez * w.dot(ez)) * sgn
                };
                let ca = (a + b + c) * (1.0 / 3.0);
                let cd = (a + c + d) * (1.0 / 3.0);
                if keep(ca) {
                    tris.push(orient([a, b, c], rad(ca)));
                }
                if keep(cd) {
                    tris.push(orient([a, c, d], rad(cd)));
                }
            }
        }
        tris
    }

    /// Triangulate a planar face by fanning each loop's boundary polygon
    /// (built by sampling the loop's edge CURVES, so circle- and
    /// NURBS-bounded discs work, not just straight polygons) from its
    /// centroid. The outer loop fans outward; inner-ring (hole) loops fan
    /// with reversed orientation so their solid-angle / volume
    /// contributions subtract the hole. Star-convex loops only (the M6c
    /// primitive caps and the box faces are).
    fn tessellate_planar(&self, face: FaceKey, nz: Vec3, sense: bool) -> Vec<[Vec3; 3]> {
        let outward = if sense { nz } else { nz * -1.0 };
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        // RING faces (holes) get a true polygon-with-holes triangulation
        // (ring bridged into the outer loop, then ear-clipped): the old
        // reversed-fan path is exact for volume/winding by SIGNED
        // CANCELLATION but its triangles COVER the hole, which renders
        // wrongly in any viewer consuming the worker mesh (task 34's
        // drill gif showed a capped bore). Falls back to the fan path if
        // the bridge cannot be placed.
        if loops.len() > 1 {
            let outer = self.loop_polygon(loops[0]);
            let rings: Vec<Vec<Vec3>> = loops[1..].iter().map(|&lk| self.loop_polygon(lk)).collect();
            if let Some(tris) = Self::triangulate_holed(outer, rings, nz, outward) {
                return tris;
            }
        }
        let mut tris = Vec::new();
        for (li, lk) in loops.iter().enumerate() {
            let poly = self.loop_polygon(*lk);
            if poly.len() < 3 {
                continue;
            }
            let loop_out = if li == 0 { outward } else { outward * -1.0 };
            if li == 0 {
                // Outer loop: ear-clip, so NON-star-convex faces (an L-cap,
                // a boolean fragment) triangulate correctly -- a centroid
                // fan is only valid for star-convex loops.
                for [ia, ib, ic] in earclip_3d(&poly, nz) {
                    tris.push(orient([poly[ia], poly[ib], poly[ic]], loop_out));
                }
            } else {
                // Inner rings (holes): reversed centroid fan to subtract
                // their solid-angle / volume contribution.
                let n = poly.len();
                let centroid = poly.iter().fold(Vec3::ZERO, |a, p| a + *p) * (1.0 / n as f64);
                for i in 0..n {
                    tris.push(orient([centroid, poly[i], poly[(i + 1) % n]], loop_out));
                }
            }
        }
        tris
    }

    /// True triangulation of a planar face with inner rings: each ring
    /// is spliced into the outer polygon through a mutually visible
    /// bridge vertex pair (the classic hole-cutting reduction), and the
    /// resulting simple polygon ear-clips. `None` when a bridge cannot
    /// be placed (the caller falls back to the signed-fan path). Takes the
    /// already-built loop polygons so both the GWN planar path (`loop_polygon`)
    /// and the conforming worker path (`loop_polygon_conforming`) can share it.
    /// Unroll-and-earcut tessellation of a NON-WRAPPING trimmed cylinder
    /// patch. Loops come from the SHARED per-edge polylines
    /// (loop_polygon_conforming), so the boundary meshes to the identical
    /// chords as every neighbor. Uniform 4-way midpoint subdivision then
    /// restores interior surface fidelity: interior midpoints re-project to
    /// the cylinder; midpoints of BOUNDARY edges stay on the 3D chord (the
    /// neighbor's edge), preserving watertightness. Returns None when the
    /// structure is absent (caller keeps the even-odd grid).
    fn tessellate_cylinder_unrolled(
        &self,
        face: FaceKey,
        cyl: &keel_geom::surface::Cylinder3,
        sense: bool,
        tol: Option<f64>,
    ) -> Option<Vec<[Vec3; 3]>> {
        use core::f64::consts::{PI, TAU};
        let (origin, ex, ey, ez, r) = (
            cyl.frame.origin,
            cyl.frame.x,
            cyl.frame.y,
            cyl.frame.z,
            cyl.radius,
        );
        let loops = self.faces.get(face).map(|f| f.loops.clone())?;
        // Unroll each loop: u = unwrapped theta * r, v = axial height. The
        // pair (uv embedded at z=0, original 3D point) rides together.
        let mut polys: Vec<Vec<(Vec3, Vec3)>> = Vec::new();
        for lk in &loops {
            let pts = self.loop_polygon_conforming(*lk, tol);
            if pts.len() < 3 {
                return None;
            }
            let mut prev = f64::NAN;
            let mut poly = Vec::with_capacity(pts.len());
            for p in pts {
                let d = p - origin;
                let h = d.dot(ez);
                let w = d - ez * h;
                let mut th = w.dot(ey).atan2(w.dot(ex));
                if !prev.is_nan() {
                    while th - prev > PI {
                        th -= TAU;
                    }
                    while th - prev < -PI {
                        th += TAU;
                    }
                }
                prev = th;
                poly.push((Vec3::new(th * r, h, 0.0), p));
            }
            let span = poly.iter().map(|q| q.0.x).fold(f64::NEG_INFINITY, f64::max)
                - poly.iter().map(|q| q.0.x).fold(f64::INFINITY, f64::min);
            if span >= (TAU - 1e-6) * r {
                if std::env::var("KEEL_CRACK_DEBUG").is_ok() {
                    eprintln!(
                        "UNROLL-BAIL span-wrap face={face:?} span/TAUr={:.4} nloops={} npts={}",
                        span / (TAU * r),
                        loops.len(),
                        poly.len()
                    );
                }
                return None; // wrapped after all: not this path's shape
            }
            polys.push(poly);
        }
        // Outer = largest |area| in UV; the rest are rings.
        let area2 = |poly: &[(Vec3, Vec3)]| -> f64 {
            let n = poly.len();
            (0..n)
                .map(|i| {
                    let a = poly[i].0;
                    let b = poly[(i + 1) % n].0;
                    a.x * b.y - a.y * b.x
                })
                .sum::<f64>()
                .abs()
        };
        polys.sort_by(|a, b| area2(b).total_cmp(&area2(a)));
        // uv -> 3D lookup for mapping earcut output back, and the boundary
        // edge set (consecutive polygon pairs) for the subdivision rule.
        let key = |q: Vec3| -> (i64, i64) { ((q.x * 1e9).round() as i64, (q.y * 1e9).round() as i64) };
        let mut back: std::collections::HashMap<(i64, i64), Vec3> = Default::default();
        let mut bedge: std::collections::HashSet<((i64, i64), (i64, i64))> = Default::default(); // built once, read-only during refinement
        for poly in &polys {
            let n = poly.len();
            for i in 0..n {
                back.insert(key(poly[i].0), poly[i].1);
                let (a, b) = (key(poly[i].0), key(poly[(i + 1) % n].0));
                bedge.insert((a, b));
                bedge.insert((b, a));
            }
        }
        let outer_uv: Vec<Vec3> = polys.first()?.iter().map(|q| q.0).collect();
        let rings_uv: Vec<Vec<Vec3>> = polys[1..]
            .iter()
            .map(|p| p.iter().map(|q| q.0).collect())
            .collect();
        let flat = Self::triangulate_holed(outer_uv, rings_uv, Vec3::new(0., 0., 1.), Vec3::new(0., 0., 1.))?;
        // Surface point from UV; boundary midpoints lerp the 3D chord instead.
        let on_surf = |uv: Vec3| -> Vec3 {
            let th = uv.x / r;
            origin + (ex * th.cos() + ey * th.sin()) * r + ez * uv.y
        };
        let p3_of = |uv: Vec3, back: &std::collections::HashMap<(i64, i64), Vec3>| -> Vec3 {
            back.get(&key(uv)).copied().unwrap_or_else(|| on_surf(uv))
        };
        // Uniform 4-way midpoint subdivision until each triangle's angular
        // extent is fine enough for the volume gates (~7.5 degrees).
        let mut tris: Vec<[(Vec3, Vec3); 3]> = flat
            .iter()
            .map(|t| {
                [
                    (t[0], p3_of(t[0], &back)),
                    (t[1], p3_of(t[1], &back)),
                    (t[2], p3_of(t[2], &back)),
                ]
            })
            .collect();
        // GREEN refinement: interior edges split, BOUNDARY edges never do.
        // A boundary-edge midpoint held on the 3D chord is exactly collinear
        // with the single edge the neighbouring face emits from the same
        // shared polyline, so splitting it adds no geometry and leaves a
        // T-junction the neighbour does not have -- 2^k odd-use edges per rim
        // segment, which is the measured open_ratio/crack signature (the
        // 560-vs-70 = 2^3 ratio on the R3 specimens, dossier 85 part 13).
        // Every interior edge is split in every case below and every boundary
        // edge in none, so the refinement stays conforming inside the face too.
        let target = r * (TAU / 48.0);
        let is_b = |a: Vec3, b: Vec3| bedge.contains(&(key(a), key(b)));
        for _ in 0..5 {
            // Coarseness is measured on SPLITTABLE edges only: a boundary edge
            // already sits at the shared sampler's resolution, so its length
            // can never justify another round.
            let coarse = tris.iter().any(|t| {
                let du = |i: usize, j: usize| {
                    if is_b(t[i].0, t[j].0) {
                        0.0
                    } else {
                        (t[i].0.x - t[j].0.x).abs()
                    }
                };
                du(0, 1).max(du(1, 2)).max(du(2, 0)) > target
            });
            if !coarse {
                break;
            }
            let mut next = Vec::with_capacity(tris.len() * 4);
            for t in &tris {
                let mid = |i: usize, j: usize| -> (Vec3, Vec3) {
                    let uvm = (t[i].0 + t[j].0) * 0.5;
                    (uvm, on_surf(uvm))
                };
                match (
                    is_b(t[0].0, t[1].0),
                    is_b(t[1].0, t[2].0),
                    is_b(t[2].0, t[0].0),
                ) {
                    (false, false, false) => {
                        let (m01, m12, m20) = (mid(0, 1), mid(1, 2), mid(2, 0));
                        next.push([t[0], m01, m20]);
                        next.push([m01, t[1], m12]);
                        next.push([m20, m12, t[2]]);
                        next.push([m01, m12, m20]);
                    }
                    // One boundary edge: split the two edges meeting at the
                    // opposite vertex, fan the result into three triangles.
                    (true, false, false) => {
                        let (m12, m20) = (mid(1, 2), mid(2, 0));
                        next.push([t[0], t[1], m12]);
                        next.push([t[0], m12, m20]);
                        next.push([m20, m12, t[2]]);
                    }
                    (false, true, false) => {
                        let (m01, m20) = (mid(0, 1), mid(2, 0));
                        next.push([t[1], t[2], m20]);
                        next.push([t[1], m20, m01]);
                        next.push([m01, m20, t[0]]);
                    }
                    (false, false, true) => {
                        let (m01, m12) = (mid(0, 1), mid(1, 2));
                        next.push([t[2], t[0], m01]);
                        next.push([t[2], m01, m12]);
                        next.push([m12, m01, t[1]]);
                    }
                    // Two boundary edges: bisect the lone interior edge.
                    (false, true, true) => {
                        let m01 = mid(0, 1);
                        next.push([t[0], m01, t[2]]);
                        next.push([m01, t[1], t[2]]);
                    }
                    (true, false, true) => {
                        let m12 = mid(1, 2);
                        next.push([t[1], m12, t[0]]);
                        next.push([m12, t[2], t[0]]);
                    }
                    (true, true, false) => {
                        let m20 = mid(2, 0);
                        next.push([t[2], m20, t[1]]);
                        next.push([m20, t[0], t[1]]);
                    }
                    // All three on the boundary: nothing splittable, a leaf.
                    (true, true, true) => next.push(*t),
                }
            }
            tris = next;
        }
        // Orient every triangle by the face's outward radial at its centroid.
        let sgn = if sense { 1.0 } else { -1.0 };
        let mut out = Vec::with_capacity(tris.len());
        for t in tris {
            let (a, b, c) = (t[0].1, t[1].1, t[2].1);
            let ctr = (a + b + c) * (1.0 / 3.0);
            let w = ctr - origin;
            let radial = (w - ez * w.dot(ez)) * sgn;
            if (b - a).cross(c - a).dot(radial) >= 0.0 {
                out.push([a, b, c]);
            } else {
                out.push([a, c, b]);
            }
        }
        Some(out)
    }

    /// Conforming tessellation of a SINGLE-LOOP sphere face: fan from an
    /// interior apex to the shared boundary polyline, then GREEN-refine the
    /// spokes with each new vertex re-projected onto the sphere. Boundary edges
    /// are NEVER split, so the rim stays vertex-for-vertex identical to every
    /// neighbouring face (the Add-365 rule); adjacent fan triangles split their
    /// shared spoke at the same projected midpoint, so the interior conforms too.
    ///
    /// Spheres were the last surface with no conforming mesher at all
    /// (`Sphere(_) => Vec::new()`), and the crack census measured them as the
    /// worst per-face offender by 3x (414 odd-use edges/face). The Add-340 draft
    /// of this was reverted for a 100x runtime blowup, so the refinement here is
    /// bounded twice: by the angular target and by a hard triangle budget.
    ///
    /// Returns None (caller keeps the proven non-conforming mesh) for multi-loop
    /// faces, for caps wider than a hemisphere about the apex (where the fan is
    /// no longer star-shaped and would fold), or without an interior point.
    fn tessellate_sphere_cap_conforming(
        &self,
        face: FaceKey,
        center: Vec3,
        radius: f64,
        sense: bool,
        tol: Option<f64>,
    ) -> Option<Vec<[Vec3; 3]>> {
        use core::f64::consts::TAU;
        let loops = self.faces.get(face).map(|f| f.loops.clone())?;
        if loops.len() != 1 {
            return None; // window/hole faces keep the fallback
        }
        let rim = self.loop_polygon_conforming(loops[0], tol);
        if rim.len() < 3 {
            return None;
        }
        let on_sph = |p: Vec3| -> Vec3 {
            match (p - center).try_normalize() {
                Some(u) => center + u * radius,
                None => p,
            }
        };
        let apex = on_sph(self.face_interior_point(face)?);
        let au = (apex - center).try_normalize()?;
        // Star-shaped precondition: the whole rim must lie in the hemisphere
        // about the apex, otherwise the fan folds over itself.
        for p in &rim {
            let u = (*p - center).try_normalize()?;
            if u.dot(au) <= 1e-9 {
                return None;
            }
        }
        // Boundary edge set: consecutive rim pairs, keyed on quantised 3D.
        let key = |q: Vec3| -> (i64, i64, i64) {
            (
                (q.x * 1e9).round() as i64,
                (q.y * 1e9).round() as i64,
                (q.z * 1e9).round() as i64,
            )
        };
        let mut bedge: std::collections::HashSet<((i64, i64, i64), (i64, i64, i64))> =
            Default::default();
        for i in 0..rim.len() {
            let (a, b) = (key(rim[i]), key(rim[(i + 1) % rim.len()]));
            bedge.insert((a, b));
            bedge.insert((b, a));
        }
        // Seed fan: one triangle per rim segment, apex last so edge (0,1) is
        // the boundary side.
        let mut tris: Vec<[Vec3; 3]> = (0..rim.len())
            .map(|i| [rim[i], rim[(i + 1) % rim.len()], apex])
            .collect();
        let is_b = |a: Vec3, b: Vec3| bedge.contains(&(key(a), key(b)));
        let target = radius * (TAU / 48.0);
        const TRI_BUDGET: usize = 8192;
        for _ in 0..5 {
            let coarse = tris.iter().any(|t| {
                let d = |i: usize, j: usize| {
                    if is_b(t[i], t[j]) {
                        0.0
                    } else {
                        (t[i] - t[j]).norm()
                    }
                };
                d(0, 1).max(d(1, 2)).max(d(2, 0)) > target
            });
            if !coarse || tris.len() * 3 > TRI_BUDGET {
                break;
            }
            let mut next = Vec::with_capacity(tris.len() * 3);
            for t in &tris {
                let mid = |i: usize, j: usize| on_sph((t[i] + t[j]) * 0.5);
                match (is_b(t[0], t[1]), is_b(t[1], t[2]), is_b(t[2], t[0])) {
                    (false, false, false) => {
                        let (m01, m12, m20) = (mid(0, 1), mid(1, 2), mid(2, 0));
                        next.push([t[0], m01, m20]);
                        next.push([m01, t[1], m12]);
                        next.push([m20, m12, t[2]]);
                        next.push([m01, m12, m20]);
                    }
                    (true, false, false) => {
                        let (m12, m20) = (mid(1, 2), mid(2, 0));
                        next.push([t[0], t[1], m12]);
                        next.push([t[0], m12, m20]);
                        next.push([m20, m12, t[2]]);
                    }
                    (false, true, false) => {
                        let (m01, m20) = (mid(0, 1), mid(2, 0));
                        next.push([t[1], t[2], m20]);
                        next.push([t[1], m20, m01]);
                        next.push([m01, m20, t[0]]);
                    }
                    (false, false, true) => {
                        let (m01, m12) = (mid(0, 1), mid(1, 2));
                        next.push([t[2], t[0], m01]);
                        next.push([t[2], m01, m12]);
                        next.push([m12, m01, t[1]]);
                    }
                    (false, true, true) => {
                        let m01 = mid(0, 1);
                        next.push([t[0], m01, t[2]]);
                        next.push([m01, t[1], t[2]]);
                    }
                    (true, false, true) => {
                        let m12 = mid(1, 2);
                        next.push([t[1], m12, t[0]]);
                        next.push([m12, t[2], t[0]]);
                    }
                    (true, true, false) => {
                        let m20 = mid(2, 0);
                        next.push([t[2], m20, t[1]]);
                        next.push([m20, t[0], t[1]]);
                    }
                    (true, true, true) => next.push(*t),
                }
            }
            tris = next;
        }
        // Orient by the outward radial at each centroid (sense-folded).
        let sgn = if sense { 1.0 } else { -1.0 };
        let mut out = Vec::with_capacity(tris.len());
        for t in tris {
            let (a, b, c) = (t[0], t[1], t[2]);
            let ctr = (a + b + c) * (1.0 / 3.0);
            let radial = (ctr - center) * sgn;
            if (b - a).cross(c - a).dot(radial) >= 0.0 {
                out.push([a, b, c]);
            } else {
                out.push([a, c, b]);
            }
        }
        Some(out)
    }

    fn triangulate_holed(
        outer_in: Vec<Vec3>,
        rings_in: Vec<Vec<Vec3>>,
        nz: Vec3,
        outward: Vec3,
    ) -> Option<Vec<[Vec3; 3]>> {
        let seed = if nz.x.abs() < 0.9 {
            Vec3::new(1.0, 0.0, 0.0)
        } else {
            Vec3::new(0.0, 1.0, 0.0)
        };
        let u = (seed - nz * seed.dot(nz)).try_normalize()?;
        let w = nz.cross(u);
        let to2 = |q: Vec3| [q.dot(u), q.dot(w)];
        let signed_area = |p: &[Vec3]| -> f64 {
            let n = p.len();
            (0..n)
                .map(|i| {
                    let a = to2(p[i]);
                    let b = to2(p[(i + 1) % n]);
                    a[0] * b[1] - a[1] * b[0]
                })
                .sum::<f64>()
                * 0.5
        };
        // Outer loop CCW in (u, w); rings CW (holes wind opposite).
        let mut outer = outer_in;
        if outer.len() < 3 {
            return None;
        }
        if signed_area(&outer) < 0.0 {
            outer.reverse();
        }
        let mut scale = 0.0f64;
        for p in &outer {
            let q = to2(*p);
            scale = scale.max(q[0].abs()).max(q[1].abs());
        }
        let eps = 1e-12 * scale.max(1.0);
        let cross2 = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| {
            (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
        };
        // Strict segment-segment crossing (shared endpoints don't count).
        let seg_cross = |a: Vec3, b: Vec3, c: Vec3, d: Vec3| -> bool {
            let (a, b, c, d) = (to2(a), to2(b), to2(c), to2(d));
            let d1 = cross2(c, d, a);
            let d2 = cross2(c, d, b);
            let d3 = cross2(a, b, c);
            let d4 = cross2(a, b, d);
            ((d1 > eps && d2 < -eps) || (d1 < -eps && d2 > eps))
                && ((d3 > eps && d4 < -eps) || (d3 < -eps && d4 > eps))
        };
        let mut rings: Vec<Vec<Vec3>> = Vec::new();
        for r in rings_in {
            let mut ring = r;
            if ring.len() < 3 {
                return None;
            }
            if signed_area(&ring) > 0.0 {
                ring.reverse();
            }
            rings.push(ring);
        }
        // Splice rings one at a time, rightmost-first (in u), so later
        // bridges see the already-spliced boundary.
        rings.sort_by(|r1, r2| {
            let m1 = r1
                .iter()
                .map(|p| to2(*p)[0])
                .fold(f64::NEG_INFINITY, f64::max);
            let m2 = r2
                .iter()
                .map(|p| to2(*p)[0])
                .fold(f64::NEG_INFINITY, f64::max);
            m2.partial_cmp(&m1).unwrap_or(std::cmp::Ordering::Equal)
        });
        for ring in &rings {
            // Bridge from the ring's max-u vertex to the nearest outer
            // vertex the bridge segment can reach without crossing the
            // current boundary or the ring itself.
            let mi = (0..ring.len())
                .max_by(|&i, &j| {
                    to2(ring[i])[0]
                        .partial_cmp(&to2(ring[j])[0])
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .unwrap_or(0);
            let m = ring[mi];
            let mut cands: Vec<usize> = (0..outer.len()).collect();
            cands.sort_by(|&i, &j| {
                let di = (outer[i] - m).norm();
                let dj = (outer[j] - m).norm();
                di.partial_cmp(&dj).unwrap_or(std::cmp::Ordering::Equal)
            });
            let visible = |pi: usize| -> bool {
                let p = outer[pi];
                let n = outer.len();
                for i in 0..n {
                    let (a, b) = (outer[i], outer[(i + 1) % n]);
                    if i != pi && (i + 1) % n != pi && seg_cross(m, p, a, b) {
                        return false;
                    }
                }
                let rn = ring.len();
                for i in 0..rn {
                    let (a, b) = (ring[i], ring[(i + 1) % rn]);
                    if i != mi && (i + 1) % rn != mi && seg_cross(m, p, a, b) {
                        return false;
                    }
                }
                true
            };
            let pi = cands.into_iter().find(|&pi| visible(pi))?;
            // outer[..=pi] ++ ring[mi..] ++ ring[..=mi] ++ [outer[pi]] ++ rest
            let mut next = Vec::with_capacity(outer.len() + ring.len() + 2);
            next.extend_from_slice(&outer[..=pi]);
            for k in 0..=ring.len() {
                next.push(ring[(mi + k) % ring.len()]);
            }
            next.push(outer[pi]);
            next.extend_from_slice(&outer[pi + 1..]);
            outer = next;
        }
        let pts2: Vec<[f64; 2]> = outer.iter().map(|&q| to2(q)).collect();
        let tris2 = earclip_2d_eps(&pts2, eps);
        if tris2.is_empty() {
            return None;
        }
        Some(
            tris2
                .into_iter()
                .map(|[ia, ib, ic]| orient([outer[ia], outer[ib], outer[ic]], outward))
                .collect(),
        )
    }

    /// A loop's boundary polygon: its fins' start vertices for a straight
    /// polygon (box faces), or the boundary circle sampled into points
    /// for a single closed-circle loop (disc caps, holes).
    pub(crate) fn loop_polygon(&self, lk: crate::entity::LoopKey) -> Vec<Vec3> {
        use keel_geom::curve::Curve3;
        let mut verts: Vec<Vec3> = Vec::new();
        let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
            return verts;
        };
        let mut cur = entry;
        let mut circle_edge = None;
        let mut ellipse_edge = None;
        loop {
            if let Some(p) = self
                .fin_start_vertex(cur)
                .and_then(|v| self.vertices.get(v))
                .map(|v| v.point)
                && verts.last().map(|q| (*q - p).norm() > 1e-9).unwrap_or(true)
            {
                verts.push(p);
            }
            if let Some(fin) = self.fins.get(cur)
                && let Some((ck, _)) = self.edges.get(fin.edge).and_then(|e| e.curve)
                && let Some(Curve3::Circle(c)) = self.curves.get(ck)
            {
                let c = *c;
                circle_edge = Some(c);
                // Sample an OPEN arc edge (a fillet cap's spring/end arc, a
                // partial-revolve band arc) so the polygon follows the
                // curve, not its chord (closed full-circle edges use the
                // fallback). The default is the SHORT span; an edge with an
                // explicit signed sweep (wide-angle revolve) takes that
                // instead, so arcs beyond pi are followed correctly.
                if self.edges.get(fin.edge).map(|e| !e.is_closed()) == Some(true)
                    && let (Some(ps), Some(pe)) = (
                        self.fin_start_vertex(cur)
                            .and_then(|v| self.vertices.get(v))
                            .map(|v| v.point),
                        self.fin_end_vertex(cur)
                            .and_then(|v| self.vertices.get(v))
                            .map(|v| v.point),
                    )
                {
                    let ang = |p: Vec3| {
                        (p - c.center)
                            .dot(c.y_axis)
                            .atan2((p - c.center).dot(c.x_axis))
                    };
                    let ts = ang(ps);
                    let d = if let Some(sweep) = self.edges.get(fin.edge).and_then(|e| e.arc_sweep)
                    {
                        // Signed sweep is bounds.0 -> bounds.1; flip it when
                        // this fin runs the edge backward.
                        if fin.forward { sweep } else { -sweep }
                    } else {
                        let mut d = ang(pe) - ts;
                        let pi = core::f64::consts::PI;
                        while d > pi {
                            d -= core::f64::consts::TAU;
                        }
                        while d <= -pi {
                            d += core::f64::consts::TAU;
                        }
                        d
                    };
                    // More segments for wider arcs so chord error stays
                    // bounded as the sweep approaches 2pi. Density
                    // matches the closed-circle fallback (32 per full
                    // turn): at the old 16 a rim split into two open
                    // halves polygonized visibly coarser than an intact
                    // rim (task 38: the countersink hole read 2.5
                    // percent small and pushed small intersections out
                    // of the mass==mesh band).
                    let seg = ((d.abs() * 16.0 / core::f64::consts::PI).ceil() as usize).max(8);
                    for k in 1..seg {
                        verts.push(c.point(ts + d * (k as f64 / seg as f64)));
                    }
                }
            }
            // A CLOSED ellipse rim (a scaled cap disc's boundary, task
            // 43) records the carrier for the degenerate-loop fallback,
            // mirroring the closed-circle case.
            if let Some(fin) = self.fins.get(cur)
                && let Some((ck, _)) = self.edges.get(fin.edge).and_then(|e| e.curve)
                && let Some(Curve3::Ellipse(el)) = self.curves.get(ck)
            {
                ellipse_edge = Some(*el);
            }
            // Open ELLIPSE arc edges (the variable-radius fillet's cap
            // sections, item 48): sample the short span so the polygon
            // follows the conic, not its chord.
            if let Some(fin) = self.fins.get(cur)
                && let Some((ck, _)) = self.edges.get(fin.edge).and_then(|e| e.curve)
                && let Some(Curve3::Ellipse(el)) = self.curves.get(ck)
                && self.edges.get(fin.edge).map(|e| !e.is_closed()) == Some(true)
                && let (Some(ps), Some(pe)) = (
                    self.fin_start_vertex(cur)
                        .and_then(|v| self.vertices.get(v))
                        .map(|v| v.point),
                    self.fin_end_vertex(cur)
                        .and_then(|v| self.vertices.get(v))
                        .map(|v| v.point),
                )
            {
                ellipse_edge = Some(*el);
                let el = *el;
                let ang = |p: Vec3| {
                    let w = p - el.center;
                    (w.dot(el.y_axis) / el.b).atan2(w.dot(el.x_axis) / el.a)
                };
                let ts = ang(ps);
                let pi = core::f64::consts::PI;
                // An explicit recorded sweep (the crossing-pair arcs,
                // whose antipodal halves are direction-AMBIGUOUS at
                // exactly pi) wins over the short-span default.
                let d = if let Some(sweep) = self.edges.get(fin.edge).and_then(|e| e.arc_sweep) {
                    if fin.forward { sweep } else { -sweep }
                } else {
                    let mut d = ang(pe) - ts;
                    while d > pi {
                        d -= core::f64::consts::TAU;
                    }
                    while d <= -pi {
                        d += core::f64::consts::TAU;
                    }
                    d
                };
                // Same density as the circle arm (32 per full turn).
                let seg = ((d.abs() * 16.0 / pi).ceil() as usize).max(8);
                for k in 1..seg {
                    verts.push(el.point(ts + d * (k as f64 / seg as f64)));
                }
            }
            // Open NURBS arc edges (the conic blend's cap sections,
            // item 49): sample the curve domain, oriented to this fin.
            // DEGREE-1 NURBS is a straight segment (the boolean's seam
            // edges): its vertices suffice, and sampling would trace
            // the parent's FULL span on a split survivor (split_edge
            // keeps the whole curve on both halves), folding spurious
            // points into the polygon.
            if let Some(fin) = self.fins.get(cur)
                && let Some((ck, _)) = self.edges.get(fin.edge).and_then(|e| e.curve)
                && let Some(Curve3::Nurbs(nc)) = self.curves.get(ck)
                && nc.degree() > 1
                && self.edges.get(fin.edge).map(|e| !e.is_closed()) == Some(true)
                && let Some(ps) = self
                    .fin_start_vertex(cur)
                    .and_then(|v| self.vertices.get(v))
                    .map(|v| v.point)
            {
                let nc = nc.clone();
                let (t0, t1) = nc.domain();
                let forward = (nc.point(t0) - ps).norm() <= (nc.point(t1) - ps).norm();
                const SEG: usize = 8;
                for k in 1..SEG {
                    let f = k as f64 / SEG as f64;
                    let t = if forward {
                        t0 + (t1 - t0) * f
                    } else {
                        t1 - (t1 - t0) * f
                    };
                    verts.push(nc.point(t));
                }
            }
            let Some(next) = self.fins.get(cur).map(|f| f.next) else {
                break;
            };
            cur = next;
            if cur == entry {
                break;
            }
        }
        if verts.len() >= 3 {
            return verts;
        }
        // Degenerate vertex polygon (a disc bounded by one closed
        // circle): sample the circle.
        if let Some(c) = circle_edge {
            const N: usize = 32;
            return (0..N)
                .map(|i| c.point(core::f64::consts::TAU * i as f64 / N as f64))
                .collect();
        }
        // A disc bounded by one closed ELLIPSE (a scaled cap, task 43).
        if let Some(e) = ellipse_edge {
            const N: usize = 48;
            return (0..N)
                .map(|i| e.point(core::f64::consts::TAU * i as f64 / N as f64))
                .collect();
        }
        verts
    }

    /// Lat-long tessellate a spherical face. When the face covers the
    /// whole sphere (the primitive), the full surface is meshed; a
    /// trimmed cap is meshed over its UV box (Task 4). Outward = radial.
    fn tessellate_sphere(
        &self,
        face: FaceKey,
        center: Vec3,
        radius: f64,
        sense: bool,
        tol: Option<f64>,
    ) -> Vec<[Vec3; 3]> {
        let Some(Surface3::Sphere(s)) = self.face_surface3(face) else {
            return Vec::new();
        };
        let (ex, ey, ez) = (s.frame.x, s.frame.y, s.frame.z);
        let pt = |theta: f64, phi: f64| -> Vec3 {
            center
                + (ex * (theta.sin() * phi.cos())
                    + ey * (theta.sin() * phi.sin())
                    + ez * theta.cos())
                    * radius
        };
        // NURBS WINDOW-DISC cap (cyl/cone-sphere SSI): tessellate_sphere has no
        // NURBS-trim path (only circle caps), so an SSI-windowed cap would mesh
        // the FULL sphere. Fan the small-cap side to the loop's shared edge
        // samples -> watertight with the partner cap (LOG Add 281+).
        if let Some(anchor) = self.sphere_window_disc_anchor(face, center) {
            let sgn = if sense { 1.0 } else { -1.0 };
            let proj = move |q: Vec3| -> Vec3 {
                let d = q - center;
                let dn = d.norm();
                if dn < 1e-12 {
                    q
                } else {
                    center + d * (radius / dn)
                }
            };
            return self.fan_window_disc(face, anchor, &proj, &move |q| (q - center) * sgn);
        }
        // If the face is a trimmed cap (bounded by an SSI circle),
        // keep only triangles on the cap side of that circle's plane;
        // a whole-sphere face (no circle edge) meshes fully.
        let cap = self.sphere_cap_trim(face);
        // NURBS-RIM HOLES (dossier 69): the cyl/sphere wrap "rest" face is the
        // sphere with K contractible NON-circular NURBS holes (where the rod
        // pokes through). The circle-rim clip below misses them (so the grid
        // covered the holes and over-read; the rod-stub openings then left the
        // mesh non-watertight). For each non-seam NURBS hole loop, build the
        // CONE of facet planes from the sphere centre through each rim chord
        // (the rim's canonical `fin_curve_samples`, shared with the partner
        // wall): a grid triangle is then DIFFERENCED against the cone, so the
        // sphere mesh terminates ON the rim chords -> watertight with the wall
        // by construction, and the hole-cap volume is not double-counted.
        // Circle-rim faces collect nothing here, so they stay byte-unchanged.
        let mut hole_cones: Vec<Vec<(Vec3, Vec3)>> = Vec::new();
        {
            let loops = self
                .faces
                .get(face)
                .map(|f| f.loops.clone())
                .unwrap_or_default();
            for &lk in &loops {
                let mut is_seam_loop = true;
                let mut has_nurbs = false;
                for e in self.ring_edges(lk) {
                    let Some(ed) = self.edges.get(e) else {
                        continue;
                    };
                    let seam = ed.radial.len() >= 2
                        && ed.radial.iter().all(|&rf| {
                            self.fins
                                .get(rf)
                                .and_then(|x| self.loops.get(x.owner))
                                .map(|x| x.face)
                                == Some(face)
                        });
                    if !seam {
                        is_seam_loop = false;
                    }
                    if matches!(ed.curve.and_then(|(ck, _)| self.curves.get(ck)),
                        Some(keel_geom::curve::Curve3::Nurbs(n)) if n.degree() >= 2)
                    {
                        has_nurbs = true;
                    }
                }
                if is_seam_loop || !has_nurbs {
                    continue;
                }
                let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                    continue;
                };
                let mut samples: Vec<Vec3> = Vec::new();
                let mut cur = entry;
                loop {
                    for p in self.fin_curve_samples(cur, 24).unwrap_or_default() {
                        if samples
                            .last()
                            .map(|q: &Vec3| (*q - p).norm() > 1e-9)
                            .unwrap_or(true)
                        {
                            samples.push(p);
                        }
                    }
                    let Some(nx) = self.fins.get(cur).map(|f| f.next) else {
                        break;
                    };
                    cur = nx;
                    if cur == entry {
                        break;
                    }
                }
                if samples
                    .last()
                    .map(|q| (*q - samples[0]).norm() < 1e-9)
                    .unwrap_or(false)
                {
                    samples.pop();
                }
                if samples.len() < 8 {
                    continue;
                }
                // Mean rim direction (the hole-interior axis from the centre).
                let mut md = Vec3::ZERO;
                for p in &samples {
                    md = md + (*p - center);
                }
                let Some(mean_dir) = md.try_normalize() else {
                    continue;
                };
                // Facet plane per rim chord: normal = (rim[k]-c) x (rim[k+1]-c),
                // oriented so the hole interior (mean_dir) is on the +side.
                let n = samples.len();
                let mut facets: Vec<(Vec3, Vec3)> = Vec::with_capacity(n);
                let mut ok = true;
                for k in 0..n {
                    let a = samples[k] - center;
                    let b = samples[(k + 1) % n] - center;
                    let Some(mut nrm) = a.cross(b).try_normalize() else {
                        ok = false;
                        break;
                    };
                    if mean_dir.dot(nrm) < 0.0 {
                        nrm = nrm * -1.0;
                    }
                    facets.push((center, nrm));
                }
                if ok && facets.len() >= 3 {
                    hole_cones.push(facets);
                }
            }
            // Fire ONLY for the genuine multi-hole wrap "rest" face (>=2 NURBS
            // holes): a single small window's hole-coverage error is sub-2% and
            // already passes on the plain grid (the cyl/sphere window baseline),
            // so leaving it untouched avoids any regression there; the cone
            // difference is reserved for the 2-hole rod-through "rest" whose
            // un-clipped grid over-read 2.35% (dossier 69).
            if hole_cones.len() < 2 {
                hole_cones.clear();
            }
        }
        // ALL closed-circle rim planes (a BAND has TWO -- a cap one): each
        // clipped on the side toward the face interior point. `cap` returns
        // only the FIRST, so a band tessellation overshot the second rim
        // (a sphere band read its mesh past the far cut). LOG Add. 267.
        let mut rim_planes: Vec<(Vec3, Vec3, f64)> = Vec::new();
        if cap.is_some()
            && let Some(ip) = self.face_interior_point(face)
        {
            for lk in self
                .faces
                .get(face)
                .map(|f| f.loops.clone())
                .unwrap_or_default()
            {
                for e in self.ring_edges(lk) {
                    let Some(ed) = self.edges.get(e) else {
                        continue;
                    };
                    if !ed.is_closed() {
                        continue;
                    }
                    if let Some((ck, _)) = ed.curve
                        && let Some(keel_geom::curve::Curve3::Circle(ci)) = self.curves.get(ck)
                    {
                        let n = ci.x_axis.cross(ci.y_axis);
                        let side = (ip - ci.center).dot(n);
                        if side.abs() > 1e-12 {
                            rim_planes.push((ci.center, n, side.signum()));
                        }
                    }
                }
            }
        }
        // A spherical POLYGON face (the vertex-blend octant, item 51):
        // bounded by OPEN circle arcs, each lying in a plane; keep the
        // triangles on the face side of EVERY arc plane (side = where
        // the boundary-vertex average lies). SLIT edges (both fins on this
        // face -- the sphere's own meridian seam, or a pole bridge) are NOT
        // boundaries and are SKIPPED: a slit's carrier plane must never
        // clip (the full primitive sphere would clip to a hemisphere).
        let mut arc_planes: Vec<(Vec3, Vec3, f64)> = Vec::new();
        if cap.is_none() {
            let mut planes: Vec<(Vec3, Vec3, Vec3)> = Vec::new();
            let mut avg = Vec3::ZERO;
            let mut n_pts = 0usize;
            for lk in self
                .faces
                .get(face)
                .map(|f| f.loops.clone())
                .unwrap_or_default()
            {
                for e in self.ring_edges(lk) {
                    let Some(ed) = self.edges.get(e) else {
                        continue;
                    };
                    if ed.is_closed() {
                        continue;
                    }
                    let slit = ed.radial.len() >= 2
                        && ed.radial.iter().all(|&rf| {
                            self.fins
                                .get(rf)
                                .and_then(|x| self.loops.get(x.owner))
                                .map(|x| x.face)
                                == Some(face)
                        });
                    if slit {
                        continue;
                    }
                    if let Some((ck, _)) = ed.curve
                        && let Some(keel_geom::curve::Curve3::Circle(ci)) = self.curves.get(ck)
                    {
                        // Arc midpoint: swept from bounds.0 when recorded,
                        // else the chord midpoint projected to the sphere
                        // (identical for any arc under half a turn).
                        let (a, b) = (
                            self.vertices.get(ed.bounds.0).map(|x| x.point),
                            self.vertices.get(ed.bounds.1).map(|x| x.point),
                        );
                        let mid = match (ed.arc_sweep, a) {
                            (Some(s), Some(pa)) => {
                                let w = pa - ci.center;
                                let t0 = w.dot(ci.y_axis).atan2(w.dot(ci.x_axis));
                                Some(ci.point(t0 + 0.5 * s))
                            }
                            (None, Some(pa)) => b.map(|pb| {
                                let m = (pa + pb) * 0.5 - center;
                                let mn = m.norm();
                                if mn < 1e-12 { (pa + pb) * 0.5 } else { center + m * (radius / mn) }
                            }),
                            _ => None,
                        };
                        if let Some(m) = mid {
                            planes.push((ci.center, ci.x_axis.cross(ci.y_axis), m));
                        }
                    }
                    for v in [ed.bounds.0, ed.bounds.1] {
                        if let Some(p) = self.vertices.get(v).map(|x| x.point) {
                            avg = avg + p;
                            n_pts += 1;
                        }
                    }
                }
            }
            if planes.len() >= 2 && n_pts > 0 {
                let avg = avg * (1.0 / n_pts as f64);
                for (i, &(q, n, _)) in planes.iter().enumerate() {
                    // Side witness: the OTHER boundary arcs' midpoints (a
                    // 2-arc half-cap's vertices all lie ON both carriers, so
                    // the old boundary-vertex average read side 0 and the
                    // face meshed unclipped); the vertex average stays as
                    // the fallback for shapes whose other-arc midpoints sit
                    // on this plane too.
                    let mut s = 0.0;
                    for (j, &(_, _, m)) in planes.iter().enumerate() {
                        if i != j {
                            s += (m - q).dot(n);
                        }
                    }
                    if s.abs() <= 1e-9 {
                        s = (avg - q).dot(n);
                    }
                    if s.abs() > 1e-12 {
                        arc_planes.push((q, n, s.signum()));
                    }
                }
            }
        }
        // theta in [0, pi] (polar), phi in [0, 2pi). Coarse grid.
        let tau = core::f64::consts::TAU;
        let pi = core::f64::consts::PI;
        // Adaptive (item 98): polar count over [0,pi] and azimuth count
        // over [0,tau], both from the sphere radius.
        let nt = arc_segments(pi, radius, tol, 40);
        let np = arc_segments(tau, radius, tol, 60);
        let mut tris = Vec::new();
        let sgn = if sense { 1.0 } else { -1.0 };
        // Trim half-spaces: the cap rim plane (closed SSI circle) OR the open
        // arc planes (a band's meridian-split rims, a spherical polygon's
        // arcs). Each grid triangle is CLIPPED to these planes (LOG Add. 265),
        // not kept-or-dropped by its centroid: a cut that does not align with a
        // latitude grid row otherwise lets boundary triangles overshoot the rim
        // (a sphere cap read 1.9 percent high, sphere-carve PASS blocker).
        let mut half_spaces: Vec<(Vec3, Vec3, f64)> = Vec::new();
        if !rim_planes.is_empty() {
            half_spaces.extend(rim_planes.iter().copied());
        } else if let Some(c) = cap {
            half_spaces.push(c);
        }
        half_spaces.extend(arc_planes.iter().copied());
        for i in 0..nt {
            let t0 = pi * i as f64 / nt as f64;
            let t1 = pi * (i + 1) as f64 / nt as f64;
            for j in 0..np {
                let p0 = tau * j as f64 / np as f64;
                let p1 = tau * (j + 1) as f64 / np as f64;
                let a = pt(t0, p0);
                let b = pt(t1, p0);
                let c = pt(t1, p1);
                let d = pt(t0, p1);
                for tri in [[a, b, c], [a, c, d]] {
                    let mut poly: Vec<Vec3> = tri.to_vec();
                    for (q, n, s) in &half_spaces {
                        if poly.len() < 3 {
                            break;
                        }
                        poly = clip_half_space(&poly, *q, *n, *s);
                    }
                    if poly.len() < 3 {
                        continue;
                    }
                    // Subtract each NURBS hole cone (dossier 69): the surviving
                    // pieces lie OUTSIDE the holes, their new edges ON the rim
                    // chords (watertight with the partner wall). No holes -> the
                    // single original piece, byte-unchanged.
                    let pieces: Vec<Vec<Vec3>> = if hole_cones.is_empty() {
                        vec![poly]
                    } else {
                        let mut cur = vec![poly];
                        for cone in &hole_cones {
                            let mut next = Vec::new();
                            for pc in &cur {
                                next.extend(subtract_cone(pc, cone));
                            }
                            cur = next;
                            if cur.is_empty() {
                                break;
                            }
                        }
                        cur
                    };
                    for poly in pieces {
                        if poly.len() < 3 {
                            continue;
                        }
                        let cen = poly.iter().copied().fold(Vec3::ZERO, |acc, x| acc + x)
                            * (1.0 / poly.len() as f64);
                        let outward = (cen - center) * sgn;
                        for k in 1..poly.len() - 1 {
                            tris.push(orient([poly[0], poly[k], poly[k + 1]], outward));
                        }
                    }
                }
            }
        }
        tris
    }

    /// If `face` is a spherical cap trimmed by an SSI circle, return the
    /// circle plane (point on it, unit normal) and the sign such that
    /// `(q - point).dot(normal) * sign >= 0` selects the cap side.
    fn sphere_cap_trim(&self, face: FaceKey) -> Option<(Vec3, Vec3, f64)> {
        let loops = self.faces.get(face).map(|f| f.loops.clone())?;
        // 1. A CLOSED circle rim (the M6a single cut, or a band's first rim --
        //    rim_planes then adds the rest). Side from the interior point.
        for lk in &loops {
            let Some(entry) = self.loops.get(*lk).and_then(|l| l.fin) else {
                continue;
            };
            let mut cur = entry;
            loop {
                let Some(fin) = self.fins.get(cur) else { break };
                let closed = self.edges.get(fin.edge).map(|e| e.is_closed()) == Some(true);
                if closed
                    && let Some((ck, _)) = self.edges.get(fin.edge).and_then(|e| e.curve)
                    && let Some(cv) = self.curves.get(ck)
                    && let Some((center_c, ax)) = crate::boolean::closed_curve_center_axis(cv)
                {
                    let apex = self.face_interior_point(face)?;
                    let side = if (apex - center_c).dot(ax) >= 0.0 {
                        1.0
                    } else {
                        -1.0
                    };
                    return Some((center_c, ax, side));
                }
                cur = fin.next;
                if cur == entry {
                    break;
                }
            }
        }
        // 2. A planar cap cut whose circle CROSSES the sphere's parametric seam
        //    is stored as open ARCS, not a closed circle. Collect every non-seam
        //    circle arc (SKIP the sphere's own meridian: an edge whose both fins
        //    are on THIS face); if they all share ONE (centre, axis) it is a
        //    single cap cut -> return it with the INTERIOR-POINT side. (The
        //    arc_planes path's boundary-vertex-average side is ambiguous for a
        //    lone circle, whose vertices average to its centre, and it wrongly
        //    treats the seam meridian as a clip plane -- the F1 cyl/sphere
        //    planar-cap mesh = 0.96 vs mass 2.87 bug.) Two distinct circles is a
        //    band: return None so the band path handles it.
        let mut rim: Option<(Vec3, Vec3, f64)> = None;
        for lk in &loops {
            let Some(entry) = self.loops.get(*lk).and_then(|l| l.fin) else {
                continue;
            };
            let mut cur = entry;
            loop {
                let Some(fin) = self.fins.get(cur) else { break };
                let is_seam = self
                    .edges
                    .get(fin.edge)
                    .map(|e| {
                        e.radial.len() >= 2
                            && e.radial.iter().all(|&rf| {
                                self.fins
                                    .get(rf)
                                    .and_then(|x| self.loops.get(x.owner))
                                    .map(|x| x.face)
                                    == Some(face)
                            })
                    })
                    .unwrap_or(false);
                if !is_seam
                    && let Some((ck, _)) = self.edges.get(fin.edge).and_then(|e| e.curve)
                    && let Some(keel_geom::curve::Curve3::Circle(ci)) = self.curves.get(ck)
                    && let Some(ax) = ci.x_axis.cross(ci.y_axis).try_normalize()
                {
                    match rim {
                        None => rim = Some((ci.center, ax, ci.radius)),
                        Some((rc, ra, rr)) => {
                            if (rc - ci.center).norm() > 1e-7
                                || ra.cross(ax).norm() > 1e-6
                                || (rr - ci.radius).abs() > 1e-7
                            {
                                return None; // two distinct rims -> band, not a cap
                            }
                        }
                    }
                }
                cur = fin.next;
                if cur == entry {
                    break;
                }
            }
        }
        let (center_c, ax, _) = rim?;
        let apex = self.face_interior_point(face)?;
        let side = if (apex - center_c).dot(ax) >= 0.0 {
            1.0
        } else {
            -1.0
        };
        Some((center_c, ax, side))
    }
}

/// Clip a convex polygon to the half-space `(p - q).dot(n) * sign >= 0`
/// (one Sutherland-Hodgman pass). Used to trim sphere grid triangles
/// exactly to a rim plane so the cap/band mesh does not overshoot a
/// non-grid-aligned cut. Returns the clipped polygon in order (empty if
/// fully outside).
fn clip_half_space(poly: &[Vec3], q: Vec3, n: Vec3, sign: f64) -> Vec<Vec3> {
    let dist = |p: Vec3| (p - q).dot(n) * sign;
    let m = poly.len();
    let mut out = Vec::with_capacity(m + 1);
    for i in 0..m {
        let a = poly[i];
        let b = poly[(i + 1) % m];
        let (da, db) = (dist(a), dist(b));
        let ain = da >= -1e-12;
        let bin = db >= -1e-12;
        if ain {
            out.push(a);
        }
        if ain != bin && (da - db).abs() > 1e-300 {
            let t = da / (da - db);
            out.push(a + (b - a) * t);
        }
    }
    out
}

/// Subtract a convex spherical "hole cone" from a polygon, returning the
/// pieces of `poly` OUTSIDE the cone. The cone is the convex region whose
/// facet half-spaces are `(point_on_facet, inward_normal)` (a point is INSIDE
/// the cone iff `(p - point).dot(inward_normal) >= 0` for every facet). The
/// convex-region difference is the disjoint union, over each facet k, of
/// `poly` clipped to {inside facets 0..k-1} AND {outside facet k}; every new
/// cut edge lies ON a facet plane (a rim chord), so the result seams watertight
/// against the partner face that shares the same rim polyline (dossier 69).
fn subtract_cone(poly: &[Vec3], facets: &[(Vec3, Vec3)]) -> Vec<Vec<Vec3>> {
    let mut pieces: Vec<Vec<Vec3>> = Vec::new();
    // "inside all facets" running region (start = whole poly).
    let mut inside_prefix = poly.to_vec();
    for &(q, nin) in facets {
        if inside_prefix.len() < 3 {
            break;
        }
        // Piece = inside_prefix clipped to OUTSIDE this facet (sign -1 keeps
        // (p-q).dot(nin) <= 0). Watertight: the cut edge lies on the facet.
        let outside = clip_half_space(&inside_prefix, q, nin, -1.0);
        if outside.len() >= 3 {
            pieces.push(outside);
        }
        // Continue with the inside half for the next facet's difference.
        inside_prefix = clip_half_space(&inside_prefix, q, nin, 1.0);
    }
    pieces
}

/// Order a triangle's vertices so its geometric normal points along
/// `outward`.
fn orient(tri: [Vec3; 3], outward: Vec3) -> [Vec3; 3] {
    let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
    if n.dot(outward) < 0.0 {
        [tri[0], tri[2], tri[1]]
    } else {
        tri
    }
}

/// Order a rim ring's points by angle (via `angle`) and report whether they
/// close a full turn. Duplicate / shared seam points are removed; an OPEN arc
/// is rotated to start just after its largest angular void so the ribbon never
/// bridges the gap. Circular rims are monotonic in angle, which the conforming
/// band/torus paths guarantee before calling this.
fn order_ring(pts: Vec<Vec3>, angle: &dyn Fn(Vec3) -> f64) -> (Vec<Vec3>, bool) {
    let tau = core::f64::consts::TAU;
    let mut a: Vec<(f64, Vec3)> = pts.into_iter().map(|p| (angle(p), p)).collect();
    a.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
    a.dedup_by(|x, y| (x.1 - y.1).norm() < 1e-7);
    if a.len() >= 2 && (a[0].1 - a[a.len() - 1].1).norm() < 1e-7 {
        a.pop();
    }
    let n = a.len();
    if n < 2 {
        return (a.into_iter().map(|p| p.1).collect(), false);
    }
    let mut max_gap = 0.0f64;
    let mut gap_at = n - 1;
    for i in 0..n {
        let g = if i + 1 < n {
            a[i + 1].0 - a[i].0
        } else {
            a[0].0 + tau - a[i].0
        };
        if g > max_gap {
            max_gap = g;
            gap_at = i;
        }
    }
    // A closed ring's largest gap is ~tau/n; an open arc's is its (large) void.
    let closed = max_gap < 4.0 * tau / n as f64;
    let ring: Vec<Vec3> = a.iter().map(|p| p.1).collect();
    if closed {
        (ring, true)
    } else {
        let start = (gap_at + 1) % n;
        ((0..n).map(|k| ring[(start + k) % n]).collect(), false)
    }
}

/// Triangulate the lateral strip between two boundary rings that wind the same
/// way around a common axis, using ONLY the given vertices (no new rim points --
/// that is what keeps a shared rim identical to the neighbouring face, so the
/// weld is watertight). For CLOSED rings the two are merged by ANGLE (advance
/// whichever ring's next vertex comes sooner), which tolerates unequal vertex
/// counts AND unequal start phases -- the latter is essential because a rim ring
/// (from the edge sampler) and an interior tube row (generated from u=0) do not
/// start at the same angle. For open arcs the rings are pre-rotated past their
/// void by `order_ring`, so an index-proportional walk suffices. Returns triangles
/// in the walk's NATURAL (consistent) winding; the caller passes them through
/// `orient_outward` (a stack of strips can be voted together so weak/skewed
/// tangent-rim triangles do not flip independently).
fn ribbon(
    lower: &[Vec3],
    upper: &[Vec3],
    closed: bool,
    angle: &dyn Fn(Vec3) -> f64,
) -> Vec<[Vec3; 3]> {
    let (m0, n0) = (lower.len(), upper.len());
    if m0 < 2 || n0 < 2 {
        return Vec::new();
    }
    // Build the strip with its NATURAL (consistent) winding, then orient the
    // WHOLE strip once by majority vote against `outward`. The walk produces a
    // consistently-wound strip, so a single global flip keeps it manifold-
    // consistent; a per-triangle `orient` would flip the skewed triangles a
    // sparse-to-dense merge makes near a TANGENT rim (where `outward` is a weak
    // discriminator) inconsistently, tearing the strip into boundary edges.
    let mut raw: Vec<[Vec3; 3]> = Vec::with_capacity(m0 + n0);
    if closed {
        let tau = core::f64::consts::TAU;
        let mut lo: Vec<(f64, Vec3)> =
            lower.iter().map(|&p| (angle(p).rem_euclid(tau), p)).collect();
        let mut up: Vec<(f64, Vec3)> =
            upper.iter().map(|&p| (angle(p).rem_euclid(tau), p)).collect();
        lo.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        up.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let (m, n) = (lo.len(), up.len());
        let la = |k: usize| lo[k % m].0 + tau * ((k / m) as f64);
        let ua = |k: usize| up[k % n].0 + tau * ((k / n) as f64);
        let (mut i, mut j) = (0usize, 0usize);
        while i < m || j < n {
            let advance_lower = if i >= m {
                false
            } else if j >= n {
                true
            } else {
                la(i + 1) <= ua(j + 1)
            };
            if advance_lower {
                raw.push([lo[i % m].1, lo[(i + 1) % m].1, up[j % n].1]);
                i += 1;
            } else {
                raw.push([lo[i % m].1, up[(j + 1) % n].1, up[j % n].1]);
                j += 1;
            }
        }
    } else {
        let (m, n) = (m0, n0);
        let (steps_l, steps_u) = (m - 1, n - 1);
        let (mut i, mut j) = (0usize, 0usize);
        while i < steps_l || j < steps_u {
            let advance_lower = if i >= steps_l {
                false
            } else if j >= steps_u {
                true
            } else {
                (i as f64 / steps_l as f64) <= (j as f64 / steps_u as f64)
            };
            if advance_lower {
                raw.push([lower[i], lower[i + 1], upper[j.min(n - 1)]]);
                i += 1;
            } else {
                raw.push([lower[i.min(m - 1)], upper[j + 1], upper[j]]);
                j += 1;
            }
        }
    }
    raw
}

/// Orient a consistently-wound triangle batch outward by a single majority vote
/// (sum of area-weighted geometric-normal . outward). Flipping the WHOLE batch
/// (vs per-triangle) keeps a manifold strip consistent even where `outward` is a
/// weak discriminator (a tangent rim) or triangles are skewed (a sparse-to-dense
/// ribbon): the reliable large triangles carry the vote. The caller must pass a
/// batch that is ALREADY consistently wound (one ribbon, or a stack of ribbons
/// built with the same walk convention -- e.g. a whole torus tube).
fn orient_outward(raw: Vec<[Vec3; 3]>, outward: &dyn Fn(Vec3) -> Vec3) -> Vec<[Vec3; 3]> {
    let vote: f64 = raw
        .iter()
        .map(|t| {
            let n = (t[1] - t[0]).cross(t[2] - t[0]);
            let ctr = (t[0] + t[1] + t[2]) * (1.0 / 3.0);
            n.dot(outward(ctr))
        })
        .sum();
    if vote < 0.0 {
        raw.into_iter().map(|t| [t[0], t[2], t[1]]).collect()
    } else {
        raw
    }
}

/// Ear-clip a planar 3D polygon (in the plane of unit normal `nz`) into
/// triangles, returned as index triples into `poly`. Handles non-convex
/// (non-star-convex) simple polygons; orientation of the output triangles
/// is left to the caller's `orient`.
fn earclip_3d(poly: &[Vec3], nz: Vec3) -> Vec<[usize; 3]> {
    let seed = if nz.x.abs() < 0.9 {
        Vec3::new(1.0, 0.0, 0.0)
    } else {
        Vec3::new(0.0, 1.0, 0.0)
    };
    let u = (seed - nz * seed.dot(nz))
        .try_normalize()
        .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
    let w = nz.cross(u);
    let p: Vec<[f64; 2]> = poly.iter().map(|&q| [q.dot(u), q.dot(w)]).collect();
    earclip_2d(&p)
}

/// Ear clipping with an EPS-tolerant containment test: a bridge-spliced
/// polygon (hole cutting) carries DUPLICATE vertices lying exactly on
/// other edges, which a boundary-inclusive blocking test deadlocks on.
/// Points within eps of an ear's boundary do not block; near-zero-area
/// ears (the bridge passage itself) are clipped without emitting a
/// triangle. Returns empty on failure (the caller falls back).
fn earclip_2d_eps(p: &[[f64; 2]], eps: f64) -> Vec<[usize; 3]> {
    let n = p.len();
    if n < 3 {
        return Vec::new();
    }
    let cross = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let area2: f64 = (0..n)
        .map(|i| cross([0.0, 0.0], p[i], p[(i + 1) % n]))
        .sum();
    let ccw = area2 > 0.0;
    let strictly_in = |q: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        let (d1, d2, d3) = (cross(a, b, q), cross(b, c, q), cross(c, a, q));
        if ccw {
            d1 > eps && d2 > eps && d3 > eps
        } else {
            d1 < -eps && d2 < -eps && d3 < -eps
        }
    };
    let mut idx: Vec<usize> = (0..n).collect();
    let mut tris = Vec::new();
    let mut guard = 0usize;
    while idx.len() > 3 {
        guard += 1;
        if guard > n * n + 16 {
            return Vec::new();
        }
        let m = idx.len();
        let mut found = None;
        for i in 0..m {
            let (ia, ib, ic) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (a, b, c) = (p[ia], p[ib], p[ic]);
            let turn = cross(a, b, c);
            if (ccw && turn < -eps) || (!ccw && turn > eps) {
                continue; // reflex vertex: not an ear tip
            }
            let degenerate = turn.abs() <= eps;
            let mut clean = true;
            for &j in &idx {
                if j != ia && j != ib && j != ic && strictly_in(p[j], a, b, c) {
                    clean = false;
                    break;
                }
            }
            if clean {
                found = Some((i, degenerate, [ia, ib, ic]));
                break;
            }
        }
        let Some((i, degenerate, tri)) = found else {
            return Vec::new();
        };
        if !degenerate {
            tris.push(tri);
        }
        idx.remove(i);
    }
    let (a, b, c) = (p[idx[0]], p[idx[1]], p[idx[2]]);
    if cross(a, b, c).abs() > eps {
        tris.push([idx[0], idx[1], idx[2]]);
    }
    tris
}

fn earclip_2d(p: &[[f64; 2]]) -> Vec<[usize; 3]> {
    let n = p.len();
    if n < 3 {
        return Vec::new();
    }
    let cross = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let area2: f64 = (0..n)
        .map(|i| cross([0.0, 0.0], p[i], p[(i + 1) % n]))
        .sum();
    let ccw = area2 > 0.0;
    let in_tri = |q: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        let (d1, d2, d3) = (cross(a, b, q), cross(b, c, q), cross(c, a, q));
        let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
        let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
        !(neg && pos)
    };
    let mut idx: Vec<usize> = (0..n).collect();
    let mut tris = Vec::new();
    let mut guard = 0usize;
    while idx.len() > 3 {
        guard += 1;
        if guard > n * n + 16 {
            break; // degenerate / self-intersecting: SIGNED-FAN the rest below
        }
        let m = idx.len();
        let mut found = None;
        for i in 0..m {
            let (ia, ib, ic) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (a, b, c) = (p[ia], p[ib], p[ic]);
            let turn = cross(a, b, c);
            // Reflex vertex (wrong turn for the winding) is not an ear tip.
            if (ccw && turn <= 0.0) || (!ccw && turn >= 0.0) {
                continue;
            }
            let mut clean = true;
            for &j in &idx {
                if j != ia && j != ib && j != ic && in_tri(p[j], a, b, c) {
                    clean = false;
                    break;
                }
            }
            if clean {
                found = Some(i);
                break;
            }
        }
        match found {
            Some(i) => {
                let m = idx.len();
                tris.push([idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]]);
                idx.remove(i);
            }
            None => break, // no clean ear: SIGNED-FAN the rest below
        }
    }
    if idx.len() == 3 {
        tris.push([idx[0], idx[1], idx[2]]);
    } else if idx.len() > 3 {
        // No clean ear remained (a tolerance-scale imprint leaves a
        // vertex 1e-7 from a corner, and that twin sits ON every
        // candidate ear's edge, so in_tri vetoes them all; the old
        // silent partial output DROPPED the remainder's area: the
        // oracle-trial-15219 mesh wrong-positive, a 6-gon emitting 2
        // triangles). Finish with a SIGNED FAN from the first
        // remaining vertex: by the shoelace identity a fan from any
        // vertex reproduces a simple polygon's signed measure
        // EXACTLY, concave or degenerate, so mesh volume, flux, and
        // winding consumers are exact; only unsigned raster coverage
        // of pathological remainders is approximate.
        for i in 1..idx.len() - 1 {
            tris.push([idx[0], idx[i], idx[i + 1]]);
        }
    }
    tris
}

#[cfg(test)]
mod tests {
    use crate::Body;
    use keel_geom::surface::Frame3;
    use keel_math::vec::Vec3;

    #[test]
    fn facets_refine_to_tolerance() {
        // Item 94: body-level facet output; a tighter chord tolerance
        // yields more triangles and a closer volume on a sphere.
        let mut b = Body::new();
        b.sphere(
            Frame3::from_z(Vec3::ZERO, Vec3::new(0., 0., 1.)).unwrap(),
            1.0,
        )
        .unwrap();
        let coarse = b.facets(None);
        let fine = b.facets(Some(2e-4));
        assert!(!coarse.is_empty(), "default facets");
        assert!(
            fine.len() > coarse.len(),
            "tolerance must refine ({} vs {})",
            fine.len(),
            coarse.len()
        );
        let vol: f64 = fine.iter().map(|t| t[0].dot(t[1].cross(t[2])) / 6.0).sum();
        let want = 4.0 / 3.0 * core::f64::consts::PI;
        assert!(
            (vol - want).abs() < 0.01 * want,
            "fine facet volume {vol} != ~{want}"
        );
    }
}
