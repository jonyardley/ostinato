#!/bin/sh
# Fails when a .jsonl file sits anywhere but fixtures/. Run records and chat
# transcripts are .jsonl and private: they live on the machine, never in the
# repo. Hand written samples go under fixtures/. Looks at tracked files and
# at untracked ones git would pick up, so target/ and ignored files never
# trip it, but a forced add does.
set -eu
cd "$(git rev-parse --show-toplevel)"
found=$(git ls-files --cached --others --exclude-standard -- '*.jsonl' | grep -v '^fixtures/' || true)
if [ -n "$found" ]; then
  echo "check-jsonl: .jsonl files belong only under fixtures/. Move or delete:" >&2
  echo "$found" | sed 's/^/  /' >&2
  exit 1
fi
