#!/usr/bin/env bash
set -euo pipefail

REPO="${SCALE_IT_REPO:-1MEshh/scale-it}"
VERSION="${SCALE_IT_VERSION:-}"

err() {
  echo "Error: $*" >&2
  exit 1
}

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || err "Required command not found: $1"
}

if [[ "$(uname -s)" != "Linux" ]]; then
  err "This installer supports Linux only."
fi

if [[ "$(uname -m)" != "x86_64" ]]; then
  err "Unsupported architecture: $(uname -m). Only x86_64 is supported."
fi

need_cmd curl
need_cmd sha256sum
need_cmd mktemp

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

if [[ -z "$VERSION" ]]; then
  echo "Fetching latest Scale It release..."
  RELEASE_JSON="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest")"
  TAG="$(printf '%s\n' "$RELEASE_JSON" | grep -m1 '"tag_name"' | sed -E 's/.*"tag_name"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/')"
  [[ -n "$TAG" ]] || err "Could not determine latest release tag from GitHub."
else
  if [[ "$VERSION" == v* ]]; then
    TAG="$VERSION"
  else
    TAG="v${VERSION}"
  fi
fi

VER="${TAG#v}"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"

echo "Installing Scale It ${VER}..."
curl -fsSL "${BASE_URL}/SHA256SUMS" -o "${TMP_DIR}/SHA256SUMS"

verify_sha256() {
  local filename="$1"
  local expected
  expected="$(grep -E "[[:space:]]${filename}$" "${TMP_DIR}/SHA256SUMS" | awk '{print $1}' | head -n1)"
  [[ -n "$expected" ]] || err "Checksum entry not found for ${filename} in SHA256SUMS."
  local actual
  actual="$(sha256sum "${TMP_DIR}/${filename}" | awk '{print $1}')"
  if [[ "$actual" != "$expected" ]]; then
    err "SHA-256 verification failed for ${filename} (expected ${expected}, got ${actual})."
  fi
  echo "Verified SHA-256 for ${filename}."
}

if command -v pacman >/dev/null 2>&1; then
  PKG_FILE="scale-it-${VER}-x86_64.pkg.tar.zst"
  echo "Detected Arch Linux (pacman). Downloading ${PKG_FILE}..."
  curl -fsSL "${BASE_URL}/${PKG_FILE}" -o "${TMP_DIR}/${PKG_FILE}"
  verify_sha256 "$PKG_FILE"
  sudo pacman -U --needed "${TMP_DIR}/${PKG_FILE}"
  echo "Scale It ${VER} installed via pacman."
else
  APPIMAGE_FILE="Scale-It_${VER}_amd64.AppImage"
  BIN_DIR="${HOME}/.local/bin"
  ICON_DIR="${HOME}/.local/share/icons/hicolor/scalable/apps"
  APP_DIR="${HOME}/.local/share/applications"

  echo "Downloading ${APPIMAGE_FILE}..."
  curl -fsSL "${BASE_URL}/${APPIMAGE_FILE}" -o "${TMP_DIR}/${APPIMAGE_FILE}"
  verify_sha256 "$APPIMAGE_FILE"

  mkdir -p "$BIN_DIR" "$ICON_DIR" "$APP_DIR"
  install -m 755 "${TMP_DIR}/${APPIMAGE_FILE}" "${BIN_DIR}/scale-it"

  if ! curl -fsSL "https://raw.githubusercontent.com/${REPO}/${TAG}/src-tauri/icons/logo.svg" -o "${ICON_DIR}/scale-it.svg" 2>/dev/null; then
    curl -fsSL "${BASE_URL}/scale-it.svg" -o "${ICON_DIR}/scale-it.svg" 2>/dev/null || true
  fi

  cat > "${APP_DIR}/scale-it.desktop" <<EOF
[Desktop Entry]
Name=Scale It
Comment=GPU-accelerated video upscaler
Exec=${BIN_DIR}/scale-it %U
Icon=scale-it
Terminal=false
Type=Application
Categories=AudioVideo;Video;
StartupWMClass=scale-it
EOF

  command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
  command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "${HOME}/.local/share/icons/hicolor" >/dev/null 2>&1 || true

  echo "Scale It ${VER} installed to ${BIN_DIR}/scale-it."
  case ":${PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *) echo "Note: Add ${BIN_DIR} to your PATH to launch 'scale-it' from the terminal." ;;
  esac
fi
