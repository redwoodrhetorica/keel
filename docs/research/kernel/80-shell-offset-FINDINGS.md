# 80. Shell Offset Preconditions: Investigation Findings

**Date:** 2026-07-04  
**Branch:** fillet-robustness  
**Agent:** AgentE (shell.rs / tweak.rs scope)

---

## 1. The Two Decline Classes

Both failure messages originate in `crates/keel-topo/src/tweak.rs::offset_body_with` (NOT in `shell.rs` itself, which just calls `offset_body_with`).

### Baseline counts (soak-w6 + soak-w9 combined)

| Fault string | Declines | Real | Artifact (thickness-exceeds-wall) |
|---|---|---|---|
| `shell:Precondition/offset_body: unsupported face surface` | 366 | 0 | 366 |
| `shell:Precondition/offset_body: non-simple vertex` | 252 | 8 | 244 |
| **Total** | **618** | **8** | **610** |

**Key finding: 98.7% of these declines are correct declines.** The `thickness-exceeds-wall` artifact classification in realsoak.rs (line 1120) fires when `t >= 0.5 * min_wall_thickness`, computed by `Body::min_wall_thickness()` BEFORE the `hollow(t)` call. In those cases the offset would genuinely cross the medial axis, so the decline is correct geometry behaviour. Fixing the two code-level preconditions will NOT convert these 610 to passes; it will change the error message to something downstream (degenerate corner, assembly failed) - which is also correct behaviour.

Only 8 declines are classified `real` (sane `t`, fixable geometry), all `non-simple vertex`, zero `unsupported face surface`.

---

## 2. Decline Class 1: "unsupported face surface" = Cone face

### Root cause

`offset_analytic_surface` in `tweak.rs` (line 100) has:
```rust
Surface3::Cone(_) => None,
```

This returns `None` for any body that has a cone face, causing immediate decline before thickness even matters.

### Where cone faces come from

| Previous op | Count |
|---|---|
| fillet | 188 |
| chamfer | 50 |
| extrude | 58 |
| sketch | 28 |
| boolean | 24 |
| sweep | 10 |
| other | 8 |

Chamfer operations create truncated-cone (lateral) faces. Fillet creates toroidal corner patches but can create cone-adjacent geometry. `extrude` and `sketch` can produce conic swept solids.

### The fix that already exists but is not wired up

`crates/keel-geom/src/offset.rs::offset_surface` already implements the exact cone offset:

```rust
Surface3::Cone(c) => {
    // d/cos(half_angle) shifts the equatorial radius;
    // axis and half_angle are unchanged (offset of a cone is a coaxial cone).
    let r = c.radius + d / c.half_angle.cos();
    (r > 0.0).then(|| Surface3::Cone(Cone3 { frame: c.frame.clone(), radius: r, half_angle: c.half_angle }))
}
```

This is mathematically correct: the cone's outward normal makes angle `half_angle` with the equatorial plane, so a displacement of `d` along the normal moves the equatorial radius by `d / cos(half_angle)`. The axis and cone angle are preserved (parallel cones remain parallel; the offset of a cone is a coaxial cone of the same apex angle). This passes the existing `cone_offset` unit test in `offset.rs`.

### Fix spec

Replace the local `offset_analytic_surface` in `tweak.rs` with a call to `keel_geom::offset::offset_surface`. The `sense` parameter in `offset_body_with` controls sign: `dist = if sense { d } else { -d }`, which matches the convention in `offset_surface` (positive `d` = outward). The two implementations handle sign identically for plane/cylinder/sphere/torus (verified by inspection), so the drop-in replacement is safe.

Alternatively, add the cone arm to `offset_analytic_surface` (copy from `offset.rs`).

### Impact estimate

Cone support enables shells of chamfered bodies (real CAD workflow: extrude -> chamfer -> shell). Currently this always declines. After the fix, sane-thickness chamfered bodies will attempt the shell. The 366 artifact cases will still decline but with a downstream reason (degenerate corner, assembly failed) - that is correct.

---

## 3. Decline Class 2: "non-simple vertex" = vertex with != 3 incident faces

### Root cause

`offset_body_with` (line 737):
```rust
if faces.len() != 3 {
    return Err(TopoError::Precondition("offset_body: non-simple vertex"));
}
```

