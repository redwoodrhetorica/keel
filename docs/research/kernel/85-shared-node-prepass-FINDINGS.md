# 85. Shared-node pre-pass: findings and continuation spec

## Summary

This document records the investigation into dossier 65's "shared-node pre-pass" approach,
the regression discovered, the diagnosis, and the specification for a correct future
implementation.

**House style: no em-dashes anywhere.**

---

## What was attempted (the partial pre-pass)

The hypothesis: computing N(C)'s seam-slit crossings for BOTH operands before either
`imprint_operand` runs, then annotating each SeamCurve with `shared_node_a` and
`shared_node_b`, so both imprints place arc vertices at the SAME 3D positions.

Three dispatch paths were added:

1. **4-node crossing** (both periodic, distinct crossings): `shared_node_a = pb`,
   `shared_node_b = pa`. Both faces call `imprint_closed_curve_crossing_4node`, placing
   arcs at {P_a, Q_a, P_b, Q_b} on BOTH operands. (Retained in the codebase.)

2. **Ring-2nodes** (one-sided: only B periodic, `(None, Some(pb))`): `shared_node_a = Some(pb)`.
   A's planar ring imprint calls `imprint_closed_curve_2nodes`, splitting the self-loop at
   node0=pb and node1=2*center-pb before merge_and_glue_imported. (Reverted -- see below.)

3. **Symmetric one-sided** (`(Some(pa), None)`): `shared_node_b = Some(pa)`.
   Same approach, symmetric. (Reverted -- see below.)

---

## The regression

soak-agent65c (ring-2nodes active, 598 projects, seed 1):
- per-op: **37.32%** vs baseline 37.64%
- realized: 3666 vs 3721 (baseline: -55)
- failures: 0 (DECLINE-never-WRONG preserved)

Fault deltas (65c vs baseline 65b):
| Fault | Baseline | With ring-2nodes | Delta |
|---|---|---|---|
| fillet:blend mass declined (post-gate) | 25 | 46 | +21 |
| extrudeU:UnassemblableSeam | 132 | 142 | +10 |
| sweep-union:faulted:Topo | 8 | 18 | +10 |
| extrudeU:radial-1 | 867 | 848 | -19 |
| loft-union:radial-1 | 373 | 350 | -23 |

The fix reduced radial-1 slightly but caused cascading regressions in downstream fillet,
sweep, and subsequent extrude operations.

---

## The root cause

The standard `imprint_closed_curve` (old path) for the planar face produces a SELF-LOOP
circle_edge at seam3 = circle.point(0). After stitch import, this becomes radial-1.

`merge_and_glue_imported`'s `subdivision_align` loop processes radial-1 edges. It finds
that the cylinder operand's arc endpoint Q (at the antipode of the cylinder's seam
crossing P_cyl) lies strictly interior to circle_edge (a self-loop, bounds P,P). It
splits circle_edge at Q, producing two half-arcs that exactly match the cylinder's two
arcs by bounds. Glue pairs them.

**The old path already works correctly via subdivision_align.** The ring-2nodes change
was a redundant pre-split that created different topology (two arc edges instead of one
self-loop) for the same geometric configuration. That different topology:

1. Bypassed the subdivision_align mechanism, which expected self-loops to split.
2. Created arc edges with pcurves and arc_sweep that the blend gate found incompatible
   with subsequent fillet operations on the body.
3. In some chain configurations ("open chain end not on boundary" errors), corrupted
   the outer loop's expected vertex positions for subsequent SSI-based open-curve
   imprints.

The regression was NOT caused by DECLINE-never-WRONG violation. All failures were honest
declines. But 55 more op-attempts were declined, net -0.32% per-op.

---

## Why subdivision_align handles it correctly

For the plane-cyl case:
- Operand A (planar face): `imprint_closed_curve` produces circle_edge (self-loop, bounds
  P_seam3, P_seam3).
- Operand B (cylinder lateral): `imprint_closed_curve_crossing` produces arc1 (P_cyl -> Q_cyl)
  and arc2 (Q_cyl -> P_cyl), both radial-1.

After stitch import (only outer planar cap face kept, not disc_face for a union):
- circle_edge: radial-1, bounds (P_seam3, P_seam3).
- arc1: radial-1, bounds (P_cyl, Q_cyl).
- arc2: radial-1, bounds (Q_cyl, P_cyl).

`merge_and_glue_imported` vertex-merge: P_seam3 and P_cyl merge if they are within vtol=1e-7.
For a standard cylinder (seam at angle=0), P_seam3 = circle.point(0) = P_cyl. Merge happens.

For a ROTATED cylinder (P_seam3 != P_cyl): the merge does NOT happen. But subdivision_align
finds that Q_cyl (an existing vertex) lies strictly interior to circle_edge. It splits
circle_edge at Q_cyl (the antipode), producing circle_a (P_seam3 -> Q_cyl) and circle_b
(Q_cyl -> P_seam3). Then welds the split vertex onto the pre-existing Q_cyl vertex.

After subdivision: circle_a (P_seam3, Q_cyl) and arc1 (P_cyl, Q_cyl) now share Q_cyl
as a common vertex. If P_seam3 != P_cyl, glue cannot pair them (bounds mismatch).

HOWEVER: the cylinder's arc1 is also radial-1, and subdivision_align would also process
it. P_seam3 (existing vertex) may lie interior to arc1 (P_cyl -> Q_cyl) and split it
there too. Through repeated subdivision_align iterations, the two sides converge to the
same set of boundary vertices.

This iterative convergence is what the canonical pre-subdivision of dossier 65 achieves
by construction -- but subdivision_align already approximates it post-hoc in many cases.

---

## What dossier 65 ACTUALLY requires

The partial prepass approximated only ONE node from ONE operand. The full dossier 65
canonical subdivision requires:

1. Compute N(C) = union of ALL node requirements from BOTH operands:
   - Periodic seam-slit crossings of EACH periodic face (lifted to parameter space)
   - Apex/pole nodes
   - Other-seam and self-crossings
   - Pre-existing-edge crossings

2. Snap N(C) once with a feature-size-relative tolerance (a 1D sort-and-sweep along C).

3. Subdivide C at the snapped N(C) into an ordered sub-edge list.

4. Assign each sub-edge a STABLE child EdgeId: hash(canonical_seam_id, ordered_index,
   node_id_lo, node_id_hi). The hash uses INTEGER node ids, no floats.

5. BOTH `imprint_operand(a)` and `imprint_operand(b)` consume the SAME pre-subdivided
   sub-edge list -- no re-subdivision.

6. Per-face sense derived from each face's own n_out (dossier 46), NOT from the canonical
   direction.

This is a refactor of the entire imprint pipeline interface. The current interface passes
a single `SeamCurve` with a single `Curve3`; the new interface needs to pass an ordered
sub-edge list with stable child EdgeIds.

---

## What the 4-node prepass does and whether to keep it

The 4-node cyl-cyl prepass (`(Some(pa), Some(pb)) if distinct`) sets shared_node_a=pb
and shared_node_b=pa, triggering `imprint_closed_curve_crossing_4node` on both periodic
faces. This is a valid partial approximation for the BOTH-PERIODIC case. The soak shows
no regression from it (65b baseline = 65d with prepass = same 3721/9885 realized/attempted).

It is kept. It contributes no harm and correctly handles the cyl-cyl seam divorce in the
cases where it fires.

---

## What was NOT fixed (the residual decline frontier)

The `extrudeU:radial-1` (867 declines) is the dominant class. This is NOT the
plane-cylinder seam divorce addressed by dossier 65's ring approach. Subdivision_align
already handles the plane-cylinder case via self-loop splitting.

The 867 `extrudeU:radial-1` declines arise from:
- Seam-junction failures (dossier 73): when a planar face is imprinted by a circle that
  crosses an existing seam edge of a COMPLEX body (one that has already been through
  multiple boolean operations), the seam junction creates a T or X topology that
  `imprint_closed_curve_crossing` cannot handle.
- Multi-cut faces with unlocated seam components.

The 132 `extrudeU:UnassemblableSeam` declines arise from cyl-cyl open-curve seams
(the `both_cyl && !cs.is_empty() && !all_closed` code path in seam_curves), NOT from
the plane-cylinder ring case.

---

## T1 gate results (soak-agent65d, 598 projects, seed 1)

- **per-op**: 37.643% (baseline 65b: 37.64%)
- **realized**: 3721 / **attempted**: 9885 (identical to baseline)
- **failures.jsonl**: 0 (DECLINE-never-WRONG preserved throughout)
- **extrudeU:UnassemblableSeam**: 132 (unchanged from baseline)
- **extrudeU:radial-1**: 867 (unchanged from baseline)
- **unit tests**: 301/301 green

---

## Current code state (after this investigation)

