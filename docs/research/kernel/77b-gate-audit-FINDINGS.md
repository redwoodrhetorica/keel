# 77b (FINDINGS). The decline-detector audit: adequate, not over-strict; 83% of curved-gate declines are partial-imprint open sheets

## Status and posture

User-directed re-examination of the curved boolean gate (Adds 337-341, commits
`32a7f51`..`4a753af`, 2026-07-03/04). VERDICT: the detector is adequate and not
over-strict on the realsoak population; its design flaw was ATTRIBUTION (six
witnesses behind one opaque string), now fixed. WRONG=0 held through every
measurement. This file records the falsification trail so no future session
re-walks it.

## The witness-split composition (the load-bearing measurement)

With per-witness fault strings and RADIAL-FIRST attribution (Add 340), the
curved gate's declines on a 600-project bank read:

- 1773-1786 radial-1 open sheets (83%)
- 181 open_ratio > 5% (net-area watertightness)
- 72 op-volume bound violations
- 65 flux inconsistency on a genuinely cracked mesh
- 23 exact pair-oracle disagreements
- 12 gross mass-vs-mesh (> 25%)
- 7 flux inconsistency on a CLOSED mesh (the only analytic-mass-suspect class)

## Hypotheses TESTED AND FALSIFIED (do not re-walk)

1. **Tessellator cracks cause the flux declines** (Add 337 claim). Partially
   true as attribution, WRONG as mechanism: switching the gate witnesses to the
   conforming mesh (Add 338) and extending conforming coverage (Add 339) were
   both population-neutral.
2. **Chordal precision: the witness mesh is just coarse.** The refined-
   tessellation confirmation row (Add 340: re-tessellate at 1e-3*(1+diag),
   same 2% band, radial+bound+tight guards) rarely fires. KEEL_GATE_DEBUG
   showed why: on the declining bodies EVERY independent witness (gwn, refined
   tess, mesh, default tess) agrees with the others and sits 5-20% BELOW the
   analytic mass, and the bodies are radially unbalanced. The mass is the
   outlier because open sheets mis-integrate. Genuine malformations.
3. **Interior-point sampling drops the walls** (dent sampling / unswept-arc
   polygon poisoning). Both fixed (Adds 334 ride-alongs, 341); radial-1 count
   unmoved (1775 -> 1786, noise).
4. **Clip-endpoint sagitta faults the chain imprint.** Fin-sampled plane trim
   tester AND a declared endpoint-tolerance band consumed by the chain
   matcher: both neutral (reverted, tree clean at `4a753af`).

## The surviving mechanism (proven by elimination + advisory histogram)

Radial-1 bodies carry COMPLETE RECTANGLES of missing walls. Their first
advisory faults (12-specimen histogram, KEEL_RADIAL_DEBUG):

- 42% `Topo(Precondition("open chain end not on boundary"))`
- 14% `IntersectionFailed`
- 13% `crossing imprint: expected two seam fins at the crossing`
- 11% `double crossing: no seam sub-arc between the crossings`
- 9% none (clean imprint)
- 6% `unlocated seam component (non-planar multi-cut face)`
- smaller: sector split / seam synthesis / lateral slot preconditions

**When an imprint step faults, the face never splits; classification keeps or
drops the whole face; either way the assembly ships open boundaries.** The
decline worklist is therefore the imprint fault classes themselves (dossier
73's seam-junction layer), NOT the gate, NOT tessellation, NOT classification.

## Replay kit

`KEEL_REPRO=<seed> target/release/examples/realsoak.exe` with:
`KEEL_BOOL_DEBUG=1` (gate numbers + stitch dumps), `KEEL_GATE_DEBUG=1`
(per-witness gate row: self/bound/tight/meshc/radial/gwn/vref/mass),
`KEEL_RADIAL_DEBUG=1` (radial-1 edge dump + first advisory),
`KEEL_CHAIN_PROBE=1` (OCPROBE at the open-chain fault site),
`KEEL_CRACK_DEBUG=1` (odd-use mesh-edge histogram by surface class; NOTE it
counts collinear T-junctions, which are benign). Radial-1 specimen seeds:
11400715918834826698, ..26706, ..27260-27272 (soak-w6/declines.jsonl).

## Related

Dossier 77 (watertightness witness) built the radial net this audit leans on.
Dossier 73 owns the surviving worklist. Dossier 78 (in progress) dissects the
dominant "open chain end not on boundary" class.
