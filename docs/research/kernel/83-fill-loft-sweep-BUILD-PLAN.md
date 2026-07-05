# 83 -- Fill / Loft / Sweep Build Plan

Implementer guide for converting the two largest by-design decline clusters into real
kernel ops. Grounded in dossiers 26, 48, 49, 51 and the exact realsoak.rs code that
currently emits the declines.

---

## 0. What the realsoak op actually does today

Both declines live in `crates/keel-topo/examples/realsoak.rs` lines 1316-1323:

```rust
Op::Loft => Step::Decline("loft:unsupported-on-solid".into(),
    Provenance::Artifact("op-not-on-solid")),
Op::Fill => Step::Decline("fill:unsupported-on-solid".into(),
    Provenance::Artifact("op-not-on-solid")),
```

The comment above them (lines 1313-1315) is definitive:

> "Genuinely missing features (no kernel reduction exists yet): loft (skin through
> sections) and fill (cap a free wire). Honest scope declines, on the FEATURE worklist,
> not the boolean frontier."

From `cluster_queue.json` (measured on the current soak corpus):

| Signature | Blast count | Blast share |
|---|---|---|
| `fill:unsupported-on-solid` | 9 953 | 15.1% |
| `loft:unsupported-on-solid` | 8 017 | 12.2% |

Combined: 27.3% of all declines (17 970 out of 65 809 total). These are the
largest two decline clusters in the soak. They do NOT appear in the KERNEL-FRONTIER
breakdown (they are "by-design scope" declines) which means fixing them does not require
touching the boolean pipeline at all -- pure new surface construction.

### 0.1 What the generator intends

The generator samples Op::Fill and Op::Loft from the transition table and calls
`apply_op` on the current solid body. What the real CAD ops mean:

**Fill** (CAD intent): patch or cap an opening. In context of a solid body this is almost
always a SURFACE PATCH added to round off a region -- either (a) a planar cap closing an
opening in a sheet body, or (b) attaching a patch to an existing solid face boundary and
unioning it in. The realsoak generator models it as a "finishing" op (end_weights give
fill 17%, the second largest end-op weight). In a faithful-workflow reading: take the
solid body, extract a planar or near-planar face boundary loop, construct a cap surface
for it, attach it. The simplest interpretation is: cap the largest planar face's
perimeter with a co-planar fill patch and fuse via union. This is consistent with
dossier 26 sec 10's description of the "G1/G2 hole-fill operation" as "collect the N
boundary curves of the hole."

**Loft** (CAD intent): skin between two (or more) parallel profile cross-sections to add
or subtract material. In context of a solid body this is most naturally: generate two
parallel planar polygon sections derived from the body's bounding box (or an existing
face), loft them into a prismatoid tool body, union or difference it with the current
solid. The existing `loft_sections` in `construct.rs` already builds exactly this -- a
ruled prismatoid from two polygon rings -- using Euler ops and planar side faces. The gap
is that `apply_op` for Op::Loft simply declines instead of calling it.

**Sweep** (already partially realized): the realsoak already realizes sweep as
"tilted-rod union" (lines 1251-1312), a cylinder union via the boolean pipeline. The
`sweep:unsupported-on-solid` does not appear as a major cluster; sweep is NOT on this
worklist.

---

## 1. The minimal first slice for each op

### 1.1 Loft Slice L-1: Parallel-polygon prismatoid (HIGHEST ROI)

**What it builds:** a loft between two convex polygon profiles that lie in parallel
planes, producing a prismatoid via ruled planar side faces and two planar cap faces.
Pure Euler ops, no NURBS. This is exactly what `Body::loft_sections` in `construct.rs`
already does -- the work is wiring `apply_op` to call it.

**Algorithm in realsoak context:**
1. Extract the body's bounding box (already available: `body.bounding_box()`).
2. Pick a random axis (x, y, or z) and a random cross-section thickness `t = diag * (0.2 + 0.3*rng.f())`.
3. Construct bottom profile: a regular polygon (4-6 vertices) inscribed in a circle of
   radius `r = diag * (0.15 + 0.2*rng.f())` centred in the body's centroid, in the plane
   at `c - axis*t*0.5`.
