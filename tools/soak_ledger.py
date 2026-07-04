#!/usr/bin/env python3
"""Soak blessing ledger: record T2 soak results per commit and query status.

Commands:
    python tools/soak_ledger.py record <commit_sha> <t2_dir1> <t2_dir2>
        Appends a JSON line to tools/blessings.jsonl.
        Fields: sha, date (from git log, read-only), wrong_s1, wrong_s2,
                blessed (both wrong==0), per_op (average across both dirs).
        If a dir does not exist, wrong is recorded as None and blessed=False.

    python tools/soak_ledger.py status
        Prints the ledger with the latest mainline commits marked blessed/unblessed.
"""

import json
import os
import re
import subprocess
import sys

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LEDGER_PATH = os.path.join(REPO_ROOT, "tools", "blessings.jsonl")


def failures_count(soak_dir: str) -> int | None:
    """Return count of WRONG lines in failures.jsonl, or None if dir missing."""
    if not os.path.isdir(soak_dir):
        return None
    path = os.path.join(soak_dir, "failures.jsonl")
    count = 0
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            for line in fh:
                if line.strip():
                    count += 1
    except FileNotFoundError:
        pass
    return count


def per_op_rate(soak_dir: str) -> float | None:
    """Return sum(realized)/sum(attempted) for a soak dir, or None if missing."""
    if not os.path.isdir(soak_dir):
        return None
    path = os.path.join(soak_dir, "projects.jsonl")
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
        return None
    if attempted == 0:
        return None
    return realized / attempted * 100.0


def git_commit_date(sha: str) -> str:
    """Return ISO 8601 commit date via read-only git log. Returns '' on failure."""
    try:
        result = subprocess.run(
            ["git", "log", "-1", "--format=%cI", sha],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=15,
        )
        return result.stdout.strip()
    except Exception:
        return ""


def git_log_oneline(n: int = 12) -> list[str]:
    """Return last n oneline commit log entries (sha + message)."""
    try:
        result = subprocess.run(
            ["git", "log", "--oneline", f"-{n}"],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=15,
        )
        return result.stdout.strip().splitlines()
    except Exception:
        return []


def load_ledger() -> list[dict]:
    """Load blessings.jsonl into a list of dicts."""
    entries = []
    if not os.path.exists(LEDGER_PATH):
        return entries
    with open(LEDGER_PATH, encoding="utf-8", errors="replace") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            try:
                entries.append(json.loads(line))
            except Exception:
                pass
    return entries


def append_ledger(entry: dict) -> None:
    """Append a single JSON line to blessings.jsonl."""
    os.makedirs(os.path.dirname(LEDGER_PATH), exist_ok=True)
    with open(LEDGER_PATH, "a", encoding="utf-8") as fh:
        fh.write(json.dumps(entry) + "\n")


def cmd_record(argv: list[str]) -> int:
    """Handle: soak_ledger.py record <sha> <dir1> <dir2>"""
    if len(argv) < 5:
        print("Usage: python tools/soak_ledger.py record <commit_sha> <t2_dir1> <t2_dir2>")
        return 2

    sha = argv[2]
    raw_dir1 = argv[3]
    raw_dir2 = argv[4]

    # Resolve dirs relative to repo root if not absolute.
    def resolve(d: str) -> str:
        if os.path.isabs(d):
            return d
        # Try as-is first (relative to cwd), then relative to repo root.
        if os.path.isdir(d):
            return os.path.abspath(d)
        candidate = os.path.join(REPO_ROOT, d)
        return candidate

    dir1 = resolve(raw_dir1)
    dir2 = resolve(raw_dir2)

    if not os.path.isdir(dir1):
        print(f"  NOTE: {raw_dir1} does not exist -- recording wrong_s1=None")
    if not os.path.isdir(dir2):
        print(f"  NOTE: {raw_dir2} does not exist -- recording wrong_s2=None")

    date = git_commit_date(sha)
    wrong_s1 = failures_count(dir1)
    wrong_s2 = failures_count(dir2)
    rate1 = per_op_rate(dir1)
    rate2 = per_op_rate(dir2)

    # per_op: average of available rates.
    rates = [r for r in (rate1, rate2) if r is not None]
    per_op = round(sum(rates) / len(rates), 4) if rates else None

    blessed = (wrong_s1 == 0 and wrong_s2 == 0)

    entry = {
        "sha": sha,
        "date": date,
        "wrong_s1": wrong_s1,
        "wrong_s2": wrong_s2,
        "blessed": blessed,
        "per_op": per_op,
        "dirs": [raw_dir1, raw_dir2],
    }
    append_ledger(entry)

    status_str = "BLESSED" if blessed else "NOT BLESSED"
    wrong_str = f"wrong_s1={wrong_s1} wrong_s2={wrong_s2}"
    per_op_str = f"{per_op:.2f}%" if per_op is not None else "N/A"
    print(f"Recorded {sha[:8]}  {status_str}  {wrong_str}  per_op={per_op_str}  date={date or 'unknown'}")
    return 0


