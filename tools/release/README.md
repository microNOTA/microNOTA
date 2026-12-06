# Release files

`manifest.py` (standard library only) makes and checks the files the website's flasher installs. The contract (files,
manifest fields, the draft and pre-release rule, what fails the job) is `docs/release.md`; the workflow that runs it is
`.github/workflows/release.yml` (tags `v*` and by hand only: a pushed tag signs A and B with the Actions secret `NOTA_RELEASE_KEY`, a run by hand with a throwaway key, `signer` `test`; `docs/release.md`). The signing keys (public halves only) and the commands that
make them: `keys/README.md`. **Manifest format 2** (ten files of the open install kind, B, the signatures; twelve with `--with-locked-install`, which a release does not use).

    python3 -I tools/release/manifest.py check-tag --tag v0.1.0-rc.1     # the tag is v + firmware/Cargo.toml's version
    python3 -I tools/release/manifest.py make --out DIR --bootloader bootloader.bin [--with-locked-install [--bootloader-locked locked/bootloader.bin]] \
        --app FIRMWARE.BIN --updater UPDATER.BIN --elf firmware.elf --updater-elf updater.elf \
        --third-party THIRD-PARTY.md --commit "$(git rev-parse HEAD)" [--tag v0.1.0] [--signer project|test] [--sdkconfig F]
    python3 -I tools/release/manifest.py verify DIR [--sdkconfig F]      # an artifact against partitions.csv, its hashes and signatures
    python3 -I tools/release/manifest.py flash-line DIR [--locked]       # the esptool line of the run summary
    python3 -I tools/release/manifest.py locked-csv [--out FILE]         # partitions-locked.csv (the coredump row is `nodump`)

`make` needs a **product** ELF for A and for B (A built with `--no-default-features`; a default build holds the `TODO` and
`NOT YET` markers and is refused), A's and B's images **already padded and signed** (`--secure-pad-v2`, `espsecure sign_data
--version 2`; `--signer project`: by `keys/project.pub.pem`'s key, `test`: by any key), a bootloader (and, only with `--with-locked-install`, the signed locked bootloader:
`tools/release/locked/bootloader.bin`, `--bootloader-locked` names another), and ESP-IDF's `gen_esp32part.py` (found in
`.embuild`; `--gen-tool` names another), and the notices file of `licences.py` (`--third-party`; `THIRD-PARTY.md`, a release file like
the ELFs: in `SHA256SUMS` and the manifest's `notices` list, never flashed; a file that is not the notices file is refused). The table offset is `CONFIG_PARTITION_TABLE_OFFSET` of the build's generated sdkconfig
(`target/xtensa-esp32s3-espidf/<profile>/build/esp-idf-sys-*/out/sdkconfig`; `--sdkconfig`, else the newest of any profile; a
missing line fails, there is no `0x8000` default). `--project-key` and `--backup-key` name other public keys (the
tests use throwaway ones). `DIR` must be empty or new. Exit status 1 and one `release: …` line per problem on stderr.

The signatures are read here with Python's own RSA-PSS arithmetic (`imagecheck.signed_by`; it agrees with `espsecure verify_signature`
on every fixture of `crates/core/tests/fixtures/sig/`), so `verify` needs no ESP-IDF. By hand, from the finished builds of the check
tree: A is `target/check/size/release-np.bin`, B `release.updater.bin` (both padded; sign them with `espsecure sign_data --version 2
--keyfile K --output OUT IN`), the ELFs `target/xtensa-esp32s3-espidf/release-np/firmware` and `…/release/updater`, the bootloader next
to the first.