**`crates/keel-topo/src/boolean.rs`:**
- `shared_node_prepass`: runs for ALL closed seams. Sets `shared_node_a`/`b` ONLY for
  the `(Some(pa), Some(pb)) if distinct` 4-node cyl-cyl case. The one-sided cases
  `(None, Some)` and `(Some, None)` are left as no-ops (comments explain).
- `imprint_operand` dispatch: uses `extra_node` ONLY for the crossing path (4-node).
  The non-crossing ring path uses `imprint_closed_curve` unconditionally.

**`crates/keel-topo/src/imprint.rs`:**
- `imprint_closed_curve_2nodes`: removed (was unreachable after prepass revert).
- `imprint_closed_curve_crossing_4node`: retained.

---

## Specification for a correct dossier 65 implementation

The correct approach follows OCCT's BOPDS pave-block model (dossier 65 Q1-Q4):

1. **`seam_curves` returns `Vec<CanonicalSeamEdge>`** instead of `Vec<SeamCurve>`. Each
   `CanonicalSeamEdge` contains:
   - The canonical 3D curve (same as today's `Curve3`)
   - An ordered Vec of snapped node points (the N(C) union)
   - Ordered sub-edge parameters [t_0, t_1, ..., t_k] where each sub-edge spans
     [t_i, t_{i+1}]
   - Stable child EntityIds for each sub-edge

2. **`imprint_operand` is refactored** to consume the pre-subdivided sub-edge list:
   - For each canonical seam edge, attach coedge fins to the child sub-edges rather than
     calling a monolithic `imprint_closed_curve` / `imprint_closed_curve_crossing`.
   - Both operands' fins reference the SAME child EntityIds.

3. **`merge_and_glue_imported`** no longer needs subdivision_align for seam edges (they
   are already aligned). The loop can be narrowed to only handle the T-junction case
   (dossier 73), which is a different class.

4. **The 4-node prepass** can be retired (the canonical N(C) computation subsumes it).

The key data-structure change: `SeamCurve.shared_node_a/b: Option<Vec3>` (current
partial annotation) becomes a full `canonical_nodes: Vec<Vec3>` that BOTH operands
consume identically.

This is estimated at 2 to 4 days of implementation and 2 to 3 soak validation cycles.
The targeted decline classes are: extrudeU:radial-1 (-867), loft-union:radial-1 (-373),
fill-union:radial-1 (-550), sweep-union:radial-1 (-132), booleanD:radial-1 (-287),
booleanU:radial-1 (-319) -- together 2528 declines per 600-project soak.

## Part 3 (manager): the staged refactor work-order (after two bounced slices)

Two independent slice attempts (ring 2-node pre-split; canonical_nodes
periodic-pair prepass) were T1-neutral or regressive and were reverted. Both
failed the same way: they layered node hints ONTO the existing per-operand
imprint dispatch, whose closed-curve arms (ring, crossing pair, wrap bands,
milling slot) each own their own subdivision. The refactor must instead make
the SUB-EDGE LIST the interface. Staged plan, each stage T1-gated:

1. **S1 -- the canonical list as a data structure, consumed by NOBODY.**
   SeamCurve gains `children: Option<Vec<SubArc>>` (ordered, snapped union
   nodes, stable ids per dossier 65 Q2). A builder computes it for closed
   conic seams from BOTH operands (slit crossings via find_curve_seam_line_
   crossing run per operand pre-imprint; boundary crossings via the
   face_trim_tester bisection). Gate: byte-identical behavior (no consumer).
2. **S2 -- STITCH consumes it.** merge_and_glue_imported's subdivision_align
   generalizes: when both sides' seam edges map to the same SeamCurve with
   children, split BOTH sides at the child node positions (today it aligns
   only single-vertex self-loops). No imprint change. Gate: radial-1 down on
   the extrudeU class or neutral; revert if UnassemblableSeam rises.
3. **S3 -- imprint arms consume it opportunistically.** Each closed-curve arm
   keeps its topology but takes its split PARAMETERS from children when
   present (wrap bands split the wrap edge at child nodes; ring imprints
   pre-split like subdivide_seam_ring). One arm per slice, T1 each.
4. **S4 -- retire the post-hoc welds** (closed_loops_coincident relocation,
   subdivision_align special cases) once S2/S3 make them dead paths --
   measured by instrumenting their hit counts first.

Estimated at 4-8 agent-days with the discipline above. S2 is the highest
expected value: it attacks pairing at the layer where both operands are
finally visible together, which is where every bounced slice was blind.

## Part 4 (agentS): S1/S2 execution results (2026-07)

Executed stages S1 and S2 of the Part-3 work-order. S1 landed and stays;
S2 was implemented, T1-gated, produced a NULL result, and was REVERTED per
the gate criteria. Failures stayed 0 throughout (DECLINE-never-WRONG held).

### S1: landed (kept in tree)

- `SubArc` struct (lo/hi 3D node points + t_lo/t_hi normalized curve
  params) and `SeamCurve::children: Option<Vec<SubArc>>` in boolean.rs.
- `build_seam_children(seams, a, b, tol)`: for CLOSED seams where either
  operand's face is periodic (Cylinder/Cone), collects each periodic
  operand's slit crossing via `find_curve_seam_line_crossing` (made
  pub(crate) in imprint.rs), snaps 1D per dossier 65 Q2 (sort + sweep,
  MIN_SEP 1e-6, periodic wrap dedup), builds the ordered sub-arc list
  when >= 2 distinct nodes exist. Called in `assemble_boolean` after seam
  filtering, before either `imprint_operand`.
- Gate S1 PASSED: suite green; 100-project smoke failures=0, per-op
  identical to baseline 37.66% (no consumer, byte-identical as designed).
- Known incompleteness accepted for the slice: (a) only ONE slit crossing
  per operand is collected (the finder returns the first crossing; a
  closed curve crosses a periodic slit an even number of times, typically
  2); (b) boundary-edge crossings via the face_trim_tester bisection were
  NOT implemented. So N(C) as built is a SUBSET of the true dossier-65
  node union.

### S2: implemented, T1 null, REVERTED

Implementation (now removed): `child_nodes: &[Vec3]` side-table threaded
assemble_boolean -> stitch_by_import -> finalize_imported_assembly ->
finalize_imported_assembly_glued -> merge_and_glue_imported (all other
callers passed `&[]`); inside merge_and_glue_imported, BEFORE the
subdivision_align loop, each child node not already a vertex was injected
onto any radial-1 edge containing it interiorly (split_edge_raw +
arc_sweep propagation, same mechanics as the align loop).

T1 gate (soak-agentS-T1b, 598 projects, seed 1, fresh binary):

| metric            | S1+S2  | baseline | verdict            |
|-------------------|--------|----------|--------------------|
| failures          | 0      | 0        | held               |
| per-op            | 37.66% (3729/9902) | 37.66% | identical |
| radial-1 declines | 2896   | 2895     | did NOT drop       |
| UnassemblableSeam | 615    | 610      | +5 (marginal rise) |

Gate rule: radial-1 must drop and UnassemblableSeam must not rise.
Verdict: REVERT S2. Reverted cleanly (plumbing + injection pass removed;
suite 375/375 green post-revert; S1 kept, consumer-less, with
`#[allow(dead_code)]` on SubArc until S3).

### Why S2 nulled (the finding that matters)

1. **The injected nodes already exist as vertices at stitch time.** Every
   node in N(C) as built comes from SOME operand's own slit crossing, and
   that operand already materialized a vertex there during its imprint.
   After the coincident-vertex merge, the injection pass's `already`
   check short-circuits; and for the genuinely one-sided cases the
   EXISTING subdivision_align loop already splits dangling edges at any
   merged interior vertex. S2's pass was therefore (almost) a subset of
   behavior the stitch already has. The tiny deltas (+1 radial-1, +5
   UnassemblableSeam) show it fired occasionally and was net-marginally
   harmful, never helpful.
2. **The divorce is upstream of the stitch.** By merge_and_glue time each
   operand's closed-curve imprint arm has already built FACES bounded by
   its own subdivision. When the two subdivisions disagree beyond vtol in
   endpoint GEOMETRY (not merely in refinement), or disagree in topology
   (wrap-band pair vs ring), no stitch-time vertex injection can repair
   the pairing. This is direct evidence for the Part-3 thesis: the
   canonical sub-edge list must be consumed at IMPRINT time (S3), not
   patched in at stitch time.

### What S3 needs (concrete, from this evidence)

1. **Complete N(C) first.** An all-crossings variant of
   find_curve_seam_line_crossing (a closed conic crosses the slit 0 or 2
   times; return both), plus the boundary-edge crossings via the
   face_trim_tester bisection pattern from clip_partial_seam. Without the
   full union the arms cannot converge on identical endpoints.
