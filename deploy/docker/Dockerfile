# Dockerfile — the backend image: the `vike-backend` multicall (reached as `tradehub`) + `vike-trader`,
# with the project folder MOUNTED from the host rather than baked. Its plain start runs every daemon
# under the entrypoint's one supervisor loop, the gatewayhub included, so a demo or live account arms in
# it as on a server install (`docs/ops/tradehub-container.md`'s "State today").
#
#     docker build -f deploy/docker/Dockerfile -t vike-trader:<tag> <staged-context>
#
# ⚠ The context is a STAGING DIRECTORY built by `scripts/release_container_image.sh`, never the repo
# root — `target/` on the release runner has been measured at 1.7 TB, and a repo-root context would
# hand every byte of it to the daemon. That script also stages `tools/` (the release payload) and
# `vikectl` (the install the entrypoint lays the payload down with).
#
# ## What governs this file
#
# `docs/decisions/0026-containerisation-additive-backend-image.md`, whose ADDITIVE boundary
# `docs/decisions/0035-the-image-ships-every-feature-and-may-be-the-primary-install.md` lifted: the
# image may be the primary install. What stands is that it is built from the SAME bytes as the
# release tarball. `docs/ops/tradehub-container.md` is the operator-facing run recipe and carries
# the systemd-directive mapping.
#
# ## Route (a): COPY the release's binaries, never compile here
#
# 0026 argues this at length and the decisive half is identity. `crates/vike-buildinfo/build/watch.rs`'s
# `emit_rerun_paths` resolves `GIT_SHA` at COMPILE time by reading real git paths, so a binary built
# inside a `docker build` whose context has no `.git` degrades exactly as `crates/vike-buildinfo/
# src/lib.rs`'s `git_state` predicts — `dirty?`, a case its own doc names ("a source tarball, a
# container with no `git`"). A shipped image that cannot say which commit it is would undo the
# incident that crate was written for. So `.github/workflows/release.yml` builds the binaries where
# `.git` exists, with the SBOM embedded and the checksum written, and this file only copies them:
# the same bytes as the tarball, one artifact to trust, one SBOM, one `SHA256SUMS` line.
#
# ## The base is `debian:trixie-slim` by DIGEST, and the image installs the PINNED RUST TOOLCHAIN
#
# ⚠ **The base was `ubuntu:24.04` until 2026-09-23, Docker Hub's `rust:<version>-slim-trixie` until
# 2026-12-26, and is `debian:trixie-slim` now.** The image ships the `strategy-builder` verb, whose
# whole job is to invoke `cargo` on source an authenticated caller sent it — and on a base with no
# compiler that verb could only ever fail. The verdict that licenses it is
# `docs/decisions/0035-the-image-ships-every-feature-and-may-be-the-primary-install.md` — the image
# MAY be the primary install, and a deliberately-partial image is a deliberately-partial product.
# The `rust:` base carried the compiler, and that made every release wait for Docker Hub: the loader
# refuses a strategy file built by another rustc, so a release on a new Rust had no image until Docker
# Hub published a `rust:` tag of that version (main moved to 1.101.0 on 2026-12-25 and none existed).
# So the compiler now comes from where a host deploy takes it — the Rust project's servers, checked
# against `deploy/rust-toolchain.sha256` — through the ONE install below (decision 0260's amendment of
# 2026-12-26, the owner's approval).
#
# ⚠ **And for a Windows or macOS user this image is not an additive convenience — it is the ONLY
# way to run the backend at all.** Measured against the v0.1.33 asset list: there is no
# `vike-backend.exe` and no macOS asset of any kind. A defect here is not a second-class defect.
#
# ### The glibc floor — unchanged, and the obvious base is the broken one
#
# The binary this image COPYs is glibc-DYNAMIC on the release runner's host triple, so the base's
# glibc must be at least the builder's. MEASURED on the CI box — the box that job runs on — 2026-08-24
# and again 2026-09-23: `ldd (Ubuntu GLIBC 2.39-0ubuntu8.8) 2.39`.
# ⚠ This read "no `--target` anywhere in `release.yml`" and that is no longer true — that workflow
# carries a `--target x86_64-pc-windows-gnu` cross-build, for `vike-trader` (and, in its desktop jobs, the desktop's). The
# ARGUMENT is unharmed and narrows to the one binary that matters here: `vike-backend` is built
# with no `--target`, i.e. for the runner's own triple, which is what makes the base's glibc the
# thing that decides. Spelled as a property of THIS COPY rather than of the whole workflow, so a
# third cross-build cannot falsify it again.
# ⚠ Anything older fails at EXEC rather than at build: an image that builds green and dies the first
# time somebody runs it, which is the failure mode worth naming because CI cannot see it.
#
# MEASURED 2026-09-23, inside each candidate (the `rust:` images were Debian slim images with a
# toolchain on top, so the DISTRIBUTION is what carries over to the base below):
#
#   | image                      | glibc | verdict                                  |
#   |----------------------------|-------|------------------------------------------|
#   | the CI box itself (the floor)   | 2.39  | what the binaries are built against      |
#   | `rust:1.97-slim-bookworm`  | 2.36  | ⚠ TOO OLD — builds green, dies at exec   |
#   | `rust:1.97-slim-trixie`    | 2.41  | ✅ (`Debian GNU/Linux 13 (trixie)`)      |
#
# MEASURED 2026-12-26 on the latency box, inside `debian:trixie-slim` at the digest below: `Debian GNU/Linux 13
# (trixie)`, `ldd (Debian GLIBC 2.41-12+deb13u6) 2.41` — the family `rust:1.100-slim-trixie` carried
# (`2.41-12+deb13u4`), at a later point release.
#
# The bookworm row is not hypothetical: a real released `vike-backend` was run on that base 2026-09-23
# and died with ``/lib/x86_64-linux-gnu/libc.so.6: version `GLIBC_2.39' not found``, while the same
# binary on the trixie digest answered `--version` normally.
#
# ⚠ **A tag that names no release is the trap** (`debian:stable-slim`, as `rust:1.97-slim` was before
# it): it LOOKS correct, and what it resolves to is upstream's choice of suite, changed without
# reference to this repository. MEASURED at the registry 2026-09-23, `rust:1.97-slim` and
# `rust:1.97-slim-trixie` resolved to ONE index digest — correct on that day, with no statement that it
# would stay so, which is the whole difference between the two spellings. Spell `trixie` outright and
# pin the digest; `crates/vike-ops/tests/container_deploy/container_image_gate/entrypoint_and_base.rs`'s
# `the_base_image_is_pinned_by_digest` refuses anything but a digest-pinned `debian:trixie-slim`.
#
# ### Why a digest and not the tag
#
# A TAG is MUTABLE — it moves on every point release, so two builds of one release commit could sit
# on two different bases. That is the same property `xtask/tests/supply_chain_gate.rs`'s
# `every_action_reference_is_sha_pinned` enforces for actions and
# `no_tool_download_resolves_a_mutable_pointer` enforces for downloads; the base image is the same
# class of dependency and gets the same treatment. Re-resolve with:
#   TOKEN=$(curl -s \
#     "https://auth.docker.io/token?service=registry.docker.io&scope=repository:library/debian:pull" \
#     | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')
#   curl -sI -H "Authorization: Bearer $TOKEN" \
#     -H "Accept: application/vnd.oci.image.index.v1+json" \
#     https://registry-1.docker.io/v2/library/debian/manifests/trixie-slim \
#     | grep -i docker-content-digest
# Resolved 2026-12-26: the multi-arch index below, whose linux/amd64 image was built 2026-12-18 from
# Debian's archive as of `@1797552000` (= 2026-12-18T00:00:00Z, its config's `debian.sh` history line).
# Bump it deliberately, together with the install's snapshot date below, and only alongside a
# re-measurement of the glibc floor.
#
# ### ⚠ The toolchain VERSION is the pin's, and the image cannot drift from it
#
# `vike_rust_strategy`'s fingerprint check refuses a strategy file built by a different toolchain than
# the loader, so the image's rustc and the release's rustc disagreeing is a real failure that lands
# on a user as "every strategy I write is refused". The install below takes the compiler from
# `deploy/rust-toolchain.sha256`, which
# `crates/vike-ops/tests/container_deploy/deploy_layout_gate/builder_cargo.rs`'s
# `the_builder_toolchain_pin_matches_the_workspace_channel` holds to `rust-toolchain.toml`'s channel,
# and `deploy/docker/vikectl`'s `build_toolchain` refuses an installed rustc that does not report the
# pin's release. MEASURED 2026-12-26 on the latency box: `rustc 1.101.0 (4fe83d837 2026-12-22)`, its `bin/rustc`
# and `librustc_driver` byte-identical to rustup's 1.101.0, the toolchain CI and the release build with.
# ⚠ A version STRING comparison is still not a proof and must not be written as one — the decisive
# check builds a strategy file in the image and loads it, and it lives in
# `scripts/release_container_image.sh`'s smoke rather than here.
#
# ### The ENV: what the base bakes, and what this file adds
#
# `container_image_gate.rs`'s `no_baked_environment_variable_is_a_removed_setting` reads the `ENV`
# lines in THIS file; the base's are invisible to it because that gate is a TEXT gate and never pulls
# the base (a `cargo test` cannot reach a daemon — `the CI user` is in no `docker` group). MEASURED
# 2026-12-26, the whole set `debian:trixie-slim` contributes (its config blob): `PATH` alone. The two
# lines below add the rest of what the `rust:` base baked: `CARGO_HOME`, and `/usr/local/cargo/bin`
# FIRST on `PATH`, which is how `cargo` is on the strategy builder's PATH at all. NOT `RUSTUP_HOME`:
# there is no rustup, and `crates/vike-strategy-builder/src/jail.rs`'s `grants` adds a read for any
# `RUSTUP_HOME` that is set. NOT `RUST_VERSION`: it would be a second copy of the pin's version, and
# nothing reads it. (This file APPENDS `/opt/vike/bin` to `PATH` further down.)
# ⚠ `CARGO_HOME` is mode 1777 (the install below sets it): a container started with
# `--user "$(id -u):$(id -g)"` can populate the registry cache, and the toolchain's own files inside it
# stay root's. (The `rust:` base made the whole tree world-writable.)
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979
ENV CARGO_HOME=/usr/local/cargo
ENV PATH=/usr/local/cargo/bin:${PATH}

