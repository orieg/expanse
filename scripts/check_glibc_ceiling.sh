#!/usr/bin/env bash
# Fails unless every given ELF shared object needs glibc CEILING or older.
#
#   scripts/check_glibc_ceiling.sh CEILING LIB [LIB...]
#
# A Linux glibc build links the build image's glibc, so a newer runner image
# can raise the oldest glibc the shipped library loads on without any change to
# the code (#1622). The versions are read from the library's version-needs
# section (`readelf -V`), which names every GLIBC_x.y the dynamic loader checks;
# GLIBC_PRIVATE carries no number and is not compared. A library with no
# GLIBC_ need at all fails: that is a broken read, not a library without one.
# `READELF` overrides the reader (the release cross targets read with the host's).
set -euo pipefail

[ "$#" -ge 2 ] || { echo "usage: $0 CEILING LIB [LIB...]" >&2; exit 2; }
ceiling="$1"
shift
[[ "$ceiling" =~ ^[0-9]+\.[0-9]+$ ]] || { echo "::error::ceiling '$ceiling' is not MAJOR.MINOR" >&2; exit 2; }
readelf="${READELF:-readelf}"

status=0
for lib in "$@"; do
  [ -f "$lib" ] || { echo "::error::$lib does not exist" >&2; status=1; continue; }
  dump="$("$readelf" -W -V "$lib")"
  # grep: 0 is a match, 1 is none (reported below), anything else is a failure.
  versions="$(printf '%s\n' "$dump" | { grep -o 'Name: GLIBC_[0-9][0-9.]*' || [ "$?" -eq 1 ]; } | sed 's/^Name: GLIBC_//' | sort -uV)"
  if [ -z "$versions" ]; then
    echo "::error::$lib: no GLIBC_ version need read" >&2
    status=1
    continue
  fi
  max="$(printf '%s\n' "$versions" | tail -n 1)"
  echo "$lib needs glibc $(printf '%s\n' "$versions" | paste -sd ' ' -) (highest $max, ceiling $ceiling)"
  if [ "$(printf '%s\n%s\n' "$max" "$ceiling" | sort -V | tail -n 1)" != "$ceiling" ]; then
    echo "::error::$lib needs GLIBC_$max, above the $ceiling ceiling" >&2
    status=1
  fi
done
exit "$status"
