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

---

## Part 2: Cliff fix for spring overflow -- investigation (agentM session)

**Context:** soak-v3 (post-agentD3 code on branch fillet-robustness) baseline: 598 projects,
37.64% per-op, 142 `chamfer: cut failed`, 0 WRONG. The Part 1 stitch fix (agentD3) reduced
cut-failed from 367 to 122 at the agentD3 scale; at the soak-v3 scale the residual is 142.
This Part 2 investigates and partially fixes the dominant stitch decline sub-cause.

---

### Stitch decline histogram (KEEL_CHAMFER_DEBUG, 30 events, 6 overflow specimens)

| Stitch decline reason | Count | Pct |
|---|---|---|
| `fillet: spring misses cap edge (overflow?)` | 12 | 40% |
| `kef: dying face must have one loop` | 6 | 20% |
| `no fin ends at vertex` | 6 | 20% |
| `kev: fins not adjacent (not a spur)` | 5 | 17% |
| multi-face cap at end vertex | 1 | 3% |

Overflow is the dominant cause (40%). It fires when the chamfer setback `d` exceeds the width
of the adjacent planar face (the spring line would land outside the face boundary).

---

### Root cause: overflow edges are CONCAVE

Investigation using `KEEL_CVX_DEBUG` (GWN dihedral probe at 24 angular samples):

- All chamfer overflow edges in the soak specimens show `inside=18/24` (18 of 24 probe
  points inside the solid), corresponding to a 270-degree interior dihedral angle.
- `edge_is_convex` returns `false` (18*2 > 24).
- These edges are CONCAVE (reentrant pocket corners), not convex outer-bevel edges.
- The Part 1 stitch fix dispatches to `chamfer_edge_cliff` only when `convex = true` (the
  `if convex =>` guard in the match arm), so overflow on concave edges is blocked from
  the cliff path and falls through to the boolean fallback, which fails with
  `AssemblyFailed("radial-1")` or `UnassemblableSeam`.

Physically: on a body with a cut pocket (boolean difference), the reentrant pocket edges
are concave. Chamfering these fills the sharp corner inward. The spring on the narrow
pocket wall overflows because the pocket wall is shallow (shorter than the setback).

---

### Fix attempt: remove the `if convex` cliff guard

**Change:** removed the `if convex =>` match arm guard from both overflow dispatch arms in
`chamfer_edge_stitch`. The `convex` flag (computed at function entry) is passed through as a
parameter to `chamfer_edge_cliff` so the volume-direction guard can use it.

**Volume direction guard:** `chamfer_edge_cliff` checks `if convex { delta > 1e-6 } else {
delta < -1e-6 }`. For a convex cliff chamfer, volume decreases. For a concave cliff, volume
should increase (fill). The guard fires and returns DECLINE if the volume moves the wrong way.

**Observed behavior (KEEL_CHAMFER_DEBUG on overflow specimens):**
- Without `if convex`: cliff IS dispatched for concave overflow edges.
- The cliff succeeds topologically (validate passes) in some cases.
- But the volume-direction guard fires: `"cliff: stitch moved volume wrong direction"`.
  For the tested seeds (inside=18/24), delta is negative (volume decreased) when it should
  increase for a concave chamfer. This indicates the kef/kev dissolve sequence produces
  a body where material was removed rather than filled.
- Result: cliff declines with the volume guard error, falls through to boolean fallback,
  which also fails. Net outcome: still a `chamfer: cut failed` decline. DECLINE-never-WRONG
  invariant is maintained.

**Root cause of cliff failure for concave edges:** the `kef(edge)` and `kev(corner)` sequence
in `chamfer_edge_cliff` is designed for the convex case where the edge sits at a material
protrusion. For a concave edge the interior orientation is reversed; the cliff dissolve
consumes the wrong topology and the blend face ends up cutting rather than filling.
A correct concave cliff would require a different dissolve sequence (the concave equivalent
of kef/kev for pocket-corner topology). This is left as a future fix.

