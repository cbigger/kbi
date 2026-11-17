#!/usr/bin/env bash
# Run systemd-analyze verify on every shipped unit, and on every unit kbi-apply
# renders for its golden tests (apply/tests/golden/), against a staged root
# with stub executables (ADR-0012 d20; architecture.md section 3 conventions).
# systemd-analyze exits 0 on some warnings (unknown keys, for example), so any
# output at all is treated as a failure. Template units are verified through
# an instance named "ci".
set -euo pipefail
cd "$(dirname "$0")/.."

if ! command -v systemd-analyze >/dev/null; then
    echo "systemd-analyze not found; install systemd or set KBI_SKIP_SYSTEMD_VERIFY=1" >&2
    [ "${KBI_SKIP_SYSTEMD_VERIFY:-}" = 1 ] && exit 0
    exit 1
fi

root="$(mktemp -d "${TMPDIR:-/tmp}/kbi-verify.XXXXXX")"
trap 'rm -rf "$root"' EXIT

unitdir="$root/usr/lib/systemd/system"
mkdir -p "$root/usr/lib/systemd" "$root/etc"
cp -a /usr/lib/systemd/system "$root/usr/lib/systemd/"

mapfile -t units < <(find units apply/tests/golden -maxdepth 2 -type f \( -name '*.service' -o -name '*.socket' -o -name '*.target' \) | sort)
for u in "${units[@]}"; do cp "$u" "$unitdir/"; done

# Stub every executable named by ExecStart=.
# Rendered units quote the executable, so the quotes are removed first. It may
# contain a space; no golden path contains a quote, an escape or a %.
grep -h '^ExecStart=' "${units[@]}" | sed -E 's/^ExecStart=//; /^"/{s/^"([^"]*)".*/\1/;b}; s/ .*//' | sort -u | while read -r exe; do
    mkdir -p "$root$(dirname "$exe")"
    printf '#!/bin/sh\nexit 0\n' > "$root$exe"
    chmod 755 "$root$exe"
done

names=()
for u in "${units[@]}"; do
    base="$(basename "$u")"
    case "$base" in
        *@.service|*@.socket) names+=("${base/@./@ci.}") ;;
        *) names+=("$base") ;;
    esac
done

output="$(cd "$unitdir" && systemd-analyze verify --root="$root" --man=no --generators=no "${names[@]}" 2>&1)" || {
    echo "$output"
    exit 1
}
if [ -n "$output" ]; then
    echo "$output"
    exit 1
fi
echo "${#names[@]} units verified"
