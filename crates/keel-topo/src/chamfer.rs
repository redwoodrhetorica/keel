//! Edge chamfer (parity items 52 constant + 53 variable/asymmetric; the
//! first blend-family operation). A chamfer on a convex edge between two
//! PLANAR faces, implemented as a local trim-and-stitch surgery (mirroring
//! fillet_edge_inner) with a global-boolean fallback. The stitch path
//! avoids running a global boolean on the body, so it is immune to the
//! UnassemblableSeam / radial-1 faults that fired when a triangular prism
//! cutter crossed curved faces elsewhere in the body. The boolean fallback
//! fires only when the stitch declines (e.g. multi-face cap at an end
//! vertex), so it still covers the cases the stitch does not yet handle.
//!
//! KEEL_CHAMFER_DEBUG=1 prints the stitch decline reason and any boolean
//! fallback fault so forensics remain possible.

use crate::Body;
use crate::body::TopoError;
use crate::boolean::{BoolOp, boolean};
use crate::entity::{EdgeKey, SurfaceGeom};
use keel_geom::curve::{Curve3, Line3};
use keel_geom::surface::{Frame3, Plane3, Surface3};

impl Body {
    /// Chamfer `edge` with equal setback `distance` (model units) on each
    /// adjacent face. Returns a new chamfered body; the original is not
    /// mutated.
    ///
    /// Like the fillet and boolean entry points, this DECLINES with
    /// `Err(TopoError)` rather than producing a wrong body. Errors if the
    /// edge is not bounded by exactly two planar faces, or the cut fails.
    pub fn chamfer_edge(&self, edge: EdgeKey, distance: f64) -> Result<Body, TopoError> {
        self.chamfer_edge_inner(edge, distance)
            .and_then(|b| self.gate_blend_result(b))
    }

    fn chamfer_edge_inner(&self, edge: EdgeKey, distance: f64) -> Result<Body, TopoError> {
        // A plane-cylinder cap rim (the lip of a bore, a boss seam, a peg top)
        // is a cone-frustum bevel, a different construction from the two-planar
        // transversal cut. Dispatch by support geometry, mirroring `fillet_edge`.
        let faces = self.faces_around_edge(edge);
        if faces.len() == 2
            && faces.iter().any(|&f| {
                matches!(
                    self.face_surface_geom(f),
                    Some(SurfaceGeom::Analytic(Surface3::Cylinder(_)))
                )
            })
        {
            return self.chamfer_cap_rim(edge, distance);
        }
        self.chamfer_edge_asymmetric(edge, distance, distance)
    }

