#!/bin/sh
# Feeds sample descriptions to scripts/pr-size-waiver.sh and checks which
# ones it accepts as a "## Size" waiver. Run by `just check`.
set -eu
cd "$(git rev-parse --show-toplevel)"
fails=0
expect() {
  want=$1 name=$2 body=$3
  if printf '%s\n' "$body" | sh scripts/pr-size-waiver.sh; then got=pass; else got=fail; fi
  if [ "$got" != "$want" ]; then
    echo "test-pr-size-waiver: $name: wanted $want, got $got" >&2
    fails=$((fails + 1))
  fi
}
footer='🤖 Generated with [Claude Code](https://claude.com/claude-code)'

expect pass "reason given" '## Size
One generated table; splitting it breaks the build.'
expect pass "any case, trailing space" '## size
Generated code.'
expect pass "text in a code fence" '## Size
```
# kept as text
```'
expect fail "no section" '## Summary
Lots of text.'
expect fail "empty, then the footer" "## Size

$footer"
expect fail "empty, then a rule" '## Size
---
Text after the rule.'
expect fail "empty, then the next heading" '## Size
## Review
Opus at medium.'
expect fail "multi-line comment" '## Size
<!-- Say why
this cannot be split. -->'
expect fail "placeholder" '## Size
TBD'
expect fail "sub-heading only" '## Size
### Why'
expect fail "Windows line endings" "$(printf '## Size\r\n\r\n')"

if [ "$fails" -ne 0 ]; then
  exit 1
fi
echo "test-pr-size-waiver: all cases pass."
