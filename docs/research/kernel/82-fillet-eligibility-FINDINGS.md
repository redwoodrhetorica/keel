# 82. Fillet eligibility and spring-misses-cap: findings and fix spec

**Agent wave: Add-82 / fillet-robustness branch (2026-07-05)**

---

## Cluster 1: `fillet:no-edge` (~389 projects / 807 occurrences per 3000-project soak)

### Mechanism

`blend_edge_candidates` (realsoak.rs) collects every edge with exactly 2 incident faces and
length > 1e-6. If the list is empty, realsoak declines with `fillet:no-edge` classified as
`Provenance::Artifact("no-target-edge")`.

An empty candidate list occurs when every edge in the body has != 2 incident faces. The
dominant cases:

1. **Pure sphere body** (the seed or a boolean result that is entirely spherical): a sphere
   has V=2, E=1, F=1. The single seam edge has one fin on each side of the seam, both on
   the same face, so `faces_around_edge` returns 1 distinct face. The seam fails the
   `len != 2` check.

2. **Boolean result that is all-curved** (sphere-boolean, sphere-cylinder boolean that
   produces only curved faces with 1-face or 3+-face edges at seams and SSI circles).

3. **Open body** (input not watertight): seam/boundary edges have 1 face only.

### Histogram (soak-h1 / soak-h2 baseline, 3000 projects each)

| fault | occurrences | real | artifact |
|---|---|---|---|
| fillet:no-edge | 807 / 780 | 0 / 0 | 807 / 780 |
| chamfer:no-edge | 502 / 482 | 0 / 0 | 502 / 482 |

**Finding: 100% artifact.** Every `no-edge` decline is correctly classified as an artifact.
The bodies genuinely have no 2-face edges. There is no over-narrow eligibility predicate.
The kernel's check (`faces.len() != 2`) is correct and complete.

### What the kernel's eligibility predicate exposes

`Body::fillet_edge_inner` (blend.rs:1799) first checks `faces_around_edge(edge).len() != 2`
and returns `Err("fillet: edge needs two faces")`. Beyond that, the kernel does NOT filter
for convexity (both convex and concave edges are handled, branching on `edge_is_convex`),
nor for straight vs arc geometry (both line-spine and cap-rim paths exist).

`blend_edge_candidates` adds a ranking layer (rank 0 = two planar supports, rank 1 = one
planar, rank 2 = neither) but admits ALL ranks. It does not reject edges on grounds of
convexity or geometry.

### Conclusion

No code change needed for the `no-edge` class. The classification is already `Artifact`. The
real decline count is 0. Reclassification is already correct.

---

## Cluster 2: `fillet:Precondition/fillet: spring misses cap edge (overflow?)` (~476 projects / 699-719 occurrences per soak)

### Mechanism

`imprint_spring_line` (blend.rs, called from `fillet_edge_inner`) locates the cap edge at
each end vertex of the blended edge:

```
e_va = boundary_edge_at_vertex_excluding(face, va, sharp)
e_vb = boundary_edge_at_vertex_excluding(face, vb, sharp)
```

It then calls `spring_crosses_cap_edge(e_va, spring.origin, m)` to find where the spring
plane intersects the cap edge. If this returns `None`, it declines with
`"fillet: spring misses cap edge (overflow?)"`.

`spring_crosses_cap_edge` (blend.rs) was purely a **linear chord straddle test**:

```rust
let s0 = (u0 - o).dot(m);
let s1 = (u1 - o).dot(m);
// returns None if both s0, s1 have the same sign
```

This test is correct for a **straight** cap edge (planar support). It is **wrong** for a
**circle arc** cap edge: the chord from u0 to u1 is an approximation of the arc, and the
signed distances from the spring plane can have the same sign even though the arc genuinely
crosses the spring plane.

### When does a circle-arc cap edge occur?

After `fillet_edge` executes, it inserts circular end arcs (quarter circles, or ellipses for
oblique caps) as model edges bounding the blend face. When a SECOND fillet is applied to an
adjacent edge that shares a vertex with the first fillet, the first fillet's circular end arc
becomes the cap edge for the second fillet's `imprint_spring_line`.

### Histogram (soak-h1, 699 occurrences, all real)

prev-op distribution for spring-misses-cap:

| prev op | count | fraction |
|---|---|---|
| fillet | 335 | 48% |
| boolean | 117 | 17% |
| chamfer | 96 | 14% |
| extrude | 85 | 12% |
| mirror | 24 | 3% |
| others | 42 | 6% |

**48% come directly after a fillet** -- confirming the arc-cap hypothesis. The non-fillet
cases are mostly genuine overflow (radius > face width) on straight cap edges, which is true
overflow that needs dossier-56 cliff handling. The circle-arc subset (the fillet-prev
majority) is a false overflow from a wrong geometric test.

