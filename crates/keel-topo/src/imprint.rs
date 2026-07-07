//! Imprinting (M5b): split a face along a curve that lies on its
//! surface, turning an SSI curve into real topology with pcurves.
//! This is steps 1-3 of the M3 boolean pipeline (intersect, imprint,
//! glue); M6 adds classify + select.
//!
//! Coincidence judgement happens HERE (the M3 deferral): imprint
//! verifies the curve lies on the face surface within tolerance before
//! mutating, and computes the pcurve by inversion + fit.
//!
//! M5b ships the CLOSED-INTERIOR-LOOP case (a cylinder cutting a
//! planar face yields a circle: the face splits into a disc + an
//! annulus sharing the circular edge) and the BOUNDARY-CROSSING case.
//! Both are built from the M3 Euler/ring operators, so validity and
//! lineage are preserved by construction.

use crate::body::{Body, TopoError};
use crate::entity::{FaceKey, FinKey, SurfaceGeom};
use crate::euler::MevSite;
use keel_geom::curve::Curve3;
use keel_math::vec::Vec3;

#[derive(Clone, Debug)]
pub struct ImprintReport {
    /// The edge created along the imprinted curve.
    pub edge: crate::entity::EdgeKey,
    /// Faces resulting from the split (the original may be one of them).
    pub faces: Vec<FaceKey>,
}

impl Body {
    /// Imprint a CLOSED curve (a loop interior to `face`) onto the
    /// face. The curve must lie on the face's surface within `tol`.
    /// Splits the face into the interior-disc face and the surrounding
    /// face, sharing a new closed edge along the curve.
    pub fn imprint_closed_curve(
        &mut self,
        face: FaceKey,
        curve: &Curve3,
        tol: f64,
    ) -> Result<ImprintReport, TopoError> {
        // Verify the curve lies on the face surface and build the
        // pcurve by inversion (analytic or NURBS).
        let (pcurve, seam3) = self.curve_pcurve_on_any(face, curve, tol)?;

        // Outer loop and a fin to spur from.
        let lp = self
            .faces
            .get(face)
            .and_then(|f| f.loops.first().copied())
            .ok_or(TopoError::StaleKey)?;
        let outer_fin = self
            .loops
            .get(lp)
            .and_then(|l| l.fin)
            .ok_or(TopoError::Precondition("imprint: face has no outer fin"))?;

        // 1. Spur from the outer loop's end vertex to a seam vertex on
        //    the curve.
        let spur = self.mev(MevSite::AfterFin(outer_fin), seam3)?;
        let spur_fin = self.fin_ending_at_vertex(lp, spur.vertex)?;

        // 2. Closed self-loop edge at the seam vertex (mef with
        //    fin_a == fin_b): makes the circle edge + a new disc face.
        let mef = self.mef(spur_fin, spur_fin, None)?;
        let circle_edge = mef.edge;
        let disc_face = mef.face;

        // 3. Kill the spur as a bridge (kemr): the circle becomes an
        //    inner ring of the surrounding face.
        let spur_fin2 = self.fin_ending_at_vertex(lp, spur.vertex)?;
        self.kemr(spur_fin2)?;

        // 4. Attach geometry: the circle edge gets the 3D curve; both
        //    its fins get the pcurve; both faces inherit the surface.
        let ckey = self.add_curve(curve.clone());
        if let Some(e) = self.edges.get_mut(circle_edge) {
            e.curve = Some((ckey, true));
        }
        let pkey = self.add_curve(Curve3::Nurbs(pcurve));
        let radial = self
            .edges
            .get(circle_edge)
            .map(|e| e.radial.clone())
            .unwrap_or_default();
        for fk in radial {
            if let Some(f) = self.fins.get_mut(fk) {
                f.pcurve = Some((pkey, true));
            }
        }
        // The disc face shares the parent surface.
        if let Some((sk, sense)) = self.faces.get(face).and_then(|f| f.surface)
            && let Some(df) = self.faces.get_mut(disc_face)
        {
            df.surface = Some((sk, sense));
        }
        self.debug_validate();
        Ok(ImprintReport {
            edge: circle_edge,
            faces: vec![face, disc_face],
        })
    }

    /// Canonical ring imprint (dossier 65 S3 ring-arm slice, combined
    /// dispatch): like `imprint_closed_curve` but selects the canonical
    /// seam vertex from the SubArc children using the SAME per-face
    /// slit-proximity logic as `imprint_closed_curve_crossing_canonical`.
    ///
    /// Selection logic:
    ///   - Try each arc's `lo` against `find_closest_line_edge`. If a
    ///     match is found (this face has a slit edge), use that arc's `lo`.
    ///     This handles cyl/cyl where the ring face IS periodic with its
    ///     own slit (e.g. coaxial arrangement where neither cyl crosses its
    ///     slit -- the correct arc is the one whose `lo` is near THIS
    ///     face's slit generatrix).
    ///   - If no arc's `lo` is near a slit (the face is planar / has no
    ///     line-type slit edges), use `arcs[0].lo`. The plane's circle
    ///     passes through `arcs[0].lo` (the crossing arm's P_slit); using
    ///     it ensures the plane's self-loop vertex matches the cylinder's
    ///     crossing vertex, so cross-operand stitch pairs them.
    ///
    /// Falls back (Err Precondition) if the chosen vertex is not on the
    /// face surface (DECLINE-never-WRONG).
    pub(crate) fn imprint_closed_curve_ring_canonical(
        &mut self,
        face: FaceKey,
        curve: &Curve3,
        arcs: &[crate::boolean::SubArc],
        tol: f64,
    ) -> Result<ImprintReport, TopoError> {
        let (pcurve, _seam3_default) = self.curve_pcurve_on_any(face, curve, tol)?;

        // Select the canonical seam vertex: prefer the arc whose lo is
        // on THIS face's slit edge (same logic as the crossing arm), fall
        // back to arcs[0].lo when no slit is found (planar face).
        let slit_tol = tol.max(1e-5);
        let seam3 = {
            let mut chosen: Option<Vec3> = None;
            for arc in arcs.iter() {
                if let Some((_ek, proj)) = self.find_closest_line_edge(face, arc.lo, slit_tol) {
                    chosen = Some(proj);
                    break;
                }
            }
            chosen.unwrap_or(arcs[0].lo)
        };

        // Verify the canonical seam point lies on the face surface.
        let check_tol = tol.max(1e-5);
        let on_surface = self
            .faces
            .get(face)
            .and_then(|f| f.surface)
            .and_then(|(sk, _)| self.surfaces.get(sk).cloned())
            .map(|s| match s {
                crate::entity::SurfaceGeom::Analytic(a) => {
                    a.project(seam3).map(|r| r.distance <= check_tol).unwrap_or(false)
                }
                crate::entity::SurfaceGeom::Nurbs(n) => {
                    keel_geom::project::project_point_surface(&n, seam3, check_tol)
                        .map(|r| r.distance <= check_tol)
                        .unwrap_or(false)
                }
            })
            .unwrap_or(false);
        if !on_surface {
            return Err(TopoError::Precondition(
                "ring_canonical: canonical seam point not on face surface",
            ));
        }

        let lp = self
            .faces
            .get(face)
            .and_then(|f| f.loops.first().copied())
            .ok_or(TopoError::StaleKey)?;
        let outer_fin = self
            .loops
            .get(lp)
            .and_then(|l| l.fin)
            .ok_or(TopoError::Precondition("ring_canonical: face has no outer fin"))?;

        // Vertex-position evidence (KEEL_SUBARC_DEBUG): emit the canonical
        // seam vertex used by the ring arm so it can be cross-checked against
        // the crossing arm's vertex in the same combined dispatch.
        if std::env::var("KEEL_SUBARC_DEBUG").is_ok() {
            eprintln!(
                "SUBARC ring_canonical seam3=[{:.9},{:.9},{:.9}] arcs[0].lo=[{:.9},{:.9},{:.9}]",
                seam3.x, seam3.y, seam3.z,
                arcs[0].lo.x, arcs[0].lo.y, arcs[0].lo.z,
            );
        }

        // Pre-merge vertex check (dossier 85 Part 6 fix): before calling mev,
        // scan the outer loop for an existing vertex within vtol of seam3. In
        // multi-op chain bodies a prior imprint on the SAME face may have
        // already placed a vertex at seam3 (e.g. from a preceding boolean).
        // Calling mev in that situation creates a spur whose endpoint shares
        // the same 3D position as an existing loop vertex; the subsequent
        // fin_ending_at_vertex then finds the wrong fin (the pre-existing vertex
        // instead of the spur vertex) and the mef/kemr sequence produces an
        // invalid topology (Topo cascade). Fix: reuse the existing vertex
        // directly, skipping mev/kemr entirely.
        let vtol = tol.max(1e-7);
        let existing_v: Option<crate::entity::VertexKey> = {
            let entry = self
                .loops
                .get(lp)
                .and_then(|l| l.fin)
                .ok_or(TopoError::Precondition("ring_canonical: loop has no fin"))?;
            let mut cur = entry;
            let mut found = None;
            loop {
                if let Some(v) = self.fin_end_vertex(cur)
                    && self
                        .vertices
                        .get(v)
                        .map(|vx| (vx.point - seam3).norm() <= vtol)
                        .unwrap_or(false)
                {
                    found = Some(v);
                    break;
                }
                cur = self
                    .fins
                    .get(cur)
                    .map(|f| f.next)
                    .ok_or(TopoError::StaleKey)?;
                if cur == entry {
                    break;
                }
            }
            found
        };

        // Build the self-loop at the seam vertex and the associated disc face.
        // When an existing vertex is reused: skip mev; locate the fin ending
        // at the existing vertex and use it as the mef anchor (no spur to kill).
        // Fallback: if fin lookup is ambiguous (Precondition), decline so the
        // caller falls back to the standard ring arm (DECLINE-never-WRONG).
        let (circle_edge, disc_face) = if let Some(ev) = existing_v {
            if std::env::var("KEEL_SUBARC_DEBUG").is_ok() {
                eprintln!("SUBARC ring_canonical: reusing existing vertex at seam3");
            }
            let anchor_fin = self.fin_ending_at_vertex(lp, ev)?;
            let mef = self.mef(anchor_fin, anchor_fin, None)?;
            (mef.edge, mef.face)
        } else {
            // Standard path: MEV spur to the canonical seam point, then
            // self-loop mef, then kill the spur.
            let spur = self.mev(MevSite::AfterFin(outer_fin), seam3)?;
            let spur_fin = self.fin_ending_at_vertex(lp, spur.vertex)?;
            let mef = self.mef(spur_fin, spur_fin, None)?;
            let spur_fin2 = self.fin_ending_at_vertex(lp, spur.vertex)?;
            self.kemr(spur_fin2)?;
            (mef.edge, mef.face)
        };

        // Attach geometry: same as imprint_closed_curve.
        let ckey = self.add_curve(curve.clone());
        if let Some(e) = self.edges.get_mut(circle_edge) {
            e.curve = Some((ckey, true));
        }
        let pkey = self.add_curve(Curve3::Nurbs(pcurve));
        let radial = self
            .edges
            .get(circle_edge)
            .map(|e| e.radial.clone())
            .unwrap_or_default();
        for fk in radial {
            if let Some(f) = self.fins.get_mut(fk) {
                f.pcurve = Some((pkey, true));
            }
        }
        if let Some((sk, sense)) = self.faces.get(face).and_then(|f| f.surface)
            && let Some(df) = self.faces.get_mut(disc_face)
        {
            df.surface = Some((sk, sense));
        }
        self.debug_validate();
        Ok(ImprintReport {
            edge: circle_edge,
            faces: vec![face, disc_face],
        })
    }

    /// Imprint an OPEN curve crossing `face` from one boundary point to
    /// another (the SSI of two bounded planar faces is such a segment).
    /// The curve's endpoints must lie on the face's outer-loop edges
    /// within `tol`. Splits the boundary edges at the endpoints and the
    /// face along the curve into two faces sharing the new edge.
    pub fn imprint_open_curve(
        &mut self,
        face: FaceKey,
        curve: &Curve3,
        tol: f64,
    ) -> Result<ImprintReport, TopoError> {
        let surf = self.face_analytic_surface(face)?;
        let (pcurve, p_start, p_end) = self.open_curve_pcurve_on(face, curve, &surf, tol)?;

        // Locate the boundary edges containing the two endpoints.
        let lp = self
            .faces
            .get(face)
            .and_then(|f| f.loops.first().copied())
            .ok_or(TopoError::StaleKey)?;
        let start_edge = self.boundary_edge_containing(lp, p_start, tol)?;
        let end_edge = self.boundary_edge_containing(lp, p_end, tol)?;
        if start_edge == end_edge {
            return Err(TopoError::Precondition(
                "imprint_open: both endpoints on one edge (unsupported)",
            ));
        }
        // Split the two boundary edges at the endpoints.
        let se = self.split_edge(start_edge, p_start)?;
        let ee = self.split_edge(end_edge, p_end)?;
        // Find the fins of the (now split) boundary ending at the new
        // vertices, in the outer loop, and split the face between them.
        let fin_a = self.fin_ending_at_vertex(lp, se.vertex)?;
        let fin_b = self.fin_ending_at_vertex(lp, ee.vertex)?;
        let split = self.split_face(fin_a, fin_b, None)?;
        let new_edge = split.edge;

        // Geometry: 3D curve + pcurves on both fins; new face inherits
        // the surface.
        let ckey = self.add_curve(curve.clone());
        if let Some(e) = self.edges.get_mut(new_edge) {
            e.curve = Some((ckey, true));
        }
        let pkey = self.add_curve(Curve3::Nurbs(pcurve));
        let radial = self
            .edges
            .get(new_edge)
            .map(|e| e.radial.clone())
            .unwrap_or_default();
        for fk in radial {
            if let Some(f) = self.fins.get_mut(fk) {
                f.pcurve = Some((pkey, true));
            }
        }
        if let Some((sk, sense)) = self.faces.get(face).and_then(|f| f.surface)
            && let Some(nf) = self.faces.get_mut(split.face_new)
        {
            nf.surface = Some((sk, sense));
        }
        self.debug_validate();
        Ok(ImprintReport {
            edge: new_edge,
            faces: vec![split.face_old, split.face_new],
        })
    }

    /// Imprint a CLOSED POLYGON ring lying strictly in `face`'s
    /// interior (the ENCLOSED-POCKET coincidence: the other operand's
    /// mating face sits wholly inside this one, so the overlap
    /// boundary never reaches this face's edges). Generalizes the
    /// closed-circle imprint: spur from the outer loop to the first
    /// corner, mev around the polygon, close with mef back to the
    /// spur vertex (the spur-out fin, so the pocket cycle is the
    /// forward chain), then kemr the spur bridge: the polygon becomes
    /// an inner RING of `face` and the pocket a new face on the same
    /// surface. Polygon edges are straight and carry no curve
    /// geometry (the planar-coincidence application).
    pub fn imprint_closed_polyline(
        &mut self,
        face: FaceKey,
        pts: &[keel_math::vec::Vec3],
    ) -> Result<(), TopoError> {
        if pts.len() < 3 {
            return Err(TopoError::Precondition("imprint_ring: too few corners"));
        }
        let lp = self
            .faces
            .get(face)
            .and_then(|f| f.loops.first().copied())
            .ok_or(TopoError::StaleKey)?;
        let outer_fin = self
            .loops
            .get(lp)
            .and_then(|l| l.fin)
            .ok_or(TopoError::Precondition("imprint_ring: no outer fin"))?;
        // Spur to the first corner, then chain the rest. Chain edges
        // carry their exact Line geometry (the house convention;
        // curveless edges are invisible to fin_curve_samples and the
        // UV interior-point machinery).
        let spur = self.mev(MevSite::AfterFin(outer_fin), pts[0])?;
        let v0 = spur.vertex;
        let spur_edge = spur.edge;
        let mut prev = v0;
        let mut prev_pt = pts[0];
        for &p in &pts[1..] {
            let fin_prev = self.fin_ending_at_vertex(lp, prev)?;
            let mv = self.mev(MevSite::AfterFin(fin_prev), p)?;
            if let Ok(l) = keel_geom::curve::Line3::new(prev_pt, p - prev_pt) {
                self.attach_edge_curve(mv.edge, Curve3::Line(l), true);
            }
            prev = mv.vertex;
            prev_pt = p;
        }
        // Close the ring. mef moves fin_a.next ..= fin_b onto the NEW
        // face, so fin_a = the SPUR-OUT fin (whose next is the first
        // chain fin) and fin_b = the chain tip's in-fin: the new face
        // is exactly the forward polygon cycle (the pocket), and the
        // host keeps the outer boundary, the back chain, and the spur.
        let fin_b = self.fin_ending_at_vertex(lp, prev)?;
        let fin_a = {
            let radial = self
                .edges
                .get(spur_edge)
                .map(|e| e.radial.clone())
                .unwrap_or_default();
            radial
                .into_iter()
                .find(|&fk| self.fin_end_vertex(fk) == Some(v0))
                .ok_or(TopoError::Precondition("imprint_ring: no spur fin"))?
        };
        let mef = self.mef(fin_a, fin_b, None)?;
        let pocket = mef.face;
        if let Ok(l) = keel_geom::curve::Line3::new(pts[0], pts[pts.len() - 1] - pts[0]) {
            self.attach_edge_curve(mef.edge, Curve3::Line(l), true);
        }
        // Kill the spur bridge: the polygon becomes an inner ring.
        let bridge = {
            let radial = self
                .edges
                .get(spur_edge)
                .map(|e| e.radial.clone())
                .unwrap_or_default();
            radial
                .into_iter()
                .find(|&fk| {
                    self.fins
                        .get(fk)
                        .map(|f| self.loops.get(f.owner).map(|l| l.face) == Some(face))
                        .unwrap_or(false)
                })
                .ok_or(TopoError::Precondition("imprint_ring: no bridge fin"))?
        };
        self.kemr(bridge)?;
        if let Some((sk, sense)) = self.faces.get(face).and_then(|f| f.surface)
            && let Some(pf) = self.faces.get_mut(pocket)
        {
            pf.surface = Some((sk, sense));
        }
        self.debug_validate();
        Ok(())
    }

    /// Imprint an OPEN POLYLINE chain whose two END points lie on the
    /// face's outer-loop edges and whose interior corners lie in the
    /// face interior (the partial-overlap coincidence cuts of research
    /// file 39 sec 1: the overlap boundary enters and leaves the
    /// subject face through its boundary, cornering in between).
    /// Surgery: split the boundary at the entry point, spur (mev)
    /// through the interior corners, and close with a split_face to
    /// the exit point: the proven spur-chain pattern of the setback
    /// corner. Chain edges are straight and carry no curve geometry
    /// (the planar-coincidence application).
    pub fn imprint_open_polyline(
        &mut self,
        face: FaceKey,
        pts: &[keel_math::vec::Vec3],
        tol: f64,
    ) -> Result<(), TopoError> {
        if pts.len() < 2 {
            return Err(TopoError::Precondition("imprint_polyline: too short"));
        }
        let lp = self
            .faces
            .get(face)
            .and_then(|f| f.loops.first().copied())
            .ok_or(TopoError::StaleKey)?;
        let start_edge = self.boundary_edge_containing(lp, pts[0], tol)?;
        let end_edge = self.boundary_edge_containing(lp, pts[pts.len() - 1], tol)?;
        if start_edge == end_edge {
            return Err(TopoError::Precondition(
                "imprint_polyline: both ends on one edge (unsupported)",
            ));
        }
        let se = self.split_edge(start_edge, pts[0])?;
        let ee = self.split_edge(end_edge, pts[pts.len() - 1])?;
        let mut prev = se.vertex;
        let mut prev_pt = pts[0];
        for &p in &pts[1..pts.len() - 1] {
            let fin_prev = self.fin_ending_at_vertex(lp, prev)?;
            let mv = self.mev(crate::euler::MevSite::AfterFin(fin_prev), p)?;
            if let Ok(l) = keel_geom::curve::Line3::new(prev_pt, p - prev_pt) {
                self.attach_edge_curve(mv.edge, Curve3::Line(l), true);
            }
            prev = mv.vertex;
            prev_pt = p;
        }
        let fin_a = self.fin_ending_at_vertex(lp, prev)?;
        let fin_b = self.fin_ending_at_vertex(lp, ee.vertex)?;
        let split = self.split_face(fin_a, fin_b, None)?;
        if let Ok(l) = keel_geom::curve::Line3::new(prev_pt, pts[pts.len() - 1] - prev_pt) {
            self.attach_edge_curve(split.edge, Curve3::Line(l), true);
        }
        if let Some((sk, sense)) = self.faces.get(face).and_then(|f| f.surface)
            && let Some(nf) = self.faces.get_mut(split.face_new)
        {
            nf.surface = Some((sk, sense));
        }
        self.debug_validate();
        Ok(())
    }