The shell requires every vertex to have exactly 3 incident faces (3-valent, so that a unique intersection point is determined by the 3 offset surfaces). This is violated in two distinct topology classes:

**Class A: 2-valent cylinder seam vertex.** A cylinder body (lateral face + top cap + bottom cap) has 2 vertices at the seam endpoints. Each seam vertex has only 2 incident faces: the lateral cylindrical face and one cap. This is the `wf42`/`wf237` case (hollow_pierce on a cylinder) documented in `wf_c.rs:1050` and `wf_l.rs:1003`.

**Class B: 4+-valent corners.** After boolean/array/mirror operations on planar solids, T-junction vertices appear where 4 or more faces meet. These arise e.g. when a rectangular body is mirror'd and the two copies meet, creating a 4-face vertex at the shared edge.

### Prev op breakdown (252 non-simple vertex declines)

| Previous op | Count |
|---|---|
| boolean | 72 |
| sketch | 56 |
| mirror | 38 |
| extrude | 34 |
| array | 24 |
| chamfer | 14 |
| sweep | 6 |
| fillet | 4 |
| trim | 4 |

Boolean (72) and sketch (56) dominate: these can create 4-valent corners when two edges become coincident after the operation.

### Fix spec for Class A (2-valent seam vertex)

The LM solver `solve_three_surfaces` is already generalized to any N via J^T J (a 3x3 normal equation regardless of N). For N=2 (underdetermined: two surfaces intersect in a curve rather than a point), LM finds the minimum-norm step and converges to the closest point on the intersection curve to `init`. For a cylinder seam vertex:

- `init` = pre-offset seam point (on the cylinder axis, at the cap)
- surfaces = {offset cylinder, offset cap plane}
- the intersection is the offset circle; `init` is on the axis, and LM moves to the nearest point on that circle = the seam point at the same angular position

This is the correct behavior. The solve will return the correct offset seam vertex.

Implementation: generalize to `solve_n_surfaces(surfs: &[&Surface3], init: Vec3) -> Option<Vec3>` using the same LM loop but accumulating J^T J and J^T f over `surfs.len()` rows. Convergence check stays the same; the residual `Vec<f64>` replaces `Vec3`. For N=1 this is a projection (unnecessary here). For N=2 it finds the closest intersection curve point. For N=3 it is the existing 3-surface solver. For N>3 it is a least-squares fit (overdetermined).

### Fix spec for Class B (4+-valent corners)

