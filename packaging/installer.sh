#!/bin/bash
# Control Center P15 installer: the app, its kernel driver and permissions, and
# removal of the older Clevo control tools. The .deb is attached to this file.
#
#   sudo bash control-center-p15-installer.run            install
#   sudo bash control-center-p15-installer.run --check    only show what would happen
#
# Uninstall with: sudo apt remove control-center-p15

set -euo pipefail

DEB_SHA256=@DEB_SHA256@
PACKAGE=control-center-p15
NEEDED_MB=300

assume_yes=false
restart_background=false
check_only=false
force=false

say() { printf '\n\033[1m%s\033[0m\n' "$*"; }
note() { printf '  %s\n' "$*"; }
warn() { printf '\033[33m  ! %s\033[0m\n' "$*" >&2; }
die() { printf '\033[31mError: %s\033[0m\n' "$*" >&2; exit 1; }

usage() {
	cat <<-'END'
	Usage: sudo bash control-center-p15-installer.run [options]

	  --check    show what would be installed and removed, change nothing
	  --yes      do not ask before starting
	  --force    install on a laptop that is not a COLORFUL P15 23
	  --help     show this text
	END
}

# ---- What the older tools left behind -------------------------------------

old_paths=()    # moved to the backup folder
old_modules=()  # hand-installed copies of the driver
old_group=false
old_acpi_call=false
old_package=false
leftovers=()    # only reported

add_old() {
	local path
	for path in "$@"; do
		if [ -e "$path" ] || [ -L "$path" ]; then old_paths+=("$path"); fi
	done
}

# A menu or autostart entry of an older tool. "--hidden" is an option only the
# old "Control Center" app had.
is_old_entry() {
	grep -qE '^Exec=("?/usr/bin/)?control-center"? --hidden( |$)|^Exec=(.*/)?clevo-(ctl|control)' "$1"
}

