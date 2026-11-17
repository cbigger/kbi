#!/usr/bin/env bash
# Lint shipped unit files for mistakes systemd accepts silently.
#  - %I unescapes "-" to "/" in instance names; templates use %i (ADR-0011 d12).
#  - systemd has no inline comments: "Key=value  # note" makes "# note" part of
#    the value, and list-valued directives silently gain extra entries.
set -euo pipefail
cd "$(dirname "$0")/.."

status=0
# Shipped units, and the units kbi-apply renders for its golden tests.
mapfile -t files < <(find units apply/tests/golden -type f \( -name '*.service' -o -name '*.socket' -o -name '*.target' -o -name '*.conf' \) | sort)

for f in "${files[@]}"; do
    if grep -n '%I' "$f" >/dev/null; then
        grep -n '%I' "$f" | sed "s|^|$f:|; s|$|  <- use %i, not %I|"
        status=1
    fi
    if grep -nE '^[A-Za-z][A-Za-z0-9]*=.*[[:space:]]#' "$f" >/dev/null; then
        grep -nE '^[A-Za-z][A-Za-z0-9]*=.*[[:space:]]#' "$f" | sed "s|^|$f:|; s|$|  <- inline comment|"
        status=1
    fi
done

if [ "$status" -eq 0 ]; then
    echo "${#files[@]} unit files clean"
fi
exit "$status"
