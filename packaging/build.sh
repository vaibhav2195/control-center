#!/bin/bash
# Builds the .deb and the single-file installer into the folder "dist".
#
#   packaging/build.sh
#
# Needs Rust, git and dpkg-dev. Downloads the driver source the first time.

set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
project=$(dirname "$here")
out=$project/dist
driver_commit=be20bb8a180ce265f0bf189e9f6e1046bdf908fb   # v4.26.1
driver_repo=$project/target/tuxedo-drivers
driver=$driver_repo/src
patch=$project/linux/tuxedo-drivers-p15-keyboard.patch
files=$here/files
package=control-center-p15
dkms_version=$(sed -n 's/^PACKAGE_VERSION="\(.*\)"/\1/p' "$files/dkms.conf")
dkms=tuxedo-drivers-p15-$dkms_version

mkdir -p "$out" "$project/target"
if [ ! -d "$driver_repo" ]; then
	rm -rf "$driver_repo.new"
	git clone --quiet --depth 1 --branch v4.26.1 -c advice.detachedHead=false \
		https://github.com/tuxedocomputers/tuxedo-drivers "$driver_repo.new"
	[ "$(git -C "$driver_repo.new" rev-parse HEAD)" = "$driver_commit" ] || {
		echo "the downloaded driver source is not the expected version" >&2
		exit 1
	}
	git -C "$driver_repo.new" apply "$patch"
	mv "$driver_repo.new" "$driver_repo"
fi
export CARGO_TARGET_DIR=$project/target
# Keeps the folder names of this computer out of the programs.
cargo_home=${CARGO_HOME:-$HOME/.cargo}
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$cargo_home=/cargo"$'\x1f'"--remap-path-prefix=$project=/project"
(cd "$project" && cargo build --release --locked)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$project/Cargo.toml" | head -1)
git -C "$driver_repo" diff --abbrev=7 | cmp -s - "$patch" || {
	echo "the driver source does not match the P15 patch; delete $driver_repo and try again" >&2
	exit 1
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root
mkdir -p "$root/DEBIAN"
chmod 755 "$root"

install -Dm755 -t "$root/usr/bin" "$CARGO_TARGET_DIR"/release/{control-center,ccp15-tray,ccctl}
install -Dm644 -t "$root/etc/xdg/autostart" "$files/control-center-p15-tray.desktop"
echo /etc/xdg/autostart/control-center-p15-tray.desktop >"$root/DEBIAN/conffiles"
install -Dm755 -t "$root/usr/lib/$package" "$files/grant-access" "$files/idle-off"
install -Dm644 -t "$root/usr/lib/udev/rules.d" "$files/70-control-center-p15.rules"
install -Dm644 -t "$root/usr/share/applications" "$files/control-center-p15.desktop"
install -Dm644 -t "$root/usr/share/icons/hicolor/scalable/apps" "$files/control-center-p15.svg"
install -Dm644 -t "$root/usr/share/doc/$package" "$files/copyright" "$files/README.md"

"$here/library-licenses.sh" "$project" "$cargo_home" | gzip -9n >"$work/libraries.gz"
install -Dm644 -t "$root/usr/share/doc/$package" "$work/libraries.gz"

src=$root/usr/src/$dkms
install -Dm644 -t "$src" "$files/dkms.conf" "$files/Kbuild" \
	"$driver"/clevo_{acpi,wmi}.c "$driver"/clevo_{interfaces,keyboard,leds}.h \
	"$driver"/uniwill_{interfaces,keyboard,leds}.h \
	"$driver/tuxedo_keyboard.c" "$driver/tuxedo_keyboard_common.h"
for module in tuxedo_io tuxedo_compatibility_check; do
	(cd "$driver" && git ls-files "$module") | while read -r file; do
		install -Dm644 "$driver/$file" "$src/$file"
	done
done

mkdir -p "$work/shlibs/debian"
printf 'Source: x\n\nPackage: x\nArchitecture: amd64\n' >"$work/shlibs/debian/control"
libs=$(cd "$work/shlibs" && dpkg-shlibdeps -O "$root"/usr/bin/* 2>/dev/null | sed 's/^shlibs:Depends=//')
# The window loads these at run time, so they are not found automatically.
libs="$libs, libegl1, libgl1, libwayland-client0, libwayland-egl1, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0"

cat >"$root/DEBIAN/control" <<END
Package: $package
Version: $version
Architecture: amd64
Maintainer: Vaibhav <vaibhav2195@users.noreply.github.com>
Homepage: https://github.com/vaibhav2195/control-center
Installed-Size: $(du -sk --exclude=DEBIAN "$root" | cut -f1)
Depends: $libs, dkms, kmod, procps, udev
Suggests: linux-headers-generic
Conflicts: control-center, tuxedo-drivers, tuxedo-keyboard, tuxedo-keyboard-dkms, tuxedo-keyboard-ite
Replaces: control-center
Section: utils
Priority: optional
Description: keyboard light, fan and battery control for the COLORFUL P15 23
 A tray icon with a window, and a command-line tool, for the keyboard light, the
 fans and the battery charge limit of the COLORFUL P15 23 (a Clevo laptop).
 .
 Includes the parts of tuxedo-drivers this laptop needs, with a patch for its
 keyboard. They are built for each installed kernel by DKMS.
END
install -m755 -t "$root/DEBIAN" "$files"/{preinst,postinst,prerm,postrm}
sed -i "s/@DKMS_VERSION@/$dkms_version/" "$root/DEBIAN"/{postinst,prerm}
(cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum) >"$root/DEBIAN/md5sums"
chmod 644 "$root/DEBIAN"/{control,conffiles,md5sums}
find "$root" -type d -exec chmod 755 {} +

deb=$out/${package}_${version}_amd64.deb
dpkg-deb --root-owner-group -Zxz --build "$root" "$deb" >/dev/null
run=$out/$package-installer.run
sum=$(sha256sum "$deb" | cut -d' ' -f1)
{ sed "s/@DEB_SHA256@/$sum/" "$here/installer.sh"; cat "$deb"; } >"$run"
chmod 755 "$run"
ls -l "$deb" "$run"