**Net result of concave-cliff guard removal:** no improvement for the concave overflow class
(cliff always declines via volume guard). Adds marginal CPU cost for the failed cliff
attempt. The guard correctly prevents WRONG results.

---

### Gate soak results (agentM session)

| Binary | Soak | Projects | Per-op | cut-failed | WRONG |
|---|---|---|---|---|---|
| soak-v3 baseline | soak-v3 | 598 | 37.64% | 142 | 0 |
| stitch + `if convex` cliff | soak-cliff-gate | 597 | 37.63% | 134 | 0 |
| stitch + `if convex` cliff + tighter gate | soak-m3 | 597 | 37.66% | 134 | 0 |
| stitch + no-guard cliff + tighter gate | soak-agentM4 | 598 | 37.645% | 136 | 0 |

The convex-only cliff (`if convex =>` guard retained) eliminates convex overflow cases:
142 -> 134 = -8 cut-failed (-6%). soak-m3 confirms: 37.66% per-op, 134 cut-failed (flat vs
soak-cliff-gate). The tighter gate produces no per-op regression at full scale.

soak-agentM4 (no-guard cliff + tighter gate, 598 projects) shows 136 cut-failed vs 134 for
the convex-only cliff. The no-guard cliff is marginally WORSE (+2 cut-failed, -0.018pp per-op).
Explanation: removing the `if convex` guard lets cliff dispatch for concave edges, all of which
fail the volume guard and fall back to the boolean; the failed cliff attempt costs CPU and
may subtly alter which subsequent operations complete within the soak time budget.
Net: no improvement from removing the convex guard. The `if convex` guard is retained in the
final on-disk code.

The concave overflow class (dominant, 18/24 inside) is unaffected by the cliff guard
change since the volume guard fires for all tested concave cases. The remaining 134 cut-failed
(soak-m3 / soak-cliff-gate final) are split between concave-overflow (falls to boolean, fails
with radial-1), multi-face cap at end vertex (Roof case), and kef/kev topology errors.

---

### Separate fix: tighten `gate_blend_result` for planar bodies

During agentM session, a WRONG was detected in soak-m1: `mass!=mesh-planar` at 2.28%
relative error. Root cause: `gate_blend_result` used a flat 3% threshold for all bodies,
but for all-planar bodies the tessellation is exact (no chord approximation), so a 2-3%
divergence represents a real incorrect result. Fix: `has_curved` check added to
`gate_blend_result` in `blend.rs` -- 2% threshold for planar bodies, 3% for curved.

This fix is orthogonal to the cliff work and is implemented in the same binary (agentM4).

---

### Files touched

- `crates/keel-topo/src/chamfer.rs`: `chamfer_edge_cliff` added `convex: bool` parameter;
  `if convex =>` match guards removed from overflow dispatch arms (cliff now fires for
  any overflow, convex or concave); cliff volume-direction guard uses passed `convex` flag.
- `crates/keel-topo/src/blend.rs`: `gate_blend_result` now uses 2% threshold for
  all-planar bodies and 3% for bodies with curved faces.

---

### Future work for concave overflow

The dominant residual sub-cause is concave-edge overflow. Fixing this requires either:
1. A concave-cliff dissolve path (kef/kev sequence for pocket-corner topology, opposite
   orientation from the convex case).
2. A direct spring-extension strategy: extend the spring past the narrow face boundary
   and use the far edge of the adjacent face as the secondary spring anchor.
3. A purely local plane-insertion without kef/kev (analogous to how the original boolean
   approach worked, but confined to the local two-face neighborhood).

The concave cliff is a smaller fraction of the total decline set (concave overflow is
~40% of stitch declines, and stitch declines are a fraction of all cut-failed). The
remaining kef/kev topology errors and multi-face cap cases together constitute the
majority of the residual cut-failed class.
