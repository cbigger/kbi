#!/usr/bin/env python3
"""Check that every ADR amended by a later one says so (docs/adr/README.md).

For each `Amends:` and `Supersedes:` header naming an earlier ADR, the earlier
ADR must have a matching `Amended by:` or `Superseded in part by:` line naming
the later ADR and, where the later ADR gives them, the decision numbers.
"""

import collections
import re
import sys
from pathlib import Path

ADR_DIR = Path(__file__).resolve().parents[1] / "docs/adr"
LABELS = {"Supersedes": "Superseded in part by", "Amends": "Amended by"}


def decisions(text):
    """Decision numbers named in a header clause, as `dN` strings."""
    found = []
    for m in re.finditer(
        r"\bd(\d+)(?:\s+(and|to)\s+d?(\d+))?|decisions?\s+(\d+(?:\s*(?:,|and|to)\s*\d+)*)", text
    ):
        if m.group(1):
            found.append(f"d{m.group(1)}")
            if m.group(3):
                found.append(f"d{m.group(3)}")
        else:
            found.extend(f"d{n}" for n in re.findall(r"\d+", m.group(4)))
    return found


def sections():
    """(ADR id, header text) for every ADR, including the first package."""
    for f in sorted(ADR_DIR.glob("ADR-*.md")):
        text = f.read_text()
        yield re.search(r"ADR-\d{4}", f.name).group(0), text.split("\n## ")[0]
    pkg = (ADR_DIR / "kbi-adr-package-1.md").read_text()
    for part in pkg.split("\n## ")[1:]:
        m = re.match(r"(ADR-\d{4}):", part)
        if m:
            yield m.group(1), part.split("\n### ")[0]


def main():
    headers = dict(sections())
    expected = collections.defaultdict(list)  # (target, label) -> [(source, decisions)]
    for source, text in headers.items():
        for line in text.splitlines():
            m = re.match(r"^(Supersedes|Amends): (.*)", line)
            if not m:
                continue
            for part in re.split(r"(?=ADR-\d{4})", m.group(2)):
                t = re.match(r"ADR-\d{4}", part)
                if not t or t.group(0) == source:
                    continue
                clause = re.split(r";|architecture\.md|Revision \d", part[len(t.group(0)):])[0]
                expected[(t.group(0), LABELS[m.group(1)])].append((source, decisions(clause)))

    problems = []
    for (target, label), items in sorted(expected.items()):
        if target not in headers:
            continue
        lines = [l for l in headers[target].splitlines() if l.startswith(label + ":")]
        if not lines:
            problems.append(f"{target}: no '{label}:' line (expected {sorted({s for s, _ in items})})")
            continue
        line = lines[0]
        for source, ds in items:
            m = re.search(re.escape(source) + r"(?:\s*\(([^)]*)\))?", line)
            if not m:
                problems.append(f"{target}: '{label}:' does not name {source}")
                continue
            named = set(decisions(m.group(1) or ""))
            missing = [d for d in ds if d not in named]
            if missing:
                problems.append(f"{target}: '{label}:' {source} lacks {', '.join(missing)}")
    for p in problems:
        print(p)
    if problems:
        sys.exit(1)
    print(f"{len(expected)} amendment headers consistent")


if __name__ == "__main__":
    main()
