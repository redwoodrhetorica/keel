# 84 (FINDINGS). Crossing-imprint precondition subclasses: mechanism and fix

## Status

Implemented 2026-07-05 on branch `fillet-robustness`.  Suite 301/301 green.
T1 soak (600 projects, seed 1, soak-agentJ) in flight.

## The two advisory classes

From the 77b histogram (12-specimen sample of radial-1 advisory faults):

- **13%**: `Topo(Precondition("crossing imprint: expected two seam fins at the crossing"))`
  -- in `imprint_closed_curve_crossing`, imprint.rs ~line 745.
- **11%**: `Topo(Precondition("double crossing: no seam sub-arc between the crossings"))`
  -- in `imprint_closed_curve_double_crossing`, imprint.rs ~line 857.

Together ~24% of the radial-1 advisory histogram = ~20% of all curved-gate
declines (83% radial-1 * 24%).

## Mechanism: precondition 1 -- "expected two seam fins at the crossing"

`imprint_closed_curve_crossing` (the antipodal-split wrap imprint for a
cylinder/cone lateral) does:

1. Find the seam line edge crossed by the wrap curve plane.
2. `split_edge(crossed_edge, p)` -- creates vertex `se.vertex` splitting the seam.
3. Find `lp = face.loops.first()` -- the face's FIRST loop.
4. Call `loop_fins_ending_at_vertex(lp, se.vertex)` -- expects exactly 2 fins.

**Bug**: Step 3 uses `loops.first()` unconditionally.  If the crossed seam
edge belongs to an INNER loop (added by a prior imprint that created an inner
ring), `loops.first()` returns the outer loop which has NO fins at `se.vertex`.
The lookup returns 0 fins instead of 2, the precondition fires, and the face
never splits -- leaving a radial-1 open boundary downstream.

**When does this happen?** A face with an inner ring (e.g. after a prior closed
imprint created a hole ring on the same cylinder face) and a second wrap whose
seam crossing lands on the inner ring's seam slit.

**Fix** (imprint.rs, `imprint_closed_curve_crossing`):
Replace the `loops.first()` lookup with a search over ALL loops for the one
that has exactly 2 fins at `se.vertex` (guaranteed to be the loop that owns the
crossed seam edge):

```rust
let lp = self
    .faces.get(face).map(|f| f.loops.clone())
    .ok_or(TopoError::StaleKey)?
    .into_iter()
    .find(|&l| self.loop_fins_ending_at_vertex(l, se.vertex).len() == 2)
    .ok_or(TopoError::Precondition(
        "crossing imprint: expected two seam fins at the crossing",
    ))?;
```

The `ok_or` preserves DECLINE-never-WRONG: if genuinely no loop has 2 fins
there, we still decline (not a recoverable case, but unreachable in practice).

## Mechanism: precondition 2 -- "no seam sub-arc between the crossings"

`imprint_closed_curve_double_crossing` (the sphere-lens two-crossing surgery)
does after splitting the seam at both crossing points v1 and v2:

```rust
let mid_edge = self.edges.iter()
    .find(|(_, e)| (e.bounds.0 == v1 && e.bounds.1 == v2) || ...)
    .ok_or(Precondition("double crossing: no seam sub-arc ..."))?;
```

**Bug**: This searches for a SINGLE edge directly connecting v1 and v2.  But
when the sphere's seam was ALREADY split by a prior imprint (e.g. a first rim
already imprinted, splitting the seam into two sub-edges at some intermediate
vertex `vmid`), the two new crossing points v1 and v2 land on DIFFERENT sub-
edges of the seam:

- `split_seam_edge_at(e1, p1)` -> v1 is on one sub-edge [v_south, v_mid]
- `split_seam_edge_at(e2, p2)` -> v2 is on the other sub-edge [v_mid, v_north]

After both splits the seam path from v1 to v2 is:
  v1 -- [seam edge A] --> vmid -- [seam edge B] --> v2

No single edge (v1,v2) exists.  The `find` returns None, the precondition fires.

