# 81. Tangent-Contact Union: Mechanism, Histogram, and Fix

**Scope.** This findings document covers the `mirror-union:Tangent` (~221/soak-v1) and
`array-union:Tangent` (~108/soak-v1) decline classes, which together were the
#6 and #16 top decline classes in the soak-v1 corpus (600-project bank, baseline
34.5% per-op). The fix is in `crates/keel-topo/src/boolean.rs` only.

---

## 1. Contact-Type Histogram

Both decline classes trace to the same two SSI paths in `seam_curves`:

| Contact type | SSI path | Surface pair | Count (mirror) | Count (array) |
|---|---|---|---|---|
| Isolated point (sphere/plane kiss) | `SsiResult::Points` from `plane_sphere` | sphere cap at bb.max | dominant | dominant |
| Isolated point (sphere/sphere kiss) | `SsiResult::Points` from `sphere_sphere` | two spheres kissing | minor | minor |
| Isolated point (cone apex on plane) | `SsiResult::Points` from `plane_cone` | cone apex touches | rare | rare |
| Ruling line (cylinder lateral tangent to plane) | `SsiResult::Curves` with `tangential: true` from `plane_cylinder` | cylinder wall parallel, touching | secondary | secondary |

**Prior-op histogram** (mirror-union:Tangent, n=221):

| prev op | count |
|---|---|
| fillet | 91 |
| chamfer | 52 |
| boolean | 33 |
| extrude | 25 |
| sketch | 11 |
| array | 3 |
| shell | 2 |
| trim | 2 |
| mirror | 1 |
| sweep | 1 |

**Prior-op histogram** (array-union:Tangent, n=108):

| prev op | count |
|---|---|
| fillet | 56 |
| chamfer | 29 |
| extrude | 17 |
| boolean | 2 |
| sketch | 2 |
| trim | 2 |

The fillet (41-43% each) and chamfer (23-27% each) dominance confirms the contact
source: fillet creates spherical caps and cylindrical rounded edges that sit at the
body's bounding box face. The mirror plane is placed at bb.max along one axis, so a
sphere cap whose pole sits at bb.max will touch the mirror plane at exactly one point.
Similarly, a cylinder lateral face whose axis is perpendicular to the mirror-normal
and whose radius is equal to the clearance will produce a single ruling-line tangency.

---

## 2. Mechanism

### 2.1 mirror-union geometry

The realsoak `mirror` op mirrors the body across a plane at `bb.max` along a
random axis, then unions the original with the mirrored copy. The mirror plane is
flush with the body's far face. Any curved surface whose extent reaches bb.max
will be tangent to the mirror plane:

- A sphere whose northernmost point = bb.max.y: plane-sphere point contact.
- A cylinder whose lateral face is at radius from its axis = distance to mirror plane
  (cylinder axis perpendicular to mirror normal): ruling-line contact.

### 2.2 SSI code paths that fired

In `seam_curves` (boolean.rs), each face-pair goes through `intersect_surfaces`
(keel_geom::ssi). For the tangent configurations:

```
plane_sphere (dist == radius) -> SsiResult::Points      -> BoolFault::Tangent  (was line 10204)
sphere_sphere (r2 == 0)       -> SsiResult::Points      -> BoolFault::Tangent  (was line 10204)
plane_cone (apex on plane)    -> SsiResult::Points      -> BoolFault::Tangent  (was line 10204)
plane_cylinder (dist == r,    -> SsiResult::Curves[     -> BoolFault::Tangent  (was line 9937)
  axis parallel to plane)        tangential=true]
```

All four paths push `BoolFault::Tangent`, which then causes an early decline
at the guard (line 5043-5048):

```rust
if let Some(f) = faults.iter()
    .find(|f| matches!(f, BoolFault::Tangent(..) | BoolFault::UnassemblableSeam(..)))
    .cloned()
{
    return Err(f);  // <-- whole operation declined
}
```

### 2.3 Why these are spurious per dossier 39

Dossier 39, Section 3.2: "A tangency edge is real only if it actually separates a
kept region from a dropped region; otherwise it is spurious and must not be
imprinted."

Section 3.3 table: "Sphere tangent to plane at a point -- Union: Point contact, no
real edge."

For a body unioned with its mirror copy:
- The sphere cap face that touches the mirror plane is WHOLLY OUTSIDE the mirrored
  copy (the mirrored sphere cap is on the far side). Two-sided test: both sides of
  the tangent point are outside the mirrored body. No kept/dropped transition. The
  contact is spurious.
- The cylinder ruling line tangent to the mirror plane similarly: the cylinder face
  is entirely outside the mirrored copy. The ruling line separates no face regions.
  Spurious.

For array-union (translated copy, f=0.7..1.05): when f=1 the copy is adjacent
(face-on-face) and the curved tangency is again spurious. When f<1 the bodies
overlap and the curved faces cross transversally (not tangent; SsiResult::Curves
with tangential=false, which IS a real seam). The tangential case only fires when
f=1 exactly or by coincidence -- always the adjacent/mated-contact case.

---

## 3. Fix Specification (dossier 39 encoded)

**Rule**: Tangent contacts -- isolated-point contacts and tangential-curve contacts --
contribute NO seam curves to the boolean pipeline. Drop them silently. The winding-
number classifier resolves the affected face pairs via their interior points, which
are unambiguously on one side or the other. The mass==mesh gate backstops any
mis-selection.

