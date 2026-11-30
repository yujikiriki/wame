#!/bin/sh
# Build, stage, sign, and package Wame.app.
# See specs/003-wame-installer/contracts/package.md.
set -eu
set -o pipefail
# Keep AppleDouble sidecars out of the staged tree and the package payload.
export COPYFILE_DISABLE=1

root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
cd "$root"

packaging=${WAME_PACKAGING_DIR:-packaging}
dist=${WAME_DIST_DIR:-dist}

stage_only=0
host_only=0
prebuilt=

while [ $# -gt 0 ]; do
  case "$1" in
    --stage-only)
      stage_only=1
      shift
      ;;
    --host-only)
      host_only=1
      shift
      ;;
    --prebuilt)
      if [ $# -lt 2 ]; then
        echo "package.sh: --prebuilt requires a directory" >&2
        exit 1
      fi
      prebuilt=$2
      shift 2
      ;;
    *)
      echo "package.sh: unknown argument: $1" >&2
      exit 1
      ;;
  esac
done

if [ ! -f "$packaging/Info.plist.in" ]; then
  echo "package.sh: missing $packaging/Info.plist.in" >&2
  exit 1
fi
if [ ! -f "$packaging/uninstall.sh" ]; then
  echo "package.sh: missing $packaging/uninstall.sh" >&2
  exit 1
fi

version=$(
  cargo metadata --format-version 1 --no-deps --locked --offline | python3 -c '
import json, sys
meta = json.load(sys.stdin)
root = meta["workspace_root"].rstrip("/")
want = root + "/crates/wame/Cargo.toml"
for package in meta["packages"]:
    if package.get("manifest_path") == want:
        print(package["version"])
        raise SystemExit(0)
sys.stderr.write("package.sh: crates/wame version missing from cargo metadata\n")
raise SystemExit(1)
'
)

if [ -z "${SIGN_IDENTITY+x}" ]; then
  SIGN_IDENTITY="wame Local Signing"
fi
if [ "$SIGN_IDENTITY" = "wame Local Signing" ]; then
  if ! security find-identity -v -p codesigning | grep -F '"wame Local Signing"' >/dev/null; then
    echo 'warning: signing identity "wame Local Signing" not found; using ad hoc' >&2
    SIGN_IDENTITY="-"
  fi
fi

if [ "${DEVELOPER_ID:-}" = "1" ]; then
  if [ -z "${INSTALLER_IDENTITY:-}" ]; then
    echo "package.sh: DEVELOPER_ID=1 requires INSTALLER_IDENTITY" >&2
    exit 1
  fi
  if [ -z "${NOTARY_PROFILE:-}" ]; then
    echo "package.sh: DEVELOPER_ID=1 requires NOTARY_PROFILE" >&2
    exit 1
  fi
fi

sign_code() {
  ident=$1
  target=$2
  if [ "${DEVELOPER_ID:-}" = "1" ]; then
    codesign --force --sign "$SIGN_IDENTITY" --identifier "$ident" --options runtime --timestamp "$target"
  else
    codesign --force --sign "$SIGN_IDENTITY" --identifier "$ident" "$target"
  fi
}

install_binary() {
  src=$1
  dest=$2
  cp "$src" "$dest"
  chmod 755 "$dest"
}

app="$dist/stage/Applications/Wame.app"
contents="$app/Contents"
macos="$contents/MacOS"
resources="$contents/Resources"

rm -rf "$dist/stage"
mkdir -p "$macos" "$resources"

if [ -n "$prebuilt" ]; then
  if [ ! -f "$prebuilt/wame" ] || [ ! -f "$prebuilt/wame-tray" ]; then
    echo "package.sh: --prebuilt directory must contain wame and wame-tray" >&2
    exit 1
  fi
  install_binary "$prebuilt/wame" "$macos/wame"
  install_binary "$prebuilt/wame-tray" "$macos/wame-tray"
elif [ "$host_only" -eq 1 ]; then
  host_triple=$(rustc -vV | sed -n 's/^host: //p')
  if [ -z "$host_triple" ]; then
    echo "package.sh: could not read the host target from rustc" >&2
    exit 1
  fi
  cargo build --release --locked -p wame -p wame-tray --target "$host_triple"
  install_binary "target/$host_triple/release/wame" "$macos/wame"
  install_binary "target/$host_triple/release/wame-tray" "$macos/wame-tray"