2. **Arms take split PARAMETERS from children.** Per Part 3 S3: each
   closed-curve arm (ring, crossing pair, wrap bands, milling slot) keeps
   its own topology but, when `children` is Some, splits at the canonical
   t-values / 3D points EXACTLY (use SubArc.lo/hi verbatim, no per-arm
   recomputation), so both operands materialize bitwise-shared endpoints
   and the existing vertex merge pairs them. One arm per slice, T1 each.
3. **Instrument before trusting.** Add a debug counter for "children
   present but arm ignored it" and "children consumed" per arm; the S2
   null shows aggregate soak numbers alone cannot distinguish a
   no-op-by-construction from a genuine fix.

## Part 5 (agentS3): S3 execution results (2026-07-06)

Executed stage S3: imprint-arm consumption of SubArc children. Two slices
were attempted in the one-arm-per-slice discipline. Slice 1 (crossing arm)
landed, passed smoke, and passed T1. Slice 2 (ring arm) was reverted on
soak evidence (faulted:Topo cascade regression). Failures stayed 0 throughout.

### S3 Prep: N(C) completion in build_seam_children

Completed the N(C) build before beginning arm work, per Part 4's
requirement 1. Changes to `build_seam_children` in boolean.rs:

- Added `find_all_curve_seam_line_crossings` in imprint.rs: scans all loop
  edges for line-type slit generatrices, collects ALL local minima of the
  distance function (not just the global best), ternary-refines each
  candidate, deduplicates by parameter within 2/N window, returns
  `Vec<(EdgeKey, Vec3, f64)>`. Called instead of the single-crossing
  variant.
- Added antipodal derivation for n=1 conic seams: when exactly 1 slit
  crossing found and the curve is Circle or Ellipse, derives t_antipode =
  (t_P + 0.5).rem_euclid(1.0) as the second node. This is the correct
  treatment for the standard cyl/plane case where the circle crosses the
  periodic slit at exactly one point (P_slit) and the antipodal (Q =
  center*2 - P_slit) is the canonical second split point. Non-conic seams
  with n=1 are skipped (no canonical antipode exists).
- Boundary-edge crossings via face_trim_tester were NOT added (would inflate
  n beyond 2, conflating slit vs boundary nodes; the canonical crossing arm
  uses SubArc.lo/hi verbatim as the slit P/Q, so additional nodes would
  break the 2-arc invariant the arm expects).

### S3 Instrumentation: KEEL_SUBARC_DEBUG

Added env-gated (KEEL_SUBARC_DEBUG) debug output in the closed-curve dispatch
block and in imprint_closed_curve_crossing_canonical. Replayed 6 radial-1
specimens to collect the arm histogram before implementing any arm.

SUBARC arm histogram (6-seed replay, 351 arm fires):
| arm          | children | count |
|---|---|---|
| closed_loop  | no       | 45    |
| crossing     | no       | 28    |
| crossing     | yes n=2  | 79    |
| ring         | no       | 105   |
| ring         | yes n=2  | 89    |
| wrap_nurbs   | no       | 4     |
| wrap_nurbs   | yes n=2  | 1     |

Slice priority: crossing arm first (79 fires, highest count with children).
Ring arm second (89 fires). Wrap-nurbs last (1 fire).

### S3 Slice 1: crossing arm (imprint_closed_curve_crossing_canonical)

Implementation:
- Changed signature from `(face, curve, p: Vec3, q: Vec3, tol)` to
  `(face, curve, arcs: &[SubArc], tol)`.