# ## ⚠ ONE INSTALL — the C linker, the libc headers, the TLS roots and the PINNED compiler, nothing else
#
# Decision 0260 as amended 2026-12-26 (the owner's approval): one install of `gcc`, `libc6-dev` and
# `ca-certificates`, pinned to a Debian snapshot date, and the compiler from the Rust project's servers
# by `deploy/rust-toolchain.sha256`.
# `crates/vike-ops/tests/container_deploy/container_image_gate/entrypoint_and_base.rs`'s
# `the_image_installs_only_the_pinned_toolchain` holds this file to exactly that: ONE install `RUN` (the other
# is the JRE smoke below, which installs nothing), those three
# packages (plus `curl` and `xz-utils`, which only the toolchain download uses and the same `RUN` purges),
# every apt source on the snapshot below and signed by Debian's archive key, and the compiler installed
# by `deploy/docker/vikectl`'s `rust-toolchain` verb from the staged pin. Each package, and why:
#
#   * `gcc` — the C linker driver. rustc links a `x86_64-unknown-linux-gnu` strategy file through
#     `cc`, so without it every build fails at the link.
#   * `libc6-dev` — the C runtime objects and libc's link script that link needs (its version is the
#     base's own `libc6`, `2.41-12+deb13u6` at this snapshot, so the install upgrades no library).
#   * `ca-certificates` — the system trust store `cargo` fetches crates through (below).
#
# ⚠ **THE SNAPSHOT IS WHAT KEEPS THE INSTALL A PIN.** Plain `apt-get install` takes whatever trixie's
# archive serves on the day, so two builds of one release commit could get different package versions.
# `snapshot.debian.org` serves the archive as of one instant forever, so the
# `snapshot=` value below fixes every package version the way the digest fixes the base. It is spelled
# over plain `http` on purpose: `ca-certificates` is not installed yet when apt first fetches, and apt
# does not trust the transport anyway — it verifies each `InRelease` against
# `/usr/share/keyrings/debian-archive-keyring.pgp` (the base's own key, named on every source line) and
# every package against those signed indexes. `Acquire::Check-Valid-Until "false"` is what lets an
# OLD snapshot verify: a `Valid-Until` date guards against a stale mirror, and a pinned date is stale by
# design. The base's own `debian.sources` is left as it is, so an `apt-get` an operator runs inside a
# container later sees the live archive.
# **To move it:** set `snapshot=` to an instant at or after the base digest's own build (the
# `debian.sh … '@<epoch>'` line of its config history; this one is the base's exact instant), in the
# form `YYYYMMDDTHHMMSSZ`, in the same change as the digest, and rebuild.
#
# **The compiler comes the way a host deploy's does** — the three archives of `rust-toolchain.toml`'s
# channel, downloaded from static.rust-lang.org and installed only after `sha256sum -c` passes against
# `deploy/rust-toolchain.sha256` (`scripts/release_container_image.sh`'s `stage` puts it in the
# context), by THE implementation (`deploy/docker/vikectl`'s `stage_toolchain`), at `/usr/local/cargo`,
# where the `rust:` base had its `cargo`. So there is ONE compiler pin for the image, the server install
# and the hand fetch, and no version or digest is written in this file. A Rust bump moves the pin, and
# the next image build follows it without waiting for anybody's image.
#
# ⚠ **What the install costs, stated rather than waved at:** a `docker build` of this file now reaches
# `snapshot.debian.org` and `static.rust-lang.org` (the release job's build and a `vikectl` deploy in
# container mode both have the network; the toolchain smoke already needed it), and the bytes are no
# longer one digest somebody else signs but a digest, a snapshot instant and three pinned archives. The
# surface is the one the `rust:` base carried: the same three Debian packages and the same minimal
# toolchain. MEASURED 2026-12-26 on the latency box: 321 MB of compressed content for the base and this layer,
# against 329 MB for the `rust:1.100-slim-trixie` base.
#
# **`ca-certificates`, and why it is here at all.** The daemon does not need it: the TLS roots are
# inside the ELF — the root `Cargo.toml` pins `tungstenite` with `rustls-tls-webpki-roots` and declares
# `webpki-roots` outright, and `Cargo.lock` contains `webpki-roots` and ZERO occurrences of
# `rustls-native-certs`, `rustls-platform-verifier` or `openssl` (verified by grep, 2026-08-24 — the
# count was 0), so `vike-backend` reads no `/etc/ssl/certs`. **But `cargo` does.** It fetches crates
# over TLS through the SYSTEM trust store, so a strategy build against a registry dependency on a
# root-less image would fail with a certificate error and nothing in the vike tree would explain why.
# MEASURED 2026-12-26 in the installed image: `ca-certificates 20250419+deb13u1` and
# `/etc/ssl/certs/ca-certificates.crt`. ⚠ Do NOT "restore" an absence by dropping it from the install.
#
# **A runtime program IS required, on ONE path, and it is the reason for the compiler.** The
# original sweep said none was reachable, which was true of an image running only `tradehub`. It now
# also runs `strategy-builder`, and `crates/vike-strategy-builder/src/builder.rs`'s `run` hands
# `render::build_strategy_file` a `cargo` executable to SPAWN — the process this image exists to make
# possible. The rest of the tree-wide `Command::new` sweep finds two more, both run from `<project>/bin`
# rather than from this base: the JForex sidecar (`crates/bridges/dukascopy/src/execution/mod.rs`) on the
# JRE the tool table below stages, and the pinned LightGBM trainer (`crates/vike-ml-training/src/train/cli.rs`),
# which the backtesthub's study host spawns when a study FITS. That ELF is built on the CI box's glibc and
# links `libstdc++.so.6`, `libgcc_s.so.1`, `libm` and `libc` dynamically; `debian:trixie-slim` itself
# carries all four (MEASURED 2026-12-26: `libc6 2.41-12+deb13u6`, `libstdc++6` and `libgcc-s1`
# `14.2.0-19`) and needs nothing added. MEASURED 2026-11-16, book W33, on the `rust:1.100-slim-trixie`
# base then pinned (the same trixie libraries): the release's `v4.7.0` trainer (its sha256 equal to its
# PROVENANCE's) trained a 40-row binary model, exit 0, a 3-tree `version=v4` model written.
# ⚠ (a `clickhouse-client` spawn was named here too, and had been attributed to the WRONG file for
# some time — `crates/vike-backfill/src/pmxt/ingest.rs` lost its spawn on 2026-09-09. The real last
# one was `vike-backfill`'s ClickHouse Polymarket ingest, deleted 2026-09-20; there is no
# `clickhouse-client` spawn anywhere in the tree now, so the sweep is shorter, not re-attributed),
# and `crates/vike-buildinfo/build.rs` runs at BUILD time. The support bundle spawns no `git` either: its build
# is the binary's compile-time identity (`crates/vike-support/src/manifest.rs`'s `SupportBuild`, decision 0306).
# So `git` is not required.
#
# The consequence worth having survives: this image adds NO third-party bytes beyond the PINNED BASE,
# the snapshot-pinned packages and the pin-checked compiler of the one install, and the release's own
# artifacts. The vike binaries' dependency tree is unchanged, so the audit that covers them
# (`cargo deny --all-features`, `deny.toml`) covers exactly as much as it did.
#
# The entrypoint needs only what the base already provides — `bash`, coreutils (`sha256sum`, `cp`,
# `mv`, `sort`, `head`, `dirname`, `seq`, `id`), findutils (`find`, `xargs`) and `flock`. MEASURED
# present 2026-12-26 in the image on this digest, all of them.
#
# The two files the install reads are COPIED in for it and deleted by it (`stage` puts both in the
# context; `vikectl` is COPIED to its own place again further down).
COPY vikectl rust-toolchain.sha256 /tmp/vike-toolchain/
RUN set -eux; \
    snapshot=20261218T000000Z; \
    mkdir -p /tmp/vike-apt/parts; \
    { \
      echo "deb [signed-by=/usr/share/keyrings/debian-archive-keyring.pgp] http://snapshot.debian.org/archive/debian/$snapshot trixie main"; \
      echo "deb [signed-by=/usr/share/keyrings/debian-archive-keyring.pgp] http://snapshot.debian.org/archive/debian/$snapshot trixie-updates main"; \
      echo "deb [signed-by=/usr/share/keyrings/debian-archive-keyring.pgp] http://snapshot.debian.org/archive/debian-security/$snapshot trixie-security main"; \
    } > /tmp/vike-apt/snapshot.list; \
    printf 'Dir::Etc::SourceList "/tmp/vike-apt/snapshot.list";\nDir::Etc::SourceParts "/tmp/vike-apt/parts";\nAcquire::Check-Valid-Until "false";\n' > /tmp/vike-apt/apt.conf; \
    export APT_CONFIG=/tmp/vike-apt/apt.conf; \
    apt-get update; \
    apt-get install -y --no-install-recommends ca-certificates gcc libc6-dev curl xz-utils; \
    bash /tmp/vike-toolchain/vikectl --project /tmp/vike-toolchain rust-toolchain /tmp/vike-toolchain/rust-toolchain.sha256; \
    mv /tmp/vike-toolchain/bin/rust-toolchain /usr/local/cargo; \
    chmod 1777 /usr/local/cargo; \
    apt-get purge -y --auto-remove curl xz-utils; \
    rm -rf /tmp/vike-apt /tmp/vike-toolchain /var/lib/apt/lists/*; \
    cargo --version; \
    rustc --version

# ── THE BINARIES ────────────────────────────────────────────────────────────────────────────────
#
# ⚠ `vike-trader` is NOT optional. `deploy/vike-tradehub.service` runs `vike-trader config check` as its
# `ExecStartPre=`, and that unit's own comment block is the argument: without it the daemon STARTS
# ANYWAY on a broken configuration, and every way it can be broken is silent by construction. The
# entrypoint reproduces that call, so an image without this binary could not be the equal of the
# native shape. (It is DataFusion-free and transport-free, so it costs a small binary and no runtime
# dependency.)
#
# ⚠ **THE SET GREW FROM TWO TO THE WHOLE PRODUCT**, per
# `docs/decisions/0035-the-image-ships-every-feature-and-may-be-the-primary-install.md`, which
# lifted 0026's additive boundary after the audience changed: `0014` put END USERS in the audience
# and `0034` licensed the tree so they can have it. For a person with no tarball already working,
# the image is the shortest path from nothing to a running backtest, and a deliberately-partial
# image is a deliberately-partial product.
#
# ⚠ **The roster lives in `scripts/release_container_image.sh`'s `BINARIES`, not here.** That script
# stages the context this file COPYs from, so a name it does not stage fails this build loudly;
# `crates/vike-ops/tests/container_deploy/container_image_gate.rs` holds this file, that script and
# `crates/vike-backend/src/main.rs`'s `TOOLS` table in agreement, DERIVING the set from the script rather
# than carrying a fourth copy. Add a tool in one place.
#
# `backtesthub` is the one worth naming: it is why a fresh puller can do anything at all rather than
# stare at a daemon that needs credentials before it does something visible.
#
# ⚠ **The file name follows the PACKAGE name silently.** `crates/vike-backend/Cargo.toml` declares no
# `[[bin]]`, so when the multicall package was renamed `vike` -> `vike-backend` the release asset
# renamed with it and no line anywhere said so. This `COPY` names the asset on BOTH sides — the
# staged context file and the installed path — and `.github/workflows/release.yml`'s
# `--bin vike-backend` has to agree with it or `docker build` fails on a missing context file.
COPY vike-backend /opt/vike/bin/vike-backend

# ── ...AND THE TOOL NAMES, AS LINKS ──────────────────────────────────────────────────────────────
#
# MEASURED on the CI box, release profile (under the per-tool binaries' own names, which is what the
# release built then): `vike-tradehub` 128 MB, `backtest` 106 MB, `vike-datahub` 107 MB, while
# `vike-trader` is 9.6 MB and `tearsheet` 1.9 MB. The gap is one static copy of DataFusion/arrow/parquet
# PER BINARY, and this image carried all of them. `vike-backend` links that closure ONCE and answers
# to every tool name through argv[0].
#
# ⚠ **THE LINK NAMES ARE THE MULTICALL'S VERBS, and they lost the `vike-` prefix on 2026-09-09.**
# `crates/vike-backend/src/lib.rs`'s `program_name` routes on the link's BASENAME and `resolve` matches it
# against `crates/vike-backend/src/main.rs`'s `TOOLS` by EXACT string with no aliases — so `tradehub`,
# `recorder`, `datahub`, `study` and `report` are the names that now dispatch, and the old prefixed spellings
# do not. `vike-trader` is the one row that keeps its prefix.
#
# ⚠ **A WRONG LINK NAME DOES NOT DANGLE, WHICH IS WHY IT IS THE QUIET FAILURE.** A missing link is
# exit 127 at container start, loud. A link whose name no `TOOLS` row answers for resolves fine —
# `ls -l /opt/vike/bin` looks perfect — and falls through argv[0], then through the verb arm, to
# `ToolRoute::Usage(2)`: the dispatcher prints its tool list and exits 2. `deploy/docker/entrypoint.sh`
# runs `"$BIN_DIR/vike-trader" config check` and then `exec "$BIN_DIR/tradehub"`, so both failures land
# on the same two names. `crates/vike-ops/tests/container_deploy/container_image_gate.rs` derives this set from
# `scripts/release_container_image.sh`'s `BINARIES` and checks it against the `TOOLS` table, so the
# list is checked rather than trusted.
#
# ⚠ RELATIVE targets (`vike-backend`, not `/opt/vike/bin/vike-backend`) so the tree stays movable: an
# absolute link breaks the moment anything copies `/opt/vike` elsewhere.
#
# ⚠ **THE LINKS ARE THE IMAGE'S ANSWER, AND A HOST TAKES THE MULTICALL BY A DIFFERENT ROUTE.**
# This block used to say a host deliberately does NOT consolidate at all, and that stopped being
# true on 2026-09-09. What survives unchanged is the argument about LINKS, so read the two apart.
#
# The link trick pays here — an image is COPIED, PULLED and STORED, so 485 MB is bandwidth and
# registry storage on every pull, for every user, forever. On a HOST a link buys nothing and costs a
# failure class: a link whose target is missing is `status=203/EXEC` at deploy time, on a tag,
# automatically, with no reviewer. #1700 shipped host links; #1702 reversed it the same day on that
# measurement, and it was right.
#
# What changed is that the multicall never needed links: it dispatches on a SUBCOMMAND as well as on
# argv[0], so `vike-backend datahub …` runs the daemon out of one executable with nothing to
# dangle. #1716 took the daemon that way, #1717 took `vike-trader`'s engine lookup, and since
# 2026-09-09 the RELEASE attaches `vike-backend` and `vike-trader` and nothing else — so every unit
# under `deploy/` names `bin/vike-backend <tool>` and the deploy installs two files.
#
# ⚠ And the size argument #1702 dismissed was measured against the wrong thing. It IS worthless on
# the disk — 7 TB free, so seven real binaries are 0.009% of it — but the same bytes are uploaded to
# the release, downloaded again by EVERY deploy so `sha256sum -c` can verify the manifest, and
# re-published to the public mirror. 629 MB against 148, measured on v0.1.20.
#
# The costs that survive on a host are the ones that were never about links, and they are real:
# `ps`, a core dump and a debugger show `vike-backend` rather than the tool running, and `--version`
# comes from the dispatcher. `crates/vike-ops/tests/container_deploy/multicall_gate.rs` gates the feature parity for
# both now — a tool row that is quieter than the binary of the same name is what either would ship.
#
# ⚠ A tool a systemd unit NAMES is still a RESTART, and consolidating did not change that: the units
# under `deploy/` `ExecStart=` and `ExecStartPre=` real files — `/srv/*/bin/vike-trader` is named on an
# `ExecStartPre=` line by every daemon unit that runs a pre-check — so replacing `vike-backend` or
# `vike-trader` restarts the daemon that signs live orders. That is exactly why the deploy gives
# `vike-backend` the pre-flight-and-rollback treatment and gives `vike-trader` none of it: one is what
# boots, the other is what a pre-check runs.
#
# ⚠ **The links are made in the STAGING CONTEXT, not by a `RUN` here**, and that is not a style
# choice: `crates/vike-ops/tests/container_deploy/container_image_gate/entrypoint_and_base.rs`'s
# `the_image_installs_only_the_pinned_toolchain` refuses any `RUN` but the one install above (and the JRE
# smoke, held to its exact text) — the claim
# it protects is that this image adds no third-party bytes beyond the pinned base, that install and the
# release's own artifacts, and a second `RUN` is where that claim starts eroding.
# `scripts/release_container_image.sh` creates them with `ln -s` while it stages, and `COPY`
# preserves a symlink, so the roster stays in the one place the gate already reads.
COPY links/ /opt/vike/bin/

# ── THE PAYLOAD — the release's tool assets, installed into `<project>` at a plain start ────────────
#
# ⚠ **THE MOUNT SHADOWS THE IMAGE.** The project folder is a bind mount, so every path that
# resolves against `<project>` resolves against the HOST's directory — and anything baked at
# `<project>/bin/...` is invisible at runtime. Worse, the tool ladders do not FAIL when their
# project rung is empty, they fall through: `crates/bridges/dukascopy/src/config.rs`'s
# `resolve_dukascopy_tools` ends its JVM ladder at the bare name `java` on `PATH`, which a slim
# image does not satisfy — a SILENT degrade to paper.
#
# So `tools/` carries the release's assets AS THE RELEASE ATTACHES THEM, with their `SHA256SUMS`
# lines (`scripts/release_container_image.sh`'s `stage`, from the image job's
# `scripts/fetch_release_tools.sh --assets-only`): the pinned LightGBM trainer
# with its `PROVENANCE` and the network trainer (`crates/vike-backtesthub/src/backtesthub_server.rs`'s
# `installed_trainer` and `installed_neural_trainer`), the text-model tool, the strategy library and
# the strategy SDK snapshot. A plain start lays them into the mounted project through `vikectl
# install-tools` (`deploy/docker/entrypoint.sh`'s `install_payload`): THE install a server deploy and
# the hand fetch run too, whose `RUNTIME_TOOLS` is the one table of what lands where (decision 0026 as
# amended 2026-12-11). An EMPTY `tools/` is still legitimate (a developer staging from a plain
# checkout): the start installs nothing and leaves `<project>/bin` as it is.
COPY tools/ /opt/vike/tools/

