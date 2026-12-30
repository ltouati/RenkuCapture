#!/usr/bin/env bash
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT
#
# Build a standalone RenkuOS/Haiku .hpkg package for RenkuCapture.

set -euo pipefail
umask 022

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${VERSION:-0.1.0}"
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(~[A-Za-z0-9.+]+)?$ ]]; then
  echo "Error: invalid VERSION '$VERSION'" >&2
  exit 1
fi
HAIKU_BUILD="${HAIKU_BUILD:-$ROOT_DIR/../haiku-nvmm/generated.x86_64}"
TOOLS_DIR="$HAIKU_BUILD/objects/linux/x86_64/release/tools"
BINARY="${BINARY:-$ROOT_DIR/target/x86_64-unknown-haiku/release/renku-capture}"
TRAY_ADDON="${TRAY_ADDON:-$ROOT_DIR/target/x86_64-unknown-haiku/release/CaptureTray}"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/dist}"
PACKAGE_TOOL="${PACKAGE_TOOL:-}"

if [[ -z "$PACKAGE_TOOL" ]]; then
  if [[ -x "$TOOLS_DIR/package/package" ]]; then
    PACKAGE_TOOL="$TOOLS_DIR/package/package"
  elif command -v package >/dev/null 2>&1; then
    PACKAGE_TOOL="$(command -v package)"
  else
    echo "Error: Haiku 'package' tool not found." >&2
    exit 1
  fi
fi

if [[ -d "$HAIKU_BUILD/objects/linux/lib" ]]; then
  export LD_LIBRARY_PATH="$HAIKU_BUILD/objects/linux/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
fi

if [[ ! -f "$BINARY" ]]; then
  echo "Error: binary not found at $BINARY." >&2
  exit 1
fi
if [[ ! -f "$TRAY_ADDON" ]]; then
  echo "Error: Deskbar tray add-on not found at $TRAY_ADDON." >&2
  exit 1
fi
if command -v readelf >/dev/null 2>&1; then
  TRAY_SYMS="$(readelf -Ws --dyn-syms "$TRAY_ADDON")"
  for sym in instantiate_deskbar_item _ZN15CaptureTrayView11InstantiateEP8BMessage; do
    if ! grep -Fq "$sym" <<<"$TRAY_SYMS"; then
      echo "Error: $TRAY_ADDON is missing required exported Deskbar symbol '$sym'" >&2
      exit 1
    fi
  done
fi
if command -v readelf >/dev/null 2>&1; then
  RELOCS="$(readelf -rW "$BINARY")"
  if grep -Fq "R_X86_64_TPOFF" <<<"$RELOCS"; then
    echo "Error: $BINARY contains R_X86_64_TPOFF relocations unsupported by Haiku runtime_loader" >&2
    exit 1
  fi
fi

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT

mkdir -p "$STAGE_DIR/apps" "$STAGE_DIR/add-ons/RenkuCapture" "$STAGE_DIR/bin" \
  "$STAGE_DIR/boot/post-install" "$STAGE_DIR/data/licenses" \
  "$STAGE_DIR/data/deskbar/menu/Applications" \
  "$STAGE_DIR/data/locale/catalogs/application/x-vnd.RenkuOS-Capture" "$OUT_DIR"

cp "$BINARY" "$STAGE_DIR/apps/Capture"
chmod 0755 "$STAGE_DIR/apps/Capture"
cp "$TRAY_ADDON" "$STAGE_DIR/add-ons/RenkuCapture/CaptureTray"
chmod 0755 "$STAGE_DIR/add-ons/RenkuCapture/CaptureTray"
cp "$ROOT_DIR/packaging/renku_capture_post_install.sh" "$STAGE_DIR/boot/post-install/renku_capture_post_install.sh"
chmod 0755 "$STAGE_DIR/boot/post-install/renku_capture_post_install.sh"

RC_TOOL="${RC_TOOL:-$TOOLS_DIR/rc/rc}"; [[ -x "$RC_TOOL" ]] || RC_TOOL="$(command -v rc 2>/dev/null || true)"
XRES_TOOL="${XRES_TOOL:-$TOOLS_DIR/xres}"; [[ -x "$XRES_TOOL" ]] || XRES_TOOL="$(command -v xres 2>/dev/null || true)"
RESATTR_TOOL="${RESATTR_TOOL:-$TOOLS_DIR/resattr/resattr}"; [[ -x "$RESATTR_TOOL" ]] || RESATTR_TOOL="$(command -v resattr 2>/dev/null || true)"
SETTYPE_TOOL="${SETTYPE_TOOL:-$TOOLS_DIR/settype}"; [[ -x "$SETTYPE_TOOL" ]] || SETTYPE_TOOL="$(command -v settype 2>/dev/null || true)"

