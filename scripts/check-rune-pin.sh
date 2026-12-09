#!/usr/bin/env bash
# One Rune revision in this repo, or a red tree.
#
# rune-pin.toml is a copy of the distro's pin (charliemartin0/otter). The
# workspace Cargo.toml and every app Cargo.toml copy that revision. The only
# way this drifts is someone typing a different one, which is what this
# refuses. It does not compare the two repositories; if this copy and the
# distro's pin would diverge, stop and reconcile them rather than bumping
# one side.
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd -- "$repo_root"

die() {
    printf 'check-rune-pin: %s\n' "$*" >&2
    exit 1
}

pin=rune-pin.toml
[[ -r $pin ]] || die "$pin is missing: it is the one place the Rune revision is written"

rev=$(sed -nE 's/.*anomalyco\/rune.*rev = "([0-9a-f]{40})".*/\1/p' "$pin" | head -n1)
[[ -n $rev ]] || die "$pin names no 40-character revision for anomalyco/rune"

other=$(grep -oE 'rev = "[0-9a-f]{40}"' "$pin" | sort -u | grep -v "rev = \"$rev\"" || true)
if [[ -n $other ]]; then
    die "$pin itself disagrees with $rev: $(printf '%s ' $other)"
fi
patches=$(grep -cE '^[a-z0-9_-]+ = \{ git = "https://github\.com/anomalyco/rune"' "$pin" || true)
((patches >= 10)) || die "$pin looks truncated: $patches lines carry the dependency and its patches"

status=0
while IFS= read -r file; do
    [[ $file == "$pin" ]] && continue
    while IFS= read -r line; do
        [[ -n $line ]] || continue
        found=$( { grep -oE 'rev = "[0-9a-f]{7,40}"' <<<"$line" \
            | sed -E 's/rev = "(.*)"/\1/' | sort -u | tr '\n' ' '; } || true)
        for one in $found; do
            [[ $rev == "$one"* ]] && continue
            printf 'check-rune-pin: %s names Rune revision %s, the pin is %s\n' "$file" "$one" "$rev" >&2
            printf '  %s\n' "$line" >&2
            status=1
        done
    done < <(grep -n 'anomalyco/rune' "$file" 2>/dev/null || true)
done < <(
    if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
        git grep --untracked -l 'anomalyco/rune' -- . 2>/dev/null || true
    else
        grep -rl 'anomalyco/rune' --exclude-dir=.work --exclude-dir=target . 2>/dev/null || true
    fi
)

((status == 0)) || die "a second Rune revision is in the tree: bump $pin and every Cargo.toml that copies it, in one commit"
printf 'check-rune-pin: %s, and nothing else\n' "${rev:0:12}"