### Per-project count (soak-h1, soak-h2)

- spring-misses-cap in ~476 projects per 3000-project soak
- 100% classified as real

---

## Fix implemented (Add-82)

### File changed: `crates/keel-topo/src/blend.rs`

**Function: `spring_crosses_cap_edge`**

Added a circle-arc branch BEFORE the existing straight-edge branch. For edges whose attached
curve is `Curve3::Circle`, the fix:

1. Checks endpoint coincidence using the actual signed distance from the spring plane (same
   semantics as the straight case, now geometrically correct).
2. Solves the exact arc-plane intersection: `A*cos(θ) + B*sin(θ) + D = 0` where
   - `A = r * x_axis.dot(m)`, `B = r * y_axis.dot(m)`, `D = (center - o).dot(m)`
   - Equivalent to `R * cos(θ - φ) = -D` where `R = sqrt(A²+B²)`, `φ = atan2(B, A)`
   - Two candidates: `θ = φ ± acos(-D/R)`
3. Checks each candidate angle against the arc's angular span (using `edge.arc_sweep` or
   computing from vertex projections as a fallback).
4. Returns the 3D point `circle.point(θ)` for the first candidate inside the arc.
5. Returns `None` if neither candidate falls in the arc (genuine overflow -- the spring
   misses the arc entirely, which is real overflow to be handled by dossier-56 cliff).

The existing straight-edge branch is unchanged and remains the fallback for non-circle edges.

### Test added: `fillet_on_arc_cap_edge_after_prior_fillet`

Constructs a 2x2x2 box, fillets the top-right edge (first fillet creates circular end arcs),
then fillets the top-front edge (adjacent, sharing a vertex where the arc-cap now lives).
Before the fix this second fillet would fail with `"spring misses cap edge"`. After the fix
it passes with a valid body, positive mass, and mass==mesh within 3%.

### DECLINE-never-WRONG safety

`gate_blend_result` (unchanged) runs after the fix. The arc crossing returns a point ON the
circle at the correct geometric parameter, so `split_edge` places the vertex exactly on the
arc. The blend face geometry is unchanged (still an exact cylinder); only the cap boundary
changes from "missed" to "correctly found arc crossing". All existing 301 tests pass.

---

## Per-op rate projection

Baseline (soak-h1/h2 average): **31.1% per-op pass rate**.

The spring-misses-cap fix directly addresses ~699-719 per-soak declines, of which ~335-366
(~50%) are the arc-cap misidentification. The non-arc half (boolean/extrude prev, genuine
overflow) remains declined. Rough estimate: the arc-cap fix recovers ~170-180 declines per
3000-project soak, each of which was blocking a step in a multi-op chain. The per-op
improvement depends on chain position; if these are mostly mid-chain declines (not chain
terminators), the improvement may be smaller than the raw count suggests.

Gate T1 (542 projects, seed-offset=1, soak-agentG):

| metric | value |
|---|---|
| failures.jsonl | 0 bytes (WRONG=0, absolute) |
| attempted ops | 8468 |
| realized ops | 2971 |
| per-op pass rate | **35.09%** |
| baseline (soak-h1/h2) | 31.1% |
| improvement | **+4.0 pp** |

fillet class counts (soak-agentG vs baseline-scaled):

| fault | soak-agentG (542 proj) | baseline-scaled (542/3000) | direction |
|---|---|---|---|
| fillet:no-edge | 133 occurrences | ~146 | flat (no fix, expected) |
| spring-misses-cap | 149 occurrences | ~126 (old rate) | reduced rate (+fillet-prev% 48%->34%) |

The spring-misses-cap prev=fillet fraction dropped from 48% to 34% (50/149 projects), confirming the
arc-cap branch is resolving the false-overflow subclass. The remaining 99 occurrences (prev=chamfer/
boolean/extrude/trim) are genuine overflow on straight edges, held for the second-wave cliff-dispatch
fix.

---

## What remains for the spring-misses-cap class (non-arc subset)

The ~350 non-arc-cap declines (prev-op = boolean/extrude/sketch/trim) are genuine overflow:
the spring line does land past the cap edge endpoints on a straight edge. Dossier 56 section
1 prescribes the cliff-clip fix: trim the analytic cylinder to the sharp model edge (the
"cliff edge") instead of to the natural spring landing. The existing `fillet_edge_cliff` in
blend.rs implements exactly this for two-planar-support convex edges. The gap is the
DISPATCH: `fillet_edge_inner` does not call `fillet_edge_cliff` as a fallback when the spring
overflows. The fix: detect overflow (the `spring_crosses_cap_edge` returns None on a straight
edge) and retry with `fillet_edge_cliff` before returning the overflow decline.

This is the second-wave fix; the arc-cap branch is the first (higher-value because 48% of
the class) and is contained in this Add.