    /// SYNTHESIZE the missing lateral seam on a TUBE face (a cylinder
    /// band bounded by two closed rims and nothing else, the primitive
    /// construction): bridge the rims' seam vertices with the ruling
    /// edge (mekr), giving wrap-circle imprints a seam line to cross.
    /// Without it the drill-difference imprint silently no-opped (the
    /// crossing imprint found no seam; the interior-ring imprint is
    /// topologically wrong for a non-contractible wrap) and the weak
    /// curved-result gate let the unsplit body through.
    pub(crate) fn synthesize_lateral_seam(&mut self, face: FaceKey) -> Result<(), TopoError> {
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .ok_or(TopoError::StaleKey)?;
        if loops.len() != 2 {
            return Err(TopoError::Precondition(
                "seam synthesis: needs a two-rim tube face",
            ));
        }
        let rim_fin = |body: &Self, lk: crate::entity::LoopKey| -> Option<FinKey> {
            let entry = body.loops.get(lk)?.fin?;
            let fin = body.fins.get(entry)?;
            // A rim loop is a single closed edge.
            (fin.next == entry && body.edges.get(fin.edge).map(|e| e.is_closed()) == Some(true))
                .then_some(entry)
        };
        let f0 =
            rim_fin(self, loops[0]).ok_or(TopoError::Precondition("seam synthesis: rim loop 0"))?;
        let f1 =
            rim_fin(self, loops[1]).ok_or(TopoError::Precondition("seam synthesis: rim loop 1"))?;
        let v_of = |body: &Self, fk: FinKey| -> Option<Vec3> {
            let e = body.fins.get(fk)?.edge;
            let v = body.edges.get(e)?.bounds.0;
            Some(body.vertices.get(v)?.point)
        };
        let p0 = v_of(self, f0).ok_or(TopoError::StaleKey)?;
        let p1 = v_of(self, f1).ok_or(TopoError::StaleKey)?;
        // The seam vertices must share a ruling (the primitive puts
        // both rim seams at the frame's zero angle). On a cylinder the
        // ruling is the axis; on a cone it is the slanted generator
        // through p0 (radial * tan(half_angle) + axis).
        let d = p1 - p0;
        let axis = match self.face_surface3(face) {
            Some(keel_geom::surface::Surface3::Cylinder(c)) => c.frame.z,
            Some(keel_geom::surface::Surface3::Cone(c)) => {
                let z = c.frame.z;
                let w = p0 - c.frame.origin;
                let rad = (w - z * w.dot(z))
                    .try_normalize()
                    .ok_or(TopoError::Precondition("seam synthesis: apex seam vertex"))?;
                (rad * c.half_angle.tan() + z)
                    .try_normalize()
                    .ok_or(TopoError::Precondition("seam synthesis: degenerate ruling"))?
            }
            _ => {
                return Err(TopoError::Precondition(
                    "seam synthesis: not a cylinder/cone lateral",
                ));
            }
        };
        if d.cross(axis).norm() > 1e-6 * d.norm().max(1.0) {
            return Err(TopoError::Precondition(
                "seam synthesis: rim seams not on one ruling",
            ));
        }
        let out = self.mekr(f0, f1)?;
        if let Ok(l) = keel_geom::curve::Line3::new(p0, d) {
            self.attach_edge_curve(out.edge, Curve3::Line(l), true);
        }
        self.debug_validate();
        Ok(())
    }

    /// True iff the closed planar `curve` crosses one of `face`'s
    /// boundary line edges (the periodic-surface case: an SSI circle/
    /// ellipse wrapping a cylinder crosses its vertical seam line). The
    /// dispatch in the boolean uses this to choose the crossing imprint
    /// over the interior-ring imprint.
    pub(crate) fn closed_curve_crosses_boundary(
        &self,
        face: FaceKey,
        curve: &Curve3,
        tol: f64,
    ) -> bool {
        closed_curve_plane(curve)
            .and_then(|(pt, n)| {
                self.find_planar_seam_crossing(face, pt, n, tol.max(1e-7))
                    .ok()
            })
            .is_some()
    }