find_old() {
	local file dir home_dir

	# Placed by clevo-control/install.sh and its data folder.
	add_old /usr/local/bin/clevo-ctl \
		/usr/local/bin/clevo-control-gui \
		/usr/local/bin/clevo-control-daemon \
		/usr/local/lib/libclevo-control.so \
		/usr/local/lib/libclevo-control.a \
		/usr/local/include/clevo_control.h \
		/usr/local/include/clevo-control \
		/usr/local/share/applications/clevo-control.desktop \
		/usr/share/applications/clevo-control.desktop \
		/etc/udev/rules.d/99-clevo-ec.rules \
		/usr/local/lib/udev/rules.d/99-clevo-ec.rules \
		/etc/systemd/system/clevo-control.service \
		/etc/clevo-control

	# acpi_call was loaded at every start, and opened to all users, for clevo-ctl.
	file=/etc/modules-load.d/acpi_call.conf
	if [ -f "$file" ] && [ "$(grep -vE '^\s*(#|$)' "$file")" = acpi_call ]; then add_old "$file"; fi
	file=/etc/tmpfiles.d/acpi_call.conf
	if [ -f "$file" ] && ! grep -vE '^\s*(#|$)' "$file" | grep -qv '/proc/acpi/call'; then add_old "$file"; fi

	# Rules that gave clevo-ctl root rights without a password. Files that also
	# hold something else are only reported.
	for file in /etc/polkit-1/rules.d/*.rules; do
		[ -f "$file" ] && grep -qE 'clevo-ctl|clevo-control' "$file" || continue
		if [ "$(grep -c 'addRule' "$file")" -eq 1 ]; then
			add_old "$file"
		else
			leftovers+=("$file mentions clevo-ctl but also has other rules")
		fi
	done
	for file in /etc/sudoers.d/*; do
		[ -f "$file" ] && grep -qE 'clevo-ctl|clevo-control' "$file" || continue
		if grep -vE '^\s*(#|$)' "$file" | grep -qvE 'clevo-ctl|clevo-control'; then
			leftovers+=("$file mentions clevo-ctl but also has other rules")
		else
			add_old "$file"
		fi
	done
	if grep -qE 'clevo-ctl|clevo-control' /etc/sudoers 2>/dev/null; then
		leftovers+=("/etc/sudoers mentions clevo-ctl; edit it with 'sudo visudo'")
	fi

	# Installed by hand from this project's earlier instructions.
	add_old /etc/udev/rules.d/70-control-center-p15.rules
	while IFS= read -r file; do
		old_modules+=("$file")
	done < <(find /lib/modules/*/updates /lib/modules/*/extra -path '*/dkms' -prune -o -type f \
		\( -name 'tuxedo_*.ko*' -o -name 'clevo_*.ko*' -o -name 'uniwill_wmi.ko*' -o -name 'ite_829*.ko*' \
		-o -name 'tuxi_acpi.ko*' -o -name 'stk8321.ko*' -o -name 'gxtp7380.ko*' \) -print 2>/dev/null)

	if [ -n "$home" ]; then
		add_old "$home/.config/clevo-control-center" \
			"$home/.config/com.clevo.control-center" \
			"$home/.local/share/com.clevo.control-center" \
			"$home/.cache/clevo-control-center" \
			"$home/.cache/com.clevo.control-center"
		home_dir=$(runuser -u "$user" -- xdg-user-dir DESKTOP 2>/dev/null || echo "$home/Desktop")
		for dir in "$home/.config/autostart" "$home/.local/share/applications" "$home_dir"; do
			for file in "$dir"/*.desktop; do
				if [ -f "$file" ] && is_old_entry "$file"; then add_old "$file"; fi
			done
		done
	fi

	if getent group clevo-control >/dev/null; then old_group=true; fi
	if is_installed acpi-call-dkms; then old_acpi_call=true; fi
	if is_installed control-center; then old_package=true; fi
}

is_installed() {
	[ "$(dpkg-query -W -f '${db:Status-Abbrev}' "$1" 2>/dev/null)" = "ii " ]
}

show_plan() {
	local item
	say "Will be installed"
	note "Control Center P15: tray icon, window and the 'ccctl' command"
	note "it starts at login, in the background; turn that off in 'Startup Applications'"
	note "its kernel driver, rebuilt automatically after kernel updates"
	if [ -n "$user" ]; then note "access for '$user' to the fans, keyboard light and charge limit"; fi
	if ! has_headers; then note "linux-headers-$(uname -r), needed to build the driver"; fi

	say "Will be removed (older tools)"
	if $old_package; then note "package control-center"; fi
	if $old_acpi_call; then note "package acpi-call-dkms, which only the old clevo-ctl needed"; fi
	if $old_group; then note "group clevo-control"; fi
	for item in "${old_paths[@]}"; do note "$item"; done
	if [ ${#old_modules[@]} -gt 0 ]; then note "${#old_modules[@]} hand-installed driver modules in /lib/modules"; fi
	if ! $old_package && ! $old_acpi_call && ! $old_group && [ $((${#old_paths[@]} + ${#old_modules[@]})) -eq 0 ]; then
		note "nothing found"
	fi
	if [ $((${#old_paths[@]} + ${#old_modules[@]})) -gt 0 ]; then
		note "(files are moved to $backup, not deleted)"
	fi
	for item in "${leftovers[@]}"; do warn "left alone: $item"; done
}

# ---- Steps ----------------------------------------------------------------

has_headers() { [ -e "/lib/modules/$(uname -r)/build/include" ]; }

check_machine() {
	local vendor product free
	[ "$(uname -m)" = x86_64 ] || die "this package is for 64-bit Intel/AMD systems"
	command -v apt-get >/dev/null || die "this installer needs apt (Linux Mint, Ubuntu, Debian)"

	vendor=$(cat /sys/class/dmi/id/sys_vendor 2>/dev/null || true)
	product=$(cat /sys/class/dmi/id/product_name 2>/dev/null || true)
	if [ "$vendor" != COLORFUL ] || [ "$product" != "P15 23" ]; then
		$force || die "this is a '$vendor $product', not a COLORFUL P15 23. The driver talks to the laptop's
fan controller, so it is not installed on other models. Use --force if you are sure."
		warn "not a COLORFUL P15 23 ('$vendor $product'), continuing because of --force"
		export CONTROL_CENTER_P15_FORCE=1
	fi

	free=$(df --output=avail -m /usr | tail -1)
	[ "$free" -ge "$NEEDED_MB" ] || die "only $free MB free on the system disk; $NEEDED_MB MB are needed"

	if command -v mokutil >/dev/null && mokutil --sb-state 2>/dev/null | grep -q 'SecureBoot enabled'; then
		warn "Secure Boot is on. The driver loads only after its signing key is enrolled"
		warn "(sudo mokutil --import /var/lib/shim-signed/mok/MOK.der, then restart)."
	fi
}

# The driver cannot be replaced while a program uses it. The background program is
# asked to end, which returns the fans to the firmware and closes its window.
stop_background() {
	local i
	if pkill -TERM -x ccp15-tray; then
		restart_background=true
		for i in $(seq 50); do
			pgrep -x 'ccp15-tray|control-center' >/dev/null || break
			sleep 0.2
		done
	fi
	# From before there was a background program. Ending these by force would leave
	# the fans at their last speed.
	if pgrep -x 'ccp15-tray|control-center|ccctl' >/dev/null; then
		die "Control Center P15 is open. Close its window (and any running ccctl), then start this again."
	fi
}

as_user() {
	setpriv --reuid="$(id -u "$user")" --regid="$(id -g "$user")" --init-groups "$@"
}

# Starts it the way the next login does. This also gives it the user's new group.
start_background() {
	local line runtime session=()
	[ -n "$user" ] && [ -x /usr/bin/ccp15-tray ] || return 0
	runtime=/run/user/$(id -u "$user")
	[ -S "$runtime/bus" ] || return 0
	while IFS= read -r line; do
		case "$line" in *"=\$'"*) ;; [A-Z]*=*) session+=("$line") ;; esac
	done < <(as_user env XDG_RUNTIME_DIR="$runtime" systemctl --user show-environment 2>/dev/null || true)
	# Without a desktop there is no tray; it starts at the next login.
	case " ${session[*]}" in *" DISPLAY="* | *" WAYLAND_DISPLAY="*) ;; *) return 0 ;; esac
	(cd "$home" && as_user setsid --fork env -i "${session[@]}" /usr/bin/ccp15-tray --replace \
		</dev/null >/dev/null 2>&1) || warn "the background program could not be started"
}

finish() {
	rm -rf "$work"
	if $restart_background; then start_background; fi
}

extract_deb() {
	local start
	start=$(awk '/^__DEB_BELOW__$/ { print NR + 1; exit }' "$0")
	tail -n "+$start" "$0" >"$1"
	echo "$DEB_SHA256  $1" | sha256sum --check --status || die "this installer file is damaged; copy it again"
}

apt_get() { DEBIAN_FRONTEND=noninteractive apt-get -y -o DPkg::Lock::Timeout=120 "$@"; }

# A failed driver build leaves the package half-installed, which would also block
# other uses of apt.
discard_broken_package() {
	case "$(dpkg-query -W -f '${db:Status-Abbrev}' "$PACKAGE" 2>/dev/null)" in
	"" | "ii " | "rc " | "un ") ;;
	*) dpkg --purge --force-remove-reinstreq "$PACKAGE" >/dev/null 2>&1 || true ;;
	esac
}

install_package() {
	local wanted=("$work/$PACKAGE.deb") log=/var/log/$PACKAGE-driver-build.log
	if ! has_headers; then wanted+=("linux-headers-$(uname -r)"); fi
	discard_broken_package
	if ! apt_get install --reinstall --download-only "${wanted[@]}"; then
		note "Trying again with fresh package lists"
		apt_get update || warn "the package lists could not be updated"
		apt_get install --reinstall --download-only "${wanted[@]}" ||
			die "the needed packages could not be downloaded; nothing was changed"
	fi
	if ! apt_get install --reinstall "${wanted[@]}" || ! is_installed "$PACKAGE"; then
		if cp /var/lib/dkms/tuxedo-drivers-p15/*/build/make.log "$log" 2>/dev/null; then
			warn "The driver could not be built. From its log ($log):"
			grep -iE 'error|not found' "$log" | head -n 8 >&2 || true
		fi
		discard_broken_package
		die "the installation failed. The older tools' files were left in place."
	fi
}