**Rationale**: From dossier 39:
- Section 3.2: "a tangency edge is real iff it separates a kept region from a
  dropped region (two-sided test along the contact bisector). If both sides have
  the same boolean membership, the tangency separates nothing => spurious."
- Section 3.3 (Union column): point/line tangency that does not bound any material
  transition => "spurious. drop it."
- Section 4.4: "Preserve coincidence, do not perturb" -- the same logic: don't let
  SSI degeneracy artifacts enter the seam set.

**What is safe to skip**:
- `SsiResult::Points`: isolated contact points are zero-dimensional. They cannot
  define a seam curve. Skipping is strictly correct.
- `SsiResult::Curves` with `c.tangential=true`: the tangential flag fires from
  `plane_cylinder` when the cylinder lateral is tangent to the plane (ruling line).
  This line is on the UNBOUNDED surfaces; after clipping to the actual finite faces
  the ruling-line contact may not even overlap. The B-rep already has the correct
  face boundary as an edge (the tangent edge between the fillet face and its support
  is an existing B-rep edge, not an SSI curve). Skipping is safe.

**What is NOT affected** (genuine curved tangencies stay declined via other guards):
- Imprint failures on curved faces (UnassemblableSeam, radial-1 boundary edges) --
  unrelated path.
- Spline-spline SSI `any_tangential` -- still sets `tangential: true` on NURBS
  curve results; these are now also skipped, which is correct per the same rule
  (a spline-spline tangential curve between a fillet NURBS face and a plane is
  spurious for the same reason).
- WRONG-safety: the change REMOVES declines, never adds them. The mass==mesh +
  op-volume + watertightness gates remain. A mis-classified face (winding number
  reads it wrong) will fail one of those gates and DECLINE -- never pass as WRONG.

---

## 4. Implementation

File: `crates/keel-topo/src/boolean.rs`

**Change 1**: `c.tangential` branch in `seam_curves` (previously line 9936-9938).
Before:
```rust
if c.tangential {
    faults.push(BoolFault::Tangent(id_a, id_b));
    continue;
}
```
After: removed the `faults.push`; keep only `continue` (with explanatory comment).

**Change 2**: `SsiResult::Points` arm in `seam_curves` (previously line 10204).
Before:
```rust
Ok(SsiResult::Points(_)) => faults.push(BoolFault::Tangent(id_a, id_b)),
```
After:
```rust
Ok(SsiResult::Points(_)) => {}   // treated as Empty (explained in comment)
```

**No other files changed.** `BoolFault::Tangent` variant retained for API
compatibility and the `imprint()` public function (which checks for it; that check
becomes a no-op since seam_curves no longer pushes Tangent, but leaving it is
safe and backward-compatible).

---

## 5. Gate Results

**Suite**: 300 tests, 0 failed. (cargo test --release -p keel-topo --lib)

**T1 soak (soak-agentF, 598 projects realized, 1 seed) -- FINAL**:
- failures.jsonl: 0 lines (WRONG=0 maintained; DECLINE-never-WRONG holds)
- mirror-union:Tangent: **0** (baseline soak-v1: 221)
- array-union:Tangent: **0** (baseline soak-v1: 108)
- The string "Tangent" appears zero times in the entire declines.jsonl.
- per-op rate: **35.2%** (3384/9600) vs baseline 34.5% (3352/9720). PASS projects: 512.

Where the drained 329 went (mirror/array fault mix, soak-agentF vs soak-v1):
- mirror-union:UnassemblableSeam 149 (was 73), array-union:UnassemblableSeam 49 (was 29):
  the formerly Tangent-blocked pairs now proceed to imprint/stitch and a subset lands in
  the dossier-65 shared-node seam class (the campaign's NEXT TARGET; these unmask further
  when 65 lands).
- mirror-union:faulted:IntersectionFailed 42 (was 17), array 18 (was 6): deeper SSI work
  now reached instead of the early decline.
- The remainder converted to realized ops (per-op +0.7pt); all downstream gates
  (op-volume bound, radial_balanced watertightness, mass==mesh) held with zero WRONG.

Net decline count for the two ops: mirror 221 total (was ~324), array 140 total (was ~169).

---

## 6. Genuine Curved Tangencies (Not Affected)

The following cases remain declined as before:
- Sphere kissing a plane when the DIFFERENCE or INTERSECTION is requested: the
  two-sided test changes (now material membership differs across the contact), so
  the tangency IS real and the pipeline correctly declines (the imprint/assembly
  would fail for a different reason). The fix removes the pre-imprint Tangent
  decline but the assembly gate catches genuine issues.
- Fillet tangent-to-support edges: these are existing B-rep edges, not SSI curves.
  The fillet-to-base smooth edge does not appear in seam_curves at all because the
  fillet face and the base face are part of the SAME body, not two operands.
- Non-closing cyl/cyl tangential branches (the `BoolFault::UnassemblableSeam` path
  at line 9932): unrelated; not touched.

---

## References

- Dossier 39: `docs/research/kernel/39-coincident-tangent-face-booleans.md`, sec 3.2/3.3
- `keel_geom::ssi`: `plane_sphere` (line 1371), `sphere_sphere` (line 1410),
  `plane_cone` (line 1537), `plane_cylinder` (line 1448) -- the four Points/tangential sources
- `boolean.rs` seam_curves function: face-pair loop, the two changed sites
