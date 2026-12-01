#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

VIOLATIONS=0

collect_files() {
  if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    git ls-files -z --cached --others --exclude-standard
  else
    find . -type f -not -path './.git/*' -not -path './node_modules/*' -not -path './src-tauri/target/*' -not -path './dist/*' -print0
  fi
}

report_match() {
  local category="$1"
  local file="$2"
  local matches="$3"
  echo "[FAIL] ${category} in ${file}:"
  echo "$matches" | sed 's/^/  /'
  VIOLATIONS=$((VIOLATIONS + 1))
}

PAT_LOCAL_PATH='[/]home/|[/]Users/|C:[\\]Users[\\]'
PAT_SECRETS='(^|[^a-zA-Z0-9_])(gh[p]_[a-zA-Z0-9]{10,}|github_pa[t]_[a-zA-Z0-9_]{10,}|AKI[A][0-9A-Z]{16}|s[k]-[a-zA-Z0-9_-]{16,})'
PAT_JS_SINKS='dangerouslySetInnerHTM[L]|(^|[^a-zA-Z0-9_.])eva[l]\(|new Functio[n]\('
PAT_RUST_SHELL='s[h] -c|cm[d] /C'

OS_USER="$(whoami 2>/dev/null || true)"
OS_HOST="$(hostname -s 2>/dev/null || hostname 2>/dev/null || true)"

is_generic_ci_identity() {
  case "$1" in
    ""|root|nobody|ubuntu|runner|runneradmin|archlinux|localhost|builduser|builder)
      return 0
      ;;
    fv-az*)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

while IFS= read -r -d '' file; do
  [[ -f "$file" ]] || continue
  grep -Iq . "$file" || continue

  if matches="$(grep -En "$PAT_LOCAL_PATH" "$file" || true)" && [[ -n "$matches" ]]; then
    report_match "Absolute local path" "$file" "$matches"
  fi

  if ! is_generic_ci_identity "$OS_USER"; then
    if matches="$(grep -En "(^|[^a-zA-Z0-9_])${OS_USER}([^a-zA-Z0-9_]|$)" "$file" || true)" && [[ -n "$matches" ]]; then
      report_match "OS username (${OS_USER})" "$file" "$matches"
    fi
  fi

  if ! is_generic_ci_identity "$OS_HOST"; then
    if matches="$(grep -En "(^|[^a-zA-Z0-9_])${OS_HOST}([^a-zA-Z0-9_]|$)" "$file" || true)" && [[ -n "$matches" ]]; then
      report_match "OS hostname (${OS_HOST})" "$file" "$matches"
    fi
  fi

  if matches="$(grep -En "$PAT_SECRETS" "$file" || true)" && [[ -n "$matches" ]]; then
    report_match "Secret or token prefix" "$file" "$matches"
  fi

  case "$file" in
    *.js|*.jsx|*.ts|*.tsx|*.mjs|*.cjs|*.html)
      if matches="$(grep -En "$PAT_JS_SINKS" "$file" || true)" && [[ -n "$matches" ]]; then
        report_match "Dangerous JS sink" "$file" "$matches"
      fi
      ;;
  esac

  case "$file" in
    *.rs)
      if matches="$(grep -En "$PAT_RUST_SHELL" "$file" || true)" && [[ -n "$matches" ]]; then
        report_match "Shell interpolation in Rust" "$file" "$matches"
      fi
      ;;
  esac
done < <(collect_files)

if [[ "$VIOLATIONS" -gt 0 ]]; then
  echo "Security audit failed with ${VIOLATIONS} violation(s)."
  exit 1
fi

echo "Security audit passed: zero leaks or dangerous sinks detected."
