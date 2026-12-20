#!/usr/bin/env bash
# Check out the family docs repository that plumb's loam.json points at (docsDir: .loam-docs).
#
# plumb keeps no copy of its requirements: they live in the product family's docs repository,
# the blueprint of the whole family. This script clones it into .loam-docs (gitignored) at the
# ref below, or moves an existing checkout to that ref.
#
#   PLUMB_DOCS_REPO  the docs repository   (default https://github.com/Vizzori/docs)
#   PLUMB_DOCS_REF   a branch, tag or commit (default: the pinned commit below)
#
# The pin is the docs commit the code and tests in this revision were written against. Move it
# forward deliberately, in its own commit, when the family docs change.
set -euo pipefail

PINNED_REF="34dba9387bf8fb6b36c3d70eb2d76b76371f5bbe"   # Vizzori/docs, branch claude/trusting-fermi-yomwpf
REPO="${PLUMB_DOCS_REPO:-https://github.com/Vizzori/docs}"
REF="${PLUMB_DOCS_REF:-$PINNED_REF}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="$ROOT/.loam-docs"

if [ ! -d "$DEST/.git" ]; then
  git init -q "$DEST"
  git -C "$DEST" remote add origin "$REPO"
fi
git -C "$DEST" fetch -q --depth 1 origin "$REF"
git -C "$DEST" checkout -q --detach FETCH_HEAD
echo "docs: $(git -C "$DEST" rev-parse HEAD) from $REPO ($REF) in .loam-docs"