# ── THE VENUE RUNTIMES — each in its own folder, read IN PLACE, found WITHOUT being told ───────────
#
# `/opt/vike` is an install root (`vike-backend` sits in `/opt/vike/bin`), so each ladder finds its runtime from the
# executable with no help, AFTER the project's own copy (the owner's ruling of 2026-12-27: the CI box and every deployed
# box resolve what they did before, and a server install needs no copy into the project):
#   * `fxcm/`: the FXCM runtime bundle, the shim beside the pinned ForexConnect libraries.
#     `crates/bridges/fxcm/src/transport/loader.rs` asks `<exe_dir>/../lib/libfcshim.so` first (a box's own SDK, or
#     the project's EMPTY `lib/` that `deploy/docker/vikectl`'s `run_args` mounts over `/opt/vike/lib`, which holds no
#     file and is passed), then `<exe_dir>/../fxcm/libfcshim.so`, this folder.
#   * `jforex/`: the JForex sidecar jar and its JRE, unpacked (`jforex/jre/<jdk>-jre/bin/java`), the last rung of
#     `crates/bridges/dukascopy/src/config.rs`'s `resolve_dukascopy_tools` before `PATH`.
#
# The shim reaches the ForexConnect libraries beside it through its own
# `DT_RPATH=$ORIGIN`. That is why there is deliberately **no `ENV LD_LIBRARY_PATH` and no
# `/etc/ld.so.conf.d` entry** here: nothing needs telling, and `DT_RPATH` outranks
# `LD_LIBRARY_PATH` anyway, so adding one would be inert at best and, if it ever disagreed,
# misleading.
#
# ⚠ **It was EMPTY in every image published up to 0.1.34, and this comment called that "the normal
# case".** MEASURED on `vike-tradehub:0.1.34`: 0 files here, and `venues --venue fxcm` answering
# `SdkAbsent`. The staging script looked for the SDK in the release job's own checkout, which is
# wiped before every run. It is filled now from the release's FXCM runtime bundle (the pinned
# libraries plus the shim, one `SHA256SUMS`-covered asset), and `scripts/release_container_image.sh`'s
# `fxcm_runtime_smoke` asks this image's own loader to open it before the image may be published.
# Empty is now only the DEVELOPER case — a context staged from a checkout with no runtime fetched —
# and it means FXCM stays paper, announced at the mount (`SdkAbsent`) rather than silently.
#
# Both directories are COPY'd unconditionally because the staging script always creates them: a `COPY` of
# a path that does not exist fails the build, and making the instruction conditional is not
# something a Dockerfile can do. (Until 2026-12-27 the FXCM runtime was `/opt/vike/lib`, where the project's empty
# `lib/` mount hid it, and the jar and JRE rode in `tools/` to be copied into the project.)
COPY fxcm/ /opt/vike/fxcm/
COPY jforex/ /opt/vike/jforex/