def cmd_status(argv: list[str]) -> int:
    """Handle: soak_ledger.py status"""
    entries = load_ledger()
    log_lines = git_log_oneline(12)

    # Build sha -> entry index (use full sha prefix matching).
    blessed_by_sha: dict[str, list[dict]] = {}
    for e in entries:
        sha = e.get("sha", "")
        blessed_by_sha.setdefault(sha, []).append(e)

    def find_entry(short_sha: str) -> dict | None:
        # Exact match first, then prefix match.
        if short_sha in blessed_by_sha:
            return blessed_by_sha[short_sha][-1]
        for sha, elist in blessed_by_sha.items():
            if sha.startswith(short_sha) or short_sha.startswith(sha[:7]):
                return elist[-1]
        return None

    print("=" * 78)
    print("SOAK BLESSING LEDGER")
    print("=" * 78)

    if not entries:
        print("  (ledger is empty)")
    else:
        print(f"\nAll ledger entries ({len(entries)} total):\n")
        print(f"  {'SHA':8}  {'BLESSED':7}  {'WRONG_S1':8}  {'WRONG_S2':8}  "
              f"{'PER_OP':7}  {'DATE':25}  DIRS")
        print("  " + "-" * 74)
        for e in entries:
            sha = e.get("sha", "?")[:8]
            bl = "YES" if e.get("blessed") else "NO"
            w1 = str(e.get("wrong_s1")) if e.get("wrong_s1") is not None else "N/A"
            w2 = str(e.get("wrong_s2")) if e.get("wrong_s2") is not None else "N/A"
            po = f"{e['per_op']:.2f}%" if e.get("per_op") is not None else "N/A"
            date = (e.get("date") or "")[:19].replace("T", " ")
            dirs = ", ".join(e.get("dirs", []))
            print(f"  {sha:8}  {bl:7}  {w1:8}  {w2:8}  {po:7}  {date:19}  {dirs}")

    print(f"\nLatest mainline commits (git log --oneline -12):\n")
    if not log_lines:
        print("  (no git log available)")
    else:
        for line in log_lines:
            parts = line.split(" ", 1)
            short_sha = parts[0] if parts else ""
            msg = parts[1] if len(parts) > 1 else ""
            entry = find_entry(short_sha)
            if entry is not None:
                bl = "BLESSED" if entry.get("blessed") else "NOT BLESSED"
                po = f"{entry['per_op']:.2f}%" if entry.get("per_op") is not None else "N/A"
                marker = f"  [{bl} per_op={po}]"
            else:
                marker = "  [not in ledger]"
            print(f"  {short_sha}  {msg[:55]:<55}{marker}")

    print("=" * 78)
    return 0


def main(argv: list[str]) -> int:
    if len(argv) < 2:
        print("Usage:")
        print("  python tools/soak_ledger.py record <commit_sha> <t2_dir1> <t2_dir2>")
        print("  python tools/soak_ledger.py status")
        return 2

    cmd = argv[1]
    if cmd == "record":
        return cmd_record(argv)
    elif cmd == "status":
        return cmd_status(argv)
    else:
        print(f"Unknown command: {cmd!r}")
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
