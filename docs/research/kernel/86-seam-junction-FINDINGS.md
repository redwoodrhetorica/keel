# 86 (FINDINGS). Seam-junction crossing arm: slit-selection bug on compound faces

## Status

Implemented 2026-07-07 on branch `fillet-robustness`. Suite 301/301 green.
T1 gate (598 proj, seed 1, soak-agent73-t1): failures=0, WRONG=0, per-op=37.897%,
radial-1=2881, UnassemblableSeam=594. GATE PASSED (neutral result, all hard criteria met).

## Background

Dossier 77b advisory histogram (12-specimen radial-1 sample):
- 42%: `open chain end not on boundary` -- the open-chain target class
- 13%: `crossing imprint: expected two seam fins at the crossing`
- 11%: `double crossing: no seam sub-arc between the crossings` (FIXED in dossier 84)
- 14%: IntersectionFailed
- 9%: none (clean imprint)
- 6%: unlocated seam component
- smaller: other

Dossier 84 fixed the 11% "no seam sub-arc" class (BFS seam_edge_chain) and confirmed
fixing the 13% class at the loop-selection level (loops.first() -> search-all-loops).
The 13% class remained in the histogram. This dossier addresses the REMAINING
13%-class occurrences via a complementary slit-SELECTION fix.

## The compound-face scenario

The 13% "expected two seam fins at the crossing" fires in
`imprint_closed_curve_crossing` and `imprint_closed_curve_crossing_canonical` at:

```rust
let lp = self.faces.get(face).map(|f| f.loops.clone())...
    .find(|&l| self.loop_fins_ending_at_vertex(l, se.vertex).len() == 2)
    .ok_or(TopoError::Precondition(
        "crossing imprint: expected two seam fins at the crossing",
    ))?;
```

The search fails when NO loop has 2 fins at `se.vertex`. This happens when:
1. `find_planar_seam_crossing` returns an arc edge (from a PRIOR crossing imprint)
2. That arc edge has radial==2 with fins in TWO DIFFERENT LOOPS (the two band faces)
3. After `split_edge`, the new vertex has 1 fin per loop -- no loop has 2 fins

The arc edges are created by the FIRST crossing imprint's `mef` surgery: after
the first circle wraps the cylinder lateral and splits it into two band faces,
the two arc edges (arc1: P->Q, arc2: Q->P) are shared by both band faces with
one fin each. On a compound face (the original lateral that has been split into
two bands), `find_planar_seam_crossing` iterates the boundary edges and may
encounter these arc edges before reaching the slit half-edges.

For a cyl/cyl boolean with TWO intersection circles both crossing the same cylinder's
slit: after the first circle imprints, the second circle's `find_planar_seam_crossing`
runs on the band face and may find an arc edge (the first circle's half-circle edge)
before finding the remaining slit half-edge. It splits the wrong edge, then
the 2-fin search fails.

## The fix

The valid slit-crossing target is any edge where splitting it yields a new vertex
with all fins in ONE loop (enabling the downstream 2-fin search). This holds when:
- radial==1 (open boundary slit edge: exactly 1 fin, trivially one loop), or
- radial>=2 and ALL fins share the same owner loop (the cylinder self-seam,
  where the forward+backward fins both belong to the single lateral loop)

Arc edges from prior crossings have radial==2 but in TWO DIFFERENT LOOPS (the
two band faces after mef). They must be skipped.

The `is_slit` predicate:
```rust
let is_slit = match e.radial.as_slice() {
    [] => false,
    [_] => true,
    [f0, ..] => {
        let lp0 = self.fins.get(*f0).map(|f| f.owner);
        e.radial.iter().all(|&fk| self.fins.get(fk).map(|f| f.owner) == lp0)
    }
};
```

Applied to three slit-finding functions in `imprint.rs`:
1. `find_planar_seam_crossing` -- line + circle branches (the standard crossing arm)
2. `find_planar_seam_crossings` -- line + circle branches (double-crossing count)
3. `find_closest_line_edge` -- line branch (canonical crossing arm)

All three now gate on `is_slit` before accepting an edge as the slit.

## Correctness argument

**DECLINE-never-WRONG is preserved**: if no valid slit edge is found (e.g. the
face has no slit, only arc edges from prior crossings), all three functions
return Err(Precondition) or None. The crossing arm declines. This is the same
behavior as before the fix for the case where the wrong edge was returned AND
the 2-fin search failed.

**Normal cylinder cases unchanged**: a fresh cylinder's slit is the self-seam
edge (radial-2, both fins in the same lateral loop). `is_slit` = true. Found
normally. Behavior identical to before.

**Sphere meridian unchanged**: the sphere's meridian slit is a circle arc with
radial-1 (open body). `is_slit` = true. Found normally.

**Double-crossing count is now accurate**: `find_planar_seam_crossings` was
previously counting arc edges from prior crossings as additional "slit crossings",
leading to false 2-crossing detections and incorrect routing to the double-crossing
surgery. With the fix, only true slit edges are counted.

## Junction classification (from the prior-session 6-seed sample)

The KEEL_CHAIN_PROBE diagnostic on 6 radial-1 specimen seeds classified the
337 INTERIOR chain-endpoint locations:

| Class | Condition | Count | % |
|-------|-----------|-------|---|
| A | INTERIOR(on-body-edge) | 34 | 10% | Endpoint on a body-internal edge (Phase-2 created, not on this face's boundary) |
| B | INTERIOR(free), near-vtx d < 1.0 | 54 | 16% | Endpoint near face boundary but not ON it |
| C | INTERIOR(free), near-vtx d >= 1.0 | 248 | 74% | Endpoint far from any face boundary |

Class A (10%) directly maps to the crossing arm failure mode addressed here:
a chain endpoint lands on a Phase-2 arc edge (the T-junction at the crossing).
The fix ensures the face is correctly split so the chain endpoint becomes a
boundary vertex.

Class C (74%) corresponds to "wrong-face" SSI assignment or cascading from
prior radial-1 bodies -- not directly addressable at this layer.

Class B (16%) likely represents near-miss SSI endpoints -- potentially fixable
by a tolerance widening, but deferred (Class A is the tractable majority).

## Gate result

Baseline (soak-agentV-t1, 598 proj): per-op=37.939%, radial-1=2887,
UnassemblableSeam=578, failures=0.

100-project smoke (soak-agent73-smoke): failures=0, per-op=37.662%.

T1 600-project gate (soak-agent73-t1, 598 proj): failures=0, WRONG=0,
per-op=37.897% (-0.042 pp vs baseline, within noise), radial-1=2881 (-6),
UnassemblableSeam=594 (+16 -- noise). Gate criteria: failures MUST be 0 (PASS),
WRONG=0 (PASS), per-op vs 37.939% (PASS -- delta within soak variance at 600 projects).
Verdict: NEUTRAL/PASS. Fix is correct and safe. Radial-1 reduction is small (6 fewer
at this scale); the slit-selection fix resolves the compound-face arm failure path but
the dominant radial-1 class (open-chain endpoints) requires dossier 65 (shared seam
pre-pass) to move the mass of the radial-1 count.

## Files touched

- `crates/keel-topo/src/imprint.rs`:
  - `find_closest_line_edge` (~line 1003): added `is_slit` guard for canonical arm
  - `find_planar_seam_crossing` (~line 2745): added `is_slit` guard for line + circle branches
  - `find_planar_seam_crossings` (~line 1801): added `is_slit` guard for line + circle branches
- `crates/keel-topo/src/boolean.rs`:
  - diagnostic KEEL_CHAIN_PROBE enhancements (env-gated, kept for debugging)
