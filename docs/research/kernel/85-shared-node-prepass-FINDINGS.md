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