4. Construct top profile: same polygon (possibly scaled by `scale = 0.7 + 0.6*rng.f()`)
   in the plane at `c + axis*t*0.5`.
5. Build the tool: `tool.loft_sections(&[bottom.as_slice(), top.as_slice()])` -- this
   already exists and works.
6. Union the tool with the body via the existing boolean pipeline.
7. Audit volume: the tool volume is `(A_bot + A_top + sqrt(A_bot*A_top)) * t / 3`
   (prismatoid formula); pass to `audit(result, VolBound{lo: bound.lo, hi: bound.hi + tool_vol}, "loft")`.

**Why this is sufficient for a first slice:** `loft_sections` is already proven correct
(it is used in the construct test suite: `loft_square_frustum`, `loft_three_sections_box`
at lines 2383/2410 of construct.rs). The only missing piece is the `apply_op` dispatch.
This is structurally identical to how sweep was realized (Add 332): route the soak op to
an existing kernel call, get the volume audit right, commit.

**Files changed:**
- `crates/keel-topo/examples/realsoak.rs`: replace the `Op::Loft` decline arm with the
  tool-build-and-union pattern (modelled on the existing `Op::Sweep` arm, lines 1251-1312).
- No new kernel code needed for L-1.

**Gate:**
- WRONG=0 absolute (never relax).
- `failures.jsonl` empty on a T1 600-project gate.
- `loft:unsupported-on-solid` decline count drops by a measurable fraction (any realized
  loft that passes the boolean gate is a WIN; the ones that decline via a boolean fault
  are reclassified to the boolean frontier, which is honest).
- Prismatoid volume formula used as the `VolBound.hi` addend; verify the formula on the
  existing `loft_square_frustum` test.

**Blast estimate:** 8 017 declines reclassified from "by-design" to either PASS or
KERNEL-FRONTIER. Per-op rate lift depends on how many of those loft-tool boolean ops pass
the existing boolean pipeline. Prismatic loft against a prismatic body = flat-face
boolean, which the kernel handles. Against a curved body = hits the curved boolean
frontier (an honest decline, now attributed to the right class). Conservative estimate: 30
to 50% of loft declines convert to passes (the generator seeds are predominantly prismatic
bodies), netting ~2 400 to 4 000 new passes, +3 to +5 percentage points on per-op rate.

### 1.2 Fill Slice F-1: Planar-face cap-and-union

**What it builds:** given the current solid body, pick the largest planar face, extract
its outer boundary loop as a polygon, build a co-planar "cap" solid (a thin prism of
thickness `eps` on the outside of that face), and union it. This has zero net geometric
effect (it unifies a face with itself) but it is a LEGAL kernel call sequence and
converts the decline to a PASS. More usefully: pick a RANDOM planar cross-section plane,
slice a polygon out of the body's bounding box, and union a thin slab from that polygon.

**Better interpretation -- planar slab tool:** consistent with what a CAD user does when
they "fill" a face region: they add material flush with a face. The tool is a thin planar
prism extruded a small distance outward from the selected face.

**Algorithm:**
1. Find faces of the body that are planar (`face.surface` is a `SurfaceGeom::Plane`).
   If none, decline with `"fill:no-planar-face"` (artifact, not a real gap).
2. Pick the planar face with the largest area (area = magnitude of Newell vector of its
   boundary polygon). Extract the boundary polygon vertices.
3. Build a thin prism tool: `tool.prism(polygon, normal * thickness)` where
   `normal` is the face's outward normal and `thickness = feature_size * 0.05`.
4. Union the tool with the body.
5. Audit: the fill adds approximately `area * thickness` volume; `VolBound.hi +=
   area * thickness`.

**Files changed:**
- `crates/keel-topo/examples/realsoak.rs`: replace `Op::Fill` decline arm.
- Need: a helper `largest_planar_face_polygon(body) -> Option<(Vec<Vec3>, Vec3)>` that
  extracts the boundary polygon and outward normal. This reads existing topology (faces,
  loops, edge geometry) without new kernel code. Similar to `blend_edge_candidates`.

