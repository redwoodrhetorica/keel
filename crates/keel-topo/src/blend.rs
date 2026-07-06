//! Edge blend / fillet surface generation (parity items 47-61), the
//! geometry stage of research file 40. This module implements the
//! centerpiece procedure for the highest-value rung of the exact-analytic
//! ladder: a constant-radius rolling-ball fillet on a CONVEX edge between
//! two PLANAR faces, whose spine is a line and whose blend surface is an
//! exact native cylinder.
//!
//! File 40 §1.2 (the single most important procedural fact):
//!   spine = SSI( offset(S_a, r), offset(S_b, r) ).
//! For two planes, each offset is a parallel plane and their intersection
//! is a straight line parallel to the sharp edge; the envelope of equal
//! spheres of radius r centred on that line is a cylinder of radius r
//! about it (§1.4 Case A). The two spring curves are the feet of the
//! perpendiculars from the spine onto each plane (§1.3) -- the spine
//! translated by +r*n -- and the cylinder is tangent to each support
//! plane along its spring line (G1 by construction).
//!
//! This file delivers and certifies that geometry. The trim-and-stitch
//! local operation that inserts the blend face into the body (file 40
//! §3) is the next stage; circle-spine tori, cyclides, and NURBS canals
//! (the higher rungs) are follow-ups.

use crate::Body;
use crate::body::TopoError;
use crate::entity::{EdgeKey, FaceKey, FinKey, SurfaceGeom};
use keel_geom::curve::{Curve3, Line3};
use keel_geom::surface::{Cylinder3, Frame3, Surface3};
use keel_math::vec::Vec3;

/// The analytic data of a constant-radius rolling-ball fillet on a
/// plane-plane edge: the spine line (ball-centre locus), the two spring
/// lines (tangency loci on each support plane), and the exact cylinder
/// blend surface (axis = spine, radius = r).
#[derive(Clone, Debug)]
pub struct EdgeBlend {
    /// Locus of the rolling-ball centre (the cylinder axis).
    pub spine: Line3,
    /// Tangency line on the first support plane.
    pub spring_a: Line3,
    /// Tangency line on the second support plane.
    pub spring_b: Line3,
    /// The exact blend surface: a cylinder of radius `r` about the spine.
    pub surface: Cylinder3,
}

impl Body {
    /// Is `edge` convex (the material occupies the small dihedral) or
    /// concave/reentrant? Probes the generalized winding number just off
    /// the edge along the in-face bisector (the direction into both
    /// faces' interiors): inside the material means convex. Returns None
    /// if the edge is not a clean two-face manifold edge.
    pub(crate) fn edge_is_convex(&self, edge: EdgeKey) -> Option<bool> {
        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return None;
        }
        let (va, vb) = self.edges.get(edge)?.bounds;
        let pa = self.vertices.get(va)?.point;
        let pb = self.vertices.get(vb)?.point;
        // The probe point must lie ON the edge with a correct in-edge tangent.
        // For a straight edge the chord midpoint and chord direction serve. For
        // a CIRCLE-arc edge (a cap rim or a boss bore) the chord midpoint is NOT
        // on the curve (for a half-bore arc it is the axis centre, deep inside),
        // and `curve_point(0.5)` walks the FULL circle (the arc is only a
        // sub-range), so compute the ON-ARC midpoint from the circle geometry:
        // the point at the bisecting angle between the two endpoints on the SHORT
        // arc, with the tangent perpendicular to its radius.
        let curve3 = self
            .edges
            .get(edge)
            .and_then(|e| e.curve)
            .and_then(|(ck, _)| self.curves.get(ck).cloned());
        let (m, t) = match &curve3 {
            Some(Curve3::Circle(ci)) => {
                let axn = ci.x_axis.cross(ci.y_axis).try_normalize()?;
                let radial = |p: Vec3| {
                    let w = p - ci.center;
                    w - axn * w.dot(axn)
                };
                let (ra, rb) = (radial(pa), radial(pb));
                // Bisector of the two radii (short arc). If pa==pb (closed) or
                // antipodal, fall back to ra rotated, else the normalized sum.
                let bis_r = (ra + rb).try_normalize().or_else(|| {
                    // Antipodal/closed: use a vector perpendicular to ra in-plane.
                    axn.cross(ra).try_normalize()
                })?;
                let mm = ci.center + bis_r * ci.radius;
                let tt = axn.cross(bis_r).try_normalize()?;
                (mm, tt)
            }
            _ => ((pa + pb) * 0.5, (pb - pa).try_normalize()?),
        };
        // Probe radius for the dihedral measurement: a hair off the edge, small
        // enough to stay in the local wedge, scaled to the arc radius for a
        // circle edge so a sphere of samples clears any nearby feature evenly.
        let eps = match &curve3 {
            Some(Curve3::Circle(ci)) => (ci.radius * 0.04).clamp(1e-3, 0.5),
            _ => (pb - pa).norm().clamp(1e-2, 1.0) * 0.03,
        };
        // Convexity by a direct GWN dihedral measurement: sample the generalized
        // winding number on a small circle in the plane PERPENDICULAR to the edge
        // tangent at m. The fraction of that circle inside the solid is the
        // interior dihedral angle / 2pi. Convex => interior wedge < 180 deg (less
        // than half inside); concave/reentrant => > 180 deg (more than half). This
        // uses only m, the edge tangent, and the exact GWN -- NO in-face
        // direction, NO face centroid (an annular plate-top mis-locates it over
        // the bore: the old boss-seam bug), NO winding-convention or
        // single-representative-normal assumption (a cylinder's normal varies
        // around it). Robust on planar AND curved supports, convex AND concave.
        let (e1, e2) = {
            // Any two unit vectors spanning the plane perpendicular to t.
            let a = if t.x.abs() < 0.9 {
                Vec3::new(1.0, 0.0, 0.0)
            } else {
                Vec3::new(0.0, 1.0, 0.0)
            };
            let e1 = (a - t * a.dot(t)).try_normalize()?;
            (e1, t.cross(e1))
        };
        const N: usize = 24;
        let mut inside = 0usize;
        for i in 0..N {
            let th = core::f64::consts::TAU * (i as f64 + 0.5) / N as f64;
            let p = m + (e1 * th.cos() + e2 * th.sin()) * eps;
            if self.generalized_winding_number(p) > 0.5 {
                inside += 1;
            }
        }
        if std::env::var("KEEL_CVX_DEBUG").is_ok() {
            eprintln!("  cvx m={m:?} inside={inside}/{N} eps={eps}");
        }
        // Strictly less than half inside => convex. (Exactly half is a flat edge;
        // treat the boundary as convex for the round/fillet dispatch.)
        Some(inside * 2 <= N)
    }

    /// Generate the exact-cylinder blend surface for a convex `edge`
    /// between two planar faces, rolling a ball of `radius` r (file 40
    /// rung 1). Returns the spine, both spring lines, and the cylinder.
    /// Errors if the edge is not bounded by exactly two planar faces or
    /// the configuration is degenerate (parallel planes / r <= 0).
    ///
    /// This is the geometry stage only; it does not yet modify the body
    /// (the trim-and-stitch insertion is file 40 §3, a follow-up).
    pub fn blend_cylinder_for_edge(
        &self,
        edge: EdgeKey,
        radius: f64,
    ) -> Result<EdgeBlend, TopoError> {
        if !(radius.is_finite() && radius > 0.0) {
            return Err(TopoError::Precondition("blend: radius must be positive"));
        }
        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return Err(TopoError::Precondition("blend: edge needs two faces"));
        }
        // Both supports must be planar (rung 1).
        for &f in &faces {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition(
                    "blend: non-planar support (follow-up)",
                ));
            }
        }
        // Outward normals and a point on each support plane.
        let n1 = self
            .face_outward_normal(faces[0])
            .ok_or(TopoError::Precondition("blend: face normal"))?;
        let n2 = self
            .face_outward_normal(faces[1])
            .ok_or(TopoError::Precondition("blend: face normal"))?;
        let p1 = self
            .face_outer_loop_points(faces[0])
            .first()
            .copied()
            .ok_or(TopoError::Precondition("blend: face point"))?;
        let p2 = self
            .face_outer_loop_points(faces[1])
            .first()
            .copied()
            .ok_or(TopoError::Precondition("blend: face point"))?;

        // Offset each support plane by r: toward the material for a
        // convex edge ({n.x = n.p - r}, the ball sits in the material), or
        // away from it for a concave/reentrant edge (the ball fills the
        // notch). The spine is the intersection line of the two offsets.
        let convex = self
            .edge_is_convex(edge)
            .ok_or(TopoError::Precondition("blend: cannot determine convexity"))?;
        let off = if convex { -radius } else { radius };
        let d1 = n1.dot(p1) + off;
        let d2 = n2.dot(p2) + off;
        let dir = n1
            .cross(n2)
            .try_normalize()
            .ok_or(TopoError::Precondition("blend: parallel supports"))?;
        // Point on both offset planes nearest the origin (two-plane
        // intersection; n1, n2 unit so denom = 1 - cos^2 = sin^2).
        let c = n1.dot(n2);
        let denom = 1.0 - c * c;
        if denom.abs() < 1e-12 {
            return Err(TopoError::Precondition("blend: parallel supports"));
        }
        let spine_pt = (n1 * ((d1 - d2 * c) / denom)) + (n2 * ((d2 - d1 * c) / denom));
        let spine = Line3::new(spine_pt, dir)
            .map_err(|_| TopoError::Precondition("blend: degenerate spine"))?;

        // Spring lines: feet of perpendiculars from the spine onto each
        // support plane (the spine translated by +r toward the face).
        let foot = |p_plane: Vec3, n: Vec3| spine_pt - n * ((spine_pt - p_plane).dot(n));
        let spring_a = Line3::new(foot(p1, n1), dir)
            .map_err(|_| TopoError::Precondition("blend: degenerate spring"))?;
        let spring_b = Line3::new(foot(p2, n2), dir)
            .map_err(|_| TopoError::Precondition("blend: degenerate spring"))?;

        // Blend surface: cylinder of radius r about the spine. Its frame
        // x-axis points at the first spring line so the kept quarter is
        // unambiguous; z = spine direction.
        let fx = (foot(p1, n1) - spine_pt)
            .try_normalize()
            .ok_or(TopoError::Precondition("blend: degenerate frame"))?;
        let frame = Frame3 {
            origin: spine_pt,
            x: fx,
            y: dir.cross(fx),
            z: dir,
        };
        let surface = Cylinder3::new(frame, radius)
            .map_err(|_| TopoError::Precondition("blend: bad cylinder"))?;

        Ok(EdgeBlend {
            spine,
            spring_a,
            spring_b,
            surface,
        })
    }
}

/// The analytic data of a constant-radius fillet whose spine is a circle
/// (file 40 Case B): the spine circle, the two spring circles on the
/// supports, and the exact torus blend surface.
#[derive(Clone, Debug)]
pub struct EdgeBlendTorus {
    /// The ball-centre locus (a circle coaxial with the supports).
    pub spine: keel_geom::curve::Circle3,
    /// Tangency circle on the planar support.
    pub spring_plane: keel_geom::curve::Circle3,
    /// Tangency circle on the cylindrical support.
    pub spring_cyl: keel_geom::curve::Circle3,
    /// The exact blend surface: torus (major = spine radius, minor = r).
    pub surface: keel_geom::surface::Torus3,
    /// `true` when the planar support is an ANNULUS whose rim is an INNER hole
    /// (a plate that overruns the cylinder): the boss rim AND the bored-hole
    /// lip. `false` for a simple disc cap bounded BY the cylinder (the peg-top
    /// cap-end). Drives the trim-and-stitch surgery: an annulus needs the
    /// inverted mekr loop roles and two-arc rim normalization; a disc cap does
    /// not. When `annulus`, `major = r_cyl + r` (the ball centre sits OUTSIDE
    /// the cylinder); otherwise `major = r_cyl - r` (the ball rolls in the
    /// material INSIDE the cylinder, needing `r_cyl > 2r`).
    pub annulus: bool,
    /// `true` for a CONVEX rim where the fillet REMOVES material and the tube
    /// centre sits on the MATERIAL side of the plane (the peg-top cap-end and
    /// the bored-hole lip); `false` for the CONCAVE boss rim where the fillet
    /// ADDS material into the reentrant void and the tube centre sits on the
    /// outward-normal side. Sets the axial offset sign and the blend face's
    /// surface sense. The bore lip is the third combination: `annulus && convex`.
    pub convex: bool,
}

/// The analytic data of a constant-setback CHAMFER on a plane-cylinder cap rim:
/// the two spring circles on the supports and the exact cone-frustum cut
/// surface. The chamfer dual of [`EdgeBlendTorus`]; the cap-rim trim-and-stitch
/// surgery is shared (`cap_rim_annulus_surgery`), only the surface differs.
#[derive(Clone, Debug)]
pub struct EdgeBlendCone {
    /// Tangency circle on the planar support (radius = `r_cyl +/- d`).
    pub spring_plane: keel_geom::curve::Circle3,
    /// Tangency circle on the cylindrical support (radius = `r_cyl`).
    pub spring_cyl: keel_geom::curve::Circle3,
    /// The exact blend surface: a cone frustum between the two spring circles.
    pub surface: keel_geom::surface::Cone3,
    /// Planar support is an annulus (rim is an inner hole): boss or bore.
    pub annulus: bool,
    /// Convex rim (chamfer removes material): peg-top or bore lip.
    pub convex: bool,
}

/// Shared classification of a plane-meets-cylinder cap rim, independent of the
/// blend surface (torus fillet or cone chamfer). Identifies the supports,
/// requires the plane perpendicular to the cylinder axis, and runs the two GWN
/// probes that place the rim in the three-case taxonomy (see [`EdgeBlendTorus`]).
pub(crate) struct CapRimGeom {
    pub axis: Vec3,
    pub axis_o: Vec3,
    pub r_cyl: f64,
    /// Plane height along the axis.
    pub hp: f64,
    /// `np . axis`: +1 if the plane faces +axis, -1 if -axis.
    pub sgn: f64,
    /// Cylinder frame radial axes (the blend circles' x/y).
    pub ex: Vec3,
    pub ey: Vec3,
    /// Planar support overruns the cylinder (rim is an inner hole): boss or bore.
    pub annulus: bool,
    /// Convex corner (blend removes material): peg-top or bore lip.
    pub convex: bool,
}

impl Body {
    /// Classify a plane-cylinder cap rim `edge` for either blend family. `span`
    /// is the characteristic feature size (fillet radius or chamfer setback);
    /// it scales the GWN probe offsets only. Errors if the edge is not a
    /// perpendicular plane-cylinder rim.
    fn cap_rim_geometry(&self, edge: EdgeKey, span: f64) -> Result<CapRimGeom, TopoError> {
        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return Err(TopoError::Precondition("blend: edge needs two faces"));
        }
        // Identify the planar and the cylindrical support.
        let mut plane_face = None;
        let mut cyl = None;
        for &f in &faces {
            match self.face_surface_geom(f) {
                Some(SurfaceGeom::Analytic(Surface3::Plane(_))) => plane_face = Some(f),
                Some(SurfaceGeom::Analytic(Surface3::Cylinder(c))) => cyl = Some(c),
                _ => {}
            }
        }
        let (plane_face, cyl) = match (plane_face, cyl) {
            (Some(p), Some(c)) => (p, c),
            _ => {
                return Err(TopoError::Precondition(
                    "blend: cap rim needs a plane and a cylinder support",
                ));
            }
        };
        let (axis, axis_o, r_cyl) = (cyl.frame.z, cyl.frame.origin, cyl.radius);
        let np = self
            .face_outward_normal(plane_face)
            .ok_or(TopoError::Precondition("blend: cap rim plane normal"))?;
        // Cap case: the plane must be perpendicular to the cylinder axis.
        if np.cross(axis).norm() > 1e-7 {
            return Err(TopoError::Precondition(
                "blend: non-perpendicular plane-cylinder (cyclide, follow-up)",
            ));
        }
        let pp = self
            .face_outer_loop_points(plane_face)
            .first()
            .copied()
            .ok_or(TopoError::Precondition("blend: cap rim plane point"))?;
        let hp = (pp - axis_o).dot(axis); // plane height along the axis
        let sgn = np.dot(axis); // +1 cap faces +axis, -1 faces -axis
        let (ex, ey) = (cyl.frame.x, cyl.frame.y);
        // A plane-meets-cylinder rim is ONE of three configurations, set by two
        // INDEPENDENT geometric facts that the old single `concave` bool wrongly
        // conflated (the bug that DECLINED the bored-hole lip, the third case):
        //
        //   * `annulus` -- does the planar support OVERRUN the cylinder, so the
        //     rim is an INNER hole? TRUE for the boss rim (plate pierced by a
        //     rising cylinder) AND the bored-hole lip (plate pierced by a bore);
        //     FALSE for the peg-top cap-end (a disc bounded BY the cylinder).
        //     Probe the GWN just OUTSIDE the cylinder, on the MATERIAL side of
        //     the plane (opposite np): MATERIAL => the plate overruns => annulus.
        //   * `convex` -- does the blend REMOVE material (the corner is a sharp
        //     CONVEX lip) or ADD it (a reentrant CONCAVE valley)? TRUE for the
        //     peg-top AND the bored-hole lip; FALSE for the boss. Probe the GWN
        //     just INSIDE the cylinder, on the OUTWARD-normal (np) side of the
        //     plane: MATERIAL there => a solid rises on the void side => concave
        //     boss; VOID => the cylinder bounds empty space => convex.
        //
        // The surgery forks on `annulus`; the axial offset sign and surface sense
        // fork on `convex`. Two GWN probes, not the centroid-based edge_is_convex
        // (which mis-locates the in-plane direction over an annular plate's bore).
        let (sv0, sv1) = self.edges.get(edge).ok_or(TopoError::StaleKey)?.bounds;
        let radial_out = {
            let at = |vk: crate::entity::VertexKey| {
                self.vertices.get(vk).and_then(|x| {
                    let w = x.point - axis_o;
                    (w - axis * w.dot(axis)).try_normalize()
                })
            };
            at(sv0).or_else(|| at(sv1))
        };
        let annulus = if let Some(rad) = radial_out {
            let eps = (span * 0.25).min(r_cyl * 0.05).max(1e-4);
            let probe = axis_o + axis * hp + rad * (r_cyl + eps) - np * eps;
            self.generalized_winding_number(probe) > 0.5
        } else {
            false
        };
        // Topological refinement of the GWN verdict: the probe sees material
        // just beyond the bore even when the planar support is a FULL DISC whose
        // rim is its OUTER boundary -- a blind-hole FLOOR, where solid lies below
        // AND outside the floor disc, yet the disc itself does NOT overrun the
        // cylinder. annulus_surgery requires the rim to be an INNER loop of the
        // cap (it relocates the bore hole into the spring band); a disc cap whose
        // rim is its OUTER loop must take the disc-cap surgery instead. So an
        // annulus claim only stands if the rim edge actually sits on an INNER
        // loop of the planar support; otherwise it is a disc cap. (Default to the
        // GWN verdict when the loop role is indeterminate, preserving prior behavior.)
        let annulus = annulus
            && self
                .face_loop_with_edge(plane_face, edge)
                .and_then(|lk| self.loops.get(lk))
                .map(|l| l.kind == crate::entity::LoopKind::Inner)
                .unwrap_or(true);
        // Convex (remove material) vs concave (boss, add material): probe inside
        // the cylinder on the np side of the plane. Material => reentrant boss.
        let convex = if let Some(rad) = radial_out {
            let eps_r = (r_cyl * 0.05).max(1e-4).min(r_cyl * 0.5);
            let eps_h = (span * 0.25).max(1e-4);
            let probe = axis_o + axis * hp + np * eps_h + rad * (r_cyl - eps_r);
            self.generalized_winding_number(probe) <= 0.5
        } else {
            true
        };
        Ok(CapRimGeom {
            axis,
            axis_o,
            r_cyl,
            hp,
            sgn,
            ex,
            ey,
            annulus,
            convex,
        })
    }

    /// Generate the exact-torus blend for a convex `edge` where a PLANAR
    /// face meets a CYLINDRICAL face perpendicular to its axis (a cap rim;
    /// file 40 Case B / rung 2). The spine is the circle where the two
    /// offset surfaces (offset plane, coaxial offset cylinder) intersect,
    /// and the rolling-ball envelope of that circle is a torus of minor
    /// radius r. Requires R > 2r (Torus3 needs major = R - r > minor = r).
    ///
    /// Geometry stage only (mirrors blend_cylinder_for_edge); the torus
    /// trim-and-stitch surgery and the general (non-perpendicular) plane-
    /// cylinder cyclide case are follow-ups.
    pub fn blend_torus_for_edge(
        &self,
        edge: EdgeKey,
        radius: f64,
    ) -> Result<EdgeBlendTorus, TopoError> {
        use keel_geom::curve::Circle3;
        use keel_geom::surface::Torus3;
        if !(radius.is_finite() && radius > 0.0) {
            return Err(TopoError::Precondition("blend: radius must be positive"));
        }
        let CapRimGeom {
            axis,
            axis_o,
            r_cyl,
            hp,
            sgn,
            ex,
            ey,
            annulus,
            convex,
            ..
        } = self.cap_rim_geometry(edge, radius)?;
        // The disc-cap (inward) torus needs major = r_cyl - r > minor = r, i.e.
        // r_cyl > 2r. The annulus (outward) torus has major = r_cyl + r > r
        // always, so the guard is disc-cap-only.
        if !annulus && r_cyl <= 2.0 * radius {
            return Err(TopoError::Precondition(
                "blend_torus: radius too large for cylinder (needs R > 2r)",
            ));
        }
        // Axial offset toward the rolling-ball centre: a CONVEX corner rolls the
        // ball on the MATERIAL side of the plane (tube centre along -sgn*axis); a
        // CONCAVE boss rolls it in the void on the outward-normal side (tube
        // centre along +sgn*axis). Radial side: an ANNULUS support puts the ball
        // OUTSIDE the cylinder (major = r_cyl + r); a disc cap, INSIDE.
        let h_off = if convex {
            hp - sgn * radius
        } else {
            hp + sgn * radius
        };
        let major = if annulus {
            r_cyl + radius
        } else {
            r_cyl - radius
        };
        let centre = axis_o + axis * h_off;

        let spine = Circle3::new(centre, ex, ey, major)
            .map_err(|_| TopoError::Precondition("blend_torus: bad spine"))?;
        let spring_plane = Circle3::new(axis_o + axis * hp, ex, ey, major)
            .map_err(|_| TopoError::Precondition("blend_torus: bad plane spring"))?;
        let spring_cyl = Circle3::new(centre, ex, ey, r_cyl)
            .map_err(|_| TopoError::Precondition("blend_torus: bad cyl spring"))?;
        let frame = Frame3 {
            origin: centre,
            x: ex,
            y: ey,
            z: axis,
        };
        let surface = Torus3::new(frame, major, radius)
            .map_err(|_| TopoError::Precondition("blend_torus: bad torus"))?;
        Ok(EdgeBlendTorus {
            spine,
            spring_plane,
            spring_cyl,
            surface,
            annulus,
            convex,
        })
    }

    /// Generate the exact cone-frustum CHAMFER blend for `edge` where a PLANAR
    /// face meets a CYLINDRICAL face perpendicular to its axis (a cap rim). The
    /// cut surface is the cone through the two spring circles: radius `r_cyl` on
    /// the cylinder at the setback height, radius `r_cyl +/- d` on the plane at
    /// the rim height. `distance` is the setback on each support. The chamfer
    /// dual of [`blend_torus_for_edge`]; the three-case classification is shared
    /// via [`Body::cap_rim_geometry`] and a cone needs no `R > 2r` guard.
    pub fn blend_chamfer_cone_for_edge(
        &self,
        edge: EdgeKey,
        distance: f64,
    ) -> Result<EdgeBlendCone, TopoError> {
        use keel_geom::curve::Circle3;
        use keel_geom::surface::Cone3;
        if !(distance.is_finite() && distance > 0.0) {
            return Err(TopoError::Precondition("blend: setback must be positive"));
        }
        let CapRimGeom {
            axis,
            axis_o,
            r_cyl,
            hp,
            sgn,
            ex,
            ey,
            annulus,
            convex,
            ..
        } = self.cap_rim_geometry(edge, distance)?;
        // Plane spring radius: r_cyl + d (annulus) or r_cyl - d (disc cap). A
        // disc cap needs r_cyl > d to keep the plane spring radius positive.
        if !annulus && r_cyl <= distance {
            return Err(TopoError::Precondition(
                "blend_cone: setback too large for cylinder (needs R > d)",
            ));
        }
        let major = if annulus {
            r_cyl + distance
        } else {
            r_cyl - distance
        };
        // The cylinder spring sits a setback DOWN the material side for a convex
        // corner, UP the void side for a concave boss.
        let h_cyl = if convex {
            hp - sgn * distance
        } else {
            hp + sgn * distance
        };
        let dv = hp - h_cyl; // axial gap from the cyl spring to the plane spring
        let dr = major - r_cyl; // radial growth across that gap
        if dv.abs() < 1e-12 {
            return Err(TopoError::Precondition("blend_cone: degenerate setback"));
        }
        // Cone anchored at the cyl spring (radius r_cyl at v = 0), growing by
        // tan(half_angle) = dr/dv per unit axial height to reach `major` at the
        // plane (a 45-degree frustum for an equal setback).
        let half_angle = (dr / dv).atan();
        let origin = axis_o + axis * h_cyl;
        let frame = Frame3 {
            origin,
            x: ex,
            y: ey,
            z: axis,
        };
        let surface = Cone3::new(frame, r_cyl, half_angle)
            .map_err(|_| TopoError::Precondition("blend_cone: bad cone"))?;
        let spring_plane = Circle3::new(axis_o + axis * hp, ex, ey, major)
            .map_err(|_| TopoError::Precondition("blend_cone: bad plane spring"))?;
        let spring_cyl = Circle3::new(origin, ex, ey, r_cyl)
            .map_err(|_| TopoError::Precondition("blend_cone: bad cyl spring"))?;
        Ok(EdgeBlendCone {
            spring_plane,
            spring_cyl,
            surface,
            annulus,
            convex,
        })
    }

    /// All faces incident to a vertex (a face whose outer loop ends a fin
    /// at `v`).
    pub(crate) fn faces_at_vertex(&self, v: crate::entity::VertexKey) -> Vec<crate::entity::FaceKey> {
        let mut out = Vec::new();
        for (fk, f) in self.faces.iter() {
            'face: for &lk in &f.loops {
                let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                    continue;
                };
                let mut cur = entry;
                loop {
                    if self.fin_end_vertex(cur) == Some(v) {
                        out.push(fk);
                        break 'face;
                    }
                    let Some(next) = self.fins.get(cur).map(|x| x.next) else {
                        break;
                    };
                    cur = next;
                    if cur == entry {
                        break;
                    }
                }
            }
        }
        out
    }

    /// The edge whose two bound vertices are exactly `{u, w}`, if any.
    pub(crate) fn edge_between(
        &self,
        u: crate::entity::VertexKey,
        w: crate::entity::VertexKey,
    ) -> Option<crate::entity::EdgeKey> {
        self.edges
            .iter()
            .find(|(_, e)| {
                let (a, b) = e.bounds;
                (a == u && b == w) || (a == w && b == u)
            })
            .map(|(k, _)| k)
    }

    /// The loop of `face` (outer OR an inner ring) that uses edge `e`, if any.
    fn face_loop_with_edge(
        &self,
        face: crate::entity::FaceKey,
        e: EdgeKey,
    ) -> Option<crate::entity::LoopKey> {
        let edge = self.edges.get(e)?;
        edge.radial.iter().find_map(|&rf| {
            let owner = self.fins.get(rf)?.owner;
            if self.loops.get(owner).map(|l| l.face) == Some(face) {
                Some(owner)
            } else {
                None
            }
        })
    }

    /// Does `face` use edge `e` in one of its loops?
    fn face_has_edge(&self, face: crate::entity::FaceKey, e: EdgeKey) -> bool {
        self.edges
            .get(e)
            .map(|edge| {
                edge.radial.iter().any(|&rf| {
                    self.fins
                        .get(rf)
                        .and_then(|x| self.loops.get(x.owner))
                        .map(|l| l.face)
                        == Some(face)
                })
            })
            .unwrap_or(false)
    }

    /// The boundary edge of `face` incident to vertex `v`, excluding
    /// `exclude` (used to find the cap-side edge other than the sharp edge).
    fn boundary_edge_at_vertex_excluding(
        &self,
        face: crate::entity::FaceKey,
        v: crate::entity::VertexKey,
        exclude: EdgeKey,
    ) -> Option<EdgeKey> {
        // Scan EVERY loop of the face, not only the outer one: a fillet on the
        // rim of a HOLE (the sharp edge lies on an inner loop of a boolean-
        // built support that carries a bore/window) has its cap edge on that
        // same inner loop, so an outer-loop-only scan spuriously reports "no
        // cap edge".
        let loops = self.faces.get(face).map(|f| f.loops.clone())?;
        for lp in loops {
            let Some(entry) = self.loops.get(lp).and_then(|l| l.fin) else {
                continue;
            };
            let mut cur = entry;
            loop {
                let Some(fin) = self.fins.get(cur) else { break };
                let e = fin.edge;
                if e != exclude
                    && let Some(edge) = self.edges.get(e)
                {
                    let (a, c) = edge.bounds;
                    if a == v || c == v {
                        return Some(e);
                    }
                }
                cur = fin.next;
                if cur == entry {
                    break;
                }
            }
        }
        None
    }

    /// Where an in-plane line (origin `o`, in-plane perpendicular `m`)
    /// crosses edge `e`'s segment, if it straddles it.
    fn line_crosses_edge(&self, e: EdgeKey, o: Vec3, m: Vec3) -> Option<Vec3> {
        let edge = self.edges.get(e)?;
        let (u0k, u1k) = edge.bounds;
        let u0 = self.vertices.get(u0k)?.point;
        let u1 = self.vertices.get(u1k)?.point;
        let s0 = (u0 - o).dot(m);
        let s1 = (u1 - o).dot(m);
        if (s0 > 0.0) != (s1 > 0.0) && (s0 - s1).abs() > 1e-12 {
            let t = s0 / (s0 - s1);
            Some(u0 + (u1 - u0) * t)
        } else {
            None
        }
    }

    /// Spring crossing on a support's CAP edge, ENDPOINT-INCLUSIVE: the same
    /// crossing as `line_crosses_edge` for an interior straddle, but also
    /// accepting the case where the spring meets the cap edge AT (within a
    /// length-scaled tolerance of) one of its endpoints. That endpoint case is
    /// the ADJACENT-BLEND 2-edge corner: a prior fillet on a corner-sharing
    /// edge already shortened this cap edge so the spring meets it exactly at
    /// the prior blend's tangent vertex (the two equal-radius springs coincide
    /// there). The strict straddle test in `line_crosses_edge` rejects that
    /// (the sign of the far endpoint's signed distance is ambiguous), so a
    /// general-position fillet succeeds at one such corner but DECLINES at its
    /// mirror twin (bottom vs top of a box), purely on a sign accident.
    ///
    /// For a CIRCLE-ARC cap edge (e.g. the end arc of a prior fillet that has
    /// become a model edge), the chord-based straddle test is geometrically
    /// wrong: the chord from u0 to u1 approximates the arc and may have the
    /// wrong sign relative to the spring plane even when the arc properly
    /// crosses it. The arc case uses the exact analytic spring-plane / circle
    /// intersection: solve A*cos(th) + B*sin(th) + D = 0 for the arc's
    /// angular range, returning the crossing point on the actual circle.
    ///
    /// Returns the crossing POINT (the endpoint's own coordinates in the
    /// endpoint case). The caller `split_edge`s there, which creates a fresh
    /// vertex coincident with the existing endpoint plus a zero-length stub;
    /// Phase 3's `kev`/`kef` dissolve then fuses the stub, leaving the exact
    /// 3-valent adjacent-blend (bicylinder-seam) corner -- the SAME topology
    /// the straddle path yields when it happens to succeed, and the one the
    /// curved-face `offset_body` (hollow) requires. (Contrast a vertex *reuse*,
    /// which collapses the corner to a degenerate 4-valent point that
    /// `offset_body` rejects.) `None` only when the spring genuinely overflows
    /// the cap edge past both endpoints (a real overflow decline).
    fn spring_crosses_cap_edge(&self, e: EdgeKey, o: Vec3, m: Vec3) -> Option<Vec3> {
        let edge = self.edges.get(e)?;
        let (u0k, u1k) = edge.bounds;
        let u0 = self.vertices.get(u0k)?.point;
        let u1 = self.vertices.get(u1k)?.point;

        // --- CIRCLE-ARC cap edge: prior fillet end-arc promoted to model edge. ---
        // A blend end arc is a quarter-circle (or slightly less after ridge
        // splits); the chord from u0 to u1 is a poor approximation and the
        // linear straddle test can return the wrong sign on both endpoints
        // even though the arc genuinely crosses the spring plane. Use the
        // exact arc-plane intersection instead.
        if let Some(Curve3::Circle(ci)) =
            edge.curve.and_then(|(ck, _)| self.curves.get(ck))
        {
            let ci = *ci;
            let tau = core::f64::consts::TAU;
            // Endpoint coincidence test (same logic as the straight case but
            // using the actual 3D distance from the spring plane, not a chord
            // approximation).
            let s0_dot = (u0 - o).dot(m);
            let s1_dot = (u1 - o).dot(m);
            let tol_arc = 1e-7 * (ci.radius + 1.0);
            if s0_dot.abs() <= tol_arc {
                return Some(u0);
            }
            if s1_dot.abs() <= tol_arc {
                return Some(u1);
            }
            // Spring plane: (p - o).m = 0, p on the circle =>
            //   A*cos(th) + B*sin(th) + D = 0
            // where A = r * x.m, B = r * y.m, D = (center-o).m.
            let a_c = ci.radius * ci.x_axis.dot(m);
            let b_c = ci.radius * ci.y_axis.dot(m);
            let d_c = (ci.center - o).dot(m);
            let r2 = a_c * a_c + b_c * b_c;
            if r2 < 1e-24 {
                // Spring direction is along the circle axis -- no crossing.
                return None;
            }
            let ratio = -d_c / r2.sqrt();
            if ratio.abs() > 1.0 + 1e-9 {
                // Spring plane misses the full circle.
                return None;
            }
            let ratio_clamped = ratio.clamp(-1.0, 1.0);
            // A*cos(th) + B*sin(th) = R*cos(th - phi) where phi = atan2(B, A):
            //   R*cos(th - phi) = -D => th = phi +/- acos(-D/R).
            // atan2(B, A) in Rust = b_c.atan2(a_c): cos(phi)=A/R, sin(phi)=B/R.
            let phi = b_c.atan2(a_c);
            let delta = ratio_clamped.acos();
            // Two candidates: th = phi +/- delta.
            // Signed arc span from u0 to u1 (|sweep| <= pi for blend arcs).
            let sweep = edge.arc_sweep.unwrap_or_else(|| {
                let s = (ci.project(u1) - ci.project(u0)).rem_euclid(tau);
                if s > core::f64::consts::PI { s - tau } else { s }
            });
            let th0 = ci.project(u0);
            for sign in [1.0_f64, -1.0_f64] {
                let th = phi + sign * delta;
                // Is th in the arc [th0, th0+sweep]?
                // Normalise (th - th0) into [0, tau) then check against |sweep|.
                let dth = (th - th0).rem_euclid(tau);
                let in_arc = if sweep >= 0.0 {
                    dth <= sweep + 1e-9
                } else {
                    // Negative sweep: arc goes CW, normalise against -sweep.
                    let dth_cw = (th0 - th).rem_euclid(tau);
                    dth_cw <= -sweep + 1e-9
                };
                if in_arc {
                    let pt = ci.point(th);
                    return Some(pt);
                }
            }
            return None;
        }

        // --- STRAIGHT cap edge: original linear straddle test. ---
        let s0 = (u0 - o).dot(m);
        let s1 = (u1 - o).dot(m);
        let len = (u1 - u0).norm().max(1e-12);
        let tol = 1e-7 * (len + 1.0);
        // Endpoint coincidence (the adjacent-blend corner): the spring passes
        // through an existing cap-edge endpoint. Return that endpoint POINT.
        if s0.abs() <= tol {
            return Some(u0);
        }
        if s1.abs() <= tol {
            return Some(u1);
        }
        // Ordinary interior straddle.
        if (s0 > 0.0) != (s1 > 0.0) {
            let t = s0 / (s0 - s1);
            return Some(u0 + (u1 - u0) * t);
        }
        None
    }

    /// The shared blend CAP-SPLIT skeleton (surgery parameterization,
    /// first extraction): split `cap` between the fins ending at the
    /// two given vertices, copy the support surface onto the new
    /// piece, attach the supplied end-arc curve, and return the new
    /// edge. Each blend engine keeps its own cap SELECTOR and ARC
    /// GEOMETRY (those genuinely differ); the topology skeleton is one.
    pub(crate) fn split_blend_cap(
        &mut self,
        cap: crate::entity::FaceKey,
        a_end: crate::entity::VertexKey,
        b_end: crate::entity::VertexKey,
        arc: Curve3,
    ) -> Result<EdgeKey, TopoError> {
        // Split on whichever loop of the cap carries BOTH end vertices (the
        // outer loop for a box cap, an inner ring when the cap is a multiply-
        // connected boolean face whose blended rim is a hole boundary), not
        // blindly loops[0] -- otherwise a hole-rim split reports "no fin ends
        // at vertex" though the fins live on an inner loop.
        let loops = self
            .faces
            .get(cap)
            .map(|f| f.loops.clone())
            .ok_or(TopoError::StaleKey)?;
        let lp = loops
            .iter()
            .copied()
            .find(|&lk| {
                self.fin_ending_at_vertex(lk, a_end).is_ok()
                    && self.fin_ending_at_vertex(lk, b_end).is_ok()
            })
            .or_else(|| loops.first().copied())
            .ok_or(TopoError::StaleKey)?;
        let fin_a = self.fin_ending_at_vertex(lp, a_end)?;
        let fin_b = self.fin_ending_at_vertex(lp, b_end)?;
        let split = self.split_face(fin_a, fin_b, None)?;
        if let Some(surf) = self.faces.get(cap).and_then(|f| f.surface)
            && let Some(nf) = self.faces.get_mut(split.face_new)
        {
            nf.surface = Some(surf);
        }
        // A blended edge whose END cap is a MULTIPLY-CONNECTED face (a top/side
        // face carrying a drilled bore or window) splits here along the end
        // arc; the bore must follow the child that contains it, not stay
        // stranded on `face_old` (the corner sliver) and migrate into the blend
        // via the later kef. See `redistribute_inner_loops`.
        self.redistribute_inner_loops(split.face_old, split.face_new);
        self.attach_edge_curve(split.edge, arc, true);
        Ok(split.edge)
    }

    /// Trim `face` to `spring` by splitting its two cap-side boundary
    /// edges (at the vertices near `va`/`vb`) at the spring crossings and
    /// splitting the face. Returns (spring edge, strip face still carrying
    /// `sharp`, kept support face, spring vertex near va, near vb).
    #[allow(clippy::type_complexity)]
    pub(crate) fn imprint_spring_line(
        &mut self,
        face: crate::entity::FaceKey,
        sharp: EdgeKey,
        va: crate::entity::VertexKey,
        vb: crate::entity::VertexKey,
        spring: &Line3,
        n: Vec3,
    ) -> Result<
        (
            EdgeKey,
            crate::entity::FaceKey,
            crate::entity::FaceKey,
            crate::entity::VertexKey,
            crate::entity::VertexKey,
        ),
        TopoError,
    > {
        let e_va = self
            .boundary_edge_at_vertex_excluding(face, va, sharp)
            .ok_or(TopoError::Precondition("fillet: no cap edge at va"))?;
        let e_vb = self
            .boundary_edge_at_vertex_excluding(face, vb, sharp)
            .ok_or(TopoError::Precondition("fillet: no cap edge at vb"))?;
        let m = n.cross(spring.dir);
        let aa_pt =
            self.spring_crosses_cap_edge(e_va, spring.origin, m)
                .ok_or(TopoError::Precondition(
                    "fillet: spring misses cap edge (overflow?)",
                ))?;
        let ab_pt =
            self.spring_crosses_cap_edge(e_vb, spring.origin, m)
                .ok_or(TopoError::Precondition(
                    "fillet: spring misses cap edge (overflow?)",
                ))?;
        let sva = self.split_edge(e_va, aa_pt)?;
        let svb = self.split_edge(e_vb, ab_pt)?;
        // The loop to split is the one carrying the sharp edge (the rim being
        // filleted), which is the OUTER loop for the common box edge but an
        // INNER loop when the fillet is on a hole rim of a multiply-connected
        // support. Fall back to loops[0] if not found.
        let lp = self
            .face_loop_with_edge(face, sharp)
            .or_else(|| self.faces.get(face).map(|f| f.loops[0]))
            .ok_or(TopoError::StaleKey)?;
        let fa = self.fin_ending_at_vertex(lp, sva.vertex)?;
        let fb = self.fin_ending_at_vertex(lp, svb.vertex)?;
        let split = self.split_face(fa, fb, None)?;
        // split_face leaves the new face without a surface; both halves
        // lie on the support plane, so copy it across.
        if let Some(surf) = self.faces.get(face).and_then(|f| f.surface)
            && let Some(nf) = self.faces.get_mut(split.face_new)
        {
            nf.surface = Some(surf);
        }
        // INNER-LOOP redistribution (multiply-connected support): see
        // `redistribute_inner_loops`. The spring-line split divides only the
        // support's OUTER loop; its inner-hole loops must follow the child that
        // geometrically contains them, not stay stranded on `face_old`.
        self.redistribute_inner_loops(split.face_old, split.face_new);
        let (strip, kept) = if self.face_has_edge(split.face_new, sharp) {
            (split.face_new, split.face_old)
        } else {
            (split.face_old, split.face_new)
        };
        self.attach_edge_curve(split.edge, Curve3::Line(*spring), true);
        Ok((split.edge, strip, kept, sva.vertex, svb.vertex))
    }

    /// Reassign each INNER (hole) loop of a just-split face to whichever child
    /// (`face_old`, `face_new`) geometrically CONTAINS it. `split_face`
    /// (`mef_impl`) only divides the OUTER loop and leaves every inner loop on
    /// `face_old`; when a fillet/chamfer splits a MULTIPLY-CONNECTED support
    /// (a face carrying a drilled bore or a window), a hole stranded on the
    /// wrong child (the thin spring strip, or the corner cap sliver) is then
    /// pulled into the blend by the later `kef`. The blend face then owns loops
    /// that lie OFF its surface, the mesh goes non-watertight, and the analytic
    /// `mass_properties` (a boundary x-flux integral, exact only on a CLOSED
    /// shell) over-reads grossly (realsoak seed 11400715918834829014: a tiny
    /// R=0.397 blend cylinder inherited the R=3.68 support's bore + a window,
    /// analytic 8405 vs the true ~6170). Containment is tested in the support
    /// surface's (u, v) plane by an even-odd ray cast of the hole's centroid
    /// against each child's outer-loop polygon (periodic u unwrapped about the
    /// test point), so it is correct for planar AND cylindrical supports and a
    /// no-op for a simply-connected face (the common fillet).
    fn redistribute_inner_loops(
        &mut self,
        face_old: crate::entity::FaceKey,
        face_new: crate::entity::FaceKey,
    ) {
        // Collect inner loops currently on EITHER child (mef_impl leaves them
        // all on face_old, but be robust to either placement).
        let mut inner: Vec<crate::entity::LoopKey> = Vec::new();
        for fk in [face_old, face_new] {
            if let Some(f) = self.faces.get(fk) {
                inner.extend(f.loops.iter().skip(1).copied());
            }
        }
        if inner.is_empty() {
            return;
        }
        let surf = match self.faces.get(face_old).and_then(|f| f.surface) {
            Some((sk, _)) => match self.surfaces.get(sk) {
                Some(SurfaceGeom::Analytic(s)) => s.clone(),
                _ => return,
            },
            None => return,
        };
        // Outer-loop (u, v) polygons of each child.
        let outer_uv = |me: &Self, fk: crate::entity::FaceKey| -> Vec<(f64, f64)> {
            let Some(lk) = me.faces.get(fk).and_then(|f| f.loops.first().copied()) else {
                return Vec::new();
            };
            me.loop_polygon(lk)
                .into_iter()
                .filter_map(|p| surf.project(p).ok().map(|pr| (pr.u, pr.v)))
                .collect()
        };
        let poly_old = outer_uv(self, face_old);
        let poly_new = outer_uv(self, face_new);
        let tau = core::f64::consts::TAU;
        // Even-odd containment with periodic-u unwrap about the test point.
        let inside = |poly: &[(f64, f64)], (pu, pv): (f64, f64)| -> bool {
            if poly.len() < 3 {
                return false;
            }
            let adj = |u: f64| -> f64 {
                let mut d = u - pu;
                while d > tau * 0.5 {
                    d -= tau;
                }
                while d < -tau * 0.5 {
                    d += tau;
                }
                pu + d
            };
            let mut c = false;
            let n = poly.len();
            let mut j = n - 1;
            for i in 0..n {
                let (ui, vi) = (adj(poly[i].0), poly[i].1);
                let (uj, vj) = (adj(poly[j].0), poly[j].1);
                if ((vi > pv) != (vj > pv)) && (pu < (uj - ui) * (pv - vi) / (vj - vi) + ui) {
                    c = !c;
                }
                j = i;
            }
            c
        };
        for lk in inner {
            // Centroid of the hole loop in (u, v).
            let pts: Vec<(f64, f64)> = self
                .loop_polygon(lk)
                .into_iter()
                .filter_map(|p| surf.project(p).ok().map(|pr| (pr.u, pr.v)))
                .collect();
            if pts.is_empty() {
                continue;
            }
            let cu = pts.iter().map(|p| p.0).sum::<f64>() / pts.len() as f64;
            let cv = pts.iter().map(|p| p.1).sum::<f64>() / pts.len() as f64;
            // Choose the child whose outer polygon contains the centroid; if
            // ambiguous, prefer the larger (bulk) face.
            let in_old = inside(&poly_old, (cu, cv));
            let in_new = inside(&poly_new, (cu, cv));
            let target = match (in_old, in_new) {
                (true, false) => face_old,
                (false, true) => face_new,
                _ => {
                    // Tie / neither (periodic-seam or sliver ambiguity): keep
                    // the hole on the child with the longer outer loop.
                    if poly_old.len() >= poly_new.len() {
                        face_old
                    } else {
                        face_new
                    }
                }
            };
            let current = self.loops.get(lk).map(|l| l.face);
            if current == Some(target) {
                continue;
            }
            if let Some(src) = current
                && let Some(f) = self.faces.get_mut(src)
            {
                f.loops.retain(|&x| x != lk);
            }
            if let Some(l) = self.loops.get_mut(lk) {
                l.face = target;
            }
            if let Some(f) = self.faces.get_mut(target) {
                f.loops.push(lk);
            }
        }
    }

    /// Before a `kef(edge)` that merges the two faces sharing `edge`, move
    /// every INNER (hole) loop off whichever face kef will DISSOLVE onto the
    /// face kef will KEEP. kef keeps the owner of `edge.radial[0]` and kills
    /// the owner of `edge.radial[1]` (euler.rs), and requires the dying face
    /// to have exactly one loop. A multiply-connected support leaves the dying
    /// face holed; the holes lie within the kept merged region, so this rehome
    /// preserves them on the survivor and lets kef proceed. A no-op when the
    /// dying face is already simply connected (the common cap-rim fillet).
    fn rehome_dying_face_holes(&mut self, edge: EdgeKey) {
        let Some(ed) = self.edges.get(edge) else {
            return;
        };
        let [g, h] = ed.radial[..] else {
            return;
        };
        let keep = self
            .fins
            .get(g)
            .map(|f| f.owner)
            .and_then(|lp| self.loops.get(lp).map(|l| l.face));
        let kill = self
            .fins
            .get(h)
            .map(|f| f.owner)
            .and_then(|lp| self.loops.get(lp).map(|l| l.face));
        let (Some(keep), Some(kill)) = (keep, kill) else {
            return;
        };
        if keep == kill {
            return;
        }
        // Inner loops of the dying face (skip its first / outer loop).
        let movers: Vec<crate::entity::LoopKey> = self
            .faces
            .get(kill)
            .map(|f| f.loops.iter().skip(1).copied().collect())
            .unwrap_or_default();
        for lk in movers {
            if let Some(f) = self.faces.get_mut(kill) {
                f.loops.retain(|&x| x != lk);
            }
            if let Some(l) = self.loops.get_mut(lk) {
                l.face = keep;
            }
            if let Some(f) = self.faces.get_mut(keep) {
                f.loops.push(lk);
            }
        }
    }

    /// Imprint a closed ring `curve` onto `face`, dispatching to the
    /// seam-crossing variant for periodic faces (a circle on a cylinder
    /// crosses the seam) and the interior variant otherwise.
    fn imprint_ring(
        &mut self,
        face: crate::entity::FaceKey,
        curve: &Curve3,
        tol: f64,
    ) -> Result<crate::imprint::ImprintReport, TopoError> {
        if self.closed_curve_crosses_boundary(face, curve, tol) {
            self.imprint_closed_curve_crossing(face, curve, tol)
        } else {
            self.imprint_closed_curve(face, curve, tol)
        }
    }

    /// Round a convex cap-rim `edge` (a planar face meeting a cylinder
    /// perpendicular to its axis) with a constant-radius torus fillet
    /// (file 40 Case B / rung 2). Imprints the two spring circles onto the
    /// supports (trimming the cap to radius R-r and the cylinder to the
    /// offset height), removes the sharp rim by merging the cap annulus
    /// and the cylinder top band (kef), and gives the merged ring the
    /// exact torus surface.
    ///
    /// Scope: the cap case (plane perpendicular to the cylinder axis),
    /// R > 2r. Trimmed-torus tessellation (for mesh_volume on the result)
    /// and the general plane-cylinder cyclide case are follow-ups.
    pub fn fillet_cap_rim(&self, edge: EdgeKey, radius: f64) -> Result<Body, TopoError> {
        let blend = self.blend_torus_for_edge(edge, radius)?;
        // An ANNULUS support (the planar face overruns the cylinder, so the rim
        // is an INNER hole) is a separate surgery: the boss rim (a cylinder
        // rising out of a plate, CONCAVE, torus bulges into the reentrant void)
        // AND the bored-hole lip (a plate pierced by a bore, CONVEX, torus eats
        // the sharp lip). Both have the rim split into two arcs at the cylinder
        // seam, the inverted mekr loop roles, and the same ring-face selection;
        // they fork only on the convexity (the axial offset and surface sense),
        // already baked into `blend`. Routed to the shared annulus routine.
        if blend.annulus {
            // Torus natural normal points away from the tube; for the bore lip
            // (convex) that IS the face's outward normal -> sense = convex.
            return self.cap_rim_annulus_surgery(
                edge,
                &blend.spring_plane,
                &blend.spring_cyl,
                Surface3::Torus(blend.surface.clone()),
                blend.convex,
                blend.convex,
            );
        }
        let faces = self.faces_around_edge(edge);
        let cap = faces
            .iter()
            .copied()
            .find(|&f| {
                matches!(
                    self.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
                )
            })
            .ok_or(TopoError::Precondition("fillet_rim: no cap"))?;
        let lat = faces
            .iter()
            .copied()
            .find(|&f| {
                matches!(
                    self.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                )
            })
            .ok_or(TopoError::Precondition("fillet_rim: no cylinder"))?;
        let tol = 1e-7;
        let mut b = self.clone();

        let rep_cap = b.imprint_ring(cap, &Curve3::Circle(blend.spring_plane), tol)?;
        let annulus = *rep_cap
            .faces
            .iter()
            .find(|&&f| b.face_has_edge(f, edge))
            .ok_or(TopoError::Precondition("fillet_rim: no cap annulus"))?;
        let inner_disc = *rep_cap
            .faces
            .iter()
            .find(|&&f| f != annulus)
            .ok_or(TopoError::Precondition("fillet_rim: no inner disc"))?;
        let spring_plane_edge = rep_cap.edge;

        let rep_lat = b.imprint_ring(lat, &Curve3::Circle(blend.spring_cyl), tol)?;
        let spring_cyl_edge = rep_lat.edge;

        // The cap annulus is a HOLED face (rim outer loop + spring_plane
        // hole). kef needs a one-loop dying face, so first bridge the hole
        // to the outer loop with mekr (the spring_plane becomes part of a
        // single loop -- the seam of the eventual periodic torus ring).
        let alps = b
            .faces
            .get(annulus)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        let loop_has_edge = |b: &Body, lk: crate::entity::LoopKey, e: EdgeKey| -> bool {
            let Some(entry) = b.loops.get(lk).and_then(|l| l.fin) else {
                return false;
            };
            let mut cur = entry;
            while let Some(fin) = b.fins.get(cur) {
                if fin.edge == e {
                    return true;
                }
                cur = fin.next;
                if cur == entry {
                    break;
                }
            }
            false
        };
        // A BORED/holed cap (e.g. filleting the OUTER rim of a cylinder with a
        // through-bore) leaves its hole loop STRANDED on the rim/outer fragment
        // after the spring-circle imprint, so the kept inner disc comes out as a
        // FULL disc that covers the bore (a 10x over-cut, a self-consistent-wrong
        // the mass==mesh gate cannot catch). Relocate every stray inner loop (any
        // loop on the rim face that is NOT the rim edge nor the spring edge) onto
        // the inner disc -- the disc-cap analog of the annulus path's bore-loop
        // move. No-op for a plain disc cap (rim face carries only rim + spring).
        for lk in alps.iter().copied() {
            if !loop_has_edge(&b, lk, edge) && !loop_has_edge(&b, lk, spring_plane_edge) {
                if let Some(f) = b.faces.get_mut(annulus) {
                    f.loops.retain(|&x| x != lk);
                }
                if let Some(l) = b.loops.get_mut(lk) {
                    l.face = inner_disc;
                }
                if let Some(f) = b.faces.get_mut(inner_disc) {
                    f.loops.push(lk);
                }
            }
        }
        let alps = b
            .faces
            .get(annulus)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        let rim_loop = alps
            .iter()
            .copied()
            .find(|&lk| loop_has_edge(&b, lk, edge))
            .ok_or(TopoError::Precondition("fillet_rim: no rim loop"))?;
        // The spring-hole loop is the one carrying the just-imprinted spring
        // circle (rep_cap.edge), NOT merely "any other loop": a cap face that
        // was already multiply-connected (a boolean-built cap with a drilled
        // bore or a window) carries EXTRA loops besides the rim and the new
        // spring hole, and picking "the first other loop" grabs that stray
        // hole (or the outer boundary, when the rim is itself an inner
        // hole-rim), which mekr then rejects as "not an inner ring". Select by
        // the spring edge so the bridge always joins the rim to the spring
        // hole regardless of how many pre-existing holes the cap carried.
        let ring_loop = alps
            .iter()
            .copied()
            .find(|&lk| lk != rim_loop && loop_has_edge(&b, lk, spring_plane_edge))
            .ok_or(TopoError::Precondition("fillet_rim: no spring hole loop"))?;
        let fin_outer = b
            .loops
            .get(rim_loop)
            .and_then(|l| l.fin)
            .ok_or(TopoError::StaleKey)?;
        let fin_ring = b
            .loops
            .get(ring_loop)
            .and_then(|l| l.fin)
            .ok_or(TopoError::StaleKey)?;
        b.mekr(fin_outer, fin_ring)?;

        // A multiply-connected support (a boolean-built cap or cylinder band
        // carrying a pre-existing bore/window) leaves the face that `kef` is
        // about to DISSOLVE with more than its one outer loop, which kef
        // rejects ("dying face must have one loop"). The pre-existing hole(s)
        // lie inside the region the merge keeps, so relocate every inner loop
        // off the dying face onto the surviving face BEFORE the kef (the
        // cap-rim analog of `redistribute_inner_loops`): kef then sees a
        // single-loop dying face and the holes ride along on the merged ring.
        b.rehome_dying_face_holes(edge);
        // Merge the cap annulus and the cylinder top band across the rim.
        b.kef(edge)?;
        // The torus ring is the face on the plane-spring edge that is not
        // the kept inner cap disc.
        let ring = b
            .faces_around_edge(spring_plane_edge)
            .into_iter()
            .find(|&f| f != inner_disc)
            .ok_or(TopoError::Precondition("fillet_rim: no torus ring"))?;
        b.attach_face_surface(
            ring,
            SurfaceGeom::Analytic(Surface3::Torus(blend.surface)),
            true,
        );
        b.attach_edge_curve(spring_plane_edge, Curve3::Circle(blend.spring_plane), true);
        b.attach_edge_curve(spring_cyl_edge, Curve3::Circle(blend.spring_cyl), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("fillet_rim: result invalid"))?;
        // Self-check (DECLINE-never-WRONG): this inline disc surgery is verified
        // for the CONVEX peg-top cap. A CONCAVE disc cap (a blind-hole FLOOR) can
        // also route here, and its loop selection is not yet correct -- it can
        // keep the wrong region (a body that validate()s but fills the bore,
        // mesh far off, analytic mass declining so mass==mesh cannot catch it).
        // Mirror cap_rim_disc_surgery's guard so an unverifiable or wrong-volume
        // result DECLINES honestly instead of shipping a malformed body. A
        // correct convex disc fillet passes (mass integrates; removes a small wedge).
        let mass = b
            .mass_properties()
            .map_err(|_| TopoError::Precondition("fillet_rim disc: mass declined"))?
            .volume;
        let mesh = b.mesh_volume();
        if (mass - mesh).abs() / (1.0 + mass.abs()) > 0.03 {
            return Err(TopoError::Precondition("fillet_rim disc: mass != mesh (self-check)"));
        }
        if let Ok(before) = self.mass_properties() {
            let removed = before.volume - mass;
            if !(if blend.convex { removed > 0.0 } else { removed < 0.0 }) {
                return Err(TopoError::Precondition(
                    "fillet_rim disc: blend changed volume the wrong way",
                ));
            }
        }
        Ok(b)
    }

    /// Chamfer a plane-cylinder cap rim `edge` with equal setback `distance`: a
    /// cone-frustum bevel (the chamfer analog of [`Body::fillet_cap_rim`]). An
    /// ANNULUS support -- a boss rim or a bored-hole lip -- routes through the
    /// SAME annulus trim-and-stitch as the fillet, only with a cone surface
    /// instead of a torus. The disc-cap (peg-top) chamfer is a documented
    /// follow-up. DECLINES with `Err` (never a wrong body) outside scope; the
    /// result is gated by validate + mass==mesh inside the shared surgery.
    pub fn chamfer_cap_rim(&self, edge: EdgeKey, distance: f64) -> Result<Body, TopoError> {
        let blend = self.blend_chamfer_cone_for_edge(edge, distance)?;
        if blend.annulus {
            // The cone's natural normal points the OPPOSITE way to the torus's
            // (outward-and-DOWN toward the material vs outward from the tube), so
            // the chamfer's ring sense is the negation of the fillet's: a convex
            // lip needs sense = false, a concave boss sense = true. The volume-
            // direction guard in the surgery backstops a wrong sense regardless.
            return self.cap_rim_annulus_surgery(
                edge,
                &blend.spring_plane,
                &blend.spring_cyl,
                Surface3::Cone(blend.surface.clone()),
                !blend.convex,
                blend.convex,
            );
        }
        // Disc-cap (peg-top): a flat cap bounded BY the cylinder (a shaft/peg end).
        // The disc-cap surgery keeps the inner disc (opposite side from the annulus
        // surgery), so the cone ring's outward normal is the natural cone normal
        // here -> sense = convex. The volume-direction + closed-form probe backstop.
        self.cap_rim_disc_surgery(
            edge,
            &blend.spring_plane,
            &blend.spring_cyl,
            Surface3::Cone(blend.surface.clone()),
            blend.convex,
            blend.convex,
        )
    }

    /// Trim-and-stitch a blend onto a DISC-CAP (peg-top) cap rim: a flat disc
    /// bounded BY the cylinder (a shaft/peg end), NOT an annulus. The cone analog
    /// of the disc-cap branch of [`Body::fillet_cap_rim`]; shared shape, with the
    /// caller's `surface`/`sense`. The cap splits into an inner disc (kept) + an
    /// annulus that merges with the cylinder cap band across the rim, becoming the
    /// blend ring. `convex` drives the volume-direction self-check (a convex
    /// peg-top blend REMOVES material). Gated by validate + mass==mesh + volume
    /// direction; DECLINES (never wrong) on any imperfection.
    fn cap_rim_disc_surgery(
        &self,
        edge: EdgeKey,
        spring_plane: &keel_geom::curve::Circle3,
        spring_cyl: &keel_geom::curve::Circle3,
        surface: Surface3,
        sense: bool,
        convex: bool,
    ) -> Result<Body, TopoError> {
        let faces = self.faces_around_edge(edge);
        let cap = faces
            .iter()
            .copied()
            .find(|&f| {
                matches!(
                    self.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
                )
            })
            .ok_or(TopoError::Precondition("cap_rim disc: no cap"))?;
        let lat = faces
            .iter()
            .copied()
            .find(|&f| {
                matches!(
                    self.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                )
            })
            .ok_or(TopoError::Precondition("cap_rim disc: no cylinder"))?;
        let tol = 1e-7;
        let mut b = self.clone();

        let rep_cap = b.imprint_ring(cap, &Curve3::Circle(*spring_plane), tol)?;
        let annulus = *rep_cap
            .faces
            .iter()
            .find(|&&f| b.face_has_edge(f, edge))
            .ok_or(TopoError::Precondition("cap_rim disc: no cap annulus"))?;
        let inner_disc = *rep_cap
            .faces
            .iter()
            .find(|&&f| f != annulus)
            .ok_or(TopoError::Precondition("cap_rim disc: no inner disc"))?;
        let spring_plane_edge = rep_cap.edge;

        let rep_lat = b.imprint_ring(lat, &Curve3::Circle(*spring_cyl), tol)?;
        let spring_cyl_edge = rep_lat.edge;

        let alps = b
            .faces
            .get(annulus)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        let loop_has_edge = |b: &Body, lk: crate::entity::LoopKey, e: EdgeKey| -> bool {
            let Some(entry) = b.loops.get(lk).and_then(|l| l.fin) else {
                return false;
            };
            let mut cur = entry;
            while let Some(fin) = b.fins.get(cur) {
                if fin.edge == e {
                    return true;
                }
                cur = fin.next;
                if cur == entry {
                    break;
                }
            }
            false
        };
        // Bored/holed cap: relocate stray hole loops off the rim face onto the
        // inner disc (same as the fillet disc-cap path; prevents the bored-rim
        // over-cut). No-op for a plain disc cap.
        for lk in alps.iter().copied() {
            if !loop_has_edge(&b, lk, edge) && !loop_has_edge(&b, lk, spring_plane_edge) {
                if let Some(f) = b.faces.get_mut(annulus) {
                    f.loops.retain(|&x| x != lk);
                }
                if let Some(l) = b.loops.get_mut(lk) {
                    l.face = inner_disc;
                }
                if let Some(f) = b.faces.get_mut(inner_disc) {
                    f.loops.push(lk);
                }
            }
        }
        let alps = b
            .faces
            .get(annulus)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        let rim_loop = alps
            .iter()
            .copied()
            .find(|&lk| loop_has_edge(&b, lk, edge))
            .ok_or(TopoError::Precondition("cap_rim disc: no rim loop"))?;
        let ring_loop = alps
            .iter()
            .copied()
            .find(|&lk| lk != rim_loop && loop_has_edge(&b, lk, spring_plane_edge))
            .ok_or(TopoError::Precondition("cap_rim disc: no spring hole loop"))?;
        let fin_outer = b
            .loops
            .get(rim_loop)
            .and_then(|l| l.fin)
            .ok_or(TopoError::StaleKey)?;
        let fin_ring = b
            .loops
            .get(ring_loop)
            .and_then(|l| l.fin)
            .ok_or(TopoError::StaleKey)?;
        b.mekr(fin_outer, fin_ring)?;

        b.rehome_dying_face_holes(edge);
        b.kef(edge)?;
        let ring = b
            .faces_around_edge(spring_plane_edge)
            .into_iter()
            .find(|&f| f != inner_disc)
            .ok_or(TopoError::Precondition("cap_rim disc: no blend ring"))?;
        b.attach_face_surface(ring, SurfaceGeom::Analytic(surface), sense);
        b.attach_edge_curve(spring_plane_edge, Curve3::Circle(*spring_plane), true);
        b.attach_edge_curve(spring_cyl_edge, Curve3::Circle(*spring_cyl), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("cap_rim disc: result invalid"))?;
        let mass = b
            .mass_properties()
            .map_err(|_| TopoError::Precondition("cap_rim disc: mass declined"))?
            .volume;
        let mesh = b.mesh_volume();
        if (mass - mesh).abs() / (1.0 + mass.abs()) > 0.03 {
            return Err(TopoError::Precondition("cap_rim disc: mass != mesh (self-check)"));
        }
        if let Ok(before) = self.mass_properties() {
            let removed = before.volume - mass;
            if !(if convex { removed > 0.0 } else { removed < 0.0 }) {
                return Err(TopoError::Precondition(
                    "cap_rim disc: blend changed volume the wrong way",
                ));
            }
        }
        Ok(b)
    }

    /// Trim-and-stitch a blend onto an ANNULUS-support cap rim (file 40 Case B):
    /// the planar face overruns the cylinder, so the rim is an INNER hole. This
    /// ONE routine serves BOTH blend families (a torus FILLET and a cone-frustum
    /// CHAMFER -- the caller passes the two spring circles, the `surface`, and the
    /// ring `sense`) AND both convexities, which share their entire surgery:
    ///   * the CONCAVE boss rim (a cylinder rising out of a plate): the blend
    ///     bulges OUTWARD into the reentrant void ABOVE the plate, ADDING
    ///     material; the ring sense is reversed (outward normal faces the cavity).
    ///   * the CONVEX bored-hole lip (a plate pierced by a bore): the blend eats
    ///     the sharp lip BELOW the top, REMOVING material; the ring sense is the
    ///     natural surface normal (the blend body sits in the plate material).
    /// Both differ from the disc-cap (peg-top) on three counts, all handled here.
    /// First, the plane spring circle is the band's OUTER loop and the rim its
    /// INNER loop (the mekr roles invert vs the disc cap). Second, a boolean
    /// splits the rim circle into TWO ARCS at the cylinder seam endpoint and its
    /// antipode, so the rim is first NORMALIZED to a single closed circle by
    /// dissolving the valence-2 antipode. Third, the ring face's sense is the
    /// caller's `sense`. The result is gated by validate + mass==mesh and DECLINES
    /// on any imperfection (never wrong).
    fn cap_rim_annulus_surgery(
        &self,
        edge: EdgeKey,
        spring_plane: &keel_geom::curve::Circle3,
        spring_cyl: &keel_geom::curve::Circle3,
        surface: Surface3,
        sense: bool,
        convex: bool,
    ) -> Result<Body, TopoError> {
        let tol = 1e-7;
        let mut b = self.clone();

        // Identify the cap (the annular plate-top plane) and the cylinder.
        let faces = b.faces_around_edge(edge);
        let cap = faces
            .iter()
            .copied()
            .find(|&f| {
                matches!(
                    b.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
                )
            })
            .ok_or(TopoError::Precondition("fillet_rim: no cap"))?;
        let _lat = faces
            .iter()
            .copied()
            .find(|&f| {
                matches!(
                    b.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                )
            })
            .ok_or(TopoError::Precondition("fillet_rim: no cylinder"))?;

        // (2) NORMALIZE the bore rim to a single closed circle. The seam `edge`
        // is one of two arcs sharing two vertices; one is the cylinder-seam
        // endpoint (valence 3), the other a valence-2 antipode. Dissolve the
        // antipode so the two arcs fuse into one closed bore edge.
        let (sv0, sv1) = b.edges.get(edge).ok_or(TopoError::StaleKey)?.bounds;
        let antipode = [sv0, sv1].into_iter().find(|&vk| b.edges_of_vertex(vk).len() == 2);
        let seam = if let Some(ap) = antipode {
            match b.merge_two_arcs_to_closed(ap)? {
                Some(closed) => closed,
                None => {
                    // Could not normalize: only proceed if the rim is already a
                    // single closed edge (sv0 == sv1).
                    if sv0 == sv1 {
                        edge
                    } else {
                        return Err(TopoError::Precondition(
                            "cap_rim: bore rim is not a normalizable two-arc circle",
                        ));
                    }
                }
            }
        } else if sv0 == sv1 {
            edge
        } else {
            return Err(TopoError::Precondition(
                "cap_rim: bore rim has no valence-2 antipode to normalize",
            ));
        };
        b.validate()
            .map_err(|_| TopoError::Precondition("fillet_rim: bore normalize invalid"))?;

        // (1) Imprint spring_plane (r_cyl + r) on the annular cap. It is an
        // interior circle between the bore and the plate edge, so it splits the
        // cap into an OUTER face (plate edge + spring hole) and a BAND (the disc
        // inside the spring), with the bore initially STRANDED on the outer.
        let rep_cap = b.imprint_ring(cap, &Curve3::Circle(*spring_plane), tol)?;
        let spring_plane_edge = rep_cap.edge;
        let outer_cap = *rep_cap
            .faces
            .iter()
            .find(|&&f| b.face_has_edge(f, seam))
            .ok_or(TopoError::Precondition("fillet_rim: no outer cap after spring imprint"))?;
        let band = *rep_cap
            .faces
            .iter()
            .find(|&&f| f != outer_cap)
            .ok_or(TopoError::Precondition("fillet_rim: no cap band after spring imprint"))?;
        // Move the bore (seam) inner loop from the outer face to the band (the
        // r<spring disc that geometrically contains it). `imprint_closed_curve`
        // leaves it stranded; redistribute is too aggressive (it also relocates
        // the shared spring boundary), so move EXACTLY the seam loop.
        let bore_loop = b
            .face_loop_with_edge(outer_cap, seam)
            .ok_or(TopoError::Precondition("fillet_rim: no bore loop on outer cap"))?;
        if b.loops.get(bore_loop).map(|l| l.kind) != Some(crate::entity::LoopKind::Inner) {
            return Err(TopoError::Precondition(
                "fillet_rim: bore loop is not an inner ring",
            ));
        }
        if let Some(f) = b.faces.get_mut(outer_cap) {
            f.loops.retain(|&x| x != bore_loop);
        }
        if let Some(l) = b.loops.get_mut(bore_loop) {
            l.face = band;
        }
        if let Some(f) = b.faces.get_mut(band) {
            f.loops.push(bore_loop);
        }

        // Imprint spring_cyl on the cylinder lateral (it crosses the seam line,
        // so this is the crossing variant): splits off the lower band z in
        // [hp, hp + sgn*r].
        let lat = b
            .faces_around_edge(seam)
            .into_iter()
            .find(|&f| {
                matches!(
                    b.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                )
            })
            .ok_or(TopoError::Precondition("fillet_rim: no cylinder on bore"))?;
        let rep_lat = b.imprint_ring(lat, &Curve3::Circle(*spring_cyl), tol)?;
        let spring_cyl_edge = rep_lat.edge;

        // (1, roles inverted) mekr: bridge the band's spring (OUTER) loop to its
        // bore (INNER) loop, making the band a single loop so kef can dissolve.
        let band_loops = b.faces.get(band).map(|f| f.loops.clone()).unwrap_or_default();
        let loop_has = |b: &Body, lk: crate::entity::LoopKey, e: EdgeKey| -> bool {
            let Some(en) = b.loops.get(lk).and_then(|l| l.fin) else {
                return false;
            };
            let mut cur = en;
            loop {
                if b.fins.get(cur).map(|f| f.edge) == Some(e) {
                    return true;
                }
                let Some(nx) = b.fins.get(cur).map(|f| f.next) else {
                    return false;
                };
                cur = nx;
                if cur == en {
                    return false;
                }
            }
        };
        let spring_loop = band_loops
            .iter()
            .copied()
            .find(|&lk| loop_has(&b, lk, spring_plane_edge))
            .ok_or(TopoError::Precondition("fillet_rim: no spring loop on band"))?;
        let rim_loop = band_loops
            .iter()
            .copied()
            .find(|&lk| lk != spring_loop && loop_has(&b, lk, seam))
            .ok_or(TopoError::Precondition("fillet_rim: no rim loop on band"))?;
        let fin_outer = b
            .loops
            .get(spring_loop)
            .and_then(|l| l.fin)
            .ok_or(TopoError::StaleKey)?;
        let fin_ring = b
            .loops
            .get(rim_loop)
            .and_then(|l| l.fin)
            .ok_or(TopoError::StaleKey)?;
        b.mekr(fin_outer, fin_ring)?;

        // Merge the cap band and the cylinder lower band across the bore rim.
        b.rehome_dying_face_holes(seam);
        b.kef(seam)?;

        // The torus ring is the face on the plane-spring edge that is not the
        // kept outer cap.
        let ring = b
            .faces_around_edge(spring_plane_edge)
            .into_iter()
            .find(|&f| f != outer_cap)
            .ok_or(TopoError::Precondition("fillet_rim: no torus ring"))?;
        // (3) The ring face sense is the caller's `sense`, forked on convexity:
        // a CONCAVE boss reverses it (the blend's outward normal faces the
        // reentrant cavity), a CONVEX lip keeps the natural surface normal (the
        // blend body sits in the plate material). A wrong sense is caught by the
        // mass==mesh self-check below, never emitted.
        b.attach_face_surface(ring, SurfaceGeom::Analytic(surface), sense);
        b.attach_edge_curve(spring_plane_edge, Curve3::Circle(*spring_plane), true);
        b.attach_edge_curve(spring_cyl_edge, Curve3::Circle(*spring_cyl), true);

        // DECLINE-never-WRONG self-check: watertight (validate) AND analytic
        // mass == tessellated mesh (the curved band). Any imperfection declines.
        b.validate()
            .map_err(|_| TopoError::Precondition("cap_rim: result invalid"))?;
        let mass = b
            .mass_properties()
            .map_err(|_| TopoError::Precondition("cap_rim: mass declined"))?
            .volume;
        let mesh = b.mesh_volume();
        let rel = (mass - mesh).abs() / (1.0 + mass.abs());
        if rel > 0.03 {
            return Err(TopoError::Precondition(
                "cap_rim: result mass != mesh (self-check)",
            ));
        }
        // The mass==mesh gate is BLIND to a flipped blend-face sense: both the
        // analytic mass and the tessellated mesh derive from the same sense, so a
        // wrong sense yields a SELF-CONSISTENT but WRONG body (a real cone-chamfer
        // hazard observed in testing). Guard it with an independent invariant: a
        // CONVEX lip blend REMOVES material, a CONCAVE valley blend ADDS it. The
        // input volume fixes the direction; a violation DECLINES (never wrong).
        if let Ok(before) = self.mass_properties() {
            let removed = before.volume - mass;
            let direction_ok = if convex { removed > 0.0 } else { removed < 0.0 };
            if !direction_ok {
                return Err(TopoError::Precondition(
                    "cap_rim: blend changed volume the wrong way (sense/side guard)",
                ));
            }
        }
        Ok(b)
    }

    /// Round a CONVEX or CONCAVE `edge` with a constant-radius rolling-ball
    /// fillet (parity items 47-61; research files 40, 44). Dispatches by
    /// support geometry: a plane/cylinder cap rim routes to the exact-torus
    /// rung (fillet_cap_rim); two planar supports use the exact-cylinder
    /// rung here. Returns the filleted body: the cylinder blend face is
    /// inserted by the local trim-and-stitch surgery of file 40 §3 (imprint
    /// the spring lines, split the cap faces along the end arcs, dissolve
    /// the sharp-corner fragments with kef/kev), supports trimmed to the
    /// spring curves and the sharp edge removed.
    ///
    /// Convex (round, material removed) and concave (fillet, material added)
    /// share ONE pipeline, forking only on the convexity sign (file 44): the
    /// offset direction flips (-r into material / +r into the void) and the
    /// blend face's sense flips (radial-out / radial-in); the cap-shrink vs
    /// cap-grow then happens automatically through face adjacency.
    ///
    /// Scope: the edge's two end vertices must each be a simple degree-3
    /// corner (two supports + one cap face), the box-like case. The blend
    /// face carries its exact `Cylinder3` surface; blend-face pcurves (so
    /// analytic mass_properties covers it) and overflow handling (file 41)
    /// are follow-ups, as are non-planar supports and mixed-convexity ends.
    ///
    /// `radius` is the rolling-ball radius, in model units. The original
    /// body is not mutated; a new filleted body is returned.
    ///
    /// # DECLINE-never-WRONG
    ///
    /// Like the boolean entry points, this operation DECLINES with
    /// `Err(TopoError)` rather than emitting a topologically-valid but
    /// geometrically wrong body. Configurations outside the supported
    /// scope (non-degree-3 corners, a radius too large for the local
    /// feature, unsupported support surfaces) return an error.
    ///
    /// # Errors
    ///
    /// Returns `Err(TopoError::Precondition)` when `edge` is not bounded
    /// by exactly two faces, the corners are not simple degree-3, or the
    /// blend cannot be assembled at the requested `radius`.
    pub fn fillet_edge(&self, edge: EdgeKey, radius: f64) -> Result<Body, TopoError> {
        self.fillet_edge_inner(edge, radius)
            .and_then(|b| self.gate_blend_result(b))
    }

    /// Uniform DECLINE-never-WRONG post-condition for the public blend
    /// entries. The per-rung self-checks (cap_rim, fillet_rim, ...) cover
    /// their own construction, but `fillet_edge` has a dozen assembly exit
    /// paths and at least one shipped a malformed body (mass_properties
    /// declined, mesh 10.7k against a 3.4k input envelope -- the trim-chain
    /// soak WRONG). Every returned body must be watertight-valid with the
    /// analytic mass matching the tessellated mesh; anything else declines.
    pub(crate) fn gate_blend_result(&self, b: Body) -> Result<Body, TopoError> {
        b.validate()
            .map_err(|_| TopoError::Precondition("blend: result invalid (post-gate)"))?;
        let mass = b
            .mass_properties()
            .map_err(|_| TopoError::Precondition("blend: result mass declined (post-gate)"))?
            .volume;
        if !(mass.is_finite() && mass > 0.0) {
            return Err(TopoError::Precondition(
                "blend: result mass non-positive (post-gate)",
            ));
        }
        let mesh = b.mesh_volume();
        let rel = (mass - mesh).abs() / (1.0 + mass.abs());
        // For all-planar bodies (no curved faces) the tessellation is EXACT
        // (no chord approximation), so mass and mesh must agree to within
        // floating-point noise. Tighten the gate to 2% to catch cases the
        // 3% curved-body threshold would silently pass (the mass!=mesh-planar
        // WRONG class). The 2% matches the realsoak oracle's planar criterion.
        let has_curved = b.faces.iter().any(|(fk, _)| {
            // Mirror the oracle's curved_face_count logic: faces with no surface
            // are NOT curved; only faces with a non-planar surface are curved.
            match b.face_surface_geom(fk) {
                None => false,
                Some(crate::entity::SurfaceGeom::Analytic(
                    keel_geom::surface::Surface3::Plane(_),
                )) => false,
                Some(_) => true,
            }
        });
        let tol = if has_curved { 0.03 } else { 0.02 };
        if rel > tol {
            return Err(TopoError::Precondition(
                "blend: result mass != mesh (post-gate)",
            ));
        }
        Ok(b)
    }

    fn fillet_edge_inner(&self, edge: EdgeKey, radius: f64) -> Result<Body, TopoError> {
        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return Err(TopoError::Precondition("fillet: edge needs two faces"));
        }
        // Dispatch by support geometry: a plane/cylinder rim is the torus
        // rung; two planes is the cylinder rung handled below.
        let cylinders = faces
            .iter()
            .filter(|&&f| {
                matches!(
                    self.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                )
            })
            .count();
        if cylinders == 1 {
            return self.fillet_cap_rim(edge, radius);
        }
        // Unify on the convexity sign (file 44): the surgery body is
        // identical; only the cap step and the blend-face sense fork. The
        // blend's outward normal is radial-OUT for a convex round and
        // radial-IN for a concave fillet.
        let convex = self.edge_is_convex(edge).unwrap_or(true);
        let blend = self.blend_cylinder_for_edge(edge, radius)?;
        let (f1, f2) = (faces[0], faces[1]);
        let (va_k, vb_k) = self.edges.get(edge).ok_or(TopoError::StaleKey)?.bounds;
        let p_a = self.vertices.get(va_k).ok_or(TopoError::StaleKey)?.point;
        let p_b = self.vertices.get(vb_k).ok_or(TopoError::StaleKey)?.point;
        let dir = blend.spine.dir;
        let spine_pt = blend.spine.origin;

        let mut b = self.clone();

        // --- Phase 1: trim each support to its spring line. ---
        let n1 = b
            .face_outward_normal(f1)
            .ok_or(TopoError::Precondition("fillet: face normal"))?;
        let n2 = b
            .face_outward_normal(f2)
            .ok_or(TopoError::Precondition("fillet: face normal"))?;
        // Cliff-dispatch helper (dossier 56 / dossier 82 second wave): when
        // imprint_spring_line returns "spring misses cap edge (overflow?)" on
        // a STRAIGHT cap edge, the fillet radius exceeds the face width. For
        // convex plane/plane edges this is the cliff scenario: dispatch to
        // fillet_edge_cliff which trims the blend to the narrow face's far
        // boundary edge instead of its spring line. The cliff itself enforces
        // its own preconditions (both-faces-planar, convex, one-side-overflow)
        // so we just try it and propagate its error if it also declines.
        // DECLINE-never-WRONG: gate_blend_result still runs after cliff.
        let spring_a_result =
            b.imprint_spring_line(f1, edge, va_k, vb_k, &blend.spring_a, n1);
        let (spring_a_edge, strip1, f1k, aa, ab) = match spring_a_result {
            Ok(v) => v,
            Err(TopoError::Precondition("fillet: spring misses cap edge (overflow?)"))
                if convex =>
            {
                return self.fillet_edge_cliff(edge, radius);
            }
            Err(e) => return Err(e),
        };
        // Re-borrow b for the second spring; b may have been mutated by the
        // first imprint, so if the second overflows we still fall back to self.
        let spring_b_result =
            b.imprint_spring_line(f2, edge, va_k, vb_k, &blend.spring_b, n2);
        let (spring_b_edge, strip2, _f2k, ba, bb) = match spring_b_result {
            Ok(v) => v,
            Err(TopoError::Precondition("fillet: spring misses cap edge (overflow?)"))
                if convex =>
            {
                return self.fillet_edge_cliff(edge, radius);
            }
            Err(e) => return Err(e),
        };
        let _ = (p_a, p_b);

        // --- Phase 2: split each cap face along its end arc(s). ---
        // ONE cap face at the end vertex: the standard end. The arc is
        // a quarter CIRCLE when the cap plane is perpendicular to the
        // spine, and the exact plane-cylinder ELLIPSE when it is
        // oblique (the sec-2.2 cap overflow: "intersect model faces
        // with the blend sheet to trim the sheet exactly to the
        // model"; plane-quadric sections are old prior art). TWO cap
        // faces meeting at a model RIDGE: the two-face cap
        // ("extending at most two of the adjoining faces to meet",
        // zero-extension because the ridge already exists): the ridge
        // splits where it first crosses the cylinder and each cap
        // face trims to its own conic sub-arc, the arcs meeting at
        // the crossing. A cap plane PARALLEL to the spine never
        // crosses the ribbon end (the genuine extend case), and more
        // than two cap faces is the multi-face cap: both decline.
        #[derive(Clone, Copy)]
        enum EndPlan {
            Single,
            Roof(crate::entity::VertexKey),
        }
        let conic_for = |b: &Body,
                         cap: crate::entity::FaceKey,
                         pc: Vec3,
                         seed: Vec3|
         -> Result<Curve3, TopoError> {
            let n_cap = b
                .face_outward_normal(cap)
                .ok_or(TopoError::Precondition("fillet: cap normal"))?;
            let d = n_cap.dot(dir);
            if d.abs() > 1.0 - 1e-9 {
                let centre = spine_pt + dir * ((pc - spine_pt).dot(dir));
                let ex = (seed - centre)
                    .try_normalize()
                    .ok_or(TopoError::Precondition("fillet: arc axis"))?;
                Ok(Curve3::Circle(
                    keel_geom::curve::Circle3::new(centre, ex, dir.cross(ex), radius)
                        .map_err(|_| TopoError::Precondition("fillet: bad arc"))?,
                ))
            } else if d.abs() > 1e-9 {
                let centre = spine_pt + dir * (((pc - spine_pt).dot(n_cap)) / d);
                let minor = (dir.cross(n_cap))
                    .try_normalize()
                    .ok_or(TopoError::Precondition("fillet: cap axes"))?;
                let major = (n_cap.cross(minor))
                    .try_normalize()
                    .ok_or(TopoError::Precondition("fillet: cap axes"))?;
                Ok(Curve3::Ellipse(
                    keel_geom::curve::Ellipse3::new(centre, major, minor, radius / d.abs(), radius)
                        .map_err(|_| TopoError::Precondition("fillet: bad cap ellipse"))?,
                ))
            } else {
                Err(TopoError::Precondition(
                    "fillet: cap face parallel to the spine (extend follow-up)",
                ))
            }
        };
        let split_cap = |b: &mut Body,
                         v_corner: crate::entity::VertexKey,
                         a_end: crate::entity::VertexKey,
                         b_end: crate::entity::VertexKey|
         -> Result<EndPlan, TopoError> {
            let caps: Vec<crate::entity::FaceKey> = b
                .faces_at_vertex(v_corner)
                .into_iter()
                .filter(|f| *f != strip1 && *f != strip2)
                .collect();
            let pc = b
                .vertices
                .get(v_corner)
                .map(|x| x.point)
                .unwrap_or(spine_pt);
            let pa_end = b
                .vertices
                .get(a_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let pb_end = b
                .vertices
                .get(b_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            match caps[..] {
                [cap] => {
                    let arc = conic_for(b, cap, pc, pa_end)?;
                    b.split_blend_cap(cap, a_end, b_end, arc)?;
                    Ok(EndPlan::Single)
                }
                [c0, c1] => {
                    // Match each cap face to the spring end on ANY of its loops
                    // (an inner ring too, for a multiply-connected cap).
                    let holds = |b: &Body, f: crate::entity::FaceKey, v| -> bool {
                        b.faces
                            .get(f)
                            .map(|x| x.loops.clone())
                            .unwrap_or_default()
                            .iter()
                            .any(|&lp| b.fin_ending_at_vertex(lp, v).is_ok())
                    };
                    let (cap_a, cap_b) = if holds(b, c0, a_end) {
                        (c0, c1)
                    } else {
                        (c1, c0)
                    };
                    if !holds(b, cap_a, a_end) || !holds(b, cap_b, b_end) {
                        return Err(TopoError::Precondition("fillet: roof cap ends astray"));
                    }
                    let ridge = b
                        .face_edge_set(cap_a)
                        .into_iter()
                        .find(|&e2| {
                            b.face_has_edge(cap_b, e2)
                                && b.edges
                                    .get(e2)
                                    .map(|x| x.bounds.0 == v_corner || x.bounds.1 == v_corner)
                                    .unwrap_or(false)
                        })
                        .ok_or(TopoError::Precondition("fillet: no roof ridge"))?;
                    // DECLINE-never-WRONG: a Roof end whose BOTH caps are
                    // neighbour blend CYLINDERS is a three-blend (3-edge)
                    // corner. Its exact cap is the SPHERE OCTANT (centre = the
                    // inscribed-sphere centre M where the three blend spines
                    // cross; each cylinder meets the sphere along a quarter
                    // great circle). The straight-ridge / tangent-plane-ellipse
                    // surgery below was written for a planar model ridge and
                    // would assemble a geometrically WRONG corner here (the
                    // cyl-cyl "ridge" is a curved bicylinder seam, ~2% volume
                    // low -- the soak's curved-WRONG class). Decline rather than
                    // emit a wrong body. The mid-sequence octant surgery is the
                    // follow-up (see tutorial-workflows-FINDINGS.md Addendum 2).
                    let both_cyl = matches!(
                        b.face_surface_geom(cap_a),
                        Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                    ) && matches!(
                        b.face_surface_geom(cap_b),
                        Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                    );
                    if both_cyl {
                        return Err(TopoError::Precondition(
                            "fillet: three-blend (adjacent) corner, exact cyl-cyl-cyl surgery follow-up",
                        ));
                    }
                    let (r0, r1) = b.edges.get(ridge).ok_or(TopoError::StaleKey)?.bounds;
                    let far = if r0 == v_corner { r1 } else { r0 };
                    let pr = b
                        .vertices
                        .get(far)
                        .map(|x| x.point)
                        .ok_or(TopoError::StaleKey)?;
                    // First crossing of the ridge with the blend
                    // cylinder: the corner is outside, so the smaller
                    // quadratic root enters on the material quarter.
                    let perp = |v: Vec3| v - dir * v.dot(dir);
                    let uu = perp(pr - pc);
                    let ww = perp(pc - spine_pt);
                    let (qa, qb, qc) = (uu.dot(uu), 2.0 * uu.dot(ww), ww.dot(ww) - radius * radius);
                    let disc = qb * qb - 4.0 * qa * qc;
                    if !(qa > 1e-18 && disc > 0.0) {
                        return Err(TopoError::Precondition("fillet: ridge misses the blend"));
                    }
                    let t = (-qb - disc.sqrt()) / (2.0 * qa);
                    if !(t > 1e-9 && t < 1.0 - 1e-9) {
                        return Err(TopoError::Precondition("fillet: ridge crossing off-edge"));
                    }
                    let vr = b.split_edge(ridge, pc + (pr - pc) * t)?.vertex;
                    let arc_a = conic_for(b, cap_a, pc, pa_end)?;
                    b.split_blend_cap(cap_a, a_end, vr, arc_a)?;
                    let arc_b = conic_for(b, cap_b, pc, pb_end)?;
                    b.split_blend_cap(cap_b, vr, b_end, arc_b)?;
                    Ok(EndPlan::Roof(vr))
                }
                _ => Err(TopoError::Precondition(
                    "fillet: multi-face cap (follow-up)",
                )),
            }
        };
        let plan_a = split_cap(&mut b, va_k, aa, ba)?;
        let plan_b = split_cap(&mut b, vb_k, ab, bb)?;

        // --- Phase 3: dissolve the corner fragments into one face. ---
        // Merge the two strips across the sharp edge, then per end:
        // merge the cap sliver(s) in and kill the degree-1 spur (the
        // old corner vertex with its ridge stub, for a roof end).
        b.kef(edge)?;
        for (plan, s_end, vk, t_end) in [(plan_a, aa, va_k, ba), (plan_b, ab, vb_k, bb)] {
            let stub = b
                .edge_between(s_end, vk)
                .ok_or(TopoError::Precondition("fillet: no spring stub"))?;
            b.kef(stub)?;
            match plan {
                EndPlan::Single => {
                    let spur = b
                        .edge_between(vk, t_end)
                        .ok_or(TopoError::Precondition("fillet: no spur"))?;
                    b.kev(spur)?;
                }
                EndPlan::Roof(vr) => {
                    let stub2 = b
                        .edge_between(vk, t_end)
                        .ok_or(TopoError::Precondition("fillet: no roof stub"))?;
                    b.kef(stub2)?;
                    let rspur = b
                        .edge_between(vk, vr)
                        .ok_or(TopoError::Precondition("fillet: no ridge spur"))?;
                    b.kev(rspur)?;
                }
            }
        }

        // --- Phase 4: the surviving face on the spring-a edge (other than
        // the trimmed support) is the blend face; give it the cylinder. ---
        let blend_face = b
            .faces_around_edge(spring_a_edge)
            .into_iter()
            .find(|f| *f != f1k)
            .ok_or(TopoError::Precondition("fillet: no blend face"))?;
        b.attach_face_surface(
            blend_face,
            SurfaceGeom::Analytic(Surface3::Cylinder(blend.surface.clone())),
            convex,
        );
        b.attach_edge_curve(spring_a_edge, Curve3::Line(blend.spring_a), true);
        b.attach_edge_curve(spring_b_edge, Curve3::Line(blend.spring_b), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("fillet: result invalid"))?;
        // DECLINE-never-WRONG floor: a fillet whose surgery leaves the analytic
        // `mass_properties` grossly inconsistent with the tessellated volume (the
        // blend-face/trim over-count -- a freshly created face integrating wrong
        // while topology stays valid; realsoak seed 11400715918834829014) must
        // DECLINE, never hand back a body whose reported volume is wrong. The
        // mesh is the trustworthy witness (a filleted body's curved chordal
        // deficit is well under 1%); a >25% gap is the integrator failing, which
        // is exactly the soak oracle's curved-WRONG criterion, so the kernel
        // declines precisely what the oracle would flag. (The real fix -- correct
        // the surgery's face orientation so these PASS -- is the follow-up.)
        if let Ok(mp) = b.mass_properties() {
            let mesh = b.mesh_volume();
            let denom = mp.volume.abs().max(mesh.abs());
            if mp.volume.is_finite()
                && mesh.is_finite()
                && denom > 1e-9
                && (mp.volume - mesh).abs() / denom > 0.25
            {
                return Err(TopoError::Precondition(
                    "fillet: analytic/mesh volume inconsistent (mass-integration follow-up)",
                ));
            }
        }
        // VOLUME-DIRECTION guard (DECLINE-never-WRONG floor): a CONVEX fillet
        // REMOVES material; a CONCAVE one ADDS it. A result that moves the volume
        // the WRONG way is a mis-stitched SELF-CONSISTENT-wrong (mass==mesh both
        // wrong -- the WF279 corner over-volume), which the mass==mesh gate above
        // cannot catch. `convex` is the fillet's own build direction, so a correct
        // fillet never trips this. (Correcting the stitch so it PASSES is a follow-up.)
        if let (Ok(before), Ok(after)) = (self.mass_properties(), b.mass_properties()) {
            let delta = after.volume - before.volume;
            if if convex { delta > 1e-6 } else { delta < -1e-6 } {
                return Err(TopoError::Precondition(
                    "fillet: result changed volume the wrong way (mis-stitch guard)",
                ));
            }
        }
        Ok(b)
    }

    /// Dissolve a geometrically ZERO-LENGTH manifold edge `e` (its two
    /// bound vertices coincide in space but are distinct keys), fusing
    /// its two endpoints into one and removing the edge -- WITHOUT
    /// merging the two faces it bounds. Neither `kev` (a spur: both fins
    /// in one loop) nor `kef` (merges the faces) does this: the edge's
    /// fin is spliced out of EACH of its two loops independently, then
    /// the surviving vertex absorbs the other's incidences (as in
    /// `merge_vertices`, which is itself blocked here because the two
    /// vertices share `e`). `bounds.0` survives; `bounds.1` is removed.
    fn fuse_zero_length_edge(&mut self, e: EdgeKey) -> Result<(), TopoError> {
        let ed = self.edges.get(e).ok_or(TopoError::StaleKey)?;
        let (keep_v, drop_v) = ed.bounds;
        if keep_v == drop_v {
            return Err(TopoError::Precondition("fuse: edge already closed"));
        }
        let [fa, fb] = ed.radial[..] else {
            return Err(TopoError::Precondition("fuse: edge needs two fins"));
        };
        let (la, lb) = match (self.fins.get(fa), self.fins.get(fb)) {
            (Some(x), Some(y)) => (x.owner, y.owner),
            _ => return Err(TopoError::StaleKey),
        };
        if la == lb {
            return Err(TopoError::Precondition("fuse: fins share a loop (use kev)"));
        }

        let mut rec = self.begin_op();
        for f in [fa, fb] {
            let (fp, fnx) = match self.fins.get(f) {
                Some(x) => (x.prev, x.next),
                None => return Err(TopoError::StaleKey),
            };
            let owner = self
                .fins
                .get(f)
                .map(|x| x.owner)
                .ok_or(TopoError::StaleKey)?;
            if fp == f && fnx == f {
                if let Some(l) = self.loops.get_mut(owner) {
                    l.fin = None;
                    l.vertex = Some(keep_v);
                }
            } else {
                if let Some(x) = self.fins.get_mut(fp) {
                    x.next = fnx;
                }
                if let Some(x) = self.fins.get_mut(fnx) {
                    x.prev = fp;
                }
                if let Some(l) = self.loops.get_mut(owner)
                    && l.fin == Some(f)
                {
                    l.fin = Some(fp);
                }
            }
        }
        let edge_keys: Vec<EdgeKey> = self.edges.iter().map(|(k, _)| k).collect();
        for ek in edge_keys {
            if let Some(edge) = self.edges.get_mut(ek) {
                if edge.bounds.0 == drop_v {
                    edge.bounds.0 = keep_v;
                }
                if edge.bounds.1 == drop_v {
                    edge.bounds.1 = keep_v;
                }
            }
        }
        let survivor_fin = self.any_fin_at_vertex(keep_v, &[fa, fb]);
        for vk in [keep_v, drop_v] {
            if let Some(v) = self.vertices.get(vk)
                && (v.fin == Some(fa) || v.fin == Some(fb))
                && let Some(vv) = self.vertices.get_mut(vk)
            {
                vv.fin = survivor_fin;
            }
        }
        for id in [
            self.fins.get(fa).map(|x| x.id),
            self.fins.get(fb).map(|x| x.id),
            self.edges.get(e).map(|x| x.id),
            self.vertices.get(drop_v).map(|x| x.id),
        ]
        .into_iter()
        .flatten()
        {
            self.unregister(&mut rec, id);
        }
        self.fins.remove(fa);
        self.fins.remove(fb);
        self.edges.remove(e);
        self.vertices.remove(drop_v);
        let _ = rec.finish();
        self.debug_validate();
        Ok(())
    }

    /// Any fin incident to vertex `v` (start or end), excluding the fins
    /// in `skip`. Re-homes a dangling vertex.fin reference after a fuse.
    fn any_fin_at_vertex(&self, v: crate::entity::VertexKey, skip: &[FinKey]) -> Option<FinKey> {
        for (fk, _) in self.fins.iter() {
            if skip.contains(&fk) {
                continue;
            }
            if self.fin_start_vertex(fk) == Some(v) || self.fin_end_vertex(fk) == Some(v) {
                return Some(fk);
            }
        }
        None
    }

    /// Remove a constant-radius CYLINDRICAL fillet face and restore the
    /// sharp edge between its two PLANAR neighbour faces -- the inverse
    /// of `fillet_edge` on a box-like (two-planar-support) edge. The
    /// fillet face loop is two straight "spring" lines (each shared with
    /// one planar neighbour A/B) plus one or two curved end arcs (each
    /// shared with a planar cap). The springs collapse onto the sharp
    /// edge eS = (plane A) INTERSECT (plane B): the four tangent-corner
    /// vertices move onto eS (two per end, each pair to one point), the
    /// cylinder dissolves into one neighbour by killing its first spring
    /// (`kef`) -- which leaves A and B meeting exactly along the second
    /// spring = eS -- and the now zero-length end arcs are fused away
    /// (`fuse_zero_length_edge`), merging each arc's two coincident
    /// corners and restoring the caps' sharp corners. The restored sharp
    /// edge carries the exact line eS.
    ///
    /// MVP scope: exactly two PLANAR neighbour faces with one or two
    /// PLANAR caps (the inverse of the `fillet_edge` cylinder rung).
    /// Anything else -- a non-cylinder face, a non-planar neighbour,
    /// parallel neighbours -- DECLINES with `Err(TopoError)`. The result
    /// is `validate()`-checked; any failure DECLINES, never a wrong body.
    pub fn remove_fillet(&self, fillet_face: FaceKey) -> Result<Body, TopoError> {
        if !matches!(
            self.face_surface_geom(fillet_face),
            Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
        ) {
            return Err(TopoError::Precondition(
                "remove_fillet: not a cylinder face",
            ));
        }
        let edges = self
            .face_loop_edges(fillet_face)
            .ok_or(TopoError::Precondition("remove_fillet: no loop"))?;
        let mut springs: Vec<(EdgeKey, crate::entity::FaceKey)> = Vec::new();
        let mut arcs: Vec<(EdgeKey, crate::entity::FaceKey)> = Vec::new();
        for &e in &edges {
            let ck = self.edges.get(e).and_then(|x| x.curve).map(|(k, _)| k);
            let is_line = matches!(ck.and_then(|k| self.curves.get(k)), Some(Curve3::Line(_)));
            let neighbours: Vec<_> = self
                .faces_around_edge(e)
                .into_iter()
                .filter(|&f| f != fillet_face)
                .collect();
            if neighbours.len() != 1 {
                return Err(TopoError::Precondition(
                    "remove_fillet: non-manifold blend edge",
                ));
            }
            let other = neighbours[0];
            if !matches!(
                self.face_surface_geom(other),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition(
                    "remove_fillet: non-planar neighbour (follow-up)",
                ));
            }
            if is_line {
                springs.push((e, other));
            } else {
                arcs.push((e, other));
            }
        }
        if springs.len() != 2 || arcs.is_empty() || arcs.len() > 2 {
            return Err(TopoError::Precondition(
                "remove_fillet: not a two-support box fillet (follow-up)",
            ));
        }
        let (sa_e, fa) = springs[0];
        let (sb_e, fb) = springs[1];
        if fa == fb {
            return Err(TopoError::Precondition(
                "remove_fillet: both springs share one face",
            ));
        }
        let na = self
            .face_outward_normal(fa)
            .ok_or(TopoError::Precondition("remove_fillet: support normal"))?;
        let nb = self
            .face_outward_normal(fb)
            .ok_or(TopoError::Precondition("remove_fillet: support normal"))?;
        let pa = self
            .face_outer_loop_points(fa)
            .first()
            .copied()
            .ok_or(TopoError::Precondition("remove_fillet: support point"))?;
        let pb = self
            .face_outer_loop_points(fb)
            .first()
            .copied()
            .ok_or(TopoError::Precondition("remove_fillet: support point"))?;
        let dir = na
            .cross(nb)
            .try_normalize()
            .ok_or(TopoError::Precondition("remove_fillet: parallel supports"))?;
        let c = na.dot(nb);
        let denom = 1.0 - c * c;
        if denom.abs() < 1e-12 {
            return Err(TopoError::Precondition("remove_fillet: parallel supports"));
        }
        let da = na.dot(pa);
        let db = nb.dot(pb);
        let es_pt = na * ((da - db * c) / denom) + nb * ((db - da * c) / denom);
        let project = |p: Vec3| es_pt + dir * ((p - es_pt).dot(dir));

        let (sa0, sa1) = self.edges.get(sa_e).ok_or(TopoError::StaleKey)?.bounds;
        let (sb0, sb1) = self.edges.get(sb_e).ok_or(TopoError::StaleKey)?.bounds;
        let shares_arc = |u: crate::entity::VertexKey, w: crate::entity::VertexKey| -> bool {
            arcs.iter().any(|&(ae, _)| {
                let (x, y) = self.edges.get(ae).map(|ed| ed.bounds).unwrap_or((u, u));
                (x == u && y == w) || (x == w && y == u)
            })
        };
        let (sb_at0, sb_at1) = if shares_arc(sa0, sb0) {
            (sb0, sb1)
        } else if shares_arc(sa0, sb1) {
            (sb1, sb0)
        } else {
            let p_sa0 = self.vertices.get(sa0).ok_or(TopoError::StaleKey)?.point;
            let d0 = (self.vertices.get(sb0).ok_or(TopoError::StaleKey)?.point - p_sa0).norm();
            let d1 = (self.vertices.get(sb1).ok_or(TopoError::StaleKey)?.point - p_sa0).norm();
            if d0 <= d1 { (sb0, sb1) } else { (sb1, sb0) }
        };

        let mut b = self.clone();
        for (va, vb) in [(sa0, sb_at0), (sa1, sb_at1)] {
            let pv = b.vertices.get(va).ok_or(TopoError::StaleKey)?.point;
            let target = project(pv);
            for v in [va, vb] {
                if let Some(vx) = b.vertices.get_mut(v) {
                    vx.point = target;
                }
            }
        }

        b.kef(sa_e)
            .map_err(|_| TopoError::Precondition("remove_fillet: spring kef failed"))?;

        for &(arc_e, _) in &arcs {
            b.fuse_zero_length_edge(arc_e)
                .map_err(|_| TopoError::Precondition("remove_fillet: arc fuse failed"))?;
        }

        let (sv0, sv1) = b.edges.get(sb_e).ok_or(TopoError::StaleKey)?.bounds;
        let p0 = b.vertices.get(sv0).ok_or(TopoError::StaleKey)?.point;
        let p1 = b.vertices.get(sv1).ok_or(TopoError::StaleKey)?.point;
        if let Ok(line) = Line3::new(p0, p1 - p0) {
            b.attach_edge_curve(sb_e, Curve3::Line(line), true);
        }

        b.validate()
            .map_err(|_| TopoError::Precondition("remove_fillet: result invalid"))?;
        Ok(b)
    }
}

/// The analytic data of a VARIABLE-radius (linear r0 -> r1) rolling-
/// ball fillet on a plane-plane edge (parity item 48, rung 1). With a
/// linearly varying radius, each offset "plane" tilts but stays a
/// PLANE (the offset distance is linear in position), so the spine is
/// still a straight line; the envelope of the spheres is an exact
/// CONE (half-angle asin(dr/ds) about the spine, perpendicular radius
/// rho/cos(alpha)); and the tangency loci on the supports stay
/// straight lines. The whole constant-radius rung-1 story generalizes
/// without leaving the analytic island.
#[derive(Clone, Debug)]
pub struct VariableEdgeBlend {
    pub spine: Line3,
    pub spring_a: Line3,
    pub spring_b: Line3,
    /// The exact blend surface: a cone about the spine.
    pub surface: keel_geom::surface::Cone3,
    /// Sphere radius at the edge's two ends (bounds.0, bounds.1).
    pub r: (f64, f64),
}

impl Body {
    /// Generate the exact-cone variable-radius blend for a convex or
    /// concave plane-plane `edge`, the ball radius varying linearly
    /// from `r0` at bounds.0 to `r1` at bounds.1 (item 48 rung 1).
    /// `r0 == r1` belongs to `blend_cylinder_for_edge`.
    pub fn blend_cone_for_edge(
        &self,
        edge: EdgeKey,
        r0: f64,
        r1: f64,
    ) -> Result<VariableEdgeBlend, TopoError> {
        let ok = r0.is_finite() && r0 > 0.0 && r1.is_finite() && r1 > 0.0;
        if !ok {
            return Err(TopoError::Precondition("blend: radii must be positive"));
        }
        if (r1 - r0).abs() < 1e-12 {
            return Err(TopoError::Precondition(
                "blend: constant radius belongs to the cylinder rung",
            ));
        }
        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return Err(TopoError::Precondition("blend: edge needs two faces"));
        }
        for &f in &faces {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition(
                    "blend: non-planar support (follow-up)",
                ));
            }
        }
        let n1 = self
            .face_outward_normal(faces[0])
            .ok_or(TopoError::Precondition("blend: face normal"))?;
        let n2 = self
            .face_outward_normal(faces[1])
            .ok_or(TopoError::Precondition("blend: face normal"))?;
        let q1 = self
            .face_outer_loop_points(faces[0])
            .first()
            .copied()
            .ok_or(TopoError::Precondition("blend: face point"))?;
        let q2 = self
            .face_outer_loop_points(faces[1])
            .first()
            .copied()
            .ok_or(TopoError::Precondition("blend: face point"))?;
        let (va, vb) = self.edges.get(edge).ok_or(TopoError::StaleKey)?.bounds;
        let pa = self.vertices.get(va).ok_or(TopoError::StaleKey)?.point;
        let pb = self.vertices.get(vb).ok_or(TopoError::StaleKey)?.point;
        let len = (pb - pa).norm();
        let e = (pb - pa)
            .try_normalize()
            .ok_or(TopoError::Precondition("blend: degenerate edge"))?;
        let k = (r1 - r0) / len;
        let convex = self
            .edge_is_convex(edge)
            .ok_or(TopoError::Precondition("blend: cannot determine convexity"))?;
        let off_sign = if convex { -1.0 } else { 1.0 };
        // Tilted offset planes: n.x = d + off_sign * r(x) with
        // r(x) = r0 + k (x - pa).e  =>  (n - off_sign k e).x = d + off_sign (r0 - k pa.e).
        let m1 = n1 - e * (off_sign * k);
        let m2 = n2 - e * (off_sign * k);
        let c1 = n1.dot(q1) + off_sign * (r0 - k * pa.dot(e));
        let c2 = n2.dot(q2) + off_sign * (r0 - k * pa.dot(e));
        let d = m1.cross(m2);
        let dd = d.dot(d);
        if dd < 1e-18 {
            return Err(TopoError::Precondition("blend: parallel offset planes"));
        }
        let sp = (m2.cross(d) * c1 + d.cross(m1) * c2) * (1.0 / dd);
        let u = d
            .try_normalize()
            .ok_or(TopoError::Precondition("blend: degenerate spine"))?;
        // Sphere radius along the spine: rho(tau) = rho0 + g tau.
        let rho_at = |x: Vec3| r0 + k * (x - pa).dot(e);
        let rho0 = rho_at(sp);
        let g = k * u.dot(e);
        if g.abs() < 1e-12 || g.abs() >= 1.0 {
            return Err(TopoError::Precondition("blend: degenerate cone slope"));
        }
        // Orient the axis toward growing radius.
        let (u, g) = if g > 0.0 { (u, g) } else { (u * -1.0, -g) };
        let alpha = g.asin();
        let frame =
            Frame3::from_z(sp, u).map_err(|_| TopoError::Precondition("blend: cone frame"))?;
        let surface = keel_geom::surface::Cone3 {
            frame,
            radius: rho0 / alpha.cos(),
            half_angle: alpha,
        };
        // Tangency loci: touch(tau) = spine(tau) - off_sign * n * rho(tau),
        // linear in tau -> straight spring lines.
        let touch = |n: Vec3, t: f64| {
            let c = sp + u * t;
            c - n * (off_sign * rho_at(c))
        };
        let (a0, a1) = (touch(n1, 0.0), touch(n1, 1.0));
        let (b0, b1) = (touch(n2, 0.0), touch(n2, 1.0));
        let spring_a = Line3::new(a0, a1 - a0)
            .map_err(|_| TopoError::Precondition("blend: degenerate spring"))?;
        let spring_b = Line3::new(b0, b1 - b0)
            .map_err(|_| TopoError::Precondition("blend: degenerate spring"))?;
        Ok(VariableEdgeBlend {
            spine: Line3::new(sp, u).map_err(|_| TopoError::Precondition("blend: spine"))?,
            spring_a,
            spring_b,
            surface,
            r: (r0, r1),
        })
    }

    /// Round a convex/concave plane-plane `edge` with a VARIABLE-radius
    /// rolling-ball fillet, r varying linearly from `r0` at the edge's
    /// first vertex to `r1` at its second (parity item 48, rung 1: the
    /// exact-cone blend; see `blend_cone_for_edge`). Same trim-and-
    /// stitch surgery as `fillet_edge`, with the end arcs the EXACT
    /// ellipses where the cone meets each cap plane.
    pub fn fillet_edge_variable(&self, edge: EdgeKey, r0: f64, r1: f64) -> Result<Body, TopoError> {
        if (r1 - r0).abs() < 1e-12 {
            return self.fillet_edge(edge, r0);
        }
        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return Err(TopoError::Precondition("fillet: edge needs two faces"));
        }
        let convex = self.edge_is_convex(edge).unwrap_or(true);
        let blend = self.blend_cone_for_edge(edge, r0, r1)?;
        let (f1, f2) = (faces[0], faces[1]);
        let (va_k, vb_k) = self.edges.get(edge).ok_or(TopoError::StaleKey)?.bounds;

        let mut b = self.clone();
        let n1 = b
            .face_outward_normal(f1)
            .ok_or(TopoError::Precondition("fillet: face normal"))?;
        let n2 = b
            .face_outward_normal(f2)
            .ok_or(TopoError::Precondition("fillet: face normal"))?;
        let (spring_a_edge, strip1, f1k, aa, ab) =
            b.imprint_spring_line(f1, edge, va_k, vb_k, &blend.spring_a, n1)?;
        let (spring_b_edge, strip2, _f2k, ba, bb) =
            b.imprint_spring_line(f2, edge, va_k, vb_k, &blend.spring_b, n2)?;

        // Split each cap along the EXACT cone/cap-plane ellipse arc.
        let cone = blend.surface.clone();
        let split_cap = |b: &mut Body,
                         v_corner: crate::entity::VertexKey,
                         a_end: crate::entity::VertexKey,
                         b_end: crate::entity::VertexKey|
         -> Result<(), TopoError> {
            let cap = b
                .faces_at_vertex(v_corner)
                .into_iter()
                .find(|f| *f != strip1 && *f != strip2)
                .ok_or(TopoError::Precondition("fillet: no cap face"))?;
            let cap_n = b
                .face_outward_normal(cap)
                .ok_or(TopoError::Precondition("fillet: cap normal"))?;
            let cap_p = b
                .vertices
                .get(v_corner)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let ell = cone_plane_ellipse(&cone, cap_p, cap_n)
                .ok_or(TopoError::Precondition("fillet: cap ellipse"))?;
            b.split_blend_cap(cap, a_end, b_end, Curve3::Ellipse(ell))?;
            Ok(())
        };
        split_cap(&mut b, va_k, aa, ba)?;
        split_cap(&mut b, vb_k, ab, bb)?;

        // Dissolve the corner fragments (identical to fillet_edge).
        b.kef(edge)?;
        let e_a = b
            .edge_between(aa, va_k)
            .ok_or(TopoError::Precondition("fillet: no A spring stub"))?;
        b.kef(e_a)?;
        let spur_a = b
            .edge_between(va_k, ba)
            .ok_or(TopoError::Precondition("fillet: no A spur"))?;
        b.kev(spur_a)?;
        let e_b = b
            .edge_between(ab, vb_k)
            .ok_or(TopoError::Precondition("fillet: no B spring stub"))?;
        b.kef(e_b)?;
        let spur_b = b
            .edge_between(vb_k, bb)
            .ok_or(TopoError::Precondition("fillet: no B spur"))?;
        b.kev(spur_b)?;

        let blend_face = b
            .faces_around_edge(spring_a_edge)
            .into_iter()
            .find(|f| *f != f1k)
            .ok_or(TopoError::Precondition("fillet: no blend face"))?;
        b.attach_face_surface(
            blend_face,
            SurfaceGeom::Analytic(Surface3::Cone(blend.surface.clone())),
            convex,
        );
        b.attach_edge_curve(spring_a_edge, Curve3::Line(blend.spring_a), true);
        b.attach_edge_curve(spring_b_edge, Curve3::Line(blend.spring_b), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("fillet: result invalid"))?;
        // DECLINE-never-WRONG floor: a fillet whose surgery leaves the analytic
        // `mass_properties` grossly inconsistent with the tessellated volume (the
        // blend-face/trim over-count -- a freshly created face integrating wrong
        // while topology stays valid; realsoak seed 11400715918834829014) must
        // DECLINE, never hand back a body whose reported volume is wrong. The
        // mesh is the trustworthy witness (a filleted body's curved chordal
        // deficit is well under 1%); a >25% gap is the integrator failing, which
        // is exactly the soak oracle's curved-WRONG criterion, so the kernel
        // declines precisely what the oracle would flag. (The real fix -- correct
        // the surgery's face orientation so these PASS -- is the follow-up.)
        if let Ok(mp) = b.mass_properties() {
            let mesh = b.mesh_volume();
            let denom = mp.volume.abs().max(mesh.abs());
            if mp.volume.is_finite()
                && mesh.is_finite()
                && denom > 1e-9
                && (mp.volume - mesh).abs() / denom > 0.25
            {
                return Err(TopoError::Precondition(
                    "fillet: analytic/mesh volume inconsistent (mass-integration follow-up)",
                ));
            }
        }
        // VOLUME-DIRECTION guard (DECLINE-never-WRONG floor): a CONVEX fillet
        // REMOVES material; a CONCAVE one ADDS it. A result that moves the volume
        // the WRONG way is a mis-stitched SELF-CONSISTENT-wrong (mass==mesh both
        // wrong -- the WF279 corner over-volume), which the mass==mesh gate above
        // cannot catch. `convex` is the fillet's own build direction, so a correct
        // fillet never trips this. (Correcting the stitch so it PASSES is a follow-up.)
        if let (Ok(before), Ok(after)) = (self.mass_properties(), b.mass_properties()) {
            let delta = after.volume - before.volume;
            if if convex { delta > 1e-6 } else { delta < -1e-6 } {
                return Err(TopoError::Precondition(
                    "fillet: result changed volume the wrong way (mis-stitch guard)",
                ));
            }
        }
        Ok(b)
    }

    /// Blend a plane-plane `edge` with a G2 (curvature-continuous)
    /// cross-section (parity item 60): springs set back `d` along each
    /// support; the section is a QUINTIC Bezier whose first three and
    /// last three control points are COLLINEAR along the in-plane
    /// tangent directions, so the section's curvature is ZERO at both
    /// springs -- matching the planar supports' zero normal curvature
    /// exactly (true G2, unlike the G1 circular fillet whose curvature
    /// jumps from 0 to 1/r at the spring). `fullness` in (0, 0.5]
    /// scales the collinear leg length as a fraction of `d`. The blend
    /// face carries the exact degree-5x1 strip; cap arcs are the same
    /// quintic per cap plane.
    pub fn fillet_edge_g2(&self, edge: EdgeKey, d: f64, fullness: f64) -> Result<Body, TopoError> {
        let ok =
            d.is_finite() && d > 0.0 && fullness.is_finite() && fullness > 0.0 && fullness <= 0.5;
        if !ok {
            return Err(TopoError::Precondition("g2: bad setback/fullness"));
        }
        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return Err(TopoError::Precondition("g2: edge needs two faces"));
        }
        for &f in &faces {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition(
                    "g2: non-planar support (follow-up)",
                ));
            }
        }
        let convex = self.edge_is_convex(edge).unwrap_or(true);
        let (f1, f2) = (faces[0], faces[1]);
        let n1 = self
            .face_outward_normal(f1)
            .ok_or(TopoError::Precondition("g2: face normal"))?;
        let n2 = self
            .face_outward_normal(f2)
            .ok_or(TopoError::Precondition("g2: face normal"))?;
        let (va_k, vb_k) = self.edges.get(edge).ok_or(TopoError::StaleKey)?.bounds;
        let pa = self.vertices.get(va_k).ok_or(TopoError::StaleKey)?.point;
        let pb = self.vertices.get(vb_k).ok_or(TopoError::StaleKey)?.point;
        let e = (pb - pa)
            .try_normalize()
            .ok_or(TopoError::Precondition("g2: degenerate edge"))?;
        let away = |np: Vec3, nq: Vec3| -> Result<Vec3, TopoError> {
            let u = e
                .cross(np)
                .try_normalize()
                .ok_or(TopoError::Precondition("g2: degenerate setback"))?;
            let s = if convex { 1.0 } else { -1.0 };
            Ok(if u.dot(nq) * s > 0.0 { u * -1.0 } else { u })
        };
        let u_a = away(n1, n2)?;
        let u_b = away(n2, n1)?;
        let lam = fullness * d;
        // Quintic section control rows at each end of the edge: the
        // first/last three collinear -> zero curvature at the springs.
        let section = |base: Vec3| -> [Vec3; 6] {
            let sa = base + u_a * d;
            let sb = base + u_b * d;
            [
                sa,
                sa - u_a * lam,
                sa - u_a * (2.0 * lam),
                sb - u_b * (2.0 * lam),
                sb - u_b * lam,
                sb,
            ]
        };
        let (sec0, sec1) = (section(pa), section(pb));
        let (sa0, sa1) = (sec0[0], sec1[0]);
        let (sb0, sb1) = (sec0[5], sec1[5]);
        let spring_a =
            Line3::new(sa0, sa1 - sa0).map_err(|_| TopoError::Precondition("g2: spring a"))?;
        let spring_b =
            Line3::new(sb0, sb1 - sb0).map_err(|_| TopoError::Precondition("g2: spring b"))?;
        let mut net = Vec::with_capacity(12);
        for k in 0..6 {
            net.push(sec0[k]);
            net.push(sec1[k]);
        }
        let strip = keel_geom::nurbs_surface::NurbsSurface::new(
            5,
            1,
            vec![0.0; 6].into_iter().chain(vec![1.0; 6]).collect(),
            vec![0.0, 0.0, 1.0, 1.0],
            net,
            None,
        )
        .map_err(|_| TopoError::Precondition("g2: bad strip"))?;

        let mut b = self.clone();
        let (spring_a_edge, strip1, f1k, aa, ab) =
            b.imprint_spring_line(f1, edge, va_k, vb_k, &spring_a, n1)?;
        let (spring_b_edge, strip2, _f2k, ba, bb) =
            b.imprint_spring_line(f2, edge, va_k, vb_k, &spring_b, n2)?;

        let split_cap = |b: &mut Body,
                         v_corner: crate::entity::VertexKey,
                         a_end: crate::entity::VertexKey,
                         b_end: crate::entity::VertexKey|
         -> Result<(), TopoError> {
            let cap = b
                .faces_at_vertex(v_corner)
                .into_iter()
                .find(|f| *f != strip1 && *f != strip2)
                .ok_or(TopoError::Precondition("g2: no cap face"))?;
            let corner = b
                .vertices
                .get(v_corner)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let sec = section(corner);
            let arc = keel_geom::nurbs_curve::NurbsCurve::new(
                5,
                vec![0.0; 6].into_iter().chain(vec![1.0; 6]).collect(),
                sec.to_vec(),
                None,
            )
            .map_err(|_| TopoError::Precondition("g2: bad cap arc"))?;
            b.split_blend_cap(cap, a_end, b_end, Curve3::Nurbs(arc))?;
            Ok(())
        };
        split_cap(&mut b, va_k, aa, ba)?;
        split_cap(&mut b, vb_k, ab, bb)?;

        b.kef(edge)?;
        let e_a = b
            .edge_between(aa, va_k)
            .ok_or(TopoError::Precondition("g2: no A spring stub"))?;
        b.kef(e_a)?;
        let spur_a = b
            .edge_between(va_k, ba)
            .ok_or(TopoError::Precondition("g2: no A spur"))?;
        b.kev(spur_a)?;
        let e_b = b
            .edge_between(ab, vb_k)
            .ok_or(TopoError::Precondition("g2: no B spring stub"))?;
        b.kef(e_b)?;
        let spur_b = b
            .edge_between(vb_k, bb)
            .ok_or(TopoError::Precondition("g2: no B spur"))?;
        b.kev(spur_b)?;

        let blend_face = b
            .faces_around_edge(spring_a_edge)
            .into_iter()
            .find(|f| *f != f1k)
            .ok_or(TopoError::Precondition("g2: no blend face"))?;
        b.attach_face_surface(blend_face, SurfaceGeom::Nurbs(strip), convex);
        b.attach_edge_curve(spring_a_edge, Curve3::Line(spring_a), true);
        b.attach_edge_curve(spring_b_edge, Curve3::Line(spring_b), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("g2: result invalid"))?;
        Ok(b)
    }

    /// Blend a plane-plane `edge` with a CONIC cross-section (parity
    /// item 49): springs set back `d` along each support from the
    /// edge, the section a rational quadratic with the shoulder ON the
    /// old sharp edge and weight `w` -- the chamfer-to-circle
    /// continuum. w -> 0 flattens toward the chamfer chord; for
    /// PERPENDICULAR supports w = sqrt(2)/2 is the EXACT circular
    /// fillet of radius d (the oracle); larger w hugs the sharp
    /// corner. The blend face carries the exact rational strip
    /// (degree 2 x 1 NURBS); the end arcs are the same conic in each
    /// cap plane. G2/curvature-continuous sections (item 60) stay a
    /// follow-up; `w` controls fullness, not curvature matching.
    pub fn fillet_edge_conic(&self, edge: EdgeKey, d: f64, w: f64) -> Result<Body, TopoError> {
        let ok = d.is_finite() && d > 0.0 && w.is_finite() && w > 0.0;
        if !ok {
            return Err(TopoError::Precondition("conic: bad setback/weight"));
        }
        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return Err(TopoError::Precondition("conic: edge needs two faces"));
        }
        for &f in &faces {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition(
                    "conic: non-planar support (follow-up)",
                ));
            }
        }
        let convex = self.edge_is_convex(edge).unwrap_or(true);
        let (f1, f2) = (faces[0], faces[1]);
        let n1 = self
            .face_outward_normal(f1)
            .ok_or(TopoError::Precondition("conic: face normal"))?;
        let n2 = self
            .face_outward_normal(f2)
            .ok_or(TopoError::Precondition("conic: face normal"))?;
        let (va_k, vb_k) = self.edges.get(edge).ok_or(TopoError::StaleKey)?.bounds;
        let pa = self.vertices.get(va_k).ok_or(TopoError::StaleKey)?.point;
        let pb = self.vertices.get(vb_k).ok_or(TopoError::StaleKey)?.point;
        let e = (pb - pa)
            .try_normalize()
            .ok_or(TopoError::Precondition("conic: degenerate edge"))?;
        // In-face setback directions: in plane A, perpendicular to the
        // edge, pointing AWAY from support B's outward side (convex; the
        // reverse for concave).
        let away = |np: Vec3, nq: Vec3| -> Result<Vec3, TopoError> {
            let u = e
                .cross(np)
                .try_normalize()
                .ok_or(TopoError::Precondition("conic: degenerate setback"))?;
            // Convex: the setback moves AWAY from the other support's
            // outward side (u . nq < 0); concave: toward it.
            let s = if convex { 1.0 } else { -1.0 };
            Ok(if u.dot(nq) * s > 0.0 { u * -1.0 } else { u })
        };
        let u_a = away(n1, n2)?;
        let u_b = away(n2, n1)?;
        let (sa0, sa1) = (pa + u_a * d, pb + u_a * d);
        let (sb0, sb1) = (pa + u_b * d, pb + u_b * d);
        let spring_a =
            Line3::new(sa0, sa1 - sa0).map_err(|_| TopoError::Precondition("conic: spring a"))?;
        let spring_b =
            Line3::new(sb0, sb1 - sb0).map_err(|_| TopoError::Precondition("conic: spring b"))?;
        // The rational strip: degree 2 section x degree 1 along the
        // edge, shoulder row on the old sharp edge with weight w.
        let strip = keel_geom::nurbs_surface::NurbsSurface::new(
            2,
            1,
            vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            vec![0.0, 0.0, 1.0, 1.0],
            vec![sa0, sa1, pa, pb, sb0, sb1],
            Some(vec![1.0, 1.0, w, w, 1.0, 1.0]),
        )
        .map_err(|_| TopoError::Precondition("conic: bad strip"))?;

        let mut b = self.clone();
        let (spring_a_edge, strip1, f1k, aa, ab) =
            b.imprint_spring_line(f1, edge, va_k, vb_k, &spring_a, n1)?;
        let (spring_b_edge, strip2, _f2k, ba, bb) =
            b.imprint_spring_line(f2, edge, va_k, vb_k, &spring_b, n2)?;

        // Split each cap along the conic section arc (the same rational
        // quadratic, in that cap plane, shoulder at the old corner).
        let split_cap = |b: &mut Body,
                         v_corner: crate::entity::VertexKey,
                         a_end: crate::entity::VertexKey,
                         b_end: crate::entity::VertexKey|
         -> Result<(), TopoError> {
            let cap = b
                .faces_at_vertex(v_corner)
                .into_iter()
                .find(|f| *f != strip1 && *f != strip2)
                .ok_or(TopoError::Precondition("conic: no cap face"))?;
            let corner = b
                .vertices
                .get(v_corner)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let qa = b
                .vertices
                .get(a_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let qb = b
                .vertices
                .get(b_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let arc = keel_geom::nurbs_curve::NurbsCurve::new(
                2,
                vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                vec![qa, corner, qb],
                Some(vec![1.0, w, 1.0]),
            )
            .map_err(|_| TopoError::Precondition("conic: bad cap arc"))?;
            b.split_blend_cap(cap, a_end, b_end, Curve3::Nurbs(arc))?;
            Ok(())
        };
        split_cap(&mut b, va_k, aa, ba)?;
        split_cap(&mut b, vb_k, ab, bb)?;

        // Dissolve the corner fragments (the standard surgery).
        b.kef(edge)?;
        let e_a = b
            .edge_between(aa, va_k)
            .ok_or(TopoError::Precondition("conic: no A spring stub"))?;
        b.kef(e_a)?;
        let spur_a = b
            .edge_between(va_k, ba)
            .ok_or(TopoError::Precondition("conic: no A spur"))?;
        b.kev(spur_a)?;
        let e_b = b
            .edge_between(ab, vb_k)
            .ok_or(TopoError::Precondition("conic: no B spring stub"))?;
        b.kef(e_b)?;
        let spur_b = b
            .edge_between(vb_k, bb)
            .ok_or(TopoError::Precondition("conic: no B spur"))?;
        b.kev(spur_b)?;

        let blend_face = b
            .faces_around_edge(spring_a_edge)
            .into_iter()
            .find(|f| *f != f1k)
            .ok_or(TopoError::Precondition("conic: no blend face"))?;
        b.attach_face_surface(blend_face, SurfaceGeom::Nurbs(strip), convex);
        b.attach_edge_curve(spring_a_edge, Curve3::Line(spring_a), true);
        b.attach_edge_curve(spring_b_edge, Curve3::Line(spring_b), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("conic: result invalid"))?;
        Ok(b)
    }

    /// Blend to a HOLD LINE (parity item 54, the parallel-hold rung):
    /// the spring on the hold support is PINNED to the line `setback`
    /// in from the edge; the radius FLOATS to keep the ball tangent to
    /// the other support. For a hold line parallel to the edge between
    /// planar supports the floating radius is CLOSED FORM: with the
    /// ball centre at hold - n_h r, tangency to the other plane gives
    /// r (1 - n_h . n_o) = dist(hold, other plane), so the blend is
    /// still an exact cylinder and the standard surgery applies.
    /// `hold_on_first` picks which adjacent face carries the hold.
    /// Curved / non-parallel holds and concave edges are follow-ups.
    pub fn fillet_edge_hold_line(
        &self,
        edge: EdgeKey,
        hold_on_first: bool,
        setback: f64,
    ) -> Result<Body, TopoError> {
        if !(setback.is_finite() && setback > 0.0) {
            return Err(TopoError::Precondition("hold: bad setback"));
        }
        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return Err(TopoError::Precondition("hold: edge needs two faces"));
        }
        for &f in &faces {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition(
                    "hold: non-planar support (follow-up)",
                ));
            }
        }
        let convex = self.edge_is_convex(edge).unwrap_or(true);
        if !convex {
            return Err(TopoError::Precondition("hold: concave edge (follow-up)"));
        }
        let (fh, fo) = if hold_on_first {
            (faces[0], faces[1])
        } else {
            (faces[1], faces[0])
        };
        let nh = self
            .face_outward_normal(fh)
            .ok_or(TopoError::Precondition("hold: face normal"))?;
        let no = self
            .face_outward_normal(fo)
            .ok_or(TopoError::Precondition("hold: face normal"))?;
        let (va_k, vb_k) = self.edges.get(edge).ok_or(TopoError::StaleKey)?.bounds;
        let pa = self.vertices.get(va_k).ok_or(TopoError::StaleKey)?.point;
        let pb = self.vertices.get(vb_k).ok_or(TopoError::StaleKey)?.point;
        let e = (pb - pa)
            .try_normalize()
            .ok_or(TopoError::Precondition("hold: degenerate edge"))?;
        // Hold line: `setback` in from the edge along the hold face
        // (away from the other support's outward side).
        let u_h = {
            let u = e
                .cross(nh)
                .try_normalize()
                .ok_or(TopoError::Precondition("hold: degenerate setback"))?;
            if u.dot(no) > 0.0 { u * -1.0 } else { u }
        };
        let h0 = pa + u_h * setback;
        let h1 = pb + u_h * setback;
        // Floating radius: centre = hold - nh r (into the material);
        // tangency to the other plane: d_o - centre.no = r.
        let d_o = no.dot(pa); // the edge lies on the other plane
        let gap = d_o - no.dot(h0);
        let denom = 1.0 - nh.dot(no);
        if denom.abs() < 1e-12 || gap / denom <= 0.0 {
            return Err(TopoError::Precondition("hold: no tangent ball"));
        }
        let r = gap / denom;
        let c0 = h0 - nh * r;
        let c1 = h1 - nh * r;
        let spine = Line3::new(c0, c1 - c0).map_err(|_| TopoError::Precondition("hold: spine"))?;
        let (sb0, sb1) = (c0 + no * r, c1 + no * r);
        let spring_h =
            Line3::new(h0, h1 - h0).map_err(|_| TopoError::Precondition("hold: spring h"))?;
        let spring_o =
            Line3::new(sb0, sb1 - sb0).map_err(|_| TopoError::Precondition("hold: spring o"))?;
        let frame = Frame3::from_z(c0, spine.dir)
            .map_err(|_| TopoError::Precondition("hold: cylinder frame"))?;
        let surface = Cylinder3 { frame, radius: r };

        // The standard surgery, hold face first.
        let mut b = self.clone();
        let (spring_h_edge, strip1, fhk, aa, ab) =
            b.imprint_spring_line(fh, edge, va_k, vb_k, &spring_h, nh)?;
        let (spring_o_edge, strip2, _fok, ba, bb) =
            b.imprint_spring_line(fo, edge, va_k, vb_k, &spring_o, no)?;
        let split_cap = |b: &mut Body,
                         v_corner: crate::entity::VertexKey,
                         a_end: crate::entity::VertexKey,
                         b_end: crate::entity::VertexKey|
         -> Result<(), TopoError> {
            let cap = b
                .faces_at_vertex(v_corner)
                .into_iter()
                .find(|f| *f != strip1 && *f != strip2)
                .ok_or(TopoError::Precondition("hold: no cap face"))?;
            let pc = b
                .vertices
                .get(v_corner)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let centre = c0 + spine.dir * ((pc - c0).dot(spine.dir));
            let pa_end = b
                .vertices
                .get(a_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let ex = (pa_end - centre)
                .try_normalize()
                .ok_or(TopoError::Precondition("hold: arc axis"))?;
            let arc = keel_geom::curve::Circle3::new(centre, ex, spine.dir.cross(ex), r)
                .map_err(|_| TopoError::Precondition("hold: bad arc"))?;
            b.split_blend_cap(cap, a_end, b_end, Curve3::Circle(arc))?;
            Ok(())
        };
        split_cap(&mut b, va_k, aa, ba)?;
        split_cap(&mut b, vb_k, ab, bb)?;

        b.kef(edge)?;
        let e_a = b
            .edge_between(aa, va_k)
            .ok_or(TopoError::Precondition("hold: no A spring stub"))?;
        b.kef(e_a)?;
        let spur_a = b
            .edge_between(va_k, ba)
            .ok_or(TopoError::Precondition("hold: no A spur"))?;
        b.kev(spur_a)?;
        let e_b = b
            .edge_between(ab, vb_k)
            .ok_or(TopoError::Precondition("hold: no B spring stub"))?;
        b.kef(e_b)?;
        let spur_b = b
            .edge_between(vb_k, bb)
            .ok_or(TopoError::Precondition("hold: no B spur"))?;
        b.kev(spur_b)?;

        let blend_face = b
            .faces_around_edge(spring_h_edge)
            .into_iter()
            .find(|f| *f != fhk)
            .ok_or(TopoError::Precondition("hold: no blend face"))?;
        b.attach_face_surface(
            blend_face,
            SurfaceGeom::Analytic(Surface3::Cylinder(surface)),
            convex,
        );
        b.attach_edge_curve(spring_h_edge, Curve3::Line(spring_h), true);
        b.attach_edge_curve(spring_o_edge, Curve3::Line(spring_o), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("hold: result invalid"))?;
        Ok(b)
    }

    /// FACE-FACE blend (parity item 50, the parallel-supports rung):
    /// roll the ball between two PARALLEL planar faces that do not
    /// share an edge, consuming the `wall` face joining them -- the
    /// rounded-end slab. The radius is FORCED to half the gap (the
    /// only ball tangent to both); the blend is the exact half-
    /// cylinder along the wall midline. General face-face
    /// (non-parallel supports, free radius, marched spine) is the
    /// follow-up; this rung's spine is a line by symmetry.
    pub fn blend_face_face(&self, wall: crate::entity::FaceKey) -> Result<Body, TopoError> {
        let wall_edges = self.face_edge_set(wall);
        if wall_edges.len() != 4 {
            return Err(TopoError::Precondition("faceface: wall needs 4 edges"));
        }
        let mut nbrs: Vec<(crate::entity::FaceKey, EdgeKey, Vec3)> = Vec::new();
        for &e in &wall_edges {
            let Some(nb) = self.faces_around_edge(e).into_iter().find(|&f| f != wall) else {
                continue;
            };
            let Some(n) = self.face_outward_normal(nb) else {
                continue;
            };
            nbrs.push((nb, e, n));
        }
        if nbrs.len() != 4 {
            return Err(TopoError::Precondition("faceface: wall not interior"));
        }
        let mut pair: Option<(usize, usize)> = None;
        for i in 0..4 {
            for j in (i + 1)..4 {
                if nbrs[i].2.dot(nbrs[j].2) < -1.0 + 1e-9 {
                    pair = Some((i, j));
                }
            }
        }
        let (i, j) = pair.ok_or(TopoError::Precondition(
            "faceface: no parallel opposing supports (general case is a follow-up)",
        ))?;
        let (f1, e1, n1) = nbrs[i];
        let (f2, e2, n2) = nbrs[j];
        let _ = n2;
        let p1 = self
            .face_outer_loop_points(f1)
            .first()
            .copied()
            .ok_or(TopoError::Precondition("faceface: support point"))?;
        let p2 = self
            .face_outer_loop_points(f2)
            .first()
            .copied()
            .ok_or(TopoError::Precondition("faceface: support point"))?;
        let gap = (p2 - p1).dot(n1).abs();
        if gap < 1e-9 {
            return Err(TopoError::Precondition("faceface: zero gap"));
        }
        let r = 0.5 * gap;
        let n_wall = self
            .face_outward_normal(wall)
            .ok_or(TopoError::Precondition("faceface: wall normal"))?;
        let (va1, vb1) = self.edges.get(e1).ok_or(TopoError::StaleKey)?.bounds;
        let (va2, vb2) = self.edges.get(e2).ok_or(TopoError::StaleKey)?.bounds;
        let q1a = self.vertices.get(va1).ok_or(TopoError::StaleKey)?.point;
        let q1b = self.vertices.get(vb1).ok_or(TopoError::StaleKey)?.point;
        let q2a = self.vertices.get(va2).ok_or(TopoError::StaleKey)?.point;
        let spring1 = Line3::new(q1a - n_wall * r, q1b - q1a)
            .map_err(|_| TopoError::Precondition("faceface: spring 1"))?;
        let spring2 = Line3::new(q2a - n_wall * r, q1b - q1a)
            .map_err(|_| TopoError::Precondition("faceface: spring 2"))?;
        let axis_dir = spring1.dir;
        let axis_pt = spring1.origin - n1 * r;
        let frame = Frame3::from_z(axis_pt, axis_dir)
            .map_err(|_| TopoError::Precondition("faceface: cylinder frame"))?;
        let surface = Cylinder3 { frame, radius: r };

        let mut b = self.clone();
        let (spring1_edge, strip1, f1k, aa, ab) =
            b.imprint_spring_line(f1, e1, va1, vb1, &spring1, n1)?;
        let (spring2_edge, strip2, _f2k, ba_raw, bb_raw) =
            b.imprint_spring_line(f2, e2, va2, vb2, &spring2, n2)?;
        let axis_h = |b: &Body, v: crate::entity::VertexKey| -> f64 {
            b.vertices
                .get(v)
                .map(|x| (x.point - axis_pt).dot(axis_dir))
                .unwrap_or(0.0)
        };
        // Pair the spring ends (and wall corners) per cap by axis height.
        let h_a = axis_h(&b, aa);
        let (ba, bb) = if (axis_h(&b, ba_raw) - h_a).abs() <= (axis_h(&b, bb_raw) - h_a).abs() {
            (ba_raw, bb_raw)
        } else {
            (bb_raw, ba_raw)
        };
        let corners = [va1, vb1, va2, vb2];
        let h_b = axis_h(&b, ab);
        let cap_a: Vec<_> = corners
            .iter()
            .copied()
            .filter(|&v| (axis_h(&b, v) - h_a).abs() < 1e-9)
            .collect();
        let cap_b: Vec<_> = corners
            .iter()
            .copied()
            .filter(|&v| (axis_h(&b, v) - h_b).abs() < 1e-9)
            .collect();
        if cap_a.len() != 2 || cap_b.len() != 2 {
            return Err(TopoError::Precondition("faceface: cap corner pairing"));
        }

        // Split each cap along the half-circle arc between the spring
        // ends; record the signed sweep so the OUTWARD half is taken (a
        // pi arc is direction-ambiguous from its endpoints).
        let split_cap = |b: &mut Body,
                         s1_end: crate::entity::VertexKey,
                         s2_end: crate::entity::VertexKey|
         -> Result<(), TopoError> {
            let cap = b
                .faces_at_vertex(s1_end)
                .into_iter()
                .find(|f| {
                    *f != strip1 && *f != strip2 && *f != f1k && {
                        b.faces_at_vertex(s2_end).contains(f)
                    }
                })
                .ok_or(TopoError::Precondition("faceface: no cap face"))?;
            let p_end = b
                .vertices
                .get(s1_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let centre = axis_pt + axis_dir * ((p_end - axis_pt).dot(axis_dir));
            let ex = (p_end - centre)
                .try_normalize()
                .ok_or(TopoError::Precondition("faceface: arc axis"))?;
            let ey = axis_dir.cross(ex);
            let arc = keel_geom::curve::Circle3::new(centre, ex, ey, r)
                .map_err(|_| TopoError::Precondition("faceface: bad arc"))?;
            let new_edge = b.split_blend_cap(cap, s1_end, s2_end, Curve3::Circle(arc))?;
            let sweep = if ey.dot(n_wall) >= 0.0 {
                core::f64::consts::PI
            } else {
                -core::f64::consts::PI
            };
            let (b0, _) = b.edges.get(new_edge).ok_or(TopoError::StaleKey)?.bounds;
            let signed = if b0 == s1_end { sweep } else { -sweep };
            b.set_edge_arc_sweep(new_edge, signed);
            Ok(())
        };
        split_cap(&mut b, aa, ba)?;
        split_cap(&mut b, ab, bb)?;

        // Dissolve: strips + wall merge into one face, then each cap's
        // corner chain (stub, wall-cap edge, stub) dies.
        b.kef(e1)?;
        b.kef(e2)?;
        for (s1_end, s2_end, cs) in [(aa, ba, &cap_a), (ab, bb, &cap_b)] {
            let (c1, c2) = (cs[0], cs[1]);
            let (k1, k2) = if b.edge_between(s1_end, c1).is_some() {
                (c1, c2)
            } else {
                (c2, c1)
            };
            let stub1 = b
                .edge_between(s1_end, k1)
                .ok_or(TopoError::Precondition("faceface: no stub 1"))?;
            b.kef(stub1)?;
            let wall_cap = b
                .edge_between(k1, k2)
                .ok_or(TopoError::Precondition("faceface: no wall-cap edge"))?;
            b.kev(wall_cap)?;
            let stub2 = b
                .edge_between(k2, s2_end)
                .ok_or(TopoError::Precondition("faceface: no stub 2"))?;
            b.kev(stub2)?;
        }

        let blend_face = b
            .faces_around_edge(spring1_edge)
            .into_iter()
            .find(|f| *f != f1k)
            .ok_or(TopoError::Precondition("faceface: no blend face"))?;
        b.attach_face_surface(
            blend_face,
            SurfaceGeom::Analytic(Surface3::Cylinder(surface)),
            true,
        );
        b.attach_edge_curve(spring1_edge, Curve3::Line(spring1), true);
        b.attach_edge_curve(spring2_edge, Curve3::Line(spring2), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("faceface: result invalid"))?;
        Ok(b)
    }

    /// CLIFF-overflow blend (parity item 57; dossier 56 secs 1 and 7):
    /// when the requested radius is too wide for one support, the blend
    /// becomes HALF-TANGENT -- a radius-`r` cylinder tangent to the
    /// other support only, passing THROUGH the narrow support's far
    /// boundary edge `b` (Parasolid: "tangent to only one of the faces
    /// ... and runs along an edge in the other face"). The narrow
    /// support is consumed entirely; `b` stays SHARP, promoted to a
    /// shared edge between its outer neighbor and the blend. Exact:
    /// the center line sits on the tangent support's offset plane at
    /// distance `r` from `b` (closed-form quadratic). MVP: convex
    /// plane-plane edges, the narrow support a 4-sided face whose far
    /// edge is `b`, full-span cliff. Creeping cliffs and the smooth /
    /// notch / cap handlers are the dossier-56 follow-ups.
    pub fn fillet_edge_cliff(&self, edge: EdgeKey, radius: f64) -> Result<Body, TopoError> {
        if !(radius.is_finite() && radius > 0.0) {
            return Err(TopoError::Precondition("cliff: bad radius"));
        }
        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return Err(TopoError::Precondition("cliff: edge needs two faces"));
        }
        for &f in &faces {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition(
                    "cliff: non-planar support (follow-up)",
                ));
            }
        }
        let convex = self.edge_is_convex(edge).unwrap_or(true);
        if !convex {
            return Err(TopoError::Precondition("cliff: concave edge (follow-up)"));
        }
        let (va_k, vb_k) = self.edges.get(edge).ok_or(TopoError::StaleKey)?.bounds;
        let pa = self.vertices.get(va_k).ok_or(TopoError::StaleKey)?.point;
        let pb = self.vertices.get(vb_k).ok_or(TopoError::StaleKey)?.point;
        let e = (pb - pa)
            .try_normalize()
            .ok_or(TopoError::Precondition("cliff: degenerate edge"))?;
        // Which support is the NARROW (cliff) side: its extent
        // perpendicular to the edge is below the setback radius.
        let width_of = |f: crate::entity::FaceKey, n: Vec3| -> f64 {
            let u = e.cross(n);
            self.face_outer_loop_points(f)
                .iter()
                .map(|&p| (p - pa).dot(u).abs())
                .fold(0.0f64, f64::max)
        };
        let n0 = self
            .face_outward_normal(faces[0])
            .ok_or(TopoError::Precondition("cliff: face normal"))?;
        let n1 = self
            .face_outward_normal(faces[1])
            .ok_or(TopoError::Precondition("cliff: face normal"))?;
        let (w0, w1) = (width_of(faces[0], n0), width_of(faces[1], n1));
        let (f_t, n_t, f_c, n_c, w_c) = if w0 < radius && w1 >= radius {
            (faces[1], n1, faces[0], n0, w0)
        } else if w1 < radius && w0 >= radius {
            (faces[0], n0, faces[1], n1, w1)
        } else if w0 >= radius && w1 >= radius {
            return Err(TopoError::Precondition(
                "cliff: no overflow at this radius (use fillet_edge)",
            ));
        } else {
            return Err(TopoError::Precondition(
                "cliff: both supports overflow (notch territory, follow-up)",
            ));
        };
        // The cliff edge b: the narrow face's far boundary edge.
        let b_edge = self
            .face_edge_set(f_c)
            .into_iter()
            .find(|&be| {
                if be == edge {
                    return false;
                }
                let Some(ed) = self.edges.get(be) else {
                    return false;
                };
                ed.bounds.0 != va_k
                    && ed.bounds.0 != vb_k
                    && ed.bounds.1 != va_k
                    && ed.bounds.1 != vb_k
            })
            .ok_or(TopoError::Precondition(
                "cliff: no far edge on the narrow face",
            ))?;
        let (qb0, _qb1) = self.edges.get(b_edge).ok_or(TopoError::StaleKey)?.bounds;
        let b0 = self.vertices.get(qb0).ok_or(TopoError::StaleKey)?.point;
        // Center line C = pa + s u_c + t w with (C - pa).n_t = -r and
        // |C - B|^2 = r^2 in the section (B = pa + u_c w_c on b's line).
        let u_c = {
            let u = e
                .cross(n_c)
                .try_normalize()
                .ok_or(TopoError::Precondition("cliff: degenerate frame"))?;
            if (b0 - pa).dot(u) < 0.0 { u * -1.0 } else { u }
        };
        let w_dir = u_c.cross(e);
        let (a_lin, b_lin) = (u_c.dot(n_t), w_dir.dot(n_t));
        let (s_sol, t_sol) = if b_lin.abs() > 1e-9 {
            let k0 = -radius / b_lin;
            let k1 = -a_lin / b_lin;
            let qa = 1.0 + k1 * k1;
            let qb = -2.0 * w_c + 2.0 * k0 * k1;
            let qc = w_c * w_c + k0 * k0 - radius * radius;
            let disc = qb * qb - 4.0 * qa * qc;
            if disc < 0.0 {
                return Err(TopoError::Precondition("cliff: no tangent cylinder"));
            }
            let s1 = (-qb + disc.sqrt()) / (2.0 * qa);
            let s2 = (-qb - disc.sqrt()) / (2.0 * qa);
            let s = if (0.0..=w_c + radius).contains(&s1) {
                s1
            } else {
                s2
            };
            (s, k0 + k1 * s)
        } else if a_lin.abs() > 1e-9 {
            let s = -radius / a_lin;
            let t2 = radius * radius - (s - w_c) * (s - w_c);
            if t2 < 0.0 {
                return Err(TopoError::Precondition("cliff: no tangent cylinder"));
            }
            let sign = if w_dir.dot(n_c) > 0.0 { -1.0 } else { 1.0 };
            (s, sign * t2.sqrt())
        } else {
            return Err(TopoError::Precondition("cliff: degenerate supports"));
        };
        let c0 = pa + u_c * s_sol + w_dir * t_sol;
        let spring_pt = c0 + n_t * radius;
        let spring_t =
            Line3::new(spring_pt, e).map_err(|_| TopoError::Precondition("cliff: spring"))?;
        let frame =
            Frame3::from_z(c0, e).map_err(|_| TopoError::Precondition("cliff: cylinder frame"))?;
        let surface = Cylinder3 { frame, radius };

        let mut b = self.clone();
        let (spring_edge, _strip_t, ftk, aa, ab) =
            b.imprint_spring_line(f_t, edge, va_k, vb_k, &spring_t, n_t)?;
        // Per cap: split from the spring end to the EXISTING b corner
        // along the cliff arc (short span: tangent foot to b is < pi).
        let split_cap = |b: &mut Body,
                         v_corner: crate::entity::VertexKey,
                         s_end: crate::entity::VertexKey|
         -> Result<(), TopoError> {
            let pc = b
                .vertices
                .get(v_corner)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let (x0, x1) = b.edges.get(b_edge).ok_or(TopoError::StaleKey)?.bounds;
            let (p0, p1) = (
                b.vertices.get(x0).ok_or(TopoError::StaleKey)?.point,
                b.vertices.get(x1).ok_or(TopoError::StaleKey)?.point,
            );
            let b_corner = if ((p0 - pc).dot(e)).abs() <= ((p1 - pc).dot(e)).abs() {
                x0
            } else {
                x1
            };
            let cap = b
                .faces_at_vertex(v_corner)
                .into_iter()
                .find(|f| *f != f_c && *f != ftk && b.faces_at_vertex(b_corner).contains(f))
                .ok_or(TopoError::Precondition("cliff: no cap face"))?;
            let lp = b
                .faces
                .get(cap)
                .map(|f| f.loops[0])
                .ok_or(TopoError::StaleKey)?;
            let fin_a = b.fin_ending_at_vertex(lp, s_end)?;
            let fin_b = b.fin_ending_at_vertex(lp, b_corner)?;
            let split = b.split_face(fin_a, fin_b, None)?;
            if let Some(surf) = b.faces.get(cap).and_then(|f| f.surface)
                && let Some(nf) = b.faces.get_mut(split.face_new)
            {
                nf.surface = Some(surf);
            }
            let centre = c0 + e * ((pc - c0).dot(e));
            let s_pt = b
                .vertices
                .get(s_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let ex = (s_pt - centre)
                .try_normalize()
                .ok_or(TopoError::Precondition("cliff: arc axis"))?;
            let arc = keel_geom::curve::Circle3::new(centre, ex, e.cross(ex), radius)
                .map_err(|_| TopoError::Precondition("cliff: bad arc"))?;
            b.attach_edge_curve(split.edge, Curve3::Circle(arc), true);
            Ok(())
        };
        split_cap(&mut b, va_k, aa)?;
        split_cap(&mut b, vb_k, ab)?;

        // Dissolve: merge the tangent strip with the WHOLE narrow face
        // (consumed), then per cap kill the corner chain.
        b.kef(edge)?;
        for (s_end, vk) in [(aa, va_k), (ab, vb_k)] {
            let stub = b
                .edge_between(s_end, vk)
                .ok_or(TopoError::Precondition("cliff: no spring stub"))?;
            b.kef(stub)?;
            // The e-corner now hangs as a spur on the narrow face's
            // cap-side edge.
            let spur = {
                let mut found = None;
                let eks: Vec<EdgeKey> = b.edges.iter().map(|(k, _)| k).collect();
                for ek in eks {
                    let Some(ed) = b.edges.get(ek) else { continue };
                    if ed.bounds.0 == vk || ed.bounds.1 == vk {
                        found = Some(ek);
                        break;
                    }
                }
                found.ok_or(TopoError::Precondition("cliff: no corner spur"))?
            };
            b.kev(spur)?;
        }

        let blend_face = b
            .faces_around_edge(spring_edge)
            .into_iter()
            .find(|f| *f != ftk)
            .ok_or(TopoError::Precondition("cliff: no blend face"))?;
        b.attach_face_surface(
            blend_face,
            SurfaceGeom::Analytic(Surface3::Cylinder(surface)),
            true,
        );
        b.attach_edge_curve(spring_edge, Curve3::Line(spring_t), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("cliff: result invalid"))?;
        Ok(b)
    }

    /// PARTIAL-SPAN blend (parity item 55; dossier 54 Q3/Q4/Q5): round
    /// only the interior interval `[t0, t1]` of a plane-plane edge
    /// (parameters along the edge, both strictly interior). The blend
    /// tapers linearly from `radius` at `t0` to ZERO at `t1` (the
    /// feathered runout: an EXACT CONE with apex at the vanishing
    /// vertex, dossier 54 Q5); the `t0` end is a SQUARE STOP closed by
    /// a planar transverse cross face. The sharp edge RESUMES on both
    /// sides. End surgery = the dossier's cap-into-supports: split the
    /// edge at the stations, spur the spring landings into the face
    /// interiors, imprint the converging spring lines, dissolve the
    /// interior sharp interval, close the stop with the cross arc --
    /// the face between the arc and the corner IS the planar stop
    /// face, kept. Constant-radius bodies with a taper-start join, two
    /// square stops, and curved spines are the dossier-54 ladder.
    pub fn fillet_edge_partial(
        &self,
        edge: EdgeKey,
        t0: f64,
        t1: f64,
        radius: f64,
    ) -> Result<Body, TopoError> {
        let ok = radius.is_finite()
            && radius > 0.0
            && t0.is_finite()
            && t1.is_finite()
            && t0 > 0.0
            && t1 < 1.0
            && t0 < t1;
        if !ok {
            return Err(TopoError::Precondition(
                "partial: need 0 < t0 < t1 < 1 and radius > 0",
            ));
        }
        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return Err(TopoError::Precondition("partial: edge needs two faces"));
        }
        for &f in &faces {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition(
                    "partial: non-planar support (follow-up)",
                ));
            }
        }
        let convex = self.edge_is_convex(edge).unwrap_or(true);
        if !convex {
            return Err(TopoError::Precondition("partial: concave edge (follow-up)"));
        }
        let (f1, f2) = (faces[0], faces[1]);
        let n1 = self
            .face_outward_normal(f1)
            .ok_or(TopoError::Precondition("partial: face normal"))?;
        let n2 = self
            .face_outward_normal(f2)
            .ok_or(TopoError::Precondition("partial: face normal"))?;
        let (va_k, vb_k) = self.edges.get(edge).ok_or(TopoError::StaleKey)?.bounds;
        let pa = self.vertices.get(va_k).ok_or(TopoError::StaleKey)?.point;
        let pb = self.vertices.get(vb_k).ok_or(TopoError::StaleKey)?.point;
        let _ = va_k;
        let e = (pb - pa)
            .try_normalize()
            .ok_or(TopoError::Precondition("partial: degenerate edge"))?;
        let p_at = |t: f64| pa + (pb - pa) * t;
        let (q0_pt, q1_pt) = (p_at(t0), p_at(t1));
        // Section center at t0: inside the material, distance r from
        // both support planes, in the section plane (3x3 solve via the
        // scalar triple product).
        let c0 = {
            let det = n1.dot(n2.cross(e));
            if det.abs() < 1e-12 {
                return Err(TopoError::Precondition("partial: parallel supports"));
            }
            let rhs = n2.cross(e) * (-radius) + e.cross(n1) * (-radius);
            q0_pt + rhs * (1.0 / det)
        };
        // The runout cone: apex at the vanishing vertex q1.
        let d_spine = (c0 - q1_pt).norm();
        if d_spine <= radius {
            return Err(TopoError::Precondition("partial: runout too steep"));
        }
        let axis = (c0 - q1_pt) * (1.0 / d_spine);
        let alpha = (radius / d_spine).asin();
        let frame =
            Frame3::from_z(c0, axis).map_err(|_| TopoError::Precondition("partial: cone frame"))?;
        let cone = keel_geom::surface::Cone3 {
            frame,
            radius: radius / alpha.cos(),
            half_angle: alpha,
        };
        let p1_pt = c0 + n1 * radius;
        let p2_pt = c0 + n2 * radius;

        let mut b = self.clone();
        let s0 = b.split_edge(edge, q0_pt)?;
        let q0 = s0.vertex;
        let right_piece = if b
            .edges
            .get(s0.edge_a)
            .map(|x| x.bounds.0 == vb_k || x.bounds.1 == vb_k)
            == Some(true)
        {
            s0.edge_a
        } else {
            s0.edge_b
        };
        let s1 = b.split_edge(right_piece, q1_pt)?;
        let q1 = s1.vertex;
        let e_mid = b
            .edge_between(q0, q1)
            .ok_or(TopoError::Precondition("partial: no interior interval"))?;

        // Per support: spur the landing into the interior, imprint the
        // converging spring line.
        let mut spring_edges = Vec::new();
        let mut keeps = Vec::new();
        for (f, p_pt) in [(f1, p1_pt), (f2, p2_pt)] {
            let lp = b
                .faces
                .get(f)
                .map(|x| x.loops[0])
                .ok_or(TopoError::StaleKey)?;
            let fin_q0 = b.fin_ending_at_vertex(lp, q0)?;
            let spur = b.mev(crate::euler::MevSite::AfterFin(fin_q0), p_pt)?;
            let p_v = spur.vertex;
            let fin_p = b.fin_ending_at_vertex(lp, p_v)?;
            let fin_q1 = b.fin_ending_at_vertex(lp, q1)?;
            let split = b.split_face(fin_p, fin_q1, None)?;
            if let Some(surf) = b.faces.get(f).and_then(|x| x.surface)
                && let Some(nf) = b.faces.get_mut(split.face_new)
            {
                nf.surface = Some(surf);
            }
            let q1p = b
                .vertices
                .get(q1)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            if let Ok(line) = Line3::new(p_pt, q1p - p_pt) {
                b.attach_edge_curve(split.edge, Curve3::Line(line), true);
            }
            let around = b.faces_around_edge(e_mid);
            let keep = if around.contains(&split.face_new) {
                split.face_old
            } else {
                split.face_new
            };
            spring_edges.push(split.edge);
            keeps.push(keep);
        }
        // Merge the two trim slivers across the interior sharp interval.
        b.kef(e_mid)?;
        // Close the stop: the cross arc splits the merged sliver into
        // the BLEND (apex side) and the planar STOP face.
        let t_face = b
            .faces_around_edge(spring_edges[0])
            .into_iter()
            .find(|f| !keeps.contains(f))
            .ok_or(TopoError::Precondition("partial: no merged sliver"))?;
        let lp_t = b
            .faces
            .get(t_face)
            .map(|x| x.loops[0])
            .ok_or(TopoError::StaleKey)?;
        let vertex_near =
            |b: &Body, ek: EdgeKey, p: Vec3| -> Result<crate::entity::VertexKey, TopoError> {
                let (x0, x1) = b.edges.get(ek).ok_or(TopoError::StaleKey)?.bounds;
                let d0 = b
                    .vertices
                    .get(x0)
                    .map(|v| (v.point - p).norm())
                    .unwrap_or(f64::INFINITY);
                let d1 = b
                    .vertices
                    .get(x1)
                    .map(|v| (v.point - p).norm())
                    .unwrap_or(f64::INFINITY);
                Ok(if d0 <= d1 { x0 } else { x1 })
            };
        let p1_v = vertex_near(&b, spring_edges[0], p1_pt)?;
        let p2_v = vertex_near(&b, spring_edges[1], p2_pt)?;
        let fin_p1 = b.fin_ending_at_vertex(lp_t, p1_v)?;
        let fin_p2 = b.fin_ending_at_vertex(lp_t, p2_v)?;
        let stop_split = b.split_face(fin_p1, fin_p2, None)?;
        let ex = (p1_pt - c0) * (1.0 / radius);
        if let Ok(arc) = keel_geom::curve::Circle3::new(c0, ex, e.cross(ex), radius) {
            b.attach_edge_curve(stop_split.edge, Curve3::Circle(arc), true);
        }
        let blend_face = b
            .faces_around_edge(spring_edges[0])
            .into_iter()
            .find(|f| !keeps.contains(f))
            .ok_or(TopoError::Precondition("partial: no blend face"))?;
        let stop_face = if stop_split.face_new == blend_face {
            stop_split.face_old
        } else {
            stop_split.face_new
        };
        b.attach_face_surface(
            blend_face,
            SurfaceGeom::Analytic(Surface3::Cone(cone)),
            true,
        );
        let stop_frame =
            Frame3::from_z(q0_pt, e).map_err(|_| TopoError::Precondition("partial: stop frame"))?;
        b.attach_face_surface(
            stop_face,
            SurfaceGeom::Analytic(Surface3::Plane(keel_geom::surface::Plane3::new(stop_frame))),
            true,
        );

        b.validate()
            .map_err(|_| TopoError::Precondition("partial: result invalid"))?;
        Ok(b)
    }
}

impl Body {
    /// CO-ANALYTIC PLANAR ROLL-ON (dossier 56 sec 6, ladder step 1
    /// after the shipped cliff): one constant-radius cylinder fillet
    /// rolled across TWO COLLINEAR convex edges whose support pairs
    /// are COPLANAR (the artificial transverse boundary case: the
    /// fillet is "wider than the face" but the face beyond is the same
    /// plane). The blend surface never changes (one exact cylinder,
    /// one straight spine); the transverse boundary's segments inside
    /// the blend corridor dissolve, while the boundary OUTSIDE the
    /// corridor survives on the kept supports (the fidelity point that
    /// distinguishes a roll-on from a heal-then-fillet). Surgery: the
    /// first fragment pair takes the standard boundary-to-boundary
    /// spring imprint (splitting the transverse boundary at the spring
    /// crossing); the second pair reuses those crossing vertices (the
    /// mitre side-2 pattern); far caps take the standard end arcs; the
    /// two sharp edges, the far chains, and the corridor segments of
    /// the transverse boundaries dissolve, leaving ONE blend face.
    pub fn fillet_edge_chain(
        &self,
        e1: EdgeKey,
        e2: EdgeKey,
        radius: f64,
    ) -> Result<Body, TopoError> {
        if !(radius.is_finite() && radius > 0.0) || e1 == e2 {
            return Err(TopoError::Precondition("rollon: bad input"));
        }
        // The shared mid vertex and the chain's far endpoints.
        let (a0, a1) = self.edges.get(e1).ok_or(TopoError::StaleKey)?.bounds;
        let (b0, b1) = self.edges.get(e2).ok_or(TopoError::StaleKey)?.bounds;
        let (vm, v_start) = if b0 == a0 || b1 == a0 {
            (a0, a1)
        } else if b0 == a1 || b1 == a1 {
            (a1, a0)
        } else {
            return Err(TopoError::Precondition("rollon: edges share no vertex"));
        };
        let v_end = if b0 == vm { b1 } else { b0 };
        // Collinear check.
        let (ps, pm, pe) = (
            self.vertices.get(v_start).ok_or(TopoError::StaleKey)?.point,
            self.vertices.get(vm).ok_or(TopoError::StaleKey)?.point,
            self.vertices.get(v_end).ok_or(TopoError::StaleKey)?.point,
        );
        let d1 = (pm - ps)
            .try_normalize()
            .ok_or(TopoError::Precondition("rollon: zero edge"))?;
        let d2 = (pe - pm)
            .try_normalize()
            .ok_or(TopoError::Precondition("rollon: zero edge"))?;
        if d1.cross(d2).norm() > 1e-9 {
            return Err(TopoError::Precondition(
                "rollon: non-collinear chain (follow-up)",
            ));
        }
        // Support pairs: e1 between (w1, f1), e2 between (w2, f2),
        // matched by coplanarity (w1 coplanar w2, f1 coplanar f2).
        let fs1 = self.faces_around_edge(e1);
        let fs2 = self.faces_around_edge(e2);
        if fs1.len() != 2 || fs2.len() != 2 {
            return Err(TopoError::Precondition("rollon: edges need two faces"));
        }
        let n_of = |f| self.face_outward_normal(f);
        let (Some(n1a), Some(n1b), Some(n2a), Some(n2b)) =
            (n_of(fs1[0]), n_of(fs1[1]), n_of(fs2[0]), n_of(fs2[1]))
        else {
            return Err(TopoError::Precondition("rollon: support normals"));
        };
        let (w1, f1, w2, f2, _nw, _nf) = if n1a.cross(n2a).norm() < 1e-9 {
            (fs1[0], fs1[1], fs2[0], fs2[1], n1a, n1b)
        } else if n1a.cross(n2b).norm() < 1e-9 {
            (fs1[0], fs1[1], fs2[1], fs2[0], n1a, n1b)
        } else {
            return Err(TopoError::Precondition(
                "rollon: supports not coplanar across the chain",
            ));
        };
        for &f in &[w1, f1, w2, f2] {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition("rollon: non-planar support"));
            }
        }
        // One exact cylinder for the whole chain (coplanar supports
        // give the SAME spine line for both edges).
        let blend = self.blend_cylinder_for_edge(e1, radius)?;
        let nw1 = n_of(w1).ok_or(TopoError::StaleKey)?;
        let nf1 = n_of(f1).ok_or(TopoError::StaleKey)?;
        // Match springs to supports: spring_a lies on the face whose
        // plane contains it.
        let on_face = |l: &Line3, f| -> bool {
            let p = self
                .face_outer_loop_points(f)
                .first()
                .copied()
                .unwrap_or(l.origin);
            let n = n_of(f).unwrap_or(keel_math::vec::Vec3::ZERO);
            ((l.origin - p).dot(n)).abs() < 1e-9
        };
        let (spring_w, spring_f) = if on_face(&blend.spring_a, w1) {
            (blend.spring_a, blend.spring_b)
        } else {
            (blend.spring_b, blend.spring_a)
        };

        let mut b = self.clone();
        // Fragment 1 (standard boundary-to-boundary): the spring on w1
        // runs from the start cap to the transverse wall boundary,
        // SPLITTING it at the crossing; likewise on f1.
        let (spr_w1, _strip_w1, w1k, w_start_v, pw_v) =
            b.imprint_spring_line(w1, e1, v_start, vm, &spring_w, nw1)?;
        let (spr_f1, _strip_f1, f1k, f_start_v, pf_v) =
            b.imprint_spring_line(f1, e1, v_start, vm, &spring_f, nf1)?;
        // Fragment 2 (mitre side-2 pattern): reuse the crossing
        // vertices on the already-split transverse boundaries.
        let side2 = |b: &mut Body,
                     face: crate::entity::FaceKey,
                     sharp: EdgeKey,
                     far_vertex: crate::entity::VertexKey,
                     reuse_v: crate::entity::VertexKey,
                     spring: &Line3,
                     n: keel_math::vec::Vec3|
         -> Result<
            (EdgeKey, crate::entity::FaceKey, crate::entity::VertexKey),
            TopoError,
        > {
            let e_far = b
                .boundary_edge_at_vertex_excluding(face, far_vertex, sharp)
                .ok_or(TopoError::Precondition("rollon: no far cap edge"))?;
            let m = n.cross(spring.dir);
            let far_pt = b
                .line_crosses_edge(e_far, spring.origin, m)
                .ok_or(TopoError::Precondition("rollon: spring misses far cap"))?;
            let sv = b.split_edge(e_far, far_pt)?;
            let lp = b
                .faces
                .get(face)
                .map(|f| f.loops[0])
                .ok_or(TopoError::StaleKey)?;
            let fa = b.fin_ending_at_vertex(lp, sv.vertex)?;
            let fb = b.fin_ending_at_vertex(lp, reuse_v)?;
            let split = b.split_face(fa, fb, None)?;
            if let Some(surf) = b.faces.get(face).and_then(|f| f.surface)
                && let Some(nf) = b.faces.get_mut(split.face_new)
            {
                nf.surface = Some(surf);
            }
            b.attach_edge_curve(split.edge, Curve3::Line(*spring), true);
            let kept = if b.face_has_edge(split.face_new, sharp) {
                split.face_old
            } else {
                split.face_new
            };
            Ok((split.edge, kept, sv.vertex))
        };
        let (_spr_w2, w2k, w_end_v) = side2(&mut b, w2, e2, v_end, pw_v, &spring_w, nw1)?;
        let (_spr_f2, f2k, f_end_v) = side2(&mut b, f2, e2, v_end, pf_v, &spring_f, nf1)?;
        let _ = (w1k, f1k, w2k, f2k);
        // Far caps at both chain ends (the standard end treatment).
        for (v_far, t_end, s_end, sharp) in [
            (v_start, w_start_v, f_start_v, e1),
            (v_end, w_end_v, f_end_v, e2),
        ] {
            let cap = b
                .faces_at_vertex(v_far)
                .into_iter()
                .find(|&f| !b.face_has_edge(f, sharp))
                .ok_or(TopoError::Precondition("rollon: no far cap"))?;
            let pc = b
                .vertices
                .get(v_far)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let centre = blend.spine.origin
                + blend.spine.dir * ((pc - blend.spine.origin).dot(blend.spine.dir));
            let p_t = b
                .vertices
                .get(t_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let ex = (p_t - centre)
                .try_normalize()
                .ok_or(TopoError::Precondition("rollon: arc axis"))?;
            let arc = keel_geom::curve::Circle3::new(centre, ex, blend.spine.dir.cross(ex), radius)
                .map_err(|_| TopoError::Precondition("rollon: bad arc"))?;
            b.split_blend_cap(cap, t_end, s_end, Curve3::Circle(arc))?;
        }
        // Dissolve: sharp edges, far chains, then the corridor
        // segments of the transverse boundaries (the wall segment kef-
        // merges the two ribbon halves; the floor segment dangles in
        // the merged face and kev absorbs the old mid vertex).
        b.kef(e1)?;
        b.kef(e2)?;
        for (t_end, v_far, s_end) in [(w_start_v, v_start, f_start_v), (w_end_v, v_end, f_end_v)] {
            let stub = b
                .edge_between(t_end, v_far)
                .ok_or(TopoError::Precondition("rollon: no far stub"))?;
            b.kef(stub)?;
            let spur = b
                .edge_between(v_far, s_end)
                .ok_or(TopoError::Precondition("rollon: no far spur"))?;
            b.kev(spur)?;
        }
        let bw_corridor = b
            .edge_between(vm, pw_v)
            .ok_or(TopoError::Precondition("rollon: no wall corridor edge"))?;
        b.kef(bw_corridor)?;
        let bf_corridor = b
            .edge_between(vm, pf_v)
            .ok_or(TopoError::Precondition("rollon: no floor corridor edge"))?;
        b.kev(bf_corridor)?;
        // The single ribbon: the face carrying the fragment-1 springs.
        let blend_face = b
            .faces_around_edge(spr_w1)
            .into_iter()
            .find(|&f| f != w1k)
            .ok_or(TopoError::Precondition("rollon: no blend face"))?;
        let _ = spr_f1;
        b.attach_face_surface(
            blend_face,
            SurfaceGeom::Analytic(Surface3::Cylinder(blend.surface.clone())),
            true,
        );
        b.validate()
            .map_err(|_| TopoError::Precondition("rollon: result invalid"))?;
        Ok(b)
    }

    /// NOTCH overflow handler (dossier 56 sec 2.1): fillet two
    /// collinear convex plane-plane edges `e1`, `e2` separated by a
    /// notch element (a planar-walled groove crossing the blend
    /// corridor) with one radius. Per the notch semantics the blend
    /// cylinder stays UNDEFORMED ("the element affected by the
    /// overflow is ignored... the surfaces of the notch element are
    /// trimmed or extended to the rounding"): the groove walls trim
    /// to cross-section arcs, the groove floor trims to the
    /// cylinder's ruling line, and the blend's trim boundary extends
    /// across the corridor IN PLACE, plain Euler surgery on the
    /// existing faces with no separate sheet body and no sewing (the
    /// US 8,935,130 design-around). The ribbon is built as THREE
    /// cylinder faces split at the corridor cross arcs so every face
    /// is an exact UV iso-rectangle (the roll-on transfer-curve
    /// precedent): mass and mesh stay exact with the existing
    /// rectangle integrators.
    ///
    /// Scope (the narrow honest slice): convex chains, coplanar tops,
    /// ONE shared second support across the chain, notch walls
    /// perpendicular to the spine, planar floor crossing the blend
    /// strictly between its springs (0 < h < r). Tilted walls
    /// (ellipse arcs), floors at or below the spine, and multi-face
    /// notch elements stay declined.
    pub fn fillet_edge_notch(
        &self,
        e1: EdgeKey,
        e2: EdgeKey,
        radius: f64,
    ) -> Result<Body, TopoError> {
        if !(radius.is_finite() && radius > 0.0) || e1 == e2 {
            return Err(TopoError::Precondition("notch: bad input"));
        }
        // Order the chain along its line: v_start, vm1 | corridor |
        // vm2, v_end. The edges must be collinear and disjoint.
        let (a0, a1) = self.edges.get(e1).ok_or(TopoError::StaleKey)?.bounds;
        let (b0, b1) = self.edges.get(e2).ok_or(TopoError::StaleKey)?.bounds;
        let pt = |v: crate::entity::VertexKey| {
            self.vertices
                .get(v)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)
        };
        let (pa0, pa1) = (pt(a0)?, pt(a1)?);
        let d = (pa1 - pa0)
            .try_normalize()
            .ok_or(TopoError::Precondition("notch: zero edge"))?;
        for v in [b0, b1] {
            if (pt(v)? - pa0).cross(d).norm() > 1e-9 {
                return Err(TopoError::Precondition("notch: non-collinear chain"));
            }
        }
        let t = |p: keel_math::vec::Vec3| (p - pa0).dot(d);
        let (amin, amax) = if t(pa0) <= t(pa1) { (a0, a1) } else { (a1, a0) };
        let (bmin, bmax) = if t(pt(b0)?) <= t(pt(b1)?) {
            (b0, b1)
        } else {
            (b1, b0)
        };
        let (e1, e2, v_start, vm1, vm2, v_end) = if t(pt(bmin)?) > t(pt(amax)?) + 1e-12 {
            (e1, e2, amin, amax, bmin, bmax)
        } else if t(pt(amin)?) > t(pt(bmax)?) + 1e-12 {
            (e2, e1, bmin, bmax, amin, amax)
        } else {
            return Err(TopoError::Precondition("notch: edges overlap"));
        };
        let (pm1, pm2) = (pt(vm1)?, pt(vm2)?);
        // Supports: ONE face shared across the chain (the front), one
        // top per edge, coplanar.
        let fs1 = self.faces_around_edge(e1);
        let fs2 = self.faces_around_edge(e2);
        if fs1.len() != 2 || fs2.len() != 2 {
            return Err(TopoError::Precondition("notch: edges need two faces"));
        }
        let front = *fs1
            .iter()
            .find(|f| fs2.contains(f))
            .ok_or(TopoError::Precondition("notch: no shared support"))?;
        let top1 = *fs1
            .iter()
            .find(|&&f| f != front)
            .ok_or(TopoError::Precondition("notch: no top support"))?;
        let top2 = *fs2
            .iter()
            .find(|&&f| f != front)
            .ok_or(TopoError::Precondition("notch: no top support"))?;
        for &f in &[top1, top2, front] {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition("notch: non-planar support"));
            }
        }
        let n_top = self
            .face_outward_normal(top1)
            .ok_or(TopoError::Precondition("notch: top normal"))?;
        let n_top2 = self
            .face_outward_normal(top2)
            .ok_or(TopoError::Precondition("notch: top normal"))?;
        let n_front = self
            .face_outward_normal(front)
            .ok_or(TopoError::Precondition("notch: front normal"))?;
        if n_top.cross(n_top2).norm() > 1e-9
            || self
                .face_outer_loop_points(top2)
                .first()
                .map(|&p| ((p - pm1).dot(n_top)).abs() > 1e-9)
                .unwrap_or(true)
        {
            return Err(TopoError::Precondition("notch: tops not coplanar"));
        }
        if !self.edge_is_convex(e1).unwrap_or(true) {
            return Err(TopoError::Precondition("notch: concave chain (follow-up)"));
        }
        let blend = self.blend_cylinder_for_edge(e1, radius)?;
        let on_face = |l: &Line3, f| -> bool {
            let p = self
                .face_outer_loop_points(f)
                .first()
                .copied()
                .unwrap_or(l.origin);
            ((l.origin - p).dot(self.face_outward_normal(f).unwrap_or(Vec3::ZERO))).abs() < 1e-9
        };
        let (spring_t, spring_f) = if on_face(&blend.spring_a, top1) {
            (blend.spring_a, blend.spring_b)
        } else {
            (blend.spring_b, blend.spring_a)
        };
        // The notch element: a wall at each corridor mouth,
        // perpendicular to the spine, and one planar floor parallel
        // to the tops, crossing the blend strictly between its
        // springs.
        let wall_at = |vm, top| {
            self.faces_at_vertex(vm)
                .into_iter()
                .find(|&f| f != top && f != front)
                .ok_or(TopoError::Precondition("notch: no corridor wall"))
        };
        let (wall1, wall2) = (wall_at(vm1, top1)?, wall_at(vm2, top2)?);
        if wall1 == wall2 {
            return Err(TopoError::Precondition("notch: degenerate corridor"));
        }
        for &w in &[wall1, wall2] {
            if !matches!(
                self.face_surface_geom(w),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition("notch: non-planar wall"));
            }
            let nw = self
                .face_outward_normal(w)
                .ok_or(TopoError::Precondition("notch: wall normal"))?;
            if nw.cross(blend.spine.dir).norm() > 1e-9 {
                return Err(TopoError::Precondition("notch: tilted wall (follow-up)"));
            }
        }
        let shared_edge = |fa, fb| {
            self.face_edge_set(fa)
                .into_iter()
                .find(|&e| self.face_has_edge(fb, e))
        };
        let floor = self
            .face_edge_set(wall1)
            .into_iter()
            .filter_map(|e| self.faces_around_edge(e).into_iter().find(|&f| f != wall1))
            .find(|&f| {
                f != top1
                    && f != front
                    && self
                        .face_outward_normal(f)
                        .map(|n| n.cross(n_top).norm() < 1e-9 && n.dot(n_top) > 0.0)
                        .unwrap_or(false)
            })
            .ok_or(TopoError::Precondition("notch: no floor"))?;
        if !matches!(
            self.face_surface_geom(floor),
            Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
        ) {
            return Err(TopoError::Precondition("notch: non-planar floor"));
        }
        let pf = *self
            .face_outer_loop_points(floor)
            .first()
            .ok_or(TopoError::Precondition("notch: empty floor"))?;
        let h = (pf - blend.spine.origin).dot(n_top);
        if !(h > 1e-9 && h < radius - 1e-9) {
            return Err(TopoError::Precondition(
                "notch: floor outside the blend band (follow-up)",
            ));
        }
        let s = (radius * radius - h * h).sqrt();
        let ruling = Line3::new(
            blend.spine.origin + n_top * h + n_front * s,
            blend.spine.dir,
        )
        .map_err(|_| TopoError::Precondition("notch: ruling"))?;
        // Snapshot the notch-profile edges before surgery: the two
        // wall-front edges (and their lower corners u1/u2), the
        // floor-front edge, the two wall-floor edges.
        let wf1 =
            shared_edge(wall1, front).ok_or(TopoError::Precondition("notch: no wall edge"))?;
        let wf2 =
            shared_edge(wall2, front).ok_or(TopoError::Precondition("notch: no wall edge"))?;
        let other_end = |e: EdgeKey, v| -> Result<crate::entity::VertexKey, TopoError> {
            let (x, y) = self.edges.get(e).ok_or(TopoError::StaleKey)?.bounds;
            if x == v {
                Ok(y)
            } else if y == v {
                Ok(x)
            } else {
                Err(TopoError::Precondition("notch: wall edge misses the chain"))
            }
        };
        let u1 = other_end(wf1, vm1)?;
        let u2 = other_end(wf2, vm2)?;
        let ffe =
            shared_edge(floor, front).ok_or(TopoError::Precondition("notch: no floor edge"))?;
        let wb1 =
            shared_edge(wall1, floor).ok_or(TopoError::Precondition("notch: no wall foot"))?;
        let wb2 =
            shared_edge(wall2, floor).ok_or(TopoError::Precondition("notch: no wall foot"))?;

        let mut b = self.clone();
        // Top springs, boundary-to-boundary on each side; the wall-
        // boundary split vertices pw1/pw2 are reused for the arcs.
        let (spr_t1, _strip_t1, top1k, t_start_v, pw1) =
            b.imprint_spring_line(top1, e1, v_start, vm1, &spring_t, n_top)?;
        let (spr_t2, _strip_t2, top2k, t_end_v, pw2) =
            b.imprint_spring_line(top2, e2, v_end, vm2, &spring_t, n_top)?;
        // The front spring runs the WHOLE chain across the one shared
        // face (each end excludes its own sharp edge, so this is
        // inlined rather than imprint_spring_line).
        let e_fa = b
            .boundary_edge_at_vertex_excluding(front, v_start, e1)
            .ok_or(TopoError::Precondition("notch: no cap edge at start"))?;
        let e_fb = b
            .boundary_edge_at_vertex_excluding(front, v_end, e2)
            .ok_or(TopoError::Precondition("notch: no cap edge at end"))?;
        let mf = n_front.cross(spring_f.dir);
        let pa = b
            .line_crosses_edge(e_fa, spring_f.origin, mf)
            .ok_or(TopoError::Precondition("notch: spring misses start cap"))?;
        let pb = b
            .line_crosses_edge(e_fb, spring_f.origin, mf)
            .ok_or(TopoError::Precondition("notch: spring misses end cap"))?;
        let f_start_v = b.split_edge(e_fa, pa)?.vertex;
        let f_end_v = b.split_edge(e_fb, pb)?.vertex;
        let lpf = b
            .faces
            .get(front)
            .map(|f| f.loops[0])
            .ok_or(TopoError::StaleKey)?;
        let fa = b.fin_ending_at_vertex(lpf, f_start_v)?;
        let fb = b.fin_ending_at_vertex(lpf, f_end_v)?;
        let fsp = b.split_face(fa, fb, None)?;
        if let Some(surf) = b.faces.get(front).and_then(|f| f.surface)
            && let Some(nf) = b.faces.get_mut(fsp.face_new)
        {
            nf.surface = Some(surf);
        }
        let spr_f = fsp.edge;
        // Split the front spring at the corridor mouths NOW (s1/s2
        // anchor the cross-arc splits of the ribbon later).
        let proj = |l: &Line3, p: Vec3| l.origin + l.dir * ((p - l.origin).dot(l.dir));
        let s1 = b.split_edge(spr_f, proj(&spring_f, pm1))?.vertex;
        let spr_f_rest = b
            .edge_between(s1, f_end_v)
            .ok_or(TopoError::Precondition("notch: lost front spring"))?;
        let s2 = b.split_edge(spr_f_rest, proj(&spring_f, pm2))?.vertex;
        for (va2, vb2) in [(f_start_v, s1), (s1, s2), (s2, f_end_v)] {
            let e = b
                .edge_between(va2, vb2)
                .ok_or(TopoError::Precondition("notch: lost front spring"))?;
            b.attach_edge_curve(e, Curve3::Line(spring_f), true);
        }
        // The floor trims to the ruling line between the wall feet.
        let q1 = b.split_edge(wb1, proj(&ruling, pm1))?.vertex;
        let q2 = b.split_edge(wb2, proj(&ruling, pm2))?.vertex;
        let lpg = b
            .faces
            .get(floor)
            .map(|f| f.loops[0])
            .ok_or(TopoError::StaleKey)?;
        let ga = b.fin_ending_at_vertex(lpg, q1)?;
        let gb = b.fin_ending_at_vertex(lpg, q2)?;
        let gsp = b.split_face(ga, gb, None)?;
        if let Some(surf) = b.faces.get(floor).and_then(|f| f.surface)
            && let Some(nf) = b.faces.get_mut(gsp.face_new)
        {
            nf.surface = Some(surf);
        }
        b.attach_edge_curve(gsp.edge, Curve3::Line(ruling), true);
        let ruling_edge = gsp.edge;
        let floor_kept = if b.face_has_edge(gsp.face_new, ffe) {
            gsp.face_old
        } else {
            gsp.face_new
        };
        // The walls trim to cross-section arcs (pw down to q).
        let mk_circle = |at: Vec3| {
            let centre = blend.spine.origin
                + blend.spine.dir * ((at - blend.spine.origin).dot(blend.spine.dir));
            keel_geom::curve::Circle3::new(centre, n_top, blend.spine.dir.cross(n_top), radius)
                .map_err(|_| TopoError::Precondition("notch: bad arc"))
        };
        let (c1, c2) = (mk_circle(pm1)?, mk_circle(pm2)?);
        b.split_blend_cap(wall1, pw1, q1, Curve3::Circle(c1))?;
        b.split_blend_cap(wall2, pw2, q2, Curve3::Circle(c2))?;
        // Far caps at both chain ends (the standard end treatment).
        for (v_far, t_endv, s_endv, sharp) in [
            (v_start, t_start_v, f_start_v, e1),
            (v_end, t_end_v, f_end_v, e2),
        ] {
            let cap = b
                .faces_at_vertex(v_far)
                .into_iter()
                .find(|&f| !b.face_has_edge(f, sharp))
                .ok_or(TopoError::Precondition("notch: no far cap"))?;
            let pc = b
                .vertices
                .get(v_far)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let arc = mk_circle(pc)?;
            b.split_blend_cap(cap, t_endv, s_endv, Curve3::Circle(arc))?;
        }
        // Dissolve: the sharps merge the top strips into the front
        // strip; the wall-front and floor-front edges merge the notch
        // slivers in; the far corners and the corridor spur chains
        // collapse by kef/kev pairs.
        b.kef(e1)?;
        b.kef(e2)?;
        b.kef(wf1)?;
        b.kef(wf2)?;
        b.kef(ffe)?;
        for (t_endv, v_far, s_endv) in [(t_start_v, v_start, f_start_v), (t_end_v, v_end, f_end_v)]
        {
            let stub = b
                .edge_between(t_endv, v_far)
                .ok_or(TopoError::Precondition("notch: no far stub"))?;
            b.kef(stub)?;
            let spur = b
                .edge_between(v_far, s_endv)
                .ok_or(TopoError::Precondition("notch: no far spur"))?;
            b.kev(spur)?;
        }
        for (x, y) in [(pw1, vm1), (pw2, vm2), (q1, u1), (q2, u2)] {
            let spur = b
                .edge_between(x, y)
                .ok_or(TopoError::Precondition("notch: no corridor spur"))?;
            b.kev(spur)?;
        }
        // Split the merged ribbon at the corridor cross arcs (q down
        // to s on each wall circle) so all three pieces are exact UV
        // iso-rectangles.
        let bf = b
            .faces_around_edge(spr_t1)
            .into_iter()
            .find(|&f| f != top1k)
            .ok_or(TopoError::Precondition("notch: no blend face"))?;
        let lpb = b
            .faces
            .get(bf)
            .map(|f| f.loops[0])
            .ok_or(TopoError::StaleKey)?;
        let ba1 = b.fin_ending_at_vertex(lpb, q1)?;
        let bb1 = b.fin_ending_at_vertex(lpb, s1)?;
        let sp1 = b.split_face(ba1, bb1, None)?;
        b.attach_edge_curve(sp1.edge, Curve3::Circle(c1), true);
        let mut rest = sp1.face_old;
        let lp_old = b
            .faces
            .get(rest)
            .map(|f| f.loops[0])
            .ok_or(TopoError::StaleKey)?;
        if b.fin_ending_at_vertex(lp_old, s2).is_err() {
            rest = sp1.face_new;
        }
        let lpr = b
            .faces
            .get(rest)
            .map(|f| f.loops[0])
            .ok_or(TopoError::StaleKey)?;
        let ba2 = b.fin_ending_at_vertex(lpr, q2)?;
        let bb2 = b.fin_ending_at_vertex(lpr, s2)?;
        let sp2 = b.split_face(ba2, bb2, None)?;
        b.attach_edge_curve(sp2.edge, Curve3::Circle(c2), true);
        // All three ribbon pieces carry the one undeformed cylinder.
        let piece = |b: &Body, anchor: EdgeKey, not: crate::entity::FaceKey| {
            b.faces_around_edge(anchor)
                .into_iter()
                .find(|&f| f != not)
                .ok_or(TopoError::Precondition("notch: no ribbon piece"))
        };
        let outer1 = piece(&b, spr_t1, top1k)?;
        let outer2 = piece(&b, spr_t2, top2k)?;
        let mid = piece(&b, ruling_edge, floor_kept)?;
        for f in [outer1, mid, outer2] {
            b.attach_face_surface(
                f,
                SurfaceGeom::Analytic(Surface3::Cylinder(blend.surface.clone())),
                true,
            );
        }
        b.validate()
            .map_err(|_| TopoError::Precondition("notch: result invalid"))?;
        Ok(b)
    }

    /// MITRED corner of two equal-radius fillets (parity item 56;
    /// dossier 55 milestone 1): blend two convex plane-plane edges
    /// sharing a corner vertex and one support face, joining the two
    /// cylinder blends along their EXACT intersection ellipse (for
    /// equal radii the cylinders' intersection in the bisector plane:
    /// E(theta) = M + (W - M) cos theta + (X - M) sin theta with M the
    /// spine crossing, X the top-spring crossing, W the side-spring
    /// crossing on the shared vertical edge -- on BOTH cylinders for
    /// every theta). Surgery: the partial-span SPUR trick imprints the
    /// crossing top springs; the sides imprint boundary-to-boundary
    /// (side 2 reusing the W vertex); far ends get the standard cap
    /// treatment; and the old corner vertex RELOCATES onto the ellipse,
    /// its two corner edges becoming exact ellipse sub-arcs shared by
    /// the blends. Unequal radii (marched SSI), chains longer than two,
    /// and roll-over junctions are the dossier-55 ladder.
    pub fn mitre_fillet_corner(
        &self,
        e1: EdgeKey,
        e2: EdgeKey,
        radius: f64,
    ) -> Result<Body, TopoError> {
        if !(radius.is_finite() && radius > 0.0) || e1 == e2 {
            return Err(TopoError::Precondition("mitre: bad input"));
        }
        let fs1 = self.faces_around_edge(e1);
        let fs2 = self.faces_around_edge(e2);
        if fs1.len() != 2 || fs2.len() != 2 {
            return Err(TopoError::Precondition("mitre: edges need two faces"));
        }
        let f_top = *fs1
            .iter()
            .find(|f| fs2.contains(f))
            .ok_or(TopoError::Precondition("mitre: no shared support"))?;
        let s1 = *fs1
            .iter()
            .find(|&&f| f != f_top)
            .ok_or(TopoError::Precondition("mitre: side 1"))?;
        let s2 = *fs2
            .iter()
            .find(|&&f| f != f_top)
            .ok_or(TopoError::Precondition("mitre: side 2"))?;
        for &f in &[f_top, s1, s2] {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition(
                    "mitre: non-planar support (follow-up)",
                ));
            }
        }
        // Shared corner vertex and far ends.
        let (a0, a1) = self.edges.get(e1).ok_or(TopoError::StaleKey)?.bounds;
        let (b0, b1) = self.edges.get(e2).ok_or(TopoError::StaleKey)?.bounds;
        let (corner, far1) = if b0 == a0 || b1 == a0 {
            (a0, a1)
        } else if b0 == a1 || b1 == a1 {
            (a1, a0)
        } else {
            return Err(TopoError::Precondition("mitre: edges share no vertex"));
        };
        let far2 = if b0 == corner { b1 } else { b0 };
        // Blend geometry per edge (exact cylinders).
        let blend1 = self.blend_cylinder_for_edge(e1, radius)?;
        let blend2 = self.blend_cylinder_for_edge(e2, radius)?;
        let n_top = self
            .face_outward_normal(f_top)
            .ok_or(TopoError::Precondition("mitre: top normal"))?;
        // Which spring of each blend lies on the TOP plane.
        let on_top = |l: &Line3| -> bool {
            let p_top = self
                .face_outer_loop_points(f_top)
                .first()
                .copied()
                .unwrap_or(l.origin);
            ((l.origin - p_top).dot(n_top)).abs() < 1e-9
        };
        let (sp1_top, sp1_side) = if on_top(&blend1.spring_a) {
            (blend1.spring_a, blend1.spring_b)
        } else {
            (blend1.spring_b, blend1.spring_a)
        };
        let (sp2_top, sp2_side) = if on_top(&blend2.spring_a) {
            (blend2.spring_a, blend2.spring_b)
        } else {
            (blend2.spring_b, blend2.spring_a)
        };
        // X: the top springs' crossing (solve in the top plane).
        let x_pt = {
            let d = sp1_top.origin - sp2_top.origin;
            let (u, v) = (sp1_top.dir, sp2_top.dir);
            let (uu, uv, vv) = (u.dot(u), u.dot(v), v.dot(v));
            let det = uu * vv - uv * uv;
            if det.abs() < 1e-12 {
                return Err(TopoError::Precondition("mitre: parallel top springs"));
            }
            let s = (uv * d.dot(v) - vv * d.dot(u)) / det;
            sp1_top.origin + u * s
        };
        // M: the spine crossing (closest-point midpoint, must meet).
        let m_pt = {
            let d = blend1.spine.origin - blend2.spine.origin;
            let (u, v) = (blend1.spine.dir, blend2.spine.dir);
            let (uu, uv, vv) = (u.dot(u), u.dot(v), v.dot(v));
            let det = uu * vv - uv * uv;
            if det.abs() < 1e-12 {
                return Err(TopoError::Precondition("mitre: parallel spines"));
            }
            let s = (uv * d.dot(v) - vv * d.dot(u)) / det;
            let t = (uu * d.dot(v) - uv * d.dot(u)) / det;
            let (p, q) = (blend1.spine.origin + u * s, blend2.spine.origin + v * t);
            if (p - q).norm() > 1e-9 {
                return Err(TopoError::Precondition(
                    "mitre: spines do not meet (unequal radii?)",
                ));
            }
            p
        };
        // The shared vertical edge V at the corner (bounds s1 and s2).
        let _v_edge = self
            .face_edge_set(s1)
            .into_iter()
            .find(|&ek| {
                ek != e1
                    && self.faces_around_edge(ek).contains(&s2)
                    && self
                        .edges
                        .get(ek)
                        .map(|x| x.bounds.0 == corner || x.bounds.1 == corner)
                        == Some(true)
            })
            .ok_or(TopoError::Precondition("mitre: no shared vertical edge"))?;
        let _corner_pt = self.vertices.get(corner).ok_or(TopoError::StaleKey)?.point;

        let mut b = self.clone();
        // Side 1: the standard boundary-to-boundary imprint (its corner
        // boundary IS the vertical edge; the crossing there is W).
        let n_s1 = b
            .face_outward_normal(s1)
            .ok_or(TopoError::Precondition("mitre: side normal"))?;
        let n_s2 = b
            .face_outward_normal(s2)
            .ok_or(TopoError::Precondition("mitre: side normal"))?;
        let (spr1s_edge, strip1, s1k, a1far, w_v) =
            b.imprint_spring_line(s1, e1, far1, corner, &sp1_side, n_s1)?;
        let w_pt = b.vertices.get(w_v).ok_or(TopoError::StaleKey)?.point;
        // Side 2: manual (reuse the W vertex on the now-split V).
        let (spr2s_edge, strip2, s2k, a2far) = {
            let e_far = b
                .boundary_edge_at_vertex_excluding(s2, far2, e2)
                .ok_or(TopoError::Precondition("mitre: no far cap edge"))?;
            let m = n_s2.cross(sp2_side.dir);
            let far_pt = b
                .line_crosses_edge(e_far, sp2_side.origin, m)
                .ok_or(TopoError::Precondition("mitre: spring misses far cap"))?;
            let sv = b.split_edge(e_far, far_pt)?;
            let lp = b
                .faces
                .get(s2)
                .map(|f| f.loops[0])
                .ok_or(TopoError::StaleKey)?;
            let fa = b.fin_ending_at_vertex(lp, sv.vertex)?;
            let fb = b.fin_ending_at_vertex(lp, w_v)?;
            let split = b.split_face(fa, fb, None)?;
            if let Some(surf) = b.faces.get(s2).and_then(|f| f.surface)
                && let Some(nf) = b.faces.get_mut(split.face_new)
            {
                nf.surface = Some(surf);
            }
            b.attach_edge_curve(split.edge, Curve3::Line(sp2_side), true);
            let (strip, kept) = if b.face_has_edge(split.face_new, e2) {
                (split.face_new, split.face_old)
            } else {
                (split.face_old, split.face_new)
            };
            (split.edge, strip, kept, sv.vertex)
        };
        // Top: split the two far boundaries, spur corner -> X, then the
        // two crossing spring imprints.
        let (t1far_v, t2far_v) = {
            let ef1 = b
                .boundary_edge_at_vertex_excluding(f_top, far1, e1)
                .ok_or(TopoError::Precondition("mitre: top far edge 1"))?;
            let m1 = n_top.cross(sp1_top.dir);
            let p1 = b
                .line_crosses_edge(ef1, sp1_top.origin, m1)
                .ok_or(TopoError::Precondition("mitre: top spring 1 misses"))?;
            let sv1 = b.split_edge(ef1, p1)?;
            let ef2 = b
                .boundary_edge_at_vertex_excluding(f_top, far2, e2)
                .ok_or(TopoError::Precondition("mitre: top far edge 2"))?;
            let m2 = n_top.cross(sp2_top.dir);
            let p2 = b
                .line_crosses_edge(ef2, sp2_top.origin, m2)
                .ok_or(TopoError::Precondition("mitre: top spring 2 misses"))?;
            let sv2 = b.split_edge(ef2, p2)?;
            (sv1.vertex, sv2.vertex)
        };
        let lp_top = b
            .faces
            .get(f_top)
            .map(|f| f.loops[0])
            .ok_or(TopoError::StaleKey)?;
        let fin_c = b.fin_ending_at_vertex(lp_top, corner)?;
        let spur = b.mev(crate::euler::MevSite::AfterFin(fin_c), x_pt)?;
        let x_v = spur.vertex;
        let fin_x = b.fin_ending_at_vertex(lp_top, x_v)?;
        let fin_t1 = b.fin_ending_at_vertex(lp_top, t1far_v)?;
        let split_t1 = b.split_face(fin_x, fin_t1, None)?;
        if let Some(surf) = b.faces.get(f_top).and_then(|f| f.surface)
            && let Some(nf) = b.faces.get_mut(split_t1.face_new)
        {
            nf.surface = Some(surf);
        }
        b.attach_edge_curve(split_t1.edge, Curve3::Line(sp1_top), true);
        // The piece containing far2's split vertex hosts the second cut.
        let host2 = if b.faces_at_vertex(t2far_v).contains(&split_t1.face_new) {
            split_t1.face_new
        } else {
            split_t1.face_old
        };
        let lp_h2 = b
            .faces
            .get(host2)
            .map(|f| f.loops[0])
            .ok_or(TopoError::StaleKey)?;
        let fin_x2 = b.fin_ending_at_vertex(lp_h2, x_v)?;
        let fin_t2 = b.fin_ending_at_vertex(lp_h2, t2far_v)?;
        let split_t2 = b.split_face(fin_x2, fin_t2, None)?;
        if let Some(surf) = b.faces.get(host2).and_then(|f| f.surface)
            && let Some(nf) = b.faces.get_mut(split_t2.face_new)
        {
            nf.surface = Some(surf);
        }
        b.attach_edge_curve(split_t2.edge, Curve3::Line(sp2_top), true);

        // Far-end caps (the standard fillet end treatment).
        let split_cap = |b: &mut Body,
                         v_far: crate::entity::VertexKey,
                         spine: &Line3,
                         t_end: crate::entity::VertexKey,
                         s_end: crate::entity::VertexKey,
                         sharp: EdgeKey|
         -> Result<(), TopoError> {
            // The cap is the face at the far vertex NOT carrying the
            // sharp edge (both trim pieces do).
            let cap = b
                .faces_at_vertex(v_far)
                .into_iter()
                .find(|&f| !b.face_has_edge(f, sharp))
                .ok_or(TopoError::Precondition("mitre: no far cap"))?;
            let pc = b
                .vertices
                .get(v_far)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let centre = spine.origin + spine.dir * ((pc - spine.origin).dot(spine.dir));
            let p_t = b
                .vertices
                .get(t_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let ex = (p_t - centre)
                .try_normalize()
                .ok_or(TopoError::Precondition("mitre: arc axis"))?;
            let arc = keel_geom::curve::Circle3::new(centre, ex, spine.dir.cross(ex), radius)
                .map_err(|_| TopoError::Precondition("mitre: bad arc"))?;
            b.split_blend_cap(cap, t_end, s_end, Curve3::Circle(arc))?;
            Ok(())
        };
        split_cap(&mut b, far1, &blend1.spine, t1far_v, a1far, e1)?;
        split_cap(&mut b, far2, &blend2.spine, t2far_v, a2far, e2)?;
        let _ = (strip1, strip2, split_t1, split_t2);

        // Dissolve: merge each top trim with its side strip across the
        // sharp edge, then the far corner chains.
        b.kef(e1)?;
        b.kef(e2)?;
        for (t_end, v_far, s_end) in [(t1far_v, far1, a1far), (t2far_v, far2, a2far)] {
            let stub = b
                .edge_between(t_end, v_far)
                .ok_or(TopoError::Precondition("mitre: no far stub"))?;
            b.kef(stub)?;
            let spur_e = b
                .edge_between(v_far, s_end)
                .ok_or(TopoError::Precondition("mitre: no far spur"))?;
            b.kev(spur_e)?;
        }

        // The corner: relocate the old vertex onto the mitre ellipse and
        // recurve its two edges (the top spur and the vertical stub) as
        // exact ellipse sub-arcs shared by the two blends.
        let a_vec = w_pt - m_pt;
        let b_vec = x_pt - m_pt;
        if a_vec.dot(b_vec).abs() > 1e-9 * a_vec.norm() * b_vec.norm() {
            return Err(TopoError::Precondition(
                "mitre: non-perpendicular configuration (follow-up)",
            ));
        }
        let mid = m_pt
            + a_vec * core::f64::consts::FRAC_1_SQRT_2
            + b_vec * core::f64::consts::FRAC_1_SQRT_2;
        if let Some(v) = b.vertices.get_mut(corner) {
            v.point = mid;
        }
        let ellipse = keel_geom::curve::Ellipse3::new(
            m_pt,
            a_vec
                .try_normalize()
                .ok_or(TopoError::Precondition("mitre: ellipse axis"))?,
            b_vec
                .try_normalize()
                .ok_or(TopoError::Precondition("mitre: ellipse axis"))?,
            a_vec.norm(),
            b_vec.norm(),
        )
        .map_err(|_| TopoError::Precondition("mitre: bad ellipse"))?;
        let spur_edge = b
            .edge_between(corner, x_v)
            .ok_or(TopoError::Precondition("mitre: no corner spur"))?;
        b.attach_edge_curve(spur_edge, Curve3::Ellipse(ellipse), true);
        let v_stub = b
            .edge_between(corner, w_v)
            .ok_or(TopoError::Precondition("mitre: no corner stub"))?;
        b.attach_edge_curve(v_stub, Curve3::Ellipse(ellipse), true);

        // Attach the blend cylinders (each face = its trim + strip,
        // reachable from its spring-side edge).
        let blend1_face = b
            .faces_around_edge(spr1s_edge)
            .into_iter()
            .find(|f| *f != s1k)
            .ok_or(TopoError::Precondition("mitre: no blend 1 face"))?;
        let blend2_face = b
            .faces_around_edge(spr2s_edge)
            .into_iter()
            .find(|f| *f != s2k)
            .ok_or(TopoError::Precondition("mitre: no blend 2 face"))?;
        b.attach_face_surface(
            blend1_face,
            SurfaceGeom::Analytic(Surface3::Cylinder(blend1.surface.clone())),
            true,
        );
        b.attach_face_surface(
            blend2_face,
            SurfaceGeom::Analytic(Surface3::Cylinder(blend2.surface.clone())),
            true,
        );

        b.validate()
            .map_err(|_| TopoError::Precondition("mitre: result invalid"))?;
        Ok(b)
    }

    /// Round a convex trihedral corner with the exact SPHERE-OCTANT
    /// vertex blend (item 51, dossier 53 Q1): the three edge fillets
    /// are exact cylinders whose axes all pass through M, the common
    /// point of the three inward offset planes, and they are capped by
    /// the spherical patch centred at M (radius r) tangent to each
    /// support at q_i = M + n_i r. Each cylinder meets the sphere along
    /// the exact quarter circle of radius r about M in the plane
    /// perpendicular to its edge.
    ///
    /// Scope: three planar supports with all-convex edges and equal
    /// radius; the dihedrals need NOT be perpendicular (dossier 53
    /// milestone 2: the inscribed sphere exists whenever the three
    /// inward offset planes meet, and every spine passes through that
    /// point, so the perpendicular-cube surgery generalizes verbatim;
    /// only the corner-arc frame and the spherical patch's mass
    /// integration needed generalizing). Setbacks and unequal radii
    /// are the dossier 53 Q2/Q3 follow-ups.
    /// Record the SHORT arc between an edge's endpoints as its sweep
    /// (bounds.0-relative): the arc identity for blend arcs that are
    /// less than a half revolution by construction.
    pub(crate) fn record_short_arc_sweep(
        &mut self,
        edge: EdgeKey,
        arc: &keel_geom::curve::Circle3,
    ) {
        let tau = core::f64::consts::TAU;
        let Some((b0, b1)) = self.edges.get(edge).map(|e| e.bounds) else {
            return;
        };
        let (Some(p0), Some(p1)) = (
            self.vertices.get(b0).map(|v| v.point),
            self.vertices.get(b1).map(|v| v.point),
        ) else {
            return;
        };
        let mut s = (arc.project(p1) - arc.project(p0)).rem_euclid(tau);
        if s > core::f64::consts::PI {
            s -= tau;
        }
        self.set_edge_arc_sweep(edge, s);
    }

    pub fn fillet_corner_octant(
        &self,
        corner: crate::entity::VertexKey,
        radius: f64,
    ) -> Result<Body, TopoError> {
        if !(radius.is_finite() && radius > 0.0) {
            return Err(TopoError::Precondition("octant: bad radius"));
        }
        let corner_pt = self.vertices.get(corner).ok_or(TopoError::StaleKey)?.point;
        // The three edges meeting at the corner, with their far vertices.
        let edges: Vec<(EdgeKey, crate::entity::VertexKey)> = self
            .edges
            .iter()
            .filter_map(|(k, e)| {
                if e.bounds.0 == corner {
                    Some((k, e.bounds.1))
                } else if e.bounds.1 == corner {
                    Some((k, e.bounds.0))
                } else {
                    None
                }
            })
            .collect();
        if edges.len() != 3 {
            return Err(TopoError::Precondition("octant: corner needs three edges"));
        }
        // The three support faces; each carries exactly two of the edges.
        let mut faces: Vec<crate::entity::FaceKey> = Vec::new();
        for &(e, _) in &edges {
            for f in self.faces_around_edge(e) {
                if !faces.contains(&f) {
                    faces.push(f);
                }
            }
        }
        if faces.len() != 3 {
            return Err(TopoError::Precondition("octant: corner needs three faces"));
        }
        let mut n = [Vec3::ZERO; 3];
        let mut face_edges = [[0usize; 2]; 3];
        for (i, &f) in faces.iter().enumerate() {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition(
                    "octant: non-planar support (follow-up)",
                ));
            }
            n[i] = self
                .face_outward_normal(f)
                .ok_or(TopoError::Precondition("octant: support normal"))?;
            let mut slot = 0usize;
            for (j, &(e, _)) in edges.iter().enumerate() {
                if self.faces_around_edge(e).contains(&f) {
                    if slot == 2 {
                        return Err(TopoError::Precondition("octant: face/edge incidence"));
                    }
                    face_edges[i][slot] = j;
                    slot += 1;
                }
            }
            if slot != 2 {
                return Err(TopoError::Precondition("octant: face/edge incidence"));
            }
        }
        // General trihedral corner (dossier 53 milestone 2): the
        // supports need not be mutually perpendicular; the inscribed
        // sphere exists whenever the three inward offset planes meet
        // at one point (checked below) and every edge is convex
        // (validated by blend_cylinder_for_edge). Degenerate near-
        // parallel support pairs are rejected by the triple-product
        // guard on M.
        // M: the three INWARD offset planes' (n_i . x = n_i . p_i - r)
        // common point, by triple products.
        let m_pt = {
            let mut d = [0.0f64; 3];
            for i in 0..3 {
                let p = self
                    .face_outer_loop_points(faces[i])
                    .first()
                    .copied()
                    .ok_or(TopoError::Precondition("octant: empty support"))?;
                d[i] = n[i].dot(p) - radius;
            }
            let den = n[0].dot(n[1].cross(n[2]));
            if den.abs() < 1e-12 {
                return Err(TopoError::Precondition("octant: degenerate supports"));
            }
            (n[1].cross(n[2]) * d[0] + n[2].cross(n[0]) * d[1] + n[0].cross(n[1]) * d[2])
                * (1.0 / den)
        };
        // q_i: the sphere's tangency foot on support i (both of that
        // face's springs meet there).
        let q = [
            m_pt + n[0] * radius,
            m_pt + n[1] * radius,
            m_pt + n[2] * radius,
        ];
        // Per-edge exact cylinders (validates convexity); their axes all
        // pass through M. Edge directions point away from the corner.
        let mut blends = Vec::with_capacity(3);
        let mut dir = [Vec3::ZERO; 3];
        for (j, &(e, vfar)) in edges.iter().enumerate() {
            blends.push(self.blend_cylinder_for_edge(e, radius)?);
            let far_pt = self.vertices.get(vfar).ok_or(TopoError::StaleKey)?.point;
            dir[j] = (far_pt - corner_pt)
                .try_normalize()
                .ok_or(TopoError::Precondition("octant: zero edge"))?;
        }

        let mut b = self.clone();
        // Per-face surgery (the mitre-top treatment on all three faces):
        // split the two far boundaries at the spring crossings, spur the
        // corner to q_i, then two face splits along the springs.
        let mut far_v = [[corner; 2]; 3];
        let mut q_v = [corner; 3];
        let mut spring_edge = [[EdgeKey::sentinel(); 2]; 3];
        let mut kept = [crate::entity::FaceKey::sentinel(); 3];
        for i in 0..3 {
            let f = faces[i];
            let springs = [
                Line3 {
                    origin: q[i],
                    dir: dir[face_edges[i][0]],
                },
                Line3 {
                    origin: q[i],
                    dir: dir[face_edges[i][1]],
                },
            ];
            for s in 0..2 {
                let (e, vfar) = edges[face_edges[i][s]];
                let ef = b
                    .boundary_edge_at_vertex_excluding(f, vfar, e)
                    .ok_or(TopoError::Precondition("octant: no far edge"))?;
                let m = n[i].cross(springs[s].dir);
                let p = b.line_crosses_edge(ef, springs[s].origin, m).ok_or(
                    TopoError::Precondition("octant: spring misses far edge (overflow?)"),
                )?;
                far_v[i][s] = b.split_edge(ef, p)?.vertex;
            }
            let lp = b
                .faces
                .get(f)
                .map(|x| x.loops[0])
                .ok_or(TopoError::StaleKey)?;
            let fin_c = b.fin_ending_at_vertex(lp, corner)?;
            q_v[i] = b.mev(crate::euler::MevSite::AfterFin(fin_c), q[i])?.vertex;
            let fin_q = b.fin_ending_at_vertex(lp, q_v[i])?;
            let fin_t = b.fin_ending_at_vertex(lp, far_v[i][0])?;
            let split1 = b.split_face(fin_q, fin_t, None)?;
            if let Some(surf) = b.faces.get(f).and_then(|x| x.surface)
                && let Some(nf) = b.faces.get_mut(split1.face_new)
            {
                nf.surface = Some(surf);
            }
            b.attach_edge_curve(split1.edge, Curve3::Line(springs[0]), true);
            spring_edge[i][0] = split1.edge;
            let host = if b.faces_at_vertex(far_v[i][1]).contains(&split1.face_new) {
                split1.face_new
            } else {
                split1.face_old
            };
            let lp_h = b
                .faces
                .get(host)
                .map(|x| x.loops[0])
                .ok_or(TopoError::StaleKey)?;
            let fin_q2 = b.fin_ending_at_vertex(lp_h, q_v[i])?;
            let fin_t2 = b.fin_ending_at_vertex(lp_h, far_v[i][1])?;
            let split2 = b.split_face(fin_q2, fin_t2, None)?;
            if let Some(surf) = b.faces.get(host).and_then(|x| x.surface)
                && let Some(nf) = b.faces.get_mut(split2.face_new)
            {
                nf.surface = Some(surf);
            }
            b.attach_edge_curve(split2.edge, Curve3::Line(springs[1]), true);
            spring_edge[i][1] = split2.edge;
            // The kept support piece carries neither sharp edge.
            kept[i] = if b.face_has_edge(split2.face_new, edges[face_edges[i][1]].0) {
                split2.face_old
            } else {
                split2.face_new
            };
        }
        // The (face, slot) incidences of each edge, for the far caps and
        // the cylinder bands.
        let edge_inc = |j: usize| -> [(usize, usize); 2] {
            let mut out = [(usize::MAX, usize::MAX); 2];
            let mut k = 0usize;
            for (i, fe) in face_edges.iter().enumerate() {
                for (s, &jj) in fe.iter().enumerate() {
                    if jj == j {
                        out[k] = (i, s);
                        k += 1;
                    }
                }
            }
            out
        };
        // Far-end caps: the standard fillet end treatment per edge.
        for (j, &(e, vfar)) in edges.iter().enumerate() {
            let [(ia, sa), (ib, sb)] = edge_inc(j);
            let (t_end, s_end) = (far_v[ia][sa], far_v[ib][sb]);
            let cap = b
                .faces_at_vertex(vfar)
                .into_iter()
                .find(|&f| !b.face_has_edge(f, e))
                .ok_or(TopoError::Precondition("octant: no far cap"))?;
            let spine = &blends[j].spine;
            let pc = b
                .vertices
                .get(vfar)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let centre = spine.origin + spine.dir * ((pc - spine.origin).dot(spine.dir));
            let p_t = b
                .vertices
                .get(t_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let ex = (p_t - centre)
                .try_normalize()
                .ok_or(TopoError::Precondition("octant: arc axis"))?;
            let arc = keel_geom::curve::Circle3::new(centre, ex, spine.dir.cross(ex), radius)
                .map_err(|_| TopoError::Precondition("octant: bad far arc"))?;
            let cap_edge = b.split_blend_cap(cap, t_end, s_end, Curve3::Circle(arc))?;
            // Record the arc identity: the cap arc is the SHORT quarter
            // (the long way drew ghost three-quarter circles in the
            // wireframe; true_arc_span cannot discriminate here since
            // both candidates lie on the adjacent faces' tessellations).
            b.record_short_arc_sweep(cap_edge, &arc);
        }
        // Dissolve the sharp edges (each merges its two support trims
        // into one blend face), then the far corner chains.
        for &(e, _) in &edges {
            b.kef(e)?;
        }
        for (j, &(_, vfar)) in edges.iter().enumerate() {
            let [(ia, sa), (ib, sb)] = edge_inc(j);
            let stub = b
                .edge_between(far_v[ia][sa], vfar)
                .ok_or(TopoError::Precondition("octant: no far stub"))?;
            b.kef(stub)?;
            let spur = b
                .edge_between(vfar, far_v[ib][sb])
                .ok_or(TopoError::Precondition("octant: no far spur"))?;
            b.kev(spur)?;
        }
        // Carve the octant out of each blend face: split along the exact
        // quarter circle (centre M, radius r, plane perpendicular to the
        // edge) between the two q points, and give the band its cylinder.
        for (j, blend) in blends.iter().enumerate() {
            let [(ia, sa), (ib, _)] = edge_inc(j);
            let blend_face = b
                .faces_around_edge(spring_edge[ia][sa])
                .into_iter()
                .find(|&f| f != kept[ia])
                .ok_or(TopoError::Precondition("octant: no blend face"))?;
            let lp = b
                .faces
                .get(blend_face)
                .map(|x| x.loops[0])
                .ok_or(TopoError::StaleKey)?;
            let fa = b.fin_ending_at_vertex(lp, q_v[ia])?;
            let fb = b.fin_ending_at_vertex(lp, q_v[ib])?;
            let split = b.split_face(fa, fb, None)?;
            // The corner arc: the circle (centre M, radius r) in the
            // plane PERPENDICULAR TO THE EDGE through M. Both support
            // normals of edge j are perpendicular to the edge, so both
            // q feet lie on it; the frame must be orthonormal, so the
            // second axis is dir x n (NOT the other normal, which is
            // only orthogonal for the perpendicular cube corner).
            let ey = dir[j]
                .cross(n[ia])
                .try_normalize()
                .ok_or(TopoError::Precondition("octant: corner arc frame"))?;
            let arc = keel_geom::curve::Circle3::new(m_pt, n[ia], ey, radius)
                .map_err(|_| TopoError::Precondition("octant: bad corner arc"))?;
            b.attach_edge_curve(split.edge, Curve3::Circle(arc), true);
            // The corner arc is the short quarter between the q feet.
            b.record_short_arc_sweep(split.edge, &arc);
            let band = if b.faces_at_vertex(corner).contains(&split.face_new) {
                split.face_old
            } else {
                split.face_new
            };
            b.attach_face_surface(
                band,
                SurfaceGeom::Analytic(Surface3::Cylinder(blend.surface.clone())),
                true,
            );
        }
        // Merge the three corner pieces into the single octant face:
        // kill two spurs (each borders two pieces), then the last spur
        // (now dangling) together with the old corner vertex.
        for &qv in q_v.iter().take(2) {
            let spur = b
                .edge_between(corner, qv)
                .ok_or(TopoError::Precondition("octant: no corner spur"))?;
            b.kef(spur)?;
        }
        let spur = b
            .edge_between(corner, q_v[2])
            .ok_or(TopoError::Precondition("octant: no corner spur"))?;
        b.kev(spur)?;
        // The octant face is the one touching all three q vertices.
        let oct = b
            .faces_at_vertex(q_v[0])
            .into_iter()
            .find(|&f| {
                b.faces_at_vertex(q_v[1]).contains(&f) && b.faces_at_vertex(q_v[2]).contains(&f)
            })
            .ok_or(TopoError::Precondition("octant: no sphere face"))?;
        let frame = keel_geom::surface::Frame3::from_z(m_pt, n[0] + n[1] + n[2])
            .map_err(|_| TopoError::Precondition("octant: sphere frame"))?;
        let sphere = keel_geom::surface::Sphere3::new(frame, radius)
            .map_err(|_| TopoError::Precondition("octant: bad sphere"))?;
        b.attach_face_surface(oct, SurfaceGeom::Analytic(Surface3::Sphere(sphere)), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("octant: result invalid"))?;
        Ok(b)
    }

    /// SETBACK vertex blend (dossier 53 Q2/Q3, milestone 3): round a
    /// convex trihedral corner whose three edge blends have UNEQUAL
    /// radii by the Varady-Rockwood setback split. Each ribbon is
    /// stopped at its per-edge setback distance `d` (the cross-
    /// section arc in the plane perpendicular to the edge), straight
    /// PROFILE edges on the supports connect adjacent arc endpoints,
    /// and the resulting 2n-gon hole (n = 3: a hexagon of three arcs
    /// alternating with three profiles) is filled with the
    /// Charrot-Gregory convex-combination patch (pre-2006 prior art;
    /// Gregory twists per Plowman-Charrot), realized as the file-26
    /// CENTRAL SPLIT: six bicubic NURBS quads, each fit and CERTIFIED
    /// against the evaluator by the existing foreign-surface pipeline
    /// and DECLINED when the fit cannot meet tolerance. The patch
    /// meets each band and each support with G1 by construction (the
    /// cross fields live in the host tangent planes; spring tangency
    /// makes the corner data compatible).
    ///
    /// Scope: three planar supports, all-convex edges, straight
    /// profiles. Oracle level per the dossier ladder: validator + fit
    /// certification + bounds (NURBS faces are outside analytic mass
    /// properties, the documented M5 line).
    pub fn fillet_corner_setback(
        &self,
        specs: &[(EdgeKey, f64, f64); 3],
    ) -> Result<Body, TopoError> {
        for &(_, r, d) in specs {
            if !(r.is_finite() && r > 0.0 && d.is_finite() && d > 0.0) {
                return Err(TopoError::Precondition("setback: bad radius/setback"));
            }
        }
        // The shared corner vertex.
        let ends = |e: EdgeKey| -> Result<(crate::entity::VertexKey, crate::entity::VertexKey), TopoError> {
            self.edges
                .get(e)
                .map(|x| x.bounds)
                .ok_or(TopoError::StaleKey)
        };
        let (a0, a1) = ends(specs[0].0)?;
        let (b0, b1) = ends(specs[1].0)?;
        let corner = if a0 == b0 || a0 == b1 { a0 } else { a1 };
        let (c0, c1) = ends(specs[2].0)?;
        if !((corner == b0 || corner == b1) && (corner == c0 || corner == c1)) {
            return Err(TopoError::Precondition("setback: edges share no corner"));
        }
        let corner_pt = self.vertices.get(corner).ok_or(TopoError::StaleKey)?.point;
        // Support faces and incidences (the octant bookkeeping).
        let mut faces: Vec<crate::entity::FaceKey> = Vec::new();
        for &(e, _, _) in specs {
            for f in self.faces_around_edge(e) {
                if !faces.contains(&f) {
                    faces.push(f);
                }
            }
        }
        if faces.len() != 3 {
            return Err(TopoError::Precondition("setback: corner needs three faces"));
        }
        let mut n = [Vec3::ZERO; 3];
        let mut face_edges = [[0usize; 2]; 3];
        for (i, &f) in faces.iter().enumerate() {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition("setback: non-planar support"));
            }
            n[i] = self
                .face_outward_normal(f)
                .ok_or(TopoError::Precondition("setback: support normal"))?;
            let mut slot = 0usize;
            for (j, &(e, _, _)) in specs.iter().enumerate() {
                if self.faces_around_edge(e).contains(&f) {
                    if slot == 2 {
                        return Err(TopoError::Precondition("setback: face/edge incidence"));
                    }
                    face_edges[i][slot] = j;
                    slot += 1;
                }
            }
            if slot != 2 {
                return Err(TopoError::Precondition("setback: face/edge incidence"));
            }
        }
        // Per-edge blends, directions, cross-arc centres and the arc
        // endpoints on each adjacent support (the spring feet at the
        // setback station).
        let mut blends = Vec::with_capacity(3);
        let mut dir = [Vec3::ZERO; 3];
        let mut centre = [Vec3::ZERO; 3];
        for (j, &(e, r, d)) in specs.iter().enumerate() {
            blends.push(self.blend_cylinder_for_edge(e, r)?);
            let (e0, e1) = ends(e)?;
            let vfar = if e0 == corner { e1 } else { e0 };
            let far_pt = self.vertices.get(vfar).ok_or(TopoError::StaleKey)?.point;
            dir[j] = (far_pt - corner_pt)
                .try_normalize()
                .ok_or(TopoError::Precondition("setback: zero edge"))?;
            let spine = &blends[j].spine;
            let st = corner_pt + dir[j] * d;
            centre[j] = spine.origin + spine.dir * ((st - spine.origin).dot(spine.dir));
        }
        // p_end[j][i]: edge j's cross-arc endpoint on face i (only the
        // two incident faces are used).
        let p_end = |j: usize, i: usize| centre[j] + n[i] * specs[j].1;

        let mut b = self.clone();
        // Per-face surgery: far splits at the spring crossings, the
        // corner spur to the first arc endpoint, the spring-j split,
        // the profile spur, the spring-k split.
        let mut far_v = [[corner; 2]; 3];
        let mut pv = [[corner; 2]; 3]; // arc-endpoint vertices per face slot
        let mut spur_e = [EdgeKey::sentinel(); 3];
        let mut spring_edge = [[EdgeKey::sentinel(); 2]; 3];
        let mut kept = [crate::entity::FaceKey::sentinel(); 3];
        for i in 0..3 {
            let f = faces[i];
            let (j, k) = (face_edges[i][0], face_edges[i][1]);
            // Far boundary splits for both springs.
            for (s, &je) in [j, k].iter().enumerate() {
                let (e, _, _) = specs[je];
                let (e0, e1) = ends(e)?;
                let vfar = if e0 == corner { e1 } else { e0 };
                let ef = b
                    .boundary_edge_at_vertex_excluding(f, vfar, e)
                    .ok_or(TopoError::Precondition("setback: no far edge"))?;
                let spring = Line3::new(p_end(je, i), dir[je])
                    .map_err(|_| TopoError::Precondition("setback: spring"))?;
                let m = n[i].cross(spring.dir);
                let p =
                    b.line_crosses_edge(ef, spring.origin, m)
                        .ok_or(TopoError::Precondition(
                            "setback: spring misses far edge (overflow?)",
                        ))?;
                far_v[i][s] = b.split_edge(ef, p)?.vertex;
            }
            let lp = b
                .faces
                .get(f)
                .map(|x| x.loops[0])
                .ok_or(TopoError::StaleKey)?;
            // Corner spur to A = edge-j's endpoint on this face.
            let fin_c = b.fin_ending_at_vertex(lp, corner)?;
            let va = b
                .mev(crate::euler::MevSite::AfterFin(fin_c), p_end(j, i))?
                .vertex;
            pv[i][0] = va;
            spur_e[i] = b
                .edge_between(corner, va)
                .ok_or(TopoError::Precondition("setback: no corner spur"))?;
            // Spring-j split: A to the far crossing.
            let fin_a = b.fin_ending_at_vertex(lp, va)?;
            let fin_t = b.fin_ending_at_vertex(lp, far_v[i][0])?;
            let split1 = b.split_face(fin_a, fin_t, None)?;
            if let Some(surf) = b.faces.get(f).and_then(|x| x.surface)
                && let Some(nf) = b.faces.get_mut(split1.face_new)
            {
                nf.surface = Some(surf);
            }
            b.attach_edge_curve(
                split1.edge,
                Curve3::Line(
                    Line3::new(p_end(j, i), dir[j])
                        .map_err(|_| TopoError::Precondition("setback: spring"))?,
                ),
                true,
            );
            spring_edge[i][0] = split1.edge;
            // The host half carries the second far crossing.
            let host = if b.faces_at_vertex(far_v[i][1]).contains(&split1.face_new) {
                split1.face_new
            } else {
                split1.face_old
            };
            let lp_h = b
                .faces
                .get(host)
                .map(|x| x.loops[0])
                .ok_or(TopoError::StaleKey)?;
            // Profile spur A -> B, then the spring-k split from B.
            let fin_a2 = b.fin_ending_at_vertex(lp_h, va)?;
            let vb = b
                .mev(crate::euler::MevSite::AfterFin(fin_a2), p_end(k, i))?
                .vertex;
            pv[i][1] = vb;
            let prof = b
                .edge_between(va, vb)
                .ok_or(TopoError::Precondition("setback: no profile"))?;
            b.attach_edge_curve(
                prof,
                Curve3::Line(
                    Line3::new(
                        p_end(j, i),
                        (p_end(k, i) - p_end(j, i))
                            .try_normalize()
                            .ok_or(TopoError::Precondition("setback: profile direction"))?,
                    )
                    .map_err(|_| TopoError::Precondition("setback: profile"))?,
                ),
                true,
            );
            let fin_b = b.fin_ending_at_vertex(lp_h, vb)?;
            let fin_t2 = b.fin_ending_at_vertex(lp_h, far_v[i][1])?;
            let split2 = b.split_face(fin_b, fin_t2, None)?;
            if let Some(surf) = b.faces.get(host).and_then(|x| x.surface)
                && let Some(nf) = b.faces.get_mut(split2.face_new)
            {
                nf.surface = Some(surf);
            }
            b.attach_edge_curve(
                split2.edge,
                Curve3::Line(
                    Line3::new(p_end(k, i), dir[k])
                        .map_err(|_| TopoError::Precondition("setback: spring"))?,
                ),
                true,
            );
            spring_edge[i][1] = split2.edge;
            kept[i] = if b.face_has_edge(split2.face_new, specs[k].0) {
                split2.face_old
            } else {
                split2.face_new
            };
        }
        // Edge incidences for the far caps and bands.
        let edge_inc = |j: usize| -> [(usize, usize); 2] {
            let mut out = [(usize::MAX, usize::MAX); 2];
            let mut kk = 0usize;
            for (i, fe) in face_edges.iter().enumerate() {
                for (s, &jj) in fe.iter().enumerate() {
                    if jj == j {
                        out[kk] = (i, s);
                        kk += 1;
                    }
                }
            }
            out
        };
        // Far caps (the standard perpendicular end treatment).
        for (j, &(e, r, _)) in specs.iter().enumerate() {
            let (e0, e1) = ends(e)?;
            let vfar = if e0 == corner { e1 } else { e0 };
            let [(ia, sa), (ib, sb)] = edge_inc(j);
            let (t_end, s_end) = (far_v[ia][sa], far_v[ib][sb]);
            let cap = b
                .faces_at_vertex(vfar)
                .into_iter()
                .find(|&f| !b.face_has_edge(f, e))
                .ok_or(TopoError::Precondition("setback: no far cap"))?;
            let spine = &blends[j].spine;
            let pc = b
                .vertices
                .get(vfar)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let cc = spine.origin + spine.dir * ((pc - spine.origin).dot(spine.dir));
            let p_t = b
                .vertices
                .get(t_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let ex = (p_t - cc)
                .try_normalize()
                .ok_or(TopoError::Precondition("setback: arc axis"))?;
            let arc = keel_geom::curve::Circle3::new(cc, ex, spine.dir.cross(ex), r)
                .map_err(|_| TopoError::Precondition("setback: bad far arc"))?;
            let cap_edge = b.split_blend_cap(cap, t_end, s_end, Curve3::Circle(arc))?;
            // Arc identity (the wireframe ghost-circle class).
            b.record_short_arc_sweep(cap_edge, &arc);
        }
        // Dissolve: the sharps merge the strips into wings, two corner
        // spurs merge the wings, the third collapses with the corner;
        // then the standard far chains.
        for &(e, _, _) in specs {
            b.kef(e)?;
        }
        for &sp in spur_e.iter().take(2) {
            b.kef(sp)?;
        }
        b.kev(spur_e[2])?;
        for (j, &(e, _, _)) in specs.iter().enumerate() {
            let _ = e;
            let (e0, e1) = ends(specs[j].0)?;
            let vfar = if e0 == corner { e1 } else { e0 };
            let [(ia, sa), (ib, sb)] = edge_inc(j);
            let stub = b
                .edge_between(far_v[ia][sa], vfar)
                .ok_or(TopoError::Precondition("setback: no far stub"))?;
            b.kef(stub)?;
            let spur = b
                .edge_between(vfar, far_v[ib][sb])
                .ok_or(TopoError::Precondition("setback: no far spur"))?;
            b.kev(spur)?;
        }
        // Peel the three bands off the merged complex along the exact
        // cross-section arcs; the hexagon face remains.
        let mut hex_face = crate::entity::FaceKey::sentinel();
        for (j, blend) in blends.iter().enumerate() {
            let [(ia, sa), (ib, sb)] = edge_inc(j);
            let host = b
                .faces_around_edge(spring_edge[ia][sa])
                .into_iter()
                .find(|&f| f != kept[ia])
                .ok_or(TopoError::Precondition("setback: no band host"))?;
            let lp = b
                .faces
                .get(host)
                .map(|x| x.loops[0])
                .ok_or(TopoError::StaleKey)?;
            let (va, vb) = (pv[ia][sa], pv[ib][sb]);
            let fa = b.fin_ending_at_vertex(lp, va)?;
            let fb = b.fin_ending_at_vertex(lp, vb)?;
            let split = b.split_face(fa, fb, None)?;
            let ey = dir[j]
                .cross(n[ia])
                .try_normalize()
                .ok_or(TopoError::Precondition("setback: arc frame"))?;
            let arc = keel_geom::curve::Circle3::new(centre[j], n[ia], ey, specs[j].1)
                .map_err(|_| TopoError::Precondition("setback: bad cross arc"))?;
            b.attach_edge_curve(split.edge, Curve3::Circle(arc), true);
            // Arc identity for the cross arc.
            b.record_short_arc_sweep(split.edge, &arc);
            let band = if b.face_has_edge(split.face_new, spring_edge[ia][sa]) {
                split.face_new
            } else {
                split.face_old
            };
            b.attach_face_surface(
                band,
                SurfaceGeom::Analytic(Surface3::Cylinder(blend.surface.clone())),
                true,
            );
            hex_face = if band == split.face_new {
                split.face_old
            } else {
                split.face_new
            };
        }
        // Build the Charrot-Gregory evaluator from the hexagon's loop
        // in fin order.
        use keel_geom::corner::{CornerPatch, HexSide, QuadPatch, hex_vertex};
        let lp_hex = b
            .faces
            .get(hex_face)
            .map(|x| x.loops[0])
            .ok_or(TopoError::StaleKey)?;
        let mut side_list: Vec<HexSide> = Vec::new();
        let mut side_vertices: Vec<crate::entity::VertexKey> = Vec::new();
        let mut side_edges: Vec<EdgeKey> = Vec::new();
        {
            let entry = b
                .loops
                .get(lp_hex)
                .and_then(|l| l.fin)
                .ok_or(TopoError::Precondition("setback: empty hexagon"))?;
            let mut cur = entry;
            loop {
                let fin = b.fins.get(cur).ok_or(TopoError::StaleKey)?;
                let edge = b.edges.get(fin.edge).ok_or(TopoError::StaleKey)?;
                let sv = b
                    .fin_start_vertex(cur)
                    .ok_or(TopoError::Precondition("setback: open hexagon"))?;
                let ps = b
                    .vertices
                    .get(sv)
                    .map(|x| x.point)
                    .ok_or(TopoError::StaleKey)?;
                let pe = b
                    .fin_end_vertex(cur)
                    .and_then(|v| b.vertices.get(v))
                    .map(|x| x.point)
                    .ok_or(TopoError::StaleKey)?;
                side_vertices.push(sv);
                side_edges.push(fin.edge);
                match edge.curve.and_then(|(ck, _)| b.curves.get(ck)) {
                    Some(Curve3::Circle(c)) => {
                        let c = *c;
                        let ang = |p: Vec3| {
                            (p - c.center)
                                .dot(c.y_axis)
                                .atan2((p - c.center).dot(c.x_axis))
                        };
                        let (aa, ab) = (ang(ps), ang(pe));
                        let mut sweep = ab - aa;
                        let pi = core::f64::consts::PI;
                        while sweep <= -pi {
                            sweep += core::f64::consts::TAU;
                        }
                        while sweep > pi {
                            sweep -= core::f64::consts::TAU;
                        }
                        // The owning edge's spine axis.
                        let j = (0..3)
                            .find(|&j| (centre[j] - c.center).norm() < 1e-9)
                            .ok_or(TopoError::Precondition("setback: stray arc"))?;
                        side_list.push(HexSide::Arc {
                            circle: c,
                            t0: aa,
                            t1: aa + sweep,
                            axis: dir[j],
                        });
                    }
                    _ => side_list.push(HexSide::Seg { a: ps, b: pe }),
                }
                cur = fin.next;
                if cur == entry {
                    break;
                }
            }
        }
        if side_list.len() != 6 {
            return Err(TopoError::Precondition("setback: hexagon side count"));
        }
        let sides: [HexSide; 6] = side_list
            .try_into()
            .map_err(|_| TopoError::Precondition("setback: hexagon sides"))?;
        let patch =
            CornerPatch::new(sides).map_err(|_| TopoError::Precondition("setback: bad hexagon"))?;
        // Central split: midpoints on all six sides, the centre vertex,
        // six quads.
        let mut mid_v = [corner; 6];
        for s in 0..6 {
            let edge = b.edges.get(side_edges[s]).ok_or(TopoError::StaleKey)?;
            let mp = match edge.curve.and_then(|(ck, _)| b.curves.get(ck)) {
                Some(Curve3::Circle(c)) => {
                    let c = *c;
                    let (v0, v1) = edge.bounds;
                    let p0 = b
                        .vertices
                        .get(v0)
                        .map(|x| x.point)
                        .ok_or(TopoError::StaleKey)?;
                    let p1 = b
                        .vertices
                        .get(v1)
                        .map(|x| x.point)
                        .ok_or(TopoError::StaleKey)?;
                    let ang = |p: Vec3| {
                        (p - c.center)
                            .dot(c.y_axis)
                            .atan2((p - c.center).dot(c.x_axis))
                    };
                    let (aa, ab) = (ang(p0), ang(p1));
                    let mut sweep = ab - aa;
                    let pi = core::f64::consts::PI;
                    while sweep <= -pi {
                        sweep += core::f64::consts::TAU;
                    }
                    while sweep > pi {
                        sweep -= core::f64::consts::TAU;
                    }
                    c.point(aa + 0.5 * sweep)
                }
                _ => {
                    let (v0, v1) = edge.bounds;
                    let p0 = b
                        .vertices
                        .get(v0)
                        .map(|x| x.point)
                        .ok_or(TopoError::StaleKey)?;
                    let p1 = b
                        .vertices
                        .get(v1)
                        .map(|x| x.point)
                        .ok_or(TopoError::StaleKey)?;
                    (p0 + p1) * 0.5
                }
            };
            let split = b.split_edge(side_edges[s], mp)?;
            mid_v[s] = split.vertex;
            // split_edge children keep the parent's carrier but not its
            // sweep: re-record the halves' short arcs.
            if let Some(Curve3::Circle(c)) = b
                .edges
                .get(split.edge_a)
                .and_then(|e| e.curve)
                .and_then(|(ck, _)| b.curves.get(ck))
                .cloned()
                .map(Some)
                .unwrap_or(None)
            {
                b.record_short_arc_sweep(split.edge_a, &c);
                b.record_short_arc_sweep(split.edge_b, &c);
            }
        }
        let centre_pt = patch.eval(0.0, 0.0);
        let lp_hex = b
            .faces
            .get(hex_face)
            .map(|x| x.loops[0])
            .ok_or(TopoError::StaleKey)?;
        let fin_m0 = b.fin_ending_at_vertex(lp_hex, mid_v[0])?;
        let vc = b
            .mev(crate::euler::MevSite::AfterFin(fin_m0), centre_pt)?
            .vertex;
        let mut pieces = vec![hex_face];
        for &mv in mid_v.iter().skip(1) {
            // Find the piece whose loop carries both vc and this
            // midpoint, then split between them.
            let mut done = false;
            for idx in 0..pieces.len() {
                let pf = pieces[idx];
                let lpp = b
                    .faces
                    .get(pf)
                    .map(|x| x.loops[0])
                    .ok_or(TopoError::StaleKey)?;
                let (Ok(fc), Ok(fm)) = (
                    b.fin_ending_at_vertex(lpp, vc),
                    b.fin_ending_at_vertex(lpp, mv),
                ) else {
                    continue;
                };
                let sp = b.split_face(fc, fm, None)?;
                pieces.push(sp.face_new);
                done = true;
                let _ = pf;
                break;
            }
            if !done {
                return Err(TopoError::Precondition("setback: central split"));
            }
        }
        if pieces.len() != 6 {
            return Err(TopoError::Precondition("setback: quad count"));
        }
        // Fit each domain quad and attach the certified NURBS. Quad i
        // spans (V_i, mid(S_i), centre, mid(S_{i-1})); identify its
        // face by the 3D hexagon corner vertex it touches.
        let fit_tol = 1e-4;
        for (i, &cv) in side_vertices.iter().enumerate() {
            let quad_face = *pieces
                .iter()
                .find(|&&f| {
                    b.faces_at_vertex(cv).contains(&f) && b.faces_at_vertex(vc).contains(&f)
                })
                .ok_or(TopoError::Precondition("setback: lost quad"))?;
            let prev = (i + 5) % 6;
            let mid = |s: usize| -> (f64, f64) {
                let (ax, ay) = hex_vertex(s);
                let (bx, by) = hex_vertex(s + 1);
                (0.5 * (ax + bx), 0.5 * (ay + by))
            };
            let qp = QuadPatch {
                patch: &patch,
                quad: [hex_vertex(i), mid(i), (0.0, 0.0), mid(prev)],
            };
            let fit = keel_geom::foreign::fit_foreign_surface(&qp, fit_tol)
                .map_err(|_| TopoError::Precondition("setback: quad fit failed"))?;
            if fit.tol_achieved > fit_tol {
                return Err(TopoError::Precondition(
                    "setback: quad fit beyond tolerance (decline)",
                ));
            }
            // Outward sense: the patch separates the material from the
            // REMOVED corner pocket, so outward points TOWARD the old
            // corner (task 45: the inverted predicate read every quad
            // inward: areas exact, flux sign flipped, mesh volume ~2x
            // the quads' flux too low, the dark sawtooth rendering; the
            // in-tree config's loose volume bounds hid it).
            let lg = fit
                .surface
                .local_geometry(0.5, 0.5)
                .map_err(|_| TopoError::Precondition("setback: quad geometry"))?;
            let sense = lg.normal.dot(corner_pt - lg.point) > 0.0;
            b.attach_face_surface(quad_face, SurfaceGeom::Nurbs(fit.surface), sense);
        }
        b.validate()
            .map_err(|_| TopoError::Precondition("setback: result invalid"))?;
        Ok(b)
    }
}

/// The exact ellipse where a cone meets a plane (the variable-radius
/// fillet's cap arcs): expand the cone's implicit quadric in plane
/// coordinates, solve the 2x2 center system, and diagonalize the
/// quadratic part (closed-form eigen) for the axes. `None` when the
/// section is not an ellipse (plane too steep vs the half-angle).
fn cone_plane_ellipse(
    cone: &keel_geom::surface::Cone3,
    plane_p: Vec3,
    plane_n: Vec3,
) -> Option<keel_geom::curve::Ellipse3> {
    let apex = {
        // The cone's apex: radius(v) = radius + v tan(alpha) hits 0 at
        // v = -radius / tan(alpha).
        let t = cone.half_angle.tan();
        if t.abs() < 1e-15 {
            return None;
        }
        cone.frame.origin + cone.frame.z * (-cone.radius / t)
    };
    let u = cone.frame.z;
    let ta2 = cone.half_angle.tan().powi(2);
    let n = plane_n.try_normalize()?;
    // 2D basis in the plane.
    let seed = if n.x.abs() < 0.9 {
        Vec3::new(1.0, 0.0, 0.0)
    } else {
        Vec3::new(0.0, 1.0, 0.0)
    };
    let g1 = (seed - n * seed.dot(n)).try_normalize()?;
    let g2 = n.cross(g1);
    // F(w) = |w|^2 - (1 + ta2)(w.u)^2 with w = X - apex,
    // X = q0 + x g1 + y g2 (q0 = the plane point).
    let w0 = plane_p - apex;
    let c = 1.0 + ta2;
    let (u1, u2, u0) = (g1.dot(u), g2.dot(u), w0.dot(u));
    // Quadratic coefficients of F in (x, y):
    let axx = 1.0 - c * u1 * u1;
    let ayy = 1.0 - c * u2 * u2;
    let axy = -c * u1 * u2; // coefficient of 2xy is 2*axy
    let bx = w0.dot(g1) - c * u0 * u1;
    let by = w0.dot(g2) - c * u0 * u2;
    let f0 = w0.dot(w0) - c * u0 * u0;
    // Center: gradient zero -> [axx axy; axy ayy] [x;y] = -[bx; by].
    let det = axx * ayy - axy * axy;
    if det.abs() < 1e-15 {
        return None;
    }
    let cx = (-bx * ayy + by * axy) / det;
    let cy = (-by * axx + bx * axy) / det;
    let fc = axx * cx * cx + 2.0 * axy * cx * cy + ayy * cy * cy + 2.0 * (bx * cx + by * cy) + f0;
    // Eigen of [[axx, axy],[axy, ayy]] (closed form).
    let tr = axx + ayy;
    let disc = ((axx - ayy) * 0.5).hypot(axy);
    let (l1, l2) = (tr * 0.5 + disc, tr * 0.5 - disc);
    if l1 <= 0.0 || l2 <= 0.0 || fc >= 0.0 {
        return None; // not an ellipse section
    }
    let (a2, b2) = (-fc / l1, -fc / l2);
    // Eigenvector for l1.
    let (ex, ey) = if axy.abs() > 1e-15 {
        (l1 - ayy, axy)
    } else if axx >= ayy {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };
    let el = (ex * ex + ey * ey).sqrt();
    let (ex, ey) = (ex / el, ey / el);
    let center = plane_p + g1 * cx + g2 * cy;
    let ax1 = g1 * ex + g2 * ey;
    let ax2 = n.cross(ax1);
    keel_geom::curve::Ellipse3::new(center, ax1, ax2, a2.sqrt(), b2.sqrt()).ok()
}

/// A recognized rolling-ball blend face (parity item 58).
#[derive(Clone, Debug)]
pub struct RecognizedBlend {
    pub face: crate::entity::FaceKey,
    pub radius: f64,
    /// The two support faces the blend is tangent to.
    pub supports: (crate::entity::FaceKey, crate::entity::FaceKey),
    /// The spring edges shared with the supports.
    pub spring_edges: (EdgeKey, EdgeKey),
}

impl Body {
    /// Blend recognition (item 58; dossier 28 sec 6.3 records the
    /// support data the inverse needs): cylindrical (edge-fillet) or
    /// toroidal (cap-rim) faces TANGENT to exactly two distinct
    /// neighbor faces along shared edges. Tangency is normals-parallel
    /// at the shared-edge midpoint within `angular_tol`. The radius is
    /// the cylinder radius / torus minor radius.
    pub fn recognize_blends(&self, angular_tol: f64) -> Vec<RecognizedBlend> {
        let mut out = Vec::new();
        for face in self.face_keys() {
            // A cylinder blend's springs are straight edges parallel to
            // its axis; tangent ARC junctions (the smooth run into a
            // vertex-blend sphere, item 51) are not springs.
            let (radius, axis) = match self.face_surface3(face) {
                Some(Surface3::Cylinder(c)) => (c.radius, Some(c.frame.z)),
                Some(Surface3::Torus(t)) => (t.minor, None),
                _ => continue,
            };
            let mut tangents: Vec<(crate::entity::FaceKey, EdgeKey)> = Vec::new();
            for e in self.face_edge_set(face) {
                let partners: Vec<crate::entity::FaceKey> = self
                    .faces_around_edge(e)
                    .into_iter()
                    .filter(|&f| f != face)
                    .collect();
                let [p] = partners[..] else { continue };
                let Some(mid) = self.edge_midpoint_point(e) else {
                    continue;
                };
                if let Some(ax) = axis {
                    let along_axis = self.edges.get(e).map(|ed| ed.bounds).is_some_and(|(a, b)| {
                        match (self.vertices.get(a), self.vertices.get(b)) {
                            (Some(va), Some(vb)) => match (vb.point - va.point).try_normalize() {
                                Some(d) => d.cross(ax).norm() <= 1e-7,
                                None => false,
                            },
                            _ => false,
                        }
                    });
                    if !along_axis {
                        continue;
                    }
                }
                let (Some(na), Some(nb)) =
                    (self.face_normal_at(face, mid), self.face_normal_at(p, mid))
                else {
                    continue;
                };
                if na.cross(nb).norm() <= angular_tol {
                    tangents.push((p, e));
                }
            }
            if tangents.len() == 2 && tangents[0].0 != tangents[1].0 {
                out.push(RecognizedBlend {
                    face,
                    radius,
                    supports: (tangents[0].0, tangents[1].0),
                    spring_edges: (tangents[0].1, tangents[1].1),
                });
            }
        }
        out
    }

    /// Suppress ALL recognized blends, LEAVES FIRST (the
    /// Venkataraman-Sohoni chain ordering, dossiers 03 sec 2.2 / 15 sec
    /// 1.4): a blend whose face serves as another blend's SUPPORT is a
    /// junction and must wait until its dependents are gone, or the
    /// dependent's re-intersection target vanishes. Recognition re-runs
    /// after every removal (the topology changed). Returns
    /// `(removed, remaining)`: a nonzero `remaining` means those blends
    /// DECLINED (an unsupported unblend class), with the body left at
    /// the last VALID state, never a partial surgery.
    pub fn unblend_all(&mut self, tol: f64) -> (usize, usize) {
        use std::collections::BTreeSet;
        let mut removed = 0usize;
        let cap = self.recognize_blends(1e-6).len() + 4;
        let mut declined: BTreeSet<crate::entity::FaceKey> = BTreeSet::new();
        for _ in 0..cap {
            let recs = self.recognize_blends(1e-6);
            // Leaves: blends NOT serving as any other blend's support.
            let leaves: Vec<crate::entity::FaceKey> = recs
                .iter()
                .filter(|r| !declined.contains(&r.face))
                .filter(|r| {
                    !recs.iter().any(|o| {
                        o.face != r.face && (o.supports.0 == r.face || o.supports.1 == r.face)
                    })
                })
                .map(|r| r.face)
                .collect();
            let mut progressed = false;
            for f in leaves {
                if self.unblend(f, tol).is_ok() {
                    removed += 1;
                    progressed = true;
                    // A removal can unlock previously declined blends.
                    declined.clear();
                    break;
                }
                declined.insert(f);
            }
            if !progressed {
                break;
            }
        }
        let remaining = self.recognize_blends(1e-6).len();
        (removed, remaining)
    }

    /// Unblend (item 59): remove a recognized PLANE-PLANE edge fillet,
    /// restoring the sharp edge at the support planes' intersection --
    /// the exact inverse of `fillet_edge`. Surgery runs on a clone and
    /// commits only if the result validates with mass == mesh;
    /// otherwise DECLINES and the body is untouched. Toroidal and
    /// curved-support unblends are follow-ups.
    pub fn unblend(&mut self, blend: crate::entity::FaceKey, tol: f64) -> Result<(), TopoError> {
        let rec_list = self.recognize_blends(1e-6);
        let Some(info) = rec_list.iter().find(|r| r.face == blend) else {
            return Err(TopoError::Precondition("unblend: face is not a blend"));
        };
        let (sa, sb) = info.supports;
        let (Some(Surface3::Plane(pa)), Some(Surface3::Plane(pb))) =
            (self.face_surface3(sa), self.face_surface3(sb))
        else {
            return Err(TopoError::Precondition(
                "unblend: only plane-plane fillets (MVP)",
            ));
        };
        // The sharp line L = plane intersection.
        let (n1, d1) = (pa.frame.z, pa.frame.z.dot(pa.frame.origin));
        let (n2, d2) = (pb.frame.z, pb.frame.z.dot(pb.frame.origin));
        let dir = n1.cross(n2);
        let dd = dir.dot(dir);
        if dd < 1e-18 {
            return Err(TopoError::Precondition("unblend: parallel supports"));
        }
        let p_on_l = (n2.cross(dir) * d1 + dir.cross(n1) * d2) * (1.0 / dd);
        let radius = info.radius;
        let v_before = self.mesh_volume();

        let mut work = self.clone();
        let mut rec = work.begin_op();
        let (e1, e2) = info.spring_edges;
        // The blend face's other edges are the end arcs; their partner
        // faces are the caps whose planes cut L at the sharp vertices.
        let arcs: Vec<EdgeKey> = work
            .face_edge_set(blend)
            .into_iter()
            .filter(|&e| e != e1 && e != e2)
            .collect();
        if arcs.len() != 2 {
            return Err(TopoError::Precondition("unblend: need two end arcs"));
        }
        // Per arc: the sharp vertex = L cut by the cap plane; move both
        // arc endpoints there and merge them.
        for &arc in &arcs {
            let cap = work
                .faces_around_edge(arc)
                .into_iter()
                .find(|&f| f != blend)
                .ok_or(TopoError::Precondition("unblend: arc without cap"))?;
            let Some(Surface3::Plane(pc)) = work.face_surface3(cap) else {
                return Err(TopoError::Precondition("unblend: non-planar cap (MVP)"));
            };
            let nc = pc.frame.z;
            let dc = nc.dot(pc.frame.origin);
            let denom = dir.dot(nc);
            if denom.abs() < 1e-12 {
                return Err(TopoError::Precondition("unblend: cap parallel to edge"));
            }
            let t = (dc - p_on_l.dot(nc)) / denom;
            let sharp = p_on_l + dir * t;
            let (va, vb) = work
                .edges
                .get(arc)
                .map(|e| e.bounds)
                .ok_or(TopoError::StaleKey)?;
            if let Some(v) = work.vertices.get_mut(va) {
                v.point = sharp;
            }
            if let Some(v) = work.vertices.get_mut(vb) {
                v.point = sharp;
            }
            // Splice the arc's fins out of their loop rings and drop it.
            let fins: Vec<_> = work
                .edges
                .get(arc)
                .map(|e| e.radial.clone())
                .unwrap_or_default();
            for fk in fins {
                let (prev, next, owner) = match work.fins.get(fk) {
                    Some(f) => (f.prev, f.next, f.owner),
                    None => continue,
                };
                if let Some(pf) = work.fins.get_mut(prev) {
                    pf.next = next;
                }
                if let Some(nf) = work.fins.get_mut(next) {
                    nf.prev = prev;
                }
                if let Some(l) = work.loops.get_mut(owner)
                    && l.fin == Some(fk)
                {
                    l.fin = Some(next);
                }
                if let Some(id) = work.fins.get(fk).map(|f| f.id) {
                    work.unregister(&mut rec, id);
                }
                work.fins.remove(fk);
            }
            if let Some(id) = work.edges.get(arc).map(|e| e.id) {
                work.unregister(&mut rec, id);
            }
            work.edges.remove(arc);
            // Merge vb into va: repoint every edge bound.
            if va != vb {
                let eks: Vec<EdgeKey> = work.edges.iter().map(|(k, _)| k).collect();
                for ek in eks {
                    if let Some(e) = work.edges.get_mut(ek) {
                        if e.bounds.0 == vb {
                            e.bounds.0 = va;
                        }
                        if e.bounds.1 == vb {
                            e.bounds.1 = va;
                        }
                    }
                }
                if let Some(id) = work.vertices.get(vb).map(|v| v.id) {
                    work.unregister(&mut rec, id);
                }
                work.vertices.remove(vb);
            }
        }
        let _ = rec.finish();
        // Fix surviving vertices' fin pointers (their fins may have died).
        let vkeys: Vec<_> = work.vertices.iter().map(|(k, _)| k).collect();
        for v in vkeys {
            let cur = work.vertices.get(v).and_then(|x| x.fin);
            let stale = cur.map(|f| !work.fins.contains(f)).unwrap_or(false);
            if stale {
                let repl = work
                    .fins
                    .iter()
                    .map(|(k, _)| k)
                    .find(|&fk| work.fin_start_vertex(fk) == Some(v));
                if let Some(x) = work.vertices.get_mut(v) {
                    x.fin = repl;
                }
            }
        }
        // Capture support A's surface BEFORE the merge, then kill e1:
        // the blend face merges with support A (kef keeps one of them).
        let a_surface = work.faces.get(sa).and_then(|f| f.surface);
        work.kef(e1)
            .map_err(|_| TopoError::Precondition("unblend: kef failed"))?;
        let survivor = if work.faces.contains(sa) { sa } else { blend };
        if let Some((sk, sense)) = a_surface
            && let Some(f) = work.faces.get_mut(survivor)
        {
            f.surface = Some((sk, sense));
        }
        // The sharp edge: e2 now joins the merged support-A face and
        // support B; carry the intersection line.
        let (b0, b1) = work
            .edges
            .get(e2)
            .map(|e| e.bounds)
            .ok_or(TopoError::StaleKey)?;
        let (p0, p1) = (
            work.vertices.get(b0).map(|v| v.point),
            work.vertices.get(b1).map(|v| v.point),
        );
        let mut edge_len = None;
        if let (Some(p0), Some(p1)) = (p0, p1)
            && let Ok(line) = keel_geom::curve::Line3::new(p0, p1 - p0)
        {
            edge_len = Some((p1 - p0).norm());
            work.attach_edge_curve(e2, Curve3::Line(line), true);
        }
        // Honesty gates (tiered).
        if work.validate().is_err() {
            return Err(TopoError::Precondition(
                "unblend: result invalid (declined)",
            ));
        }
        let mv = work.mesh_volume();
        let all_planar = work
            .face_keys()
            .iter()
            .all(|&f| matches!(work.face_surface3(f), Some(Surface3::Plane(_))));
        match (all_planar, work.mass_properties()) {
            (true, Ok(m)) => {
                // Strong gate: the all-planar mass == mesh identity
                // (polygonal tessellation is exact).
                if !m.volume.is_finite()
                    || (m.volume - mv).abs() > tol.max(1e-6) * (1.0 + m.volume.abs())
                {
                    return Err(TopoError::Precondition(
                        "unblend: result inconsistent (declined)",
                    ));
                }
            }
            (true, Err(_)) => {
                return Err(TopoError::Precondition("unblend: massprops failed"));
            }
            (false, _) => {
                // The candidate still carries CURVED faces (other
                // blends), where the mesh is chordal and cannot equal
                // the analytic mass exactly (the projected-bounds
                // integral now SUCCEEDS there, so the dispatch is by
                // face type, not by massprops failure). The gate is
                // the EXACT WEDGE ORACLE: this unblend must change the
                // mesh volume by exactly the removed fillet's analytic
                // wedge, r^2 (cot(theta/2) - (pi - theta)/2) per unit
                // length at interior dihedral theta; the untouched
                // faces' tessellation error CANCELS in the difference,
                // leaving only the removed band's own chordal error
                // (a couple of percent at default density).
                let Some(len) = edge_len else {
                    return Err(TopoError::Precondition(
                        "unblend: no straight sharp edge for the wedge oracle",
                    ));
                };
                let theta = core::f64::consts::PI - n1.dot(n2).clamp(-1.0, 1.0).acos();
                let half = 0.5 * theta;
                if half.tan().abs() < 1e-12 {
                    return Err(TopoError::Precondition("unblend: degenerate dihedral"));
                }
                let wedge = radius
                    * radius
                    * (1.0 / half.tan() - 0.5 * (core::f64::consts::PI - theta))
                    * len;
                let delta = mv - v_before;
                let ok = (delta - wedge).abs() <= 0.02 * wedge.abs().max(1e-12)
                    || (delta + wedge).abs() <= 0.02 * wedge.abs().max(1e-12);
                if !ok {
                    return Err(TopoError::Precondition(
                        "unblend: wedge oracle mismatch (declined)",
                    ));
                }
            }
        }
        *self = work;
        Ok(())
    }

    /// All edges bounding a face (every loop's fin walk).
    pub(crate) fn face_edge_set(&self, face: crate::entity::FaceKey) -> Vec<EdgeKey> {
        let mut out = Vec::new();
        for lk in self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default()
        {
            for e in self.ring_edges(lk) {
                if !out.contains(&e) {
                    out.push(e);
                }
            }
        }
        out
    }

    /// A point in the middle of an edge (curve midpoint when present,
    /// else the chord midpoint).
    fn edge_midpoint_point(&self, e: EdgeKey) -> Option<Vec3> {
        let ed = self.edges.get(e)?;
        let p0 = self.vertices.get(ed.bounds.0)?.point;
        let p1 = self.vertices.get(ed.bounds.1)?.point;
        Some((p0 + p1) * 0.5)
    }

    /// The face's outward normal at (the projection of) `p`.
    fn face_normal_at(&self, face: crate::entity::FaceKey, p: Vec3) -> Option<Vec3> {
        let s = self.face_surface3(face)?;
        let pr = s.project(p).ok()?;
        let lg = s.local_geometry(pr.u, pr.v).ok()?;
        let sense = self
            .faces
            .get(face)
            .and_then(|f| f.surface)
            .map(|(_, s)| s)
            .unwrap_or(true);
        Some(if sense { lg.normal } else { lg.normal * -1.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;


    /// The top-right edge of an axis-aligned block (faces with outward
    /// normals +z and +x), as in chamfer's test.
    fn top_right_edge(b: &Body) -> EdgeKey {
        let ekeys: Vec<EdgeKey> = b.edges.iter().map(|(k, _)| k).collect();
        for e in ekeys {
            let fs = b.faces_around_edge(e);
            if fs.len() != 2 {
                continue;
            }
            let (Some(a), Some(c)) = (b.face_outward_normal(fs[0]), b.face_outward_normal(fs[1]))
            else {
                continue;
            };
            if (a.z > 0.9 || c.z > 0.9) && (a.x > 0.9 || c.x > 0.9) {
                return e;
            }
        }
        panic!("no top-right edge");
    }

    #[test]
    fn remove_fillet_restores_box_exactly() {
        // Round-trip: a 2x2x2 block, fillet the top-right edge by 0.5,
        // then remove_fillet the cylinder blend face. The body must
        // return EXACTLY to the block: V8 E12 F6, volume 8, valid, and
        // analytic mass == tessellated mesh (the self-consistency gate).
        let mut base = Body::new();
        base.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&base);
        let filleted = base.fillet_edge(e, 0.5).unwrap();
        // The blend face is the lone cylinder.
        let cyl = filleted
            .face_keys()
            .into_iter()
            .find(|&f| {
                matches!(
                    filleted.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                )
            })
            .expect("no cylinder blend face");
        let restored = filleted.remove_fillet(cyl).expect("remove_fillet declined");
        assert!(
            restored.validate().is_ok(),
            "restored body invalid: {:?}",
            restored.validate()
        );
        // No cylinder face survives.
        assert!(
            restored.face_keys().into_iter().all(|f| !matches!(
                restored.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
            )),
            "a cylinder face remained"
        );
        // Topology back to the block.
        let cnt = restored.counts();
        assert_eq!(
            (cnt.v, cnt.e, cnt.f),
            (8, 12, 6),
            "restored counts {:?}",
            (cnt.v, cnt.e, cnt.f)
        );
        // Volume EXACTLY the block's 8.0, and analytic mass == mesh.
        let mass = restored.mass_properties().unwrap().volume;
        assert!((mass - 8.0).abs() < 1e-9, "restored mass {mass} != 8");
        let mesh = restored.mesh_volume();
        assert!(
            (mass - mesh).abs() < 0.02 * mass.abs().max(1e-9),
            "mass {mass} != mesh {mesh}"
        );

        // A second orientation (a vertical +x/+y edge) round-trips too,
        // exercising the surgery's generality beyond the top-right edge.
        let mut base2 = Body::new();
        base2.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e2 = edge_with_normals(&base2, Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
        let fil2 = base2.fillet_edge(e2, 0.5).unwrap();
        let cyl2 = fil2
            .face_keys()
            .into_iter()
            .find(|&f| {
                matches!(
                    fil2.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                )
            })
            .expect("no cylinder blend face (vertical)");
        let rest2 = fil2
            .remove_fillet(cyl2)
            .expect("remove_fillet declined (vertical)");
        assert!(rest2.validate().is_ok(), "vertical restored invalid");
        let c2 = rest2.counts();
        assert_eq!(
            (c2.v, c2.e, c2.f),
            (8, 12, 6),
            "vertical counts {:?}",
            (c2.v, c2.e, c2.f)
        );
        let m2 = rest2.mass_properties().unwrap().volume;
        assert!((m2 - 8.0).abs() < 1e-9, "vertical restored mass {m2} != 8");
    }

    #[test]
    fn g2_blend_has_zero_spring_curvature() {
        // Item 60: the quintic section's curvature is ~0 AT the springs
        // (matching the flat supports: true G2) and nonzero mid-strip;
        // the G1 circular fillet by contrast jumps to 1/r = 2 at its
        // spring. Volume sits between the chamfer chord and the sharp
        // box.
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&b);
        let g2 = b.fillet_edge_g2(e, 0.5, 0.4).unwrap();
        assert!(g2.validate().is_ok(), "g2 blend invalid");
        let v = g2.mesh_volume();
        assert!(
            v > 7.74 && v < 8.0,
            "g2 volume {v} must sit between chamfer and sharp"
        );
        // The strip's principal curvature near the springs vs mid.
        let strip_face = g2
            .face_keys()
            .into_iter()
            .find(|&f| matches!(g2.face_surface_geom(f), Some(SurfaceGeom::Nurbs(_))))
            .expect("g2 strip face");
        let Some(SurfaceGeom::Nurbs(strip)) = g2.face_surface_geom(strip_face) else {
            unreachable!()
        };
        let kmax = |u: f64| -> f64 {
            let lg = strip.local_geometry(u, 0.5).unwrap();
            lg.k1.abs().max(lg.k2.abs())
        };
        assert!(
            kmax(0.001) < 1e-2 && kmax(0.999) < 1e-2,
            "spring curvature must vanish ({}, {})",
            kmax(0.001),
            kmax(0.999)
        );
        assert!(
            kmax(0.5) > 0.5,
            "mid-strip curvature must be real ({})",
            kmax(0.5)
        );
    }

    #[test]
    fn mitre_joins_two_fillets_on_the_exact_ellipse() {
        // Item 56 (dossier 55 milestone 1): box [0,2]^3, blend the two
        // top edges at the (2,2,2) corner with r = 0.5, mitred. The two
        // cylinder blends meet along their exact intersection ellipse;
        // recognition finds BOTH blends at r = 0.5; the removed volume
        // = two straight wedges + the corner (grid oracle: kept iff
        // inside either cylinder or off-quadrant).
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let find_edge = |fa: Vec3, fb: Vec3| -> EdgeKey {
            b.edges
                .iter()
                .map(|(k, _)| k)
                .find(|&k| {
                    let fs = b.faces_around_edge(k);
                    fs.len() == 2 && {
                        let (Some(na), Some(nb)) =
                            (b.face_outward_normal(fs[0]), b.face_outward_normal(fs[1]))
                        else {
                            return false;
                        };
                        (na - fa).norm() < 1e-9 && (nb - fb).norm() < 1e-9
                            || (na - fb).norm() < 1e-9 && (nb - fa).norm() < 1e-9
                    }
                })
                .expect("edge")
        };
        let e1 = find_edge(Vec3::new(0., 0., 1.), Vec3::new(1., 0., 0.)); // top ^ x=2
        let e2 = find_edge(Vec3::new(0., 0., 1.), Vec3::new(0., 1., 0.)); // top ^ y=2
        let m = b.mitre_fillet_corner(e1, e2, 0.5).unwrap();
        assert!(m.validate().is_ok(), "mitred body invalid");
        let found = m.recognize_blends(1e-6);
        assert_eq!(found.len(), 2, "two blends at the mitre");
        for f in &found {
            assert!((f.radius - 0.5).abs() < 1e-9, "radius {}", f.radius);
        }
        // Grid oracle for the removed volume: a point in either edge's
        // spine quadrant is removed iff outside BOTH cylinders.
        let removed_true = {
            let r = 0.5f64;
            let n = 140usize;
            let d = 2.0 / n as f64;
            let mut count = 0usize;
            for i in 0..n {
                let x = (i as f64 + 0.5) * d;
                for j in 0..n {
                    let y = (j as f64 + 0.5) * d;
                    for k in 0..n {
                        let z = (k as f64 + 0.5) * d;
                        // The MITRE splits territory at the bisector
                        // x = y: each point is governed by ONE blend.
                        let in_q1 = x >= 1.5 && z >= 1.5;
                        let in_q2 = y >= 1.5 && z >= 1.5;
                        let d1 = ((x - 1.5f64).powi(2) + (z - 1.5).powi(2)).sqrt();
                        let d2 = ((y - 1.5f64).powi(2) + (z - 1.5).powi(2)).sqrt();
                        let removed = if x >= y {
                            in_q1 && d1 > r
                        } else {
                            in_q2 && d2 > r
                        };
                        if removed {
                            count += 1;
                        }
                    }
                }
            }
            count as f64 * d * d * d
        };
        let v = m.mesh_volume();
        let want = 8.0 - removed_true;
        assert!(
            (v - want).abs() < 0.02,
            "mitre volume {v} != grid oracle {want} (removed {removed_true})"
        );
        // The ellipse-seamed mitre ribbons formerly DECLINED mass
        // properties (non-iso-rectangle cylinder trims); the
        // Green-slab boundary integrator retires that gap.
        let mp = m.mass_properties().unwrap().volume;
        assert!(
            (mp - want).abs() < 0.02,
            "mitre mass {mp} != grid oracle {want}"
        );
    }

    fn edge_between_faces(b: &Body, fa: Vec3, fb: Vec3) -> EdgeKey {
        b.edges
            .iter()
            .map(|(k, _)| k)
            .find(|&k| {
                let fs = b.faces_around_edge(k);
                fs.len() == 2 && {
                    let (Some(na), Some(nb)) =
                        (b.face_outward_normal(fs[0]), b.face_outward_normal(fs[1]))
                    else {
                        return false;
                    };
                    (na - fa).norm() < 1e-9 && (nb - fb).norm() < 1e-9
                        || (na - fb).norm() < 1e-9 && (nb - fa).norm() < 1e-9
                }
            })
            .expect("edge")
    }

    #[test]
    fn partial_band_seams_decline_pending_band_imprint() {
        // The notch-by-boolean probe exposed another seamless wrong-
        // positive class: a tool plane crossing a quarter BAND yields
        // a full SSI circle that is only PARTIALLY on the trimmed
        // band; the old height-only containment passed it through and
        // the imprint assembled an invalid-trim body (corridor grid
        // oracle disagreed with the body's own winding by 18 percent).
        // Filleted-box minus a groove crossing the blend band -- the
        // class's full history: originally a hard UnassemblableSeam
        // guard decline; the partial-seam clip (dossiers 73/65) made it
        // imprint and assemble with EXACT mass; the unrolled-earcut
        // band tessellation then closed the mass==mesh gap. It now
        // ASSEMBLES to the hand-integrated truth 15.714216 (box 16
        // minus fillet wedge 0.214602 minus groove-in-filleted-body
        // 0.0711816). The planar control stays exact at 15.92.
        let mut b = Body::new();
        b.block(Vec3::ZERO, 4.0, 2.0, 2.0).unwrap();
        let e = edge_between_faces(&b, Vec3::new(0., 0., 1.), Vec3::new(0., 1., 0.));
        let f = b.fillet_edge(e, 0.5).unwrap();
        let mut tool = Body::new();
        tool.block(Vec3::new(1.9, -0.5, 1.8), 0.2, 3.0, 1.0)
            .unwrap();
        let ctrl = crate::boolean::boolean(&b, &tool, crate::boolean::BoolOp::Difference, 1e-7)
            .unwrap()
            .body;
        let v = ctrl.mass_properties().unwrap().volume;
        assert!((v - 15.92).abs() < 1e-9, "planar control {v}");
        let cut = crate::boolean::boolean(&f, &tool, crate::boolean::BoolOp::Difference, 1e-7)
            .expect("groove across the blend band must assemble")
            .body;
        let v = cut.mass_properties().unwrap().volume;
        assert!(
            (v - 15.714216).abs() < 1e-4,
            "groove-across-band volume {v} != 15.714216"
        );
    }

    #[test]
    fn cap_fillet_trims_the_ribbon_to_the_oblique_end_face() {
        // Dossier 56 sec 2.2 (cap overflow): "a face or faces in the
        // model will be intersected with the blend sheet to trim the
        // sheet exactly to the model" (prior-art extend-and-trim, no
        // separate sheet). Chamfered prism, profile (0,0) (4,0) (4,1)
        // (3,2) (0,2) extruded 2 in y, fillet r = 0.5 on the edge
        // between the top (z = 2) and the y = 2 cap. The far end face
        // is the chamfer plane x + z = 5, OBLIQUE to the spine: the
        // ribbon end trims to the exact plane-cylinder ELLIPSE
        // (semi-axes r/cos45, r), the springs end at different spine
        // stations (x = 3 on top, x = 3.5 on the cap), and the slant
        // face's trim loop absorbs the arc. Closed-form oracle
        // written FIRST.
        let mut b = Body::new();
        let profile = [
            Vec3::new(0., 0., 0.),
            Vec3::new(4., 0., 0.),
            Vec3::new(4., 0., 1.),
            Vec3::new(3., 0., 2.),
            Vec3::new(0., 0., 2.),
        ];
        b.prism(&profile, Vec3::new(0., 2., 0.)).unwrap();
        let e = edge_between_faces(&b, Vec3::new(0., 0., 1.), Vec3::new(0., 1., 0.));
        let f = b.fillet_edge(e, 0.5).unwrap();
        assert!(f.validate().is_ok(), "cap body invalid");
        // exact = 15 - straight cut - slant-corridor cut. Straight
        // (x in [0,3]): (1/4 - pi/16) per unit length. Corridor
        // (x in [3, 3.5], top capped by z = 5 - x): with c = 3.5 - x,
        // integral of [c/2 - int_0^c sqrt(1/4 - w^2) dw] dc over
        // [0, 1/2] = 1/16 - (pi/32 - 1/24).
        let pi = core::f64::consts::PI;
        let cut_straight = (0.25 - pi / 16.0) * 3.0;
        let cut_slant = 0.0625 - (0.5 * pi / 16.0 - 0.125 / 3.0);
        let exact = 15.0 - cut_straight - cut_slant;
        let v = f.mass_properties().unwrap().volume;
        assert!((v - exact).abs() < 1e-9, "mass {v} != exact {exact}");
        let m = f.mesh_volume();
        assert!((m - exact).abs() < 0.02, "mesh {m} != exact {exact}");
        // Structure: one cylinder ribbon; the chamfer face survives
        // trimmed; 7 prism faces + the blend.
        let cyls = f
            .face_keys()
            .into_iter()
            .filter(|&fk| {
                matches!(
                    f.face_surface_geom(fk),
                    Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                )
            })
            .count();
        assert_eq!(cyls, 1, "cap blend is one ellipse-ended cylinder face");
        let slant = Vec3::new(1., 0., 1.).try_normalize().unwrap();
        assert!(
            f.face_keys().into_iter().any(|fk| {
                f.face_outward_normal(fk)
                    .map(|n| (n - slant).norm() < 1e-9)
                    .unwrap_or(false)
            }),
            "the chamfer face must survive trimmed"
        );
        assert_eq!(f.face_keys().len(), 8);
    }

    #[test]
    fn roof_cap_fillet_closes_the_ribbon_end_on_two_planes() {
        // Dossier 56 sec 2.2, the TWO-face cap ("extending at most
        // two of the adjoining faces to meet"; here they already meet
        // at a model ridge, the zero-extension planar-exact bucket-(a)
        // case). Box 4x2x2 with the end corner cut by BOTH x + z = 5
        // and x + y = 5: the sharp top-front edge ends at the 4-face
        // corner (3,2,2) and the ridge runs to (4,1,1). Fillet r =
        // 0.5: the ribbon end closes with TWO plane-cylinder ellipse
        // sub-arcs meeting where the ridge crosses the cylinder at
        // x = 3.5 - r/sqrt2. Closed-form oracle written FIRST: the
        // corner cut integrates to r^3 (1/3 + sqrt2/3 - pi/4).
        let mut b = Body::new();
        b.block(Vec3::ZERO, 4.0, 2.0, 2.0).unwrap();
        let mut w1 = Body::new();
        w1.prism(
            &[
                Vec3::new(2.8, -0.5, 2.2),
                Vec3::new(4.2, -0.5, 0.8),
                Vec3::new(4.2, -0.5, 2.2),
            ],
            Vec3::new(0., 3.0, 0.),
        )
        .unwrap();
        let mut w2 = Body::new();
        w2.prism(
            &[
                Vec3::new(2.8, 2.2, -0.5),
                Vec3::new(4.2, 0.8, -0.5),
                Vec3::new(4.2, 2.2, -0.5),
            ],
            Vec3::new(0., 0., 3.0),
        )
        .unwrap();
        let g1 = crate::boolean::boolean(&b, &w1, crate::boolean::BoolOp::Difference, 1e-7)
            .unwrap()
            .body;
        let g = crate::boolean::boolean(&g1, &w2, crate::boolean::BoolOp::Difference, 1e-7)
            .unwrap()
            .body;
        let body_v = g.mass_properties().unwrap().volume;
        assert!(
            (body_v - (14.0 + 1.0 / 3.0)).abs() < 1e-9,
            "roofed body {body_v}"
        );
        let e = edge_between_faces(&g, Vec3::new(0., 0., 1.), Vec3::new(0., 1., 0.));
        let f = g.fillet_edge(e, 0.5).unwrap();
        assert!(f.validate().is_ok(), "roof-cap body invalid");
        let pi = core::f64::consts::PI;
        let cut_straight = (0.25 - pi / 16.0) * 3.0;
        let cut_corner = 0.125 * (1.0 / 3.0 + 2f64.sqrt() / 3.0 - pi / 4.0);
        let exact = 14.0 + 1.0 / 3.0 - cut_straight - cut_corner;
        let v = f.mass_properties().unwrap().volume;
        assert!((v - exact).abs() < 1e-9, "mass {v} != exact {exact}");
        let m = f.mesh_volume();
        assert!((m - exact).abs() < 0.02, "mesh {m} != exact {exact}");
        // One cylinder ribbon; both roof planes survive trimmed.
        let cyls = f
            .face_keys()
            .into_iter()
            .filter(|&fk| {
                matches!(
                    f.face_surface_geom(fk),
                    Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                )
            })
            .count();
        assert_eq!(cyls, 1, "roof cap blend is one cylinder face");
        for want in [
            Vec3::new(1., 0., 1.).try_normalize().unwrap(),
            Vec3::new(1., 1., 0.).try_normalize().unwrap(),
        ] {
            assert!(
                f.face_keys().into_iter().any(|fk| {
                    f.face_outward_normal(fk)
                        .map(|n| (n - want).norm() < 1e-9)
                        .unwrap_or(false)
                }),
                "roof plane must survive trimmed"
            );
        }
    }

    #[test]
    fn notch_fillet_bridges_the_groove_with_an_undeformed_blend() {
        // Dossier 56 sec 2.1 (notch overflow), the in-place trim-loop
        // design-around of US 8,935,130: a groove crosses the blend
        // corridor; the blend cylinder stays UNDEFORMED and the
        // groove's walls and floor are trimmed to the rounding by
        // plain Euler surgery on the existing faces (no separate
        // sheet, no sewing). Closed-form exactness oracle written
        // FIRST: box 4x2x2, groove x in [1.9, 2.1] depth 0.2 across
        // the top, fillet r = 0.5 on the top-front chain.
        let mut b = Body::new();
        b.block(Vec3::ZERO, 4.0, 2.0, 2.0).unwrap();
        let mut tool = Body::new();
        tool.block(Vec3::new(1.9, -0.5, 1.8), 0.2, 3.0, 1.0)
            .unwrap();
        let g = crate::boolean::boolean(&b, &tool, crate::boolean::BoolOp::Difference, 1e-7)
            .unwrap()
            .body;
        // The groove splits the sharp top-front edge into two
        // collinear pieces either side of the corridor.
        let sharps: Vec<EdgeKey> = g
            .edges
            .iter()
            .filter(|&(_, e)| {
                let (a, c) = e.bounds;
                [a, c].iter().all(|&v| {
                    let p = g.vertices.get(v).map(|x| x.point).unwrap_or(Vec3::ZERO);
                    (p.y - 2.0).abs() < 1e-9 && (p.z - 2.0).abs() < 1e-9
                })
            })
            .map(|(k, _)| k)
            .collect();
        assert_eq!(sharps.len(), 2, "groove must split the sharp edge in two");
        // The plain fillet declines on either piece (the corridor
        // wall stops the front spring: the overflow guard).
        assert!(g.fillet_edge(sharps[0], 0.5).is_err());
        assert!(g.fillet_edge(sharps[1], 0.5).is_err());
        let n = g.fillet_edge_notch(sharps[0], sharps[1], 0.5).unwrap();
        assert!(n.validate().is_ok(), "notch body invalid");
        // exact = 16 - groove - fillet cut + (the cut volume the
        // groove had already removed); A_in is the circle band
        // integral from w = 0.3 to the radius.
        let pi = core::f64::consts::PI;
        let cut = (0.25 - pi / 16.0) * 4.0;
        let anti = |w: f64| w * (0.25 - w * w).sqrt() / 2.0 + 0.125 * (w / 0.5).asin();
        let a_in = anti(0.5) - anti(0.3);
        let exact = 16.0 - 0.08 - cut + 0.2 * (0.1 - a_in);
        let v = n.mass_properties().unwrap().volume;
        assert!((v - exact).abs() < 1e-9, "mass {v} != exact {exact}");
        let m = n.mesh_volume();
        assert!((m - exact).abs() < 0.02, "mesh {m} != exact {exact}");
        // Structure: the ribbon is three iso-rectangle cylinder faces
        // (split at the corridor cross arcs, the roll-on transfer-
        // curve precedent) and the trimmed walls and floor survive.
        let cyls = n
            .face_keys()
            .into_iter()
            .filter(|&f| {
                matches!(
                    n.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                )
            })
            .count();
        assert_eq!(cyls, 3, "blend must be three iso-rect cylinder faces");
        // 10 grooved-body faces (6 box faces with the top split in
        // two, plus 2 walls and the floor) + the 3 ribbon pieces.
        assert_eq!(n.face_keys().len(), 13);
        // Order-agnostic.
        let n2 = g.fillet_edge_notch(sharps[1], sharps[0], 0.5).unwrap();
        let v2 = n2.mass_properties().unwrap().volume;
        assert!((v2 - v).abs() < 1e-12, "argument order must not matter");
    }

    #[test]
    fn rollon_chain_fillet_equals_the_unsplit_fillet() {
        // Dossier 56 sec 6, the co-analytic planar roll-on: split a
        // 4x2x2 box's top and side faces transversely at x = 2 (so the
        // top-right edge becomes two collinear edges with coplanar
        // support pairs), then chain-fillet both edges with r = 0.5.
        // DIFFERENTIAL ORACLE: the result must carry the same exact
        // volume as the plain fillet of the UNSPLIT box; the analytic
        // mass equals the closed form to 1e-9 (one cylinder ribbon,
        // projected bounds); and the transverse boundary SURVIVES on
        // the kept supports outside the corridor (the roll-on fidelity
        // point that a heal-then-fillet would lose).
        let pi = core::f64::consts::PI;
        let r = 0.5f64;
        let mut plain = Body::new();
        plain.block(Vec3::ZERO, 4.0, 2.0, 2.0).unwrap();
        let e = edge_between_faces(&plain, Vec3::new(0., 0., 1.), Vec3::new(0., 1., 0.));
        let plain_f = plain.fillet_edge(e, r).unwrap();
        let exact = 16.0 - (r * r - pi * r * r / 4.0) * 4.0;
        // The planar cap integrator approximates its ARC boundary by a
        // polyline (the arc-true sampling fix in this milestone took
        // the cap from a FULL-CIRCLE corruption of 1.32 down to the
        // 5e-4 chordal residue), so the absolute check is loose and
        // the LOAD-BEARING oracle is DIFFERENTIAL: chain == plain to
        // 1e-9, both sharing the same approximation.
        let v_plain = plain_f.mass_properties().unwrap().volume;
        assert!(
            (v_plain - exact).abs() < 2e-3,
            "plain mass {v_plain}, mesh {}, exact {exact}",
            plain_f.mesh_volume()
        );

        // The split body: the REGULARIZED UNION of two abutting cubes
        // is the 4x2x2 box whose every transverse face is split at
        // x = 2 (the natural source of artificial coplanar boundaries).
        let mut ua = Body::new();
        ua.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let mut ub = Body::new();
        ub.block(Vec3::new(2.0, 0.0, 0.0), 2.0, 2.0, 2.0).unwrap();
        let split = crate::boolean::boolean(&ua, &ub, crate::boolean::BoolOp::Union, 1e-7)
            .unwrap()
            .body;
        // The two collinear top-right edges (top ^ side normals).
        let chain: Vec<EdgeKey> = split
            .edges
            .iter()
            .map(|(k, _)| k)
            .filter(|&k| {
                let fs = split.faces_around_edge(k);
                fs.len() == 2 && {
                    let (Some(na), Some(nb)) = (
                        split.face_outward_normal(fs[0]),
                        split.face_outward_normal(fs[1]),
                    ) else {
                        return false;
                    };
                    (na - Vec3::new(0., 0., 1.)).norm() < 1e-9
                        && (nb - Vec3::new(0., 1., 0.)).norm() < 1e-9
                        || (na - Vec3::new(0., 1., 0.)).norm() < 1e-9
                            && (nb - Vec3::new(0., 0., 1.)).norm() < 1e-9
                }
            })
            .collect();
        assert_eq!(chain.len(), 2, "two collinear sub-edges");
        let rolled = split.fillet_edge_chain(chain[0], chain[1], r).unwrap();
        assert!(rolled.validate().is_ok(), "roll-on invalid");
        let v = rolled.mass_properties().unwrap().volume;
        assert!(
            (v - v_plain).abs() < 1e-9,
            "roll-on mass {v} != plain fillet {v_plain} (differential oracle)"
        );
        // Exactly ONE blend cylinder (the ribbon never split).
        let cyls = rolled
            .face_keys()
            .into_iter()
            .filter(|&f| matches!(rolled.face_surface3(f), Some(Surface3::Cylinder(_))))
            .count();
        assert_eq!(cyls, 1, "one ribbon");
        // The transverse boundary SURVIVES outside the corridor: the
        // split body has more faces than the plain fillet's 7.
        assert!(
            rolled.face_keys().len() > plain_f.face_keys().len(),
            "kept supports must keep their artificial split"
        );
    }

    #[test]
    fn unblend_all_suppresses_chains_leaves_first_and_preserves_declines() {
        // Corpus-audit item (dossiers 03 sec 2.2 / 15 sec 1.4): ordered
        // whole-model blend suppression. Two independent fillets remove
        // completely, restoring the exact sharp box; the mitred-corner
        // body's blends are NOT the plane-plane unblend class, so they
        // DECLINE wholesale with the body untouched.
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e1 = edge_between_faces(&b, Vec3::new(0., 0., 1.), Vec3::new(1., 0., 0.));
        let f1 = b.fillet_edge(e1, 0.3).unwrap();
        let e2 = edge_between_faces(&f1, Vec3::new(0., 0., 1.), Vec3::new(-1., 0., 0.));
        let mut f2 = f1.fillet_edge(e2, 0.3).unwrap();
        assert_eq!(f2.recognize_blends(1e-6).len(), 2, "two blends present");
        let (removed, remaining) = f2.unblend_all(1e-7);
        assert_eq!((removed, remaining), (2, 0), "both blends suppressed");
        assert!(f2.validate().is_ok(), "restored box invalid");
        let v = f2.mass_properties().unwrap().volume;
        assert!((v - 8.0).abs() < 1e-9, "restored box volume {v}");
        assert_eq!(f2.face_keys().len(), 6, "restored box faces");

        let mut m = Body::new();
        m.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e1 = edge_between_faces(&m, Vec3::new(0., 0., 1.), Vec3::new(1., 0., 0.));
        let e2 = edge_between_faces(&m, Vec3::new(0., 0., 1.), Vec3::new(0., 1., 0.));
        let mut mitred = m.mitre_fillet_corner(e1, e2, 0.5).unwrap();
        let v0 = mitred.mesh_volume();
        let (removed, remaining) = mitred.unblend_all(1e-7);
        assert_eq!(removed, 0, "mitre blends are not the unblend class");
        assert_eq!(remaining, 2, "both still recognized");
        assert!(
            (mitred.mesh_volume() - v0).abs() < 1e-9,
            "declined body must be untouched"
        );
    }

    #[test]
    fn octant_corner_blend_caps_three_fillets_with_a_sphere() {
        // Item 51 (dossier 53 Q1): box [0,2]^3, round the trihedral
        // corner at (2,2,2) with r = 0.5. The three edge cylinders
        // (axes through M = (1.5,1.5,1.5)) are capped by the exact
        // sphere octant centred at M; recognition finds the three
        // cylinder blends; the removed volume is closed-form (three
        // square-minus-quarter-disc prisms of length 2 - r, plus the
        // corner cube minus the ball octant).
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let corner = b
            .vertices
            .iter()
            .find(|(_, v)| (v.point - Vec3::new(2., 2., 2.)).norm() < 1e-9)
            .map(|(k, _)| k)
            .expect("corner vertex");
        let r = 0.5f64;
        let o = b.fillet_corner_octant(corner, r).unwrap();
        assert!(o.validate().is_ok(), "octant body invalid");
        // Faces: 3 kept supports + 3 far caps + 3 bands + 1 sphere.
        assert_eq!(o.face_keys().len(), 10, "octant face count");
        let spheres = o
            .face_keys()
            .into_iter()
            .filter(|&fk| matches!(o.face_surface3(fk), Some(Surface3::Sphere(_))))
            .count();
        assert_eq!(spheres, 1, "one sphere octant face");
        let found = o.recognize_blends(1e-6);
        assert_eq!(found.len(), 3, "three cylinder blends at the corner");
        for f in &found {
            assert!((f.radius - r).abs() < 1e-9, "radius {}", f.radius);
        }
        let pi = core::f64::consts::PI;
        let removed =
            3.0 * (r * r - pi * r * r / 4.0) * (2.0 - r) + (r.powi(3) - pi * r.powi(3) / 6.0);
        let want = 8.0 - removed;
        let v = o.mesh_volume();
        assert!(
            (v - want).abs() < 0.02,
            "octant volume {v} != exact {want} (removed {removed})"
        );
        // Analytic mass over the sphere triangle comes from the
        // Green-slab sphere path (winding-1 polar anchor).
        let mass = o.mass_properties().unwrap().volume;
        assert!((mass - want).abs() < 1e-9, "octant mass {mass} != {want}");
    }

    #[test]
    fn oblique_corner_blend_is_an_exact_inscribed_sphere_triangle() {
        // Dossier 53 milestone 2: the equal-radius trihedral corner
        // with NON-perpendicular supports. Pentagon prism whose base
        // corner at the origin has a 60-degree interior angle, sides
        // chosen so all three far caps stay perpendicular to their
        // edges. The inscribed sphere sits at M = (r sqrt3, r, r);
        // every cylinder spine passes through M; the corner patch is
        // the exact spherical triangle. Closed-form oracle written
        // FIRST: per-edge wedge cuts r^2 (cot(t/2) - (pi - t)/2) over
        // the cross-plane-to-far-cap lengths, plus the corner region
        // (prism content sqrt3 r^3) minus the kept ball sector
        // (polar-cone solid angle 2pi/3, volume 2 pi r^3 / 9).
        let h = 3.0f64;
        let s3 = 3.0f64.sqrt();
        let p4 = Vec3::new(1.5, 1.5 * s3, 0.0);
        let p3 = p4 + Vec3::new(s3 / 2.0, -0.5, 0.0);
        let profile = [
            Vec3::new(0., 0., 0.),
            Vec3::new(3., 0., 0.),
            Vec3::new(3., 2., 0.),
            p3,
            p4,
        ];
        let mut b = Body::new();
        b.prism(&profile, Vec3::new(0., 0., h)).unwrap();
        let corner = b
            .vertices
            .iter()
            .find(|(_, v)| v.point.norm() < 1e-9)
            .map(|(k, _)| k)
            .expect("origin corner");
        let r = 0.5f64;
        let o = b.fillet_corner_octant(corner, r).unwrap();
        assert!(o.validate().is_ok(), "oblique corner body invalid");
        // Faces: 7 prism faces (5 sides + top + bottom, the three caps
        // are trimmed existing sides) + 3 bands + 1 sphere triangle.
        assert_eq!(o.face_keys().len(), 11, "oblique corner face count");
        let found = o.recognize_blends(1e-6);
        assert_eq!(found.len(), 3, "three cylinder blends at the corner");
        // Oracle. Base area by shoelace; cut lengths run from the
        // cross plane (at M . dir along each edge) to the far cap.
        let pi = core::f64::consts::PI;
        let mut area2 = 0.0;
        for i in 0..5 {
            let p = profile[i];
            let q = profile[(i + 1) % 5];
            area2 += p.x * q.y - q.x * p.y;
        }
        let v_prism = 0.5 * area2.abs() * h;
        let cut = |t: f64| r * r * (1.0 / (0.5 * t).tan() - (pi - t) / 2.0);
        let s_base = r * s3; // M . dir for both base edges
        let removed = cut(pi / 2.0) * (3.0 - s_base) * 2.0
            + cut(pi / 3.0) * (h - r)
            + (s3 * r.powi(3) - 2.0 * pi * r.powi(3) / 9.0);
        let exact = v_prism - removed;
        let v = o.mass_properties().unwrap().volume;
        assert!((v - exact).abs() < 1e-9, "mass {v} != exact {exact}");
        let m = o.mesh_volume();
        assert!((m - exact).abs() < 0.02, "mesh {m} != exact {exact}");
    }

    #[test]
    fn setback_corner_blend_fills_the_hexagon_with_certified_quads() {
        // Dossier 53 milestone 3: UNEQUAL radii at a box corner via
        // the Varady-Rockwood setback split, the hexagon hole filled
        // with the Charrot-Gregory patch as six certified bicubic
        // NURBS quads (the central split). The evaluator's exactness
        // oracle lives in keel-geom (boundary reproduction + G1); at
        // the body level the gates are the validator, the fit
        // certification (declines beyond tolerance), rigorous volume
        // BOUNDS, and inside/outside spot probes (NURBS faces sit
        // outside analytic mass properties, the documented M5 line).
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let corner = b
            .vertices
            .iter()
            .find(|(_, v)| (v.point - Vec3::new(2., 2., 2.)).norm() < 1e-9)
            .map(|(k, _)| k)
            .expect("corner vertex");
        let edges: Vec<EdgeKey> = b
            .edges
            .iter()
            .filter(|&(_, e)| e.bounds.0 == corner || e.bounds.1 == corner)
            .map(|(k, _)| k)
            .collect();
        assert_eq!(edges.len(), 3);
        let specs = [
            (edges[0], 0.5, 0.8),
            (edges[1], 0.4, 0.8),
            (edges[2], 0.3, 0.8),
        ];
        let o = b.fillet_corner_setback(&specs).unwrap();
        assert!(o.validate().is_ok(), "setback body invalid");
        // 6 box faces (3 kept supports + 3 trimmed far caps) + 3
        // bands + 6 quad patches.
        assert_eq!(o.face_keys().len(), 15, "setback face count");
        let quads = o
            .face_keys()
            .into_iter()
            .filter(|&fk| {
                o.faces
                    .get(fk)
                    .and_then(|f| f.surface)
                    .map(|(sk, _)| matches!(o.surfaces.get(sk), Some(SurfaceGeom::Nurbs(_))))
                    .unwrap_or(false)
            })
            .count();
        assert_eq!(quads, 6, "six certified NURBS quads");
        // Rigorous volume bounds: removal is at least the three edge
        // prisms up to the cross planes, at most the prisms run all
        // the way plus a box around the whole corner region.
        let pi = core::f64::consts::PI;
        let cut = |r: f64| r * r * (1.0 - pi / 4.0);
        let cuts = cut(0.5) + cut(0.4) + cut(0.3);
        let lo = 8.0 - cuts * 2.0 - (0.8f64 + 0.5).powi(3);
        let hi = 8.0 - cuts * (2.0 - 0.8);
        let v = o.mesh_volume();
        assert!(v > lo && v < hi, "setback volume {v} outside ({lo}, {hi})");
        // Spot probes: the corner is cut away; the body interior stays.
        assert!(
            o.generalized_winding_number(Vec3::new(1.95, 1.95, 1.95)) < 0.5,
            "corner must be removed"
        );
        assert!(
            o.generalized_winding_number(Vec3::new(1.0, 1.0, 1.0)) > 0.5,
            "interior must remain"
        );
    }

    #[test]
    fn partial_span_blend_resumes_the_sharp_edge() {
        // Item 55 (dossier 54 first milestone, cone-span variant): box
        // 4 x 2 x 2, round only [t0, t1] = [0.25, 0.75] of a top edge,
        // tapering r = 0.5 -> 0 (feathered runout, exact cone) with a
        // planar square stop at t0. Exact oracle: removed = (1 - pi/4)
        // * span * r^2 / 3 (the linear-taper wedge integral). The sharp
        // edge resumes on both sides and the apex vertex joins both
        // springs and the resumed edge.
        let mut b = Body::new();
        b.block(Vec3::ZERO, 4.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&b);
        let f = b.fillet_edge_partial(e, 0.25, 0.75, 0.5).unwrap();
        assert!(f.validate().is_ok(), "partial blend invalid");
        // Faces: 6 box + cone blend + planar stop = 8.
        assert_eq!(f.face_keys().len(), 8, "blend + stop faces");
        let cones = f
            .face_keys()
            .into_iter()
            .filter(|&fk| matches!(f.face_surface3(fk), Some(Surface3::Cone(_))))
            .count();
        assert_eq!(cones, 1, "one exact cone runout");
        let v = f.mesh_volume();
        // Independent oracle: the removed region is exactly the set of
        // points OUTSIDE the envelope cone within the corner quadrant
        // and the span (the tangency means the cone hugs the supports,
        // so no extra bounds are needed). Brute grid over the wedge
        // bbox; the dossier's (1 - pi/4) integral is the UNTILTED
        // idealization and differs by the spine-tilt correction.
        let removed_true = {
            // p is removed iff it lies in the corner quadrant of its
            // station's SPINE point and outside EVERY rolling ball
            // (min over the spine of dist - rho > 0; closed-form
            // critical point since rho is linear).
            let (c0, q1) = (Vec3::new(3.5, 0.5, 1.5), Vec3::new(4.0, 1.5, 2.0));
            let d_len = (q1 - c0).norm();
            let u = (q1 - c0) * (1.0 / d_len);
            let r0 = 0.5f64;
            let rho_slope = -r0 / d_len;
            let outside_all = |p: Vec3| -> bool {
                let w = p - c0;
                let b1 = w.dot(u);
                let q = |tau: f64| (w - u * tau).norm() - (r0 + rho_slope * tau);
                let mut best = q(0.0).min(q(d_len));
                // Critical points: d/dtau sqrt(|w|^2 - 2 b1 tau + tau^2)
                // = rho_slope -> (tau - b1)^2 = rho_slope^2 (|w|^2 - 2 b1
                // tau + tau^2): a quadratic in tau.
                let s2 = rho_slope * rho_slope;
                let qa = 1.0 - s2;
                let qb = -2.0 * b1 * (1.0 - s2);
                let qc = b1 * b1 - s2 * w.dot(w);
                let disc = qb * qb - 4.0 * qa * qc;
                if disc >= 0.0 && qa.abs() > 1e-12 {
                    for s in [1.0, -1.0] {
                        let tau = (-qb + s * disc.sqrt()) / (2.0 * qa);
                        if (0.0..=d_len).contains(&tau) {
                            best = best.min(q(tau));
                        }
                    }
                }
                best > 0.0
            };
            let n = 120usize;
            let (dx, dy, dz) = (0.5 / n as f64, 1.0 / n as f64, 0.5 / n as f64);
            let mut count = 0usize;
            for j in 0..n {
                let y = 0.5 + (j as f64 + 0.5) * dy;
                let sp = c0 + u * ((y - c0.y) / u.y);
                for i in 0..n {
                    let x = 3.5 + (i as f64 + 0.5) * dx;
                    if x < sp.x {
                        continue;
                    }
                    for k in 0..n {
                        let z = 1.5 + (k as f64 + 0.5) * dz;
                        if z < sp.z {
                            continue;
                        }
                        if outside_all(Vec3::new(x, y, z)) {
                            count += 1;
                        }
                    }
                }
            }
            count as f64 * dx * dy * dz
        };
        let want = 16.0 - removed_true;
        assert!(
            (v - want).abs() < 0.01,
            "partial-blend volume {v} != grid oracle {want} (removed {removed_true})"
        );
        // The sharp edge resumes: there are still two collinear sharp
        // edge fragments along the original edge line (z = 2, x = 2 in
        // this block's frame), totalling half the edge length... their
        // existence is the check: two edges whose midpoints lie ON the
        // original sharp line.
        let on_sharp = f
            .edges
            .iter()
            .filter(|(k, _)| {
                let Some(ed) = f.edge(*k) else { return false };
                let (p0, p1) = (
                    f.vertex(ed.bounds.0).map(|v| v.point),
                    f.vertex(ed.bounds.1).map(|v| v.point),
                );
                let (Some(p0), Some(p1)) = (p0, p1) else {
                    return false;
                };
                let m = (p0 + p1) * 0.5;
                (m.z - 2.0).abs() < 1e-9 && (m.x - 2.0).abs() < 1e-9
            })
            .count();
        assert_eq!(on_sharp, 2, "the sharp edge must resume on both sides");
    }

    #[test]
    fn cliff_overflow_clips_at_the_far_edge() {
        // Item 57 (dossier 56 sec 7): box 4 x 1 x 2, fillet the edge
        // between the wall (y = 0) and the 1-wide top with r = 1.25 >
        // width. fillet_edge declines (the overflow guard); the cliff
        // handler builds the half-tangent cylinder through the far
        // edge b, consuming the top. Exact integral oracle; below the
        // trigger radius the ordinary fillet still applies
        // (differential sweep).
        let mut b = Body::new();
        b.block(Vec3::ZERO, 4.0, 1.0, 2.0).unwrap();
        let e = {
            let ekeys: Vec<EdgeKey> = b.edges.iter().map(|(k, _)| k).collect();
            ekeys
                .into_iter()
                .find(|&k| {
                    let fs = b.faces_around_edge(k);
                    fs.len() == 2 && {
                        let (Some(na), Some(nb)) =
                            (b.face_outward_normal(fs[0]), b.face_outward_normal(fs[1]))
                        else {
                            return false;
                        };
                        (na.z > 0.9 || nb.z > 0.9) && (na.y < -0.9 || nb.y < -0.9)
                    }
                })
                .expect("wall-top edge")
        };
        // Below the trigger: ordinary fillet works, cliff refuses.
        let small = b.fillet_edge(e, 0.8).unwrap();
        let v_small = small.mesh_volume();
        let want_small = 8.0 - (1.0 - core::f64::consts::FRAC_PI_4) * 0.64 * 4.0;
        assert!(
            (v_small - want_small).abs() < 0.02,
            "sub-trigger fillet {v_small} != {want_small}"
        );
        assert!(
            b.fillet_edge_cliff(e, 0.8).is_err(),
            "cliff must refuse below the trigger"
        );
        // Above the trigger: fillet_edge now dispatches to cliff internally.
        // Both fillet_edge and fillet_edge_cliff should produce equivalent
        // results (same cliff geometry).
        let cliff_via_fillet = b.fillet_edge(e, 1.25).expect("fillet must succeed via cliff dispatch");
        assert!(cliff_via_fillet.validate().is_ok(), "cliff-via-fillet body invalid");
        let cliff = b.fillet_edge_cliff(e, 1.25).unwrap();
        assert!(cliff.validate().is_ok(), "cliff body invalid");
        // Exact oracle: removed = L (H W - Iseg), H = sqrt(2 r W - W^2),
        // Iseg the circle-segment integral from 0 to W about y = r.
        let (r, w, l) = (1.25f64, 1.0f64, 4.0f64);
        let h = (2.0 * r * w - w * w).sqrt();
        let anti = |u: f64| 0.5 * (u * (r * r - u * u).sqrt() + r * r * (u / r).asin());
        let iseg = anti(w - r) - anti(-r);
        let want = 8.0 - l * (h * w - iseg);
        let v = cliff.mesh_volume();
        assert!((v - want).abs() < 0.02, "cliff volume {v} != exact {want}");
        let v_via_fillet = cliff_via_fillet.mesh_volume();
        assert!((v_via_fillet - want).abs() < 0.02, "cliff-via-fillet volume {v_via_fillet} != exact {want}");
        // Half-tangent signature: the cliff blend is tangent to ONE
        // support only, so full blend recognition finds nothing.
        assert!(
            cliff.recognize_blends(1e-6).is_empty(),
            "a half-tangent cliff must not read as a full blend"
        );
        // The narrow top is consumed: no +z-normal face remains.
        assert!(
            cliff.face_keys().into_iter().all(|f| cliff
                .face_outward_normal(f)
                .map(|n| n.z < 0.9)
                .unwrap_or(true)),
            "the narrow top face must be consumed"
        );
    }

    #[test]
    fn face_face_blend_rounds_the_slab_end() {
        // Item 50 (parallel-supports rung): slab 4 x 1 x 2, round the
        // x = 4 end wall between the y = 0 and y = 1 faces. Forced
        // r = 0.5; removed = (2r*r - pi r^2/2) * h = r^2 (2 - pi/2) h
        // = 0.2146; volume ~ 7.7854. Recognition finds the half-
        // cylinder tangent to both side faces at r = 0.5.
        let mut b = Body::new();
        b.block(Vec3::ZERO, 4.0, 1.0, 2.0).unwrap();
        let wall = b
            .face_keys()
            .into_iter()
            .find(|&f| {
                b.face_outward_normal(f)
                    .map(|n| (n.x - 1.0).abs() < 1e-9)
                    .unwrap_or(false)
            })
            .expect("x = 4 wall");
        let rounded = b.blend_face_face(wall).unwrap();
        assert!(rounded.validate().is_ok(), "rounded slab invalid");
        let v = rounded.mesh_volume();
        let want = 8.0 - 0.25 * (2.0 - core::f64::consts::FRAC_PI_2) * 2.0;
        assert!(
            (v - want).abs() < 0.02,
            "rounded slab volume {v} != ~{want}"
        );
        let found = rounded.recognize_blends(1e-6);
        assert_eq!(found.len(), 1, "one face-face blend");
        assert!(
            (found[0].radius - 0.5).abs() < 1e-9,
            "forced radius {} != 0.5",
            found[0].radius
        );
    }

    #[test]
    fn hold_line_blend_floats_the_radius() {
        // Item 54: perpendicular case first: a hold 0.5 in from the
        // edge floats r = 0.5, the exact circular fillet (volume
        // 7.8927). Then the discriminating 45-degree wedge: hold d = 1
        // on the x = 0 wall of a right-triangle prism floats
        // r = d / (1 + sqrt(2)) = sqrt(2) - 1, verified independently
        // by blend RECOGNITION on the result.
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&b);
        let f = b.fillet_edge_hold_line(e, true, 0.5).unwrap();
        assert!(f.validate().is_ok(), "hold (perpendicular) invalid");
        let v = f.mesh_volume();
        let want = 8.0 - (1.0 - core::f64::consts::FRAC_PI_4) * 0.25 * 2.0;
        assert!(
            (v - want).abs() < 0.02,
            "perpendicular hold must be the r = 0.5 fillet ({v} vs {want})"
        );

        let mut w = Body::new();
        w.prism(
            &[
                Vec3::ZERO,
                Vec3::new(4.0, 0.0, 0.0),
                Vec3::new(0.0, 4.0, 0.0),
            ],
            Vec3::new(0.0, 0.0, 2.0),
        )
        .unwrap();
        let v0 = w.mass_properties().unwrap().volume;
        // The vertical edge at (0, 4): between the x = 0 wall and the
        // hypotenuse (45-degree dihedral).
        let edge = w
            .edges
            .iter()
            .map(|(k, _)| k)
            .find(|&k| {
                let (a, b2) = w.edge(k).unwrap().bounds;
                let (pa, pb) = (w.vertex(a).unwrap().point, w.vertex(b2).unwrap().point);
                pa.x.abs() < 1e-9
                    && (pa.y - 4.0).abs() < 1e-9
                    && pb.x.abs() < 1e-9
                    && (pb.y - 4.0).abs() < 1e-9
            })
            .expect("wedge edge");
        // Hold on whichever support is the x = 0 wall.
        let hold_first = {
            let fs = w.faces_around_edge(edge);
            let n = w.face_outward_normal(fs[0]).unwrap();
            (n.x + 1.0).abs() < 1e-9
        };
        let wf = w.fillet_edge_hold_line(edge, hold_first, 1.0).unwrap();
        assert!(wf.validate().is_ok(), "hold (wedge) invalid");
        assert!(wf.mesh_volume() < v0, "hold blend must remove material");
        let found = wf.recognize_blends(1e-6);
        assert_eq!(found.len(), 1, "one blend on the wedge");
        let want_r = core::f64::consts::SQRT_2 - 1.0;
        assert!(
            (found[0].radius - want_r).abs() < 1e-9,
            "floated radius {} != sqrt(2)-1 = {want_r}",
            found[0].radius
        );
    }

    #[test]
    fn conic_blend_spans_chamfer_to_circle() {
        // Item 49: the rational-quadratic section sweeps the chamfer-
        // to-circle continuum on perpendicular supports. w = sqrt(2)/2
        // IS the circular fillet of radius d (volume 7.8927); w -> 0
        // flattens toward the chamfer chord (7.75); large w hugs the
        // sharp corner (-> 8). Monotone in w.
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&b);

        let circle_like = b
            .fillet_edge_conic(e, 0.5, core::f64::consts::FRAC_1_SQRT_2)
            .unwrap();
        assert!(circle_like.validate().is_ok(), "conic (circle) invalid");
        let v_circle = circle_like.mesh_volume();
        let want_circle = 8.0 - (1.0 - core::f64::consts::FRAC_PI_4) * 0.25 * 2.0;
        assert!(
            (v_circle - want_circle).abs() < 0.02,
            "w = sqrt(2)/2 must reproduce the fillet ({v_circle} vs {want_circle})"
        );

        let flat = b.fillet_edge_conic(e, 0.5, 0.02).unwrap();
        assert!(flat.validate().is_ok(), "conic (flat) invalid");
        let v_flat = flat.mesh_volume();
        assert!(
            (v_flat - 7.75).abs() < 0.02,
            "w -> 0 must approach the chamfer ({v_flat} vs 7.75)"
        );

        let sharp = b.fillet_edge_conic(e, 0.5, 25.0).unwrap();
        assert!(sharp.validate().is_ok(), "conic (sharp) invalid");
        let v_sharp = sharp.mesh_volume();
        assert!(v_sharp > 7.95, "large w must hug the corner ({v_sharp})");

        assert!(
            v_flat < v_circle && v_circle < v_sharp,
            "fullness must be monotone in w ({v_flat}, {v_circle}, {v_sharp})"
        );
    }

    #[test]
    fn cone_blend_geometry_certifies() {
        // Item 48 geometry: spheres centered on the spine with the
        // linear radius are tangent to BOTH support planes, the spring
        // lines lie ON their planes, and the cone reproduces the sphere
        // envelope (perpendicular radius rho/cos(alpha)).
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&b);
        let blend = b.blend_cone_for_edge(e, 0.3, 0.6).unwrap();
        // Supports are z = 2 and x = 2 (outward +z / +x).
        for i in 0..=8 {
            let t = i as f64 / 8.0;
            // A spine point and its sphere radius.
            let c = blend.spine.origin + blend.spine.dir * (t * 2.0 - 0.5);
            let rho = {
                // Reconstruct rho from the cone: perpendicular distance
                // from the axis is rho / cos(alpha) at the tangency, so
                // sphere radius = distance-to-plane.
                (2.0 - c.z).abs()
            };
            // Tangency to BOTH planes: distance to z=2 equals distance
            // to x=2 equals rho.
            assert!(
                ((2.0 - c.x).abs() - rho).abs() < 1e-9,
                "sphere at t={t} not equidistant ({} vs {rho})",
                (2.0 - c.x).abs()
            );
            // Spring lines lie on their planes.
            let sa = blend.spring_a.origin + blend.spring_a.dir * t;
            let sb = blend.spring_b.origin + blend.spring_b.dir * t;
            let (da, db) = ((sa.z - 2.0).abs().min((sa.x - 2.0).abs()), {
                (sb.z - 2.0).abs().min((sb.x - 2.0).abs())
            });
            assert!(da < 1e-9 && db < 1e-9, "spring off-plane ({da}, {db})");
        }
        // Radii at the edge ends match the request.
        assert!((blend.r.0 - 0.3).abs() < 1e-12 && (blend.r.1 - 0.6).abs() < 1e-12);
    }

    #[test]
    fn variable_fillet_carves_the_cone_wedge() {
        // Item 48 surgery: box 2^3, top-right edge rounded with r going
        // 0.3 -> 0.6. Removed material = (1 - pi/4) * integral r(t)^2 dt
        // = (1 - pi/4) * L * (r0^2 + r0 r1 + r1^2)/3 = 0.090133...
        // mesh_volume must land within ~0.01 absolute (chordal cone +
        // ellipse-arc sampling).
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&b);
        let f = b.fillet_edge_variable(e, 0.3, 0.6).unwrap();
        assert!(f.validate().is_ok(), "variable fillet invalid");
        // The blend face is a CONE tangent to both supports; recognition
        // currently targets cylinders/tori, so check directly.
        let cones = f
            .face_keys()
            .into_iter()
            .filter(|&fk| matches!(f.face_surface3(fk), Some(Surface3::Cone(_))))
            .count();
        assert_eq!(cones, 1, "one cone blend face");
        let want = 8.0 - (1.0 - core::f64::consts::FRAC_PI_4) * 2.0 * (0.09 + 0.18 + 0.36) / 3.0;
        let mv = f.mesh_volume();
        assert!(
            (mv - want).abs() < 0.01,
            "variable-fillet volume {mv} != ~{want}"
        );
    }

    #[test]
    fn recognize_and_unblend_round_trips_the_fillet() {
        // Items 58 + 59: box -> fillet_edge(0.5) -> recognize exactly
        // one blend (the cylinder, radius 0.5, two planar supports) ->
        // unblend -> the EXACT original box (V8 E12 F6, volume 8,
        // mass == mesh).
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&b);
        let mut filleted = b.fillet_edge(e, 0.5).unwrap();

        let found = filleted.recognize_blends(1e-6);
        assert_eq!(found.len(), 1, "exactly one blend face");
        assert!((found[0].radius - 0.5).abs() < 1e-12, "blend radius");
        let blend = found[0].face;

        filleted.unblend(blend, 1e-6).unwrap();
        assert!(filleted.validate().is_ok(), "unblended box invalid");
        let c = filleted.counts();
        assert_eq!((c.v, c.e, c.f), (8, 12, 6), "back to the sharp box");
        let v = filleted.mass_properties().unwrap().volume;
        let mv = filleted.mesh_volume();
        assert!(
            (v - 8.0).abs() < 1e-9 && (mv - 8.0).abs() < 1e-9,
            "unblend must restore volume 8 mass == mesh (got {v}, {mv})"
        );
        // Idempotence of recognition: nothing left to find.
        assert!(filleted.recognize_blends(1e-6).is_empty());
    }

    #[test]
    fn recognition_rejects_non_tangent_cylinders() {
        // A plain cylinder primitive's barrel meets its caps at 90
        // degrees: NOT a blend (planar faces are never candidates, so
        // chamfers are excluded by construction).
        let mut cyl = Body::new();
        cyl.cylinder(
            Frame3::from_z(Vec3::ZERO, Vec3::new(0., 0., 1.)).unwrap(),
            1.0,
            2.0,
        )
        .unwrap();
        assert!(
            cyl.recognize_blends(1e-6).is_empty(),
            "perpendicular barrel must not read as a blend"
        );
    }

    #[test]
    fn plane_plane_blend_is_tangent_cylinder() {
        // Block [0,2]^3, fillet the top-right edge with r = 0.5. The
        // supports are z = 2 (n = +z) and x = 2 (n = +x); the spine is the
        // line {x = 1.5, z = 1.5} parallel to y, the cylinder has radius
        // 0.5 about it, tangent to both planes (axis 0.5 from each).
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&b);
        let blend = b.blend_cylinder_for_edge(e, 0.5).unwrap();

        // Spine at x = z = 1.5, direction along y.
        assert!(
            (blend.spine.origin.x - 1.5).abs() < 1e-9,
            "spine x {}",
            blend.spine.origin.x
        );
        assert!(
            (blend.spine.origin.z - 1.5).abs() < 1e-9,
            "spine z {}",
            blend.spine.origin.z
        );
        assert!(
            blend.surface.frame.z.cross(Vec3::new(0.0, 1.0, 0.0)).norm() < 1e-9,
            "spine not along y"
        );
        assert!((blend.surface.radius - 0.5).abs() < 1e-12);

        // Tangency: the axis is exactly r from each support plane.
        let axis_pt = blend.spine.origin;
        assert!((2.0 - axis_pt.z).abs() - 0.5 < 1e-9, "not tangent to z=2");
        assert!((2.0 - axis_pt.x).abs() - 0.5 < 1e-9, "not tangent to x=2");

        // Spring lines lie ON the support planes (z=2 and x=2) at the
        // tangency points (x=1.5 and z=1.5 respectively).
        assert!(
            (blend.spring_a.origin.z - 2.0).abs() < 1e-9,
            "spring_a not on z=2"
        );
        assert!((blend.spring_a.origin.x - 1.5).abs() < 1e-9);
        assert!(
            (blend.spring_b.origin.x - 2.0).abs() < 1e-9,
            "spring_b not on x=2"
        );
        assert!((blend.spring_b.origin.z - 1.5).abs() < 1e-9);

        // The spring points are exactly r from the spine (the ball touches
        // each face at distance r from its centre).
        assert!(((blend.spring_a.origin - axis_pt).norm() - 0.5).abs() < 1e-9);
        assert!(((blend.spring_b.origin - axis_pt).norm() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn fillet_box_edge_produces_valid_cylinder_blend() {
        // Round the top-right edge of a 2x2x2 block by 0.5. The trim-and-
        // stitch surgery removes the sharp edge + its two end vertices,
        // adds 4 spring vertices, 2 spring edges + 2 arc edges, and the
        // cylinder blend face: V8->10, E12->15, F6->7 (Euler 2). The blend
        // face carries the exact rolling-ball cylinder.
        let mut base = Body::new();
        base.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&base);
        let filleted = base.fillet_edge(e, 0.5).unwrap();
        assert!(filleted.validate().is_ok(), "filleted body invalid");
        let c = filleted.counts();
        assert_eq!(
            (c.v, c.e, c.f),
            (10, 15, 7),
            "fillet counts {:?}",
            (c.v, c.e, c.f)
        );
        // Exactly one cylindrical face (the blend), radius 0.5.
        let cyl: Vec<f64> = filleted
            .faces
            .iter()
            .filter_map(|(fk, _)| match filleted.face_surface_geom(fk) {
                Some(SurfaceGeom::Analytic(Surface3::Cylinder(c))) => Some(c.radius),
                _ => None,
            })
            .collect();
        assert_eq!(cyl.len(), 1, "expected one cylinder blend face");
        assert!((cyl[0] - 0.5).abs() < 1e-12, "blend radius {}", cyl[0]);
        // Volume: a 2^3 block minus the corner the fillet rounds off =
        // 8 - (r^2 - pi r^2/4)*L, r=0.5 L=2 => 8 - 0.10730 = 7.89270.
        // mesh_volume uses the now angularly-trimmed cylinder tessellation.
        let v = filleted.mesh_volume();
        let expect = 8.0 - (0.25 - core::f64::consts::PI * 0.25 / 4.0) * 2.0;
        assert!(
            (v - expect).abs() < expect * 0.002,
            "fillet mesh_volume {v} != ~{expect}"
        );
    }

    /// An edge whose two faces have outward normals matching `na`, `nb`
    /// (each given as a unit-ish axis to test the dominant component of).
    fn edge_with_normals(b: &Body, na: Vec3, nb: Vec3) -> EdgeKey {
        for (e, _) in b.edges.iter() {
            let fs = b.faces_around_edge(e);
            if fs.len() != 2 {
                continue;
            }
            let (Some(x), Some(y)) = (b.face_outward_normal(fs[0]), b.face_outward_normal(fs[1]))
            else {
                continue;
            };
            let m = |u: Vec3, t: Vec3| u.dot(t) > 0.9;
            if (m(x, na) && m(y, nb)) || (m(x, nb) && m(y, na)) {
                return e;
            }
        }
        panic!("no edge with the requested normals");
    }

    #[test]
    fn fillet_vertical_box_edge() {
        // A vertical edge (+x / +y faces): different orientation than the
        // top-right edge, exercising the surgery's generality.
        let mut base = Body::new();
        base.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = edge_with_normals(&base, Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
        let filleted = base.fillet_edge(e, 0.5).unwrap();
        assert!(filleted.validate().is_ok(), "vertical fillet invalid");
        let c = filleted.counts();
        assert_eq!((c.v, c.e, c.f), (10, 15, 7), "counts {:?}", (c.v, c.e, c.f));
        let v = filleted.mesh_volume();
        let expect = 8.0 - (0.25 - core::f64::consts::PI * 0.25 / 4.0) * 2.0;
        assert!(
            (v - expect).abs() < expect * 0.002,
            "vertical fillet volume {v}"
        );
    }

    #[test]
    fn plane_cylinder_blend_is_tangent_torus() {
        // Round the top rim of a cylinder (R=1, h=2) with r=0.3. The cap
        // plane (z=2) meets the lateral (R=1) at the rim circle; the spine
        // is a circle of radius R-r=0.7 at z=2-0.3=1.7, and the blend is a
        // torus major 0.7, minor 0.3, tangent to both (outer equator at
        // R=1, top at z=2).
        use keel_geom::surface::Frame3;
        let frame = Frame3::from_z(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0)).unwrap();
        let mut b = Body::new();
        b.cylinder(frame, 1.0, 2.0).unwrap();
        // The top-rim edge: a plane/cylinder edge whose plane is z=+2.
        let rim = b
            .edges
            .iter()
            .map(|(k, _)| k)
            .find(|&e| {
                let fs = b.faces_around_edge(e);
                fs.len() == 2
                    && fs.iter().any(|&f| {
                        matches!(
                            b.face_surface_geom(f),
                            Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                        )
                    })
                    && fs
                        .iter()
                        .any(|&f| matches!(b.face_outward_normal(f), Some(n) if n.z > 0.9))
            })
            .expect("no top rim edge");
        let blend = b.blend_torus_for_edge(rim, 0.3).unwrap();
        assert!(
            (blend.surface.major - 0.7).abs() < 1e-9,
            "major {}",
            blend.surface.major
        );
        assert!(
            (blend.surface.minor - 0.3).abs() < 1e-9,
            "minor {}",
            blend.surface.minor
        );
        // Tangency: outer equator = major+minor = R = 1; top = centre_z+minor = 2.
        assert!(
            (blend.surface.major + blend.surface.minor - 1.0).abs() < 1e-9,
            "not tangent to cyl"
        );
        assert!(
            (blend.surface.frame.origin.z + blend.surface.minor - 2.0).abs() < 1e-9,
            "not tangent to cap"
        );
        // Spine radius 0.7 at z=1.7; plane spring radius 0.7 at z=2; cyl spring radius 1 at z=1.7.
        assert!((blend.spine.radius - 0.7).abs() < 1e-9);
        assert!(
            (blend.spine.center.z - 1.7).abs() < 1e-9,
            "spine z {}",
            blend.spine.center.z
        );
        assert!((blend.spring_plane.center.z - 2.0).abs() < 1e-9);
        assert!((blend.spring_cyl.radius - 1.0).abs() < 1e-9);
    }

    #[test]
    fn blend_faces_integrate_analytically_via_projected_bounds() {
        // The doc-promised blend-pcurve milestone: curved blend faces
        // whose boundaries are ISO-RECTANGULAR now integrate exactly
        // via projected UV bounds (no pcurves needed).
        // 1. Plain fillet: analytic mass == the closed form to 1e-9.
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = edge_between_faces(&b, Vec3::new(0., 0., 1.), Vec3::new(1., 0., 0.));
        let f = b.fillet_edge(e, 0.5).unwrap();
        let pi = core::f64::consts::PI;
        let exact = 8.0 - (0.25 - pi * 0.25 / 4.0) * 2.0;
        let mass = f.mass_properties().unwrap().volume;
        assert!(
            (mass - exact).abs() < 1e-9,
            "fillet mass {mass} != exact {exact}"
        );
        assert!((f.mesh_volume() - exact).abs() < 0.02, "chordal sanity");

        // 2. Cap-rim torus ring (full-circle periodic span): analytic
        // mass == the Pappus-exact volume to 1e-9. Removed ring =
        // 2 pi xbar A over the corner region (square minus quarter
        // disc) of the rim section.
        use keel_geom::surface::Frame3;
        let frame = Frame3::from_z(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0)).unwrap();
        let mut base = Body::new();
        base.cylinder(frame, 1.0, 2.0).unwrap();
        let rim = base
            .edges
            .iter()
            .map(|(k, _)| k)
            .find(|&e| {
                let fs = base.faces_around_edge(e);
                fs.len() == 2
                    && fs.iter().any(|&f| {
                        matches!(
                            base.face_surface_geom(f),
                            Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                        )
                    })
                    && fs
                        .iter()
                        .any(|&f| matches!(base.face_outward_normal(f), Some(n) if n.z > 0.9))
            })
            .expect("no top rim edge");
        let filleted = base.fillet_cap_rim(rim, 0.3).unwrap();
        let (rr, rb) = (1.0f64, 0.3f64);
        let a_sq = rb * rb;
        let x_sq = rr - rb * 0.5;
        let a_q = pi * rb * rb / 4.0;
        let x_q = (rr - rb) + 4.0 * rb / (3.0 * pi);
        let a = a_sq - a_q;
        let xbar = (a_sq * x_sq - a_q * x_q) / a;
        let removed = core::f64::consts::TAU * xbar * a;
        let exact = pi * rr * rr * 2.0 - removed;
        let mass = filleted.mass_properties().unwrap().volume;
        assert!(
            (mass - exact).abs() < 1e-9,
            "rim mass {mass} != Pappus {exact}"
        );

        // 3. The sphere octant is NOT iso-rectangular in UV: it used
        // to decline analytic mass properties; the Green-slab sphere
        // path now integrates it to the closed form.
        let mut c = Body::new();
        c.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let corner = c
            .vertices
            .iter()
            .find(|(_, v)| (v.point - Vec3::new(2., 2., 2.)).norm() < 1e-9)
            .map(|(k, _)| k)
            .expect("corner vertex");
        let oct = c.fillet_corner_octant(corner, 0.5).unwrap();
        let r = 0.5f64;
        let pi = core::f64::consts::PI;
        let removed =
            3.0 * (r * r - pi * r * r / 4.0) * (2.0 - r) + (r.powi(3) - pi * r.powi(3) / 6.0);
        let vol = oct.mass_properties().unwrap().volume;
        assert!(
            (vol - (8.0 - removed)).abs() < 1e-9,
            "octant mass {vol} != exact {}",
            8.0 - removed
        );
    }

    #[test]
    fn fillet_cylinder_cap_rim_to_torus() {
        // Round the top rim of a cylinder (R=1, h=2) with r=0.3: the cap
        // shrinks to radius 0.7, the lateral shortens, and a torus ring
        // (major 0.7, minor 0.3) joins them. Validate the resulting solid
        // and that it carries exactly one torus face.
        use keel_geom::surface::Frame3;
        let frame = Frame3::from_z(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0)).unwrap();
        let mut base = Body::new();
        base.cylinder(frame, 1.0, 2.0).unwrap();
        let rim = base
            .edges
            .iter()
            .map(|(k, _)| k)
            .find(|&e| {
                let fs = base.faces_around_edge(e);
                fs.len() == 2
                    && fs.iter().any(|&f| {
                        matches!(
                            base.face_surface_geom(f),
                            Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                        )
                    })
                    && fs
                        .iter()
                        .any(|&f| matches!(base.face_outward_normal(f), Some(n) if n.z > 0.9))
            })
            .expect("no top rim edge");
        let filleted = base.fillet_cap_rim(rim, 0.3).unwrap();
        assert!(filleted.validate().is_ok(), "rim fillet invalid");
        let tori: Vec<f64> = filleted
            .faces
            .iter()
            .filter_map(|(fk, _)| match filleted.face_surface_geom(fk) {
                Some(SurfaceGeom::Analytic(Surface3::Torus(t))) => Some(t.minor),
                _ => None,
            })
            .collect();
        assert_eq!(tori.len(), 1, "expected one torus blend face");
        assert!((tori[0] - 0.3).abs() < 1e-12, "torus minor {}", tori[0]);
        // Volume: cylinder up to z=1.7 (1.7 pi) + the rounded top (revolve
        // of the torus quarter), ~6.170. Exercises trimmed-torus tessellation.
        let v = filleted.mesh_volume();
        assert!(
            (v - 6.16998).abs() < 0.08,
            "rim fillet mesh_volume {v} != ~6.170"
        );
    }

    #[test]
    fn fillet_cylinder_bottom_rim_to_torus() {
        // The BOTTOM rim (cap normal -z, sgn = -1): exercises the
        // asymmetric offset (h_off = hp - sgn*r) and confirms the torus
        // surgery generalizes to either cap.
        use keel_geom::surface::Frame3;
        let frame = Frame3::from_z(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0)).unwrap();
        let mut base = Body::new();
        base.cylinder(frame, 1.0, 2.0).unwrap();
        let rim = base
            .edges
            .iter()
            .map(|(k, _)| k)
            .find(|&e| {
                let fs = base.faces_around_edge(e);
                fs.len() == 2
                    && fs.iter().any(|&f| {
                        matches!(
                            base.face_surface_geom(f),
                            Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                        )
                    })
                    && fs
                        .iter()
                        .any(|&f| matches!(base.face_outward_normal(f), Some(n) if n.z < -0.9))
            })
            .expect("no bottom rim edge");
        let filleted = base.fillet_cap_rim(rim, 0.3).unwrap();
        assert!(filleted.validate().is_ok(), "bottom rim fillet invalid");
        let v = filleted.mesh_volume();
        // Symmetric to the top-rim case: same removed corner, so 6.170.
        assert!((v - 6.16998).abs() < 0.08, "bottom rim fillet volume {v}");
    }

    #[test]
    fn concave_blend_geometry_and_convexity() {
        // L-prism (a non-convex profile) has a reentrant vertical edge at
        // (1,1) and convex corners elsewhere.
        let lprofile = vec![
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(2.0, 1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(1.0, 2.0, 0.0),
            Vec3::new(0.0, 2.0, 0.0),
        ];
        let mut b = Body::new();
        b.prism(&lprofile, Vec3::new(0.0, 0.0, 1.0)).unwrap();
        assert!(b.validate().is_ok(), "L-prism invalid");
        let vert_at = |b: &Body, x: f64, y: f64| {
            b.edges.iter().map(|(k, _)| k).find(move |&e| {
                let bd = b.edges.get(e).unwrap().bounds;
                let (pa, pb) = (
                    b.vertices.get(bd.0).unwrap().point,
                    b.vertices.get(bd.1).unwrap().point,
                );
                (pa.x - x).abs() < 1e-9
                    && (pa.y - y).abs() < 1e-9
                    && (pb.x - x).abs() < 1e-9
                    && (pb.y - y).abs() < 1e-9
            })
        };
        let concave = vert_at(&b, 1.0, 1.0).expect("no reentrant edge");
        let convex = vert_at(&b, 2.0, 0.0).expect("no convex corner edge");
        assert_eq!(
            b.edge_is_convex(concave),
            Some(false),
            "reentrant edge is concave"
        );
        assert_eq!(
            b.edge_is_convex(convex),
            Some(true),
            "corner edge is convex"
        );
        // Concave blend: the ball fills the notch, so the spine sits at
        // (1+r, 1+r) = (1.3, 1.3), with the cylinder tangent to both faces.
        let blend = b.blend_cylinder_for_edge(concave, 0.3).unwrap();
        assert!(
            (blend.spine.origin.x - 1.3).abs() < 1e-9 && (blend.spine.origin.y - 1.3).abs() < 1e-9,
            "concave spine {:?}",
            blend.spine.origin
        );
        assert!((blend.surface.radius - 0.3).abs() < 1e-12);
        // The convex blend (corner edge) still lands inside the material.
        let cb = b.blend_cylinder_for_edge(convex, 0.3).unwrap();
        assert!(
            (cb.spine.origin.x - 1.7).abs() < 1e-9 && (cb.spine.origin.y - 0.3).abs() < 1e-9,
            "convex spine {:?}",
            cb.spine.origin
        );
        // Concave fillet: the surgery fills the reentrant notch with a
        // concave round, ADDING the corner sliver (r^2 - pi r^2/4)*h. The
        // unified surgery (file 44) forks only on the convexity sign; the
        // cap-grow happens automatically via face adjacency.
        let filleted = b.fillet_edge(concave, 0.3).unwrap();
        assert!(filleted.validate().is_ok(), "concave fillet invalid");
        let cyl: Vec<f64> = filleted
            .faces
            .iter()
            .filter_map(|(fk, _)| match filleted.face_surface_geom(fk) {
                Some(SurfaceGeom::Analytic(Surface3::Cylinder(c))) => Some(c.radius),
                _ => None,
            })
            .collect();
        assert_eq!(cyl.len(), 1, "expected one cylinder blend face");
        assert!((cyl[0] - 0.3).abs() < 1e-12, "blend radius {}", cyl[0]);
        let v = filleted.mesh_volume();
        let expect = 3.0 + (0.09 - core::f64::consts::PI * 0.09 / 4.0) * 1.0;
        // 1% tessellation tolerance (chord-vs-arc on the cap edges), same
        // as the convex fillet tests.
        assert!(
            (v - expect).abs() < expect * 0.002,
            "concave fillet vol {v} != ~{expect}"
        );
    }

    #[test]
    fn blend_rejects_bad_radius() {
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&b);
        assert!(b.blend_cylinder_for_edge(e, 0.0).is_err());
        assert!(b.blend_cylinder_for_edge(e, -1.0).is_err());
    }

    #[test]
    fn fillet_on_arc_cap_edge_after_prior_fillet() {
        // Regression for the "spring misses cap edge (overflow?)" decline
        // on circle-arc cap edges (dossier 56 / Add-82 finding): a second
        // fillet on an edge ADJACENT to a first fillet hits the first
        // fillet's circular end arc as its cap edge. The old linear straddle
        // test treated the arc as its chord and returned None even though
        // the spring plane genuinely intersects the arc. The fix in
        // `spring_crosses_cap_edge` solves A*cos+B*sin+D=0 within the arc
        // angular span.
        //
        // Setup: a 2x2x2 box. Fillet the top-right edge (y=2, z=2, x in
        // [0,2]) with r=0.3. Then fillet the top-front edge (y=2, z=2 after
        // the first fillet -- actually the new top face's front edge) but
        // specifically the top-LEFT edge (y=2, z=2, complementary face normals)
        // which shares a vertex with the first fillet and whose cap edge at
        // that vertex is the first fillet's circular end arc.
        //
        // Exact oracle: the second fillet removes an additional quarter-disc
        // prism of cross-section (r^2 - pi*r^2/4) from the already-filleted
        // body. We use mass==mesh agreement and validate() as the oracle since
        // the two-fillet closed form is more complex; the main check is that
        // fillet_edge does NOT return Err (i.e. the arc-cap fix enables it).
        let r = 0.3f64;
        let mut base = Body::new();
        base.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();

        // First fillet: top-right edge (normals +z and +x).
        let e1 = edge_between_faces(&base, Vec3::new(0., 0., 1.), Vec3::new(1., 0., 0.));
        let f1 = base.fillet_edge(e1, r).expect("first fillet must pass");
        assert!(f1.validate().is_ok(), "first fillet invalid");

        // Second fillet: top-front edge (normals +z and +y), adjacent to e1.
        // After the first fillet the sharp top-front edge still exists (normals
        // +z and +y); at the shared corner vertex x=2, the cap edge is the
        // circular end arc of the first fillet.
        let e2 = edge_between_faces(&f1, Vec3::new(0., 0., 1.), Vec3::new(0., 1., 0.));
        let f2 = f1
            .fillet_edge(e2, r)
            .expect("second fillet on arc-cap edge must pass (arc-cap fix)");
        assert!(f2.validate().is_ok(), "second fillet invalid");
        // Mass-mesh agreement (gate_blend_result already checked this via
        // the internal gate, but assert explicitly for test clarity).
        let mass = f2.mass_properties().unwrap().volume;
        let mesh = f2.mesh_volume();
        let rel = (mass - mesh).abs() / (1.0 + mass.abs());
        assert!(
            rel < 0.03,
            "second fillet mass {mass} != mesh {mesh} (rel {rel})"
        );
        assert!(
            mass < 8.0 && mass > 7.0,
            "second fillet mass {mass} out of range"
        );
    }
}