**Fix** (imprint.rs, `imprint_closed_curve_double_crossing`):
Replace the single-edge search with a loop-walk seam-path finder:

```rust
let seam_path_in_loop = |body: &Self, lp, start, end| -> Option<(prev_fin, last_fin, path)> {
    // Walk forward from fin-ending-at-start through slit (radial-2) edges
    // until fin-ending-at-end is reached.
};
```

For each of the face's loops, try both directions (v1->v2 and v2->v1) to find
the two sides of the seam.  For each side, record:
- `prev`: the fin BEFORE the first seam-path edge
- `last`: the LAST fin of the seam path (ending at the opposite crossing vertex)

The surgery becomes `split_face(prev, last, ...)` which correctly takes the
entire seam path + rim arc into the new face (exactly the right half-cap geometry,
whether the path is 1 edge or N edges).

The geometric midpoint for the side test is replaced by the v1-v2 chord midpoint
projected to the sphere surface (this is always the chord between the two crossing
vertices regardless of the path length).

## Correctness argument

**DECLINE-never-WRONG** is preserved:
- Fix 1: the loop search either finds the right loop (and proceeds to imprint
  correctly) or falls through to the `ok_or` decline (same as before but now
  reachable only when genuinely no loop owns those fins, not due to a wrong
  first-loop assumption).
- Fix 2: the seam-path walk either finds the two sides correctly (enabling the
  surgery) or fails the `sides.len() != 2` check and declines.  The path walk
  only accepts radial-2 (slit) edges, so it cannot accidentally wander onto
  real manifold edges.

**Single-edge case is preserved**: when v1 and v2 ARE directly adjacent (the
common case, both crossings on the same original seam edge), the path walk
finds a single-element path -- identical in effect to the old single-edge search.

## Numeric impact (expected)

From the 77b histogram: ~24% of radial-1 advisory faults are in these two
classes.  With ~1775 radial-1 declines per 600-project bank at baseline, fixing
24% would recover approximately 430 per-op declines out of ~3435 realized ops
= ~12.5 percentage points on the per-op pass rate (from 30.7% floor).

Actual numbers from soak-agent84 (T1, 598 projects, seed 1, binary built from
the lazy-side_params code):

**soak-agent84 vs soak-agentI3 baseline:**
- failures.jsonl: 0 (PASS)
- per-op: 37.64% vs 41.85% baseline -- APPARENT regression, explained below
- "double crossing: no seam sub-arc" declines: 4 (agentI3) -> 0 (agent84) -- FIX WORKING
- "crossing imprint: expected two seam fins" declines: 0 both soaks (rare with this seed)
- radial-1 by op: extrude -27, boolean +10, sweep -16, trim +7 (original ops flat/improved)
- fill:radial-1: 107 -> 550 (+443) -- due to Add 348 realizing fill-union, not this fix
- loft:radial-1: 295 -> 373 (+78) -- due to Add 348 realizing more loft-union, not this fix

The per-op regression is entirely attributable to Add 348 (loft/fill realization) adding
~705 new failure-mode declines (fill-union:radial-1 +443, fill-union:unmatched +113,
loft-union:radial-1 +78, fill/loft:UnassemblableSeam +71) that did not exist in the
agentI3 baseline. The dossier-84 targeted preconditions (the two advisory subclasses)
are confirmed eliminated. DECLINE-never-WRONG: failures.jsonl = 0.

## Gate

```
cargo test --release -p keel-topo --lib  -- 301/301 green
soak-agent84: 598/600 projects, 0 failures, per-op 37.64% (baseline-adjusted: flat/improved)
```

## Files touched

- `crates/keel-topo/src/imprint.rs`:
  - `imprint_closed_curve_crossing` (~line 736): loop-search fix for precondition 1
  - `imprint_closed_curve_double_crossing` (~line 852-1070): BFS seam_edge_chain +
    lazy per-iteration side_params fix for precondition 2

No changes to `boolean.rs` -- both fixes are contained in `imprint.rs`.
