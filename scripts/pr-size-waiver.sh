#!/bin/sh
# Reads a pull request description on stdin and exits 0 when it has a
# "## Size" section with text in it, the waiver .github/workflows/pr-size.yml
# accepts for a pull request over the size limit. A convenience against
# oversized lanes, not a security boundary.
#
# The heading matches in any case, with trailing space. The section ends at
# the next level one or two heading, a horizontal rule or the Claude Code
# attribution footer. HTML comments, single or multi-line, Windows line
# endings, sub-headings, fence lines and whole-line placeholders ("Pending",
# "TBD", the letters-only list in crates/repo-tools/src/pr_body.rs) do not
# count as text. Inside a code fence a "#" line is text, not a heading.
set -eu
tr -d '\r' | awk '
  function strip_comments(s,   i) {
    out = ""
    while (s != "") {
      if (in_comment) {
        i = index(s, "-->")
        if (i == 0) return out
        s = substr(s, i + 3); in_comment = 0
      } else {
        i = index(s, "<!--")
        if (i == 0) return out s
        out = out substr(s, 1, i - 1); s = substr(s, i + 4); in_comment = 1
      }
    }
    return out
  }
  {
    line = strip_comments($0)
    if (line ~ /^[[:space:]]*(```|~~~)/) { fenced = !fenced; next }
    if (!fenced && line ~ /^[[:space:]]*#+[[:space:]]/) {
      level = match(line, /#+/) ? RLENGTH : 0
      if (level <= 2) in_size = (tolower(line) ~ /^[[:space:]]*## +size[[:space:]]*$/)
      next
    }
    if (!fenced && line ~ /^[[:space:]]*(-[[:space:]]*-[[:space:]]*-[-[:space:]]*|\*[[:space:]]*\*[[:space:]]*\*[*[:space:]]*|_[[:space:]]*_[[:space:]]*_[_[:space:]]*)$/) { in_size = 0; next }
    if (index(line, "Generated with [Claude Code](") > 0) { in_size = 0; next }
    if (!in_size) next
    letters = tolower(line); gsub(/[^a-z]/, "", letters)
    if (letters ~ /^(pending|tbd|tbc|todo|wip|reviewpending|pendingreview|notyet|notrun|notrunyet|tobedone)$/) next
    if (line ~ /[[:alnum:]]/) found = 1
  }
  END { exit !found }'