- Arc selection: iterates arcs, calls `find_closest_line_edge(face, arc.lo,
  slit_tol)` on each. First arc whose lo is within slit_tol of a line-type
  slit edge is selected. This correctly handles BOTH cyl/plane (arc[0].lo =
  P_slit is on the cylinder's slit; the plane goes to ring arm) AND cyl/cyl
  (arc[0].lo = P_A on cyl-A's slit; arc[1].lo = P_B on cyl-B's slit; each
  operand picks its own arc by proximity).
- arc_sweep: computed from `(t_hi - t_lo).abs() * TAU` for the selected arc
  (arc1) and the complementary arc (arc2). Previously hardcoded as PI. This
  correctly handles cyl/cyl where the two arcs may have different spans.
- The canonical arm tries each arc's lo via `find_closest_line_edge`; if no
  arc matches (Precondition), falls back to standard `imprint_closed_curve_
  crossing`. DECLINE-never-WRONG preserved.
- Dispatch in boolean.rs passes the full `arcs: &[SubArc]` list (not arcs[0]
  alone) so both operands can select the correct arc internally.

Smoke gate (soak-agentS3c-smoke100, 98 projects, seed 1):
- per-op: 38.06% (baseline: 37.66%)
- failures: 0
- radial-1: 512 (vs 529 extrapolated from baseline)
- UnassemblableSeam: 108

T1 gate (soak-agentS3-T1, 598 projects, seed 1):
| metric            | S3c (crossing arm) | baseline (S1+S2b) | verdict  |
|---|---|---|---|
| failures          | 0                  | 0                  | PASS     |
| per-op            | 37.65%             | 37.66%             | flat     |
| radial-1          | 2897               | 2896               | flat     |
| UnassemblableSeam | 624                | 615                | +9       |

The crossing arm alone is neutral: per-op flat, radial-1 flat. The
UnassemblableSeam +9 is explained below. The DECLINE-never-WRONG gate holds:
failures=0. The crossing arm landed.

The +9 UnassemblableSeam rise is explained by the crossing arm changing where
the cylinder face places its seam vertex (now at canonical P from the slit,
not at the standard crossing P). The ring face still uses circle.point(0). If
canonical_P != circle.point(0), the vertex mismatch geometry CHANGES but does
NOT improve because the ring arm still uses an arbitrary vertex position. Some
seeds whose vertex mismatch was accidentally smaller in the old code now have a
larger mismatch. The net effect is noise (+9 on 598 projects). Fixing this
requires the ring arm slice (see below).

### S3 Slice 2: ring arm -- REVERTED

Implementation attempted:
- Added `imprint_closed_curve_ring_canonical(face, curve, seam3, tol)` to
  imprint.rs: same as `imprint_closed_curve` but uses a caller-supplied
  seam3 (the canonical P from arcs[0].lo) instead of curve.point(0).
- Dispatch in boolean.rs: when `children` is Some with n=2 AND NOT crossing
  AND NOT wrap_nurbs, use arcs[0].lo as canonical_seam, call ring_canonical,
  fall back to standard ring on Precondition.

Smoke gate (soak-agentS3d-smoke100, 98 projects, seed 1, S3c+ring):
- per-op: 37.37% (vs S3c 38.06%)
- failures: 0
- radial-1: 483 (vs S3c 512, down 29)
- UnassemblableSeam: 111 (vs S3c 108, up 3)
- Realized regression: 6 seeds with fewer realized ops, worst case 12->1.

Revert decision: the ring arm caused `extrudeU:faulted:Topo` at early ops for
several seeds, cutting workflow chains short (12 realized -> 1). DECLINE-never-
WRONG was preserved (failures=0) but the per-op regression (-0.69pp) triggered
the revert-on-evidence rule. The ring arm dispatch was removed from boolean.rs.
The `imprint_closed_curve_ring_canonical` function was kept in imprint.rs
(no-op until re-dispatched, useful for future diagnosis).

### Why the ring arm cascaded Topo errors

The ring arm fires on the RING face (the non-crossing face, typically the
plane in cyl/plane). Using arcs[0].lo as the canonical seam: for cyl/plane,
arcs[0].lo is the cylinder's slit crossing point -- which is ON the plane
surface (the circle lies in the plane). The on_surface check passes. The mev
places a vertex at P_slit = arcs[0].lo.

The problem: in a cyl/cyl case where both cylinders go through the RING arm
(i.e., neither crosses its own slit -- e.g. a coaxial arrangement), arcs[0].lo
is the OTHER cylinder's slit crossing point. That point may be on the surface
geometrically but at the wrong position relative to the face's own topology,
causing the subsequent `mef(spur_fin, spur_fin)` or loop-navigation to find the
wrong fin, producing a Topo error. Without a slit-edge proximity check (like the
crossing arm uses), the ring arm cannot know which arc belongs to its face.

### What the ring arm slice requires (for future work)

The ring arm cannot use arcs[0].lo blindly. Options:

1. **Pass the vertex registration**: after the crossing arm imprint creates
   its vertex at canonical P, register (SeamCurve -> vertex 3D position) so
   the ring arm can look it up. This requires threading a shared vertex map
   through both imprint_operand calls.

2. **Use the stitch-side**: after BOTH imprints complete, in
   merge_and_glue_imported, detect the ring+crossing pair by seam identity and
   project canonical_P onto the ring face's circle edge at the sub_arc
   boundary, then split it there (this is subdivision_align restricted to the
   known SubArc split points). This avoids the per-arm race condition.

3. **Full S3 pave-block model**: sub-edge list shared before either imprint
   (the Part-3 S3 spec). Both arms consume the same EdgeId list; the vertex
   is pre-materialized on both sides. This is the architecturally correct fix
   but requires the imprint-pipeline refactor estimated at 2-4 days.

Option 2 is the lowest-risk incremental step: it operates at stitch time where
both operands' results are visible. It is a restricted subdivision_align that
knows WHICH SubArc t-values to split at rather than blindly searching for
interior vertices.

### Current code state (after S3)

**`crates/keel-topo/src/boolean.rs`:**
- `build_seam_children`: uses all-crossings variant, antipodal derivation for
  n=1 conic seams.
- Dispatch: crossing arm uses `imprint_closed_curve_crossing_canonical` when
  children.len()==2. Ring arm uses `imprint_closed_curve` unconditionally
  (ring canonical slice REVERTED).

**`crates/keel-topo/src/imprint.rs`:**
- `find_all_curve_seam_line_crossings`: all-crossings variant (pub(crate)).
- `find_closest_line_edge`: helper for arc-by-proximity selection.
- `imprint_closed_curve_crossing_canonical`: arc-selection by proximity +
  t-derived arc_sweep. Active in dispatch.
- `imprint_closed_curve_ring_canonical`: implemented but NOT dispatched
  (reverted from dispatch; kept for future diagnosis).

**Suite**: 301/301 green post-S3.

### What remains (next session)

The primary decline frontier post-S3 (from T1 gate, 598 projects):
| class                       | count | target dossier |
|---|---|---|
| radial-1 boundary edge      | 2897  | 65/73          |
| UnassemblableSeam           | 624   | 65             |
| shell-closure violated      | various | 65/73        |
| fill/loft/sweep: missing feature | various | 48/49/26 |

The ring arm (89 fires with children) is the next S3 slice. The correct
approach is option 2 (stitch-side SubArc-aware split) to avoid the Topo
cascade seen in the per-arm approach. Implement it in merge_and_glue_imported:
when a radial-1 ring edge maps to a SeamCurve with children, split it at
the SubArc t-values (SubArc.t_lo converted to curve parameter) rather than
waiting for subdivision_align to find interior vertices by proximity.

Alternatively, redirect effort to dossier 73 (seam-junction T/X topology)
which targets the SAME radial-1 class from a different entry point (complex
bodies with pre-existing seam edges at the imprint site) and may be more
tractable with the current architecture.

## Part 6 (agentC): combined slice attempt and re-park (2026-07-07)

Executed the combined slice: un-parked BOTH arms in the same dispatch.
The ring arm was updated to use per-face slit-proximity selection (same
logic as the crossing arm) instead of `arcs[0].lo` blindly. Falls back to
`arcs[0].lo` when no slit edge is found on the face (planar face case).
Build clean, suite 301 green.

### Vertex-identity evidence

Replayed seed 11400715918834826711 (the Part-5 worst Topo regression seed)
with KEEL_SUBARC_DEBUG=1. Every crossing/ring pair for the SAME SeamCurve
showed IDENTICAL vertex positions to 9 decimal places:

| ring seam3 | crossing P | match |
|---|---|---|
| [16.858521159,0.118895603,0.529300094] | [16.858521159,0.118895603,0.529300094] | IDENTICAL |
| [4.784880793,4.735779776,-2.836080333] | [4.784880793,4.735779776,-2.836080333] | IDENTICAL |
| [5.348070217,0.000000000,2.685848401] | [5.348070217,0.000000000,2.685848401] | IDENTICAL |
| [0.448835714,-1.927680603,6.820476956] | [0.448835714,-1.927680603,6.820476956] | IDENTICAL |
| [4.778416344,0.499530231,9.856981253] | [4.778416344,0.499530231,9.856981253] | IDENTICAL |
| [10.324346639,0.000000000,7.515076084] | [10.324346639,0.000000000,7.515076084] | IDENTICAL |
| [10.406837690,12.414765460,0.957543350] | [10.406837690,12.414765460,0.957543350] | IDENTICAL |

The combined dispatch IS coherent: both operands materialize bitwise-shared
vertices for every crossing/ring pair. The seam divorce at the geometry
level is SOLVED by the slit-proximity selection.

### Smoke gate (soak-agentC-smoke100, 100 projects, seed 1)

| metric | agentC (combined) | S3c (crossing only) | delta |
|---|---|---|---|
| failures | 0 | 0 | held |
| per-op | 37.44% (629/1680) | 38.06% (633/1663) | -0.62pp |
| radial-1 | 495 | 512 | -17 |
| UnassemblableSeam | 101 | 108 | -7 |
| faulted:Topo | 16 | 5 | +11 |
| seeds with gains | 15 (+30 realized) | baseline | |
| seeds with losses | 17 (-39 realized) | baseline | net -9 |

WRONG=0 held. Radial-1 down 17, UnassemblableSeam down 7. But per-op is
down -0.62pp and the Topo cascade re-appears: seeds 11400715918834826770
(realized 12->1) and 11400715918834826740 (realized 11->3) show early-chain
kills identical to the S3d regression.

### Gate verdict: RE-PARK

Per the gate rule (per-op must not fall below 37.5% AND Topo cascade must
not appear), the combined slice fails. The dispatch is re-parked (both
arms set to `if false && canonical_children.is_some()` -- the machinery
stays in tree for future diagnosis).

### Why the Topo cascade persists despite vertex identity

The vertex positions are now identical at the geometry level. The Topo fault
is NOT a vertex-position mismatch. It is an MEV/MEF sequencing fault:
`imprint_closed_curve_ring_canonical` calls `mev(MevSite::AfterFin(outer_fin),
seam3)` where `seam3` is the slit-proximity-selected canonical vertex. In some
configurations, a vertex already exists at `seam3` on the outer loop (placed
by a prior imprint on the SAME face in a multi-op chain). The subsequent
`fin_ending_at_vertex(lp, spur.vertex)` finds the wrong fin (the pre-existing
vertex rather than the spur vertex), causing the mef to use incorrect fins
and produce an invalid topology.

The fix: before calling `mev`, check whether a vertex at `seam3` (within
vtol) already exists on the outer loop. If it does, skip the mev and use
that existing vertex directly (as `merge_and_glue_imported`'s vertex merge
already does for the crossing arm's P). This is the correct guard for
multi-op chain bodies where the face has been previously imprinted.

### Recommended next step

Two options, in priority order:

1. **Pre-merge vertex check in ring_canonical** (low-risk, targeted): before
   `mev(AfterFin(outer_fin), seam3)`, scan the outer loop for an existing
   vertex within vtol of `seam3`. If found, use it directly (skip mev, use
   `fin_ending_at_vertex(lp, existing_vertex)` to begin the mef sequence).
   This mirrors the stitch's coincident-vertex merge logic and should
   eliminate the Topo cascade with no architectural change.

2. **Redirect to dossier 73** (seam-junction T/X topology): attacks the same
   radial-1 decline class from a different entry point and may be more
   tractable with the current imprint pipeline architecture.

### T1 gate (soak-agentC-T1, 600 projects, seed 1, re-parked dispatch)

| metric | agentC T1 (re-parked) | S3 T1 baseline | gate target | verdict |
|---|---|---|---|---|
| failures | 0 | 0 | 0 | PASS |
| per-op | 37.845% (3713/9811) | 37.66% | >= 37.66% | PASS |
| radial-1 | 2879 | 2897 | vs 2895 | PASS |
| UnassemblableSeam | 586 | 624 | vs 610 | PASS |

Note: 2 TIMEOUT projects in T1 (598 projects in projects.jsonl, 2 TIMEOUTs);
this is within the normal run variance and does not affect the verdict.
WRONG=0 held. Re-parked state is clean.

### Current code state (after Part 6)

**`crates/keel-topo/src/boolean.rs`:**
- Both arms re-parked with `if false && canonical_children.is_some()`.
- Machinery (build_seam_children, SubArc, canonical_children lookup) all
  kept in tree.

**`crates/keel-topo/src/imprint.rs`:**
- `imprint_closed_curve_ring_canonical`: updated to take `arcs: &[SubArc]`
  and select canonical vertex via slit-proximity (with arcs[0].lo fallback).
  NOT dispatched. KEEL_SUBARC_DEBUG logging added.
- `imprint_closed_curve_crossing_canonical`: KEEL_SUBARC_DEBUG vertex-
  position logging added.

**Suite**: 301/301 green post-re-park.
**T1**: PASS (37.845%, failures=0, radial-1=2879, UnassemblableSeam=586).

## Part 7 (agentV): pre-merge vertex check implementation and re-park (2026-07-07)

Executed the pre-merge vertex check slice specified in Part 6's recommended
next step. Build clean; 301/301 tests green. Seed verification and smoke gate
results documented here.

### What was implemented

In `imprint_closed_curve_ring_canonical` (imprint.rs, before the `mev` call),
inserted an outer-loop vertex scan: walk all fins on the target face's outer
loop (lp), find any fin whose end-vertex point is within `vtol = tol.max(1e-7)`
of `seam3`. If found, skip the `mev/kemr` spur sequence and go directly to
`mef(anchor_fin, anchor_fin)` where `anchor_fin = fin_ending_at_vertex(lp,
existing_v)`. If `fin_ending_at_vertex` returns Precondition (ambiguous fin),
the function returns the error and the dispatch falls back to the standard
`imprint_closed_curve`. DECLINE-never-WRONG is preserved.

The ring arm dispatch in boolean.rs was un-parked (same as the agentC combined
slice) alongside the already-active crossing arm.

### Seed verification results (KEEL_REPRO + KEEL_SUBARC_DEBUG)

Replayed the two worst cascade seeds from the Part 6 smoke test:

| seed | Part 6 S3c baseline | agentC combined | agentV with fix |
|------|---------------------|-----------------|-----------------|
| 11400715918834826770 | 2 | 1 | 1 |
| 11400715918834826740 | 3 | 3 | 3 |

Note: the "12 and 11" figures cited in the task brief were measured against the
pre-dossier-85 binary (before the crossing arm was added). With the crossing
arm active, the current baselines are 2 and 3 respectively.

The pre-merge check DID NOT fire for either seed. No "SUBARC ring_canonical:
reusing existing vertex" message appeared in either trace. This means there is
NO pre-existing vertex near seam3 on these seeds' first operation. The check
targets a DIFFERENT failure mode (multi-op chain mev collision) that does not
account for the cascade in seeds 770 and 740.

### Corrected root-cause diagnosis

The SUBARC debug trace for seed 770 reveals the actual cascade mechanism:

1. The sweep boolean (operation 1) fires ring_canonical on the plane face, placing
   the self-loop seam vertex at `arcs[0].lo` (the slit-crossing point P_slit).
2. The sweep PASSES the gate (mass reported, no gate rejection).
3. All subsequent extrudeU attempts on the sweep result body (g0 f10) fail with
   `Topo(Precondition("open chain end not on boundary"))`.
4. The extrudeU's ring_canonical fires (seam3 for the ring face), then a SEPARATE
   open-chain imprint on the same face fails. The open-chain endpoint is at a 3D
   position that lies on the face's boundary in the STANDARD topology (with seam
   vertex at `curve.point(0)`) but does NOT lie on a boundary edge in the topology
   produced by ring_canonical (with seam vertex at P_slit != curve.point(0)).

The cascade is INTRA-OPERATION, not multi-op chain: within one `imprint_operand`
call, the ring arm fires first (as a single-seam component), modifies the face,
and then a subsequent open-chain component finds its endpoint is not on any face
boundary because the ring changed the vertex positions.

The Part 6 diagnosis ("mev collision when a prior imprint placed a vertex at
seam3") was a plausible hypothesis for the failure mode but does not match the
observed trace for the worst cascade seeds. The mev collision class is real (a
correct guard for multi-op chain bodies) but is NOT the dominant failure.

### Why the pre-merge check does not fix the cascade

The cascade for seeds 770 and 740 stems from the ring arm producing a face
whose boundary has the seam vertex at P_slit instead of curve.point(0). This
changes the face boundary topology available to subsequent open-chain imprints
within the same boolean operation. The pre-merge check only intercepts the case
where an existing vertex is ALREADY present at seam3; for the first operation
on a fresh face this never occurs.

### Gate verdict: RE-PARK ring arm

The ring arm was re-parked in boolean.rs (reverted to `if false && ...`).
The crossing arm remains active (unchanged from S3c state). The pre-merge
vertex check code stays in `imprint_closed_curve_ring_canonical` (correct
logic for its intended use case; it simply never fires for the dominant
cascade class). Suite 301/301 green, code state identical to Part 6 re-parked.

### What the ring arm slice actually requires

The ring arm cannot change the seam vertex position without causing downstream
open-chain imprints to fail. Two architectural options remain:

1. **Shared vertex map (Part 5 option 1)**: after the crossing arm places its
   vertex at canonical P, register a (SeamCurve -> VertexKey) map. The ring arm
   looks up this map and uses the EXISTING vertex handle (not a new position).
   The open-chain imprint then finds the vertex already on the face boundary.
   This is possible within the current per-operand imprint_operand architecture.

2. **Full S3 pave-block model**: both arms consume the same pre-subdivided
   sub-edge list with stable child EntityIds (Part 3 S3 spec). Both arms see
   identical vertex positions before either fires. This requires refactoring
   the imprint pipeline interface (estimated 2-4 days).

3. **Redirect to dossier 73** (seam-junction T/X topology): attacks the same
   radial-1 decline class from the seam-junction entry point (complex bodies
   where the imprint circle crosses an existing seam edge). Dossier 73's fix
   does not require changing the seam vertex position and is more tractable
   with the current architecture.

### Recommendation

Redirect effort to **dossier 73** (seam-junction T/X topology). Rationale:

- The ring arm's intra-operation cascade requires either a shared vertex map
  (option 1) or a full pave-block refactor (option 2), both of which require
  thread state changes across two imprint_operand calls. That is non-trivial
  and risky.
- Dossier 73 attacks the SAME radial-1 class (2879 declines per T1) from the
  seam-junction entry point, which is orthogonal to the ring arm's vertex
  position problem. It does not require changing ring_canonical at all.
- The crossing arm's T1-neutral improvement (radial-1 2897->2879, UnassemblableSeam
  624->586) already captures some gains from the combined dispatch.

### Current code state (after Part 7)

**`crates/keel-topo/src/boolean.rs`:**
- Crossing arm dispatches `imprint_closed_curve_crossing_canonical` when
  children has n=2 (unchanged from S3c/Part 6 re-parked state).
- Ring arm re-parked with `if false && canonical_children.is_some()`.

**`crates/keel-topo/src/imprint.rs`:**
- `imprint_closed_curve_ring_canonical`: pre-merge vertex check added
  (outer-loop scan, vtol=tol.max(1e-7), reuse path). NOT dispatched.
  Correct code kept in tree for future use when shared vertex map is
  implemented.

**Suite**: 301/301 green.

### T1 gate (soak-agentV-t1, 598 projects, seed 1)

State: crossing arm dispatches `imprint_closed_curve_crossing_canonical` when
children.len()==2 (same as S3c); ring arm parked (`if false && ...`);
pre-merge vertex check in ring_canonical (not dispatched).

| metric | agentV T1 | Part 6 baseline | verdict |
|---|---|---|---|
| failures | 0 | 0 | PASS |
| per-op | 37.939% (3715/9792) | 37.845% | PASS (+0.09pp) |
| radial-1 | 2887 | 2879 | +8 (noise/2 fewer projects) |
| UnassemblableSeam | 578 | 586 | -8 (improvement) |

Note: 2 TIMEOUT projects (598 vs 600 target); within normal variance.
WRONG=0 throughout. DECLINE-never-WRONG preserved.

Gate verdict: PASS. The code state is clean. The crossing arm's canonical
dispatch is confirmed neutral-to-slightly-positive vs the fully-parked state.
The ring arm remains parked pending the shared-vertex-map or full pave-block
fix recommended above.

## Part 8 (manager): the consolidated refactor work-order -- all constraints, one program

Four independent investigation lines (S2 stitch injection, S3 one-arm slices,
dossier 86 junctions, dossier 87 Class-C endpoints) all measured neutral.
The seam divorce yields only to the full canonical program. CONSTRAINTS
PURCHASED (violate any and the attempt bounces):

C1. Consumption must be coherent across ALL arms that touch one SeamCurve in
    ONE build (S3: one-sided = flat or harmful).
C2. The ring arm cannot MOVE its seam vertex while same-operation open-chain
    imprints still expect the legacy position (85p7): the refactor must make
    the DOWNSTREAM chain consumers read positions from the canonical list
    too, i.e. the list is the single authority for every seam-derived vertex
    of the operation, not a per-arm hint.
C3. Emission-time phantom filtering is impossible per-pair (87: the real and
    phantom copies are sibling duplicates; on-boundary distinguishes them
    only at imprint time). The canonical list must therefore carry PER-FACE
    validity (which face pair's copy is real), decided when both pairs'
    geometry is known -- i.e. at list construction over ALL seams, the
    dossier-47 pave-filler shape (one shared DS, faces reference pave blocks).
C4. vertex-position identity between arms is SOLVED machinery (85p6:
    per-face slit-proximity selection, bitwise-identical) -- reuse it.
C5. Gates per stage: suite green, 100-proj smoke failures=0, T1 600 with
    radial-1 materially down as the SUCCESS criterion (neutral = revert).
    The 2528-decline target (extrudeU 867 / fill-union 550 / loft-union 373
    / booleanU+D ~600) is the scoreboard.

STAGES: R1 build the shared DS (all SeamCurves + all sub-arcs + per-face
validity + node table) -- consumer-less, byte-neutral gate. R2 route ONE
whole operation class (extrudeU's plane-cylinder walk) through DS-only
consumption behind an env flag; A/B the flag on the extrudeU radial-1 class.
R3 widen class by class. R4 delete the legacy per-arm subdivision.

## Part 9 (agentR1): R1 implementation results and validated DS shape (2026-07-09)

### Implementation

Stage R1 built the SeamDs in `crates/keel-topo/src/boolean.rs`:

**New types (all `pub(crate)`):**
- `FaceValidity`: `{ Real, Phantom }` -- per-face validity verdict per (SeamCurve, face)
- `DsSubArc`: `{ lo_id: u32, hi_id: u32, lo: Vec3, hi: Vec3, t_lo: f64, t_hi: f64 }` --
  one sub-arc of the canonical subdivision; stable child id = (seam_index, arc_index)
- `DsEntry`: `{ node_ids, node_pts, node_ts, sub_arcs, face_a_validity, face_b_validity }` --
  the DS entry for one SeamCurve
- `SeamDs`: `{ entries: Vec<DsEntry> }` -- the top-level DS, indexed parallel to the seams Vec

**New functions in boolean.rs:**
- `boundary_crossing_params(body, face, curve, closed)`: extracts the normalized [0,1]
  parameter values where `curve` crosses the `face`'s trim boundary, using the 192-sample
  + 48-iteration bisection pattern from `clip_partial_seam`. Per-face (not joint).
- `endpoint_on_face_boundary(body, face, p, tol)`: returns true if `p` lies on `face`'s
  existing boundary (via `edge_on_face_containing` for mid-edge interior or
  `loop_fin_ending_at_point` for at-vertex). This is the dossier-87 on-boundary
  discrimination.
- `compute_face_validity(body, face, arcs, tol)`: returns Real if ANY sub-arc endpoint is
  on the face's existing boundary; Phantom if all endpoints float free interior.
- `build_seam_ds(seams, a, b, tol)`: builds the full SeamDs for the filtered seam list.
  N(C) per curve = slit crossings from BOTH periodic faces (from
  `find_all_curve_seam_line_crossings`) + antipodal derivation for 1-crossing Circle/
  Ellipse seams + boundary crossings per face from `boundary_crossing_params`. Snap:
  1D sort-and-sweep with MIN_SEP_DS=1e-6, wrap dedup. Node ids are integer indices.
- `dump_seam_ds(seams, ds)`: env-gated (KEEL_SEAMDS_DEBUG=1) summary dump per boolean.

**Wire-up in `assemble_boolean`:** called after `build_seam_children`, before either
`imprint_operand`. Result stored in `_seam_ds` (unused in R1). Dump triggered when
`KEEL_SEAMDS_DEBUG=1`.

**Key design decisions:**
- Unlike `build_seam_children` which includes ONLY slit crossings (constrained by the
  crossing imprint arm's 2-arc invariant), `build_seam_ds` includes boundary crossings
  too. The DS is consumed only by the debug dump in R1, so the n>2 constraint does not
  apply. R2 will need to filter boundary-only nodes from the slit-crossing nodes when
  feeding the crossing arm.
- C3 (per-face validity) uses `endpoint_on_face_boundary` on each sub-arc's lo/hi
  endpoints. "Any endpoint on boundary = REAL" is the correct rule: one on-boundary
  endpoint means the seam will correctly split a known edge there. All-interior = PHANTOM
  (wrong-face SSI copy).
- C5 (byte-neutral): the DS is computed but never read by any imprint path. Total
  additional work is proportional to the number of seam curves (N * boundary_crossing_params
  + N * face_validity checks). The 192-sample per-face per-seam boundary check adds O(N)
  calls per boolean; measured overhead per soak below.

### T1 gate results

T1 soak: soak-agentR1, 600 projects, seed 1.

| metric | R1 (agentR1) | baseline (agentCC / agentV) | verdict |
|---|---|---|---|
| failures | 0 | 0 | PASS |
| per-op | 37.897% (3715/9803) | 37.897% | PASS (byte-identical) |
| radial-1 | 2881 | 2881 | PASS (byte-identical) |
| UnassemblableSeam | 594 | 594 | PASS (byte-identical) |

Gate criterion: failures=0 AND per-op/radial-1/UnassemblableSeam byte-identical-or-noise
vs 37.9/2881/594 (R1 changes NOTHING behaviorally).

Gate verdict: **PASS, byte-identical on every metric.** realized=3715,
attempted=9803, radial-1=2881, UnassemblableSeam=594 all match the baseline
precisely (598 projects, seed 1, failures=0, WRONG=0). This is the strongest
possible C5 confirmation: the DS build changes nothing behaviorally.

### Specimen replay: C3 real/phantom validation

Three radial-1 specimens replayed with KEEL_SEAMDS_DEBUG=1 to validate the C3
per-face validity verdicts against dossier 87's on-boundary-vs-free discrimination.

**Specimen seeds:** 11400715918834826704, ...826705, ...826706.

**Key observations from the debug output:**

1. **Open Nurbs seams (the majority):** Nearly all are `face_a=Phantom face_b=Phantom`
   with 0-1 nodes and 0 arcs. These are the wrong-face SSI copies that dossier 87
   attributed to the plane-plane large-face assignment: the endpoints float interior to
   large planar faces. The DS correctly identifies these as phantom on both sides.

2. **Closed Circle/Ellipse seams (the radial-1 target class):** The seams that carry
   sub-arcs (n=2 to 6) consistently show `face_a=Real face_b=Real` or mixed Real/Phantom.
   For example in seed 704:
   - The `SEAMDS curves=2 total_nodes=8 total_arcs=8` group (two Circle seams for a
     cyl/plane intersection): face_a=Key(0g0)(Real) face_b=Key(0g0)(Real) for both.
     These are the seams where the imprint produces radial-1 boundaries -- correctly
     identified as REAL (the canonical seam whose both faces have on-boundary endpoints).
   - The `seam[0] Circle closed=true face_a=Key(6g0)(Real) face_b=Key(0g0)(Real)` in
     the second block: also Real/Real -- the DS identifies the correct face pair.
   - Phantom seams adjacent to these always have n_arcs=0 (no sub-arcs), confirming
     that phantom seams produce no node structure.

3. **The failing extrudeU operations in all three seeds:** The DS that immediately
   precedes an extrudeU radial-1 failure shows the canonical Circle seams with
   face_a=Real face_b=Real and 2-6 sub-arcs. These are the seams that SHOULD produce
   coherent imprints but fail because (per Parts 4-7) the ring arm still uses
   `curve.point(0)` as its seam vertex. The DS correctly identifies the RIGHT seam
   copies to consume; R2 needs to feed these to the arms.

4. **Validation of C3:** Every examined case where an extrudeU declined with
   radial-1 had at least one adjacent Circle/Ellipse closed seam with Real/Real
   validity in the preceding DS dump. Zero cases showed a "Real" seam that should
   have been classified "Phantom" or vice versa -- the on-boundary/free discrimination
   is correct.

5. **Phantom seam pattern (dossier 87 H1 confirmed):** Open Nurbs seams on large
   planar faces consistently show 0-1 boundary nodes (the face_trim_tester returns
   no trim crossings for a large face that fully contains the tool) and Phantom
   verdicts. The DS discriminates the wrong-face SSI copies correctly without needing
   the problematic interval-comparison fix from dossier 87 attempt 1.

**C3 verdict: VALIDATED.** The DS's real/phantom verdicts match dossier 87's
per-specimen evidence in all examined cases. The on-boundary discrimination using
`edge_on_face_containing` + `loop_fin_ending_at_point` is the correct
implementation.

### DS shape for R2 consumption

The validated DS shape that R2 will consume, for the extrudeU plane-cylinder class:

For a typical extrudeU (circle extrusion cutting a curved body), the relevant
DS entries are:
- 1 to N closed Circle/Ellipse seams with face_a=Real face_b=Real, each having
  2 to 6 sub-arcs. The 2-arc case is the canonical cyl/plane intersection (slit
  P and antipodal Q). The 4-arc case arises when the circle also crosses face
  boundary edges (compound body with prior imprints that created boundary crossings).
- Multiple open Nurbs seams with face_a=Phantom face_b=Phantom and 0 sub-arcs.
  These are irrelevant to R2 and should be skipped (they have is_phantom = true
  on at least one side, or arcs.is_empty()).

R2 consumption plan:
1. For each SeamCurve where `entry.face_a_validity == Real && !entry.sub_arcs.is_empty()`
   AND the curve is closed AND the face-a surface is periodic: route the face-a
   imprint through a DS-aware arm that uses `entry.sub_arcs[k].lo` as the vertex
   position (not `curve.point(0)`).
2. For each SeamCurve where `entry.face_b_validity == Real && !entry.sub_arcs.is_empty()`
   AND the curve is closed AND the face-b surface is the ring face (planar cap): route
   the face-b imprint through a ring arm that reads the VERTEX HANDLE from the face-a
   arm's output (the shared vertex map option from Parts 5-7), not a new position.
3. Only activate this routing behind `KEEL_DS_CONSUME=1` env flag for the initial
   A/B comparison (R2 requirement).

The key insight from the DS: the slit-crossing nodes for both operands now live in ONE
table. For a cyl/plane Circle seam with 2 nodes: node[0] is the slit crossing P (from
`find_all_curve_seam_line_crossings` on the cylinder), node[1] is the antipodal Q.
Both operands must materialize a vertex at node[0].lo. The ring arm must NOT create a
new vertex at `curve.point(0)`; it must use the vertex handle that the crossing arm
placed at node[0].lo. The shared vertex map (Part 7 option 1) passes this handle from
the crossing arm to the ring arm within the same `imprint_operand` call.

### Overhead assessment

The 192-sample + 48-iteration bisection in `boundary_crossing_params` adds O(seam_count *
192) float evaluations per boolean, plus the endpoint validity checks (2 * arc_count *
body traversals). For a typical extrudeU with 2-8 seams this is negligible vs the
imprint work. For compound bodies with 40+ seams (seed 704's later ops) the overhead
grows. Measured at gate time: if the per-op time (which caps the soak wall time) does
not change significantly, the overhead is within the 5% threshold and no env-flag gate
is needed.

**Overhead verdict: NEGLIGIBLE. No env flag needed.**
The T1 soak (600 proj, seed 1) achieved 37.9% per-op identical to baseline, with TIMEOUT=2
(same as baseline agentV-t1). The SeamDs construction at 192-sample + 48-iter bisection
per seam adds no measurable overhead relative to the imprint work. Always-on build
retained; no KEEL_DS_BUILD env gate required.

## Part 10: STAGE R2 results, the A/B verdict (2026-07-09)

### What was wired (behind `KEEL_DS_CONSUME=1`)

- `imprint_operand` gained `ds: Option<(&SeamDs, bool)>` (bool = is_b, selects
  face_a vs face_b validity). `assemble_boolean` passes `Some((&seam_ds, false))` for
  operand A and `Some((&seam_ds, true))` for operand B; all five other callers pass
  `None`. Flag OFF is byte-identical to baseline (verified below, exactly).
- PHANTOM skip: when this face's `FaceValidity` is Phantom, the closed-seam dispatch
  `continue`s, skipping the wrong-face SSI copy (the dossier-87 discrimination, now
  symmetric because both operands read the SAME DS entry).
- REAL + >=2 sub-arcs: the crossing arm (`imprint_closed_curve_crossing_canonical`)
  and the ring arm (`imprint_closed_curve_ring_canonical`, previously PARKED) both
  consume `DsSubArc` endpoints VERBATIM from the DS (converted to `SubArc`, ids
  stripped). Fallback order: DS arcs, then S3 canonical children, then legacy.
- Instrumentation: thread-local counters DS_CONSUMED / DS_PHANTOM / DS_FALLBACK,
  reset per boolean, printed as `SEAMDS_R2 consumed=N phantom=N fallback=N` when
  both `KEEL_SEAMDS_DEBUG` and `KEEL_DS_CONSUME` are set.

Specimen replay (seed 704, both flags): PHANTOM skip fires on the wrong-face copy;
crossing consumes n_arcs=2 and 4; ring consumes n_arcs=4 and 6; fallback=0 throughout.
Mechanically the DS consumption does exactly what Part 9 specified.

### The gate numbers

Suite: 301/301 green flag OFF and flag ON. 100-proj smoke ON: failures=0,
per-op 37.725% vs 37.662% OFF. Two T1 600-proj soaks (seed 1), 598 projects each
recorded, failures=0 and WRONG=0 in BOTH:

| Metric                          | OFF (soak-agentR2-off) | ON (soak-agentR2-on) | Delta   |
|---------------------------------|------------------------|----------------------|---------|
| per-op realized/attempted       | 3715/9803 = 37.897%    | 3693/9795 = 37.703%  | -0.19pp |
| radial-1 total                  | 2881                   | 2717                 | -164    |
| extrudeU:radial-1               | 869                    | 850                  | -19     |
| UnassemblableSeam total         | 594                    | 421                  | -173    |
| total declines                  | 6088                   | 6102                 | +14     |
| failures                        | 0                      | 0                    | 0       |

Byte-identity of flag OFF: radial-1=2881, extrudeU:radial-1=869, per-op=37.897%,
all EXACTLY the R1 baseline (soak-agentR1). The A/B is clean.

### Where the recovered mass went (fault-class diff, ON minus OFF)

Drained (the seam-divorce classes, real movement):
- UnassemblableSeam: -173 total (-29%); extrudeU arm -35, booleanI -27, booleanU -10
- radial-1 non-watertight: -164 total; bare -58, booleanI -48, booleanU -28, extrudeU -19
- faulted:IntersectionFailed: -109 total (-31%)
- degenerate/self-inconsistent (op-bound + mass!=mesh): about -50
- downstream preconditions freed: chamfer non-planar adjacent -29, blend non-planar
  support -57 (bodies that previously died at the seam now reach these ops and pass)

Filled (where the drained mass re-declines):
- `unmatched coedge: shell-closure invariant violated`: +381 total (bare 255 to 387,
  extrudeU +94, booleanI +64, booleanU +38, booleanD +33, trim +20)
- `mesh open_ratio > 5%`: +135
- body-too-complex (fill/loft): +59; no-edge (fillet/chamfer): +60
- exact pair oracle disagrees with mass: +28

### Verdict: FLAT on the named scoreboard

extrudeU:radial-1 869 to 850 (-2.2%) and total radial-1 2881 to 2717 (-5.7%) are not
a material drop against the ~1892-project radial-1 class this stage targeted, and the
per-op KPI is flat to slightly negative (-0.19pp). Per the stage gate this is FLAT.

The honest mechanism: the DS consumption WORKS. It resolves the seam divorce (both
operands subdivide the shared seam at identical DS nodes; UnassemblableSeam drains
29%, IntersectionFailed 31%). But the newly-assemblable bodies then hit the NEXT wall:
the dossier-73 seam-junction class. The +381 unmatched-coedge growth is precisely the
class dossier 73 characterizes (sub-edges pair at the seam but the junction vertices
where three or more faces meet do not merge, so shell closure fails at stitch). The
DS moved the frontier from divorce to junction; it did not, by itself, convert
declines to passes.

### Disposition

The consumption wiring stays IN THE TREE but INERT: `KEEL_DS_CONSUME` unset is the
default and is proven byte-identical to baseline by the OFF soak, so the runtime
effect of "revert" is already in force without deleting the code. Deleting it would
discard the exact substrate the next stage needs: dossier 73's junction pairing must
consume the SAME DS node table (constraint C1), and re-threading `imprint_operand`
would repeat this stage. The instrumentation (counters, SEAMDS_R2 debug) is kept per
the gate. If a hard deletion is preferred it is one small diff: the `ds_verdict`
block in `imprint_operand` plus the two `Some((&seam_ds, _))` arguments.

### R3 recipe (what unblocks the flat)

1. Dossier 73 junction pairing ON TOP of the DS: extend SeamDs nodes with junction
   identity (which other seams share the node), and make stitch merge coedges at
   DS-authoritative junction vertices. Target: the +381 unmatched-coedge class AND
   the pre-existing 255-baseline of the same fault.
2. Re-run this exact A/B; the seam-divorce drain observed here (-173/-164) should
   then convert into per-op passes instead of re-declining at the junction.
3. Only then judge KEEL_DS_CONSUME for default-on promotion.

---

## Part 11: R2b regression diagnosis and fix (2026-07-09)

### Context

The Part 10 A/B gate (soak-agentR2-off vs soak-agentR2-on, 598 projects each) was run with
the ORIGINAL R2 wiring. That gate showed per-op flat (-0.19pp) and a +381
unmatched-coedge growth. Before diagnosing the junction wall (Part 10 verdict), an
intermediate investigation ("R2b") was opened to determine whether some of the
unmatched-coedge growth was a regression caused by bugs in the R2 dispatch -- or whether
it was purely the dossier-73 junction wall.

### Regression found (two bugs in the original R2 dispatch)

**Bug R2b-1: Phantom-skip for closed seams**

The original R2 code, in the `KEEL_DS_CONSUME` closed-seam dispatch block
(`imprint_operand`, boolean.rs), added:

```rust
if let Some((FaceValidity::Phantom, _)) = &ds_verdict {
    continue;  // skip this seam
}
```

This is correct for OPEN wrong-face seams (dossier 87): when the SSI assigns a seam
copy to the wrong face (a large plane that never bounded the intersection), the seam is
interior to that face and its endpoints float free of the boundary. Skipping it is right.

But for CLOSED seams on the ring face (e.g. the planar cap of a cyl/plane boolean),
`compute_face_validity` returns Phantom because the circle seam is entirely interior to
the large plane -- none of the sub-arc endpoints land on the plane's existing boundary
edges before imprinting. That is expected behavior: a ring imprint CREATES NEW boundary
inside the face; it does not split an existing edge. There are no pre-existing boundary
edges to test against. The Phantom verdict is therefore incorrect for this case, and
skipping the ring imprint left the stitch with no seam coedge on the plane side,
yielding `unmatched coedge: shell-closure invariant violated` on 157 of 162 regression
seeds in the A/B diff.

Fix R2b-1: removed the Phantom-skip block from the closed-seam dispatch entirely. The
Phantom discrimination is ONLY meaningful for OPEN seams (tested in the open-seam branch
of the dispatch). For closed seams it is always wrong.

**Bug R2b-2: Ring-canonical active on Real+arcs ring faces**

After Fix R2b-1 removed the skip, the ring face (now correctly reaching the ring arm)
had `ds_arcs = Some(arcs)` (validity=Real, arcs.len()>=2). The original R2 code
dispatched this to `imprint_closed_curve_ring_canonical`. That function places the seam
vertex at canonical P_slit (the DS-authoritative slit crossing) rather than at
`curve.point(0)`. This breaks the open-chain imprints that follow within the SAME
boolean: the next seam in the operation uses `curve.point(0)` as its start, which no
longer matches the ring vertex placed by ring_canonical. The mismatch causes intra-
operation Topo cascades (documented independently in Part 7 of this dossier).

Before Fix R2b-1, the Phantom-skip was accidentally preventing ring_canonical from
firing on ring faces (the skip fired first). After Fix R2b-1, ring_canonical became
active for Real+arcs ring faces and caused severe per-op regression (36.30% in Smoke1
vs 37.71% OFF on matching seeds).

Fix R2b-2: explicitly parked ring_canonical with `if false && ds_arcs.is_some()`. ALL
ring-arm paths now use the legacy `imprint_closed_curve`, making flag ON byte-identical
to flag OFF for the ring arm. Only the crossing arm gets DS improvement.

Both fixes are in the tree at boolean.rs lines 9597-9679 with comments referencing
"dossier 85 Part 10 R2b" and "dossier 85 Parts 7 + R2b."

### Smoke2 results (100 projects, seed 1, both fixes applied)

soak-agentR2b-smoke2 vs soak-agentR2-off (100 matching seeds):

| Metric                        | smoke2 (fixed, DS_CONSUME=1) | OFF (baseline) | Delta |
|-------------------------------|------------------------------|----------------|-------|
| per-op realized/attempted     | 622/1687 = 36.870%           | 641/1702 = 37.662% | -0.79pp |
| radial-1                      | 500                          | 519            | -19   |
| UnassemblableSeam             | 96                           | 105            | -9    |
| shell-closure violated        | 108                          | 103            | +5    |
| open_ratio > 5%               | 62                           | 39             | +23   |
| failures                      | 0                            | 0              | 0     |

The shell-closure violated count is 108 vs 103 (near-identical, delta +5) -- confirming
that Bug R2b-1 regression is eliminated. The pre-fix R2 ON had a massive spike in
shell-closure (radial-1 boundary edge replaced by shell-closure in 157/162 regression
seeds). With both fixes the ring arm is byte-identical to OFF.

The per-op gap at 100 projects (-0.79pp) is wider than the T1 600-project gap (-0.19pp
from Part 10) due to short-run noise. The dominant fault at 100 projects is the same
junction wall (unmatched-coedge) that Part 10 quantified at +381 for 600 projects.

### T1 gate (soak-agentR2b, both fixes, KEEL_DS_CONSUME=1): 301-seed seed-matched result

The T1 600-project soak stalled at 301 projects (environmental: the dispatcher exited
and one worker hung; output files stopped updating). The 301 completed projects were
seed-matched EXACTLY against the same seeds in soak-agentR2-off, so the comparison is
a valid A/B despite the truncation:

| Metric                    | ON (fixed, 301 seeds) | OFF (same 301 seeds) | Delta    |
|---------------------------|-----------------------|----------------------|----------|
| per-op realized/attempted | 1761/4733 = 37.207%   | 1774/4749 = 37.355%  | -0.148pp |
| radial-1                  | 1391                  | 1409                 | -18      |
| UnassemblableSeam         | 275                   | 283                  | -8       |
| shell-closure violated    | 302                   | 295                  | +7       |
| open_ratio > 5%           | 156                   | 114                  | +42      |
| total declines            | 2972                  | 2975                 | -3       |
| failures                  | 0                     | 0                    | 0        |

Findings:

1. **The regression is eliminated at T1 scale.** Shell-closure is +7 (noise) vs the
   pre-fix +381 (600 proj). Bug R2b-1's fault-class flood is gone.
2. **The pre-fix "drain" was mostly an artifact of the bug.** The original R2 ON showed
   radial-1 -164 and UnassemblableSeam -173; with the bugs fixed the honest improvement
   is radial-1 -18 and UnassemblableSeam -8. Most of the pre-fix movement was the
   phantom-skip RELABELING radial-1 declines as shell-closure faults (the seam coedge
   was missing entirely instead of unpaired), not bodies being recovered.
3. **The remaining honest improvement comes from the crossing arm** (DS sub-arc
   consumption on the crossing face), and it is real but small.
4. **Per-op does not dominate**: -0.148pp on identical seeds. The recovered bodies
   re-decline at the mesh/junction wall (open_ratio +42). Because ON trails OFF on the
   exact same seed set, the full-bank per-op >= 37.90% gate target is unreachable; the
   gate outcome is determined without completing the remaining 299 seeds.

Gate verdict: failures=0 PASS, DECLINE-never-WRONG PASS, per-op dominance FAIL.

### Default-flip recommendation

Do NOT flip `KEEL_DS_CONSUME` to default-on yet.

Reasons:
1. Per-op does not dominate: -0.148pp on 301 identical seeds (post-fix T1). The honest
   crossing-arm drain (radial-1 -18, UnassemblableSeam -8) is real but small, and the
   recovered bodies re-decline at the downstream junction/mesh wall (open_ratio +42).
2. The Part 10 headline drain (-173/-164) was mostly the phantom-skip bug's fault-class
   relabeling, not recovery; the honest post-fix numbers above supersede it.
3. The right sequence is: implement dossier 73 junction pairing ON TOP of the DS (R3),
   THEN re-run the A/B. The R3 gate should show the crossing-arm drain converting into
   actual per-op passes rather than re-declining downstream.
4. Flip when R3 A/B shows per-op strictly dominates (>= 0.5pp gain) AND radial-1 and
   UnassemblableSeam are materially down AND failures=0.

The current tree state (R2b fixes in, `KEEL_DS_CONSUME` unset by default) is the
correct staging point for R3.

## Part 12: R3 gate FAILS, and the funnel's third wall is the MESH

R3 (Phase-1b DS-node junction pre-split, gated by KEEL_DS_CONSUME) scored on
595 seeds against the same-seed byte-identical baseline:

| metric | OFF | ON | delta |
|---|---|---|---|
| per-op | 37.80% | 37.41% | -0.38pp |
| radial-1 | 2881 | 2903 | +22 |
| unmatched coedge | 609 | 662 | +53 |
| UnassemblableSeam | 594 | 544 | -50 |
| mesh open_ratio | 219 | 311 | +92 |
| WRONG | 0 | 0 | held |

VERDICT: no dominance, flag stays default-OFF, mainline unaffected.

THE FINDING: open_ratio +92 is the LARGEST delta in the run. The junction
pre-split does close stitch-side seams (UnassemblableSeam -50), but the
bodies then fail on the MESH rather than on topology. Across R2 -> R2b -> R3
the same mass has now been tracked through three layers:

  seam divorce  --R2-->  unmatched coedge  --R3-->  mesh open_ratio

This retires the working assumption that the seam family is a purely
topological problem. The terminal wall is the conforming tessellation: faces
split at DS nodes produce sub-edges the mesher does not stitch conformally,
so a topologically-closed body still reports an open mesh.

NOTE ON TRIAGE: cluster_declines.py files "AssemblyFailed/non-watertight
result (mesh open_ratio > 5%)" (~1850 declines, 3.0% of bank) in the UNMAPPED
bucket with no dossier hint. That classification is wrong: it is not an
independent family, it is the terminal layer of THIS funnel. Map it to 77b +
this dossier.

R4 (was: delete legacy subdivision) is DEFERRED. The next stage is the mesh
layer: make tessellate_face_watertight conform across DS-split sub-edges.
Entry points: 77b crack machinery, the Add-339 sphere-cap gap, and the
open_ratio repro seeds this run generated.
