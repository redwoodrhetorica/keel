# 79. Chamfer Cut-Failed: Root-Cause Findings and Fix

**Cluster:** `chamfer:Precondition/chamfer: cut failed` — 367-369 declines (5.9% of soak
declines in soak-w6/soak-w9). Third-largest actionable decline cluster.

---

## Sub-cause histogram (10 specimens, 62 fault events)

| BoolFault variant | Count | Pct |
|---|---|---|
| `AssemblyFailed("non-watertight result (radial-1 boundary edge)")` | 45 | 72% |
| `UnassemblableSeam(a, b)` | 17 | 27% |

Methodology: added `KEEL_CHAMFER_DEBUG` env-gate (print `{:?}` of the swallowed
`BoolFault` before converting to the opaque Precondition string). Replayed 10 unique
seeds from soak-w6 declines.jsonl.

Specimen seeds: 11400715918834826698, 11400715918834826706, 11400715918834826708,
11400715918834826717, 11400715918834826716, 11400715918834826704,
11400715918834826732, 11400715918834826730, 11400715918834826735,
11400715918834826728.

---

## Dominant mechanism (72%): AssemblyFailed(radial-1)

**Root cause:** `chamfer_edge_asymmetric` (original implementation) builds a triangular
prism cutter sized to `bbox_norm * 2 + 10` (transversal-boolean design: the prism must
be larger than the body so only the chamfer face cuts, not the prism side faces). When
the body has curved faces (cylinder/torus from earlier fillet ops, NURBS sweep walls, etc.)
the prism inevitably crosses those curved faces. The plane-cylinder SSI produces seam
curves which the imprint partially assembles; the resulting body has radial-1 open boundary
edges, triggering the `radial_balanced()` watertightness gate (`AssemblyFailed`).

**Evidence from seed 11400715918834826704:**

```
[sweep] ... g0 f11 curved=2          <- body gains 2 curved faces
[boolean] ... g0 f19 curved=2
[CHAMFER_DEBUG] cut failed: AssemblyFailed("non-watertight result (radial-1 boundary edge)")
[CHAMFER_DEBUG] cut failed: AssemblyFailed("non-watertight result (radial-1 boundary edge)")
[CHAMFER_DEBUG] cut failed: AssemblyFailed("non-watertight result (radial-1 boundary edge)")
[CHAMFER_DEBUG] cut failed: AssemblyFailed("non-watertight result (radial-1 boundary edge)")
```

All 4 chamfer-edge candidates fail once the body has curved faces. An earlier chamfer on
the same body (curved=0, all-planar) succeeds:

```
[chamfer] mass=... g0 f7 curved=0    <- all-planar body, chamfer passes
```

## Secondary mechanism (27%): UnassemblableSeam

**Root cause:** the prism plane face crosses a curved body face and the SSI curve
(plane-cylinder intersection = ellipse/line-pair) is rejected by `imprint`
as `UnassemblableSeam` before it even reaches the watertightness gate. The curved SSI
assembly limitation is the #1 global decline class; it manifests here because the
chamfer prism is large enough to reach the curved faces.

**Pattern:** `UnassemblableSeam(a, 32)` and `UnassemblableSeam(a, 37)` recur - face IDs 32
and 37 are the curved (cylinder/NURBS) faces from prior fillet or sweep ops.

---

## Why the prism crosses curved faces

The chamfer prism is sized to `t * (len + 2 * margin)` where `margin = len/2 + d_max + 1e-3`
and `big = bbox_norm * 2 + 10`. This is intentionally a global cutter. For a body that is
purely planar (box, extrude) the prism only intersects planar faces and the boolean succeeds.
For a body with curved faces (after fillet/sweep), the prism reaches them.

The two adjacent faces of the chamfered edge are always planar (the precondition check at
lines 74-80 of the original chamfer.rs enforces this). The problem is the OTHER faces of
the body, which the prism crosses on its way through.

---

## Fix: local trim-and-stitch surgery

The fillet (`fillet_edge_inner`) avoids the problem entirely by using a LOCAL surgery:

1. Imprint spring lines on the two support faces (no global boolean)
2. Split cap faces at the edge endpoints with the end curve
3. Dissolve the corner (kef + kev)
4. Attach the blend surface

This never touches curved faces elsewhere in the body.