    /// Where an encircling NON-planar seam (no single plane) crosses a
    /// boundary LINE edge (the periodic seam generatrix) of `face`. Returns
    /// (crossed line edge, the crossing projected onto that line, the curve
    /// parameter t in [0,1) at the crossing). The non-planar dual of
    /// `find_planar_seam_crossing`.
    pub(crate) fn find_curve_seam_line_crossing(
        &self,
        face: FaceKey,
        curve: &Curve3,
        tol: f64,
    ) -> Result<(crate::entity::EdgeKey, Vec3, f64), TopoError> {
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        const N: usize = 360;
        let mut best: Option<(crate::entity::EdgeKey, Vec3, f64, f64)> = None;
        for lk in loops {
            let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                continue;
            };
            let mut cur = entry;
            loop {
                if let Some(ek) = self.fins.get(cur).map(|f| f.edge)
                    && let Some(e) = self.edges.get(ek)
                {
                    let is_line = matches!(
                        e.curve.and_then(|(ck, _)| self.curves.get(ck)),
                        Some(Curve3::Line(_)) | None
                    );
                    let a = self.vertices.get(e.bounds.0).map(|v| v.point);
                    let b = self.vertices.get(e.bounds.1).map(|v| v.point);
                    if is_line && let (Some(a), Some(b)) = (a, b) {
                        // Coarse scan, then a TERNARY refinement around the
                        // closest sample before the tolerance check. The raw
                        // sample-only test passed for cyl/cyl wraps ONLY
                        // because the SSI fit's parameter origin coincides
                        // with the tool's own seam (same-surface
                        // parameterization, sample 0 sits exactly on the
                        // line); a wrap fit on the OTHER surface's parameters
                        // (the cone/cyl oval) has no sample near the seam
                        // and failed with "no seam-line crossing" even
                        // though the curve crosses every ruling.
                        let dist_at = |t: f64| {
                            crate::boolean::seg_dist3(
                                crate::boolean::curve_point(curve, t.rem_euclid(1.0)),
                                a,
                                b,
                            )
                        };
                        let mut coarse: Option<(f64, f64)> = None;
                        for i in 0..N {
                            let t = i as f64 / N as f64;
                            let d = dist_at(t);
                            if coarse.is_none_or(|(_, bd)| d < bd) {
                                coarse = Some((t, d));
                            }
                        }
                        if let Some((t0, _)) = coarse {
                            let (mut lo, mut hi) = (t0 - 1.0 / N as f64, t0 + 1.0 / N as f64);
                            for _ in 0..80 {
                                let m1 = lo + (hi - lo) / 3.0;
                                let m2 = hi - (hi - lo) / 3.0;
                                if dist_at(m1) <= dist_at(m2) {
                                    hi = m2;
                                } else {
                                    lo = m1;
                                }
                            }
                            let t = (0.5 * (lo + hi)).rem_euclid(1.0);
                            let pp = crate::boolean::curve_point(curve, t);
                            let d = crate::boolean::seg_dist3(pp, a, b);
                            if d <= tol && best.is_none_or(|(_, _, _, bd)| d < bd) {
                                let ab = b - a;
                                let s = if ab.dot(ab) > 1e-300 {
                                    ((pp - a).dot(ab) / ab.dot(ab)).clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                best = Some((ek, a + ab * s, t, d));
                            }
                        }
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
        best.map(|(e, p, t, _)| (e, p, t))
            .ok_or(TopoError::Precondition(
                "wrap imprint: no seam-line crossing for non-planar seam",
            ))
    }

    /// All-crossings variant of [`find_curve_seam_line_crossing`]: returns
    /// EVERY place where `curve` crosses a line boundary edge of `face`
    /// (the periodic seam-slit generatrix of a Cylinder or Cone). Used by
    /// `build_seam_children` to collect N(C) from both operands' periodic
    /// seams. A closed conic crosses the slit 0 or 2 times; an open arc
    /// crosses 0 or 1 times; but we collect all distinct crossings above
    /// the tolerance threshold.
    ///
    /// Algorithm: same coarse-scan + ternary refinement as the single
    /// variant, but we do NOT keep only the best -- we keep ALL local
    /// minima that pass the distance tolerance, deduplicating by parameter
    /// (within 1/N).
    pub(crate) fn find_all_curve_seam_line_crossings(
        &self,
        face: FaceKey,
        curve: &Curve3,
        tol: f64,
    ) -> Vec<(crate::entity::EdgeKey, Vec3, f64)> {
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        const N: usize = 360;
        let inv_n = 1.0 / N as f64;
        let mut results: Vec<(crate::entity::EdgeKey, Vec3, f64)> = Vec::new();

        for lk in loops {
            let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                continue;
            };
            let mut cur = entry;
            loop {
                if let Some(ek) = self.fins.get(cur).map(|f| f.edge)
                    && let Some(e) = self.edges.get(ek)
                {
                    let is_line = matches!(
                        e.curve.and_then(|(ck, _)| self.curves.get(ck)),
                        Some(Curve3::Line(_)) | None
                    );
                    let a = self.vertices.get(e.bounds.0).map(|v| v.point);
                    let b = self.vertices.get(e.bounds.1).map(|v| v.point);
                    if is_line && let (Some(a), Some(b)) = (a, b) {
                        let dist_at = |t: f64| {
                            crate::boolean::seg_dist3(
                                crate::boolean::curve_point(curve, t.rem_euclid(1.0)),
                                a,
                                b,
                            )
                        };
                        // Coarse scan: collect all local minima (samples that
                        // are <= both their circular neighbors). This finds
                        // every valley in the distance function regardless of
                        // absolute value.
                        let dists: Vec<f64> =
                            (0..N).map(|i| dist_at(i as f64 * inv_n)).collect();
                        let mut candidates: Vec<f64> = Vec::new();
                        for i in 0..N {
                            let t0 = i as f64 * inv_n;
                            let d0 = dists[i];
                            let dprev = dists[(i + N - 1) % N];
                            let dnext = dists[(i + 1) % N];
                            // Local minimum: this sample is <= both neighbours.
                            if d0 <= dprev && d0 <= dnext {
                                candidates.push(t0);
                            }
                        }
                        // Ternary-refine each candidate and keep those within tol.
                        for t0 in candidates {
                            let (mut lo, mut hi) = (t0 - inv_n, t0 + inv_n);
                            for _ in 0..80 {
                                let m1 = lo + (hi - lo) / 3.0;
                                let m2 = hi - (hi - lo) / 3.0;
                                if dist_at(m1) <= dist_at(m2) {
                                    hi = m2;
                                } else {
                                    lo = m1;
                                }
                            }
                            let t = (0.5 * (lo + hi)).rem_euclid(1.0);
                            let pp = crate::boolean::curve_point(curve, t);
                            let d = crate::boolean::seg_dist3(pp, a, b);
                            if d <= tol {
                                // Dedup: skip if we already have a result within
                                // 2/N of this t (avoids double-counting the same
                                // crossing found on adjacent samples).
                                let already = results.iter().any(|(_, _, rt)| {
                                    let dt =
                                        (t - rt).abs().min(1.0 - (t - rt).abs().min(1.0));
                                    dt < 2.0 * inv_n
                                });
                                if !already {
                                    let ab = b - a;
                                    let s = if ab.dot(ab) > 1e-300 {
                                        ((pp - a).dot(ab) / ab.dot(ab)).clamp(0.0, 1.0)
                                    } else {
                                        0.0
                                    };
                                    results.push((ek, a + ab * s, t));
                                }
                            }
                        }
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
        results
    }

    /// Imprint an encircling NON-planar NURBS seam on a cylinder lateral by
    /// the periodic-domain band split (dossier 64 Q2.2): split the seam slit
    /// at the wrap's crossing S, then `mef` the wrap edge between the TWO fins
    /// ENDING at S. That makes each band close THROUGH a seam-slit sub-edge
    /// (BELOW = bottom rim + slit + wrap; ABOVE = wrap + slit + top rim), a
    /// full-width strip of strictly positive (u,v) area, instead of the
    /// antipode spur that collapses to zero area (Add.273). Two encircling
    /// seams reach this once each via the multi-component relocation, giving
    /// three bands.
    pub(crate) fn imprint_cylinder_wrap_bands(
        &mut self,
        face: FaceKey,
        curve: &Curve3,
        tol: f64,
    ) -> Result<ImprintReport, TopoError> {
        let surf = self.face_analytic_surface(face)?;
        let (pcurve, _seam3) = self.curve_pcurve_on(face, curve, &surf, tol)?;
        let (slit_edge, p, _tp) = self.find_curve_seam_line_crossing(face, curve, tol.max(1e-7))?;
        let se = self.split_edge(slit_edge, p)?;
        // The slit sub-edges meet at S in WHICHEVER loop the crossed edge
        // belonged to (loops[0] on a pristine wall, a band loop on a wall
        // already split by a prior wrap). Pick the loop with two fins at S.
        let lp = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default()
            .into_iter()
            .find(|&l| self.loop_fins_ending_at_vertex(l, se.vertex).len() == 2)
            .ok_or(TopoError::Precondition(
                "wrap-bands: no loop with two fins at the crossing",
            ))?;
        let fins = self.loop_fins_ending_at_vertex(lp, se.vertex);
        let (fin_a, fin_b) = (fins[0], fins[1]);
        let surf_key = self.faces.get(face).and_then(|f| f.surface);
        // The wrap edge c (S -> S): the mef splits the lateral into the two
        // bands; each keeps a slit sub-edge so neither loop is degenerate.
        let mef = self.mef(fin_a, fin_b, surf_key)?;
        let c_edge = mef.edge;
        let new_face = mef.face;
        let pkey = self.add_curve(Curve3::Nurbs(pcurve));
        let ckey = self.add_curve(curve.clone());
        if let Some(e) = self.edges.get_mut(c_edge) {
            e.curve = Some((ckey, true));
        }
        let radial = self
            .edges
            .get(c_edge)
            .map(|e| e.radial.clone())
            .unwrap_or_default();
        for fk in radial {
            if let Some(f) = self.fins.get_mut(fk) {
                f.pcurve = Some((pkey, true));
            }
        }
        if let Some((sk, sense)) = surf_key
            && let Some(nf) = self.faces.get_mut(new_face)
        {
            nf.surface = Some((sk, sense));
        }
        self.debug_validate();
        Ok(ImprintReport {
            edge: c_edge,
            faces: vec![face, new_face],
        })
    }

    /// Split a SEAMED cylinder lateral `face` into two bands along TWO parallel
    /// open rulings r1, r2 (a plane-cut flat / slot / keyway mill). The two rim
    /// circles must already be split at the four ruling feet (the imprint
    /// presplit does this: va1/vb1 = r1, va2/vb2 = r2). Returns the two new
    /// ruling edges.
    ///
    /// This delegates the topology to `split_lateral_by_two_rulings` (dossier 64,
    /// strategy A: build each band's (theta,z) loop DIRECTLY) and then attaches
    /// the ruling curves/pcurves. EVERY incremental-Euler approach DOUBLES here,
    /// because a `mef` across the periodic seam bridge (or a `mekr` ruling bridge)
    /// leaves both child loops sampling ~the full rim: the invalidated "2 mef +
    /// kef" (band_split_design.md) and the kemr->mekr->mef variant both produced
    /// 1233.45 + 1233.45 = 2x the 1256.64 lateral. Only the direct construction
    /// (no `mef` on a periodic loop; the seam removed because after a sector cut
    /// neither band is a full revolution) gives the correct minor [t1,t2] + major
    /// [t2,t1+tau] partition (probe_cylbox: 885.72 + 370.92 == 1256.64,
    /// open_ratio 0, mass == mesh == truth).
    pub(crate) fn imprint_cylinder_lateral_slot(
        &mut self,
        face: FaceKey,
        r1: &Curve3,
        r2: &Curve3,
        tol: f64,
    ) -> Result<Vec<crate::entity::EdgeKey>, TopoError> {
        use keel_math::vec::Vec3;
        let etol = tol.max(1e-7);
        let Some(keel_geom::surface::Surface3::Cylinder(cyl)) = self.face_surface3(face) else {
            return Err(TopoError::Precondition("lateral slot: not a cylinder face"));
        };
        let axis = cyl.frame.z;
        let origin = cyl.frame.origin;
        let endpoints = |c: &Curve3| -> (Vec3, Vec3) {
            match c {
                Curve3::Nurbs(n) => {
                    let (a, b) = n.domain();
                    (n.point(a), n.point(b))
                }
                Curve3::Line(l) => (l.point(0.0), l.point(1.0)),
                Curve3::Circle(c) => (c.point(0.0), c.point(core::f64::consts::PI)),
                Curve3::Ellipse(e) => (e.point(0.0), e.point(core::f64::consts::PI)),
            }
        };
        // Sort each ruling's feet bottom (low axial) -> top.
        let order = |c: &Curve3| -> (Vec3, Vec3) {
            let (p, q) = endpoints(c);
            if (p - origin).dot(axis) <= (q - origin).dot(axis) {
                (p, q)
            } else {
                (q, p)
            }
        };
        let (a1, b1) = order(r1);
        let (a2, b2) = order(r2);
        let vat = |me: &Self, p: Vec3| -> Option<crate::entity::VertexKey> {
            me.vertices
                .iter()
                .find(|(_, v)| (v.point - p).norm() <= etol)
                .map(|(k, _)| k)
        };
        let (Some(va1), Some(vb1), Some(va2), Some(vb2)) =
            (vat(self, a1), vat(self, b1), vat(self, a2), vat(self, b2))
        else {
            return Err(TopoError::Precondition(
                "lateral slot: foot vertex not found (rim not presplit)",
            ));
        };
        let dbg = std::env::var("KEEL_BOOL_DEBUG").is_ok();
        if dbg {
            eprintln!("[slot] area0={:.2} feet a1={a1:?} a2={a2:?}", self.face_area(face));
        }
        // Strategy A (dossier 64): build the two sector bands DIRECTLY from the
        // (theta,z) partition. No incremental mef on the periodic loop (which
        // doubles); the seam is removed (neither band is a full revolution).
        let (r1e, r2e) = self.split_lateral_by_two_rulings(face, va1, vb1, va2, vb2)?;
        self.attach_seam_geometry(r1e, face, r1, tol);
        self.attach_seam_geometry(r2e, face, r2, tol);
        if dbg {
            // The two bands are `face` (reused) and the new face that shares the
            // ruling edge r1e. Report their areas; the sum should equal area0.
            let other = self
                .edges
                .get(r1e)
                .map(|e| e.radial.clone())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|f| self.fins.get(f).map(|x| x.owner))
                .filter_map(|l| self.loops.get(l).map(|x| x.face))
                .find(|&f| f != face);
            let a_other = other.map(|f| self.face_area(f)).unwrap_or(f64::NAN);
            eprintln!(
                "[slot] bands: face={:.2} other={a_other:.2} (sum should == area0)",
                self.face_area(face)
            );
        }
        Ok(vec![r1e, r2e])
    }

    /// Find the line edge of `face`'s boundary that is closest to `p`,
    /// and return its key along with `p` projected onto the edge. Returns
    /// None if no line edge is within `tol` of `p`.
    fn find_closest_line_edge(
        &self,
        face: FaceKey,
        p: Vec3,
        tol: f64,
    ) -> Option<(crate::entity::EdgeKey, Vec3)> {
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        let mut best: Option<(crate::entity::EdgeKey, Vec3, f64)> = None;
        for lk in loops {
            let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                continue;
            };
            let mut cur = entry;
            loop {
                if let Some(ek) = self.fins.get(cur).map(|f| f.edge)
                    && let Some(e) = self.edges.get(ek)
                {
                    // An edge is a valid slit crossing target if splitting it
                    // produces a new vertex with 2+ fins in the SAME loop (so
                    // the downstream 2-fin search succeeds). This holds when:
                    // (a) radial==1 (free/open boundary), or
                    // (b) radial>=2 and ALL fins share one owner loop (the
                    //     cylinder self-seam where forward+backward fins both
                    //     belong to the lateral loop).
                    // Arcs created by a prior crossing have radial==2 with
                    // fins in TWO DIFFERENT loops (the two band faces) -- skip.
                    let is_slit = match e.radial.as_slice() {
                        [] => false,
                        [_] => true,
                        [f0, ..] => {
                            let lp0 = self.fins.get(*f0).map(|f| f.owner);
                            e.radial.iter().all(|&fk| self.fins.get(fk).map(|f| f.owner) == lp0)
                        }
                    };
                    let is_line = is_slit
                        && matches!(
                            e.curve.and_then(|(ck, _)| self.curves.get(ck)),
                            Some(Curve3::Line(_)) | None
                        );
                    let va = self.vertices.get(e.bounds.0).map(|v| v.point);
                    let vb = self.vertices.get(e.bounds.1).map(|v| v.point);
                    if is_line && let (Some(a), Some(b)) = (va, vb) {
                        let d = crate::boolean::seg_dist3(p, a, b);
                        if d <= tol && best.is_none_or(|(_, _, bd)| d < bd) {
                            let ab = b - a;
                            let proj = if ab.dot(ab) > 1e-300 {
                                let s = ((p - a).dot(ab) / ab.dot(ab)).clamp(0.0, 1.0);
                                a + ab * s
                            } else {
                                a
                            };
                            best = Some((ek, proj, d));
                        }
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
        best.map(|(e, p, _)| (e, p))
    }

    /// Imprint a CLOSED planar curve that CROSSES a boundary line edge
    /// of `face` (a cylinder's vertical seam): split the seam at the
    /// crossing point P, then base the closed curve edge at P (`mef`
    /// closing a loop there), splitting the face into the two portions.
    pub fn imprint_closed_curve_crossing(
        &mut self,
        face: FaceKey,
        curve: &Curve3,
        tol: f64,
    ) -> Result<ImprintReport, TopoError> {
        let surf = self.face_analytic_surface(face)?;
        let (pcurve, _seam3) = self.curve_pcurve_on(face, curve, &surf, tol)?;
        let (pt, n) = closed_curve_plane(curve).ok_or(TopoError::Precondition(
            "crossing imprint: non-planar curve",
        ))?;
        // TWO-CROSSING dispatch (the sphere lens): a closed rim on a SPHERE
        // crosses the meridian slit TWICE (unlike a cylinder wrap, which
        // crosses each ruling once). The antipodal single-crossing recipe
        // below then leaves the second crossing UNSPLIT on the seam: one
        // cap inherits a slit spanning both sides of the rim plane (a
        // malformed face whose boundary holds far-side points, defeating
        // every interior-point witness downstream -- the sphere-sphere
        // lens classified sphere A's caps identically and never
        // assembled). Route to the double-crossing surgery, which splits
        // the seam at BOTH crossings and imprints the rim as two open
        // arcs: two clean half-caps + the rest.
        if let Curve3::Circle(ci) = curve {
            let crossings = self.find_planar_seam_crossings(face, pt, n, tol.max(1e-7));
            if crossings.len() == 2 {
                return self.imprint_closed_curve_double_crossing(
                    face,
                    ci.clone(),
                    &pcurve,
                    &crossings,
                    tol,
                );
            }
            // ZERO genuine crossings: the dispatcher's coarse test was
            // wrong (sphere B of the lens: its rim lies entirely on the
            // far side of its own seam; the old span logic saw a PHANTOM
            // antipodal crossing and the antipodal surgery fabricated the
            // malformed pole-slit cap). The rim is a contractible interior
            // ring -- route to the ring imprint.
            if crossings.is_empty() {
                return self.imprint_closed_curve(face, curve, tol);
            }
        }
        let (crossed_edge, p) = self.find_planar_seam_crossing(face, pt, n, tol.max(1e-7))?;
        // The wrap circle is a NON-contractible loop, so a single closed
        // mef would bound a degenerate disc. Split it into TWO ARCS at
        // the seam crossing P and its antipode Q (= 2*center - P, on the
        // circle): the lateral then splits cleanly into the two bands,
        // each sharing both arcs, and the result circle carries two
        // vertices P, Q (which the cross-operand glue matches against).
        let q = pt * 2.0 - p;
        // Split the seam line at P.
        let se = self.split_edge(crossed_edge, p)?;
        // Find the loop that owns the crossed (now split) seam edge: it has
        // exactly two fins ending at the split vertex.  Using loops.first()
        // is WRONG when the seam belongs to an inner loop after a prior
        // imprint added rings -- the outer loop has no fins there and we get
        // 0 instead of 2.
        let lp = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .ok_or(TopoError::StaleKey)?
            .into_iter()
            .find(|&l| self.loop_fins_ending_at_vertex(l, se.vertex).len() == 2)
            .ok_or(TopoError::Precondition(
                "crossing imprint: expected two seam fins at the crossing",
            ))?;
        let seam_fins = self.loop_fins_ending_at_vertex(lp, se.vertex);
        let (fin_a, fin_b) = (seam_fins[0], seam_fins[1]);
        // Spur arc1 (P -> Q).
        let m = self.mev(MevSite::AfterFin(fin_a), q)?;
        let arc1_edge = m.edge;
        let fin_arc1_out = self.fin_ending_at_vertex(lp, m.vertex)?;
        // Arc2 (Q -> P) closes the circle and splits the face into bands.
        let surf_key = self.faces.get(face).and_then(|f| f.surface);
        let mef = self.mef(fin_arc1_out, fin_b, surf_key)?;
        let arc2_edge = mef.edge;
        let new_face = mef.face;
        // Geometry: the full circle curve + pcurve on both arc edges'
        // fins; both faces keep the surface. Record arc_sweep = +pi on each
        // half-arc (P->Q and Q->P are antipodal halves): without it,
        // loop_polygon / cyl_angular_span / the green-slab cannot tell which
        // half of the circle each arc covers (its endpoints are antipodal, so
        // the short-span default picks the SAME half twice) and the wall band
        // tessellates / spans only HALF -- the rotated-tool hole-wall decline
        // (a fresh axis-frame tool happened to split where the default guessed
        // right; a Transform3-rotated tool, every census bolt circle / radial
        // pattern, did not). The old cyl_angular_span "first-arc shortcut" that
        // mis-read arc_sweep as an azimuth span (and regressed the torus
        // fillets) is GONE, so recording it here is now safe; both arcs sweep
        // +pi in their bounds direction (P->Q then Q->P) so together they cover
        // the full revolution without overlap.
        let pkey = self.add_curve(Curve3::Nurbs(pcurve));
        for arc in [arc1_edge, arc2_edge] {
            let ckey = self.add_curve(curve.clone());
            if let Some(e) = self.edges.get_mut(arc) {
                e.curve = Some((ckey, true));
                e.arc_sweep = Some(core::f64::consts::PI);
            }
            let radial = self
                .edges
                .get(arc)
                .map(|e| e.radial.clone())
                .unwrap_or_default();
            for fk in radial {
                if let Some(f) = self.fins.get_mut(fk) {
                    f.pcurve = Some((pkey, true));
                }
            }
        }
        if let Some((sk, sense)) = surf_key
            && let Some(nf) = self.faces.get_mut(new_face)
        {
            nf.surface = Some((sk, sense));
        }
        self.debug_validate();
        Ok(ImprintReport {
            edge: arc1_edge,
            faces: vec![face, new_face],
        })
    }

    /// Canonical-node variant of `imprint_closed_curve_crossing`: instead of
    /// computing P from `find_planar_seam_crossing`, uses the canonical node
    /// list from `SeamCurve::children` (dossier 85 S3). For n=2 SubArcs,
    /// P is whichever SubArc.lo is closest to a slit line edge of `face`
    /// (this selects the correct arc for the current operand: SubArc[0].lo
    /// for operand A's slit crossing, SubArc[1].lo for operand B's). Q is
    /// the OTHER canonical node (the `hi` of the selected arc). Both P and Q
    /// become vertices on the imprinted face; the cross-operand glue pairs
    /// them by proximity. Returns Err(Precondition) when no arc's lo is near
    /// a slit edge (falls back to standard arm; DECLINE-never-WRONG preserved).
    pub(crate) fn imprint_closed_curve_crossing_canonical(
        &mut self,
        face: FaceKey,
        curve: &Curve3,
        arcs: &[crate::boolean::SubArc],
        tol: f64,
    ) -> Result<ImprintReport, TopoError> {
        let surf = self.face_analytic_surface(face)?;
        let (pcurve, _seam3) = self.curve_pcurve_on(face, curve, &surf, tol)?;
        // Safety guard: for CIRCLE seams the standard arm checks for a
        // double-crossing (sphere lens). We must preserve that guard here.
        // If find_planar_seam_crossings finds 2 crossings, delegate to the
        // double-crossing path.
        if let Curve3::Circle(ci) = curve {
            let (pt, n_vec) = closed_curve_plane(curve).ok_or(TopoError::Precondition(
                "canonical crossing: non-planar circle",
            ))?;
            let crossings = self.find_planar_seam_crossings(face, pt, n_vec, tol.max(1e-7));
            if crossings.len() == 2 {
                return self.imprint_closed_curve_double_crossing(
                    face,
                    ci.clone(),
                    &pcurve,
                    &crossings,
                    tol,
                );
            }
            if crossings.is_empty() {
                return self.imprint_closed_curve(face, curve, tol);
            }
        }
        // Select the SubArc whose lo is on THIS face's slit edge. For
        // cyl/plane: arc[0].lo = P_slit (the actual crossing, on the slit),
        // arc[1].lo = P_antipodal (interior, not on any slit edge); the first
        // match wins. For cyl/cyl: arc[0].lo = P_A (cyl-A slit) and
        // arc[1].lo = P_B (cyl-B slit); each operand picks its own. The two
        // canonical crossings are separated by ~radius distance, so a first-
        // match scan is unambiguous within slit_tol.
        let slit_tol = tol.max(1e-5);
        let mut selected: Option<(usize, crate::entity::EdgeKey, Vec3)> = None;
        for (i, arc) in arcs.iter().enumerate() {
            if let Some((ek, proj)) = self.find_closest_line_edge(face, arc.lo, slit_tol) {
                selected = Some((i, ek, proj));
                break; // first match wins
            }
        }
        let (arc_idx, crossed_edge, p_on_edge) =
            selected.ok_or(TopoError::Precondition(
                "canonical crossing: no slit edge near any canonical P",
            ))?;
        // Vertex-position evidence (KEEL_SUBARC_DEBUG): emit the canonical
        // P (on the slit edge) so it can be cross-checked against the ring
        // arm's seam3 in the combined dispatch.
        if std::env::var("KEEL_SUBARC_DEBUG").is_ok() {
            eprintln!(
                "SUBARC crossing_canonical arc_idx={arc_idx} P=[{:.9},{:.9},{:.9}] arcs[0].lo=[{:.9},{:.9},{:.9}]",
                p_on_edge.x, p_on_edge.y, p_on_edge.z,
                arcs[0].lo.x, arcs[0].lo.y, arcs[0].lo.z,
            );
        }
        // Q is the other endpoint of the selected arc (the canonical node
        // that the OTHER operand's slit crossing placed, shared to both).
        let q = arcs[arc_idx].hi;
        // Arc-sweep for each half: the canonical sub-arcs give the exact span
        // in normalized [0,1] units (t_hi - t_lo). Multiply by TAU for
        // radians. For the standard antipodal case both arcs are PI exactly.
        // For cyl/cyl with non-antipodal crossings, the two spans differ and
        // must be set correctly (they determine cyl_angular_span / band tess).
        let sweep1 = (arcs[arc_idx].t_hi - arcs[arc_idx].t_lo).abs()
            * core::f64::consts::TAU;
        // arc2 is the complementary arc (Q back to P, wrapping around).
        let other_idx = if arc_idx == 0 && arcs.len() > 1 { 1 } else { 0 };
        let sweep2 = (arcs[other_idx].t_hi - arcs[other_idx].t_lo).abs()
            * core::f64::consts::TAU;
        // Split the seam line at the canonical P.
        let se = self.split_edge(crossed_edge, p_on_edge)?;
        let lp = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .ok_or(TopoError::StaleKey)?
            .into_iter()
            .find(|&l| self.loop_fins_ending_at_vertex(l, se.vertex).len() == 2)
            .ok_or(TopoError::Precondition(
                "canonical crossing: expected two seam fins at canonical P",
            ))?;
        let seam_fins = self.loop_fins_ending_at_vertex(lp, se.vertex);
        let (fin_a, fin_b) = (seam_fins[0], seam_fins[1]);
        // Spur arc1 (P -> Q) using the canonical Q.
        let m = self.mev(MevSite::AfterFin(fin_a), q)?;
        let arc1_edge = m.edge;
        let fin_arc1_out = self.fin_ending_at_vertex(lp, m.vertex)?;
        // Arc2 (Q -> P) closes the circle and splits the face.
        let surf_key = self.faces.get(face).and_then(|f| f.surface);
        let mef = self.mef(fin_arc1_out, fin_b, surf_key)?;
        let arc2_edge = mef.edge;
        let new_face = mef.face;
        // Attach geometry: same as the standard arm but with computed sweeps.
        let pkey = self.add_curve(Curve3::Nurbs(pcurve));
        for (arc, sweep) in [(arc1_edge, sweep1), (arc2_edge, sweep2)] {
            let ckey = self.add_curve(curve.clone());
            if let Some(e) = self.edges.get_mut(arc) {
                e.curve = Some((ckey, true));
                e.arc_sweep = Some(sweep);
            }
            let radial = self
                .edges
                .get(arc)
                .map(|e| e.radial.clone())
                .unwrap_or_default();
            for fk in radial {
                if let Some(f) = self.fins.get_mut(fk) {
                    f.pcurve = Some((pkey, true));
                }
            }
        }
        if let Some((sk, sense)) = surf_key
            && let Some(nf) = self.faces.get_mut(new_face)
        {
            nf.surface = Some((sk, sense));
        }
        self.debug_validate();
        Ok(ImprintReport {
            edge: arc1_edge,
            faces: vec![face, new_face],
        })
    }

    /// The DOUBLE-CROSSING closed-rim imprint (the sphere lens): a closed
    /// CIRCLE rim whose plane crosses the face's seam boundary at exactly
    /// two points. Splits the seam at BOTH crossings (the between-crossings
    /// seam sub-arc becomes the shared edge of the two half-caps), then
    /// imprints the rim as two open arcs with two `split_face` cuts -- one
    /// per fin of that sub-arc, each cutting off a clean 2-fin half-cap
    /// (rim arc + seam arc, both radial-2 real boundaries). Result: THREE
    /// faces -- two half-caps on the pole-less side and the rest carrying
    /// the dangling pole slits. Every face is a spherical polygon of circle
    /// arcs, the shape the downstream cap/arc-plane machinery handles.
    fn imprint_closed_curve_double_crossing(
        &mut self,
        face: FaceKey,
        rim: keel_geom::curve::Circle3,
        pcurve: &keel_geom::nurbs_curve::NurbsCurve,
        crossings: &[(crate::entity::EdgeKey, Vec3)],
        tol: f64,
    ) -> Result<ImprintReport, TopoError> {
        use crate::entity::{EdgeKey, FinKey};
        let tau = core::f64::consts::TAU;
        let surf_key = self.faces.get(face).and_then(|f| f.surface);
        // Face sense for the outward normal (the left-of-traversal side test).
        let sense_sign = if surf_key.map(|(_, s)| s).unwrap_or(true) {
            1.0
        } else {
            -1.0
        };
        let surf = self.face_analytic_surface(face)?;
        // 1. Split the seam at both crossings, conic sweeps maintained. The
        //    second crossing may land on a CHILD of the first split (both
        //    crossings on one meridian edge), so re-locate it after split 1.
        let (e1, p1) = crossings[0];
        let (_e2, p2) = crossings[1];
        if (p1 - p2).norm() <= tol {
            return Err(TopoError::Precondition(
                "double crossing: coincident crossings",
            ));
        }
        let v1 = self.split_seam_edge_at(e1, p1)?;
        let e2 = self
            .edge_containing_seam_point(face, p2, tol)
            .ok_or(TopoError::Precondition(
                "double crossing: second crossing lost after first split",
            ))?;
        let v2 = self.split_seam_edge_at(e2, p2)?;
        // 2. The between-crossings seam sub-arc: find the edge chain from v1
        //    to v2 through the seam (radial-2 edges only).  The common case
        //    is a single edge (v1,v2) directly.  When the seam was already
        //    split by a PRIOR imprint there may be intermediate vertices, so
        //    we BFS over radial-2 edges instead of searching for one direct
        //    edge (the original code that raised "no seam sub-arc").
        //
        //    The chain gives us the TWO fins to use for split_face: for each
        //    of the two fins of the FIRST chain edge incident to v1 (one
        //    "forward" toward v2 in the loop, one "backward"), find the fin
        //    before it in its loop (= prev) and walk the chain to find the
        //    last fin in that direction (= fk for split_face(prev, fk)).
        //
        //    seam_edge_chain: BFS from `from` to `to` through radial-2 edges,
        //    returning the chain of edges in order.  Returns None when no path
        //    exists or path length > 32.
        let seam_edge_chain = |body: &Self,
                               from: crate::entity::VertexKey,
                               to: crate::entity::VertexKey|
         -> Option<Vec<crate::entity::EdgeKey>> {
            if from == to {
                return None;
            }
            // Adjacency: radial-2 edges incident to a vertex.
            let slit_neighbors =
                |v: crate::entity::VertexKey| -> Vec<(crate::entity::EdgeKey, crate::entity::VertexKey)> {
                    body.edges
                        .iter()
                        .filter_map(|(ek, e)| {
                            if e.radial.len() != 2 {
                                return None;
                            }
                            if e.bounds.0 == v {
                                Some((ek, e.bounds.1))
                            } else if e.bounds.1 == v {
                                Some((ek, e.bounds.0))
                            } else {
                                None
                            }
                        })
                        .collect()
                };
            // BFS (paths are short: at most a handful of seam splits).
            let mut queue: std::collections::VecDeque<(crate::entity::VertexKey, Vec<crate::entity::EdgeKey>)> =
                std::collections::VecDeque::new();
            queue.push_back((from, Vec::new()));
            let mut visited: Vec<crate::entity::VertexKey> = vec![from];
            while let Some((cur, path)) = queue.pop_front() {
                if path.len() > 32 {
                    break;
                }
                for (ek, next_v) in slit_neighbors(cur) {
                    if visited.contains(&next_v) {
                        continue;
                    }
                    let mut new_path = path.clone();
                    new_path.push(ek);
                    if next_v == to {
                        return Some(new_path);
                    }
                    visited.push(next_v);
                    queue.push_back((next_v, new_path));
                }
            }
            None
        };
        let chain = seam_edge_chain(self, v1, v2).ok_or(TopoError::Precondition(
            "double crossing: no seam sub-arc between the crossings",
        ))?;
        // chain is ordered [e0, e1, ..., en] from v1 to v2.
        //
        // For the surgery we need two iterations (one per seam-side), exactly
        // as the original code's `for fk in mid_fins`.  In each iteration we
        // determine (prev, fk=last, vs, ve) LAZILY (after the prior split may
        // have reshuffled loop membership), matching the original structure.
        //
        // The key pointers per direction:
        //   v1→v2: start edge = chain[0], start vertex = v1.
        //          "start_fin" = fin of chain[0] that ends AWAY from v1.
        //          "last_fin"  = fin of chain[n] encountered by walking the
        //                        loop forward from start_fin through chain[1..].
        //   v2→v1: start edge = chain[n] (reversed), start vertex = v2.
        //          Computed AFTER the v1→v2 split (the fin's loop pointer
        //          reflects the new membership).
        //
        // `side_params` encodes both directions as (start_edge, start_v, ve,
        // ordered_remaining_chain_edges) -- everything needed per iteration.
        let chain_rev: Vec<crate::entity::EdgeKey> = chain.iter().copied().rev().collect();
        let side_params: [(crate::entity::EdgeKey,  // start edge
                           crate::entity::VertexKey, // start vertex (vs)
                           crate::entity::VertexKey, // end vertex (ve)
                           &[crate::entity::EdgeKey] // rest of chain after start edge
                          ); 2] = [
            (chain[0],     v1, v2, &chain[1..]),
            (chain_rev[0], v2, v1, &chain_rev[1..]),
        ];
        // Check that both start edges are valid slits before any surgery.
        for (ek, _, _, _) in &side_params {
            if self.edges.get(*ek).map(|e| e.radial.len()) != Some(2) {
                return Err(TopoError::Precondition(
                    "double crossing: seam sub-arc is not a slit",
                ));
            }
        }
        // Geometric midpoint for the side test: use the chord v1-v2
        // projected to the surface.
        let ang = |p: Vec3| -> f64 {
            let w = p - rim.center;
            w.dot(rim.y_axis).atan2(w.dot(rim.x_axis))
        };
        let mid_pt = {
            let pv1 = self
                .vertices
                .get(v1)
                .map(|v| v.point)
                .ok_or(TopoError::StaleKey)?;
            let pv2 = self
                .vertices
                .get(v2)
                .map(|v| v.point)
                .ok_or(TopoError::StaleKey)?;
            let m = (pv1 + pv2) * 0.5;
            match &surf {
                keel_geom::surface::Surface3::Sphere(s) => {
                    let d = m - s.frame.origin;
                    let dn = d.norm();
                    if dn < 1e-12 {
                        return Err(TopoError::Precondition(
                            "double crossing: degenerate seam midpoint",
                        ));
                    }
                    s.frame.origin + d * (s.radius / dn)
                }
                _ => m,
            }
        };
        let outward_at = |p: Vec3| -> Vec3 {
            match &surf {
                keel_geom::surface::Surface3::Sphere(s) => {
                    (p - s.frame.origin) * (sense_sign / s.radius)
                }
                _ => Vec3::new(0.0, 0.0, 0.0),
            }
        };
        // 3. One split_face per seam side: cut off the half-cap.
        //    Computed LAZILY per iteration (after prior splits may have
        //    changed loop membership):
        //    - "start_fin" = fin of the side's first chain edge that moves
        //      AWAY from vs (ends at the next vertex in the chain or ve).
        //    - "prev" = the fin immediately before start_fin in its (current)
        //      loop.
        //    - "last" = start_fin walked forward through remaining chain edges
        //      in the loop.
        //    split_face(prev, last) cuts [seam-path + rim-arc] into new face.
        let mut rim_edges: Vec<EdgeKey> = Vec::new();
        let mut new_faces: Vec<FaceKey> = Vec::new();
        for (start_ek, vs, ve, rest_chain) in &side_params {
            let (vs, ve) = (*vs, *ve);
            // (A) Find start_fin: fin of start_ek ending AWAY from vs.
            let start_fin = self
                .edges
                .get(*start_ek)
                .and_then(|e| {
                    e.radial.iter().copied().find(|&fk| {
                        self.fin_end_vertex(fk) != Some(vs)
                    })
                })
                .ok_or(TopoError::Precondition(
                    "double crossing: no seam fin away from start",
                ))?;
            // (B) Find prev lazily in start_fin's CURRENT loop.
            let lp = self
                .fins
                .get(start_fin)
                .map(|f| f.owner)
                .ok_or(TopoError::StaleKey)?;
            let entry = self
                .loops
                .get(lp)
                .and_then(|l| l.fin)
                .ok_or(TopoError::StaleKey)?;
            let prev = {
                let mut cur = entry;
                let mut found = None;
                loop {
                    let nx = self
                        .fins
                        .get(cur)
                        .map(|x| x.next)
                        .ok_or(TopoError::StaleKey)?;
                    if nx == start_fin {
                        found = Some(cur);
                        break;
                    }
                    cur = nx;
                    if cur == entry {
                        break;
                    }
                }
                found.ok_or(TopoError::Precondition(
                    "double crossing: start fin not in its loop",
                ))?
            };
            // (C) Walk forward from start_fin through rest_chain to find last.
            let fk = {
                let mut cur = start_fin;
                for &ce in *rest_chain {
                    let nx = self
                        .fins
                        .get(cur)
                        .map(|f| f.next)
                        .ok_or(TopoError::StaleKey)?;
                    if self.fins.get(nx).map(|f| f.edge) == Some(ce) {
                        cur = nx;
                    } else {
                        return Err(TopoError::Precondition(
                            "double crossing: chain does not follow loop",
                        ));
                    }
                }
                cur
            };
            let ps = self
                .vertices
                .get(vs)
                .map(|v| v.point)
                .ok_or(TopoError::StaleKey)?;
            let pe = self
                .vertices
                .get(ve)
                .map(|v| v.point)
                .ok_or(TopoError::StaleKey)?;
            // Side test: interior on the LEFT of traversal.
            let n_out = outward_at(mid_pt);
            let t_dir = pe - ps;
            let left = n_out.cross(t_dir);
            if left.norm() < 1e-12 {
                return Err(TopoError::Precondition(
                    "double crossing: degenerate traversal",
                ));
            }
            // Candidate rim halves from ang(ps): signed sweeps d and its
            // complement (opposite direction around the rim).
            let t_start = ang(ps);
            let t_end = ang(pe);
            let mut d = t_end - t_start;
            while d <= -core::f64::consts::PI {
                d += tau;
            }
            while d > core::f64::consts::PI {
                d -= tau;
            }
            let d_other = d - tau * d.signum();
            let pick = [d, d_other]
                .into_iter()
                .find(|s| {
                    let mid_arc = rim.point(t_start + 0.5 * s);
                    (mid_arc - mid_pt).dot(left) > 0.0
                })
                .ok_or(TopoError::Precondition(
                    "double crossing: no rim half on the interior side",
                ))?;
            let out = self.split_face(prev, fk, surf_key)?;
            // Geometry: the rim curve on the new edge, with the chosen
            // half's sweep. split_face's edge runs end(prev)=vs ->
            // end(f)=ve; if the stored bounds are reversed, the sweep is
            // measured from the other crossing in the opposite direction.
            let ckey = self.add_curve(Curve3::Circle(rim.clone()));
            if let Some(ed) = self.edges.get_mut(out.edge) {
                ed.curve = Some((ckey, true));
                ed.arc_sweep = Some(if ed.bounds.0 == vs { pick } else { -pick });
            }
            let pkey = self.add_curve(Curve3::Nurbs(pcurve.clone()));
            let radial = self
                .edges
                .get(out.edge)
                .map(|e| e.radial.clone())
                .unwrap_or_default();
            for rf in radial {
                if let Some(f) = self.fins.get_mut(rf) {
                    f.pcurve = Some((pkey, true));
                }
            }
            if let Some((sk, sense)) = surf_key
                && let Some(nf) = self.faces.get_mut(out.face_new)
            {
                nf.surface = Some((sk, sense));
            }
            rim_edges.push(out.edge);
            new_faces.push(out.face_new);
        }
        self.debug_validate();
        let mut faces = vec![face];
        faces.extend(new_faces);
        Ok(ImprintReport {
            edge: rim_edges[0],
            faces,
        })
    }

    /// Split a SEAM edge at `p`, maintaining conic children's arc sweeps
    /// (the sphere meridian is a circle arc; a straight cylinder seam has
    /// nothing to maintain). Returns the new vertex.
    fn split_seam_edge_at(
        &mut self,
        edge: crate::entity::EdgeKey,
        p: Vec3,
    ) -> Result<crate::entity::VertexKey, TopoError> {
        let tau = core::f64::consts::TAU;
        // Parent conic data BEFORE the split.
        let conic = self.edges.get(edge).and_then(|e| {
            let (ck, _) = e.curve?;
            match self.curves.get(ck) {
                Some(Curve3::Circle(c)) => {
                    let ang = |q: Vec3| {
                        let w = q - c.center;
                        w.dot(c.y_axis).atan2(w.dot(c.x_axis))
                    };
                    let a0 = self.vertices.get(e.bounds.0).map(|v| ang(v.point))?;
                    let a1 = self.vertices.get(e.bounds.1).map(|v| ang(v.point))?;
                    let ap = ang(p);
                    // Parent sweep: recorded, or the same convention the
                    // crossing finder uses -- ANTIPODAL bounds with no sweep
                    // are the carrier's first half (+pi from bounds.0, the
                    // `sphere()` seam construction); otherwise short-way.
                    let s = e.arc_sweep.unwrap_or_else(|| {
                        let mut d = a1 - a0;
                        while d <= -core::f64::consts::PI {
                            d += tau;
                        }
                        while d > core::f64::consts::PI {
                            d -= tau;
                        }
                        if d.abs() < 1e-9 || (d.abs() - core::f64::consts::PI).abs() < 1e-9 {
                            core::f64::consts::PI
                        } else {
                            d
                        }
                    });
                    let rel = if s >= 0.0 {
                        (ap - a0).rem_euclid(tau)
                    } else {
                        -((a0 - ap).rem_euclid(tau))
                    };
                    Some((rel, s))
                }
                _ => None,
            }
        });
        let out = self.split_edge(edge, p)?;
        if let Some((rel, s)) = conic {
            self.set_edge_arc_sweep(out.edge_a, rel);
            self.set_edge_arc_sweep(out.edge_b, s - rel);
        }
        Ok(out.vertex)
    }

    /// The boundary edge of `face` whose arc geometrically contains `p`
    /// strictly in its interior (endpoint hits excluded). Used to re-locate
    /// the second seam crossing after the first split re-keyed the edge.
    fn edge_containing_seam_point(
        &self,
        face: FaceKey,
        p: Vec3,
        tol: f64,
    ) -> Option<crate::entity::EdgeKey> {
        for lk in self.faces.get(face).map(|f| f.loops.clone())? {
            let entry = self.loops.get(lk).and_then(|l| l.fin)?;
            let mut cur = entry;
            loop {
                let fin = self.fins.get(cur)?;
                let e = self.edges.get(fin.edge)?;
                let (a, b) = (
                    self.vertices.get(e.bounds.0).map(|v| v.point)?,
                    self.vertices.get(e.bounds.1).map(|v| v.point)?,
                );
                if (p - a).norm() > tol && (p - b).norm() > tol {
                    // Interior containment via the fin's own samples.
                    if let Some(samples) = self.fin_curve_samples(cur, 64) {
                        let near = samples
                            .iter()
                            .map(|q| (*q - p).norm())
                            .fold(f64::INFINITY, f64::min);
                        // Sample spacing bound: accept when p is closer to
                        // this arc than half the max sample gap.
                        let gap = samples
                            .windows(2)
                            .map(|w| (w[1] - w[0]).norm())
                            .fold(0.0_f64, f64::max);
                        if near <= (gap * 0.75).max(tol) {
                            return Some(fin.edge);
                        }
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

    /// ALL crossings of the closed curve's plane with the face's seam
    /// boundary (line and circle-arc seam edges), deduplicated by point.
    /// The plural companion of `find_planar_seam_crossing`.
    fn find_planar_seam_crossings(
        &self,
        face: FaceKey,
        pt: Vec3,
        n: Vec3,
        tol: f64,
    ) -> Vec<(crate::entity::EdgeKey, Vec3)> {
        let mut out: Vec<(crate::entity::EdgeKey, Vec3)> = Vec::new();
        let mut seen_edges: Vec<crate::entity::EdgeKey> = Vec::new();
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        for lk in loops {
            let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                continue;
            };
            let mut cur = entry;
            loop {
                let Some(fin) = self.fins.get(cur) else { break };
                let ek = fin.edge;
                if !seen_edges.contains(&ek)
                    && let Some(e) = self.edges.get(ek)
                {
                    seen_edges.push(ek);
                    let ecurve = e.curve.and_then(|(ck, _)| self.curves.get(ck)).cloned();
                    let (a, b) = (
                        self.vertices.get(e.bounds.0).map(|v| v.point),
                        self.vertices.get(e.bounds.1).map(|v| v.point),
                    );
                    // Only count slit edges (safe to split: all fins share one
                    // loop). Arc edges from prior crossings span two loops --
                    // skip to avoid false crossing counts.
                    let is_slit = match e.radial.as_slice() {
                        [] => false,
                        [_] => true,
                        [f0, ..] => {
                            let lp0 = self.fins.get(*f0).map(|f| f.owner);
                            e.radial.iter().all(|&fk| self.fins.get(fk).map(|f| f.owner) == lp0)
                        }
                    };
                    if is_slit
                        && matches!(ecurve, Some(Curve3::Line(_)) | None)
                        && let (Some(a), Some(b)) = (a, b)
                    {
                        let denom = (b - a).dot(n);
                        if denom.abs() > 1e-12 {
                            let t = (pt - a).dot(n) / denom;
                            if t > 1e-6 && t < 1.0 - 1e-6 {
                                out.push((ek, a + (b - a) * t));
                            }
                        }
                    }
                    if is_slit && let Some(Curve3::Circle(ci)) = ecurve {
                        let ca = ci.x_axis.dot(n) * ci.radius;
                        let cb = ci.y_axis.dot(n) * ci.radius;
                        let cc = (pt - ci.center).dot(n);
                        let rr = ca.hypot(cb);
                        if rr > 1e-12 && cc.abs() < rr {
                            let phi = cb.atan2(ca);
                            let dc = (cc / rr).clamp(-1.0, 1.0).acos();
                            // Each carrier candidate must lie strictly
                            // INTERIOR to the edge's actual ARC, decided in
                            // the carrier's own angles from bounds.0. The
                            // sweep: recorded arc_sweep when present; a
                            // pole-to-pole seam with ANTIPODAL bounds and no
                            // sweep is +pi from bounds.0 BY CONSTRUCTION
                            // (`sphere()` attaches the meridian carrier so
                            // the seam is its first half); otherwise the
                            // short-way endpoint default. (A raw sample-span
                            // test cannot decide this: a sweep-less edge
                            // samples the FULL carrier, admitting the
                            // PHANTOM antipodal candidate -- a latitude ring
                            // then read two crossings where it has one.)
                            if let (Some(pa), Some(pb)) = (a, b) {
                                let tau = core::f64::consts::TAU;
                                let ang = |p: Vec3| {
                                    let w = p - ci.center;
                                    w.dot(ci.y_axis).atan2(w.dot(ci.x_axis))
                                };
                                let a0 = ang(pa);
                                let s = e.arc_sweep.unwrap_or_else(|| {
                                    let mut d = ang(pb) - a0;
                                    while d <= -core::f64::consts::PI {
                                        d += tau;
                                    }
                                    while d > core::f64::consts::PI {
                                        d -= tau;
                                    }
                                    if d.abs() < 1e-9 || (d.abs() - core::f64::consts::PI).abs() < 1e-9 {
                                        core::f64::consts::PI
                                    } else {
                                        d
                                    }
                                });
                                let eps = 1e-6;
                                for cand in [phi + dc, phi - dc] {
                                    let rel = if s >= 0.0 {
                                        (cand - a0).rem_euclid(tau)
                                    } else {
                                        -((a0 - cand).rem_euclid(tau))
                                    };
                                    if rel.abs() > eps && rel.abs() < s.abs() - eps {
                                        out.push((ek, ci.point(cand)));
                                    }
                                }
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
        // Dedup by point (a slit edge shows both crossings once thanks to the
        // per-edge visit guard; distinct edges could still meet at a shared
        // crossing vertex region).
        let mut dedup: Vec<(crate::entity::EdgeKey, Vec3)> = Vec::new();
        for (ek, p) in out {
            if !dedup.iter().any(|(_, q)| (*q - p).norm() <= tol.max(1e-9)) {
                dedup.push((ek, p));
            }
        }
        dedup
    }

    /// The CROSSING-PAIR arrangement imprint (task 29, the equal-radii
    /// crossing-cylinder slice): two closed planar seam curves on one
    /// cylinder lateral, mutually crossing at exactly two points `xs`.
    /// Sequential reduction to proven primitives: curve 1 imprints as
    /// the standard wrap (seam synthesis + antipodal crossing split,
    /// each arc RECORDING its half via arc_sweep); its arcs then split
    /// at the exact crossings; curve 2 splits into two arcs at the
    /// crossings and each imprints as an open boundary-to-boundary
    /// curve between the crossing vertices on whichever piece hosts it.
    pub(crate) fn imprint_crossing_pair(
        &mut self,
        face: FaceKey,
        c1: &Curve3,
        c2: &Curve3,
        xs: &[Vec3],
        tol: f64,
    ) -> Result<Vec<crate::entity::EdgeKey>, TopoError> {
        use crate::entity::EdgeKey;
        let tau = core::f64::consts::TAU;
        if xs.len() != 2 {
            return Err(TopoError::Precondition("crossing pair: need two crossings"));
        }
        let ang_on = |c: &Curve3, p: Vec3| -> Option<f64> {
            match c {
                Curve3::Circle(ci) => {
                    let w = p - ci.center;
                    Some(w.dot(ci.y_axis).atan2(w.dot(ci.x_axis)).rem_euclid(tau))
                }
                Curve3::Ellipse(el) => {
                    let w = p - el.center;
                    Some(
                        (w.dot(el.y_axis) / el.b)
                            .atan2(w.dot(el.x_axis) / el.a)
                            .rem_euclid(tau),
                    )
                }
                _ => None,
            }
        };
        // Carrier identity INCLUDING the plane: the symmetric Steinmetz
        // pair shares center and semi-axes exactly (only the planes
        // differ), so a center+axes test CONFLATES e1 with e2 and the
        // half-fix pass mangles both.
        let same_conic = |cv: &Curve3, target: &Curve3| -> bool {
            match (cv, target) {
                (Curve3::Circle(a), Curve3::Circle(b)) => {
                    (a.center - b.center).norm() < 1e-9
                        && (a.radius - b.radius).abs() < 1e-9
                        && (a.x_axis.cross(a.y_axis) - b.x_axis.cross(b.y_axis)).norm() < 1e-9
                }
                (Curve3::Ellipse(a), Curve3::Ellipse(b)) => {
                    (a.center - b.center).norm() < 1e-9
                        && (a.a - b.a).abs() < 1e-9
                        && (a.b - b.b).abs() < 1e-9
                        && (a.x_axis.cross(a.y_axis) - b.x_axis.cross(b.y_axis)).norm() < 1e-9
                }
                _ => false,
            }
        };
        // 1. Curve 1: the standard closed-wrap dispatch.
        if !self.closed_curve_crosses_boundary(face, c1, tol) {
            self.synthesize_lateral_seam(face)?;
        }
        let rep1 = self.imprint_closed_curve_crossing(face, c1, tol)?;
        let mut out_edges: Vec<EdgeKey> = vec![rep1.edge];
        // Curve 1's two antipodal OPEN arcs (carrier matches c1):
        // record their halves HERE (arc_sweep = pi from each start
        // vertex), local to this gated path.
        let mut arcs: Vec<EdgeKey> = self
            .edges
            .iter()
            .filter(|(_, e)| {
                e.bounds.0 != e.bounds.1
                    && e.curve
                        .and_then(|(ck, _)| self.curves.get(ck))
                        .map(|cv| same_conic(cv, c1))
                        .unwrap_or(false)
            })
            .map(|(k, _)| k)
            .collect();
        let arcs_snapshot = arcs.clone();
        for arc in arcs_snapshot {
            self.set_edge_arc_sweep(arc, core::f64::consts::PI);
        }
        // 2. Split the containing arc at each crossing (the recorded
        //    sweeps make containment decidable).
        let mut xverts = Vec::new();
        for &x in xs {
            // The crossing may COINCIDE with an existing arc endpoint
            // (the Steinmetz seam placement lands the wrap split exactly
            // on the mutual crossings): reuse that vertex, no split.
            let existing = arcs.iter().find_map(|&e| {
                let ed = self.edges.get(e)?;
                for v in [ed.bounds.0, ed.bounds.1] {
                    if let Some(vp) = self.vertices.get(v)
                        && (vp.point - x).norm() < 1e-9
                    {
                        return Some(v);
                    }
                }
                None
            });
            if let Some(v) = existing {
                xverts.push(v);
                continue;
            }
            let tx =
                ang_on(c1, x).ok_or(TopoError::Precondition("crossing pair: non-conic curve 1"))?;
            let arc_data = |e: EdgeKey| -> Option<(f64, f64)> {
                let ed = self.edges.get(e)?;
                let p0 = self.vertices.get(ed.bounds.0)?.point;
                Some((ang_on(c1, p0)?, ed.arc_sweep?))
            };
            let host = arcs
                .iter()
                .copied()
                .find(|&e| {
                    arc_data(e)
                        .map(|(t0, sw)| {
                            let rel = (tx - t0).rem_euclid(tau);
                            rel > 1e-9 && rel < sw - 1e-9
                        })
                        .unwrap_or(false)
                })
                .ok_or_else(|| {
                    if std::env::var("KEEL_STEINMETZ_DEBUG").is_ok() {
                        eprintln!("  crossing tx {tx} x {x:?}");
                        for &e in &arcs {
                            eprintln!("    arc {e:?} data {:?}", arc_data(e));
                        }
                    }
                    TopoError::Precondition("crossing pair: crossing not interior to any arc")
                })?;
            let (t0, sw) =
                arc_data(host).ok_or(TopoError::Precondition("crossing pair: arc data"))?;
            let rel = (tx - t0).rem_euclid(tau);
            let split = self.split_edge(host, x)?;
            self.set_edge_arc_sweep(split.edge_a, rel);
            self.set_edge_arc_sweep(split.edge_b, sw - rel);
            arcs.retain(|&e| e != host);
            arcs.push(split.edge_a);
            arcs.push(split.edge_b);
            out_edges.push(split.edge_a);
            out_edges.push(split.edge_b);
            xverts.push(split.vertex);
        }
        // 2b. Dissolve the synthesized seam BEFORE the c2 arcs land: the
        // rim-to-rim seam line crosses EVERY closed wrap curve once per
        // azimuth pass, so it also crosses c2 at one interior point, and
        // an unsplit crossing poisons the arrangement (task 29: the x>0
        // bowtie paired with the x<0 quarters because the seam excursion
        // hung between the x>0 quarters). After c1's split each band
        // loop closes through c1 alone: the seam is a redundant bridge,
        // and kemr turns the rim it reached into the band's inner ring.
        for &bf in &rep1.faces {
            let loops = self
                .faces
                .get(bf)
                .map(|f| f.loops.clone())
                .unwrap_or_default();
            let mut seam_edges: Vec<EdgeKey> = Vec::new();
            for lk in loops {
                let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                    continue;
                };
                let mut cur = entry;
                while let Some(fin) = self.fins.get(cur) {
                    let ek = fin.edge;
                    let next = fin.next;
                    let is_line = self
                        .edges
                        .get(ek)
                        .and_then(|e| e.curve)
                        .and_then(|(ck, _)| self.curves.get(ck))
                        .map(|c| matches!(c, Curve3::Line(_)))
                        .unwrap_or(false);
                    if is_line
                        && !seam_edges.contains(&ek)
                        && self
                            .edges
                            .get(ek)
                            .map(|e| {
                                e.radial.len() == 2
                                    && e.radial
                                        .iter()
                                        .all(|&fk| self.fins.get(fk).map(|f| f.owner) == Some(lk))
                            })
                            .unwrap_or(false)
                    {
                        seam_edges.push(ek);
                    }
                    cur = next;
                    if cur == entry {
                        break;
                    }
                }
            }
            for ek in seam_edges {
                if let Some(&fk) = self.edges.get(ek).and_then(|e| e.radial.first()) {
                    // Best effort: a seam that fails the bridge
                    // preconditions simply stays (the pre-dissolve
                    // behavior).
                    let _ = self.kemr(fk);
                }
            }
        }
        // 3. Curve 2 as two exact rational arcs between the crossings.
        let ta =
            ang_on(c2, xs[0]).ok_or(TopoError::Precondition("crossing pair: non-conic curve 2"))?;
        let tb =
            ang_on(c2, xs[1]).ok_or(TopoError::Precondition("crossing pair: non-conic curve 2"))?;
        let mk_arc =
            |start: f64, sweep: f64| -> Result<keel_geom::nurbs_curve::NurbsCurve, TopoError> {
                let bad = |_| TopoError::Precondition("crossing pair: arc construction");
                match c2 {
                    Curve3::Circle(ci) => {
                        let xr = ci.x_axis * start.cos() + ci.y_axis * start.sin();
                        let yr = ci.x_axis * (-start.sin()) + ci.y_axis * start.cos();
                        keel_geom::nurbs_curve::NurbsCurve::circular_arc(
                            ci.center, xr, yr, ci.radius, sweep,
                        )
                        .map_err(bad)
                    }
                    Curve3::Ellipse(el) => keel_geom::nurbs_curve::NurbsCurve::elliptic_arc(
                        el.center, el.x_axis, el.y_axis, el.a, el.b, start, sweep,
                    )
                    .map_err(bad),
                    _ => Err(TopoError::Precondition("crossing pair: non-conic curve 2")),
                }
            };
        let s_ab = (tb - ta).rem_euclid(tau);
        let mut c2_edges: Vec<(EdgeKey, f64)> = Vec::new();
        for (start, sweep, va, vb) in [
            (ta, s_ab, xverts[0], xverts[1]),
            (tb, tau - s_ab, xverts[1], xverts[0]),
        ] {
            if sweep < 1e-9 {
                return Err(TopoError::Precondition("crossing pair: degenerate arc"));
            }
            let arc = mk_arc(start, sweep)?;
            let (d0, d1) = arc.domain();
            let mid = arc.point(0.5 * (d0 + d1));
            // DECLARATION-INDEPENDENT hosting (the circularity fix,
            // Addendum 219): the two bands partition the lateral by z
            // versus c1, which is a GRAPH over azimuth on its own
            // lateral (one z per azimuth): the band holding the higher
            // rim hosts arcs above the graph. Falls back to the generic
            // containment when the band/rim structure is absent.
            let host = self
                .crossing_band_host(face, &rep1.faces, c1, mid)
                .or_else(|| crate::boolean::curved_face_containing(self, mid, tol.max(1e-7)))
                .ok_or(TopoError::Precondition("crossing pair: unlocated arc host"))?;
            let e = self.imprint_open_arc_between(host, &Curve3::Nurbs(arc), va, vb, tol)?;
            // The edge's CARRIER is the conic itself with its recorded
            // sweep (the bounded NURBS arc served the pcurve fit): the
            // Green boundary integral and the wireframe samplers read
            // conic + arc_sweep exactly, where an opaque NURBS chords.
            let ckey = self.add_curve(c2.clone());
            if let Some(ed) = self.edges.get_mut(e) {
                ed.curve = Some((ckey, true));
            }
            self.set_edge_arc_sweep(e, sweep);
            out_edges.push(e);
            c2_edges.push((e, start + 0.5 * sweep));
        }
        // Step 5 (e1-half consistency), AFTER both splits: each e1 edge
        // belongs to exactly ONE bowtie (the face whose loop also holds
        // a c2 arc); its half must lie on the SAME azimuth side of the
        // crossings as that c2 arc's midpoint. The uniform +pi
        // declarations from the wrap split are wrong for one bowtie in
        // the DEGENERATE case (the wrap split landing exactly on the
        // crossings), and assignment is only decidable from the final
        // loop structure.
        if let Some(keel_geom::surface::Surface3::Cylinder(cyl)) = self.face_surface3(face) {
            let az = |p: Vec3| -> f64 {
                let w = p - cyl.frame.origin;
                let w = w - cyl.frame.z * w.dot(cyl.frame.z);
                w.dot(cyl.frame.y).atan2(w.dot(cyl.frame.x))
            };
            let in_ccw = |a1: f64, a2: f64, x: f64| -> bool {
                (x - a1).rem_euclid(tau) < (a2 - a1).rem_euclid(tau)
            };
            let (a1, a2) = (az(xs[0]), az(xs[1]));
            for &(c2e, c2_mid_t) in &c2_edges {
                let mid3 = match c2 {
                    Curve3::Circle(ci) => ci.point(c2_mid_t),
                    Curve3::Ellipse(el) => el.point(c2_mid_t),
                    _ => continue,
                };
                let want = in_ccw(a1, a2, az(mid3));
                // The BOWTIE loop(s) holding this c2 edge: loops whose
                // edges are exclusively conic carriers (c1/c2). The
                // band-rest loop also holds the c2 edge but carries
                // rim/seam-line edges, excluding it: its e1 edge
                // belongs to the OTHER bowtie.
                for rf in self
                    .edges
                    .get(c2e)
                    .map(|e| e.radial.clone())
                    .unwrap_or_default()
                {
                    let Some(lk) = self.fins.get(rf).map(|f| f.owner) else {
                        continue;
                    };
                    // A BAND face is conic-only too once the seam is
                    // dissolved (kemr leaves its outer loop pure c1/c2),
                    // and its e1 half legitimately lies on the OPPOSITE
                    // azimuth side of its c2 arc: only the ringless
                    // child (the bowtie) obeys the same-side rule.
                    let has_ring = self
                        .loops
                        .get(lk)
                        .and_then(|l| self.faces.get(l.face))
                        .map(|f| f.loops.len() > 1)
                        .unwrap_or(true);
                    if has_ring {
                        continue;
                    }
                    let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                        continue;
                    };
                    // Pass 1: pure-conic loop test.
                    let mut conic_only = true;
                    let mut cur2 = entry;
                    while let Some(fin) = self.fins.get(cur2) {
                        let on_conic = self
                            .edges
                            .get(fin.edge)
                            .and_then(|e| e.curve)
                            .and_then(|(ck, _)| self.curves.get(ck))
                            .map(|cv| same_conic(cv, c1) || same_conic(cv, c2))
                            .unwrap_or(false);
                        if !on_conic {
                            conic_only = false;
                            break;
                        }
                        cur2 = fin.next;
                        if cur2 == entry {
                            break;
                        }
                    }
                    if std::env::var("KEEL_STEINMETZ_DEBUG").is_ok() {
                        eprintln!(
                            "  step5: c2e {c2e:?} loop {lk:?} conic_only {conic_only} want {want}"
                        );
                    }
                    if !conic_only {
                        continue;
                    }
                    // Pass 2: fix this bowtie loop's e1 edges to `want`
                    // (collect first: the walk borrows immutably).
                    let mut fixes: Vec<(EdgeKey, f64)> = Vec::new();
                    let mut cur2 = entry;
                    while let Some(fin) = self.fins.get(cur2) {
                        let ek = fin.edge;
                        let is_e1 = self
                            .edges
                            .get(ek)
                            .and_then(|e| e.curve)
                            .and_then(|(ck, _)| self.curves.get(ck))
                            .map(|cv| same_conic(cv, c1))
                            .unwrap_or(false);
                        if is_e1
                            && let Some(ed) = self.edges.get(ek)
                            && let Some(s_cur) = ed.arc_sweep
                            && let Some(p0) = self.vertices.get(ed.bounds.0).map(|v| v.point)
                            && let Some(t0) = ang_on(c1, p0)
                        {
                            let mid_of = |sw: f64| -> Vec3 {
                                let t = t0 + sw * 0.5;
                                match c1 {
                                    Curve3::Circle(ci) => ci.point(t),
                                    Curve3::Ellipse(el) => el.point(t),
                                    _ => p0,
                                }
                            };
                            if std::env::var("KEEL_STEINMETZ_DEBUG").is_ok() {
                                let alt = -(tau - s_cur.abs()) * s_cur.signum();
                                eprintln!(
                                    "  step5: e1 {ek:?} t0 {t0:.3} s {s_cur:.3} cur {} alt {} want {want}",
                                    in_ccw(a1, a2, az(mid_of(s_cur))),
                                    in_ccw(a1, a2, az(mid_of(alt))),
                                );
                            }
                            // Only a HALF declaration (|s| = pi) is
                            // ambiguous (both halves share endpoints, the
                            // wrap split picks one blindly). A sweep that
                            // came out of an actual split (quarter arcs
                            // etc.) IS the edge's true geometry: flipping
                            // it to the complement corrupts arc identity
                            // (task 29: the stitch glue pairs edges by
                            // declared midpoints).
                            let ambiguous = (s_cur.abs() - core::f64::consts::PI).abs() < 1e-9;
                            if ambiguous && in_ccw(a1, a2, az(mid_of(s_cur))) != want {
                                let alt = -s_cur;
                                if in_ccw(a1, a2, az(mid_of(alt))) == want {
                                    fixes.push((ek, alt));
                                }
                            }
                        }
                        cur2 = fin.next;
                        if cur2 == entry {
                            break;
                        }
                    }
                    for (ek, alt) in fixes {
                        self.set_edge_arc_sweep(ek, alt);
                    }
                }
            }
        }
        if std::env::var("KEEL_STEINMETZ_DEBUG").is_ok() {
            for (fk, f) in self.faces.iter() {
                for &lk in &f.loops {
                    let mut edges = Vec::new();
                    if let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) {
                        let mut cur = entry;
                        while let Some(fin) = self.fins.get(cur) {
                            let mid = self.edges.get(fin.edge).and_then(|e| {
                                let a = self.vertices.get(e.bounds.0)?.point;
                                let b = self.vertices.get(e.bounds.1)?.point;
                                Some((a + b) * 0.5)
                            });
                            edges.push((fin.edge, mid));
                            cur = fin.next;
                            if cur == entry {
                                break;
                            }
                        }
                    }
                    eprintln!("  xpair face {fk:?} loop {lk:?}: {edges:?}");
                }
            }
        }
        self.debug_validate();
        Ok(out_edges)
    }

    /// Which of the two crossing-pair BAND faces hosts a point: the
    /// bands partition their lateral by axial height versus the c1
    /// seam curve, which is a GRAPH over azimuth there (one z per
    /// azimuth); each band is identified by the rim it kept. Pure
    /// geometry: no dependence on the declared arc halves (the
    /// Addendum-219 circularity). `None` when the structure is absent
    /// (no rims, or c1's z at the azimuth cannot be solved).
    fn crossing_band_host(
        &self,
        face: FaceKey,
        bands: &[FaceKey],
        c1: &Curve3,
        p: Vec3,
    ) -> Option<FaceKey> {
        let cyl = match self.face_surface3(face) {
            Some(keel_geom::surface::Surface3::Cylinder(c)) => c,
            _ => return None,
        };
        let (o, ez) = (cyl.frame.origin, cyl.frame.z);
        let az = |q: Vec3| -> f64 {
            let w = q - o;
            let w = w - ez * w.dot(ez);
            w.dot(cyl.frame.y).atan2(w.dot(cyl.frame.x))
        };
        let eval = |t: f64| -> Option<Vec3> {
            match c1 {
                Curve3::Circle(ci) => Some(ci.point(t)),
                Curve3::Ellipse(el) => Some(el.point(t)),
                _ => None,
            }
        };
        // Solve c1's parameter whose azimuth matches p's (the curve is
        // a monotone graph over azimuth on its own lateral): coarse
        // scan + bisection on the wrapped angular difference.
        let target = az(p);
        let diff = |t: f64| -> f64 {
            let d = az(eval(t).unwrap_or(p)) - target;
            (d + core::f64::consts::PI).rem_euclid(core::f64::consts::TAU) - core::f64::consts::PI
        };
        let tau = core::f64::consts::TAU;
        let n = 64usize;
        let mut bracket = None;
        let mut prev_t = 0.0f64;
        let mut prev_d = diff(0.0);
        for i in 1..=n {
            let t = tau * i as f64 / n as f64;
            let d = diff(t);
            if prev_d == 0.0 || (prev_d < 0.0) != (d < 0.0) && (d - prev_d).abs() < 1.0 {
                bracket = Some((prev_t, t));
                break;
            }
            prev_t = t;
            prev_d = d;
        }
        let (mut lo, mut hi) = bracket?;
        for _ in 0..60 {
            let m = 0.5 * (lo + hi);
            if (diff(lo) < 0.0) != (diff(m) < 0.0) {
                hi = m;
            } else {
                lo = m;
            }
        }
        let z_curve = (eval(0.5 * (lo + hi))? - o).dot(ez);
        let z_p = (p - o).dot(ez);
        let above = z_p > z_curve;
        // The band keeping the HIGHER rim is the above-band.
        let mut best: Option<(f64, FaceKey)> = None;
        for &b in bands {
            for lk in self
                .faces
                .get(b)
                .map(|f| f.loops.clone())
                .unwrap_or_default()
            {
                let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                    continue;
                };
                let mut cur = entry;
                while let Some(fin) = self.fins.get(cur) {
                    if self.edges.get(fin.edge).map(|e| e.is_closed()) == Some(true)
                        && let Some((ck, _)) = self.edges.get(fin.edge).and_then(|e| e.curve)
                        && let Some(Curve3::Circle(ci)) = self.curves.get(ck)
                    {
                        let zr = (ci.center - o).dot(ez);
                        if best.is_none_or(|(bz, _)| if above { zr > bz } else { zr < bz }) {
                            best = Some((zr, b));
                        }
                    }
                    cur = fin.next;
                    if cur == entry {
                        break;
                    }
                }
            }
        }
        best.map(|(_, b)| b)
    }

    /// Imprint an OPEN on-surface curve between two EXISTING boundary
    /// vertices of `face` (both already on its outer loop): split the
    /// face between the fins ending at the two vertices, attach the
    /// curve and pcurves. The between-vertices variant of
    /// `imprint_open_curve` (which splits boundary EDGES at the
    /// endpoints instead).
    pub(crate) fn imprint_open_arc_between(
        &mut self,
        face: FaceKey,
        curve: &Curve3,
        va: crate::entity::VertexKey,
        vb: crate::entity::VertexKey,
        tol: f64,
    ) -> Result<crate::entity::EdgeKey, TopoError> {
        let surf = self.face_analytic_surface(face)?;
        let (pcurve, _) = self.curve_pcurve_on(face, curve, &surf, tol)?;
        // The loop holding both vertices.
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .ok_or(TopoError::StaleKey)?;
        let lp = loops
            .into_iter()
            .find(|&lk| {
                self.fin_ending_at_vertex(lk, va).is_ok()
                    && self.fin_ending_at_vertex(lk, vb).is_ok()
            })
            .ok_or(TopoError::Precondition(
                "open arc: vertices not on one loop of the face",
            ))?;
        let fin_a = self.fin_ending_at_vertex(lp, va)?;
        let fin_b = self.fin_ending_at_vertex(lp, vb)?;
        let split = self.split_face(fin_a, fin_b, None)?;
        let new_edge = split.edge;
        // Ring reassignment (task 29): split_face leaves inner rings with
        // the surviving face. When an open arc cuts a bowtie out of a
        // periodic band, only ONE child's outer loop still wraps the
        // lateral azimuthally, and a full rim ring can only live inside
        // that wrapping child: move the rings if they sit on the
        // non-wrapping side.
        if let keel_geom::surface::Surface3::Cylinder(cyl) = &surf {
            let arc_mid = match curve {
                Curve3::Nurbs(n) => {
                    let (d0, d1) = n.domain();
                    Some((new_edge, n.point(0.5 * (d0 + d1))))
                }
                _ => None,
            };
            let owner_of = |s: &Self, fk: crate::entity::FinKey| s.fins.get(fk).map(|f| f.owner);
            let radial = self
                .edges
                .get(new_edge)
                .map(|e| e.radial.clone())
                .unwrap_or_default();
            let mut lp_old = None;
            let mut lp_new = None;
            for fk in radial {
                let Some(lk) = owner_of(self, fk) else {
                    continue;
                };
                match self.loops.get(lk).map(|l| l.face) {
                    Some(f) if f == split.face_old => lp_old = Some(lk),
                    Some(f) if f == split.face_new => lp_new = Some(lk),
                    _ => {}
                }
            }
            if std::env::var("KEEL_STEINMETZ_DEBUG").is_ok() {
                eprintln!(
                    "  ringfix: lp_old {lp_old:?} lp_new {lp_new:?} wraps_old {:?} wraps_new {:?}",
                    lp_old.map(|l| self.loop_wraps_azimuth(l, cyl, arc_mid)),
                    lp_new.map(|l| self.loop_wraps_azimuth(l, cyl, arc_mid)),
                );
            }
            if let (Some(lo), Some(ln)) = (lp_old, lp_new)
                && !self.loop_wraps_azimuth(lo, cyl, arc_mid)
                && self.loop_wraps_azimuth(ln, cyl, arc_mid)
            {
                let rings: Vec<crate::entity::LoopKey> = self
                    .faces
                    .get(split.face_old)
                    .map(|f| f.loops.iter().copied().filter(|&lk| lk != lo).collect())
                    .unwrap_or_default();
                for rk in rings {
                    if let Some(f) = self.faces.get_mut(split.face_old) {
                        f.loops.retain(|&lk| lk != rk);
                    }
                    if let Some(f) = self.faces.get_mut(split.face_new) {
                        f.loops.push(rk);
                    }
                    if let Some(l) = self.loops.get_mut(rk) {
                        l.face = split.face_new;
                        // Moved loops ride as rings of the band child.
                        l.kind = crate::entity::LoopKind::Inner;
                    }
                }
                // Outer/inner is conventional on a periodic band; after
                // the move each child's remaining split loop is its
                // outer.
                if let Some(l) = self.loops.get_mut(lo) {
                    l.kind = crate::entity::LoopKind::Outer;
                }
                if let Some(l) = self.loops.get_mut(ln) {
                    l.kind = crate::entity::LoopKind::Outer;
                }
                if std::env::var("KEEL_STEINMETZ_DEBUG").is_ok() {
                    for fk in [split.face_old, split.face_new] {
                        let kinds: Vec<_> = self
                            .faces
                            .get(fk)
                            .map(|f| {
                                f.loops
                                    .iter()
                                    .map(|&lk| (lk, self.loops.get(lk).map(|l| l.kind)))
                                    .collect()
                            })
                            .unwrap_or_default();
                        eprintln!("  ringfix moved: face {fk:?} loops {kinds:?}");
                    }
                }
            }
        }
        let ckey = self.add_curve(curve.clone());
        if let Some(e) = self.edges.get_mut(new_edge) {
            e.curve = Some((ckey, true));
        }
        let pkey = self.add_curve(Curve3::Nurbs(pcurve));
        let radial = self
            .edges
            .get(new_edge)
            .map(|e| e.radial.clone())
            .unwrap_or_default();
        for fk in radial {
            if let Some(f) = self.fins.get_mut(fk) {
                f.pcurve = Some((pkey, true));
            }
        }
        if let Some((sk, sense)) = self.faces.get(face).and_then(|f| f.surface)
            && let Some(nf) = self.faces.get_mut(split.face_new)
        {
            nf.surface = Some((sk, sense));
        }
        self.debug_validate();
        Ok(new_edge)
    }

    /// Does loop `lk` wrap the cylinder's full azimuth? Accumulates the
    /// wrapped azimuth delta over each fin's start / declared-arc-mid /
    /// end samples (the declared mid keeps half arcs unambiguous) plus
    /// the closing delta: a wrapping loop sums to ±tau, a patch loop to
    /// zero.
    /// `mid_override`: the geometric arc midpoint for an edge whose
    /// conic carrier is not yet installed (the just-split open arc).
    fn loop_wraps_azimuth(
        &self,
        lk: crate::entity::LoopKey,
        cyl: &keel_geom::surface::Cylinder3,
        mid_override: Option<(crate::entity::EdgeKey, Vec3)>,
    ) -> bool {
        let tau = core::f64::consts::TAU;
        let az = |p: Vec3| -> f64 {
            let w = p - cyl.frame.origin;
            let w = w - cyl.frame.z * w.dot(cyl.frame.z);
            w.dot(cyl.frame.y).atan2(w.dot(cyl.frame.x))
        };
        let wrap = |d: f64| {
            let mut d = d;
            while d <= -core::f64::consts::PI {
                d += tau;
            }
            while d > core::f64::consts::PI {
                d -= tau;
            }
            d
        };
        let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
            return false;
        };
        let mut total = 0.0;
        let mut first: Option<f64> = None;
        let mut prev: Option<f64> = None;
        let mut cur = entry;
        while let Some(fin) = self.fins.get(cur) {
            let mut pts: Vec<Vec3> = Vec::new();
            if let Some(e) = self.edges.get(fin.edge) {
                let p0 = self.vertices.get(e.bounds.0).map(|v| v.point);
                let p1 = self.vertices.get(e.bounds.1).map(|v| v.point);
                if let (Some(p0), Some(p1)) = (p0, p1) {
                    let overridden = mid_override.and_then(|(mk, m)| (mk == fin.edge).then_some(m));
                    let mid = overridden.or_else(|| {
                        e.curve
                            .and_then(|(ck, _)| self.curves.get(ck))
                            .and_then(|cv| {
                                let (a0, pt): (f64, Vec3) = match cv {
                                    Curve3::Circle(c) => {
                                        let ang = (p0 - c.center)
                                            .dot(c.y_axis)
                                            .atan2((p0 - c.center).dot(c.x_axis));
                                        let s = e.arc_sweep.unwrap_or_else(|| {
                                            let a1 = (p1 - c.center)
                                                .dot(c.y_axis)
                                                .atan2((p1 - c.center).dot(c.x_axis));
                                            wrap(a1 - ang)
                                        });
                                        (ang + 0.5 * s, c.point(ang + 0.5 * s))
                                    }
                                    Curve3::Ellipse(el) => {
                                        let w0 = p0 - el.center;
                                        let ang = (w0.dot(el.y_axis) / el.b)
                                            .atan2(w0.dot(el.x_axis) / el.a);
                                        let s = e.arc_sweep.unwrap_or_else(|| {
                                            let w1 = p1 - el.center;
                                            let a1 = (w1.dot(el.y_axis) / el.b)
                                                .atan2(w1.dot(el.x_axis) / el.a);
                                            wrap(a1 - ang)
                                        });
                                        (ang + 0.5 * s, el.point(ang + 0.5 * s))
                                    }
                                    _ => return None,
                                };
                                let _ = a0;
                                Some(pt)
                            })
                    });
                    if fin.forward {
                        pts.push(p0);
                        if let Some(m) = mid {
                            pts.push(m);
                        }
                        pts.push(p1);
                    } else {
                        pts.push(p1);
                        if let Some(m) = mid {
                            pts.push(m);
                        }
                        pts.push(p0);
                    }
                }
            }
            for p in pts {
                let a = az(p);
                if let Some(pa) = prev {
                    total += wrap(a - pa);
                } else {
                    first = Some(a);
                }
                prev = Some(a);
            }
            cur = fin.next;
            if cur == entry {
                break;
            }
        }
        if let (Some(f), Some(p)) = (first, prev) {
            total += wrap(f - p);
        }
        total.abs() > core::f64::consts::PI
    }

    /// All fins of loop `lp` whose end vertex is `v` (in loop order).
    fn loop_fins_ending_at_vertex(
        &self,
        lp: crate::entity::LoopKey,
        v: crate::entity::VertexKey,
    ) -> Vec<FinKey> {
        let mut out = Vec::new();
        let Some(entry) = self.loops.get(lp).and_then(|l| l.fin) else {
            return out;
        };
        let mut cur = entry;
        loop {
            if self.fin_end_vertex(cur) == Some(v) {
                out.push(cur);
            }
            let Some(next) = self.fins.get(cur).map(|f| f.next) else {
                break;
            };
            cur = next;
            if cur == entry {
                break;
            }
        }
        out
    }

    /// Find where the plane (`pt`, unit normal `n`) of a closed curve
    /// crosses one of `face`'s boundary LINE edges, strictly interior to
    /// the edge. Returns (edge, crossing point).
    fn find_planar_seam_crossing(
        &self,
        face: FaceKey,
        pt: Vec3,
        n: Vec3,
        tol: f64,
    ) -> Result<(crate::entity::EdgeKey, Vec3), TopoError> {
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .unwrap_or_default();
        for lk in loops {
            let Some(entry) = self.loops.get(lk).and_then(|l| l.fin) else {
                continue;
            };
            let mut cur = entry;
            loop {
                let edge = self.fins.get(cur).map(|f| f.edge);
                if let Some(ek) = edge
                    && let Some(e) = self.edges.get(ek)
                {
                    let ecurve = e.curve.and_then(|(ck, _)| self.curves.get(ck)).cloned();
                    let (a, b) = (
                        self.vertices.get(e.bounds.0).map(|v| v.point),
                        self.vertices.get(e.bounds.1).map(|v| v.point),
                    );
                    // Only split slit edges where splitting yields a vertex
                    // with all fins in ONE loop (so the downstream 2-fin
                    // search succeeds). Valid slits are: (a) radial-1 (free
                    // boundary), or (b) radial-2+ where every fin shares one
                    // owner loop (the cylinder self-seam). Arc edges from
                    // prior crossings are radial-2 across TWO different loops
                    // -- splitting them yields 1 fin per loop, and the
                    // 2-fin search fails.
                    let is_slit = match e.radial.as_slice() {
                        [] => false,
                        [_] => true,
                        [f0, ..] => {
                            let lp0 = self.fins.get(*f0).map(|f| f.owner);
                            e.radial.iter().all(|&fk| self.fins.get(fk).map(|f| f.owner) == lp0)
                        }
                    };
                    if is_slit
                        && matches!(ecurve, Some(Curve3::Line(_)) | None)
                        && let (Some(a), Some(b)) = (a, b)
                    {
                        let denom = (b - a).dot(n);
                        if denom.abs() > 1e-12 {
                            let t = (pt - a).dot(n) / denom;
                            if t > 1e-6 && t < 1.0 - 1e-6 {
                                let cross = a + (b - a) * t;
                                return Ok((ek, cross));
                            }
                        }
                    }
                    // CIRCLE seam edge (a sphere's meridian): same slit guard.
                    if is_slit && let Some(Curve3::Circle(ci)) = ecurve {
                        let ca = ci.x_axis.dot(n) * ci.radius;
                        let cb = ci.y_axis.dot(n) * ci.radius;
                        let cc = (pt - ci.center).dot(n);
                        let rr = ca.hypot(cb);
                        if rr > 1e-12 && cc.abs() < rr {
                            let tau = core::f64::consts::TAU;
                            let phi = cb.atan2(ca);
                            let dc = (cc / rr).clamp(-1.0, 1.0).acos();
                            let ang = |p: Vec3| {
                                let w = p - ci.center;
                                w.dot(ci.y_axis).atan2(w.dot(ci.x_axis))
                            };
                            let samples = self.fin_curve_samples(cur, 16).unwrap_or_default();
                            if samples.len() >= 2 {
                                let mut th: Vec<f64> = samples.iter().map(|p| ang(*p)).collect();
                                for i in 1..th.len() {
                                    while th[i] - th[i - 1] > core::f64::consts::PI {
                                        th[i] -= tau;
                                    }
                                    while th[i - 1] - th[i] > core::f64::consts::PI {
                                        th[i] += tau;
                                    }
                                }
                                let lo = th.iter().cloned().fold(f64::INFINITY, f64::min);
                                let hi = th.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                                for cand in [phi + dc, phi - dc] {
                                    let mut t = cand;
                                    while t < lo {
                                        t += tau;
                                    }
                                    while t > hi {
                                        t -= tau;
                                    }
                                    if t > lo + 1e-6 && t < hi - 1e-6 {
                                        return Ok((ek, ci.point(t)));
                                    }
                                }
                            }
                        }
                    }
                }
                cur = self
                    .fins
                    .get(cur)
                    .map(|f| f.next)
                    .ok_or(TopoError::StaleKey)?;
                if cur == entry {
                    break;
                }
            }
        }
        let _ = tol;
        Err(TopoError::Precondition(
            "crossing imprint: no seam crossing",
        ))
    }

    // ---- helpers ---------------------------------------------------------

    /// Pcurve + 3D endpoints for an open curve.
    fn open_curve_pcurve_on(
        &self,
        _face: FaceKey,
        curve: &Curve3,
        surf: &keel_geom::surface::Surface3,
        tol: f64,
    ) -> Result<(keel_geom::nurbs_curve::NurbsCurve, Vec3, Vec3), TopoError> {
        let sample = |t: f64| -> Vec3 {
            match curve {
                Curve3::Line(l) => l.point(t),
                Curve3::Circle(c) => c.point(core::f64::consts::TAU * t),
                Curve3::Ellipse(e) => e.point(core::f64::consts::TAU * t),
                Curve3::Nurbs(n) => {
                    let (a, b) = n.domain();
                    n.point(a + t * (b - a))
                }
            }
        };
        // For an open imprint the curve is provided pre-bounded: t in
        // [0,1] maps to the segment. Verify on-surface.
        for k in 0..=12 {
            let p = sample(k as f64 / 12.0);
            let pr = surf
                .project(p)
                .map_err(|_| TopoError::Precondition("imprint_open: projection failed"))?;
            if pr.distance > tol {
                return Err(TopoError::Precondition(
                    "imprint_open: curve not on face surface",
                ));
            }
        }
        let fit = keel_geom::fit::pcurve_on_analytic(curve, surf, 64, tol.max(1e-7))
            .map_err(|_| TopoError::Precondition("imprint_open: pcurve fit failed"))?;
        Ok((fit.curve, sample(0.0), sample(1.0)))
    }

    /// The outer-loop edge whose curve passes within tol of `p` (and p
    /// is between its endpoints). Returns the edge key.
    fn boundary_edge_containing(
        &self,
        lp: crate::entity::LoopKey,
        p: Vec3,
        tol: f64,
    ) -> Result<crate::entity::EdgeKey, TopoError> {
        let entry = self
            .loops
            .get(lp)
            .and_then(|l| l.fin)
            .ok_or(TopoError::Precondition("no boundary"))?;
        let mut cur = entry;
        loop {
            let edge = self
                .fins
                .get(cur)
                .map(|f| f.edge)
                .ok_or(TopoError::StaleKey)?;
            if let Some(e) = self.edges.get(edge) {
                let p0 = self.vertices.get(e.bounds.0).map(|v| v.point);
                let p1 = self.vertices.get(e.bounds.1).map(|v| v.point);
                if let (Some(a), Some(b)) = (p0, p1) {
                    // Distance from p to the segment [a, b].
                    let ab = b - a;
                    let len2 = ab.dot(ab);
                    let t = if len2 > 0.0 {
                        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let foot = a + ab * t;
                    if (foot - p).norm() <= tol && t > 1e-9 && t < 1.0 - 1e-9 {
                        return Ok(edge);
                    }
                }
            }
            cur = self
                .fins
                .get(cur)
                .map(|f| f.next)
                .ok_or(TopoError::StaleKey)?;
            if cur == entry {
                return Err(TopoError::Precondition(
                    "imprint_open: endpoint not on any boundary edge interior",
                ));
            }
        }
    }

    pub(crate) fn face_analytic_surface(
        &self,
        face: FaceKey,
    ) -> Result<keel_geom::surface::Surface3, TopoError> {
        let (sk, _) = self
            .faces
            .get(face)
            .and_then(|f| f.surface)
            .ok_or(TopoError::Precondition("imprint: face has no surface"))?;
        match self.surfaces.get(sk) {
            Some(SurfaceGeom::Analytic(a)) => Ok(a.clone()),
            _ => Err(TopoError::Precondition("imprint: non-analytic face (M5b)")),
        }
    }

    /// Verify `curve` lies on `face`'s surface (analytic OR NURBS) within
    /// tol, compute its pcurve, and return (pcurve, a seam point on the
    /// curve). The NURBS path projects samples via `project_point_surface`
    /// and fits a pcurve through the (u, v) parameters (M7b).
    pub(crate) fn curve_pcurve_on_any(
        &self,
        face: FaceKey,
        curve: &Curve3,
        tol: f64,
    ) -> Result<(keel_geom::nurbs_curve::NurbsCurve, Vec3), TopoError> {
        let (sk, _) = self
            .faces
            .get(face)
            .and_then(|f| f.surface)
            .ok_or(TopoError::Precondition("imprint: face has no surface"))?;
        match self.surfaces.get(sk) {
            Some(SurfaceGeom::Analytic(a)) => {
                let a = a.clone();
                self.curve_pcurve_on(face, curve, &a, tol)
            }
            Some(SurfaceGeom::Nurbs(n)) => {
                let n = n.clone();
                let sample = |t: f64| -> Vec3 {
                    match curve {
                        Curve3::Line(l) => l.point(t),
                        Curve3::Circle(c) => c.point(core::f64::consts::TAU * t),
                        Curve3::Ellipse(e) => e.point(core::f64::consts::TAU * t),
                        Curve3::Nurbs(nc) => {
                            let (a, b) = nc.domain();
                            nc.point(a + t * (b - a))
                        }
                    }
                };
                let ptol = tol.max(1e-7);
                let ((u0, u1), _) = n.domain();
                let uperiod = u1 - u0;
                // Project a modest number of samples (project_point_surface
                // is heavy: it re-decomposes Bezier patches each call), and
                // UNWRAP the periodic u so the fit sees a continuous curve
                // instead of a 2pi seam jump (which makes fit_cubic
                // escalate control points without bound).
                const N: usize = 24;
                let mut uvpts: Vec<Vec3> = Vec::new();
                let mut prev_u: Option<f64> = None;
                for k in 0..=N {
                    let p = sample(k as f64 / N as f64);
                    // Fast local inversion: the SSI curve is on the
                    // surface, so a grid-seeded Newton suffices (the
                    // certified global projector is ~100x slower).
                    let pr = keel_geom::project::project_point_surface_fast(&n, p);
                    if pr.distance > ptol * 100.0 {
                        return Err(TopoError::Precondition(
                            "nurbs imprint: curve not on face surface",
                        ));
                    }
                    let mut u = pr.u;
                    if let Some(pu) = prev_u
                        && uperiod > 0.0
                    {
                        while u - pu > 0.5 * uperiod {
                            u -= uperiod;
                        }
                        while pu - u > 0.5 * uperiod {
                            u += uperiod;
                        }
                    }
                    prev_u = Some(u);
                    uvpts.push(Vec3::new(u, pr.v, 0.0));
                }
                let fit = keel_geom::fit::fit_cubic(&uvpts, ptol.max(1e-4))
                    .map_err(|_| TopoError::Precondition("nurbs imprint: pcurve fit failed"))?;
                Ok((fit.curve, sample(0.0)))
            }
            None => Err(TopoError::StaleKey),
        }
    }

    /// Verify the curve lies on the surface within tol, compute its
    /// pcurve, and return (pcurve, a representative seam point on the
    /// curve in 3D).
    fn curve_pcurve_on(
        &self,
        _face: FaceKey,
        curve: &Curve3,
        surf: &keel_geom::surface::Surface3,
        tol: f64,
    ) -> Result<(keel_geom::nurbs_curve::NurbsCurve, Vec3), TopoError> {
        // Sample-check on-surface.
        let sample = |t: f64| -> Vec3 {
            match curve {
                Curve3::Line(l) => l.point(t),
                Curve3::Circle(c) => c.point(core::f64::consts::TAU * t),
                Curve3::Ellipse(e) => e.point(core::f64::consts::TAU * t),
                Curve3::Nurbs(n) => {
                    let (a, b) = n.domain();
                    n.point(a + t * (b - a))
                }
            }
        };
        for k in 0..=12 {
            let p = sample(k as f64 / 12.0);
            let pr = surf
                .project(p)
                .map_err(|_| TopoError::Precondition("imprint: projection failed"))?;
            if pr.distance > tol {
                return Err(TopoError::Precondition(
                    "imprint: curve not on face surface",
                ));
            }
        }
        // EXACT analytic pcurves (OPT-M3/M4): the general fit below
        // escalates a cubic against corners (polylines) or constant
        // curvature (circles) at 1e-7, costing tens of milliseconds
        // per imprint for results these closed forms give exactly.
        //
        // Circle on its own PLANE: the UV image is the circle through
        // the projected center with the projected in-plane axes; the
        // exact rational-quadratic NURBS circle represents it at
        // machine precision (the 12-sample on-surface check above has
        // already certified coplanarity).
        if let (Curve3::Circle(ci), keel_geom::surface::Surface3::Plane(pl)) = (curve, surf) {
            let o = pl.frame.origin;
            let uv = |p: Vec3| {
                let w = p - o;
                Vec3::new(w.dot(pl.frame.x), w.dot(pl.frame.y), 0.0)
            };
            let xa = Vec3::new(ci.x_axis.dot(pl.frame.x), ci.x_axis.dot(pl.frame.y), 0.0);
            let ya = Vec3::new(ci.y_axis.dot(pl.frame.x), ci.y_axis.dot(pl.frame.y), 0.0);
            if let Ok(puv) = keel_geom::nurbs_curve::NurbsCurve::circular_arc(
                uv(ci.center),
                xa,
                ya,
                ci.radius,
                core::f64::consts::TAU,
            ) {
                return Ok((puv, sample(0.0)));
            }
        }
        // COAXIAL circle on a CYLINDER lateral: the UV image is the
        // straight line v = height swept once around theta; exact as a
        // degree-1 segment (orientation from the circle normal against
        // the cylinder axis).
        // (Cones share the parameterization: u = angle, v = height, so a
        // coaxial rim circle is the same straight pcurve.)
        if let (Curve3::Circle(ci), Some(z), Some(o)) = (
            curve,
            match surf {
                keel_geom::surface::Surface3::Cylinder(cy) => Some(cy.frame.z),
                keel_geom::surface::Surface3::Cone(co) => Some(co.frame.z),
                _ => None,
            },
            match surf {
                keel_geom::surface::Surface3::Cylinder(cy) => Some(cy.frame.origin),
                keel_geom::surface::Surface3::Cone(co) => Some(co.frame.origin),
                _ => None,
            },
        ) {
            let d = ci.center - o;
            let coaxial = ci.x_axis.cross(ci.y_axis).cross(z).norm() < 1e-9
                && (d - z * d.dot(z)).norm() < 1e-9;
            if coaxial && let Ok(pr0) = surf.project(sample(0.0)) {
                let h = pr0.v;
                let s = if ci.x_axis.cross(ci.y_axis).dot(z) >= 0.0 {
                    1.0
                } else {
                    -1.0
                };
                if let Ok(puv) = keel_geom::nurbs_curve::NurbsCurve::new(
                    1,
                    vec![0., 0., 1., 1.],
                    vec![
                        Vec3::new(pr0.u, h, 0.0),
                        Vec3::new(pr0.u + s * core::f64::consts::TAU, h, 0.0),
                    ],
                    None,
                ) {
                    return Ok((puv, sample(0.0)));
                }
            }
        }
        // Degree-1 polyline on a PLANE (OPT-M3): maps control-point-
        // for-control-point under the affine UV projection, with the
        // SAME knot vector: exact.
        if let (Curve3::Nurbs(n), keel_geom::surface::Surface3::Plane(pl)) = (curve, surf)
            && n.degree() == 1
            && !n.is_rational()
        {
            let o = pl.frame.origin;
            let uv_pts: Vec<Vec3> = n
                .control_points()
                .iter()
                .map(|p| {
                    let w = *p - o;
                    Vec3::new(w.dot(pl.frame.x), w.dot(pl.frame.y), 0.0)
                })
                .collect();
            if let Ok(puv) = keel_geom::nurbs_curve::NurbsCurve::new(
                1,
                n.knot_vector().knots().to_vec(),
                uv_pts,
                None,
            ) {
                return Ok((puv, sample(0.0)));
            }
        }
        let fit = keel_geom::fit::pcurve_on_analytic(curve, surf, 64, tol.max(1e-7))
            .map_err(|_| TopoError::Precondition("imprint: pcurve fit failed"))?;
        Ok((fit.curve, sample(0.0)))
    }

    pub(crate) fn fin_ending_at_vertex(
        &self,
        lp: crate::entity::LoopKey,
        v: crate::entity::VertexKey,
    ) -> Result<FinKey, TopoError> {
        let entry = self
            .loops
            .get(lp)
            .and_then(|l| l.fin)
            .ok_or(TopoError::Precondition("no fins"))?;
        let mut cur = entry;
        loop {
            if self.fin_end_vertex(cur) == Some(v) {
                return Ok(cur);
            }
            cur = self
                .fins
                .get(cur)
                .map(|f| f.next)
                .ok_or(TopoError::StaleKey)?;
            if cur == entry {
                return Err(TopoError::Precondition("no fin ends at vertex"));
            }
        }
    }

    /// Imprint an isoparametric GRID onto `face`: `n_u` constant-u lines
    /// and `n_v` constant-v lines, each becoming a real edge that
    /// subdivides the face. Returns a NEW body (the parent is untouched,
    /// mirroring `knit`/`explode`).
    ///
    /// MVP scope (PLANAR face): the surface's (u,v) parameters are the
    /// plane-frame coordinates, so the iso-lines are straight world
    /// segments spanning the face's parameter bounding box. Each line is
    /// a boundary-to-boundary chord imprinted by `imprint_planar_chord`
    /// (the open-curve surgery generalized to reuse-or-split each
    /// endpoint). To keep every imprint crossing-free (the chord split
    /// runs between two BOUNDARY fins and does not handle interior
    /// X-crossings), the lines are laid down in order: first all `n_u`
    /// mutually-parallel verticals (each splits a strip), then each
    /// horizontal is cut into per-strip SEGMENTS at the vertical
    /// positions, and every segment is routed to the sub-face that
    /// contains it. With `n_u = n_v = 1` a face splits into the four
    /// quadrant sub-faces.
    ///
    /// Non-planar faces (curved parameterization, periodic seams, inner
    /// rings) DECLINE: the iso-lines there are curved and may wrap the
    /// seam, which needs the crossing/wrap imprints, not this MVP.
    pub fn imprint_isoparams(
        &self,
        face: FaceKey,
        n_u: usize,
        n_v: usize,
    ) -> Result<Body, TopoError> {
        // MVP: planar faces only.
        let pl = match self.face_surface3(face) {
            Some(keel_geom::surface::Surface3::Plane(p)) => p,
            _ => {
                return Err(TopoError::Precondition(
                    "imprint_isoparams: MVP handles planar faces only",
                ));
            }
        };
        // A single simple outer loop (no inner rings): the parameter box
        // is well-defined and the open-curve endpoints land cleanly.
        let loops = self
            .faces
            .get(face)
            .map(|f| f.loops.clone())
            .ok_or(TopoError::StaleKey)?;
        if loops.len() != 1 {
            return Err(TopoError::Precondition(
                "imprint_isoparams: MVP needs a single-loop face",
            ));
        }
        if n_u == 0 && n_v == 0 {
            return Ok(self.clone());
        }
        let fr = &pl.frame;
        let to_uv = |q: Vec3| {
            let w = q - fr.origin;
            (w.dot(fr.x), w.dot(fr.y))
        };
        let to_world = |u: f64, v: f64| fr.origin + fr.x * u + fr.y * v;
        // Parameter bounding box from the outer-loop vertices.
        let pts = self.face_outer_loop_points(face);
        if pts.len() < 3 {
            return Err(TopoError::Precondition(
                "imprint_isoparams: degenerate face loop",
            ));
        }
        let (mut umin, mut umax, mut vmin, mut vmax) = (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        );
        for p in &pts {
            let (u, v) = to_uv(*p);
            umin = umin.min(u);
            umax = umax.max(u);
            vmin = vmin.min(v);
            vmax = vmax.max(v);
        }
        let du = umax - umin;
        let dv = vmax - vmin;
        if !(du > 1e-9 && dv > 1e-9) {
            return Err(TopoError::Precondition(
                "imprint_isoparams: degenerate parameter box",
            ));
        }
        let tol = 1e-7 * (du.max(dv)).max(1.0);
        // Interior iso positions (strictly inside the box).
        let us: Vec<f64> = (0..n_u)
            .map(|k| umin + du * (k + 1) as f64 / (n_u + 1) as f64)
            .collect();
        let vs: Vec<f64> = (0..n_v)
            .map(|k| vmin + dv * (k + 1) as f64 / (n_v + 1) as f64)
            .collect();

        let mut out = self.clone();
        // The live sub-face whose interior contains a world point. The
        // original `face` key is consumed by the first split, so always
        // search the current face list. CRUCIAL: `planar_face_contains`
        // is a 2D winding test in each candidate's OWN frame and ignores
        // the point's out-of-plane distance, so a vertical side face
        // whose plane the point merely projects onto would falsely
        // "contain" a point sitting high above it. Restrict to faces the
        // point actually LIES ON (coplanar within tol), which is exactly
        // the family of iso sub-faces we are subdividing.
        let on_tol = tol.max(1e-7);
        let host_of = |b: &Body, p: Vec3| -> Option<FaceKey> {
            b.face_keys().into_iter().find(|&fk| {
                let coplanar = match b.face_surface3(fk) {
                    Some(keel_geom::surface::Surface3::Plane(cp)) => {
                        (p - cp.frame.origin).dot(cp.frame.z).abs() <= on_tol
                    }
                    _ => false,
                };
                coplanar && b.planar_face_contains(fk, p)
            })
        };

        // Lay one family down FULL-LENGTH first (boundary-to-boundary,
        // mutually parallel so they never cross each other), then cut
        // the SECOND family at the first family's positions: those cut
        // points fall exactly on the first family's now-real edges, so
        // no chord ever crosses an existing edge (the open-curve surgery
        // splits a face between two BOUNDARY fins; an interior
        // X-crossing is out of scope). Each chord routes to the live
        // sub-face containing it.
        let mut ubreaks = vec![umin];
        ubreaks.extend(us.iter().copied());
        ubreaks.push(umax);
        ubreaks.sort_by(|x, y| x.partial_cmp(y).unwrap_or(core::cmp::Ordering::Equal));

        // Pass 1: full-height verticals (constant u).
        for &u in &us {
            let (a, b) = (to_world(u, vmin), to_world(u, vmax));
            let mid = to_world(u, 0.5 * (vmin + vmax));
            let host = host_of(&out, mid).ok_or(TopoError::Precondition(
                "imprint_isoparams: iso-u chord has no host face",
            ))?;
            out.imprint_planar_chord(host, a, b, on_tol)?;
        }
        // Pass 2: horizontals (constant v), each cut at the vertical
        // u-positions so every segment lies within a single strip.
        for &v in &vs {
            for w in ubreaks.windows(2) {
                let (ua, ub) = (w[0], w[1]);
                if ub - ua <= 1e-9 {
                    continue;
                }
                let (a, b) = (to_world(ua, v), to_world(ub, v));
                let mid = to_world(0.5 * (ua + ub), v);
                let host = host_of(&out, mid).ok_or(TopoError::Precondition(
                    "imprint_isoparams: iso-v chord has no host face",
                ))?;
                out.imprint_planar_chord(host, a, b, on_tol)?;
            }
        }
        out.debug_validate();
        Ok(out)
    }

    /// Imprint a straight CHORD from `a` to `b` across a planar `face`,
    /// where each endpoint lies on the face's outer loop -- either at an
    /// EXISTING vertex (reuse it) or in the interior of a boundary edge
    /// (split the edge there). The general endpoint handling that
    /// `imprint_open_curve` (both endpoints mid-edge) and
    /// `imprint_open_arc_between` (both endpoints existing vertices)
    /// special-case; a grid chord meets one of each where two lines
    /// share a crossing. Splits the face along the chord, carrying the
    /// exact straight pcurve.
    fn imprint_planar_chord(
        &mut self,
        face: FaceKey,
        a: Vec3,
        b: Vec3,
        tol: f64,
    ) -> Result<crate::entity::EdgeKey, TopoError> {
        let lp = self
            .faces
            .get(face)
            .and_then(|f| f.loops.first().copied())
            .ok_or(TopoError::StaleKey)?;
        // Resolve an endpoint to a loop vertex: reuse a coincident
        // existing vertex, otherwise split the boundary edge containing
        // it. Returns the vertex now sitting at the endpoint.
        let resolve = |me: &mut Self, p: Vec3| -> Result<crate::entity::VertexKey, TopoError> {
            // Existing vertex on the loop within tol?
            let entry = me
                .loops
                .get(lp)
                .and_then(|l| l.fin)
                .ok_or(TopoError::Precondition("chord: no boundary"))?;
            let mut cur = entry;
            loop {
                if let Some(v) = me.fin_end_vertex(cur)
                    && me
                        .vertices
                        .get(v)
                        .map(|x| (x.point - p).norm() <= tol)
                        .unwrap_or(false)
                {
                    return Ok(v);
                }
                cur = me
                    .fins
                    .get(cur)
                    .map(|f| f.next)
                    .ok_or(TopoError::StaleKey)?;
                if cur == entry {
                    break;
                }
            }
            // Else split the boundary edge whose interior contains p.
            let e = me.boundary_edge_containing(lp, p, tol)?;
            Ok(me.split_edge(e, p)?.vertex)
        };
        let va = resolve(self, a)?;
        let vb = resolve(self, b)?;
        if va == vb {
            return Err(TopoError::Precondition("chord: endpoints coincide"));
        }
        // Both endpoints are now vertices on the (possibly re-split)
        // outer loop: split the face between the fins ending at them.
        let lp = self
            .faces
            .get(face)
            .and_then(|f| f.loops.first().copied())
            .ok_or(TopoError::StaleKey)?;
        let fin_a = self.fin_ending_at_vertex(lp, va)?;
        let fin_b = self.fin_ending_at_vertex(lp, vb)?;
        let split = self.split_face(fin_a, fin_b, None)?;
        let new_edge = split.edge;
        // Geometry: the exact straight 3D curve + its planar pcurve on
        // both fins; the new face inherits the surface.
        if let Ok(line) = keel_geom::curve::Line3::new(a, b - a) {
            self.attach_edge_curve(new_edge, Curve3::Line(line), true);
            if let Ok(surf) = self.face_analytic_surface(face)
                && let Ok((pcurve, _, _)) = self.open_curve_pcurve_on(
                    face,
                    &Curve3::Nurbs(
                        keel_geom::nurbs_curve::NurbsCurve::new(
                            1,
                            vec![0., 0., 1., 1.],
                            vec![a, b],
                            None,
                        )
                        .map_err(|_| TopoError::Precondition("chord: segment build failed"))?,
                    ),
                    &surf,
                    tol,
                )
            {
                let pkey = self.add_curve(Curve3::Nurbs(pcurve));
                let radial = self
                    .edges
                    .get(new_edge)
                    .map(|e| e.radial.clone())
                    .unwrap_or_default();
                for fk in radial {
                    if let Some(f) = self.fins.get_mut(fk) {
                        f.pcurve = Some((pkey, true));
                    }
                }
            }
        }
        if let Some((sk, sense)) = self.faces.get(face).and_then(|f| f.surface)
            && let Some(nf) = self.faces.get_mut(split.face_new)
        {
            nf.surface = Some((sk, sense));
        }
        self.debug_validate();
        Ok(new_edge)
    }
}

/// The plane (a point on it, unit normal) of a closed planar curve.
/// None for non-planar / unsupported curve kinds.
/// Mutual intersection points of two PLANAR closed curves lying on one
/// cylinder carrier (the crossing-pair arrangement, task 29): the two
/// planes meet in a LINE, and the line meets the cylinder where an
/// exact QUADRATIC vanishes; points are verified on both curves. Empty
/// for parallel/coplanar planes or a missing real root.
pub(crate) fn planar_curve_crossings(
    c1: &Curve3,
    c2: &Curve3,
    cyl: &keel_geom::surface::Cylinder3,
) -> Vec<Vec3> {
    let Some((p1, n1)) = closed_curve_plane(c1) else {
        return Vec::new();
    };
    let Some((p2, n2)) = closed_curve_plane(c2) else {
        return Vec::new();
    };
    let dir = n1.cross(n2);
    let Some(d) = dir.try_normalize() else {
        return Vec::new();
    };
    // A point on the plane-plane line (the 2x2 normal-plane solve).
    let (da, db) = (n1.dot(p1), n2.dot(p2));
    let (naa, nab, nbb) = (n1.dot(n1), n1.dot(n2), n2.dot(n2));
    let det = naa * nbb - nab * nab;
    if det.abs() < 1e-300 {
        return Vec::new();
    }
    let o = n1 * ((da * nbb - db * nab) / det) + n2 * ((db * naa - da * nab) / det);
    // Line (o + t d) on the cylinder: |perp-axis component|^2 = r^2.
    let z = cyl.frame.z;
    let w = o - cyl.frame.origin;
    let wp = w - z * w.dot(z);
    let dp = d - z * d.dot(z);
    let (qa, qb, qc) = (
        dp.dot(dp),
        2.0 * wp.dot(dp),
        wp.dot(wp) - cyl.radius * cyl.radius,
    );
    let mut out = Vec::new();
    if qa.abs() < 1e-300 {
        return out;
    }
    let disc = qb * qb - 4.0 * qa * qc;
    if disc < 0.0 {
        return out;
    }
    let s = disc.sqrt();
    for t in [(-qb - s) / (2.0 * qa), (-qb + s) / (2.0 * qa)] {
        let p = o + d * t;
        if out.iter().all(|q: &Vec3| (*q - p).norm() > 1e-9) {
            out.push(p);
        }
    }
    out
}

fn closed_curve_plane(curve: &Curve3) -> Option<(Vec3, Vec3)> {
    match curve {
        Curve3::Circle(c) => Some((c.center, c.x_axis.cross(c.y_axis).try_normalize()?)),
        Curve3::Ellipse(e) => Some((e.center, e.x_axis.cross(e.y_axis).try_normalize()?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keel_geom::curve::Circle3;
    use keel_geom::surface::{Cylinder3, Frame3, Surface3};

    #[test]
    fn imprint_circle_on_nurbs_sphere() {
        // The NURBS imprint path (M7b Task 1): a latitude circle on a
        // NURBS sphere splits its single face into a cap + the rest, with
        // a pcurve fitted in NURBS parameter space.
        use keel_geom::curve::Circle3;
        let mut b = Body::new();
        // Poles on x (frame.z=(1,0,0)) so the seam is in the world z=0
        // plane -- the latitude circle at z=0.5 stays crossing-free.
        let frame = Frame3 {
            origin: Vec3::ZERO,
            x: Vec3::new(0., 1., 0.),
            y: Vec3::new(0., 0., 1.),
            z: Vec3::new(1., 0., 0.),
        };
        let out = b.nurbs_sphere(frame, 1.0).unwrap();
        let face = out.faces[0];
        let r = 0.75f64.sqrt();
        let circle = Curve3::Circle(
            Circle3::new(
                Vec3::new(0., 0., 0.5),
                Vec3::new(1., 0., 0.),
                Vec3::new(0., 1., 0.),
                r,
            )
            .unwrap(),
        );
        let rep = b.imprint_closed_curve(face, &circle, 1e-6).unwrap();
        assert!(b.validate().is_ok(), "nurbs imprint invalid");
        assert_eq!(b.counts().f, 2, "nurbs sphere splits into cap + rest");
        let radial = b.edge(rep.edge).map(|e| e.radial.clone()).unwrap();
        assert_eq!(radial.len(), 2);
        for fk in radial {
            assert!(b.fin(fk).and_then(|f| f.pcurve).is_some());
        }
    }

    #[test]
    fn imprint_crossing_circle_on_cylinder_lateral() {
        // A horizontal slice of the cylinder at mid-height is a circle
        // wrapping the lateral face and crossing its vertical seam. The
        // crossing imprint splits the lateral into upper + lower.
        use keel_geom::curve::Ellipse3;
        let mut b = Body::new();
        let frame = Frame3::from_z(Vec3::ZERO, Vec3::new(0., 0., 1.)).unwrap();
        let out = b.cylinder(frame, 2.0, 5.0).unwrap();
        let lateral = out.faces[0];
        let before = b.counts();
        let slice = Curve3::Ellipse(
            Ellipse3::new(
                Vec3::new(0.0, 0.0, 2.5),
                Vec3::new(1., 0., 0.),
                Vec3::new(0., 1., 0.),
                2.0,
                2.0,
            )
            .unwrap(),
        );
        assert!(b.closed_curve_crosses_boundary(lateral, &slice, 1e-7));
        let rep = b
            .imprint_closed_curve_crossing(lateral, &slice, 1e-7)
            .unwrap();
        assert!(b.validate().is_ok(), "crossing imprint invalid");
        let after = b.counts();
        // Two new vertices (seam crossing P + antipode Q), the slice
        // circle as two arcs, and one new face (the band split).
        assert_eq!(after.v, before.v + 2);
        assert_eq!(after.f, before.f + 1);
        // Each arc is shared by the two bands (radial 2) with pcurves.
        let radial = b.edge(rep.edge).map(|e| e.radial.clone()).unwrap();
        assert_eq!(radial.len(), 2, "arc should be shared by both bands");
        for fk in radial {
            assert!(b.fin(fk).and_then(|f| f.pcurve).is_some());
        }
        // The two lateral fragments are the bands [0,2.5] and [2.5,5]:
        // each interior point sits at its own mid-height.
        let lat_faces: Vec<_> = b
            .face_keys()
            .into_iter()
            .filter(|&fk| matches!(b.face_surface3(fk), Some(Surface3::Cylinder(_))))
            .collect();
        assert_eq!(lat_faces.len(), 2, "lateral split into two band faces");
        let mut zs: Vec<f64> = lat_faces
            .iter()
            .filter_map(|&fk| b.face_interior_point(fk))
            .map(|p| p.z)
            .collect();
        zs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(zs.len(), 2, "both bands have interior points");
        assert!(
            (zs[0] - 1.25).abs() < 1e-6 && (zs[1] - 3.75).abs() < 1e-6,
            "band mid-heights {zs:?}"
        );
    }

    #[test]
    fn imprint_crossing_circle_on_cone_lateral() {
        // The cone analog of the cylinder slice: a coaxial circle at
        // mid-height wraps the frustum lateral. Synthesize the seam if
        // the face is a two-rim tube, then crossing-imprint.
        let mut b = Body::new();
        let frame = Frame3::from_z(Vec3::ZERO, Vec3::new(0., 0., 1.)).unwrap();
        b.loft_circles(frame, 0.5, 2.5, 2.0).unwrap();
        let lateral = b
            .face_keys()
            .into_iter()
            .find(|&fk| matches!(b.face_surface3(fk), Some(Surface3::Cone(_))))
            .expect("frustum lateral");
        // r(1) = 0.5 + 1*tan(atan(1)) = 1.5.
        let slice = Curve3::Circle(
            Circle3::new(
                Vec3::new(0.0, 0.0, 1.0),
                Vec3::new(1., 0., 0.),
                Vec3::new(0., 1., 0.),
                1.5,
            )
            .unwrap(),
        );
        if !b.closed_curve_crosses_boundary(lateral, &slice, 1e-7) {
            b.synthesize_lateral_seam(lateral).unwrap();
        }
        assert!(
            b.closed_curve_crosses_boundary(lateral, &slice, 1e-7),
            "slice must cross the (synthesized) seam"
        );
        let rep = b
            .imprint_closed_curve_crossing(lateral, &slice, 1e-7)
            .unwrap();
        assert!(b.validate().is_ok(), "cone crossing imprint invalid");
        let radial = b.edge(rep.edge).map(|e| e.radial.clone()).unwrap();
        assert_eq!(radial.len(), 2, "arc shared by both bands");
        let cones: Vec<_> = b
            .face_keys()
            .into_iter()
            .filter(|&fk| matches!(b.face_surface3(fk), Some(Surface3::Cone(_))))
            .collect();
        assert_eq!(cones.len(), 2, "lateral split into two band faces");
        // Classification depends on an interior point for every curved
        // face: both bands must produce one, at the right height.
        let mut zs: Vec<f64> = cones
            .iter()
            .map(|&fk| {
                b.face_interior_point(fk)
                    .expect("cone band interior point")
                    .z
            })
            .collect();
        zs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert!(
            zs[0] > 0.0 && zs[0] < 1.0 && zs[1] > 1.0 && zs[1] < 2.0,
            "band interior heights {zs:?}"
        );
    }

    #[test]
    fn imprint_latitude_ring_crossing_sphere_seam() {
        // The socket-carve shape: a latitude circle on a seamed sphere
        // (poles along z) CROSSES the meridian seam arc, so the crossing
        // imprint must split the seam at the crossing and the face into
        // cap + bowl, keeping total mass == mesh == the sphere's.
        let mut b = Body::new();
        let frame = Frame3::from_z(Vec3::new(2.0, 2.0, 1.5), Vec3::new(0., 0., 1.)).unwrap();
        b.sphere(frame, 1.0).unwrap();
        let face = b
            .face_keys()
            .into_iter()
            .find(|&fk| matches!(b.face_surface3(fk), Some(Surface3::Sphere(_))))
            .unwrap();
        // Rim at z = 2: radius sqrt(1 - 0.25).
        let circle = Curve3::Circle(
            Circle3::new(
                Vec3::new(2.0, 2.0, 2.0),
                Vec3::new(1., 0., 0.),
                Vec3::new(0., 1., 0.),
                0.75f64.sqrt(),
            )
            .unwrap(),
        );
        assert!(
            b.closed_curve_crosses_boundary(face, &circle, 1e-7),
            "latitude must register as crossing the meridian seam"
        );
        b.imprint_closed_curve_crossing(face, &circle, 1e-7)
            .unwrap();
        assert!(b.validate().is_ok(), "crossing ring imprint invalid");
        // (Mass integration of split sphere pieces is the recorded
        // follow-up: their pcurve boxes are degenerate and the Green
        // path is side-ambiguous on full-period wraps. Topology and
        // classification inputs are what this slice certifies.)
        // Classification ground truth: each piece's interior point must
        // be on ITS side of the rim plane z = 2 (the cap's at the north
        // pole, the bowl's at the south pole).
        let mut zs: Vec<f64> = b
            .face_keys()
            .into_iter()
            .map(|fk| {
                b.face_interior_point(fk)
                    .expect("split sphere piece interior point")
                    .z
            })
            .collect();
        zs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert!(
            zs[0] < 2.0 && zs[1] > 2.0,
            "piece interior points straddle the rim: {zs:?}"
        );
    }

    #[test]
    fn boolean_imprinted_ball_pieces_interior_points() {
        // The socket scenario's ACTUAL imprinted tool operand: the same
        // split must yield straddling interior points there too.
        let mut block = Body::new();
        block.block(Vec3::ZERO, 4.0, 4.0, 2.0).unwrap();
        let mut ball = Body::new();
        ball.sphere(
            Frame3::from_z(Vec3::new(2.0, 2.0, 1.5), Vec3::new(0., 0., 1.)).unwrap(),
            1.0,
        )
        .unwrap();
        let (_, ib, faults) = crate::boolean::imprint_pair(&block, &ball, 1e-7);
        assert!(faults.is_empty(), "{faults:?}");
        let mut zs: Vec<f64> = ib
            .body
            .face_keys()
            .into_iter()
            .filter(|&fk| matches!(ib.body.face_surface3(fk), Some(Surface3::Sphere(_))))
            .map(|fk| {
                ib.body
                    .face_interior_point(fk)
                    .expect("ball piece interior point")
                    .z
            })
            .collect();
        zs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(zs.len(), 2);
        assert!(
            zs[0] < 2.0 && zs[1] > 2.0,
            "ball piece interior points straddle the rim: {zs:?}"
        );
    }

    #[test]
    fn imprint_latitude_ring_reversed_winding_same_answer() {
        // The same split with the rim circle wound the OTHER way (the
        // SSI circle's axes come from the cutting plane's frame, whose
        // orientation is arbitrary): interior points must not flip.
        let mut b = Body::new();
        let frame = Frame3::from_z(Vec3::new(2.0, 2.0, 1.5), Vec3::new(0., 0., 1.)).unwrap();
        b.sphere(frame, 1.0).unwrap();
        let face = b
            .face_keys()
            .into_iter()
            .find(|&fk| matches!(b.face_surface3(fk), Some(Surface3::Sphere(_))))
            .unwrap();
        let circle = Curve3::Circle(
            Circle3::new(
                Vec3::new(2.0, 2.0, 2.0),
                Vec3::new(1., 0., 0.),
                Vec3::new(0., -1., 0.),
                0.75f64.sqrt(),
            )
            .unwrap(),
        );
        if !b.closed_curve_crosses_boundary(face, &circle, 1e-7) {
            b.synthesize_lateral_seam(face).unwrap();
        }
        b.imprint_closed_curve_crossing(face, &circle, 1e-7)
            .unwrap();
        let mut zs: Vec<f64> = b
            .face_keys()
            .into_iter()
            .map(|fk| {
                b.face_interior_point(fk)
                    .expect("split sphere piece interior point")
                    .z
            })
            .collect();
        zs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert!(
            zs[0] < 2.0 && zs[1] > 2.0,
            "piece interior points straddle the rim: {zs:?}"
        );
    }

    #[test]
    #[ignore = "task 29 development harness: needs the crossing-pair seam gate OPEN (see the both_cyl arm in seam_curves) and the metric layer; asserts piece areas/interiors for the Steinmetz operand"]
    fn crossing_pair_pieces_have_area_and_interior_points() {
        // The Steinmetz operand after the crossing-pair imprint: four
        // lateral pieces, every one with positive area and an interior
        // point (classification's inputs).
        let mut a = Body::new();
        a.cylinder(
            Frame3::from_z(Vec3::new(0.0, 0.0, -2.0), Vec3::new(0.0, 0.0, 1.0)).unwrap(),
            1.0,
            4.0,
        )
        .unwrap();
        let mut b = Body::new();
        b.cylinder(
            Frame3::from_z(Vec3::new(-2.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0)).unwrap(),
            1.0,
            4.0,
        )
        .unwrap();
        let (ia, _, faults) = crate::boolean::imprint_pair(&a, &b, 1e-7);
        assert!(faults.is_empty(), "{faults:?}");
        let laterals: Vec<_> = ia
            .body
            .face_keys()
            .into_iter()
            .filter(|&fk| {
                matches!(
                    ia.body.face_surface3(fk),
                    Some(keel_geom::surface::Surface3::Cylinder(_))
                )
            })
            .collect();
        assert_eq!(laterals.len(), 4, "lateral splits into four pieces");
        for fk in laterals {
            let area = ia.body.face_area(fk);
            eprintln!("piece {fk:?}: tris {}", ia.body.tessellate_face(fk).len());
            eprintln!(
                "piece {fk:?}: area {area} interior {:?} span {:?}",
                ia.body.face_interior_point(fk),
                {
                    let c = match ia.body.face_surface3(fk) {
                        Some(keel_geom::surface::Surface3::Cylinder(c)) => c,
                        _ => unreachable!(),
                    };
                    ia.body
                        .cyl_angular_span(fk, c.frame.origin, c.frame.x, c.frame.y, c.frame.z)
                }
            );
            // Per-fin loop dump: carrier plane, sweep, direction.
            for lk in ia
                .body
                .faces
                .get(fk)
                .map(|f| f.loops.clone())
                .unwrap_or_default()
            {
                let Some(entry) = ia.body.loops.get(lk).and_then(|l| l.fin) else {
                    continue;
                };
                let mut cur = entry;
                while let Some(fin) = ia.body.fins.get(cur) {
                    let ek = fin.edge;
                    let e = ia.body.edges.get(ek).unwrap();
                    let kind = match e.curve.and_then(|(ck, _)| ia.body.curves.get(ck)) {
                        Some(Curve3::Ellipse(el)) => {
                            let n = el.x_axis.cross(el.y_axis);
                            format!("ell n=({:.2},{:.2},{:.2})", n.x, n.y, n.z)
                        }
                        Some(Curve3::Circle(_)) => "circ".into(),
                        Some(Curve3::Line(_)) | None => "line".into(),
                        Some(Curve3::Nurbs(_)) => "nurbs".into(),
                    };
                    let (p0, p1) = (
                        ia.body.vertices.get(e.bounds.0).map(|v| v.point),
                        ia.body.vertices.get(e.bounds.1).map(|v| v.point),
                    );
                    eprintln!(
                        "  fin e {ek:?} {kind} sweep {:?} fwd {} b0 {:?} b1 {:?}",
                        e.arc_sweep, fin.forward, p0, p1
                    );
                    cur = fin.next;
                    if cur == entry {
                        break;
                    }
                }
            }
            assert!(area > 0.1, "piece {fk:?} area {area}");
            assert!(ia.body.face_interior_point(fk).is_some());
        }
    }

    #[test]
    fn imprint_circle_on_cube_top_face() {
        let mut b = Body::new();
        let out = b.block(Vec3::ZERO, 4.0, 4.0, 4.0).unwrap();
        // The top face (z = 4) is the last entry.
        let top = *out.faces.last().unwrap();
        let before = b.counts();
        // A circle of radius 1 centered on the top face.
        let circle = Curve3::Circle(
            Circle3::new(
                Vec3::new(2.0, 2.0, 4.0),
                Vec3::new(1., 0., 0.),
                Vec3::new(0., 1., 0.),
                1.0,
            )
            .unwrap(),
        );
        let rep = b.imprint_closed_curve(top, &circle, 1e-9).unwrap();
        assert!(b.validate().is_ok());
        let after = b.counts();
        // One new vertex (seam), one new edge (circle), one new face
        // (disc), one new inner ring.
        assert_eq!(after.v, before.v + 1);
        assert_eq!(after.e, before.e + 1);
        assert_eq!(after.f, before.f + 1);
        assert_eq!(after.inner_rings, before.inner_rings + 1);
        // The circle edge is manifold (radial 2) and both fins carry a
        // pcurve.
        let radial = b.edge(rep.edge).map(|e| e.radial.clone()).unwrap();
        assert_eq!(radial.len(), 2);
        for fk in radial {
            assert!(b.fin(fk).and_then(|f| f.pcurve).is_some());
        }
        // The disc face is classified as inside the body interior.
        assert!(matches!(
            b.classify_point(Vec3::new(2.0, 2.0, 3.5)).unwrap(),
            crate::pmc::Containment::In(_)
        ));
    }

    #[test]
    fn imprint_open_curve_crossing_cube_face() {
        use keel_geom::curve::Line3;
        let mut b = Body::new();
        let out = b.block(Vec3::ZERO, 4.0, 4.0, 4.0).unwrap();
        let top = *out.faces.last().unwrap();
        let before = b.counts();
        // A segment crossing the top face (z = 4) from the y=0 edge to
        // the y=4 edge at x = 2: endpoints (2,0,4) and (2,4,4).
        let seg = Curve3::Nurbs(
            keel_geom::nurbs_curve::NurbsCurve::new(
                1,
                vec![0., 0., 1., 1.],
                vec![Vec3::new(2., 0., 4.), Vec3::new(2., 4., 4.)],
                None,
            )
            .unwrap(),
        );
        let _ = Line3::new;
        let rep = b.imprint_open_curve(top, &seg, 1e-9).unwrap();
        assert!(b.validate().is_ok());
        let after = b.counts();
        // Two new boundary vertices, the split edges (+2 edges from the
        // two split_edges), the imprint edge (+1), one new face.
        assert_eq!(after.v, before.v + 2);
        assert_eq!(after.f, before.f + 1);
        let radial = b.edge(rep.edge).map(|e| e.radial.clone()).unwrap();
        assert_eq!(radial.len(), 2);
        for fk in radial {
            assert!(b.fin(fk).and_then(|f| f.pcurve).is_some());
        }
    }

    #[test]
    fn imprint_rejects_off_surface_curve() {
        let mut b = Body::new();
        let out = b.block(Vec3::ZERO, 4.0, 4.0, 4.0).unwrap();
        let top = *out.faces.last().unwrap();
        // A circle floating above the top face (z = 5, not on z = 4).
        let circle = Curve3::Circle(
            Circle3::new(
                Vec3::new(2.0, 2.0, 5.0),
                Vec3::new(1., 0., 0.),
                Vec3::new(0., 1., 0.),
                1.0,
            )
            .unwrap(),
        );
        assert!(b.imprint_closed_curve(top, &circle, 1e-9).is_err());
        // Body unchanged (atomic precondition failure).
        assert!(b.validate().is_ok());
    }

    #[test]
    fn imprint_then_mass_properties_consistent() {
        // Imprinting must not change the volume (it only adds an edge
        // splitting a coplanar face).
        let mut b = Body::new();
        let out = b.block(Vec3::ZERO, 4.0, 4.0, 4.0).unwrap();
        let top = *out.faces.last().unwrap();
        let v_before = b.mass_properties().unwrap().volume;
        let circle = Curve3::Circle(
            Circle3::new(
                Vec3::new(2.0, 2.0, 4.0),
                Vec3::new(1., 0., 0.),
                Vec3::new(0., 1., 0.),
                1.0,
            )
            .unwrap(),
        );
        b.imprint_closed_curve(top, &circle, 1e-9).unwrap();
        assert!(b.validate().is_ok());
        // Trimmed-face mass properties (Green's theorem, Task 6): the
        // imprint splits a coplanar face, so the volume is unchanged.
        let v_after = b.mass_properties().unwrap().volume;
        assert!(
            (v_after - v_before).abs() < 1e-9 * v_before,
            "volume changed by imprint: {v_before} -> {v_after}"
        );
        let _ = (Surface3::Cylinder, Cylinder3::new, Frame3::from_z);
    }

    #[test]
    fn imprint_isoparams_block_face_quarters() {
        // A 2x3x4 block: imprint a 1x1 isoparametric grid on the top
        // face. The face must split into four sub-faces (three new
        // edges), while total volume and surface area are invariant and
        // the body stays valid (mass == mesh).
        let mut blk = Body::new();
        blk.block(Vec3::ZERO, 2.0, 3.0, 4.0).unwrap();
        let before = blk.counts();
        let v0 = blk.mesh_volume();
        let a0 = blk.surface_area();
        // The top face: outward normal +z.
        let top = blk
            .face_keys()
            .into_iter()
            .find(|&fk| {
                blk.face_outward_normal(fk)
                    .map(|n| (n - Vec3::new(0., 0., 1.)).norm() < 1e-6)
                    .unwrap_or(false)
            })
            .expect("top face");

        let out = blk.imprint_isoparams(top, 1, 1).unwrap();

        // Validity + the self-consistency gate.
        assert!(out.validate().is_ok(), "imprinted body invalid");
        let v1 = out.mesh_volume();
        let m1 = out.mass_properties().unwrap().volume;
        assert!((v1 - v0).abs() < 1e-9, "volume changed: {v0} -> {v1}");
        assert!(
            (m1 - v1).abs() <= 2e-2 * (1.0 + m1.abs()),
            "mass {m1} != mesh {v1}"
        );
        let a1 = out.surface_area();
        assert!((a1 - a0).abs() < 1e-9, "surface area changed: {a0} -> {a1}");

        // Topology: the one top face became four; net +3 faces, and the
        // 1x1 grid adds three interior edges plus the boundary splits.
        let after = out.counts();
        assert_eq!(after.f, before.f + 3, "top face should split into four");
        assert!(after.e > before.e, "imprint must add edges");

        // Exactly four planar faces now carry the top plane (z == 4).
        let quarters: Vec<_> = out
            .face_keys()
            .into_iter()
            .filter(|&fk| {
                matches!(out.face_surface3(fk), Some(Surface3::Plane(_)))
                    && out
                        .face_outward_normal(fk)
                        .map(|n| (n - Vec3::new(0., 0., 1.)).norm() < 1e-6)
                        .unwrap_or(false)
            })
            .collect();
        assert_eq!(quarters.len(), 4, "top face split into four sub-faces");
        // Their areas sum to the original top-face area (2*3 = 6).
        let qa: f64 = quarters.iter().map(|&fk| out.face_area(fk)).sum();
        assert!((qa - 6.0).abs() < 1e-9, "quarter areas sum {qa} != 6");
    }
}
