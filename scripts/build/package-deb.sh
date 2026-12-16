#!/usr/bin/env bash
# Build the Debian binary package for metroterm-gpui.
#
# Layout follows packaging/deb/ and the previously published package:
#   /usr/bin/metroterm-gpui
#   /usr/share/applications/metroterm-gpui.desktop
#   /usr/share/icons/hicolor/scalable/apps/metroterm-gpui.svg
#   /usr/share/doc/metroterm-gpui/{copyright,README.md,vendor-provenance.md,...}
#
# Output: releases/metroterm-gpui_<version>_<arch>.deb and its .sha256.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"

version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
version="${version:-0.0.1}"
arch="$(dpkg --print-architecture)"
package="metroterm-gpui"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

echo "==> building release binary"
cargo build --release --package metroterm-app --bin metroterm

bin="target/release/metroterm"
[ -x "$bin" ] || { echo "missing release binary: $bin" >&2; exit 1; }

doc="$stage/usr/share/doc/$package"
install -Dm755 "$bin" "$stage/usr/bin/$package"
install -Dm644 packaging/deb/metroterm-gpui.desktop \
    "$stage/usr/share/applications/metroterm-gpui.desktop"
install -Dm644 packaging/deb/metroterm.svg \
    "$stage/usr/share/icons/hicolor/scalable/apps/$package.svg"
install -Dm644 packaging/deb/copyright "$doc/copyright"
install -Dm644 README.md "$doc/README.md"
if [ -f vendor/README.md ]; then
    install -Dm644 vendor/README.md "$doc/vendor-provenance.md"
fi

# Third-party notices shipped with the binary.
install -Dm644 crates/metroterm-agent/UPSTREAM-LICENSE "$doc/metroterm-agent/UPSTREAM-LICENSE"
install -Dm644 crates/metroterm-agent/README.md "$doc/metroterm-agent/README.md"
install -Dm644 crates/metroterm-mcp/UPSTREAM-LICENSE "$doc/metroterm-mcp/UPSTREAM-LICENSE"
install -Dm644 crates/metroterm-mcp/README.md "$doc/metroterm-mcp/README.md"
if [ -f crates/metroterm-ui/LICENSE ]; then
    install -Dm644 crates/metroterm-ui/LICENSE "$doc/metroterm-ui/LICENSE"
fi
if [ -f packaging/deb/licenses/gpui-pre/LICENSE-APACHE ]; then
    install -Dm644 packaging/deb/licenses/gpui-pre/LICENSE-APACHE \
        "$doc/gpui-pre/LICENSE-APACHE"
fi
for crate in gpui-pre-linux icy-sixel alacritty_terminal; do
    for license in "vendor/$crate"/LICENSE-*; do
        [ -f "$license" ] || continue
        install -Dm644 "$license" "$doc/${crate//_/-}/$(basename "$license")"
    done
done
# The gpui-pre-linux patch is recorded separately; ship its license alongside.
if [ -f packaging/deb/licenses/gpui-pre-linux/LICENSE-APACHE ]; then
    install -Dm644 packaging/deb/licenses/gpui-pre-linux/LICENSE-APACHE \
        "$doc/gpui-pre-linux/LICENSE-APACHE"
fi
# zeron MIT notice for the icon registry, kept beside metroterm-ui.
if [ -f packaging/deb/licenses/metroterm-ui/ZERON-MIT-LICENSE ]; then
    install -Dm644 packaging/deb/licenses/metroterm-ui/ZERON-MIT-LICENSE \
        "$doc/metroterm-ui/ZERON-MIT-LICENSE"
fi
# DejaVu license, the terminal font fallback shipped as a system dependency.
if [ -f /usr/share/doc/fonts-dejavu-core/copyright ]; then
    install -Dm644 /usr/share/doc/fonts-dejavu-core/copyright "$doc/dejavu-fonts/LICENSE.txt"
fi