**Fix implemented:** `chamfer_edge_asymmetric` now calls `chamfer_edge_stitch` first, with
`chamfer_edge_boolean` (original) as a fallback for topologies the stitch path does not yet
handle (multi-face cap at an end vertex).

The stitch computes:
- `spring_a` = Line3 at distance d1 from edge along face1 (u1 direction)
- `spring_b` = Line3 at distance d2 from edge along face2 (u2 direction)
- Calls `imprint_spring_line` (same as fillet) on each face
- Calls `split_blend_cap` with a straight end-line (Curve3::Line) at each endpoint
- Attaches a `Plane3` (the chamfer face) to the resulting blend face

The chamfer plane frame: origin at `p0 + u1*d1`, x toward `p0 + u2*d2`, z along
edge direction t, y = t x to_b (plane normal = cross of in-plane axes = to_b x t).

---

## Fix spec (grounded in dossiers 54-56)

The stitch approach is exactly the trim-and-stitch surgery described in dossier 54 Section 3
(the cap-to-cap blend insertion, GWB operators), and mirrors the fillet's Phase 1-4 in
`fillet_edge_inner`. The chamfer is the degenerate case where the blend surface is a plane
(dossier 55 bucket (a) exact analytic: "two chamfers on planar supports meeting at a corner -
mitre line = intersection of two flat/ruled chamfer planes"), and the end section curve is
a straight line rather than a circular arc. Dossier 56 Section 1 (cliff-edge overflow) is
not triggered for the typical box-edge chamfer; it would apply if a spring line misses the
cap edge (setback too large), which produces `spring misses cap edge (overflow?)` from
`imprint_spring_line`.

The multi-face cap case (two-face Roof endpoint, when the end vertex has two cap faces with
a ridge between them) is covered by `fillet_edge_inner`'s Roof EndPlan but not yet by the
stitch. The fallback to the global boolean covers this case today.

---

## Files touched

- `crates/keel-topo/src/chamfer.rs`: replaced `chamfer_edge_asymmetric` global-boolean with
  stitch-first/boolean-fallback dispatch; added `chamfer_edge_stitch` and
  `chamfer_edge_boolean` helpers; `KEEL_CHAMFER_DEBUG` gate retained on the boolean fallback.
- `crates/keel-topo/src/blend.rs`: promoted `faces_at_vertex`, `edge_between`,
  `split_blend_cap`, `imprint_spring_line` from private to `pub(crate)` so chamfer.rs can
  reuse the blend machinery.

---

## T1 results (600 projects, seed 1, soak-agentD3)

| Metric | Baseline | After fix | Delta |
|---|---|---|---|
| failures.jsonl (WRONG) | 0 | **0** | 0 |
| chamfer: cut failed | 368 | **122** | -246 (-66.8%) |
| per-op pass rate | 31.5% | **34.5%** | +3.0pp |
| projects | 600 | 599 | (1 project empty) |

### WRONG=0 regression: stitch sense fix (soak-agentD2 -> agentD3)

The initial stitch binary (soak-agentD2) produced 2 WRONG=0 violations:
`mass!=mesh-planar:chamfer` on seeds 11400715918834827004 and 11400715918834827225.

Root cause: `plane_normal = to_b.cross(t)` can point INWARD when the edge's v0->v1
direction is reversed from what the geometry implies outward. Using `sense = convex`
(from `edge_is_convex`) happened to be correct for the box test case (where t=+y gives
outward plane_normal) but wrong for bodies where the edge is stored with reversed v0/v1.

Fix: compute sense as `plane_normal.dot(n1 + n2) > 0` -- positive means plane_normal
and the corner bisector (n1+n2) are in the same half-space (both outward for convex,
both pointing away from the material), so `sense = true` (natural outward). If negative,
plane_normal is inverted, `sense = false`. This is independent of edge orientation.

The test `chamfer_box_edge_removes_wedge` and `asymmetric_chamfer_assembles_to_true_volume`
continue to pass; all 300 tests remain green.

### Remaining chamfer: cut failed (122)

The 122 residual `chamfer: cut failed` declines all use the boolean fallback path (stitch
declined). Breakdown (from KEEL_CHAMFER_DEBUG): multi-face cap at end vertex (Roof case),
spring overflow (setback too large), and kef/kev topology errors on certain multi-lobe
corners. These are the same topologies excluded from the stitch path by design.
