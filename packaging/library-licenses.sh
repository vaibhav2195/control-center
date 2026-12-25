#!/bin/bash
# Prints the names and licenses of the Rust libraries inside the Linux programs.
# Called by build.sh: library-licenses.sh PROJECT CARGO_HOME

set -euo pipefail
shopt -s nullglob nocaseglob

declare -A users   # library names by checksum of the license text
declare -A text    # one file with that text
summary=

while IFS='|' read -r id license repository; do
	id=${id%% (*}
	name=${id% v*}
	version=${id##* v}
	[ "$name" != control-center-p15 ] || continue
	folders=("$2"/registry/src/*/"$name-$version")
	[ ${#folders[@]} -gt 0 ] || { echo "no source found for $id" >&2; exit 1; }
	summary+="$name $version: $license, $repository"$'\n'
	for file in "${folders[0]}"/{licen[sc]e,copying,copyright,notice,unlicense}* "${folders[0]}"/fonts/*.txt; do
		[ -f "$file" ] || continue
		sum=$(sha256sum <"$file")
		users[$sum]+="$name $version, "
		text[$sum]=$file
	done
done < <(cd "$1" && cargo tree --locked --edges normal --target x86_64-unknown-linux-gnu \
	--prefix none --format '{p}|{l}|{r}' | sed 's/ (\*)$//' | LC_ALL=C sort -u)

[ ${#text[@]} -gt 0 ] || { echo "no license texts found" >&2; exit 1; }
printf 'Rust libraries in Control Center P15\n\n%s' "$summary"
while read -r sum; do
	printf '\n\n======== %s ========\n\n' "${users[$sum]%, }"
	cat "${text[$sum]}"
done < <(printf '%s\n' "${!text[@]}" | LC_ALL=C sort)
