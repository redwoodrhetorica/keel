# 87 (FINDINGS). Class-C endpoint investigation: wrong-face SSI assignment, two fix attempts, both null

## Status

Investigated 2026-07-09 on branch `fillet-robustness` (agentCC).
Final tree state: BOTH fix attempts REVERTED. boolean.rs and imprint.rs carry no
changes from this investigation. Suite 301/301 green post-revert.

## Background

Dossier 86 classified 337 INTERIOR chain-endpoint locations from a 6-seed radial-1 sample:

| Class | Condition | Count | % |
|-------|-----------|-------|---|
| A | INTERIOR(on-body-edge) | 34 | 10% |
| B | INTERIOR(free), d < 1.0 | 54 | 16% |
| C | INTERIOR(free), d >= 1.0 | 248 | 74% |

Class C was attributed to "wrong-face SSI assignment or cascading from prior radial-1
bodies." This dossier attacks Class C directly.

Baseline (soak-agent73-t1, 598 proj): per-op=37.897%, radial-1=2881,
UnassemblableSeam=594, failures=0.

## Investigation: 8-specimen replay

8 radial-1 specimens replayed from soak-w6/declines.jsonl with KEEL_CHAIN_PROBE=1.

Total OCPROBE chain endpoints counted (both end0 and endL per probe):
- On-boundary: 148 (52%)
- Class A INTERIOR(on-body-edge): 30 (10%)
- Class B INTERIOR(free, d<1.0): 7 (2%)
- Class C INTERIOR(free, d>=1.0): 99 (35%)

Class C breakdown:
- planar face, nloops=1: 85 (86%)
- non-planar face, nloops=1: 14 (14%)
- nloops > 1: 0 (0%)

Distances for Class C: min=1.095, median=5.131, max=49.08.

## Hypothesis testing

### H2: Inner-loop ignored by face_trim_tester (FALSIFIED)

ALL 99 Class C endpoints occur on nloops=1 faces. There are no inner holes.
`face_trim_tester` using the outer loop only is correct for these faces.
H2 contributes zero of the observed Class C endpoints.

### H1: Wrong-face SSI assignment (CONFIRMED, dominant mechanism)

For the plane-plane SSI clip (boolean.rs, seam generation), the clip computes:
- ia = [a0, a1]: the parameter range where the SSI line is inside face_a's outer polygon
- ib = [b0, b1]: the parameter range where the SSI line is inside face_b's outer polygon
- Joint = [max(a0,b0), min(a1,b1)]

When face_a is LARGE (outer polygon contains the entire seam extent) and face_b is the
CONSTRAINING face (its outer polygon boundaries set t0 and t1), the seam is also
assigned to face_a with joint endpoints that sit INTERIOR to face_a's boundary.
face_a's outer polygon contains the endpoint because the large face's boundary is far
away.

Evidence from seed ...696: large planar face with outer polygon at y=+/-93. Tool face
constrains the clip to y=+/-19.5. The seam endpoint at y=19.5 is interior to the large
face (distance ~73.5 to the face boundary at y=93). `edge_containing_point` returns
None at this point: no body edge exists there.

### H3: Cascade (PRESENT, secondary)

When a face is not split by a failing seam, subsequent operations on related faces also
encounter interior endpoints on the same unsplit face. The 8-specimen sample shows 3-15
interior endpoints per specimen cascading from a single wrong-face assignment.

## Fix attempt 1: on_boundary gate at seam generation (REVERTED, broke 37 tests)

Tried to detect wrong-face seams at GENERATION TIME in the plane-plane clip by comparing
clip intervals: if the joint start (t0) was constrained by face_b (t0 = b0 > a0), mark
on_boundary_a = true so imprint_operand skips face_a. This broke 37 tests including the
basic guillotine boolean.

Root cause of breakage: the interval condition cannot distinguish between:
(a) Wrong-face: the joint endpoint is interior to face_a; no sibling seam will ever
    create an edge there.
(b) Correct case: the joint endpoint is interior to face_a's ORIGINAL boundary, BUT a
    sibling seam (processed earlier in the same Phase-2 pass) creates a body edge there,
    and the T-junction repair attaches this seam to it. The guillotine tests are exactly
    this case.

## Fix attempt 2 (Option B): silent skip in imprint_open_chain (REVERTED, T1 neutral)

When the boundary precondition fails AND the failing endpoint is genuinely free (both
`edge_on_face_containing` from the T-junction repair and body-wide
`edge_containing_point` return None), return `Ok(vec![])` instead of
`Err(Precondition("open chain end not on boundary"))`. Immune to the attempt-1 breakage
because it runs AFTER T-junction repair has had its chance. Class-A endpoints
(on-body-edge) still Err.

Gate results:
- Suite: 301/301 green.
- Smoke (100 proj, seed 1): failures=0, WRONG=0, per-op=37.7%.
- T1 (600 proj, seed 1, soak-agentCC): 598 completed, failures=0, WRONG=0,
  per-op=37.739% (baseline 37.897%, -0.158pp), radial-1=2879 (baseline 2881),
  UnassemblableSeam=593 (baseline 594).

Verdict: NEUTRAL on radial-1 (-2, noise), slightly negative on per-op, and it LOSES
diagnostic attribution (the named fault "open chain end not on boundary" becomes an
anonymous radial-1/AssemblyFailed downstream). REVERTED per revert-on-evidence.

### Why the skip does not drain radial-1

Skipping the wrong-face seam copy avoids the FAULT but not the FAILURE. The op
previously declined at the imprint fault; with the skip it declines at ASSEMBLY instead
(radial-1 open boundary), because the underlying divorce is still present: the two
operands' imprints of the shared seam region do not pair at stitch. The wrong-face copy
was never the thing blocking assembly; it was a symptom. The correct face pair's seam
still subdivides at different parameters on each operand (dossier 65), so the stitch
mispairs regardless.

## Conclusion

Class C is not fixable at the clip layer or the imprint-precondition layer:

1. Generation-time detection (attempt 1) is impossible without knowing which sibling
   seams will create edges first: a circular dependency.
2. Imprint-time skipping (attempt 2) removes the symptom, not the assembly failure.

Class C endpoints are a DIAGNOSTIC SIGNATURE of the dossier-65 seam divorce, not an
independent failure class. The wrong-face seam copies exist because seam generation is
per-face-pair with no canonical shared-seam identity; once the dossier-65 canonical
pre-pass exists (compute N(C) once, subdivide the shared seam once, both operands use
identical sub-edges), the wrong-face copies either disappear (deduped against the
canonical seam) or become harmless (their endpoints land on canonical nodes that ARE
on boundaries).

RECOMMENDATION: stop attacking Class C directly. The mass is behind dossier 65's
BOPDS-style canonical sub-edge list (dossier 85 Parts 4-7 reached the same conclusion
from the S1/S2/S3 direction). The two null results here triangulate with the S2/S3
null results: every peripheral entry point into the seam-divorce problem is neutral;
only the core refactor moves it.

## Files touched (final state)

None. Both attempts reverted; boolean.rs and imprint.rs match the pre-investigation
tree. This document and AGENT_STATUS.md entries are the only artifacts.