For N>3 faces at a vertex (overdetermined system), the LM solver with J^T J naturally computes the least-squares intersection. This is the correct answer for cases where all N faces should pass through the same offset corner (a T-junction vertex where the geometry is consistent). If the system is inconsistent (faces don't all meet at a point), `solve_n_surfaces` will return `None` and the shell declines honestly - correct.

### Impact estimate

Class A fix (cylinder seam): enables shelling of un-filleted cylinders, a basic solid primitive. The `wf42`/`wf237` test cases will pass. Since the 8 real declines include non-simple vertex from array/trim/mirror (not raw cylinders), their bodies likely have Class B corners.

Class B fix (N>=4): may convert some of the 8 real declines to passes if the body's 4-valent corners are geometrically consistent. No guarantee - the downstream assembly (combine_containment + boolean fallback) still gates on mass==mesh.

---

## 4. Fix Implementation Plan

### Step 1: cone offset in offset_body_with (low risk)

In `tweak.rs::offset_analytic_surface`, change:
```rust
Surface3::Cone(_) => None,
```
to:
```rust
Surface3::Cone(c) => {
    let nr = c.radius + if sense { dist } else { -dist } / c.half_angle.cos();
    if !(nr.is_finite() && nr > 1e-9) { return None; }
    Some(Surface3::Cone(keel_geom::surface::Cone3 {
        frame: c.frame.clone(),
        radius: nr,
        half_angle: c.half_angle,
    }))
}
```

Note: the sense-sign convention must match the existing cylinder/sphere handling. In `offset_body_with`, `dist(f)` is negative for an inward shell (since hollow calls `offset_body_with(|f| -thickness(f))`), and the existing cylinder arm uses `c.radius + if sense { dist } else { -dist }`. The cone arm must match exactly.

### Step 2: generalize vertex solver (moderate risk)

Replace `solve_three_surfaces` with `solve_n_surfaces(surfs: &[&Surface3], init: Vec3) -> Option<Vec3>`:

```rust
fn solve_n_surfaces(surfs: &[&Surface3], init: Vec3) -> Option<Vec3> {
    let n = surfs.len();
    assert!(n >= 2, "need at least 2 surfaces to constrain a vertex");
    let scale = 1.0 + init.norm();
    let mut p = init;
    let mut lambda = 1e-3;
    let mut prev_cost: f64 = surfs.iter().map(|s| s.implicit(p).powi(2)).sum();
    for _ in 0..200 {
        // J^T f and J^T J, accumulated over all n surfaces.
        let mut jtf = Vec3::ZERO;
        let mut a = [[0.0f64; 3]; 3];
        let mut cost = 0.0;
        for s in surfs {
            let fi = s.implicit(p);
            let gi = s.implicit_gradient(p);
            jtf = jtf + gi * fi;
            // Accumulate outer product g_i g_i^T into a.
            a[0][0] += gi.x * gi.x; a[0][1] += gi.x * gi.y; a[0][2] += gi.x * gi.z;
            a[1][0] += gi.y * gi.x; a[1][1] += gi.y * gi.y; a[1][2] += gi.y * gi.z;
            a[2][0] += gi.z * gi.x; a[2][1] += gi.z * gi.y; a[2][2] += gi.z * gi.z;
            cost += fi * fi;
        }
        // Add LM damping.
        a[0][0] += lambda; a[1][1] += lambda; a[2][2] += lambda;
        // Cramer's rule on the 3x3 A.
        let row0 = Vec3::new(a[0][0], a[0][1], a[0][2]);
        let row1 = Vec3::new(a[1][0], a[1][1], a[1][2]);
        let row2 = Vec3::new(a[2][0], a[2][1], a[2][2]);
        let det = row0.dot(row1.cross(row2));
        if det.abs() < 1e-30 { lambda *= 10.0; continue; }
        let rhs = jtf * -1.0;
        let inv = 1.0 / det;
        let dx = Vec3::new(
            rhs.dot(row1.cross(row2)) * inv,
            row0.dot(rhs.cross(row2)) * inv,
            row0.dot(row1.cross(rhs)) * inv,
        );
        if !dx.is_finite() { return None; }
        let p_new = p + dx;
        let cost_new: f64 = surfs.iter().map(|s| s.implicit(p_new).powi(2)).sum();
        if cost_new < cost {
            p = p_new;
            prev_cost = cost_new;
            lambda = (lambda * 0.5).max(1e-12);
            if dx.norm() <= 1e-13 * scale { break; }
        } else {
            lambda *= 4.0;
            if lambda > 1e12 { break; }
        }
    }
    let res: f64 = surfs.iter().map(|s| s.implicit(p).abs()).fold(0.0f64, f64::max);
    if res <= 1e-7 * scale * scale && p.is_finite() { Some(p) } else { None }
}
```

Change `offset_body_with` vertex loop:
```rust
// Old:
if faces.len() != 3 {
    return Err(TopoError::Precondition("offset_body: non-simple vertex"));
}
// ...
let p = solve_three_surfaces(&surfs[&faces[0]].0, &surfs[&faces[1]].0, &surfs[&faces[2]].0, init)

// New:
if faces.len() < 2 {
    return Err(TopoError::Precondition("offset_body: non-simple vertex"));
}
let surf_refs: Vec<&Surface3> = faces.iter().map(|f| &surfs[f].0).collect();
let p = solve_n_surfaces(&surf_refs, init)
```

The `faces.len() == 1` case (a vertex touching only one face, which would be a degenerate open-edge body) stays declined - that is correct.

---

## 5. DECLINE-never-WRONG Safety Analysis

Both fixes are safe with respect to the DECLINE-never-WRONG invariant:

1. **Cone offset**: The formula `r' = r + d / cos(alpha)` is exact geometry (derived from the cone's normal direction). A degenerate cone (collapsing radius) returns `None` and still declines. The existing `mass==mesh` post-condition in `shell_mass_matches_mesh` catches any geometric errors.

2. **N-surface solver**: The solver returns `None` if it cannot converge within residual tolerance `1e-7 * scale^2`. A non-transversal intersection (2 surfaces tangent, N surfaces inconsistent) yields no convergence, so the shell declines. False convergence (wrong point reported as a solution) is guarded by the residual check; the downstream `mass==mesh` gate is the backstop.

3. **No check is loosened.** The only change is: vertices with != 3 faces no longer unconditionally decline; they attempt the solve and decline if the solve fails. Bodies that would previously produce geometrically wrong shells (due to inconsistent offset surfaces) still decline via `solve_n_surfaces` returning `None` or the post-condition failing.

---

## 6. Scope of Fix: shell.rs vs tweak.rs

Per task constraint ("edit ONLY crates/keel-topo/src/shell.rs"), note that BOTH fixes are in `tweak.rs` (lines 100, 737-738). `shell.rs` itself is clean. The constraint may need to be relaxed to `tweak.rs` for this work. No other files need changes (the cone geometry formula is already implemented in `keel-geom/src/offset.rs` and can be copied rather than imported, or the import can be added).

---

## 7. Gate and T1 Baseline

- Suite: 298 tests, all green (must stay green)
- T1: `realsoak 600 1 soak-agentE` -- baseline `grep -c 'offset_body' soak-agentE/declines.jsonl` ~ 366+252 = 618 per-soak (from soak-w6 + soak-w9 combined; single-soak count proportional)
- Expect: after cone fix, "unsupported face surface" declines change to downstream reasons (no net increase in pass rate since all were artifacts)
- Expect: after N-surface fix, "non-simple vertex" artifact declines change to downstream reasons; 8 real declines MAY convert to passes

Per the campaign KPI, the per-op pass rate effect is small (the 8 real declines represent < 0.3% of soak ops). The larger value is correctness: enabling cone-bearing and non-3-valent bodies to ATTEMPT the shell rather than declining prematurely on a code-level guard.

---

## Part 2: AgentF2 Continuation (2026-07-05)

**Predecessor commit 0e73896** landed the cone offset arm and `solve_n_surfaces`. This Part 2 covers the follow-on soak analysis, additional fixes, and gate results.

### Soak-agentE2 (predecessor binary, post-0e73896, 597/600 projects)

| Fault | Count | Real | Artifact |
|---|---|---|---|
| `offset_body: unsupported face surface` | 164 | 0 | 164 |
| `offset_body: non-simple vertex` | 52 | 2 | 50 |
| `offset_body: degenerate corner` | 5 | 0 | 5 |
| **Total** | **221** | **2** | **219** |

- failures.jsonl: **0** (WRONG=0 holds)
- per-op: **34.5%** (up from the pre-predecessor baseline of ~31%)

**Key finding:** 219 of 221 offset_body declines are correct artifacts (thickness > t_max, shell would cross medial axis). Only 2 real declines remain: `trim->shell` (seed 11400715918834827002) and `array->shell` (seed 11400715918834827074), both "non-simple vertex" (faces.len() < 2).

### Residual class analysis

**"unsupported face surface" (164):** All artifacts. With the cone fix in place, this error now fires ONLY when an analytic surface's offset would collapse (negative radius or non-finite). The label was misleading; all cone-bearing bodies that are sane-thickness now pass through to the solver. Renamed to "offset collapses surface" in this follow-up.

**"non-simple vertex" (52):** The N-surface solver handles 2+ valence. The 52 remaining are:
- 50 artifacts (thickness-exceeds-wall, so the body self-collides before shelling)
- 2 real: these bodies have vertices touching < 2 incident face-surface pairs. One source is vertex-loop anchors (kef-collapsed faces embedded inside a loop as a point vertex with no incident edges). These correctly have 0 incident faces and previously triggered the guard.

**"degenerate corner" (5):** All artifacts. The N-surface LM solver correctly fails to converge when offset surfaces cross.

### Three additional fixes (this session, all in `tweak.rs`)

#### Fix 1: Misleading error message rename

`offset_body: unsupported face surface` -> `offset_body: offset collapses surface`

The old label was accurate pre-cone-fix (cone was unsupported). Post-cone-fix, this error fires only when an analytic surface offset collapses (all analytic types now supported). Renamed for diagnostics accuracy. No behavior change.

#### Fix 2: Cone cap circle in `offset_edge_curve`

**Root cause:** `offset_edge_curve` handled cap circles only when the incident face was a Cylinder. A Cone ^ Plane edge (the cone frustum rim circle, the canonical chamfer output) fell through to the straight-line fallback, giving the wrong carrier for curved cone edges.

**Fix:** Added a `Cone` arm to the face-surface scan in `offset_edge_curve`. For a Circle edge with an incident Cone face, the new circle radius is read from the offset cone at the endpoint's axial height:
```
r(v) = cone.radius + v * tan(half_angle)
```
where `v` is the axial projection of the endpoint. The new circle center is placed on the cone axis at that height, keeping the old circle's x/y orientation frame. Returns a `Curve3::Circle` instead of the fallback `Line3`.

**DECLINE-never-WRONG:** if the cone-at-height radius is <= 0 or the Circle constructor fails, falls through to the straight fallback. The downstream mass==mesh gate catches any wrong curves.

#### Fix 3: Vertex-loop anchor skip

**Root cause:** Bodies produced by `kef` on a collapsed face, or by boolean/imprint operations, can have vertex-loop anchors: vertices embedded inside a face's loop region (not connected to any edge, referenced by `l.vertex` on some loop). These have 0 incident edges, so the face collection loop finds 0 faces and fires the "non-simple vertex" guard.

**Fix:** Before the vertex offset loop, test `body.loops.iter().any(|l| l.vertex == Some(v))`. If true, skip the vertex: it has no edge-constrained position and stays at its current location (correct, since the face it's anchored in will be updated by its own offset surface assignment). This converts erroneous "non-simple vertex" declines on anchor vertices to either a pass or a downstream decline.

**DECLINE-never-WRONG:** skipping the anchor vertex means it retains its pre-offset position. The downstream mass==mesh gate catches any wrong geometry that results.

### Gate result (soak-agentE2, predecessor binary)

- Test suite: **301 passed, 0 failed** (2 new shell tests added by predecessor)
- failures.jsonl: **0**
- offset_body declines: **221** (down from 309 pre-predecessor)
- per-op: **34.5%** (up from ~31%)
- Real declines: **2** (down from 8 pre-predecessor)

### Soak-agentE4 (all fixes, in progress at report time)

soak-agentE4 is running with the full fix set (cone arm, N-surface solver, error rename, cone edge curve, vertex anchor skip). Early results (121/600 projects) show 35.8% per-op (vs 34.5% baseline) with no failures. Full run in progress; see soak-agentE4/projects.jsonl for final numbers.

### What remains after these fixes

1. **"offset collapses surface" (estimated ~164/600):** All correct artifacts. These are bodies where the shell thickness exceeds the wall's medial-axis distance (t > t_max). Cannot be fixed by code changes; require geometric computation of t_max and user notification (dossier 50 Section 2). The shell is CORRECT to decline here.

2. **"non-simple vertex" (estimated ~44/600):** After the anchor-skip fix, the remaining cases are bodies where a non-anchor vertex touches < 2 faces. This can arise from non-manifold boolean results (vertices touching faces from two sub-bodies without a shared edge) and from trim/array pathology. These are mostly artifacts (50/52 in the baseline run). The 2 real cases require investigation of the specific body topology from trim and array.

3. **"degenerate corner" (estimated ~5/600):** All artifacts. The LM solver correctly fails when offset surfaces are inconsistent (crossing). No fix possible.

4. **Cone ^ oblique plane edges:** A cone cut by an oblique plane creates an ellipse (or other conic), not a circle. The current `offset_edge_curve` still falls back to a straight line for these. These are rare in soak practice (chamfer always creates perpendicular-cap cones) but would need an ellipse fit for full generality.

5. **Cylinder ^ Cone edges:** where a cone face meets a cylinder, the intersection is a conic section. Falls back to straight. Rare in practice.

The dominant remaining decline class is the artifact class, which is correct behavior. Real decline count is at 2, which is the practical floor for the current solid-offset algorithm scope.