Tests: `tools/release/tests/test_manifest.py` and `test_imagecheck.py` (and `test_workflows.py`: the repository conditions of `ci.yml` and `release.yml`), run by the `py` step (`tools/check.sh --py`): the must-fail
the must-fail cases on numbers, on `make` and on a finished folder (for both kinds), each refusal of the images (an unsigned or tampered
A or B, a key that is not the project's, the other kind's descriptor, another version, a locked bootloader with one signature,
a private key in any file) and the happy path with the real `partitions.csv` and the real table tool (skipped where `.embuild` is
absent, as on CI's host job). The signed images are `tests/fixtures/*.bin`, made by `tests/fixtures/make_fixtures.py` with throwaway
keys that exist nowhere afterwards (the public halves are there, `proj`, `back`, `stranger`).

## The licence check (`licences.py`)

    python3 -I tools/release/licences.py [--out THIRD-PARTY.md]    # the `licences` step of the host lane: offline, writes nothing on failure

Standard library only. It runs `cargo metadata --offline --locked --filter-platform xtensa-esp32s3-espidf` and walks the
**normal** dependencies of the `firmware` package (build and dev dependencies never reach the image). Each package's `license`
expression must be met by the allow-list in the script (MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0,
MPL-2.0, CC0-1.0, Unlicense): `OR` takes any allowed side, `AND` needs every side, `A/B` is cargo's old `A OR B`, `WITH` needs an
allowed exception (`LLVM-exception`). `GPL-3.0-or-later` passes only for the project's own crates (no registry source). A missing or
unreadable licence is **unknown**, anything else off the list **disallowed**; both exit 1 and name the crate.

It also reads `components_esp32s3.lock`: each registry component and the ESP-IDF version must match the script's table (a new
component or a moved version is unknown until its `LICENSE` has been read and the table updated), and where the component cache
(`~/.cache/Espressif/ComponentManager`, or `IDF_COMPONENT_CACHE_PATH`) or the `.embuild` ESP-IDF checkout is present, its
`LICENSE` text and the prebuilt libraries' README must agree. ESP-IDF's prebuilt Wi-Fi and PHY libraries (binary only) are
recorded with the licence their README states (Apache-2.0, "Object" form). The Rust standard library built with the firmware
is a fixed set of rows. `THIRD-PARTY.md` (name, version, licence, source) is the release's notices file: after the crates, the
components, ESP-IDF and the standard library it carries the hand-written tables of `OTHER_NOTICES` (the fonts and their authors, the time-zone
data, the bootloaders, the artwork's lettering and drafts, the register values and the idea written again from other projects, the test data
of the source repository); a row naming a licence outside `NOTICE_LICENCES` fails the run, a test checks that each licence has its text in
`LICENSES/` and that every font of `REUSE.toml` is credited. `release.yml` runs it after the build (`env RUSTUP_TOOLCHAIN=esp`, offline)
and passes the file to `manifest.py make`.

Not listed: the third-party C code ESP-IDF carries inside itself (its TLS library, TCP/IP stack, RTOS, C library, file system),
each under its own licence; they ship with ESP-IDF's source and are not enumerated here.

Tests: `tools/release/tests/test_licences.py` (planted unknown, disallowed and build-only cases, the expression grammar, the
lock file), run by the `py` step.

## The locked bootloader

`locked.sh` builds the locked kind's bootloader (`cargo +esp fw-locked --locked`), gates its size (error over 61 440 B, warning from 48 KiB),
and signs it with the project and the backup key (the user's command; `docs/release.md` says when). The result is `locked/bootloader.bin` and
`locked/SOURCE.txt`, committed.

    tools/release/locked.sh --check [--bootloader F]                          # build and size only (what an agent runs); with F, no build
    tools/release/locked.sh sign --project-key P --backup-key B [--bootloader F] [--out DIR]
    python3 -I tools/release/manifest.py check-locked FILE                    # a signed locked bootloader alone: both keys' blocks

`sign` refuses a key inside the checkout, two equal keys, a key that is not the committed public half, a dirty tree (when it builds), a
bootloader over the limit, and a result without a block that verifies with each key (`espsecure verify-signature`, once per key); it writes
into a temporary folder first, so a refusal leaves `locked/` as it was. Tests: `tests/test_locked.py` (throwaway keys, a synthetic bootloader,
skipped without `.embuild`) and `CheckLockedTest` in `test_manifest.py`.

## The built image

`imagecheck.py` (standard library only) looks at what the build carries; its tests are `tools/release/tests/test_imagecheck.py`
(the `py` step; the real espsecure-signed fixture image is the passing case):

    python3 -I tools/release/imagecheck.py descriptor [--profile release|release-np] [--kind A|B] [--image FILE]
    python3 -I tools/release/imagecheck.py digests ELF --present project backup --absent dev
    python3 -I tools/release/imagecheck.py symbols ELF --present NAME... --absent NAME...

`descriptor` (the steps `descriptor` and `descriptor-np`, after `size` and `size-np`, which make `target/check/size/<profile>.bin`;
`descriptor-updater` is `--kind B` on B's `<profile>.updater.bin`)
asserts the ESP image header, `esp_app_desc_t.version` equal to `firmware/Cargo.toml`'s version (`CONFIG_APP_PROJECT_VER` of
`sdkconfig.defaults`; `crates/core/tests/project_version.rs` keeps the two equal) and A's descriptor at file offset `0x120`: kind A,
`K_BOARD_ID`, `K_DATA_GEN`, `min_updater` = `K_UPDATER_VERSION`, nothing else set (B: kind B, `updater_version` = `K_UPDATER_VERSION`). `digests` is part of `--grep-image absent`: the
project's and the backup's key digest must be in the no-placeholders ELF and in B's (`image-grep-updater`; the control) and the development key's must not (it is
built in only with the feature `dev-console`). `symbols` (the step `symbols-updater`) lists the ELF with `nm` and needs each `--present` name in some symbol (the control) and each `--absent` name in none (substring: B has no Wi-Fi, audio, web or USB code). The Rust twin of the digest is `nota_core::update::keys::key_digest`
(`firmware/build.rs` uses it); both equal `espsecure digest-sbv2-public-key`.
