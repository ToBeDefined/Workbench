#!/usr/bin/env bash
# Shared GitHub Actions workflow linter for Workstation.
# Enforces full 40-character commit SHA pinning on external `uses:` references
# (offline, zero-dependency Python) and runs `actionlint` (with `shellcheck`
# when available).
#
# Usage:
#   bash scripts/lint-workflows.sh [--strict] [workflow.yml ...]
#
# Options:
#   --strict  Fail if `actionlint` is not installed in PATH (used by CI).
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"

strict=0
workflow_files=()

while [ "$#" -gt 0 ]; do
  case "$1" in
    --strict)
      strict=1
      ;;
    -h|--help)
      echo "Usage: bash scripts/lint-workflows.sh [--strict] [workflow.yml ...]"
      exit 0
      ;;
    -*)
      echo "lint-workflows: unknown option: $1" >&2
      exit 2
      ;;
    *)
      workflow_files+=("$1")
      ;;
  esac
  shift
done

if [ "${#workflow_files[@]}" -eq 0 ]; then
  cd "$REPO"
  for wf in .github/workflows/*.yml .github/workflows/*.yaml; do
    [ -f "$wf" ] || continue
    workflow_files+=("$wf")
  done
fi

if [ "${#workflow_files[@]}" -eq 0 ]; then
  echo "lint-workflows: no workflow files found under .github/workflows/" >&2
  exit 1
fi

status=0

echo "lint-workflows: checking commit SHA pinning across ${#workflow_files[@]} workflow file(s)..."
if ! PYTHONDONTWRITEBYTECODE=1 python3 - "${workflow_files[@]}" <<'PY'
import pathlib
import re
import sys

BLOCK_SCALAR_RE = re.compile(r"^[^#]*:\s*[|>][0-9+-]*(?:\s+#.*)?$")
USES_LINE_RE = re.compile(r"^\s*(?:-\s+)?uses\s*:\s*(.*)$")
PINNED_SHA_RE = re.compile(
    r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_./-]+)?@[0-9a-f]{40}$"
)


def extract_uses_ref(raw_value: str) -> str:
    value = raw_value.strip()
    if not value:
        return ""
    if value[0] in ("'", '"'):
        quote = value[0]
        end = value.find(quote, 1)
        if end != -1:
            return value[1:end].strip()
        return value.strip(quote).strip()
    # Strip trailing inline YAML comment outside quotes
    return re.sub(r"\s+#.*$", "", value).strip()


errors: list[str] = []
checked_refs = 0

for arg in sys.argv[1:]:
    path = pathlib.Path(arg)
    if not path.is_file():
        errors.append(f"{arg}: file not found")
        continue

    block_indent: int | None = None
    lines = path.read_text(encoding="utf-8").splitlines()
    for lineno, line in enumerate(lines, start=1):
        stripped = line.strip()
        indent = len(line) - len(line.lstrip(" "))

        if block_indent is not None:
            if not stripped or indent > block_indent:
                continue
            block_indent = None

        if not stripped or stripped.startswith("#"):
            continue

        if BLOCK_SCALAR_RE.match(line):
            block_indent = indent
            continue

        match = USES_LINE_RE.match(line)
        if not match:
            continue

        ref = extract_uses_ref(match.group(1))
        checked_refs += 1

        if ref.startswith("./"):
            continue

        if not PINNED_SHA_RE.fullmatch(ref):
            errors.append(
                f"{arg}:{lineno}: unpinned external action '{ref}' "
                f"(expected '<owner>/<repo>@<40-char-hex-sha>')"
            )

if errors:
    for err in errors:
        print(f"ERROR: {err}", file=sys.stderr)
    sys.exit(1)

print(f"lint-workflows: OK ({checked_refs} uses reference(s) verified).")
PY
then
  status=1
fi

if command -v actionlint >/dev/null 2>&1; then
  echo "lint-workflows: running actionlint..."
  if ! actionlint "${workflow_files[@]}"; then
    status=1
  else
    echo "lint-workflows: actionlint passed."
  fi
elif [ "$strict" -eq 1 ]; then
  echo "ERROR: lint-workflows: 'actionlint' is required in --strict mode but was not found in PATH." >&2
  status=1
else
  echo "lint-workflows: actionlint not found in PATH; skipping actionlint checks (install actionlint for full local parity)."
fi

exit "$status"