else
  cargo build --release --locked -p wame -p wame-tray --target aarch64-apple-darwin
  cargo build --release --locked -p wame -p wame-tray --target x86_64-apple-darwin
  lipo -create \
    target/aarch64-apple-darwin/release/wame \
    target/x86_64-apple-darwin/release/wame \
    -output "$macos/wame"
  lipo -create \
    target/aarch64-apple-darwin/release/wame-tray \
    target/x86_64-apple-darwin/release/wame-tray \
    -output "$macos/wame-tray"
  chmod 755 "$macos/wame" "$macos/wame-tray"
fi

if ! grep -q '@VERSION@' "$packaging/Info.plist.in"; then
  echo "package.sh: Info.plist.in has no @VERSION@ placeholder" >&2
  exit 1
fi
sed "s|@VERSION@|$version|g" "$packaging/Info.plist.in" > "$contents/Info.plist"

cp "$packaging/uninstall.sh" "$resources/uninstall.sh"
chmod 755 "$resources/uninstall.sh"

# Best effort. Provenance often cannot be cleared, and a failure must not stop the build.
xattr -cr "$app" || true

sign_code dev.wame.cli "$macos/wame"
sign_code dev.wame.tray "$app"

if [ "$stage_only" -eq 1 ]; then
  exit 0
fi

if [ ! -f "$packaging/distribution.xml" ]; then
  echo "package.sh: missing $packaging/distribution.xml" >&2
  exit 1
fi
if [ ! -d "$packaging/scripts" ]; then
  echo "package.sh: missing $packaging/scripts" >&2
  exit 1
fi
if [ ! -f "$packaging/component.plist" ]; then
  echo "package.sh: missing $packaging/component.plist" >&2
  exit 1
fi
if [ ! -d "$packaging/resources" ]; then
  echo "package.sh: missing $packaging/resources" >&2
  exit 1
fi

# distribution.xml names this file as #WameComponent.pkg.
component=WameComponent.pkg
mkdir -p "$dist/components"
pkgbuild \
  --root "$dist/stage" \
  --identifier dev.wame.pkg \
  --version "$version" \
  --install-location / \
  --scripts "$packaging/scripts" \
  --component-plist "$packaging/component.plist" \
  "$dist/components/$component"

# pkgbuild's default ownership is root:wheel. It may also record provenance as
# AppleDouble paths. Drop only those entries, and only when the bom has them.
expanded="$dist/expanded-component"
rm -rf "$expanded"
pkgutil --expand "$dist/components/$component" "$expanded"
if lsbom "$expanded/Bom" | grep '/\._\|/\.__' >/dev/null; then
  gzip -dc "$expanded/Payload" > "$expanded/orig.cpio"
  bsdtar -cf "$expanded/new.cpio" --format odc --exclude '._*' --exclude '.__*' --no-mac-metadata "@$expanded/orig.cpio"
  gzip -c "$expanded/new.cpio" > "$expanded/Payload"
  rm -f "$expanded/orig.cpio" "$expanded/new.cpio"
  lsbom "$expanded/Bom" | grep -v '/\._\|/\.__' | mkbom -i /dev/stdin "$expanded/NewBom"
  mv "$expanded/NewBom" "$expanded/Bom"
  rebuilt="$dist/components/$component.rebuilt"
  rm -f "$rebuilt"
  pkgutil --flatten "$expanded" "$rebuilt"
  mv "$rebuilt" "$dist/components/$component"
fi
rm -rf "$expanded"

product="$dist/Wame-$version.pkg"
productbuild \
  --distribution "$packaging/distribution.xml" \
  --resources "$packaging/resources" \
  --package-path "$dist/components" \
  "$product"

if ! pkgutil --payload-files "$product" | grep -F -x './Applications/Wame.app/Contents/MacOS/wame' >/dev/null; then
  echo "package.sh: $product is missing payload ./Applications/Wame.app/Contents/MacOS/wame" >&2
  exit 1
fi

if [ "${DEVELOPER_ID:-}" = "1" ]; then
  signed="$product.signed"
  rm -f "$signed"
  productsign --sign "$INSTALLER_IDENTITY" "$product" "$signed"
  mv "$signed" "$product"
  xcrun notarytool submit --wait --keychain-profile "$NOTARY_PROFILE" "$product"
  xcrun stapler staple "$product"
fi

cp "$product" "$dist/Wame.pkg"
rm -rf "$dist/components"
