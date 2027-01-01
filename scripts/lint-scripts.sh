#!/usr/bin/env bash
# Shared shell and Python script linter for Workstation.
# Validates shell scripts with bash -n and shellcheck, and Python scripts with python3 -m py_compile and ruff check.
# Zero-Node, offline-ready, compatible with macOS bash 3.2+ and Linux bash.
set -euo pipefail

strict=0
explicit_files=()

while [ "$#" -gt 0 ]; do
  case "$1" in
    --strict)
      strict=1
      shift
      ;;
    --)
      shift
      while [ "$#" -gt 0 ]; do
        explicit_files+=("$1")
        shift
      done
      ;;
    -h|--help)
      cat <<'EOF'
Usage: scripts/lint-scripts.sh [--strict] [--] [file ...]

Options:
  --strict    Fail if shellcheck or ruff is not installed in PATH (used in CI).
  -h, --help  Show this help message.

When no files are provided, inspects .githooks/pre-commit and all tracked and
untracked non-ignored *.sh and *.py files in the repository.
EOF
      exit 0
      ;;
    -*)
      echo "lint-scripts: unknown option: $1" >&2
      echo "Usage: scripts/lint-scripts.sh [--strict] [--] [file ...]" >&2
      exit 2
      ;;
    *)
      explicit_files+=("$1")
      shift
      ;;
  esac
done

sh_files=()
py_files=()

if [ "${#explicit_files[@]}" -gt 0 ]; then
  for file in "${explicit_files[@]}"; do
    case "$file" in
      .githooks/pre-commit|*/.githooks/pre-commit|*.sh)
        sh_files+=("$file")
        ;;
      *.py)
        py_files+=("$file")
        ;;
      *)
        echo "lint-scripts: unsupported file type: $file (expected .githooks/pre-commit, *.sh, or *.py)" >&2
        exit 1
        ;;
    esac
  done
else
  REPO="$(cd "$(dirname "$0")/.." && pwd)"
  cd "$REPO"

  if [ -f ".githooks/pre-commit" ]; then
    sh_files+=(".githooks/pre-commit")
  fi

  while IFS= read -r -d '' f; do
    if [ -f "$f" ]; then
      sh_files+=("$f")
    fi
  done < <(git ls-files -z --cached --others --exclude-standard '*.sh')

  while IFS= read -r -d '' f; do
    if [ -f "$f" ]; then
      py_files+=("$f")
    fi
  done < <(git ls-files -z --cached --others --exclude-standard '*.py')
fi

has_shellcheck=0
if command -v shellcheck >/dev/null 2>&1; then
  has_shellcheck=1
fi

has_ruff=0
if command -v ruff >/dev/null 2>&1; then
  has_ruff=1
fi

if [ "$strict" -eq 1 ] && [ "$has_shellcheck" -eq 0 ]; then
  echo "lint-scripts: error: 'shellcheck' is required in --strict mode but was not found in PATH." >&2
  echo "lint-scripts: install shellcheck or ensure it is available in PATH before running --strict." >&2
  exit 1
fi

if [ "$strict" -eq 1 ] && [ "${#py_files[@]}" -gt 0 ] && [ "$has_ruff" -eq 0 ]; then
  echo "lint-scripts: error: 'ruff' is required in --strict mode but was not found in PATH." >&2
  echo "lint-scripts: install ruff or ensure it is available in PATH before running --strict." >&2
  exit 1
fi

if [ "${#sh_files[@]}" -gt 0 ]; then
  if [ "$has_shellcheck" -eq 0 ]; then
    echo "lint-scripts: warning: 'shellcheck' not found in PATH; skipping ShellCheck and running 'bash -n' syntax checks only." >&2
  fi

  for script in "${sh_files[@]}"; do
    echo "lint-scripts: checking shell syntax ($script)..."
    if ! bash -n "$script"; then
      echo "lint-scripts: bash syntax check failed for $script." >&2
      exit 1
    fi
    if [ "$has_shellcheck" -eq 1 ]; then
      echo "lint-scripts: running shellcheck ($script)..."
      if ! shellcheck "$script"; then
        echo "lint-scripts: shellcheck failed for $script." >&2
        exit 1
      fi
    fi
  done
fi

pycache_dir=""
trap 'if [ -n "$pycache_dir" ]; then rm -rf "$pycache_dir"; fi' EXIT

if [ "${#py_files[@]}" -gt 0 ]; then
  pycache_dir="$(mktemp -d)"
  for script in "${py_files[@]}"; do
    echo "lint-scripts: checking Python syntax ($script)..."
    if ! PYTHONPYCACHEPREFIX="$pycache_dir" python3 -m py_compile "$script"; then
      echo "lint-scripts: python3 py_compile failed for $script." >&2
      exit 1
    fi
  done

  if [ "$has_ruff" -eq 1 ]; then
    echo "lint-scripts: running ruff check on Python files..."
    if ! ruff check "${py_files[@]}"; then
      echo "lint-scripts: ruff check failed." >&2
      exit 1
    fi
  else
    echo "lint-scripts: warning: 'ruff' not found in PATH; skipping Ruff lint and running 'python3 -m py_compile' syntax checks only." >&2
  fi
fi
