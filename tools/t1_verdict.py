#!/usr/bin/env python3
"""T1 gate verdict: compare a candidate soak dir against a baseline.

Usage:
    python tools/t1_verdict.py <candidate_dir> <baseline_dir>

Each dir must contain:
    projects.jsonl  -- one JSON line per project: {attempted, realized, ...}
    declines.jsonl  -- one JSON line per decline: {seed, op, fault, ...}
    failures.jsonl  -- one JSON line per wrong; must be EMPTY on candidate to pass.

Prints:
    Per-op rate for both dirs (sum realized / sum attempted across all projects).
    WRONG count (failures.jsonl non-empty lines) for both dirs.
    Fault-signature diff: NEW signatures in candidate not in baseline (with counts).
    Per-signature count deltas above the noise floor (max(5, 2% of baseline total)).

Exit code 0 = PASS:
    Candidate WRONG == 0, AND
    No NEW signature above the noise floor, AND
    Per-op rate not down more than 0.3 percentage points vs baseline.

Exit code 1 = FAIL, reasons printed to stdout.

Signature normalization matches cluster_declines.py exactly:
    re.sub(r'(\\(\\s*\\d+[\\s,\\d]*)\\)', '(#)', fault).strip()
"""

import json
import os
import re
import sys
import collections


def signature(fault: str) -> str:
    """Normalize a fault string by replacing numeric entity id lists with (#)."""
    return re.sub(r"\((\s*\d+[\s,\d]*)\)", "(#)", fault).strip()


def load_projects(path: str) -> tuple[int, int]:
    """Return (total_realized, total_attempted) from projects.jsonl."""
    realized = attempted = 0
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            for line in fh:
                line = line.strip()
                if not line:
                    continue
                try:
                    j = json.loads(line)
                    realized += j.get("realized", 0)
                    attempted += j.get("attempted", 0)
                except Exception:
                    pass
    except FileNotFoundError:
        pass
    return realized, attempted


def load_failures(path: str) -> int:
    """Return count of non-empty lines in failures.jsonl (each = one WRONG)."""
    count = 0
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            for line in fh:
                if line.strip():
                    count += 1
    except FileNotFoundError:
        pass
    return count


def load_signatures(path: str) -> collections.Counter:
    """Return Counter of normalized fault signatures from declines.jsonl."""
    sigs: collections.Counter = collections.Counter()
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            for line in fh:
                line = line.strip()
                if not line:
                    continue
                try:
                    j = json.loads(line)
                    sigs[signature(j.get("fault", ""))] += 1
                except Exception:
                    pass
    except FileNotFoundError:
        pass
    return sigs


def per_op_rate(realized: int, attempted: int) -> float:
    """Return per-op pass rate as a percentage (0-100)."""
    if attempted == 0:
        return 0.0
    return realized / attempted * 100.0