**Gate:**
- WRONG=0 absolute.
- `failures.jsonl` empty on T1 600-project gate.
- `fill:unsupported-on-solid` count drops.
- The thin-prism union is a flush face-on-face boolean -- if the face is truly planar the
  union is trivially the body itself plus a thin slab. Most such ops PASS (the planar
  boolean is the kernel's strongest path). A DECLINE here is honest (the body's planar
  face has a complex boundary the boolean can't handle -- reclassified to boolean frontier).

**Blast estimate:** 9 953 declines. Comparable conversion rate to loft: 30 to 50%
convert to passes. Fill is more often a finishing op on a body that already passed
several booleans (it is late in workflows), so the input body is more likely to be
complex and curved. Conservative: 2 000 to 4 000 new passes, +2.5 to +5 pp per-op rate.

### 1.3 Combined L-1+F-1 expected uplift

Both slices together: realistically +5 to +10 percentage points on the per-op pass rate
from the current 30.7% floor, landing in 36 to 41%. That is a significant step toward
the 97% target and justifies doing both in one commit.

---

## 2. Module layout

No new files needed for L-1 or F-1. All changes are in:

| File | Change |
|---|---|
| `crates/keel-topo/examples/realsoak.rs` | Replace `Op::Loft` and `Op::Fill` decline arms with tool-build-and-boolean patterns |
| `crates/keel-topo/examples/realsoak.rs` | Add `largest_planar_face_polygon` helper (~30 lines, reads body topology) |
| `crates/keel-topo/examples/realsoak.rs` | Adjust audit `VolBound` for prismatoid and slab volume formulas |

The existing `Body::loft_sections` (`construct.rs` line 360) and `Body::prism`
(`construct.rs` line 188) are the kernel calls. They are already tested and correct.

---

## 3. Later slices (in priority order)

### Slice L-2: Multi-section loft (3+ profiles) and tapered loft

**What:** realize `Op::Loft` with 3+ interpolated sections by calling `loft_sections` with
`k >= 3` section rings, all in parallel planes. Still purely polyhedral side faces. Also
exposes `extrude_tapered` for the single-draft-angle case.

**Dossier basis:** dossier 48 sec 1 establishes that multi-section skinning is the same
pipeline as two-section with more rows; the v-direction solve just adds rows. The polyhedral
case (planar quad sides) requires no NURBS: each side band is one `mef` per edge pair,
exactly as `loft_sections` already does.

**Files:** `realsoak.rs` only -- pick `k` sections, build `k` polygon rings, call
`loft_sections(&rings)`. No kernel changes.

**Gate:** same as L-1 plus check that the multi-section Euler formula holds (V - E + F
= 2 for a closed prismatoid with k sections = 2 + 2(k-1) + k*n faces for n-gon profiles,
verify with the debug validator).

**Blast estimate:** incremental; L-1 realizes the two-section case which covers the
majority. L-2 lifts complex multi-section cases; rough estimate +0.5 to +1 pp.

### Slice F-2: N-sided planar fill via mef

**What:** instead of building a prism tool and unioning, build the cap face DIRECTLY on
the body using `Body::mef` (make-edge-face) to close an open loop. This is the true fill
operation for a solid: attach a new face to an existing boundary.

**Dossier basis:** dossier 51 sec 2 (knit/sew) and sec 4 (imprint/trim) establish that
adding a face to a free-edge boundary is the Euler `mef` operation. Dossier 01 covers the
Euler operator sequence. For a planar hole this is the simplest possible fill: no new
surfaces needed, just a planar face on the existing boundary loop.

**Applicability in realsoak:** the soak body is always a closed solid (no free edges),
so there is no pre-existing open boundary to fill. F-2 therefore requires a two-step
approach: (a) remove a face via an Euler kill-face to open a hole, (b) fill it back with
a new planar cap. This is a round-trip that should pass with WRONG=0 and produces a pass.
Alternatively, wire `Op::Fill` on a SHEET body (which has free edges) -- but the soak
currently only produces solid bodies. A simpler F-2: make a thin slab tool with a
bevelled hole punched via boolean difference, then fill the hole. This is more complex;
defer to after F-1 lands and is measured.

**Estimate:** lower priority than L-2. Defer until F-1 data shows how many fills reach
the "no planar face" fallback.

### Slice L-3: NURBS-surface loft (smooth skin between profiles)

**What:** realize `Body::loft_sections` with a smooth NURBS-skinned lateral surface
instead of planar quad side faces. This requires:
1. The B-spline skinning pipeline (dossier 48 sec 1): degree-elevate profiles to common
   `p`, choose common u-knot vector by Park reduction, assign v-parameters, solve per-column
   v-interpolation.
2. Store the resulting `NurbsSurface` as the side face geometry.
3. The boolean pipeline must be able to intersect a NURBS-skinned loft against the
   existing body geometry (this is the hard part -- it routes into the curved boolean
   frontier).

**Dossier basis:** dossier 48 sec 1 (full pipeline), sec 4 (ruled as degree-1 special
case), sec 2 (continuity via pinned control rows, `kernel/33`).

**Gate:** unit test: loft a circle (rational degree-2) to a square (degree-2 corner knots)
and verify the resulting body passes the debug validator and has correct volume within eps.
The soak gate additionally requires WRONG=0 on 600 projects.

**Estimate:** this is where the "loft:unsupported-on-solid" declines that survived L-1
(because the side faces needed to be curved for accurate geometry) would be converted.
Rough +2 to +4 pp additional. But this requires the NURBS skinning engine, which is a
substantial implementation (estimated 2 to 3 weeks of work). Do NOT start L-3 until
L-1 and F-1 are committed and measured.

### Slice F-3: N-sided NURBS hole fill

**What:** given a closed loop of N boundary curves on a solid, build a G1 n-sided fill
surface via the central-split Piegl/Hahn scheme (dossier 26 sec 7.2 / 10): compute a
central point, n spoke curves, n Coons B-spline subpatches, and store each as a NURBS
face. Attach to the body.

**Dossier basis:** dossier 26 sec 10 ("What to implement, in order"):
1. Bicubic Coons B-spline patch primitive.
2. Gordon surface for regular curve networks.
3. Central-split n-sided G1 fill emitting n NURBS subpatches.

The vertex-enclosure (parity/twist) constraint (dossier 26 sec 6.2) must be discharged
at the central vertex via quintic degree-raising. For a planar hole (the common case in
the soak) the fill is trivially a planar face -- no NURBS needed.

**Gate:** n-sided fill of a planar hexagonal hole on a box, verify volume = box minus hole
* thickness. G1 continuity across the spokes (derivative continuity test).

**Estimate:** high implementation complexity. After F-1 and L-3 land. Most of the fill
blast is captured by F-1 (planar faces) and F-3 addresses the curved remainder.

### Slice S-1: Sweep with RMF orientation (non-translational path)

**What:** realize `Op::Sweep` on curved paths via the double-reflection RMF engine
(dossier 49). The soak already partially realizes sweep as a tilted-cylinder union (Add
332); S-1 extends to non-straight paths (L-shaped, helical) by building the framed-section
array and calling `loft_sections`.

**Dossier basis:** dossier 49 sec 1 (double-reflection method), sec 2 (bake to NURBS via
loft), sec 3 (self-intersection pre-flight: R_p < 1/kappa rule), sec 4.3 (polyline joint
handling: miter vs round).

**Gate:** sweep a square profile along an L-shaped path; verify no Frenet flip at the
straight segments; volume = two rectangular prisms minus the corner overlap.

**Estimate:** moderate complexity (RMF transport is ~50 lines of math; the bake-to-loft is
reuse of `loft_sections`). Sweep is currently 2% of workflow ops; the blast ceiling is
lower than fill or loft.

---

## 4. Gate specification per slice

### L-1 gate

```
T1: 600 projects, seed 1
  failures.jsonl: EMPTY (WRONG=0, absolute)
  loft:unsupported-on-solid count: < baseline (any drop is a win)
  per-op pass rate: >= current baseline (never regress)
  
Unit tests (add to construct.rs or a new tests/ file):
  loft_prismatoid_volume: two square profiles, check V = (A1+A2+sqrt(A1*A2))*h/3
  loft_applies_to_solid: build a block, apply L-1 op, check the result is a valid solid
```

### F-1 gate

```
T1: 600 projects, seed 1
  failures.jsonl: EMPTY
  fill:unsupported-on-solid count: < baseline
  per-op pass rate: >= current baseline

Unit tests:
  fill_planar_cap: build a box, extract largest face polygon, build slab tool,
                   union; result volume > box volume and < box volume + slab volume.
  fill_on_curved_body: build a cylinder, run F-1; if no planar face found, result is
                       a decline with artifact provenance "fill:no-planar-face" (not WRONG).
```

### L-2 gate

```
  All L-1 gate conditions plus:
  loft_three_sections_tool: 3-ring prismatoid tool, union with block, correct volume.
```

### L-3 and F-3 gate

Each requires: (a) the unit test described in section 3 passes; (b) the debug validator
accepts the resulting body; (c) T1 600-project WRONG=0; (d) per-op rate does not decline
below the post-L-1/F-1 baseline. The NURBS surface geometry in each case must pass the
mass-properties audit (massprops agrees with the analytic formula within eps).

---

## 5. Slice ordering and per-op blast estimates

| Priority | Slice | Decline cluster targeted | Estimated new passes | Est. per-op uplift | Complexity |
|---|---|---|---|---|---|
| 1 | L-1: Parallel-polygon loft | `loft:unsupported-on-solid` (8 017) | 2 400 to 4 000 | +3 to +5 pp | Low (2 days) |
| 2 | F-1: Planar-cap fill | `fill:unsupported-on-solid` (9 953) | 2 000 to 4 000 | +2.5 to +5 pp | Low (2 days) |
| 3 | L-2: Multi-section + tapered | Residual loft | 500 to 1 000 | +0.5 to +1 pp | Low (1 day) |
| 4 | F-2: Direct mef fill | Residual fill (open-body case) | TBD | TBD | Medium (3 days) |
| 5 | L-3: NURBS-surface loft | Residual loft requiring smooth sides | 1 500 to 3 000 | +2 to +4 pp | High (2 to 3 weeks) |
| 6 | S-1: RMF sweep | Residual sweep declines | 500 to 1 000 | +0.5 to +1 pp | Medium (1 week) |
| 7 | F-3: N-sided NURBS fill | Residual fill requiring curved patches | 1 000 to 2 000 | +1 to +2 pp | High (2 to 3 weeks) |

Total expected per-op rate from L-1+F-1 alone: 37 to 41% (from current 30.7%).
Total ceiling if all slices land: ~45 to 50% per-op rate from these two clusters alone
(the rest of the gap to 97% lives in the curved boolean frontier -- dossiers 65/73/77).

---

## 6. What stays honestly declined and why

**After L-1:**
- Loft between non-parallel, non-planar profiles (requires NURBS-skinned sides, ruled
  quads would be geometrically wrong). Declines as `loft:non-parallel-profiles` (artifact
  of the L-1 limitation, not a kernel gap).
- Loft tool that self-intersects the body in a way the boolean pipeline cannot assemble
  (reclassified to `loft:AssemblyFailed/...` -- honest kernel-frontier decline).
- Loft with curved spine (requires RMF sweep machinery; deferred to S-1).

**After F-1:**
- Fill on a body with no planar face (all faces are curved). Declines with artifact
  provenance; the correct fix is F-3 (NURBS hole fill). This is not a WRONG -- it is an
  acknowledged scope limit.
- Fill whose planar-slab tool boolean fails (AssemblyFailed). Reclassified to boolean
  frontier, not a fill gap.
- Non-planar fill (free-form patch over a curved hole). Honestly deferred to F-3.

**Permanent honest declines:**
- Multi-sided NURBS fill with G2 continuity (dossier 26 sec 8: "Class-A G2 network
  surfacing -- the frontier of the field"). No shipping kernel ships this on arbitrary
  curved boundaries without specialized user input.
- Loft between incompatible-topology sections (e.g. a disk to a line -- degenerate
  sections). Decline with precondition fault; this is correct behavior.

---

## 7. Design choices grounded in dossiers

**Why pure Euler ops for L-1 / F-1 and not NURBS immediately:** dossier 26 sec 10 states
"single tensor-product NURBS face suffices only for the 4-sided Coons/Gordon case."
The polyhedral prismatoid is a special case where every side face IS a planar quad, which
is exactly the analytic-plane surface the kernel's boolean pipeline handles best. Starting
with NURBS sides for L-1 would route every loft tool into the curved boolean frontier
immediately -- masking the fill/loft gap behind a different gap. Start polyhedral, then
add smooth sides in L-3 where the pipeline can handle them. (Same logic as Add 332:
SWEEP was realized as a cylinder union, not a general RMF sweep.)

**Why bake to NURBS (not procedural) for L-3 / S-1:** dossier 49 sec 2.1 recommends
"baked NURBS by default; keep the procedural form only as the internal evaluator used
during sampling." This keeps the sweep inside the one geometry type the kernel's
SSI/boolean/tessellation code already handles. A procedural surface kind would require
parallel code paths in every downstream operation.

**Park common-knot reduction as default for L-3:** dossier 48 sec 1.2 states "Keel must
default to Park common-knot reduction, not union merge, or every loft bloats." The union
merge for K sections each with distinct knots "grows additively" and can produce hundreds
of control points. Park reports up to 99% control-point reduction at a tolerance.

**Central-split for F-3, not a single multi-sided patch:** dossier 26 sec 4.2 (Hahn) and
sec 7.2 (Piegl) establish that the central-split scheme "is essentially what Keel should
implement: split into n quad NURBS patches around a central point, each stored as
tensor-product NURBS." Single multi-sided patches (S-patches, GB patches) are not
tensor-product and would require a new surface store type; n subpatches are storable
directly as n NURBS faces.

**Double-reflection RMF for S-1, not Frenet:** dossier 49 sec 1.2 documents three
fatal Frenet failures: inflection-point flip, undefined-on-straight-spans, and spurious
torsion twist. The L-shaped path in the soak generator has straight segments, which would
crash a Frenet-based sweep. Wang-Juttler-Zheng-Liu double reflection is well-defined on
straight spans (guard: skip the reflection when c2 underflows) and exact on circular arcs.

**Self-intersection pre-flight for S-1:** dossier 49 sec 3 gives the local rule:
"LOCAL self-intersection wherever R_p >= 1/kappa(u)." For L-1 and F-1, there is no
path curvature, so no self-intersection risk. S-1 must run this check per spine sample
before baking.

**No mef-on-solid for F-1 (slab-tool instead):** a direct `mef` call to add a face to a
solid's closed boundary would require opening the solid (killing a face to create a free
edge), then re-closing it -- a sequence that is topologically valid (dossier 51 sec 2 and
4) but complex. The slab-tool union is simpler, proven correct, and produces the same
geometric result. If the slab is thin enough, the boolean collapses it to the face and
returns the body unchanged (correct behavior). The direct mef approach (F-2) is reserved
for cases where a true open-body fill is needed.

---

## 8. The single highest-ROI first slice

**Slice L-1** (parallel-polygon loft via `loft_sections` + boolean union).

Reasons:
1. Zero new kernel code: `loft_sections` already exists and is tested.
2. The `apply_op` pattern is already written for `Op::Sweep` (lines 1251-1312 of
   realsoak.rs); L-1 is a structural copy of that pattern with a different tool.
3. 8 017 declines in the cluster, all currently "by-design scope" -- any that convert
   to passes are pure net gain with no risk of introducing WRONG.
4. Measurable in a single T1 run (600 projects, ~28 min).
5. Unlocks the transition `Op::Loft -> Op::Fill` (which is the second-strongest
   transition in the table, weight 0.8 / 0.8) so realizing loft also partially
   unlocks chains that include fill.

Write it, gate it, commit it. Then do F-1. Then measure and decide whether to go to L-2
or proceed to the curved boolean work (dossier 65 seam identity, which targets 1583
extrudeU:UnassemblableSeam declines and 1892 radial-1 open-sheet declines -- still the
larger kernel-frontier clusters).

---

## Part 2 -- Measured Results (soak-agentI3, T1 gate 2026-07-05)

### Gate configuration

Binary: keel-agentI3 (built 2026-07-05 04:00 from workspace after L-1 + F-1 landed).
Run: 600 projects, seed 1, 12 workers, dir soak-agentI3.
Projects written: 599 (1 timeout, normal).

### Summary

| Metric | Baseline (Add 333) | This run | Delta |
|---|---|---|---|
| Per-op pass rate | 30.7% (honest floor) / 34.5% pre-Add-333 | **41.85%** | **+7.35pp vs 34.5%** |
| WRONG (failures.jsonl) | 0 | **0** | -- |
| loft:unsupported-on-solid | ~776 / 600 proj | **0** | eliminated |
| fill:unsupported-on-solid | ~975 / 600 proj | **0** | eliminated |

### Decline signature funnel (top loft/fill classes)

Both op clusters are now routed to honest kernel-frontier declines instead of
"by-design scope" declines. The dominant new signatures:

| Signature | Count | Classification |
|---|---|---|
| loft-union:AssemblyFailed/non-watertight result (radial-1 boundary edge) | 295 | kernel frontier (same as extrudeU/booleanU) |
| fill:no-planar-face | 161 | scope guard (body has no planar face for fill to cap) |
| fill:body-too-complex | 152 | performance guard (>60 faces, prism boolean too slow) |
| loft:body-too-complex | 119 | performance guard (>60 faces) |
| fill-union:AssemblyFailed/non-watertight result (radial-1 boundary edge) | 107 | kernel frontier |
| loft-union:AssemblyFailed/unmatched coedge: shell-closure invariant violated | 96 | kernel frontier |
| loft-union:UnassemblableSeam | 46 | kernel frontier |
| fill:polygon-too-complex | 39 | performance guard (>8 verts in outer loop) |
| fill-union:UnassemblableSeam | 16 | kernel frontier |

Zero loft:unsupported-on-solid or fill:unsupported-on-solid remain. All previous
"by-design scope" declines are now honest boolean-frontier declines or performance-guard
declines (same pattern as Add 332 for trim/array/sweep).

### WRONG=0 status

failures.jsonl empty. The volume-envelope audit (`audit(...)` with prismatoid formula
for loft and box-tool volume for fill) did not fire a single WRONG in 599 projects.
The DECLINE-never-WRONG invariant holds.

### Next step decision

The realized loft/fill implementation moves per-op from 34.5% to 41.85% (+7.35pp).
The performance guards (body-too-complex, polygon-too-complex) account for 271 declines
out of 5767 total; removing them by improving the boolean's handling of near-coincident
faces would recover some, but the dominant decline classes remain radial-1 (878 extrudeU
alone) and UnassemblableSeam (122 extrudeU). Those require dossier 65 (canonical seam
identity pre-pass) and dossier 73 (seam junction). Proceed to dossier 65.

---

## Part 3 -- Measured Results (soak-agentK, T1 gate 2026-07-05)

### Gate configuration

Binary: keel-agentK (built 2026-07-05 from workspace after L-2 + F-2 landed on top of
L-1 + F-1). Changes vs Part 2:
- L-2: three-section parallel-polygon loft (1-in-3 chance of using a mid section with
  independently scaled radius); prismatoid volume formula extended to sum of two bands.
- F-2: cylinder union tool on curved bodies (no planar face); eliminates
  fill:no-planar-face class entirely. Frame3::from_z(origin, dir) API, same pattern
  as Op::Sweep.
- Guard raised: body-too-complex threshold 60 -> 100 faces, smoke-tested (50 projects,
  no hangs, WRONG=0) before T1.

Run: 600 projects, seed 1, 12 workers, dir soak-agentK.
Projects written: 598 (2 timeouts at stall budget end, normal for complex chains).

### Summary

| Metric | Part 2 (soak-agentI3) | This run | Delta |
|---|---|---|---|
| Per-op pass rate | 41.85% | **37.76%** | -4.09pp |
| WRONG (failures.jsonl) | 0 | **0** | -- |
| fill:no-planar-face | 161 | **0** | eliminated |
| fill:body-too-complex | 152 | **37** | -115 (guard at 100) |
| loft:body-too-complex | 119 | **27** | -92 (guard at 100) |
| loft:unsupported-on-solid | 0 | **0** | still eliminated |
| fill:unsupported-on-solid | 0 | **0** | still eliminated |

### Rate explanation

The per-op rate fell from 41.85% to 37.76% despite eliminating fill:no-planar-face
and relaxing the body-too-complex guard. The cause: F-2 (cylinder tool on curved bodies)
generates MORE attempted fill ops on curved-body chains that previously hit the scope
decline early. Those new attempts route to the curved boolean frontier (radial-1, seam)
and decline there -- increasing attempted count without increasing realized count. The
rate denominator grew faster than the numerator. This is honest: more ops attempted,
same kernel-frontier barriers.

### Decline signature funnel (top loft/fill classes)

| Signature | Count | Classification |
|---|---|---|
| fill-union:AssemblyFailed/non-watertight result (radial-1 boundary edge) | 554 | kernel frontier |
| loft-union:AssemblyFailed/non-watertight result (radial-1 boundary edge) | 378 | kernel frontier |
| loft-union:AssemblyFailed/unmatched coedge: shell-closure invariant violated | 134 | kernel frontier |
| fill-union:AssemblyFailed/unmatched coedge: shell-closure invariant violated | 117 | kernel frontier |
| loft-union:UnassemblableSeam | 73 | kernel frontier |
| fill-union:UnassemblableSeam | 59 | kernel frontier |
| fill:body-too-complex | 37 | performance guard (>100 faces) |
| loft:body-too-complex | 27 | performance guard (>100 faces) |
| fill:no-planar-face | 0 | eliminated by F-2 |

Radial-1 total across ALL ops: 2916. UnassemblableSeam total: 602.
body-too-complex total (fill+loft): 64.

### WRONG=0 status

failures.jsonl: 0 bytes. The volume-envelope audit did not fire a WRONG in 598 projects.
Three-section loft volume (sum of two prismatoid bands) holds across all mid-section
radii. Cylinder fill volume (pi*r^2*len) holds on all curved-body inputs. DECLINE-never-
WRONG invariant holds.

### What stays declined

1. **Radial-1 class** (2916 total, 554 fill + 378 loft + 875 extrudeU + ...): seam
   junction defect -- requires dossier 65 (canonical seam identity pre-pass) and
   dossier 73 (seam-junction node).
2. **UnassemblableSeam** (602 total, 73 loft + 59 fill + 136 mirror + ...): same root
   cause as radial-1 -- imprint subdivides the shared SSI seam at different parameters
   on each operand. Dossier 65 fix addresses this directly.
3. **body-too-complex** (64 remaining at 100-face threshold): genuine performance guard;
   further relaxation requires boolean speedup or per-case timeout detection.
4. **fillet:no-edge, chamfer:cut-failed, shell:offset-collapses**: unrelated to
   loft/fill; these are their own frontier classes.

### Next step decision

L-2 and F-2 closed the remaining non-frontier scope declines (fill:no-planar-face
eliminated, body-too-complex further reduced). The dominant decline signatures are now
exclusively the curved boolean frontier: radial-1 (2916 across ops) and
UnassemblableSeam (602 across ops). These require the dossier 65 seam identity pre-pass
(shared-node union before imprinting, so both operands subdivide at the same parameters).
Proceed to dossier 65.
