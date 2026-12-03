# Release Engineering & Multi-Channel Distribution Guide

> Canonical documentation for Expanse packaging, distribution channels, and automated release workflows.
> Architecture: [ARCHITECTURE.md](ARCHITECTURE.md) · CI Pipeline: [CI.md](CI.md) · C ABI Parity: [COMPAT.md](COMPAT.md)

Expanse targets multiple ecosystems: native Rust crates on [crates.io](https://crates.io), multi-arch dynamic libraries and `.deb`/`.rpm` packages on Linux, drop-in DLLs and vcpkg/NuGet packaging on Windows, and universal dynamic libraries on macOS. **Publication status varies by registry** — see the per-ecosystem sections below. As of this writing crates.io/npm/PyPI publishing is wired in the release workflow; the **.NET `Orieg.Expanse` NuGet package is wired but not yet landed** (nuget.org returns 404), and **Java/Maven Central (`io.github.orieg:expanse-java`) is wired in `release.yml` (`package-maven`) with bundled multi-arch native libraries**.

---

## 1. End-to-End Release Process (Step-by-Step)

The entire release process is automated via [`.github/workflows/release.yml`](../.github/workflows/release.yml) upon pushing a version tag.

The pipeline is **anchor-first** (#313): the **GitHub Release is the canonical anchor**. Once the gate and the core artifacts succeed it is created as a **draft**, its assets are read back and compared with what was built, and the `smoke` job uses the archives on Linux, macOS and Windows; only then does `promote` publish the draft. Every registry publish needs `promote` and runs afterwards, independently and re-runnably. A registry can therefore never carry a version the release page does not.

```mermaid
graph TD
    A[1. Synchronize Versions via scripts/bump_version.py] --> C[2. Commit & Create Git Tag 'vX.Y.Z']
    C --> D[3. Push Tag to GitHub: git push origin vX.Y.Z]
    D --> E[Phase 1: release-gate - full CI run on the commit + signed tag bound to it + version lockstep]

    E --> F[build-release-artifacts: multi-arch C ABI + .deb/.rpm]
    E --> G[build-npm: platform addons]
    F --> H[Phase 2: github-release - THE CANONICAL ANCHOR - draft, assets + SHA256SUMS, read back]
    H --> S[smoke: the archives used on Linux, macOS and Windows]
    S --> P[promote: Go module tag, then the draft is published, then PyPI is dispatched]

    P --> I[Phase 3: publish-crates - crates.io]
    P --> J[Phase 3: publish-npm - npm OIDC]
    P --> K[Phase 3: package-nuget - NuGet.org OIDC]
    P --> L[Phase 3: publish-pages - apt/rpm portal]
    P --> M[Phase 3: publish-pypi - python.yml dispatched by promote]
    P --> N[Phase 3: publish-homebrew - formula to orieg/homebrew-tap + Portfile]
    P --> Q[Phase 3: package-maven, publish-gem, publish-wasm]
    F --> N
    G --> J
```

**Release policies** (post-v0.4.0 incident, #313):
- **Single anchor**: no workflow publishes straight off a tag push; every channel `needs: promote` (which needs `smoke`, which needs `github-release`), and PyPI (`python.yml`) is **dispatched by `promote`** with the release tag (a `GITHUB_TOKEN`-created release emits no `release` event to other workflows, so an event trigger alone can never fire from the pipeline).
- **Forward-only versions**: once *any* registry publish succeeds, that version is spent — registries are immutable. Never re-push or move a tag; fix forward (`vX.Y.Z+1`).
- **Independent recovery**: a failed Phase-3 channel is re-run individually; the anchor and sibling channels are unaffected.
- **Draft first**: the GitHub Release is created as a draft. Its assets are downloaded again and compared with what was built, by name and by SHA-256 (`scripts/release_assets.py`), and only then is it published. Every registry job waits on that publish, so a missing or truncated upload stops the release with nothing public. The same script checks before upload that each build target produced exactly one archive; that check runs in the canary too.
- **Smoke before promote**: the `smoke` job unpacks the Linux, macOS and Windows archives on their own platforms, checks each against `SHA256SUMS`, compiles and runs C programs against the Unix archives and loads the Windows DLL, and checks the version each reports. The `promote` job, which publishes the draft, pushes the Go module tag and dispatches PyPI, `needs: smoke`, and every registry job `needs: promote`. Nothing irreversible runs before an archive has been used as a consumer would use it. The canary runs `smoke` in full.
- **Pre-releases publish nothing**: a tag `vX.Y.Z-rc.N`, cut from the commit whose manifests carry `X.Y.Z`, runs the gate, the builds, the attestations, the draft with its read-back, and the smoke job, and stops. The release stays a draft, marked pre-release; no registry job, no Go tag, no PyPI dispatch and no Pages deploy runs. A draft is not archived by Zenodo. `scripts/check_release_workflow.py` fails CI if a publishing job stops waiting for `promote` or loses its pre-release condition. Create the tag with `scripts/tag_release.py X.Y.Z-rc.N`; a pre-release needs no notes.
- **A release is a pushed, signed tag, and nothing else**: a manual run of `release.yml` is a canary and is refused unless `dry_run` is ticked (the three jobs in the protected `release` environment, crates.io, Maven Central and Homebrew, run on a pushed tag only: the environment refuses a branch, so on a canary they are skipped, and a canary can end green), because the signature, lockstep and on-main checks run on a tag push. The signature check refuses an expired or revoked key, a signed tag object placed under another name, and a tag that no longer points at the commit the run is building. Runs for one ref are serialised and never cancelled. On the remote, the `release-tags` ruleset (a repository setting, not a file here) refuses deleting, updating or force-pushing any `v*` or `bindings/go/v*` tag, with no bypass; creating one stays allowed. A pre-release tag is covered too, so an `-rc` tag cannot be removed afterwards.
- **Order inside `promote`**: the Go module tag is pushed first, without force, while the release is still a draft; that push is the step most likely to be refused (the job token cannot push a ref when a workflow file changed on `main` since the tagged commit). If it is, push the tag by hand (`git push origin <release commit>:refs/tags/bindings/go/vX.Y.Z`) and use "Re-run failed jobs".
- **Never "Re-run all jobs" on a published release**: the release job would rebuild the archives with different bytes and replace the public assets, while the registries, the tap formula and the apt/rpm metadata keep the old digests. The release job refuses to run once the tag's release is published; "Re-run failed jobs" is the way to retry a channel.
- **What "Re-run failed jobs" does per channel**: crates.io, npm, the wasm package, RubyGems and NuGet skip a version the registry already holds. Maven Central does too: `package-maven` first fetches the version's POM from repo1.maven.org (the URL `verify-registries` reads, past the CDN cache); HTTP 200 skips the deploy with a notice and still attaches the JAR to the release, 404 deploys, and any other answer fails the job rather than guess. A deploy accepted by Central but not yet synced to repo1 still reads as 404, so a re-run made in that window deploys again and Central refuses the duplicate; wait until the POM is served, then re-run.
- **An unset channel secret fails the release**: on a pushed stable tag, an unset `MAVEN_CENTRAL_TOKEN` fails `package-maven` and an unset `HOMEBREW_TAP_DEPLOY_KEY` fails `publish-homebrew` (after the formula and Portfile are attached to the release). Neither warns and exits 0 any more: nothing after the tap push checks the tap. A canary (`dry_run`) and a pre-release tag run neither job, so they neither need nor read either secret.
- **`verify-registries` reports every registry, whatever the registry jobs concluded**: it runs once `promote` has published the release, even when a registry job failed, and lists each registry as served or missing, the Homebrew tap included (it reads `version` from `Formula/expanse.rb` on the tap's main branch, past the CDN cache, and `verify-registries` waits for `publish-homebrew`). It is skipped on a canary and on a pre-release tag, which publish nothing. `scripts/check_release_workflow.py` holds its condition, its `needs` (every publishing job but `publish-pages`), the Maven probe and both secret failures to their exact form, and reports a registry publish command (`cargo publish`, `npm publish`, `gem push`, `dotnet nuget push`, `mvn … deploy`, `twine upload`, `maturin upload|publish`, `docker push`) in a `run:` body of any job outside `PUBLISH_JOBS`.
- **Tags stay the maintainer's**: the release tag is created and GPG-signed by the maintainer with `scripts/tag_release.py`, and the gate verifies the signature against `.github/release-signing-keys.asc`. Tagging automatically on the merge of the release pull request (item 0 of [#1372](https://github.com/orieg/expanse/issues/1372)) is not built: of its options, a bot-signed tag or an unsigned annotated tag with build provenance, neither is adopted, and tags stay maintainer-signed.
- **Scorecard `PinnedDependenciesID` and `TokenPermissionsID`** ([#1458](https://github.com/orieg/expanse/issues/1458)): pip installs of tools and test dependencies use `--require-hashes` against `.github/requirements/*.txt` (compiled with `pip-compile --generate-hashes`); the repository's own `pip install --no-deps --no-build-isolation .` builds with the hashed `maturin` from that file instead of fetching one. Every workflow states a top-level `permissions:` and a write scope exists only where `TOP_LEVEL_WRITES` or `JOB_WRITES` in `scripts/check_release_workflow.py` lists it; both rules run in the `lint` job with `--self-test` cases. Accepted, not fixed:
  - `npm install -g npm@12.2.0` and `npm install -g wasm-pack@0.15.0` (`release.yml`, `nightly.yml`): exact versions are enforced by the same script, but a global npm install has no lockfile with integrity hashes, and the `wasm-pack` package downloads its binary in a post-install step that a lockfile does not cover. The npm self-upgrade is needed for OIDC provenance.
  - `pip install .` in the bench host venv (`bench_baremetal.yml`): the persistent venv on the bench host holds no hashed requirements to build against.
  - Rust toolchains installed by `dtolnay/rust-toolchain` and OS packages from `apt-get`, `brew` and `choco`: toolchains are pinned by exact version (`RELEASE_TOOLCHAIN`), and OS package managers offer no content hash a workflow can pin.
- **A draft published by hand**: publishing a stable draft from the web interface triggers the PyPI publish (`python.yml` runs on `release: published`) and nothing else. A pre-release published by hand is not sent to PyPI.
- **Pinned inputs**: every action in `release.yml` and `python.yml` is referenced by commit, and their jobs build with the exact compiler version in `env.RELEASE_TOOLCHAIN`, raised only by a pull request that runs the canary. Every checkout sets `persist-credentials: false`, except the one in `promote`, which pushes the Go module tag. The npm CLI and `wasm-pack` the release installs are exact versions (`npm@12.2.0`, `wasm-pack@0.15.0`: the versions the canary ran, when `npm@latest` resolved to 12.2.0), and every `cargo build` and `cargo publish` in `release.yml` is `--locked`. The rest of what used to float is pinned to what the last passing runs resolved it to: runner images (`ubuntu-26.04`, `macos-26`, `windows-2025-vs2026`; the Linux glibc libraries are held to a glibc 2.39 ceiling, `docs/CI.md` §12.5), Node `22.23.3`, .NET `8.0.425`, Ruby `3.3.12` and Python `3.11.17` in `release.yml`, read from the logs of canary run 40250368548 (Java `22.0.2` and `verify-registries`' Python are derived: no canary runs those jobs, so no log prints them); in `python.yml`, the images, the per-OS interpreter patch releases (3.10.22 and 3.12.15 on Linux, 3.10.11 and 3.12.10 on macOS and Windows) and maturin `v1.15.0`, read from release dispatch run 40257579245. maturin is passed to `maturin-action` as `maturin-version`, so the wheels no longer take the newest release in `pyproject.toml`'s `maturin>=1.5,<2.0`; it must equal the `maturin==` pin in `.github/requirements/python-bindings.in`. The release installs no tool with `cargo install` (`cargo-cyclonedx` is a checksum-verified binary, `scripts/install_cyclonedx.sh`); one added later must carry `--locked` and an exact version. The manylinux container images `maturin-action` pulls by its own `:latest` tag are not pinned. Each job with a write permission or the `release` environment starts with `step-security/harden-runner` in audit mode, which records the job's outbound connections and blocks none; an egress allow-list is not enforced. `scripts/check_release_workflow.py` fails CI, in either file, on a tag-pinned action, a checkout that keeps the token, a toolchain channel, a `*-latest` or unreadable runner image (matrix rows included), a setup-action version that is not an exact X.Y.Z, a `cargo install` without `--locked` and an exact version, a missing or inexact `maturin-version`, or a write job without the hardening step.
- **Canary first**: run the release workflow via `workflow_dispatch` (`dry_run: true`) to exercise the gate, builds, packaging, and page generation with every outward publish skipped — before pushing a real tag.

### Release Steps:
1. **Multi-Ecosystem Version Bump**:
   - Run `python3 scripts/bump_version.py <NEW_VERSION>` to synchronize every version pin (`Cargo.toml`, `pyproject.toml`, `package.json`, `.csproj`, `pom.xml`, `build.gradle`, and the version strings embedded in READMEs and `CITATION.cff`) and regenerate `Cargo.lock`. The tool prints the count it checked; a number repeated here would be a second place to drift, and it already had — this line said 10 and §12 said 16 while the tool checked 26.
   - Verify lockstep sync: `python3 scripts/bump_version.py --check`.
2. **Release Notes** (no CHANGELOG file is maintained):
   - Write the curated notes (added, changed, fixed, breaking, deferred) in the body of the `chore(release): X.Y.Z` pull request, between the lines `<!-- release-notes:begin -->` and `<!-- release-notes:end -->`. The rest of the body (the bump mechanics, the commit range, the file set) stays outside them. Each marker appears exactly once, in that order, so a body that quotes a marker in prose must put it in backticks and not on a line of its own.
   - Only the marked section is published. `scripts/tag_release.py --notes-from-pr <number>` makes it the message of the signed tag (CRLF line endings are normalised and HTML comments inside the section are dropped); `--notes-file <file>` takes the file as written. `release.yml` reads the message back with `scripts/release_notes.py` and puts it at the top of the release body. A pushed tag cannot be moved, so the tagger checks when it creates the tag: a body without both markers, with a marker repeated or out of order, or with an empty section is refused, and so is any notes text (from either source) that names release tooling: `bump_version`, `tag_release`, `release_ci_gate`, `release_notes.py`, `--notes-from-pr` or `--notes-file`. Ordinary words (lockstep, `CITATION.cff`) are not refused. The notes are read and checked in `release-gate`, beside the signature check, and handed to the release job as the `curated-notes` artifact, so a stable tag without notes fails before anything is built; a pre-release tag may have none, and none is checked.
   - Below them, the GitHub Release lists merged PR titles, grouped by the label categories in [`.github/release.yml`](../.github/release.yml). Conventional-commit PR titles keep that list readable; label PRs (`enhancement`, `bug`, `performance`, `documentation`, `ci`, …) for correct grouping.
3. **Merge, then tag**:
   - Merge the `chore(release): X.Y.Z` pull request.
   - Create the signed tag with `scripts/tag_release.py`, which refuses a commit that is not on `main`, a version the manifests at that commit do not carry, a tag that already exists, and a commit with no successful full CI run:
     ```bash
     python3 scripts/tag_release.py X.Y.Z --notes-from-pr <release PR number>
     git push origin refs/tags/vX.Y.Z
     ```
   - The script tags `origin/main`'s head by default, never the working copy's `HEAD`; pass `--commit <sha>` when `main` has moved past the release commit. It signs with the maintainer's key (`git tag -s`), reads the tag back, and prints the push command without running it.
   - Push that one ref. `git push --tags` pushes every local tag, stale ones included.
   - The release gate verifies the tag's signature against [`.github/release-signing-keys.asc`](../.github/release-signing-keys.asc) and nothing else (`scripts/verify_tag_signature.py`): an unsigned tag, a lightweight tag, or one signed by a key that file does not hold stops the release before anything is built. Each refusal names its cause (an unsigned tag, an unknown key with its ID, an expired or revoked key, a missing `gpg`) and the next step; since a `v*` tag cannot be replaced, that step is the next version for any fault in the tag itself. To rotate or add a release key, commit its public half to that file in a pull request before tagging with it. The key committed today (fingerprint `67629DD21169B8A56DB92E521E928D96DF0CE650`) expires on 2030-08-27; a tag signed after that date is refused until the extended key is committed.
4. **Automated Pipeline Execution**:
   - GitHub Actions executes `.github/workflows/release.yml`: the gate requires a full `ci.yml` run on the tagged commit — one whose `fast-lane` job succeeded, since a push to `main` that lands an already-verified tree runs the fast lane only (`docs/CI.md` §3) — and when none exists it dispatches `ci.yml` on the tag and waits for it (`scripts/release_ci_gate.py`, which retries a read that fails with a transient server error, lists jobs 30 to a page, never repeats the dispatch, and still fails closed once its retries are spent); core artifacts then build, the **GitHub Release is created as a draft** (the anchor) and its assets are read back, the `smoke` job uses the archives, and `promote` pushes the Go module tag, publishes the draft and dispatches `python.yml` for PyPI; only then do crates.io, npm, the wasm package, RubyGems, NuGet.org, Maven Central, the Homebrew tap and the Pages repos publish — each independently re-runnable — and `verify-registries` checks that each one serves the version.

---

## 2. Distribution Channels & Package Formats

### 2.1 Rust Crates (crates.io)
- **Crates Published**:
  - [`expanse-trie`](https://crates.io/crates/expanse-trie): Core `#![no_std]` trie engine (`ExpanseSet`, `ExpanseMap`, `ExpanseStrMap`, `ExpanseBytesMap`, `SyncExpanseSet`, `SyncExpanseMap`).
  - [`expanse-capi`](https://crates.io/crates/expanse-capi): C ABI export (`libexpanse.so`, `expanse.dll`, `libexpanse.dylib`, `libexpanse.a`).
- **Trusted Publishing (OIDC)**:
  - `publish-crates` exchanges its GitHub OIDC token (`id-token: write`) for a short-lived crates.io token through `rust-lang/crates-io-auth-action`, and the action revokes that token when the job ends. No crates.io API token is stored in repository or environment secrets.
  - Requires each crate's **Settings** -> **Trusted Publishing** on crates.io to list repository `orieg/expanse` and workflow `release.yml`; an environment, if one is set there, must be `release`, the environment `publish-crates` runs in.

---

### 2.2 Linux Debian / Ubuntu (`.deb`) & Official APT Repository

Expanse maintains an automated, official Debian/Ubuntu APT repository hosted on GitHub Pages:

#### Quick APT Setup (Debian / Ubuntu / Raspberry Pi OS / RISC-V Linux):
```bash
# 1. Install the repository signing key and add the source
curl -fsSL https://orieg.github.io/expanse/apt/expanse-archive-keyring.gpg | sudo tee /usr/share/keyrings/expanse-archive-keyring.gpg >/dev/null
echo "deb [signed-by=/usr/share/keyrings/expanse-archive-keyring.gpg] https://orieg.github.io/expanse/apt/ stable main" | sudo tee /etc/apt/sources.list.d/expanse.list

# 2. Update and install
sudo apt-get update
sudo apt-get install -y libexpanse1 libexpanse-dev libjudy-compat
```

- **Architectures Supported in APT Repo**:
  - `amd64` (baseline `x86-64-v1`, plus the `glibc-hwcaps` `v2`/`v3`/`v4` variants, built by `scripts/build_hwcaps.sh` in the release job and validated by `scripts/test_hwcaps.sh` — #762)
  - Every Expanse function in the `amd64` library, baseline and `glibc-hwcaps` variants alike, starts on a 64-byte boundary.
    - The release job builds with `-C llvm-args=-align-all-functions=6`, through `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS`, and passes it to `scripts/build_hwcaps.sh` as `EXPANSE_HWCAPS_EXTRA_RUSTFLAGS`. `scripts/check_function_alignment.py` fails the job if a function is off a boundary.
    - Without it, the speed of the stress-ng 1 Ki find depended on where the hot code fell in its 64-byte lines (#1684; `docs/benchmarks/stressng_comparison/README.md`, "Diagnostic: layout-only builds").
    - A packager building the x86_64 Linux library from source gets the same layout by passing the same flag.
  - The `amd64` library, baseline and `glibc-hwcaps` variants alike, is linked with `crates/expanse-capi/hot_layout.ld`, which holds fifteen functions of the `JudyL` get, insert and delete paths at fixed offsets within 4 KiB pages.
    - The release job sets `EXPANSE_LINK_HOT_LAYOUT=1` for that target and fails if a library lacks the `.text.expanse_hot` section or places `JudyLGet` or `JudyLIns` off its offset.
    - Its measurements were taken on the baseline build with the alignment above (`docs/benchmarks/stressng_comparison/README.md`, "Third record's outcome on the reference host" and "on the second host"). The `glibc-hwcaps` variants carry the same script and were not measured separately.
    - A packager building from source gets it by setting the same variable; it needs GNU ld or LLD.
  - `arm64` (AArch64 Apple Silicon Linux, Graviton, Raspberry Pi 4/5)
  - `riscv64` (RV64GC embedded and server systems)

- **Packages Available**:
  - `libexpanse1`: Runtime shared libraries (`libexpanse.so.1.0.0`, plus `glibc-hwcaps/x86-64-v{2,3,4}/` on `amd64` — the release job populates `dist/lib/glibc-hwcaps/` before packaging, and the packagers stage it — #762).
  - `libexpanse-dev`: Development headers (`expanse.h`, `Judy.h`), static library (`libexpanse.a`), the dev links `libexpanse.so`, `libJudy.so` and `libJudy.a` (so an unmodified `-lJudy` build links `libexpanse.so.1`), pkg-config, and Section 3 man pages (`expanse(3)`, `expanse_set(3)`, etc.). Conflicts with `libjudy-dev`. Names and SONAME: [COMPAT.md](COMPAT.md#library-names-and-soname).
  - `libjudy-compat`: Drop-in replacement creating system-wide `/usr/lib/.../libJudy.so.1` symlinks to Expanse, pkg-config, and Judy compatibility man pages (`Judy(3)`, `Judy1(3)`, `JudyL(3)`, etc.).

---

### 2.3 Enterprise Linux Official RPM Repository (RHEL / CentOS / Fedora / Rocky / Amazon Linux)

Expanse maintains an automated, official RPM repository hosted on GitHub Pages:

#### Quick RPM / DNF Setup:
```bash
# 1. Add repository configuration
sudo dnf config-manager --add-repo https://orieg.github.io/expanse/rpm/expanse.repo

# Or manually download repo file for older YUM / Amazon Linux:
# sudo curl -sS -o /etc/yum.repos.d/expanse.repo https://orieg.github.io/expanse/rpm/expanse.repo

# 2. Update and install
sudo dnf install -y libexpanse libexpanse-devel libjudy-compat
```

- **Architectures Supported in RPM Repo**:
  - `x86_64` (`x86-64-v1`, `v2`, `v3`, `v4` with `glibc-hwcaps`)
  - `aarch64` (AWS Graviton, ARM64 servers)
  - `riscv64` (RV64GC embedded and server systems)

- **Packages Available**:
  - `libexpanse`: Runtime shared library (`/usr/lib64/libexpanse.so.1` with `glibc-hwcaps/` variants).
  - `libexpanse-devel`: Development headers (`/usr/include/expanse.h`, `Judy.h`), static library (`libexpanse.a`), the dev links `libexpanse.so`, `libJudy.so` and `libJudy.a`, pkg-config, and Section 3 man pages (`expanse(3)`, `expanse_map(3)`, etc.). Conflicts with `Judy-devel`.
  - `libjudy-compat`: Drop-in replacement creating system-wide `/usr/lib64/libJudy.so.1` symlinks to Expanse, pkg-config, and Judy compatibility man pages (`Judy(3)`, `Judy1(3)`, `JudyL(3)`, etc.).
- **Repository Verification**: The repository metadata (`repodata/repomd.xml`) is cryptographically signed with GPG (`repodata/repomd.xml.asc`) and pins every package's SHA-256 hash. `expanse.repo` enables `repo_gpgcheck=1` with public key `https://orieg.github.io/expanse/rpm/RPM-GPG-KEY-expanse`.

#### 2.3.1 Package Repository Signing Key Maintenance

The APT and RPM repositories are signed on every deploy using a dedicated OpenPGP signing key held in the `package-signing` GitHub Environment (`REPO_SIGNING_KEY`, passphrase-protected, and `REPO_SIGNING_PASSPHRASE`). The signing job in `.github/workflows/pages.yml` executes only on `main`, restricts egress to GitHub, and exports the public keys dynamically:
- APT binary keyring: `https://orieg.github.io/expanse/apt/expanse-archive-keyring.gpg`
- RPM armored public key: `https://orieg.github.io/expanse/rpm/RPM-GPG-KEY-expanse`

##### Key Inspection:
```bash
curl -fsSL https://orieg.github.io/expanse/apt/expanse-archive-keyring.gpg | gpg --show-keys
```

The key is RSA 4096, sign-only, with no subkey, and its uid carries the comment `(expanse packages)`. `scripts/release_secrets.sh package-signing` finds it by that comment, and generates it when the keyring holds none.

##### Extending Expiry:
1. On the maintainer's offline master key: `gpg --quick-set-expire <fingerprint> <new-expiry>`
2. Upload the key again with `scripts/release_secrets.sh package-signing`. It exports the key, checks in an empty keyring that it signs with the passphrase entered, and only then sets `REPO_SIGNING_KEY` and `REPO_SIGNING_PASSPHRASE` in the `package-signing` environment.
3. Re-run `pages.yml` (`gh workflow run pages.yml --ref main`) to republish the public keyring and sign metadata with the new expiry.
4. Verify using `curl -fsSL https://orieg.github.io/expanse/apt/expanse-archive-keyring.gpg | gpg --show-keys`.

---

### 2.4 Windows Distribution (`expanse.dll` / `expanse.lib`)
Expanse delivers first-class Windows MSVC binaries built with 64-bit calling conventions:

1. **GitHub Releases Windows ZIP Bundle**:
   - `expanse-vX.Y.Z-x86_64-pc-windows-msvc.zip` containing:
     - `bin/expanse.dll` (dynamic library)
     - `lib/expanse.lib` (MSVC import library)
     - `include/expanse.h` & `include/Judy.h` (C headers)
     - `README.txt` (MSVC build and linking instructions)
2. **Microsoft vcpkg**:
   - Port files in `extra/vcpkg/` (`vcpkg.json`, `portfile.cmake`) enable direct integration via `vcpkg install expanse` or overlay ports.
3. **NuGet Native Package**:
   - Specification in `extra/nuget/` (`expanse.nuspec`, `expanse.targets`) packages the DLL, import lib, and auto-linking MSBuild properties for Visual Studio C++ projects.

---

### 2.5 Pkg-Config & Build System Integration
Templates in `extra/pkgconfig/`:
- `expanse.pc.in` (`pkg-config --cflags --libs expanse`)
- `judy.pc.in` (`pkg-config --cflags --libs judy`)

---

### 2.6 Multi-Platform GitHub Release Archives, SBOM & Signed Provenance
Every GitHub release bundles precompiled native archives and supply-chain attestations:
- `expanse-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz` (glibc + hwcaps)
- `expanse-vX.Y.Z-x86_64-unknown-linux-musl.tar.gz` (static Alpine Linux)
- `expanse-vX.Y.Z-aarch64-apple-darwin.tar.gz` (Apple Silicon macOS)
- `expanse-vX.Y.Z-x86_64-apple-darwin.tar.gz` (Intel macOS)
- `expanse-vX.Y.Z-x86_64-pc-windows-msvc.zip` (Windows MSVC)
- `.deb` packages for Debian/Ubuntu
- `expanse.rb` and `Portfile` — the rendered Homebrew formula and MacPorts Portfile for that release (§2.15)
- `SHA256SUMS` cryptographic checksum manifest
- `expanse.cdx.json` & `expanse-trie.cdx.json` — CycloneDX v1.5 JSON Software Bill of Materials (SBOM) for the C ABI and core engine
- `expanse.intoto.jsonl` — Sigstore in-toto SLSA build provenance attestation bundle

#### Verifying Release Integrity and Build Provenance
Releases are signed with cryptographic build provenance and SBOM attestations using GitHub Actions and Sigstore:

```bash
# 1. Verify SHA-256 checksums
sha256sum --check --ignore-missing SHA256SUMS

# 2. Cryptographically verify build provenance online via GitHub CLI and Sigstore
gh attestation verify expanse-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz \
  --repo orieg/expanse \
  --signer-workflow orieg/expanse/.github/workflows/release.yml

# 3. Cryptographically verify build provenance offline using the attached bundle
gh attestation verify expanse-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz \
  --bundle expanse.intoto.jsonl
```

### 2.7 Python Wheels (`pip install expanse-trie`) & PyPI Distribution
Expanse is distributed on PyPI as `expanse-trie` with binary `abi3` wheels (`cp310-abi3`, so Python 3.10 and newer) across Linux (`x86_64`, `aarch64`), macOS (`arm64`, `x86_64`), and Windows (`x86_64`).

- **Package Configuration**: `pyproject.toml` using `maturin` backend (`bindings/python`).
- **Python Crate**: `crates/expanse-py` exporting `expanse_trie._expanse`.
- **Type Stubs**: PEP 561 typed (`bindings/python/expanse_trie/py.typed` and `__init__.pyi`).
- **CI / Distribution Workflow**: [`.github/workflows/python.yml`](../.github/workflows/python.yml) builds wheels, runs the `pytest` test suite, and publishes to PyPI with trusted publishing (OIDC).
- **Full Guide**: See [docs/bindings/python.md](bindings/python.md).

### 2.8 Java & Scala Distribution (`io.github.orieg:expanse-java`) & Maven Central
Expanse is distributed on Maven Central as `io.github.orieg:expanse-java` with bundled multi-arch native libraries loaded via Project Panama Foreign Function & Memory (FFM) API.

- **Automated Pipeline**: The `package-maven` job in `.github/workflows/release.yml` downloads precompiled native libraries for all 5 target classifiers, stages them into `bindings/java/src/main/resources/native/{classifier}/`, packages a self-contained multi-arch JAR (with sources and javadoc), publishes to Maven Central via Sonatype Central Publishing (`central-publishing-maven-plugin`), and attaches the JAR to the GitHub Release.
- **Package Configuration**: `bindings/java/pom.xml` and `bindings/java/build.gradle`.
- **JDK Baseline**: Java 22+ baseline (finalized Project Panama FFM - JEP 454). Java 21 LTS supported for source builds with `--enable-preview`.
- **Native Loader**: `io.github.orieg.expanse.internal.NativeLoader` extracts and loads precompiled native libraries across Linux (`x86_64`, `aarch64`), macOS (`aarch64`, `x86_64`), and Windows (`x86_64`).
- **Registry Verification**: the `verify-registries` release job runs `scripts/verify_release_registries.py`, which fetches the version's POM from repo1.maven.org (the URL a pinned build resolves) with the group's `maven-metadata.xml` as fallback, both past the CDN cache, and gives Central extra retry attempts beyond the shared budget because its sync is the slowest of the registries.
- **Full Guide**: See [docs/bindings/java.md](bindings/java.md).

#### 2.8.1 Maven Central Signing Key Maintenance

Artifacts published to Maven Central (`io.github.orieg:expanse-java`) are signed using OpenPGP key `995C1FA9F413909685F3E91E7509E2D8A6A63BDE` (RSA 3072, created 2026-09-03, expires 2028-09-02).

- **Secrets Scoping**: The private key and passphrase are held exclusively in the `release` GitHub Environment (`MAVEN_GPG_PRIVATE_KEY` and `MAVEN_GPG_PASSPHRASE`), readable only by jobs bound to that environment on `main` or a `v*.*.*` tag ([ARCHITECTURE.md §11.3](ARCHITECTURE.md#113-environment-matrix--secret-scoping)).
- **Key Inspection**:
  ```bash
  gpg --keyserver keys.openpgp.org --recv-keys 995C1FA9F413909685F3E91E7509E2D8A6A63BDE
  gpg --list-keys 995C1FA9F413909685F3E91E7509E2D8A6A63BDE
  ```

##### Routine Key Extension (Before 2028-09-02):
1. **Extend Expiration Date**:
   On the maintainer's primary GPG keyring containing the master key:
   ```bash
   gpg --quick-set-expire 995C1FA9F413909685F3E91E7509E2D8A6A63BDE 4y
   ```
2. **Update Environment Secret**:
   Export the extended private key and update the `release` environment secrets. The script checks in an empty keyring that the key signs with the passphrase entered before it sets `MAVEN_GPG_PRIVATE_KEY` and `MAVEN_GPG_PASSPHRASE`:
   ```bash
   scripts/release_secrets.sh maven-key
   ```
3. **Republish Public Key to Keyservers**:
   Maven Central validation requires the public key to resolve on public keyservers:
   ```bash
   gpg --keyserver keys.openpgp.org --send-keys 995C1FA9F413909685F3E91E7509E2D8A6A63BDE
   gpg --keyserver keyserver.ubuntu.com --send-keys 995C1FA9F413909685F3E91E7509E2D8A6A63BDE
   ```

##### Key Replacement (if Lost or Compromised):
If replacing the key:
1. Generate a new RSA 3072+ key.
2. Publish public key to `keys.openpgp.org` and `keyserver.ubuntu.com`.
3. Update `MAVEN_GPG_PRIVATE_KEY` and `MAVEN_GPG_PASSPHRASE` in the `release` environment.
4. Announce the new signer fingerprint in the release notes.

---

### 2.9 Node.js / JavaScript Distribution (`@orieg/expanse`) via npm Registry
Expanse is distributed on the npm registry as [`@orieg/expanse`](https://www.npmjs.com/package/@orieg/expanse) featuring high-performance native N-API binary bindings built via `napi-rs` (`crates/expanse-node/`).

- **Package Configuration**: `crates/expanse-node/package.json` and `crates/expanse-node/Cargo.toml`.
- **Native OIDC Trusted Publishing**:
  - Eliminates long-lived, static npm automation tokens by leveraging native OpenID Connect (OIDC) identity federation between GitHub Actions and npmjs.com.
  - Configured in `.github/workflows/release.yml` with `permissions: id-token: write, contents: read`.
  - Configured on npmjs.com under **@orieg/expanse** -> **Settings** -> **Publishing Access** -> **Trusted Publishing** bound to repository `orieg/expanse`, workflow `release.yml`, and environment/tag rules.
- **Sigstore Build Provenance (`--provenance`)**:
  - Published using `npm publish --access public --provenance`.
  - Automatically generates cryptographic build attestations backed by Sigstore, linking the published tarball to the exact GitHub Actions runner, workflow run, and commit SHA.
  - Users can verify package authenticity directly on npmjs.com via the verified provenance badge.
- **Multi-Runtime Installation**:
  ```bash
  # npm
  npm install @orieg/expanse

  # pnpm
  pnpm add @orieg/expanse

  # yarn
  yarn add @orieg/expanse

  # Bun
  bun add @orieg/expanse

  # Deno
  deno add npm:@orieg/expanse
  ```
- **Quick Usage Snippet (Node.js / Bun / Deno)**:
  ```javascript
  import { ExpanseSet, ExpanseMap, ExpanseBlobMap, SyncExpanseMap } from '@orieg/expanse';

  // 1. Dynamic sparse 64-bit integer set (Judy1)
  const set = new ExpanseSet([10n, 20n, 50n, 100n]);
  console.log(set.has(20n));             // true
  console.log(set.next(25n));            // 50n
  console.log(set.countRange(10n, 50n)); // 3n

  // 2. High-performance word map (JudyL)
  const map = new ExpanseMap();
  map.set(42n, 1000n);
  console.log(map.get(42n));             // 1000n

  // 3. Off-heap polymorphic blob map (inline packing + slab arena)
  const blobMap = new ExpanseBlobMap();
  blobMap.set(1n, Buffer.from("expanse payload"), 0x01);
  const entry = blobMap.getWithMeta(1n);
  console.log(entry.isInline);           // true (0 heap allocations)

  // 4. Optimistic OCC concurrent map for worker threads
  const syncMap = new SyncExpanseMap();
  syncMap.set(100n, 5000n);
  console.log(syncMap.get(100n));        // 5000n
  ```
- **Full Guide**: See [crates/expanse-node/README.md](../crates/expanse-node/README.md).

---

#### WebAssembly: `@orieg/expanse-wasm`

The wasm-bindgen surface (`crates/expanse-wasm`) is published to npm as [`@orieg/expanse-wasm`](https://www.npmjs.com/package/@orieg/expanse-wasm) for browser/edge runtimes (Cloudflare Workers, Deno Deploy, and similar):

```bash
npm i @orieg/expanse-wasm
```

The `publish-wasm` release job (Phase 3, anchor-first per #313) builds with `wasm-pack build --release --target web --scope orieg` and publishes the generated `pkg/` via npm OIDC trusted publishing, idempotent on already-published versions.

---

### 2.10 .NET / C# Distribution (`Orieg.Expanse`) via NuGet.org
> **Wired but not yet landed.** The `release.yml` NuGet push step exists (OIDC trusted publishing, below), but `Orieg.Expanse` does not yet resolve on nuget.org (404 / `totalHits:0`). Build from `bindings/dotnet` locally until first publish.

Expanse is *intended* to be distributed on [NuGet.org](https://www.nuget.org) as [`Orieg.Expanse`](https://www.nuget.org/packages/Orieg.Expanse), providing zero-GC off-heap collections and P/Invoke bindings wrapping `libexpanse` for .NET 8.0 and .NET 9.0+.

- **Package Configuration**: `bindings/dotnet/src/Expanse.NET/Expanse.NET.csproj`.
- **OIDC Trusted Publishing on NuGet.org**:
  - NuGet.org supports secretless OpenID Connect (OIDC) authentication via **Trusted Signing & Publishing Policies**.
  - **Policy Configuration**:
    - **Policy Name**: `expanse-nuget-ci` (Active)
    - **Package Owner**: `orieg`
    - **Scopes**: Push new packages and package versions
    - **Glob Patterns & Packages**: `*` (or `Orieg.*`)
    - **Publisher**: GitHubActions (Repository Owner: `orieg`, Repository: `expanse`, Workflow: `release.yml`)
  - **Workflow Authentication**:
    - Executed in `.github/workflows/release.yml` with `permissions: id-token: write, contents: read`.
    - Authenticates via the official `NuGet/login@v1` action:
      ```yaml
      - name: NuGet login
        uses: NuGet/login@v1
        id: nuget-login
        with:
          user: orieg
      - name: Publish to NuGet.org
        env:
          NUGET_API_KEY: ${{ steps.nuget-login.outputs.NUGET_API_KEY || secrets.NUGET_API_KEY }}
        if: env.NUGET_API_KEY != ''
        run: |
          dotnet nuget push dist/nuget/*.nupkg --api-key "$NUGET_API_KEY" --source https://api.nuget.org/v3/index.json --skip-duplicate || true
      ```
    - Supports fallback authentication via GitHub repository secret `NUGET_API_KEY` when OIDC token is absent.
- **Automated Packaging Pipeline in `release.yml`**:
  - `dotnet pack bindings/dotnet/src/Expanse.NET/Expanse.NET.csproj -c Release -o dist/nuget` generates both the `.nupkg` binary package and `.snupkg` symbol package for SourceLink step-through debugging.
  - Automatically pushes to `https://api.nuget.org/v3/index.json`.
- **Installation**:
  ```bash
  # .NET CLI
  dotnet add package Orieg.Expanse

  # PackageReference (csproj)
  <PackageReference Include="Orieg.Expanse" Version="0.20.0" />
  ```
- **Quick Usage Snippet (C#)**:
  ```csharp
  using System;
  using Expanse;

  // 1. Dynamic sparse 64-bit integer set (Judy1)
  using var set = new ExpanseSet();
  set.Add(10);
  set.Add(20);
  set.Add(50);
  set.Add(100);
  Console.WriteLine(set.Contains(20));     // True
  Console.WriteLine(set.Rank(50));         // O(depth) rank

  // 2. Off-heap key-value map (JudyL)
  using var map = new ExpanseMap();
  map[42] = 1000;
  if (map.TryGet(42, out ulong val))
  {
      Console.WriteLine($"Key 42 -> {val}");
  }

  // 3. String trie (JudySL) and Binary key map (JudyHS)
  using var strMap = new ExpanseStrMap();
  strMap["metrics.cpu"] = 95;

  // 4. Large-value off-heap blob map with zero-copy views
  using var blobMap = new ExpanseBlobMap();
  blobMap.Insert(1, "payload data"u8, 0x01);

  // 5. Optimistic OCC concurrent map
  using var syncMap = new ExpanseSyncMap();
  syncMap.Insert(100, 500);
  ```
- **Full Guide**: See [bindings/dotnet/README.md](../bindings/dotnet/README.md).

---

### 2.11 PHP (Packagist & PIE Zend Extension)
Expanse provides a unified dual-driver distribution for PHP 8.1–8.5+:
- **Composer / Packagist (library)**: [`orieg/expanse`](https://packagist.org/packages/orieg/expanse) — pure-PHP userland package, subsplit from `bindings/php` to [`github.com/orieg/expanse-php-library`](https://github.com/orieg/expanse-php-library).
- **PIE (extension)**: `pie install orieg/expanse-extension` — native Zend extension compiled locally from Rust (`ext-php-rs`), subsplit from `crates/expanse-php` to [`github.com/orieg/php-expanse`](https://github.com/orieg/php-expanse). Follows the MongoDB two-package convention (library = bare name, extension = `-extension`).
- **Release path**: both packages are published by the `subsplit.yml` mirror workflow on a `v*` tag — **not** by the release DAG in `release.yml`, which contains no PHP step. Packagist ingests from the mirror repositories by webhook, so a green subsplit run means the mirrors were updated, not that Packagist serves the new version. Verify both package pages after a release ([#498](https://github.com/orieg/expanse/issues/498)).
- **Zero-Install FFI Fallback**: Automatically activates `\FFI` downcalls into `libexpanse` when native extension compilation is unavailable.
- **Quickstart**:
  ```bash
  composer require orieg/expanse
  ```
  ```php
  use Expanse\Set;
  use Expanse\Map;

  $set = new Set();
  $set->add(42);

  $map = new Map();
  $map->set(42, 1000);
  ```
- **Full Guide**: See [docs/bindings/php.md](bindings/php.md).

---

### 2.12 Ruby Gem (`gem install expanse`)
Expanse is distributed for Ruby 3.0+ as the `expanse` gem under `bindings/ruby`:
- **Package Configuration**: `bindings/ruby/expanse.gemspec` and `bindings/ruby/Rakefile`.
- **FFI Integration**: Uses Ruby's standard library `Fiddle` to load `libexpanse` dynamically across Linux, macOS, and Windows with zero compilation dependencies.
- **Quickstart**:
  ```bash
  gem install expanse
  ```
  ```ruby
  require "expanse"

  set = Expanse::Set.new
  set.add(42)

  map = Expanse::Map.new
  map[42] = 1000
  ```
- **Publishing**: the `publish-gem` release job (Phase 3, anchor-first per #313) pushes to rubygems.org via **OIDC trusted publishing** (`rubygems/configure-rubygems-credentials`), idempotent on already-published versions. The gem is pure Ruby — at runtime it needs `libexpanse` from the apt/rpm repositories, a GitHub Release archive, or a system install.
- **Full Guide**: See [docs/bindings/ruby.md](bindings/ruby.md).

---

### 2.13 Go Module (`github.com/orieg/expanse/bindings/go`)

The Go binding is consumed directly from the monorepo as a **nested Go module**:

```bash
go get github.com/orieg/expanse/bindings/go@v0.20.0
```

Pinned versions resolve via **`bindings/go/vX.Y.Z` tags** (Go's subdirectory-module convention), pushed automatically by the `promote` job on every stable release tag. The nightly `go-tag-drift` job (`scripts/check_go_tags.py`) fails when a release tag has no Go tag, or the two point at different commits; if it does, push the missing tag by hand: `git push origin <release commit>:refs/tags/bindings/go/vX.Y.Z`.

The module supports two interchangeable build configurations:
- **CGO Mode** (`CGO_ENABLED=1` default): Links `libexpanse.a` statically or `libexpanse.so` dynamically via standard CGO.
- **PureGo Mode** (`CGO_ENABLED=0` or `-tags expanse_purego`): 100% CGO-free build powered by `purego` over the shared `libexpanse.{so,dylib,dll}`. Discovers the native library via `EXPANSE_LIBRARY`, standard system loader paths, or embedded caching. Enables static cross-compiled binaries and distroless/scratch container images.

See `bindings/go/README.md` for details.

---

### 2.14 Multi-Ecosystem Version Synchronization (`scripts/bump_version.py`)
Expanse maintains packaging manifests across several ecosystems (Cargo/Rust, C/C++ headers/CMake, Python/PyPI, Node.js/npm, .NET/NuGet, Java/Maven/Gradle, PHP/Composer/PIE, and Ruby/Gems) spanning the manifest set `scripts/bump_version.py` enumerates — it is the single source of truth for which files carry a version, and `--check` reports how many it verified. Publication status differs per registry (see the per-ecosystem sections: crates.io / npm (+wasm) / PyPI / NuGet / RubyGems / Maven Central wired into the anchor-first release DAG; PHP/Packagist published out-of-band by the `subsplit.yml` mirror workflow, whose success confirms the mirrors were pushed but not that Packagist ingested the version ([#498](https://github.com/orieg/expanse/issues/498)); Go pinned via nested-module tags). To guarantee version lockstep without manual error, the repository includes `scripts/bump_version.py`.

#### Synchronized Manifests:
| Manifest File | Section / Key | Description |
|---|---|---|
| `Cargo.toml` | `[workspace.package] version` | Root workspace package metadata |
| `crates/expanse/Cargo.toml` | `[package] version` | Core `expanse-trie` Rust crate |
| `crates/expanse-capi/Cargo.toml` | `[package] version`, `expanse-trie` dep | C ABI `expanse-capi` crate |
| `crates/expanse-py/Cargo.toml` | `[package] version`, `expanse-trie` dep | PyO3 Python native binding crate |
| `crates/expanse-node/Cargo.toml` | `[package] version`, `expanse-trie` dep | napi-rs Node.js native binding crate |
| `crates/expanse-php/Cargo.toml` | `[package] version`, `expanse-trie` dep | ext-php-rs PHP Zend extension crate |
| `crates/expanse-node/package.json` | `"version"` | npm package manifest (`@orieg/expanse`) |
| `bindings/php/composer.json` | `"version"` | PHP Composer package manifest (`orieg/expanse`) |
| `pyproject.toml` | `[project] version` | Python PyPI wheel manifest (`expanse-trie`) |
| `bindings/dotnet/src/Expanse.NET/Expanse.NET.csproj` | `<Version>`, `<PackageVersion>`, `<AssemblyVersion>` | .NET NuGet package manifest (`Orieg.Expanse`) |
| `bindings/java/pom.xml` | `<project><version>` | Maven Central POM manifest (`io.github.orieg:expanse-java`) |
| `bindings/java/build.gradle` | `version = '...'` | Gradle build manifest |
| `bindings/ruby/expanse.gemspec` | `spec.version` | Ruby gem specification (`expanse`) |
| `bindings/ruby/lib/expanse.rb` | `VERSION = '...'` | Ruby module version constant |
| `components/expanse/idf_component.yml` | `version: "..."` | Espressif ESP-IDF Component Manager manifest |
| `extra/vcpkg/vcpkg.json` *(extra)* | `"version"` | Microsoft vcpkg C/C++ port manifest |
| `extra/nuget/expanse.nuspec` *(extra)* | `<version>` | C++ native NuGet package specification |

#### Usage:
1. **Bump Version Across All Manifests & Re-generate `Cargo.lock`**:
   ```bash
   python3 scripts/bump_version.py 0.4.0
   ```
   This automatically updates all manifests and executes `cargo check --workspace` to update `Cargo.lock` with zero manual intervention.

2. **Dry Run (Preview Changes Without Modifying Files)**:
   ```bash
   python3 scripts/bump_version.py 0.4.0 --dry-run
   ```

3. **Verify Lockstep Synchronization (CI Gate)**:
   ```bash
   python3 scripts/bump_version.py --check
   ```
   Or verify against a specific expected version:
   ```bash
   python3 scripts/bump_version.py 0.4.0 --check
   ```
   Exits with code `0` on success, or code `1` with descriptive mismatch reports if any manifest drifts out of sync.

---

### 2.15 Homebrew Tap & MacPorts Portfile (macOS, Linuxbrew)

```bash
brew install orieg/tap/expanse
```

The formula lives in the shared tap [`orieg/homebrew-tap`](https://github.com/orieg/homebrew-tap) as `Formula/expanse.rb`. It installs `libexpanse.dylib` (`libexpanse.so*` on Linux), `libexpanse.a`, `expanse.h` / `expanse.hpp` / `Judy.h`, the section-3 manual pages, `expanse.pc` and `judy.pc`, and the libjudy-compat links (`libJudy.dylib`, `libJudy.a`) so `-lJudy` resolves to `libexpanse`. It declares `conflicts_with "judy"`, since both install `Judy.h`. Its `test do` block compiles one program against `expanse.h` and one against `Judy.h` and runs both.

**Prebuilt archives, not a source build.** The formula and the Portfile install the §2.6 release archives (`aarch64-apple-darwin`, `x86_64-apple-darwin`, and for Homebrew on Linux the two `-linux-gnu` archives). Those are the binaries the release gate's CI built and tested, their checksums are in the release's `SHA256SUMS`, and installing them needs no Rust toolchain. A source build would make every install depend on a Rust 1.88+ compiler, and on MacPorts would also need a `cargo.crates` vendoring list regenerated for each release. A tap formula gets no bottles, so a source formula would compile on every user's machine.

**How it is published.** Both files are templates — [`extra/homebrew/expanse.rb.in`](../extra/homebrew/expanse.rb.in) and [`extra/macports/Portfile.in`](../extra/macports/Portfile.in) — with `@VERSION@`, `@SHA256_<TARGET>@` and `@SIZE_<TARGET>@` placeholders. Neither carries a version literal, so neither is a `bump_version.py` manifest: there is nothing in them to drift. The `publish-homebrew` job of `release.yml` (Phase 3, after the anchor) runs [`scripts/update_homebrew_formula.py`](../scripts/update_homebrew_formula.py), which fills the placeholders from the archives themselves and fails on a missing archive or an unfilled placeholder rather than emitting a placeholder checksum. The job then compiles and runs the formula's own test programs against the darwin archive ([`scripts/test_homebrew_archive.sh`](../scripts/test_homebrew_archive.sh) extracts them from the template, so the smoke and `brew test` cannot disagree), attaches `expanse.rb` and `Portfile` to the GitHub Release, and pushes `Formula/expanse.rb` to the tap.

**Secret.** `HOMEBREW_TAP_DEPLOY_KEY`: the private half of an SSH deploy key that has **write** access to `orieg/homebrew-tap`. Without it, on a pushed stable tag, the job renders, smokes and attaches both files and then fails at the push, so a missing key cannot leave the tap a release behind unnoticed. A canary dispatch (`dry_run`) renders and smokes and publishes nothing.

**Setting the secret up.** The same mechanism `orieg/discipline` uses: an SSH deploy key on the tap, its private half stored as a secret of the `release` environment on the publishing repository. The tap already holds discipline's write key; Expanse has a key of its own, so either can be revoked without breaking the other. (GitHub refuses to register one public key on a second repository, and an Actions secret cannot be read back, so a key is reusable only if its private file was kept.) As a user with admin rights on both repositories:

```bash
scripts/release_secrets.sh rotate-deploy-keys HOMEBREW_TAP_DEPLOY_KEY
```

It generates an ed25519 key pair with no passphrase (the workflow cannot enter one) in a temporary directory, registers the public half as a write deploy key on the tap, sets the private half as `HOMEBREW_TAP_DEPLOY_KEY` in the `release` environment, and keeps no copy on disk. It then lists the tap's deploy keys: the one it replaced stays registered until it is deleted with `gh api -X DELETE repos/orieg/homebrew-tap/keys/<id>`, once a release has pushed with the new one. `scripts/release_secrets.sh status` shows which secrets each environment holds (names only; a value is never shown). The key can push to the tap and nothing else: a deploy key is scoped to the one repository it is registered on. The two PHP mirror keys (`PHP_LIBRARY_SUBSPLIT_SSH_KEY`, `PHP_SUBSPLIT_SSH_KEY`, environment `subsplit`) are rotated by the same command.

**MacPorts.** The port is not in the official MacPorts tree; the rendered `Portfile` is a release asset. To install it from a local ports tree:

```bash
mkdir -p ~/ports/devel/expanse
curl -fsSL -o ~/ports/devel/expanse/Portfile https://github.com/orieg/expanse/releases/latest/download/Portfile
# add "file://$HOME/ports" above the rsync line in /opt/local/etc/macports/sources.conf, then:
(cd ~/ports && portindex) && sudo port install expanse
```

The Portfile rewrites the dylib's install name to `${prefix}/lib/libexpanse.dylib` and re-signs it, since cargo records the build directory there. Submitting the port to `macports/macports-ports` is a manual pull request and is not automated; that tree prefers source builds, so an upstream submission would need the `cargo` PortGroup variant.

---

### 2.12 Espressif ESP-IDF Component (`components/expanse`)

Expanse is packaged as a component for the **Espressif ESP-IDF framework** (v5.0+). `CMakeLists.txt` builds `libexpanse.a` with cargo for the bare-metal RISC-V target matching `IDF_TARGET` and links it against the host-allocator glue in `src/expanse_esp_idf.c`.

**RISC-V parts only** — ESP32-C2/C3 (RV32IMC, built as `riscv32imc-unknown-none-elf`), ESP32-C6/H2 (RV32IMAC, built as `riscv32imac-unknown-none-elf`), and ESP32-P4 (RV32IMAFC, built as `riscv32imafc-unknown-none-elf` — the ilp32f hard-float ABI ESP-IDF compiles the P4 with; see [`components/expanse/README.md`](../components/expanse/README.md)). Per-part ISA and core counts are sourced to the Espressif datasheets/TRMs in [`docs/HARDWARE.md` §4.3](HARDWARE.md#43-espressif-risc-v-per-part-core-inventory--cas-soundness--validated-567). The Xtensa ESP32/S2/S3 have no mainline rustc target; the configure step fails with a named error rather than registering a component with no engine behind it.

The component exposes the modern `expanse_*` ordered set/map core and **no `Judy*` symbols** — the legacy drop-in ABI is a 64-bit-only guarantee. See the [surface matrix](COMPAT.md#build-configuration-surface-matrix).

#### Component Structure
```
components/expanse/
├── idf_component.yml      # Component Manager manifest for Espressif Registry
├── CMakeLists.txt         # ESP-IDF CMake integration
├── Kconfig                # Menuconfig configuration options
├── README.md              # Component documentation and quickstart
├── include/
│   └── expanse_esp_idf.h  # SRAM capability helpers + the host allocator pair
├── src/
│   └── expanse_esp_idf.c  # heap_caps_* routines; defines expanse_host_malloc/-_free
└── test/
    └── test_expanse.c     # Unity test suite for ESP-IDF
```

`expanse.h` is not copied here: `CMakeLists.txt` puts the canonical
`include` on the include path, so the component cannot
drift from the shipped header. `Judy.h` is deliberately absent — a 32-bit
build exports no `Judy*` symbols to back it.

#### Consuming in ESP-IDF Projects
Add the dependency to your project's `main/idf_component.yml`:
```yaml
dependencies:
  expanse:
    version: "^0.20.0"
```
Or clone the component directly into your project's `components/` directory.

#### Internal SRAM vs PSRAM Configuration (`Kconfig`)
ESP-IDF developers can configure memory placement via `idf.py menuconfig` under `Component config -> Expanse Embedded Digital Trie`:
- `EXPANSE_SRAM_INTERNAL_ONLY`: Forces allocations into internal high-speed DRAM (`MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT`) to eliminate SPI bus arbitration delays and maximize cache line throughput.
