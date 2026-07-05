# Dossier 78 — "open chain end not on boundary": proven mechanism + fix spec

Fault string: `TopoError::Precondition("open chain end not on boundary")`, raised in
`Body::imprint_open_chain` (crates/keel-topo/src/boolean.rs). First advisory fault in
~42% of the radial-1 open-sheet gate declines (83% of curved-gate declines).

## What the probe shows (KEEL_CHAIN_PROBE / _PROBE2, enriched at the fault site)

Across 200 projects (seed 7): **8674 fault-lines**. Every single one:
`surf=cyl/cone/sphere` (NEVER planar), `nloops=1`, `chainlen=2` (a single seam segment).
One end sits exactly on a loop vertex (`d=0`); the OTHER end is in the face interior.

Distance of the OFFENDING (interior) end to the nearest boundary EDGE:

| bucket | share |
|---|---|
| <= 1e-6 (true tolerance miss) | 1.3% |
| 1e-6 .. 1e-2 | 0.6% |
| 1e-2 .. 0.5 (possible arc sagitta) | 9.7% |
| 0.5 .. 2 | 23.9% |
| 2 .. 5 | 27.4% |
| > 5 | 37.3% |

**~88% of offending ends are > 0.5 units from ANY boundary edge.** This is NOT a
tolerance/sagitta problem (etol = 1e-7 throughout). The endpoint is *genuinely* deep in
the interior of the target face. Sagitta (falsified hypothesis 3) is a <10% minority; the
true-tolerance class is <2%.

## The proven mechanism (specimen 11400715918834827260, a booleanD on a cylinder wall)

The target is a CYLINDER LATERAL face. The tool cuts it along many PARALLEL VERTICAL
RULINGS (each a straight seam segment from the bottom rim to the top rim of the wall).

- OCDISP dump: 40 chains dispatched to this class are all `multi=true`,
  `ncomps_seams=1`, `chainpts=2` — i.e. `seam_components` split the rulings into ONE
  COMPONENT PER RULING. They are parallel and touch only at distinct rim points, so the
  union-find in `seam_components` never joins them (line 7191); each ruling is its own
  component, so `comps.len() > 1` -> `multi = true`.

- Because `multi`, the dispatch (boolean.rs ~9243) RELOCATES each component to
  `curved_face_containing(seam_MIDPOINT)`. For a cylinder, that helper (line 7532) accepts
  any fragment whose **height band** [lo,hi] contains the midpoint's axial height —
  IGNORING the angular position. Sibling wall fragments share the same height band and
  differ only in angular extent, so the midpoint probe returns the FIRST fragment by
  height, which is frequently the WRONG angular fragment.

- Concretely: chain = `(2.134, 10.817, -3.971) -> (2.134, 10.817, +5.247)`.
  The chosen fragment (OCLOOP Key(0g0)) has a 6-vertex loop whose vertices sit at
  z = -3.971 (bottom rim, includes the point (2.134, 10.817, -3.971)) and z = +5.247
  (top rim), but at THIS ruling's angular position (x=2.134, y=+10.817) the top rim vertex
  it needs, (2.134, +10.817, +5.247), is **NOT** on this fragment — it belongs to the
  ADJACENT fragment created by an earlier ruling's `split_face`. Nearest vertex on the
  chosen fragment is 9.218 units away. `loop_fin_ending_at_point(face, endL)` finds nothing
  -> Precondition fault -> the face never splits -> open boundary -> radial-1 decline.

So the seam endpoint IS a real shared node on the assembled body (the RADIAL1 dump shows
edges terminating exactly at (2.134, 10.817, 5.247)), but it lives on a SIBLING fragment.
The relocation put the chain on a fragment that owns only ONE of its two endpoints.

16 of the 40 dispatches relocated to a fragment != the original face; the 14 faults all
fall in that relocated set. This is the dossier-65 shared-node divorce expressed at the
level of ONE operand's OWN sequential `split_face` calls: an arrangement of parallel
rulings that must be imprinted TOGETHER is instead processed one component at a time, and
the midpoint-based relocation strands the later components on the wrong fragment.

Secondary (minority) sub-mechanisms under the same fault string, seen on other specimens:
- seed ...698 (`multi=false`): both ends genuinely interior (d(e) ~4.3). A seam whose two
  endpoints do not reach THIS face's boundary at all (a partial/clipped seam that stops
  short, or a ruling on a face already reduced by a prior split to not span the seam).
- seed ...706: one end near an arc at d(e) ~0.22 = a rim-arc SAGITTA miss, because the rim
  edge is a NURBS circle (not a typed `Circle`/`Ellipse`), so `conic_arc_split_rel`
  (line 3944) returns None and only the CHORD test runs. This is the <10% sagitta tail.

## Which code path produces the bad end

`imprint_operand` dispatch, boolean.rs ~9242-9259: the `if multi { ... }` relocation.
`let probe = curve_point(&seams[comp[0]].curve, 0.5);` then
`curved_face_containing(&working, probe, etol)`. The angular-agnostic
`face_height_band` acceptance in `curved_face_containing` (cyl/cone branch, line 7546/7556)
is the specific weakness: it certifies a fragment by axial height only.

## Fix specification

**Function:** `imprint_operand`, the `let target = if multi { ... }` block (boolean.rs
~9243).

**Change:** select the relocation target as the fragment whose boundary actually contains
BOTH chain endpoints, not the fragment whose height band contains the midpoint. The chain
endpoints are `curve_endpoints(&seams[comp[0]].curve)` (for a single-segment component) —
more generally the two extreme endpoints of the assembled chain. Algorithm:

1. Compute the two chain endpoints `p0, pL` (from `assemble_open_chain(&eps)` extremes, or
   for the common `comp.len()==1` case directly from `curve_endpoints`).
2. Among all candidate faces returned by the existing containment probes on the MIDPOINT
   (keep the current union: planar/curved/sphere) AND their angular siblings, pick the
   first `fk` such that BOTH:
   `working.loop_fin_ending_at_point(fk, p0, etol).is_some() || working.edge_on_face_containing(fk, p0, etol).is_some()`
   AND the same for `pL`.
3. If a fragment owning both endpoints exists, target it. If none does, KEEP the current
   midpoint target (behavior unchanged for the cases that already worked) — the endpoint
   membership becomes a PREFERENCE, never a new decline, so DECLINE-never-WRONG and the
   existing pass set are both preserved.

Simplest correct realization that needs no new face enumeration: iterate
`working.face_keys()` (or, cheaper, the faces sharing the original `face`'s surface) and
choose the first whose boundary owns both endpoints; fall back to the midpoint target.

**What stays declined:** seeds where NO fragment owns both endpoints — genuinely
short/partial seams (the ...698 class) and seams that span a prior split with no single
child owning both ends. Those remain an honest decline (the arrangement-level fix, a curved
analogue of `try_imprint_chain_arrangement` that imprints all sibling rulings at once, is
the follow-up for that residual). The sagitta tail (<10%, ...706) is a separate, smaller
fix in `edge_on_face_containing` / `loop_fin_ending_at_point` (NURBS-circle-aware boundary
test) and is out of scope here.

**Expected effect:** drains the dominant stranded-relocation share of radial-1 (the 16/40
relocated dispatches per specimen), converting them from decline to a correct split, while
leaving the genuinely-open cases declined. WRONG stays 0 (a mis-targeted split that would
produce a bad body still fails the downstream radial-balanced watertightness gate).