    /// Chamfer `edge` with independent setbacks `d1` on its first adjacent
    /// face and `d2` on its second (parity item 53: variable / two-offset
    /// chamfer). Tries the local trim-and-stitch surgery first; falls back
    /// to the global-boolean path if the stitch declines. The adjacent-face
    /// order is the deterministic `faces_around_edge` order.
    pub fn chamfer_edge_asymmetric(
        &self,
        edge: EdgeKey,
        d1: f64,
        d2: f64,
    ) -> Result<Body, TopoError> {
        let (v0, v1) = self.edges.get(edge).ok_or(TopoError::StaleKey)?.bounds;
        let p0 = self.vertices.get(v0).ok_or(TopoError::StaleKey)?.point;
        let p1 = self.vertices.get(v1).ok_or(TopoError::StaleKey)?.point;
        let len = (p1 - p0).norm();
        let t = (p1 - p0)
            .try_normalize()
            .ok_or(TopoError::Precondition("chamfer: degenerate edge"))?;

        let faces = self.faces_around_edge(edge);
        if faces.len() != 2 {
            return Err(TopoError::Precondition("chamfer: edge needs two faces"));
        }
        for &f in &faces {
            if !matches!(
                self.face_surface_geom(f),
                Some(SurfaceGeom::Analytic(Surface3::Plane(_)))
            ) {
                return Err(TopoError::Precondition("chamfer: non-planar adjacent face"));
            }
        }
        let n1 = self
            .face_outward_normal(faces[0])
            .ok_or(TopoError::Precondition("chamfer: face normal"))?;
        let n2 = self
            .face_outward_normal(faces[1])
            .ok_or(TopoError::Precondition("chamfer: face normal"))?;

        // In-face directions from the edge into each face's interior
        // (perpendicular to the edge, oriented away from the other face).
        let mut u1 = t.cross(n1);
        if u1.dot(n2) > 0.0 {
            u1 = u1 * -1.0;
        }
        let mut u2 = t.cross(n2);
        if u2.dot(n1) > 0.0 {
            u2 = u2 * -1.0;
        }

        // Try the local trim-and-stitch path first: immune to curved faces
        // elsewhere in the body (no global boolean). Falls back to the
        // global-boolean cutter for topologies the stitch doesn't cover
        // (multi-face cap at an end vertex).
        let stitch = self.chamfer_edge_stitch(
            edge, v0, v1, p0, t, faces[0], faces[1], n1, n2, u1, u2, d1, d2,
        );
        if stitch.is_ok() {
            return stitch;
        }
        if std::env::var("KEEL_CHAMFER_DEBUG").is_ok() {
            eprintln!(
                "[CHAMFER_DEBUG] stitch declined ({:?}), trying boolean fallback",
                stitch.as_ref().err()
            );
        }
        let bisect = (n1 + n2)
            .try_normalize()
            .ok_or(TopoError::Precondition("chamfer: degenerate corner"))?;
        self.chamfer_edge_boolean(p0, len, t, bisect, u1, u2, d1, d2)
    }