# ── THE JRE STARTS, or the image does not build ───────────────────────────────────────────────────
#
# A JRE that is staged but cannot start on this base (a missing library, a truncated unpack) leaves Dukascopy without
# a JVM on every install of the image, and nothing else here would say so before a user's mount. So a staged
# `jforex/` must hold the jar and every JRE under it must answer `-version`; an empty one (the developer case above)
# is passed. It runs a program and installs nothing, and `-XX:-UsePerfData` keeps the JVM from leaving its
# `/tmp/hsperfdata_*` in the layer. Held to this exact text, the second and last `RUN`, by
# `crates/vike-ops/tests/container_deploy/container_image_gate/entrypoint_and_base.rs`'s `JRE_SMOKE`.
RUN set -eu; \
    if [ -n "$(ls -A /opt/vike/jforex)" ]; then \
      test -f /opt/vike/jforex/jforex-bridge.jar; \
      for java in /opt/vike/jforex/jre/*/bin/java; do "$java" -XX:-UsePerfData -version; done; \
    fi

# ── THE DAEMON PROFILE — a ROW now, and this image carries no template for it ────────────────────
#
# ⚠ Until decision 0086 this section staged the fifth member of the `settings/` template family
# (the repository's own `settings/tradehub.example.toml`) so `deploy/docker/entrypoint.sh --template`
# could print it to stdout for an operator to redirect into `<project>/settings/tradehub.toml` — the
# CMD below used to name that path with `--config`, and `crates/vike-tradehub/src/main.rs` EXITED
# when it was absent, with every new user meeting `bad profile … No such file or directory` on their
# first run one screen below a green `config check`.
#
# 0086 verdict 1 (no binary reads a profile TOML) retires all of that: the daemon's mount comes from
# the ACTIVE daemon-profile ROW in `<project>/settings/db/vike.db`, `--config` is accepted for one
# release and its value is never read, and a box with no active row refuses to start naming the cure
# — `vike-trader config profile create daemon <name> --venue <v> --asset-class <c> --symbol <sym> --strategy <path>`, run
# against the mounted project. Against THIS image that is
#   docker run --rm --user "$(id -u):$(id -g)" -v <project>:/project
#     --entrypoint /opt/vike/bin/vike-trader <image> config profile create daemon <name> …
# (one command, wrapped here).
# ⚠ `--entrypoint` because every argument after the image name goes to `tradehub` (the ENTRYPOINT
# block below); `docker run --rm <image> vike-trader config profile create daemon …`, the spelling the
# entrypoint used to print, reaches the daemon as `unknown argument: vike-trader`. ⚠ And on a fresh
# folder the verb refuses for want of a settings database, which it will not create: the store
# comes first — `secrets init` through the same `--entrypoint`, which creates the EMPTY
# store (accounts then go in with `vike-trader account add`, their credentials with
# `vike-trader secrets set --id`). ⚠ `--init` is in an image built from
# the commit that added it or later (`docs/ops/tradehub-container.md`'s first run carries the older
# sequence). There is no template left to
# stage or print, so this image bakes none. On the first start of a fresh folder the entrypoint
# creates the default settings database (`vike-trader secrets init`, the EMPTY store), as the server
# install does, and the trading daemon starts EMPTY until a profile row exists (decision 0260).
COPY entrypoint.sh /opt/vike/entrypoint.sh
COPY vikectl /opt/vike/vikectl

# ── WHERE THE PROJECT IS ────────────────────────────────────────────────────────────────────────
#
# `VIKE_SETTINGS_DIR` names the settings directory OUTRIGHT and beats the project walk
# (`crates/vike-paths/src/state_path.rs`'s `SETTINGS_DIR_ENV`, duplicated in
# `crates/vike-secrets/src/store_locator.rs` and pinned equal by
# `crates/vike-bridge-core/tests/settings_dir_spellings.rs`'s
# `the_settings_dir_variable_is_spelled_the_same_in_both_crates`). 0026 prescribes exactly
# this, and all three shipped systemd units already set it for the same reason: so resolution never
# depends on the working directory.
#
# ⚠ Without it, Docker's default working directory is `/` and the walk finds nothing: no
# credential store (the settings database), no `policy` rows, no state — every venue
# silently on PAPER, with no error, because "no settings" and "settings that say nothing" are
# indistinguishable downstream. The entrypoint refuses to start rather than let that happen.
ENV VIKE_SETTINGS_DIR=/project/settings

# ⚠ `WORKDIR` IS ALSO WARRANTED, and it is not redundant with the line above — it covers a
# different resolver.
#
# `VIKE_SETTINGS_DIR` is honoured only by the `_from` resolvers. The `_from`-LESS ones are
# `$VIKE_SETTINGS_DIR`-BLIND by construction and answer from the working directory, and the tree
# still has live callers of that shape: `crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s
# `CREDENTIAL_STORE_PIN` is the ratcheted roster of library files that reach the credential store
# through a no-override door (`vike_secrets::workspace_settings_dir_from(None)`) — a walk from the CWD
# that no variable redirects. Decision 0095
# removed the one that used to be on this image's path — a proxy reader in
# `crates/bridges/polymarket/src/transport/mod.rs`, whose whole purpose was the second tier that made a
# `.env`-written `POLY_PROXY_*` line take effect (the egress settings are declared rows now, not a
# store this crate opens) — and WORKDIR stays for the rest of that roster.
#
# So the two lines are complementary rather than belt-and-braces: the variable answers for the
# daemon's own boot, and this answers for every resolver the variable cannot reach.
WORKDIR /project

# ── THE OPERATOR-VISIBLE DEFAULTS ───────────────────────────────────────────────────────────────
#
# ⚠ No log LEVEL is baked here. `RUST_LOG` and the `preferences.log_level` row filter the CONSOLE
# only; the file layer defaults to `trace` and captures the `log`→`tracing` bridge, and an
# unattended run once wrote 341 GB and nearly filled the disk hosting a live trading node. A
# container makes this worse, not better: the log lands in the MOUNT, i.e. on the operator's own
# disk. The file level is the `preferences.log_file_level` row of the mounted project's settings
# database, written once before the first start (`docs/ops/tradehub-container.md` has the line).

# ⚠ `/opt/vike/bin` JOINS the base's `PATH` — APPENDED, so the base's own order is untouched.
#
# Without this line a bare tool name does not resolve inside the container. RUN by hand on the CI box
# against the published images: `docker exec <c> vike-trader --version` failed with
# `exec: "vike-trader": executable file not found in $PATH` (exit 127) on 0.1.39 (2026-10-06) and on
# 0.1.49 (2026-10-07), and so did `docker run --entrypoint vike-trader <image>`, while
# `/opt/vike/bin/vike-trader` answered — `docker image inspect` showed the base's `PATH` and nothing
# added. So every `docker exec … vike-trader` an operator typed, and every recipe that spelled one,
# failed. `docs/ops/tradehub-container.md` spells the full path in every recipe, which keeps
# working on every image; this line makes the short form work too, from the first image built
# after it (0.1.49 and older do not carry it).
#
# APPENDED rather than prepended: `/usr/local/cargo/bin` stays FIRST (the `ENV PATH` under the `FROM` —
# it is how the strategy builder finds `cargo`), and no tool link here can shadow a base program.
# Nothing in the image itself NEEDS the line: `deploy/docker/entrypoint.sh` runs every tool through
# its full `$BIN_DIR` path, and `scripts/release_container_image.sh`'s smokes name
# `/opt/vike/bin/<tool>` (or `/usr/local/cargo/bin/cargo`) outright.
ENV PATH=${PATH}:/opt/vike/bin

# The out-of-band kill switch is NAMED BY NOTHING HERE, and that is the design: the sentinel is
# `<VIKE_SETTINGS_DIR>/state/HALT` — the state directory the daemon declares from the settings
# directory it booted with, set above — so it sits inside the mount without a line of its own. It
# must sit inside the mount: a sentinel on the container's writable layer would VANISH on the next
# `docker run`, which is a safety regression rather than an inconvenience.
#   docker exec <c> touch /project/settings/state/HALT   # stop new orders
#   docker exec <c> rm    /project/settings/state/HALT   # resume
# ⚠ This image used to set `ENV VIKE_HALT_FILE=/project/settings/state/HALT`, for the same reason the
# unit named it (the answer then did not depend on the working directory). Decision 0099 retired the
# variable and the daemon REFUSES to start with it set, so a line of it here would build, tag, and
# die at the first `docker run` — `crates/vike-ops/tests/container_deploy/container_image_gate.rs` holds it out.

# ⚠ **THE BIND GUARD IS SATISFIED HONESTLY, AND DELIBERATELY NOT MADE CONTAINER-AWARE.**
#
# A containerised daemon on BRIDGE networking must bind the wildcard inside its namespace for
# `-p` to reach it, and `crates/vike-hub-protocol/src/bind.rs`'s `bind_exposure` classifies `0.0.0.0`/`::`
# as `BindExposure::Public` ON PURPOSE — its doc says they "listen on every interface, which is the
# single most common way this surface gets accidentally exposed". Without an opt-in,
# `bind_decision` returns `BindDecision::Refuse` and the listener never opens, so `-p 7879:7879`
# yields connection refused: Docker publishes to the container's eth0, never to its loopback.
#
# 0026 rules that the guard must NOT gain a `/.dockerenv` probe, because "an address cannot be its
# own consent, because typing the address is the mistake" — a namespace is not a security boundary
# once a port is published, and the process cannot honestly answer a question decided outside it at
# `docker run -p`.
#
# ⚠ **SO THE CONSENT IS THE OPERATOR'S, NEVER THE IMAGE'S** (decision 0280, the owner's ruling of
# 2026-11-12). Until then the entrypoint's plain-start supervisor passed `--allow-public-bind` on
# every start. With full keys minted at first start and `flags.tradehub_control` ON by default, that
# meant one `config.tradehub_addr = 0.0.0.0:7879` row on a `--network host` box opened order sending on
# every host interface, with nobody having said yes. Now a public address is REFUSED at start, the way
# a host install refuses it, and the refusal names the cure. A bridge-network operator who means it
# passes the argument THEMSELVES, after the image name, and the entrypoint hands every CMD argument to
# `tradehub`:
#   docker run … -p 127.0.0.1:7879:7879 <image> --allow-public-bind
# An ARGUMENT, not an `ENV` line: decision 0111 retired the variable, and `vike_config::REMOVED_ENV`
# refuses it at startup. The server install (`vikectl`, `--network host`) passes nothing: it binds the
# `127.0.0.1:7879` door `backend mint-missing` writes, and a loopback bind needs no consent. Remote
# access is `vike-trader backend connect HOST --server-project DIR` over ssh, so a cloud box opens port 22
# and nothing else. `docs/ops/tradehub-container.md` carries the bridge recipe.
#
# What a consenting operator sees: ONE line at startup, `BindDecision::ProceedExposed` announcing the
# address that is now reachable. That statement is TRUE — the process really is listening on every
# interface of its namespace — and the real containment is in the run command, which must publish to
# `127.0.0.1:7879` and not `0.0.0.0:7879`. What makes the exposure ACCEPTABLE rather than merely
# tolerable is that tradehub's remote surface is authenticated — scoped keys with an HMAC nonce
# challenge (`crates/vike-tradehub-client/src/auth.rs`'s `HubKeys`). That is exactly why 0026 clears
# tradehub and BLOCKS `vike-datahub`, which authenticates nothing.

# ⚠ Explicit, though it is also the default: the container twin of the unit's `KillSignal=SIGTERM`.
# SIGTERM raises the daemon's stop flag — the same flag the interactive `shutdown` word raises — and
# the ordinary teardown runs: the resting-order cancel sweep, the strategy-state save, the terminal
# journal snapshot, the feed quiesce, the bounded core join. Stating it here means a future base
# image or tooling default cannot quietly change what `docker stop` sends.
#
# ⚠ **IT NO LONGER REACHES THE DAEMON DIRECTLY, AND THAT IS THE ONE THING TO KNOW ABOUT THE 2026-09-23
# SHAPE CHANGE.** This image used to `exec` the daemon, so `docker stop`'s SIGTERM went straight to
# it. It now runs SEVERAL daemons, so PID 1 is `entrypoint.sh` and the signal lands on a shell —
# which does NOT forward to its children unless it is written to. `deploy/docker/entrypoint.sh`'s
# `serve` installs that trap BEFORE the first daemon starts and stops the daemons one at a time, the
# tradehub first, and `deploy/docker/entrypoint_selftest.sh` proves it by stopping a real process
# tree. If that trap is
# ever lost, this line still sends SIGTERM and NOTHING receives it: the stop becomes a SIGKILL after
# `--stop-timeout` and the resting book is abandoned at the venue, silently.
STOPSIGNAL SIGTERM

# ⚠ NO `USER` line, and that MATCHES the native reference rather than departing from it:
# `deploy/vike-tradehub.service` carries no `User=` either (only the `-the CI box` variant does). The
# image genuinely cannot choose one — the project folder is a bind mount that keeps HOST ownership,
# and the credential store's permissions are reported rather than enforced, so the right uid is the
# host's and only the operator knows it. Pass `--user "$(id -u):$(id -g)"`; the entrypoint warns
# when it finds itself running as uid 0.

# ⚠ BOTH URLs MUST BE PUBLIC, and neither may name the development repository. This image ships to
# Docker Hub and GHCR, so `source` and `documentation` are followed by people who have no account
# here — a private-repo URL 404s for every one of them, silently, and only on their side. Until
# 2026-09-04 both pointed at the private repo, for the whole life of the image. So `source` is the
# MIRROR, and `documentation` is the WEBSITE rather than a repo path: `docs/` is excluded from the
# mirror by publish_mirror.sh's DENY, so a mirror blob URL would 404 exactly as reliably.
LABEL org.opencontainers.image.title="vike-trader" \
      org.opencontainers.image.description="vike trader: the trading daemon, the gateway, the datahub, the backtesthub and the strategy builder in one container under one supervisor, with a live Rust toolchain (docs/decisions/0026, 0035, 0260)." \
      org.opencontainers.image.source="https://github.com/vike-io/vike-trader" \
      org.opencontainers.image.documentation="https://vike.io/docs/trader/" \
      org.opencontainers.image.licenses="FSL-1.1-ALv2" \
      org.opencontainers.image.vendor="vike" \
      io.artifacthub.package.readme-url="https://raw.githubusercontent.com/vike-io/vike-trader/main/README.md" \
      io.artifacthub.package.license="FSL-1.1-ALv2" \
      io.artifacthub.package.keywords="trading,backtesting,crypto,forex,stocks,rust" \
      io.artifacthub.package.alternative-locations="ghcr.io/vike-io/vike-trader"
# The `io.artifacthub.*` keys list this image on artifacthub.io (the CNCF search index); its other
# two required keys, `version` and `created`, are per-build, so `scripts/release_container_image.sh`
# passes them as `--label`. The readme URL is the MIRROR's raw README, public for the same reason as above.

# ── ONE CONTAINER, THE SERVER INSTALL'S SUPERVISOR ───────────────────────────────────────────────
#
# ⚠ **`CMD` IS `tradehub`'s ARGUMENTS, NOT THE CONTAINER'S ONE COMMAND.** The entrypoint runs the
# daemons of the `config.supervised_daemons` row (by default every one, as `--server` runs them: the
# strategy builder, the gateway, the datahub, the backtesthub, the door, the trading daemon and the telegram
# channel) under the server install's own loop, and passes `"$@"` to the trading daemon alone (an operator's
# `--allow-public-bind` included; the image adds none); every other daemon takes its unit's arguments
# (`backtesthub --addr`'s address is a settings row, and `strategy-builder` is given `--sdk-root
# <project>/vendor/vike-strategy-source`). `deploy/docker/entrypoint.sh`'s `main` and `server_args`
# are where that split is written down. A daemon that fails is restarted alone; the container stays up.
#
# Why one container rather than two, and why this does not weaken anything: on a HOST the builder is
# a separate unit for a SYSTEMD reason — `deploy/vike-backtesthub.service` carries `ProtectHome=yes`,
# which puts the toolchain outside that daemon's mount namespace, and
# `deploy/vike-strategy-builder.service`'s `ProtectHome=read-only` is called out there as the one
# deliberate departure. Inside a container there is no `ProtectHome`: the container boundary IS the
# sandbox, so the constraint that forced the split does not exist and one `docker run` is the whole
# product.
#
# ⚠ The cost, stated plainly rather than waved at: user-supplied Rust executes in the same container
# as the process holding live venue keys. That is not a NEW exposure — on the CI box today
# `vike-backtesthub` and `vike-tradehub` run as one account, and a `dlopen`ed strategy file already reads the
# credential store — so one container changes nothing about it. It is worth knowing; it is not an
# argument against this shape. What WOULD be a new exposure is publishing the builder's or the
# backtesthub's port outward, which the paragraph below refuses.
#
# ⚠ The backtesthub and the builder bind LOOPBACK inside this namespace and deliberately stay there:
# `backtesthub` at `127.0.0.1:7880` and `strategy-builder` at `127.0.0.1:7881`, which is not even a
# knob — `crates/vike-strategy-builder/src/builder.rs`'s `bind_address` fixes the IP half in code. So
# `-p 7880:7880` reaches NOTHING, by design: the pair exists to serve `tradehub` and each other over
# this container's own loopback, and the one surface published outward stays tradehub's
# authenticated control port. There is deliberately no public-bind opt-in for them to match the
# tradehub one above — that opt-in would expose the backtesthub, whose job is running
# caller-supplied code, and 0026 already blocks the unauthenticated data plane for less.
ENTRYPOINT ["/opt/vike/entrypoint.sh"]
# ⚠ EMPTY, not `["--config", "/project/settings/tradehub.toml"]` — that argument named a FILE this
# image no longer bakes a template for and the daemon no longer reads (0086: the ACTIVE daemon-profile
# ROW decides the mount now). `--config` still parses if an operator's own `docker run` appends it
# (accepted for one release, its value ignored, a startup warning fires), but the image's own CMD
# names nothing. With no active daemon-profile row `tradehub` starts EMPTY (no strategy, no account)
# and restarts itself into the first profile stored — `vike-trader config profile create daemon`,
# spelled as in the profile block above, is what writes the row, and it gives a PAPER mount.
CMD []
