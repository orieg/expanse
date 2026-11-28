#!/usr/bin/env bash
# ==============================================================================
# Builds BIND 9's libisc and libdns under a directory of the caller's choosing,
# for the DNS suite's `bind_qp` arm (METHODOLOGY.md amendment A4). Nothing is
# installed on the host.
#
# BIND's qp-trie (lib/dns/qp.c) is not a standalone file: it builds inside
# libisc and libdns, which need the development headers of liburcu, libuv,
# OpenSSL and libcap. This script
#   1. downloads the pinned BIND release tarball and checks its SHA-256,
#   2. downloads the four -dev packages that match the runtime libraries the
#      host already has (`apt-get download`, which needs no root and verifies
#      the archive's signatures) and unpacks them beside the build,
#   3. configures and builds lib/isc and lib/dns against those headers and
#      the host's own shared libraries.
#
#   fetch_bind.sh <dest-dir>
#
# On success <dest-dir>/bind is the build tree and <dest-dir>/bind.env holds
# the paths `crates/expanse-dns-bench/build.rs` reads. Every failure is fatal
# and named (AGENTS.md section 8.1): no step is skipped and nothing falls back.
# ==============================================================================
set -euo pipefail

BIND_VERSION="9.20.31"
BIND_SHA256="9bfecd503ec79209d321053689c794da9f8dba993a24e9cd6bd7aa87cdf4122f"
BIND_URL="https://downloads.isc.org/isc/bind9/${BIND_VERSION}/bind-${BIND_VERSION}.tar.xz"
DEV_PACKAGES=(liburcu-dev libuv1-dev libssl-dev libcap-dev)

