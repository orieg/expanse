#!/usr/bin/env python3
"""Is the stock libjudy this process would `dlopen` the one the pin names?

Every libexpanse/stock ratio depends on which build of stock it divides by:
the same harness, over the same libc, counts differently against Ubuntu 22.04's
package, 24.04's, and a local build of the same 1.0.5 (docs/BENCHMARKING.md,
"The ratios depend on the stock build"). `scripts/bench_host/toolchain.env`
pins one, the package CI's `instruction-counts` job installs. The bare-metal
workflow runs this before a suite that compares against stock and refuses a
host that resolves anything else, so a host not yet re-provisioned cannot
publish a ratio against the previous library (AGENTS.md section 8.1).

    stock_libjudy.py              print "<package> sha256:<hash>", or fail
    stock_libjudy.py --self-test

Exit status: 0 the pinned library, 1 another library, 2 none resolved or the
pin cannot be read.
"""

from __future__ import annotations

import ctypes
import hashlib
import re
import sys
import tempfile
from pathlib import Path

PIN_FILE = Path(__file__).resolve().parent / "bench_host" / "toolchain.env"
# The names and order the harnesses try (benches/vs_stock.rs, LIBJUDY paths).
NAMES = ("libJudy.so.1", "libJudy.so")


def read_pin(text: str) -> tuple[str, str]:
    """(package, sha256) from toolchain.env; `ValueError` if either is absent."""
    got = {}
    for line in text.splitlines():
        key, eq, value = line.partition("=")
        if eq and key in ("LIBJUDY_PACKAGE", "LIBJUDY_SHA256"):
            got[key] = value.strip().strip('"')
    for key in ("LIBJUDY_PACKAGE", "LIBJUDY_SHA256"):
        if not got.get(key):
            raise ValueError(f"{key} is not set in {PIN_FILE.name}")
    return got["LIBJUDY_PACKAGE"], got["LIBJUDY_SHA256"]


def mapped_path(maps: str) -> str | None:
    """The libJudy object in a `/proc/self/maps` text, or None."""
    for line in maps.splitlines():
        fields = line.split(maxsplit=5)
        if len(fields) == 6 and Path(fields[5]).name.startswith("libJudy"):
            return fields[5]
    return None


def resolve() -> tuple[str | None, list[str]]:
    """The file `dlopen` maps for the first name that resolves, and why each
    earlier name did not. The reasons name no path: they reach a public log."""
    reasons: list[str] = []
    for name in NAMES:
        try:
            ctypes.CDLL(name)
        except OSError as err:
            reasons.append(f"{name}: {dlopen_reason(str(err))}")
        else:
            path = mapped_path(Path("/proc/self/maps").read_text())
            if path is None:
                reasons.append(f"{name}: loaded, but no libJudy file is mapped")
            return path, reasons
    return None, reasons


def dlopen_reason(message: str) -> str:
    """A `dlopen` error with any directory removed from the files it names."""
    return re.sub(r"/\S*/", "", message)


def judge(path: str | None, package: str, sha256: str,
          reasons: list[str] | None = None) -> tuple[int, str]:
    if path is None:
        return 2, (f"no stock libjudy resolved ({'; '.join(reasons or ['no name tried'])}); "
                   f"the pin is {package}")
    actual = hashlib.sha256(Path(path).read_bytes()).hexdigest()
    if actual != sha256:
        return 1, (f"dlopen resolved a stock libjudy with sha256 {actual}; the pin is "
                   f"{package}, sha256 {sha256}. Re-run scripts/bench_host/provision.sh "
                   "prepare on the host")
    return 0, f"{package} sha256:{actual}"


def _self_test() -> int:
    pkg, sha = read_pin(PIN_FILE.read_text())
    assert len(sha) == 64, sha
    with tempfile.TemporaryDirectory() as tmp:
        lib = Path(tmp, "libJudy.so.1.0.3")
        lib.write_bytes(b"pinned")
        good = hashlib.sha256(b"pinned").hexdigest()
        assert judge(str(lib), "p", good) == (0, f"p sha256:{good}")
        rc, why = judge(str(lib), pkg, sha)
        assert rc == 1 and good in why and sha in why, why
        assert tmp not in why, "a host path reached the public log"
        rc, why = judge(None, pkg, sha, ["libJudy.so.1: cannot open"])
        assert rc == 2 and "libJudy.so.1: cannot open" in why, why
    assert dlopen_reason("/a/b/libJudy.so.1: invalid ELF header") == (
        "libJudy.so.1: invalid ELF header")
    maps = ("7f0 r-xp 0 08:01 1 /lib/libc.so.6\n"
            "7f1 rw-p 0 00:00 0 \n"
            "7f2 r-xp 0 08:01 2 /opt/x/libJudy.so.1.0.3\n")
    assert mapped_path(maps) == "/opt/x/libJudy.so.1.0.3"
    assert mapped_path("7f0 r-xp 0 08:01 1 /lib/libc.so.6\n") is None
    # One failure per key: a pin file missing either is refused.
    for text in ("LIBJUDY_PACKAGE=p\n", "LIBJUDY_SHA256=s\n"):
        try:
            read_pin(text)
        except ValueError:
            continue
        raise AssertionError(f"accepted {text!r}")
    print("stock_libjudy.py self-test: ok")
    return 0


def main() -> int:
    if sys.argv[1:] == ["--self-test"]:
        return _self_test()
    try:
        package, sha256 = read_pin(PIN_FILE.read_text())
    except (OSError, ValueError) as err:
        print(f"cannot read the stock libjudy pin: {err}", file=sys.stderr)
        return 2
    path, reasons = resolve()
    rc, message = judge(path, package, sha256, reasons)
    print(message, file=sys.stdout if rc == 0 else sys.stderr)
    return rc


if __name__ == "__main__":
    sys.exit(main())