if [[ -x "$RC_TOOL" && -x "$XRES_TOOL" ]]; then
  RSRC_TMP="$STAGE_DIR/Capture.rsrc"
  "$RC_TOOL" -o "$RSRC_TMP" "$ROOT_DIR/packaging/RenkuCapture.rdef"
  "$XRES_TOOL" -o "$STAGE_DIR/apps/Capture" "$RSRC_TMP"
  [[ -x "$RESATTR_TOOL" ]] && "$RESATTR_TOOL" -O -o "$STAGE_DIR/apps/Capture" "$RSRC_TMP"
  [[ -x "$SETTYPE_TOOL" ]] && "$SETTYPE_TOOL" -t application/x-vnd.Be-elfexecutable "$STAGE_DIR/apps/Capture"
  rm -f "$RSRC_TMP"

  TRAY_RSRC="$STAGE_DIR/CaptureTray.rsrc"
  "$RC_TOOL" -o "$TRAY_RSRC" "$ROOT_DIR/packaging/CaptureTray.rdef"
  "$XRES_TOOL" -o "$STAGE_DIR/add-ons/RenkuCapture/CaptureTray" "$TRAY_RSRC"
  [[ -x "$RESATTR_TOOL" ]] && "$RESATTR_TOOL" -O -o "$STAGE_DIR/add-ons/RenkuCapture/CaptureTray" "$TRAY_RSRC"
  [[ -x "$SETTYPE_TOOL" ]] && "$SETTYPE_TOOL" -t application/x-vnd.Be-elfexecutable "$STAGE_DIR/add-ons/RenkuCapture/CaptureTray"
  rm -f "$TRAY_RSRC"
else
  python3 "$ROOT_DIR/scripts/embed-rdef.py" --require-bfs-attrs "$STAGE_DIR/apps/Capture" "$ROOT_DIR/packaging/RenkuCapture.rdef"
  python3 "$ROOT_DIR/scripts/embed-rdef.py" --require-bfs-attrs "$STAGE_DIR/add-ons/RenkuCapture/CaptureTray" "$ROOT_DIR/packaging/CaptureTray.rdef"
fi
python3 "$ROOT_DIR/scripts/embed-rdef.py" --verify "$STAGE_DIR/apps/Capture" \
  "application/x-vnd.RenkuOS-Capture" "$ROOT_DIR/packaging/RenkuCapture.rdef"
python3 "$ROOT_DIR/scripts/embed-rdef.py" --verify "$STAGE_DIR/add-ons/RenkuCapture/CaptureTray" \
  "application/x-vnd.RenkuOS-CaptureTray" "$ROOT_DIR/packaging/CaptureTray.rdef"

ln -sf "../apps/Capture" "$STAGE_DIR/bin/renku-capture"
ln -sf "../../../../apps/Capture" "$STAGE_DIR/data/deskbar/menu/Applications/Capture"
cp "$ROOT_DIR/LICENSE" "$STAGE_DIR/data/licenses/MIT"
cp "$ROOT_DIR"/data/catalogs/*.catkeys \
  "$STAGE_DIR/data/locale/catalogs/application/x-vnd.RenkuOS-Capture/"
sed "s/@VERSION@/$VERSION/g" "$ROOT_DIR/packaging/PackageInfo.in" > "$STAGE_DIR/.PackageInfo"

HPKG_PATH="$OUT_DIR/renku_capture-${VERSION}-1-x86_64.hpkg"
rm -f "$HPKG_PATH"
"$PACKAGE_TOOL" create -C "$STAGE_DIR" "$HPKG_PATH"
PKG_ATTRS="$("$PACKAGE_TOOL" list -a "$HPKG_PATH")"
for req_attr in "<BEOS:ICON" "<BEOS:APP_SIG" "<BEOS:TYPE"; do
  if ! grep -Fq "$req_attr" <<<"$PKG_ATTRS"; then
    echo "Error: $HPKG_PATH is missing required BFS attribute '$req_attr'!" >&2
    exit 1
  fi
done
PKG_PATHS="$("$PACKAGE_TOOL" list -p "$HPKG_PATH")"
for required in \
  "apps/Capture" \
  "add-ons/RenkuCapture/CaptureTray" \
  "bin/renku-capture" \
  "boot/post-install/renku_capture_post_install.sh" \
  "data/deskbar/menu/Applications/Capture" \
  "data/licenses/MIT" \
  "data/locale/catalogs/application/x-vnd.RenkuOS-Capture/en.catkeys"; do
  if ! grep -Fxq "$required" <<<"$PKG_PATHS"; then
    echo "Error: $HPKG_PATH is missing required entry '$required'!" >&2
    exit 1
  fi
done
echo "[OK] Built package: $HPKG_PATH"
