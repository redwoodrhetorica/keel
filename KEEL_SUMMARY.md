# Keel: Summary of the Work

Branch: `fillet-robustness` (tip: Add 366, `10395ef`)

## What it is

Keel is an open-source B-rep geometry kernel in Rust, aimed at Parasolid-class robustness. It is licensed GPL-3.0-or-later with a commercial dual license. It is the planned kernel for fieldforge, the artist-CAD app, and the WASM binding for that swap is already built.

## Correctness foundation (done 2026-06)

- Over 2.24 billion fuzz executions with zero crashes.
- A 1M-trial oracle with WRONG=0.
- The kernel declines operations it cannot do correctly instead of returning wrong answers.
- A 10k-workflow census finished with WRONG=0.

## Current campaign: drive declines toward zero

The scoreboard is the realsoak per-op pass rate. It went from an honest 30.7% floor to about 38-42%, with WRONG=0 held throughout. The one exception was a T2 escape (Add 353) that was caught and fixed.

Main landings (Adds 320-366):

- Primitive-pair boolean classes sealed (sphere, cylinder, cone).
- A uniform post-gate on fillet and chamfer results.
- Trim, array, sweep, loft and fill realized as audited boolean reductions.
- A watertightness net that exposed that about 3% of earlier passes were open sheets.
- Partial-seam clipping (UnassemblableSeam down 64%).
- Tangent unions from 329 to 0.
- Shell and fillet improvements.
- Conforming tessellation, including the sphere-cap mesher (Add 366).

## The frontier

radial-1 open sheets make up 74% of curved-gate declines. The cause is seam endpoints in the free interior of a face. The next attack is at the clip and SSI-assignment layer (the Add 334 trim testers and wrong-face assignment). Junction topology, vertex identity and the mesh layer are exhausted or closed. Read dossiers 77b, 85 and 86 before touching radial-1.

## Method

- Parallel subagent waves on disjoint modules, with me as integrator and reviewer.
- A full suite plus a 600-project T1 gate per slice.
- Per-cluster commits.
- Batched 2x3000 T2 blessing soaks trailing behind.
- Reverting on evidence counts as a success.

## Status

Paused to save usage for other projects.

- Transcripts from before October were lost to the default 30-day cleanup. `cleanupPeriodDays` is now 3650 in `~/.claude/settings.json`.
- The code, `LOG.md`, dossiers and memory files are intact.
- The 354-358 T2 blessing state is unknown.
- Next step when resuming: test a small local model on dossier derivations with known answers, then continue on radial-1.