[ $# -eq 1 ] || { echo "usage: fetch_bind.sh <dest-dir>" >&2; exit 2; }
mkdir -p "$1"
DEST="$(cd "$1" && pwd)"

die() { echo "fetch_bind.sh: $*" >&2; exit 1; }
for tool in curl sha256sum tar xz apt-get dpkg-deb make perl "${CC:-cc}"; do
  command -v "$tool" >/dev/null 2>&1 || die "missing tool: $tool"
done
MULTIARCH="$("${CC:-cc}" -print-multiarch)"
[ -n "$MULTIARCH" ] || die "the compiler names no multiarch directory"
HOST_LIB="/usr/lib/${MULTIARCH}"

# A finished build is reused only when this exact script produced it.
RECIPE="$(sha256sum "${BASH_SOURCE[0]}" | cut -d' ' -f1)"
if [ -f "$DEST/bind.env" ] && grep -qx "BIND_RECIPE=${RECIPE}" "$DEST/bind.env"; then
  echo "fetch_bind.sh: BIND ${BIND_VERSION} is already built under $DEST"
  exit 0
fi
rm -rf "$DEST/bind" "$DEST/sysroot" "$DEST/debs" "$DEST/bind.env"

# 1. The pinned release tarball.
TARBALL="$DEST/bind-${BIND_VERSION}.tar.xz"
curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 -o "$TARBALL" "$BIND_URL" \
  || die "could not download $BIND_URL"
echo "${BIND_SHA256}  ${TARBALL}" | sha256sum --check --status \
  || die "SHA-256 of $(basename "$TARBALL") is not the pinned ${BIND_SHA256}"
mkdir -p "$DEST/bind"
tar -xJf "$TARBALL" -C "$DEST/bind" --strip-components=1

# 2. Development headers, unpacked beside the build.
mkdir -p "$DEST/debs" "$DEST/sysroot"
(cd "$DEST/debs" && apt-get download "${DEV_PACKAGES[@]}" >/dev/null) \
  || die "apt-get download failed for: ${DEV_PACKAGES[*]}"
for deb in "$DEST"/debs/*.deb; do
  dpkg-deb -x "$deb" "$DEST/sysroot"
done
INC="$DEST/sysroot/usr/include"
for header in urcu.h uv.h openssl/ssl.h sys/capability.h; do
  [ -f "$INC/$header" ] || [ -f "$INC/${MULTIARCH}/$header" ] || die "header not unpacked: $header"
done

# The -dev packages' linker names are symlinks to runtime files that are not
# in the unpacked tree, so each library is named by its runtime file on the
# host. `-l:` takes an exact file name.
lib() {
  local found
  found="$(ls "$HOST_LIB"/$1 2>/dev/null | sort -V | tail -1)" || true
  [ -n "$found" ] || die "runtime library not on this host: $HOST_LIB/$1"
  printf -- '-l:%s' "$(basename "$found")"
}
URCU_LIBS="-L$HOST_LIB $(lib 'liburcu.so.[0-9]') $(lib 'liburcu-cds.so.[0-9]') $(lib 'liburcu-common.so.[0-9]')"
UV_LIBS="-L$HOST_LIB $(lib 'libuv.so.[0-9]')"
SSL_LIBS="-L$HOST_LIB $(lib 'libssl.so.[0-9]') $(lib 'libcrypto.so.[0-9]')"
CAP_LIBS="-L$HOST_LIB $(lib 'libcap.so.[0-9]')"
CPP_INC="-I$INC -I$INC/${MULTIARCH}"

# 3. Configure and build the two libraries. The optional features are off:
# the arm needs the trie and what it stands on, and each would need a further
# development package. `-O3` in place of configure's default `-O2`, the level
# the suite's other arms are built at; BIND's REQUIRE / INSIST checks stay on,
# as they are in a release build of the server.
cd "$DEST/bind"
./configure --quiet \
  --disable-doh --disable-geoip --disable-dnstap --disable-chroot \
  --without-jemalloc --without-libxml2 --without-json-c --without-zlib --without-lmdb \
  --without-libidn2 --without-gssapi --without-readline --without-cmocka --without-maxminddb \
  LIBURCU_CFLAGS="$CPP_INC" LIBURCU_LIBS="$URCU_LIBS" \
  LIBUV_CFLAGS="$CPP_INC" LIBUV_LIBS="$UV_LIBS" \
  OPENSSL_CFLAGS="$CPP_INC" OPENSSL_LIBS="$SSL_LIBS" \
  LIBCAP_CFLAGS="$CPP_INC" LIBCAP_LIBS="$CAP_LIBS" \
  CPPFLAGS="$CPP_INC" CFLAGS="-g -O3" \
  > "$DEST/configure.log" 2>&1 || die "configure failed; see $DEST/configure.log"
JOBS="${FETCH_BIND_JOBS:-4}"
make -j"$JOBS" -C lib/isc > "$DEST/build.log" 2>&1 || die "lib/isc failed; see $DEST/build.log"
make -j"$JOBS" -C lib/dns >> "$DEST/build.log" 2>&1 || die "lib/dns failed; see $DEST/build.log"

ISC_SO="$(ls lib/isc/.libs/libisc-*.so 2>/dev/null | head -1)"
DNS_SO="$(ls lib/dns/.libs/libdns-*.so 2>/dev/null | head -1)"
[ -n "$ISC_SO" ] && [ -n "$DNS_SO" ] || die "the build left no libisc / libdns shared library"

cat > "$DEST/bind.env" <<ENV
BIND_VERSION=${BIND_VERSION}
BIND_RECIPE=${RECIPE}
BIND_SHA256=${BIND_SHA256}
BIND_SRC=$DEST/bind
BIND_SYSROOT_INCLUDE=$INC
BIND_MULTIARCH=${MULTIARCH}
BIND_ISC_SO=$DEST/bind/$ISC_SO
BIND_DNS_SO=$DEST/bind/$DNS_SO
BIND_CFLAGS=$(grep -m1 '^CFLAGS = ' Makefile | cut -d= -f2- | sed 's/^ //')
ENV
echo "fetch_bind.sh: built BIND ${BIND_VERSION} under $DEST"