    /// Local trim-and-stitch chamfer: imprint setback lines on each support,
    /// dissolve the corner triangle, attach a Plane3 as the blend face.
    /// Mirrors fillet_edge_inner. Works on bodies with curved faces elsewhere
    /// because it never executes a global boolean. Declines if cap topology
    /// is not a simple single-face cap (multi-face Roof case falls back to
    /// the boolean path).
    #[allow(clippy::too_many_arguments)]
    fn chamfer_edge_stitch(
        &self,
        edge: EdgeKey,
        v0: crate::entity::VertexKey,
        v1: crate::entity::VertexKey,
        p0: keel_math::vec::Vec3,
        t: keel_math::vec::Vec3,
        face1: crate::entity::FaceKey,
        face2: crate::entity::FaceKey,
        n1: keel_math::vec::Vec3,
        n2: keel_math::vec::Vec3,
        u1: keel_math::vec::Vec3,
        u2: keel_math::vec::Vec3,
        d1: f64,
        d2: f64,
    ) -> Result<Body, TopoError> {
        // Spring lines: parallel to the edge, offset into each support face.
        let spring_a = Line3::new(p0 + u1 * d1, t)
            .map_err(|_| TopoError::Precondition("chamfer: degenerate spring_a"))?;
        let spring_b = Line3::new(p0 + u2 * d2, t)
            .map_err(|_| TopoError::Precondition("chamfer: degenerate spring_b"))?;

        let convex = self.edge_is_convex(edge).unwrap_or(true);
        let mut b = self.clone();

        // Phase 1: imprint the setback lines on each support face.
        // When a spring overflows (setback exceeds face width) on a CONVEX edge,
        // dispatch to chamfer_edge_cliff which consumes the narrow face entirely
        // and trims the chamfer to its far boundary edge. Mirrors fillet_edge_inner's
        // cliff dispatch on the overflow error.
        //
        // Concave edges (reentrant pocket corners, inside=18/24 GWN probe) are NOT
        // dispatched to cliff: the kef/kev dissolve sequence is designed for convex
        // topology and produces volume removal rather than fill for concave edges,
        // causing the volume-direction guard to fire. The concave overflow class
        // falls through to the boolean fallback (future: concave dissolve path).
        let spring_a_result = b.imprint_spring_line(face1, edge, v0, v1, &spring_a, n1);
        let (spring_a_edge, strip1, f1k, aa, ab) = match spring_a_result {
            Ok(v) => v,
            Err(TopoError::Precondition("fillet: spring misses cap edge (overflow?)"))
                if convex =>
            {
                // face1 is the narrow side; face2 is the wide side.
                return self.chamfer_edge_cliff(
                    edge, v0, v1, p0, t,
                    face1, n1, face2, n2, u2, d2,
                    convex,
                );
            }
            Err(e) => return Err(e),
        };
        let spring_b_result = b.imprint_spring_line(face2, edge, v0, v1, &spring_b, n2);
        let (spring_b_edge, strip2, _f2k, ba, bb) = match spring_b_result {
            Ok(v) => v,
            Err(TopoError::Precondition("fillet: spring misses cap edge (overflow?)"))
                if convex =>
            {
                // face2 is the narrow side; face1 is the wide side.
                return self.chamfer_edge_cliff(
                    edge, v0, v1, p0, t,
                    face2, n2, face1, n1, u1, d1,
                    convex,
                );
            }
            Err(e) => return Err(e),
        };

        // Phase 2: split each cap face along the chamfer end line segment
        // (spring_a endpoint -> spring_b endpoint at each edge end vertex).
        // This is the degenerate-arc case: a straight line instead of a circle.
        let split_cap = |b: &mut Body,
                         v_corner: crate::entity::VertexKey,
                         a_end: crate::entity::VertexKey,
                         b_end: crate::entity::VertexKey|
         -> Result<(), TopoError> {
            let caps: Vec<crate::entity::FaceKey> = b
                .faces_at_vertex(v_corner)
                .into_iter()
                .filter(|f| *f != strip1 && *f != strip2)
                .collect();
            let pa = b
                .vertices
                .get(a_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let pb = b
                .vertices
                .get(b_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let end_dir = (pb - pa)
                .try_normalize()
                .ok_or(TopoError::Precondition("chamfer: degenerate end line"))?;
            let end_line = Curve3::Line(
                Line3::new(pa, end_dir)
                    .map_err(|_| TopoError::Precondition("chamfer: bad end line"))?,
            );
            match caps[..] {
                [cap] => {
                    b.split_blend_cap(cap, a_end, b_end, end_line)?;
                    Ok(())
                }
                _ => Err(TopoError::Precondition(
                    "chamfer: multi-face cap (boolean fallback handles this)",
                )),
            }
        };
        split_cap(&mut b, v0, aa, ba)?;
        split_cap(&mut b, v1, ab, bb)?;

        // Phase 3: dissolve the corner (same sequence as fillet_edge_inner).
        b.kef(edge)?;
        for (s_end, vk, t_end) in [(aa, v0, ba), (ab, v1, bb)] {
            let stub = b
                .edge_between(s_end, vk)
                .ok_or(TopoError::Precondition("chamfer: no spring stub"))?;
            b.kef(stub)?;
            let spur = b
                .edge_between(vk, t_end)
                .ok_or(TopoError::Precondition("chamfer: no spur"))?;
            b.kev(spur)?;
        }

        // Phase 4: attach the chamfer plane to the blend face.
        // The blend face is the one adjacent to spring_a_edge that is NOT f1k.
        let blend_face = b
            .faces_around_edge(spring_a_edge)
            .into_iter()
            .find(|f| *f != f1k)
            .ok_or(TopoError::Precondition("chamfer: no blend face"))?;

        // Chamfer plane normal: the plane contains both spring lines (both
        // parallel to t) and the cross section from spring_a to spring_b.
        // Normal = (to_b cross t) where to_b = direction from spring_a foot
        // to spring_b foot in the cross-section plane.
        // For a convex edge this points OUTWARD from the corner (into the
        // removed material), matching the outward-normal convention.
        let sa_foot = p0 + u1 * d1;
        let sb_foot = p0 + u2 * d2;
        let to_b = (sb_foot - sa_foot)
            .try_normalize()
            .ok_or(TopoError::Precondition("chamfer: zero cross-section (d1==d2==0?)"))?;
        // plane normal = to_b x t (outward from corner for a convex edge).
        let plane_normal = to_b
            .cross(t)
            .try_normalize()
            .ok_or(TopoError::Precondition("chamfer: degenerate plane normal"))?;
        // Frame3::from_z(origin, z) constructs a right-handed frame with z
        // as the plane normal (the surface convention for Plane3).
        let frame = Frame3::from_z(sa_foot, plane_normal)
            .map_err(|_| TopoError::Precondition("chamfer: bad plane frame"))?;

        // The outward normal of the chamfer face (for a convex edge) must
        // point away from the body material -- in the same half-space as
        // the sum of the two support face normals (the corner bisector).
        // `to_b.cross(t)` may point inward if the edge's v0->v1 direction
        // is reversed relative to the body orientation; detect that here and
        // choose `sense` so that `sense_sign * plane_normal` is outward.
        // For a convex edge outward = same side as (n1 + n2); for concave,
        // the chamfer is a re-entrant fill and the face is still outward
        // from the material (plane_normal should OPPOSE the corner bisector
        // since the corner bisector points INTO the void for a concave edge).
        let outward_test = plane_normal.dot(n1 + n2);
        // For convex: outward_test > 0 means plane_normal IS outward -> sense = true.
        // For concave: the bisector (n1+n2) for a re-entrant edge still points
        // away from the solid center, so outward_test > 0 still means outward.
        // In both cases: sense = (outward_test > 0).
        let sense = outward_test > 0.0;
        b.attach_face_surface(
            blend_face,
            SurfaceGeom::Analytic(Surface3::Plane(Plane3::new(frame))),
            sense,
        );
        b.attach_edge_curve(spring_a_edge, Curve3::Line(spring_a), true);
        b.attach_edge_curve(spring_b_edge, Curve3::Line(spring_b), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("chamfer: stitch result invalid"))?;
        // Volume-direction guard (DECLINE-never-WRONG): a convex chamfer
        // REMOVES material; a concave one ADDS it.
        if let (Ok(before), Ok(after)) = (self.mass_properties(), b.mass_properties()) {
            let delta = after.volume - before.volume;
            if if convex { delta > 1e-6 } else { delta < -1e-6 } {
                return Err(TopoError::Precondition(
                    "chamfer: stitch moved volume wrong direction (mis-stitch guard)",
                ));
            }
        }
        Ok(b)
    }

    /// Boolean-based chamfer fallback (original approach): subtract a
    /// triangular-prism cutter. Used when the stitch path declines.
    #[allow(clippy::too_many_arguments)]
    fn chamfer_edge_boolean(
        &self,
        p0: keel_math::vec::Vec3,
        len: f64,
        t: keel_math::vec::Vec3,
        bisect: keel_math::vec::Vec3,
        u1: keel_math::vec::Vec3,
        u2: keel_math::vec::Vec3,
        d1: f64,
        d2: f64,
    ) -> Result<Body, TopoError> {
        let bb = self.bounding_box();
        let big = (bb.max - bb.min).norm() * 2.0 + 10.0;
        let margin = len * 0.5 + d1.max(d2) + 1e-3;
        let base = p0 - t * margin;
        let a = base + u1 * d1;
        let b_pt = base + u2 * d2;
        let c = base + bisect * big;
        let profile = if (b_pt - a).cross(c - a).dot(t) >= 0.0 {
            vec![a, b_pt, c]
        } else {
            vec![a, c, b_pt]
        };
        let dir = t * (len + 2.0 * margin);
        let mut cutter = Body::new();
        cutter
            .prism(&profile, dir)
            .map_err(|_| TopoError::Precondition("chamfer: bad cutting prism"))?;
        boolean(self, &cutter, BoolOp::Difference, 1e-7)
            .map(|r| r.body)
            .map_err(|e| {
                if std::env::var("KEEL_CHAMFER_DEBUG").is_ok() {
                    eprintln!("[CHAMFER_DEBUG] boolean fallback failed: {:?}", e);
                }
                TopoError::Precondition("chamfer: cut failed")
            })
    }

    /// Overflow chamfer: the setback on `face_n` (the narrow face) exceeds
    /// the face width. The chamfer plane spans from the spring line at `d_w`
    /// on `face_w` (the wide face) to the far boundary edge of `face_n`.
    /// `face_n` is consumed by the blend. Mirrors `fillet_edge_cliff` but
    /// with a flat Plane3 blend surface instead of a cylinder.
    ///
    /// Preconditions enforced by the caller: edge is convex, both adjacent
    /// faces are planar, `face_n` is the one whose spring overflows.
    #[allow(clippy::too_many_arguments)]
    fn chamfer_edge_cliff(
        &self,
        edge: EdgeKey,
        v0: crate::entity::VertexKey,
        v1: crate::entity::VertexKey,
        p0: keel_math::vec::Vec3,
        t: keel_math::vec::Vec3,
        // Narrow face (overflow): its setback exceeds face width.
        face_n: crate::entity::FaceKey,
        n_n: keel_math::vec::Vec3,
        // Wide face: spring imprint succeeds here.
        face_w: crate::entity::FaceKey,
        n_w: keel_math::vec::Vec3,
        u_w: keel_math::vec::Vec3,
        d_w: f64,
        // Convexity of the original edge (passed from caller to avoid recomputing).
        convex: bool,
    ) -> Result<Body, TopoError> {
        // Spring line on the wide face at setback d_w.
        let spring_w = Line3::new(p0 + u_w * d_w, t)
            .map_err(|_| TopoError::Precondition("cliff: degenerate spring"))?;

        // Find the far boundary edge of face_n: the edge not incident to v0 or v1
        // (i.e. the edge opposite the chamfer edge, across face_n's width).
        let far_edge = self
            .face_edge_set(face_n)
            .into_iter()
            .find(|&be| {
                if be == edge {
                    return false;
                }
                let Some(ed) = self.edges.get(be) else { return false };
                ed.bounds.0 != v0
                    && ed.bounds.0 != v1
                    && ed.bounds.1 != v0
                    && ed.bounds.1 != v1
            })
            .ok_or(TopoError::Precondition(
                "cliff: no far edge on the narrow face",
            ))?;

        // Corners of the far edge: c0 near v0, c1 near v1 (by projection along t).
        let (fk0, fk1) = self.edges.get(far_edge).ok_or(TopoError::StaleKey)?.bounds;
        let fp0 = self.vertices.get(fk0).ok_or(TopoError::StaleKey)?.point;
        let fp1 = self.vertices.get(fk1).ok_or(TopoError::StaleKey)?.point;
        let p1 = self.vertices.get(v1).ok_or(TopoError::StaleKey)?.point;
        // Assign c0 as the far-edge corner whose t-projection is closer to v0.
        let (c0, c1) = if (fp0 - p0).dot(t).abs() <= (fp0 - p1).dot(t).abs() {
            (fk0, fk1)
        } else {
            (fk1, fk0)
        };

        let mut b = self.clone();

        // Imprint spring_w on the wide face only.
        let (spring_w_edge, _strip_w, f_wk, ba, bb) =
            b.imprint_spring_line(face_w, edge, v0, v1, &spring_w, n_w)?;

        // Split each cap face with a straight end-line from spring end to far-edge corner.
        // The cap at v0/v1 is the face adjacent to face_n's cap-side edge at v_corner
        // (the boundary edge of face_n at v_corner other than the chamfer edge).
        // This avoids requiring v_corner and far_corner to share a face directly (which
        // may not hold in post-fillet bodies where v_corner topology was modified).
        let split_cliff_cap = |b: &mut Body,
                               v_corner: crate::entity::VertexKey,
                               w_end: crate::entity::VertexKey,
                               far_corner: crate::entity::VertexKey|
         -> Result<(), TopoError> {
            // Find face_n's cap-side edge at v_corner (not the chamfer edge, not far_edge).
            let n_cap_edge = b
                .face_edge_set(face_n)
                .into_iter()
                .find(|&be| {
                    if be == edge || be == far_edge {
                        return false;
                    }
                    let Some(ed) = b.edges.get(be) else { return false };
                    ed.bounds.0 == v_corner || ed.bounds.1 == v_corner
                })
                .ok_or(TopoError::Precondition("cliff: no cap edge on narrow face"))?;
            // The cap face is the face adjacent to n_cap_edge that is NOT face_n.
            let cap = b
                .faces_around_edge(n_cap_edge)
                .into_iter()
                .find(|f| *f != face_n)
                .ok_or(TopoError::Precondition("cliff: no cap face at corner"))?;
            let pw = b
                .vertices
                .get(w_end)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let pc = b
                .vertices
                .get(far_corner)
                .map(|x| x.point)
                .ok_or(TopoError::StaleKey)?;
            let end_dir = (pc - pw)
                .try_normalize()
                .ok_or(TopoError::Precondition("cliff: degenerate end line"))?;
            let end_line = Curve3::Line(
                Line3::new(pw, end_dir)
                    .map_err(|_| TopoError::Precondition("cliff: bad end line"))?,
            );
            b.split_blend_cap(cap, w_end, far_corner, end_line)?;
            Ok(())
        };
        split_cliff_cap(&mut b, v0, ba, c0)?;
        split_cliff_cap(&mut b, v1, bb, c1)?;

        // Dissolve: kef the chamfer edge (face_n is consumed into blend hole),
        // then per-cap kill the residual stub and original corner spur.
        b.kef(edge)?;
        for (w_end, vk) in [(ba, v0), (bb, v1)] {
            let stub = b
                .edge_between(w_end, vk)
                .ok_or(TopoError::Precondition("cliff: no spring stub"))?;
            b.kef(stub)?;
            // vk now hangs as a spur connected to the far-edge corner.
            // Find any remaining edge incident to vk and kev it.
            let spur = {
                let eks: Vec<EdgeKey> = b.edges.iter().map(|(k, _)| k).collect();
                eks.into_iter()
                    .find(|&ek| {
                        b.edges
                            .get(ek)
                            .map(|ed| ed.bounds.0 == vk || ed.bounds.1 == vk)
                            .unwrap_or(false)
                    })
                    .ok_or(TopoError::Precondition("cliff: no corner spur"))?
            };
            b.kev(spur)?;
        }

        // The blend face is adjacent to spring_w_edge, on the side that is
        // NOT the wide face's kept portion (f_wk).
        let blend_face = b
            .faces_around_edge(spring_w_edge)
            .into_iter()
            .find(|f| *f != f_wk)
            .ok_or(TopoError::Precondition("cliff: no blend face"))?;

        // Chamfer plane: the cross-section goes from face_n's far edge (u_n direction)
        // to the spring_w line (u_w direction). Use the far edge midpoint for the
        // u_n side so the plane is correctly oriented.
        let far_mid = (fp0 + fp1) * 0.5;
        let sw_foot = p0 + u_w * d_w;
        // to_w = direction from face_n side to face_w spring (in the cross-section plane).
        let to_w = (sw_foot - far_mid)
            .try_normalize()
            // Fallback: use u_w if the two points coincide (degenerate corner).
            .unwrap_or(u_w);
        // Plane normal: perpendicular to both t and to_w, outward from material.
        let plane_normal = to_w
            .cross(t)
            .try_normalize()
            .ok_or(TopoError::Precondition("cliff: degenerate plane normal"))?;
        // Sense: plane_normal should be outward (same side as n_n + n_w, the corner bisector).
        let outward_test = plane_normal.dot(n_n + n_w);
        let sense = outward_test > 0.0;
        let frame = Frame3::from_z(far_mid, plane_normal)
            .map_err(|_| TopoError::Precondition("cliff: bad plane frame"))?;
        b.attach_face_surface(
            blend_face,
            SurfaceGeom::Analytic(Surface3::Plane(Plane3::new(frame))),
            sense,
        );
        b.attach_edge_curve(spring_w_edge, Curve3::Line(spring_w), true);

        b.validate()
            .map_err(|_| TopoError::Precondition("cliff: stitch result invalid"))?;
        // Volume-direction guard (DECLINE-never-WRONG): cliff chamfer on a convex
        // edge removes material (volume decreases); on a concave edge it adds.
        // `convex` is passed from the caller (already computed via edge_is_convex).
        if let (Ok(before), Ok(after)) = (self.mass_properties(), b.mass_properties()) {
            let delta = after.volume - before.volume;
            if if convex { delta > 1e-6 } else { delta < -1e-6 } {
                return Err(TopoError::Precondition(
                    "cliff: stitch moved volume wrong direction (mis-stitch guard)",
                ));
            }
        }
        Ok(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keel_math::vec::Vec3;

    /// The block edge whose two faces have outward normals +z and +x
    /// (the top-right edge of an axis-aligned block).
    fn top_right_edge(b: &Body) -> EdgeKey {
        let ekeys: Vec<EdgeKey> = b.edges.iter().map(|(k, _)| k).collect();
        for e in ekeys {
            let fs = b.faces_around_edge(e);
            if fs.len() != 2 {
                continue;
            }
            let n0 = b.face_outward_normal(fs[0]);
            let n1 = b.face_outward_normal(fs[1]);
            if let (Some(a), Some(c)) = (n0, n1) {
                let has_z = a.z > 0.9 || c.z > 0.9;
                let has_x = a.x > 0.9 || c.x > 0.9;
                if has_z && has_x {
                    return e;
                }
            }
        }
        panic!("no top-right edge found");
    }

    #[test]
    fn chamfer_box_edge_removes_wedge() {
        // Chamfer one top edge of a 2x2x2 block by 0.5: removes a
        // right-triangular-prism wedge of cross-section 0.5*0.5/2 = 0.125
        // over length 2 => 0.25. Volume 8 -> 7.75.
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&b);
        let chamfered = b.chamfer_edge(e, 0.5).unwrap();
        assert!(chamfered.validate().is_ok(), "chamfered body invalid");
        let v = chamfered.mass_properties().unwrap().volume;
        assert!((v - 7.75).abs() < 1e-6, "chamfer volume {v} != 7.75");
    }

    #[test]
    fn asymmetric_chamfer_assembles_to_true_volume() {
        // Asymmetric chamfer of a 2^3 box top edge via the PUBLIC API:
        // setbacks d1=0.5, d2=1.0. The removed wedge is a right triangle
        // (legs 0.5, 1.0 -> area 0.25) over length 2 => 0.5 removed, so the
        // true volume is 8 - 0.5 = 7.5. The cut face is a thin, non-45-degree
        // OBLIQUE fragment; the old polygon-soup dropped it (mass 11.5 / mesh
        // 8.83, both wrong). It must now ASSEMBLE to the true 7.5 with
        // mass == mesh (the general-position-boolean keystone, LOG Addendum
        // 110). Success-required (no longer correct-or-decline).
        let mut b = Body::new();
        b.block(Vec3::ZERO, 2.0, 2.0, 2.0).unwrap();
        let e = top_right_edge(&b);
        let res = b
            .chamfer_edge_asymmetric(e, 0.5, 1.0)
            .expect("asymmetric chamfer must assemble (LAYER 1 + LAYER 2 fixes)");
        assert!(res.validate().is_ok(), "asym chamfer body invalid");
        let v = res.mass_properties().unwrap().volume;
        let mv = res.mesh_volume();
        assert!(
            (v - 7.5).abs() < 1e-6 && (mv - 7.5).abs() < 1e-6,
            "asymmetric chamfer must be the true 7.5 with mass == mesh (got mass {v}, mesh {mv})"
        );
    }
}