echo "==> resolving runtime dependencies"
installed_kib="$(du -sk "$stage" | cut -f1)"
tmpctl="$stage/DEBIAN"
mkdir -p "$tmpctl"

# dpkg-shlibdeps needs a debian/ control area; run it from a scratch tree.
shlib_root="$(mktemp -d)"
trap 'rm -rf "$stage" "$shlib_root"' EXIT
mkdir -p "$shlib_root/debian"
printf 'Source: %s\n\nPackage: %s\nArchitecture: any\n' "$package" "$package" \
    > "$shlib_root/debian/control"
shlib_depends="$(cd "$shlib_root" && dpkg-shlibdeps -O "$root/$bin" 2>/dev/null \
    | sed -n 's/^shlibs:Depends=//p')"
[ -n "$shlib_depends" ] || shlib_depends="libc6"

# Libraries loaded at runtime through dlopen by the GPU/audio stack. Packages
# already resolved by dpkg-shlibdeps are dropped below instead of duplicated.
runtime_depends="libdbus-1-3 (>= 1.10), libxcb1 (>= 1.12), libxkbcommon-x11-0 (>= 0.5.0), libxkbcommon0 (>= 0.5.0), libwayland-client0, libfontconfig1, libfreetype6, libvulkan1"
declare -A seen=()
deduped=()
add_dep() {
    local dep="$1"
    dep="${dep#"${dep%%[![:space:]]*}"}"
    dep="${dep%"${dep##*[![:space:]]}"}"
    [ -n "$dep" ] || return 0
    local key="${dep%% (*}"
    [ -n "${seen[$key]:-}" ] && return 0
    seen[$key]=1
    deduped+=("$dep")
}
IFS=',' read -r -a shlib_parts <<< "$shlib_depends"
for dep in "${shlib_parts[@]}"; do add_dep "$dep"; done
IFS=',' read -r -a runtime_parts <<< "$runtime_depends"
for dep in "${runtime_parts[@]}"; do add_dep "$dep"; done
shlib_depends="$(printf '%s, ' "${deduped[@]}")"
shlib_depends="${shlib_depends%, }"

cat > "$tmpctl/control" <<EOF
Package: $package
Version: $version
Section: x11
Priority: optional
Architecture: $arch
Installed-Size: $installed_kib
Depends: $shlib_depends
Recommends: mesa-vulkan-drivers, fonts-noto-cjk, fonts-dejavu-core, zenity
Maintainer: MetroTerm Team <maintainers@metroterm.dev>
Homepage: https://github.com/bincooo/MetroTerm
Description: Sharp Metro desktop terminal workbench powered by GPUI and alacritty_terminal
 MetroTerm (GPUI edition) is a native GPU-accelerated terminal workbench written
 in Rust 2024, installing as /usr/bin/metroterm-gpui so it coexists cleanly with
 the Tauri-based metro-term package (/usr/bin/metroterm).
 .
 Features include multi-tab local PTY sessions, a dual [HH:MM:SS] + line-number
 terminal gutter, an integrated local Filer panel, live host telemetry sparklines,
 and a multi-session batch Command Sender. Local PTY, SSH, TCP, Telnet and serial
 sessions are implemented; SSH can share connections and use proxies and jump hosts.
 Remote SFTP browsing and batch actions are implemented with documented limits;
 File and directory transfers support a bounded serial queue; SSH tunnels support local, remote, and SOCKS forwarding.
 SSH passwords may optionally use the system credential service;
 offline preview uses simulated terminals.
EOF

# md5sums for every installed file, relative to the package root.
(cd "$stage" && find usr -type f -print0 | sort -z | xargs -0 md5sum) > "$tmpctl/md5sums"

mkdir -p releases
out="releases/${package}_${version}_${arch}.deb"
echo "==> writing $out"
dpkg-deb --build --root-owner-group "$stage" "$out" >/dev/null
(cd releases && sha256sum "$(basename "$out")" > "$(basename "$out").sha256")
echo "==> done: $out"