def main(argv: list[str]) -> int:
    if len(argv) < 3:
        print("Usage: python tools/t1_verdict.py <candidate_dir> <baseline_dir>")
        return 2

    cand_dir = argv[1]
    base_dir = argv[2]

    for d in (cand_dir, base_dir):
        if not os.path.isdir(d):
            print(f"ERROR: directory not found: {d}")
            return 2

    # Load projects.
    cand_r, cand_a = load_projects(os.path.join(cand_dir, "projects.jsonl"))
    base_r, base_a = load_projects(os.path.join(base_dir, "projects.jsonl"))

    cand_rate = per_op_rate(cand_r, cand_a)
    base_rate = per_op_rate(base_r, base_a)
    rate_delta = cand_rate - base_rate

    # Load failures.
    cand_wrong = load_failures(os.path.join(cand_dir, "failures.jsonl"))
    base_wrong = load_failures(os.path.join(base_dir, "failures.jsonl"))

    # Load signature counters.
    cand_sigs = load_signatures(os.path.join(cand_dir, "declines.jsonl"))
    base_sigs = load_signatures(os.path.join(base_dir, "declines.jsonl"))

    base_total = sum(base_sigs.values())
    cand_total = sum(cand_sigs.values())
    noise_floor = max(5, int(base_total * 0.02))

    # Find new signatures (in candidate but absent from baseline).
    new_sigs = {s: cand_sigs[s] for s in cand_sigs if s not in base_sigs}

    # Find count deltas (signatures present in both) above noise floor.
    all_shared = set(cand_sigs) | set(base_sigs)
    deltas = []
    for s in all_shared:
        c = cand_sigs.get(s, 0)
        b = base_sigs.get(s, 0)
        delta = c - b
        if abs(delta) > noise_floor:
            deltas.append((s, b, c, delta))
    deltas.sort(key=lambda x: -abs(x[3]))

    # Print report.
    print("=" * 72)
    print(f"T1 VERDICT: candidate={cand_dir}  baseline={base_dir}")
    print("=" * 72)

    print(f"\nPER-OP RATE")
    print(f"  baseline:  {base_r:6d} / {base_a:6d} = {base_rate:6.2f}%")
    print(f"  candidate: {cand_r:6d} / {cand_a:6d} = {cand_rate:6.2f}%")
    delta_sign = "+" if rate_delta >= 0 else ""
    print(f"  delta:     {delta_sign}{rate_delta:.2f} pp", end="")
    if rate_delta < -0.3:
        print("  [FAIL: regression > 0.3 pp]")
    elif rate_delta < 0:
        print("  [within tolerance]")
    else:
        print("  [improvement]")

    print(f"\nWRONG COUNT (failures.jsonl non-empty lines)")
    print(f"  baseline:  {base_wrong}")
    print(f"  candidate: {cand_wrong}", end="")
    if cand_wrong > 0:
        print("  [FAIL: candidate MUST have WRONG=0]")
    else:
        print("  [OK]")

    print(f"\nSIGNATURE SUMMARY")
    print(f"  baseline:  {base_total:7d} declines across {len(base_sigs):4d} signatures")
    print(f"  candidate: {cand_total:7d} declines across {len(cand_sigs):4d} signatures")
    print(f"  noise floor: max(5, 2% of {base_total}) = {noise_floor}")

    sig_fail = False
    if new_sigs:
        new_above = {s: c for s, c in new_sigs.items() if c > noise_floor}
        print(f"\nNEW SIGNATURES in candidate (not in baseline): {len(new_sigs)} total, "
              f"{len(new_above)} above noise floor")
        for s, c in sorted(new_above.items(), key=lambda x: -x[1]):
            print(f"  +{c:5d}  {s[:68]}")
        if new_above:
            sig_fail = True
        # Also print those below floor for info.
        new_below = {s: c for s, c in new_sigs.items() if c <= noise_floor}
        if new_below:
            print(f"  (below noise floor, informational: {len(new_below)} signatures)")
            for s, c in sorted(new_below.items(), key=lambda x: -x[1])[:10]:
                print(f"    +{c:4d}  {s[:68]}")
    else:
        print(f"\nNEW SIGNATURES: none")

    if deltas:
        print(f"\nPER-SIGNATURE COUNT DELTAS above noise floor ({noise_floor}): {len(deltas)}")
        for s, b, c, d in deltas:
            delta_sign = "+" if d > 0 else ""
            marker = "[up]" if d > 0 else "[down]"
            print(f"  {delta_sign}{d:+5d}  (base={b} cand={c})  {marker}  {s[:55]}")
    else:
        print(f"\nPER-SIGNATURE COUNT DELTAS: none above noise floor")

    # Final verdict.
    fails = []
    if cand_wrong > 0:
        fails.append(f"WRONG={cand_wrong} (must be 0)")
    if sig_fail:
        fails.append(f"{len({s:c for s, c in new_sigs.items() if c > noise_floor})} new signature(s) above noise floor")
    if rate_delta < -0.3:
        fails.append(f"per-op regression {rate_delta:.2f} pp (threshold -0.30 pp)")

    print()
    print("=" * 72)
    if fails:
        print(f"VERDICT: FAIL -- {'; '.join(fails)}")
        print("=" * 72)
        return 1
    else:
        print("VERDICT: PASS")
        print("=" * 72)
        return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