move_to_backup() {
	local path
	[ $# -gt 0 ] || return 0
	install -d -m 700 "$backup"
	for path in "$@"; do
		mkdir -p "$backup$(dirname "$path")"
		mv -T "$path" "$backup$path"
		note "moved $path"
	done
}

unload_driver() {
	rmmod tuxedo_io clevo_acpi clevo_wmi tuxedo_keyboard tuxedo_compatibility_check 2>/dev/null || true
}

# Goes before the installation: DKMS does not replace modules it did not install.
remove_old_modules() {
	local path
	[ ${#old_modules[@]} -gt 0 ] || return 0
	unload_driver
	move_to_backup "${old_modules[@]}"
	for path in /lib/modules/*/modules.dep; do depmod "$(basename "$(dirname "$path")")"; done
}

remove_old() {
	local removed

	if [ -e /etc/systemd/system/clevo-control.service ]; then
		systemctl disable --now clevo-control.service || true
	fi
	if [ -e /usr/local/bin/clevo-ctl ]; then pkill -f '^/usr/local/bin/clevo-ctl( |$)' || true; fi

	move_to_backup "${old_paths[@]}"

	if $old_acpi_call; then
		removed=$(apt-get -s remove acpi-call-dkms | grep -c '^Remv ' || true)
		if [ "$removed" -eq 1 ]; then
			modprobe -r acpi_call 2>/dev/null || true
			apt_get remove acpi-call-dkms
		else
			warn "acpi-call-dkms is still needed by another package, so it stays"
		fi
	fi
	if [ -e /proc/acpi/call ]; then chmod 600 /proc/acpi/call; fi

	if $old_group; then
		groupdel clevo-control && note "removed group clevo-control" ||
			warn "group clevo-control could not be removed"
	fi

	ldconfig
	systemctl daemon-reload || true
	udevadm control --reload
}

give_access() {
	if [ -z "$user" ]; then
		warn "started without sudo, so no user was given access. Run: usermod -aG video YOUR_NAME"
		return
	fi
	usermod -aG video "$user"
}

load_driver() {
	# Unload first, in case an older build of the driver is still running.
	unload_driver
	modprobe -a clevo_acpi tuxedo_io || true
	udevadm trigger
	udevadm settle --timeout=20 || true
}

verify() {
	local file failed=false status=(ccctl status)
	if [ -n "$user" ]; then
		status=(as_user env HOME="$home" XDG_RUNTIME_DIR="/run/user/$(id -u "$user")" ccctl status)
	fi
	if ! "${status[@]}"; then
		warn "The driver does not answer. Messages from the kernel:"
		dmesg | grep -iE 'tuxedo|clevo' | tail -8 >&2 || true
		return 1
	fi
	[ -n "$user" ] || return 0
	# This reads the groups again, so it already sees the new membership.
	for file in /sys/class/leds/*:kbd_backlight*/multi_intensity \
		/sys/devices/platform/tuxedo_keyboard/kbd_backlight_idle_off \
		/sys/class/power_supply/BAT*/charge_control_end_threshold; do
		if [ ! -e "$file" ]; then
			warn "not offered by the driver: $file"
			failed=true
		elif ! as_user test -w "$file"; then
			warn "'$user' cannot change $file"
			failed=true
		fi
	done
	! $failed
}

main() {
	local answer
	while [ $# -gt 0 ]; do
		case "$1" in
		--check) check_only=true ;;
		--yes | -y) assume_yes=true ;;
		--force) force=true ;;
		--help | -h) usage; exit 0 ;;
		*) usage >&2; die "unknown option $1" ;;
		esac
		shift
	done
	[ "$EUID" -eq 0 ] || die "please run it with sudo: sudo bash $0"

	user=${SUDO_USER:-}
	if [ "$user" = root ]; then user=; fi
	home=
	if [ -n "$user" ]; then home=$(getent passwd "$user" | cut -d: -f6); fi
	backup=/var/backups/$PACKAGE/$(date +%Y%m%d-%H%M%S)

	check_machine
	find_old
	show_plan
	if $check_only; then exit 0; fi
	if ! $assume_yes; then
		[ -t 0 ] || die "nobody can answer here; add --yes to start without asking"
		printf '\nContinue? [Y/n] '
		read -r answer
		case "$answer" in [Nn]*) echo "Nothing was changed."; exit 0 ;; esac
	fi

	stop_background

	work=$(mktemp -d)
	trap finish EXIT
	chmod 755 "$work"
	extract_deb "$work/$PACKAGE.deb"

	# Installed before the older tools go: if this fails, they are still in place.
	say "Installing"
	remove_old_modules
	install_package
	say "Removing older tools"
	remove_old
	give_access
	say "Starting the driver"
	load_driver
	start_background
	restart_background=false
	sleep 1
	if verify; then
		say "Done"
	else
		say "Installed, but not everything works yet (see above). Restart the laptop and run: ccctl status"
	fi
	if pgrep -x ccp15-tray >/dev/null; then
		note "Control Center P15 is now in the tray. Click its icon to open the window."
	else
		note "Control Center P15 appears in the tray the next time you log in."
	fi
	if [ -d "$backup" ]; then note "Files of the older tools are in $backup"; fi
	note "To uninstall: sudo apt remove $PACKAGE"
}

main "$@"
exit 0
__DEB_BELOW__
