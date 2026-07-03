#!/usr/bin/env python3
"""Component zero of the decline-resolution harness: cluster soak declines
into root-cause candidates and emit a prioritized queue.

Usage: python tools/cluster_declines.py <declines.jsonl> [more...] [-o queue.json]

Signature = fault string with numeric entity ids normalized away. Each cluster
carries: signature, blast radius (count, share), representative seeds (replay
with KEEL_REPRO=<seed>), a dossier hint from the static corpus map, and a
hot-path risk flag (shared downstream gates that many clusters funnel through).
Order: blast radius, boosted when a dossier is known, damped on hot-path risk.
"""
import json, re, sys, collections

# CLAUDE.md bucket -> dossier map, keyed by signature substring.
DOSSIER_HINTS = [
    ("UnassemblableSeam", "65/73 (seam identity, compound walk)"),
    ("radial-1", "65/73/77 (open-sheet stitch)"),
    ("unmatched coedge", "73 (seam junction)"),
    ("mass != mesh", "57-60/63-69/76 (curved core; needs provenance split)"),
    ("fill:unsupported", "26/51 (fill feature)"),
    ("loft:unsupported", "48 (loft feature)"),
    ("sweep:unsupported", "49 (sweep feature)"),
    ("offset_body", "50 (shell offset)"),
    ("Tangent", "39 (tangent/on-on booleans)"),
    ("chamfer", "54-56 (blend family)"),
    ("fillet", "28/40/41/44/53-56/70/71 (blend family)"),
    ("shell:", "50 (shell offset)"),
]
# Shared downstream gates: fixes touching these paths affect every cluster.
HOT_PATH = ["mass != mesh", "non-watertight result"]

def signature(fault: str) -> str:
    return re.sub(r"\((\s*\d+[\s,\d]*)\)", "(#)", fault).strip()

def main(argv):
    inputs = [a for a in argv if not a.startswith("-o")]
    out = None
    if "-o" in argv:
        out = argv[argv.index("-o") + 1]
        inputs = [a for a in inputs if a != out]
    clusters = collections.defaultdict(lambda: {"count": 0, "seeds": []})
    total = 0
    for path in inputs:
        for line in open(path, encoding="utf-8", errors="replace"):
            try:
                j = json.loads(line)
            except Exception:
                continue
            sig = signature(j.get("fault", ""))
            c = clusters[sig]
            c["count"] += 1
            total += 1
            if len(c["seeds"]) < 5 and j.get("seed") not in c["seeds"]:
                c["seeds"].append(j.get("seed"))
    queue = []
    for sig, c in clusters.items():
        hint = next((d for k, d in DOSSIER_HINTS if k in sig), None)
        hot = any(h in sig for h in HOT_PATH)
        share = c["count"] / max(total, 1)
        # Priority: blast radius, +25% when the corpus already has the answer,
        # -30% when the fix would live in a shared hot path.
        prio = share * (1.25 if hint else 1.0) * (0.7 if hot else 1.0)
        queue.append({
            "signature": sig,
            "blast_count": c["count"],
            "blast_share": round(share, 4),
            "priority": round(prio, 4),
            "dossier_hint": hint,
            "hot_path": hot,
            "repro_seeds": c["seeds"],
        })
    queue.sort(key=lambda q: -q["priority"])
    doc = {"total_declines": total, "distinct_signatures": len(queue), "queue": queue}
    text = json.dumps(doc, indent=1)
    if out:
        open(out, "w", encoding="utf-8").write(text)
    print(f"{total} declines -> {len(queue)} signatures; top 10 by priority:")
    for q in queue[:10]:
        print(f"  {q['blast_count']:6} ({q['blast_share']*100:4.1f}%) "
              f"{'HOT ' if q['hot_path'] else '    '}{q['signature'][:70]}"
              f"  -> {q['dossier_hint'] or 'NO DOSSIER'}")
    return 0

if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
