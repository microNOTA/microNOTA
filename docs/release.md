# The release: what CI publishes for the website's flasher

micronota.io flashes released firmware
from the browser and fetches these files from this repository's GitHub Releases (the site's own repository, `microNOTA/micronota.io`,
reads this contract; nothing else in this repository depends on it).

> **Format 2.** A release carries the updater **B** (its own slot
> `updater`, `ota_1`), A's signed image (the file the device downloads and the card takes, `FIRMWARE.BIN`) and the files of the **open
> install kind**. The locked install kind (`bootloader-locked.bin`, `partition-table-locked.bin`, `locked_parts`) is built into
> `manifest.py` but **not released**: `make` adds it only with `--with-locked-install`, which `release.yml` does not pass, until the
> locked kind's spare-board run has passed. `manifest.py` makes and checks these files. What signs A, B and the locked bootloader, and the
> job that does it, is `release.yml`: it builds A and B, signs them and makes the format-2 files; the locked bootloader is
> signed by the maintainer with `tools/release/locked.sh` and only copied by the job; the secret `NOTA_RELEASE_KEY` of the
> environment `release` is the project key.

## Cutting a release (the maintainer)

1. Set `version` to `X.Y.Z` or `X.Y.Z-rc.N` in `firmware/Cargo.toml`, `crates/core/Cargo.toml` (the device shows core's `FIRMWARE_VERSION`; a test compares the two) and `CONFIG_APP_PROJECT_VER` of `sdkconfig.defaults`, with the lock file following; the 98 UI goldens that show the version change with it (`UPDATE_SNAPSHOTS=1 cargo test -p nota-ui-snapshots`, and the same with the `-p nota-core -p nota-ui -p nota-sim -p nota-ui-snapshots --features fieldlog` set of `check.sh`'s `test-fieldlog` step; then look at them). The change reaches this repository's `main` like any other, as a pull request, squash-merged once CI is green; a version change travels alone.
2. On that `main` commit, in a clone of this repository (fish):

       git switch main; and git pull --ff-only
       python3 -I tools/release/manifest.py check-tag --tag vX.Y.Z --cargo-toml firmware/Cargo.toml
       git tag -a vX.Y.Z -m vX.Y.Z; and git push origin vX.Y.Z

   `check-tag` prints the channel and whether the tag matches `firmware/Cargo.toml`. The workflow `.github/workflows/release.yml` runs for a pushed tag `v*` and by hand, nothing else (no minutes on a push to `main`); a tag run waits for the owner's approval of the environment `release` (the run's **Review deployments**).
3. The tag must be `v` + the version of `firmware/Cargo.toml`, else the first step fails, before the build.
4. The job builds the **product** firmware A (`cargo +esp fw --no-default-features --locked`: no placeholders; the `firmware` job of `ci.yml` builds the default image with them) and the updater B (`cargo +esp fw-updater --locked`), runs the gates (TLS lines, the release grep `absent` for both ELFs, both padded images under their size limits by `tools/size/report.py`), **signs A and B** (below), makes the files, checks them again (`manifest.py verify`, which also checks the committed locked bootloader's two signature blocks) and uploads them as the artifact `release-<sha>`.
5. For a tag it also creates a **draft** GitHub Release of this repository holding the files. Check them (`gh release download vX.Y.Z -D <empty folder>`, then `python3 -I tools/release/manifest.py verify <folder>`: `signer` `project`), write the notes (what the release does, the hardware, install and update, limits and previews, the checksums' file) and publish it (`gh release edit vX.Y.Z --notes-file <notes> --draft=false`); the `CHANGELOG.md` section gets the date in the next change. A tag `vX.Y.Z-rc.N` is marked a **pre-release** (the website's *preview* channel), any other tag a release (*stable*). A second run for the same tag fails (`gh release create` refuses an existing release): delete the draft first.
6. By hand (`gh workflow run release.yml --ref <branch>`) the job makes the same files from that branch as the artifact only, no release: a dry run (`gh run download <id> -D /tmp/rel`), signed with a throwaway key (`signer` `test`: no device trusts these images; the website never publishes them). Without a tag the channel follows the version in `firmware/Cargo.toml`.
7. **Once, before the first tag (the maintainer; done for `v0.1.0`):** the project key's private half becomes a secret of the environment `release` (fish; nothing is echoed). The environment has the owner as its only reviewer and accepts only `v*` tags; create it first, then:

       gh secret set NOTA_RELEASE_KEY --env release < ~/.local/share/micronota/keys/project.pem

   Only the signing step of a **pushed tag** reads it (the `env` of that one step; the job names the environment `release` for a pushed `v*` tag only, so the tag run waits for the reviewer's approval; a run by hand, a pull request and `ci.yml` never name it and never see the secret). The step writes it under `umask 077` to `$RUNNER_TEMP`, outside the checkout and `dist/`, signs `FIRMWARE.BIN` and `UPDATER.BIN` with `espsecure sign-data --version 2`, and removes the file on every exit. `manifest.py` refuses a release in which any file holds a private key, and a project-signed image that `keys/project.pub.pem` does not verify (a wrong secret fails the job). GitHub masks the secret in the logs; nothing prints, uploads or caches it.

## The files

Ten files (twelve with the locked kind, which a release does not have). A, B and the bootloaders are **signed**: A and B (`FIRMWARE.BIN`, `UPDATER.BIN`) by the project key (or, in a run by
hand, by a throwaway key: `signer` `test`), each padded to the 4 KiB (`--secure-pad-v2`) and followed by the signature sector; the locked
bootloader by the project key and the backup key (two blocks, signed once by the maintainer with `tools/release/locked.sh`; below). The same `FIRMWARE.BIN` and
`UPDATER.BIN` serve both kinds and the over-the-air update; on the card the owner puts it at `NOTA/FIRMWARE.BIN`, and the device moves it to `NOTA/UPD/NEW.BIN` when the install starts.

| File | What | Flashed at |
|------|------|------------|
| `bootloader.bin` | the open kind's second-stage bootloader (rollback on) | `0x0` |
| `bootloader-locked.bin` | the locked kind's: secure boot v2 and flash encryption, signed by the project and the backup key | `0x0` (locked install) |
| `partition-table.bin` | the binary of `partitions.csv` (0xC00 bytes, ESP-IDF's `gen_esp32part.py`) | the build's `CONFIG_PARTITION_TABLE_OFFSET` (`0x10000`) |
| `partition-table-locked.bin` | the same table with the `coredump` row `nodump`, data, undefined (no core dump on a locked device), made from `partitions.csv` by `manifest.py locked-csv` | the same (locked install) |
| `ota_data_initial.bin` | the `otadata` partition's size of `0xFF`, so a flashed board boots `app0` | `otadata`'s offset in `partitions.csv` (`0x21000`) |
| `FIRMWARE.BIN` | A, signed (the app image: `esptool elf2image`, dio, 80m, 8MB, padded, signed) | `app0`'s offset (`0x30000`) |
| `UPDATER.BIN` | B, signed | `updater`'s offset (`0x6F0000`) |
| `firmware.elf`, `updater.elf` | the ELFs, for crash decoding; **never flashed** | |
| `THIRD-PARTY.md` | the third-party notices: every dependency of the image with its licence (`tools/release/licences.py`, which fails on an unknown or disallowed licence), the fonts, the time-zone data, the bootloaders, the artwork and the other third-party material; **never flashed** | |
| `SHA256SUMS` | `sha256sum -c` format, every file but itself | |
| `manifest.json` | below | |

The offsets of the flashed parts come from `partitions.csv`, never from the script; the bootloader's `0x0` is the chip's, the table's is `CONFIG_PARTITION_TABLE_OFFSET` of the build's generated sdkconfig (`--sdkconfig`, else the newest build's; never assumed). **`nvs` (`0x11000` to `0x20FFF`, the encrypted settings) is never written**: an install keeps the networks and keys; erasing it is a separate, confirmed choice of the flasher. A board flashed before the current layout has the old one (table `0x8000`, `nvs` `0x9000`): it is moved once with its `nvs` copied, never by these files.

## `manifest.json` (format 2)

```json
{
  "format": 2,
  "version": "0.1.0-rc.1", "tag": "v0.1.0-rc.1",
  "channel": "preview", "prerelease": true,
  "commit": "<git sha of the build>",
  "chip": "esp32s3", "board": "waveshare-esp32-s3-epaper-1.54-v2",
  "flash_size": "8MB", "flash_mode": "dio", "flash_freq": "80m",
  "signer": "project",
  "parts": [
    {"name": "bootloader", "file": "bootloader.bin", "offset": 0, "size": 14448, "sha256": "…"},
    {"name": "partition-table", "file": "partition-table.bin", "offset": 65536, "size": 3072, "sha256": "…"},
    {"name": "ota_data_initial", "file": "ota_data_initial.bin", "offset": 135168, "size": 8192, "sha256": "…"},
    {"name": "app", "file": "FIRMWARE.BIN", "offset": 196608, "size": 4919296, "sha256": "…"},
    {"name": "updater", "file": "UPDATER.BIN", "offset": 6488064, "size": 528384, "sha256": "…"}
  ],
  "locked_parts": [ only with the locked kind, which a release does not have: same names and order: bootloader-locked.bin, partition-table-locked.bin, then the three shared files ],
  "ota": {"file": "FIRMWARE.BIN", "size": 4919296, "sha256": "…", "data_generation": 1, "min_updater": 1},
  "updater": {"file": "UPDATER.BIN", "version": 1},
  "debug": [{"file": "firmware.elf", "size": 5727220, "sha256": "…"}, {"file": "updater.elf", "size": 855120, "sha256": "…"}],
  "notices": [{"file": "THIRD-PARTY.md", "size": 14500, "sha256": "…"}]
}
```

`parts` (the open kind) and, in a release made with `--with-locked-install`, `locked_parts` (the locked kind) are the lists to flash, in offset order (offsets and sizes in bytes, decimal); the website offers the locked one only after a warning, and a release without the list offers none. `tag` is `null` for a run by hand; `channel` is `preview` exactly when the version has `-rc.`, else `stable`; the board is the non-touch V2, the only one supported (a later board gets its own `board` value). `signer` is `project` (a tag run) or `test` (a run by hand with a throwaway key: images no device trusts, never published). `ota.data_generation` and `ota.min_updater` are read from A's descriptor and `updater.version` from B's, so the manifest cannot disagree with the images. **The device reads only `format`, `version`, `board`, `chip` and `ota`** (`update::manifest`; a manifest without them or with another `format` is ignored); the website reads the rest. `format` rises when a field changes meaning.

The flash line of the job's summary (shown there for every run; `flash-line DIR --locked` for the locked kind) is made from the manifest:

    esptool --chip esp32s3 write_flash --flash_mode dio --flash_freq 80m --flash_size 8MB 0x0 bootloader.bin 0x10000 partition-table.bin 0x21000 ota_data_initial.bin 0x30000 FIRMWARE.BIN 0x6f0000 UPDATER.BIN

## What fails the job

`tools/release/manifest.py make` stops before writing anything when, **for either kind**: a part to flash overlaps the `nvs` partition or another part; a part is larger than its partition (the bootloader than the 64 KiB before the table, the table than its sector); a part or a partition ends beyond the 8 MB flash; two partitions overlap, or one overlaps the table's sector or starts before it; the table offset is missing from the sdkconfig or not on a sector. And when: a bootloader does not start with the image magic `0xE9`; an ELF (`firmware.elf`, `updater.elf`) is not a product image (it holds a sample title, `TODO`, `NOT YET`, the test CA's subject or a field-log word: the lists of `tools/check.sh`'s `--grep-image absent` are read from `check.sh` and `sample.rs`, not copied); `FIRMWARE.BIN` or `UPDATER.BIN` is not a padded image with a signature sector, has no block whose RSA-PSS signature verifies (the check is Python's own arithmetic, standard library only), or, with `signer` `project`, none by `tools/release/keys/project.pub.pem`; A's descriptor is not kind A, B's not kind B, either names another board or has another version than `firmware/Cargo.toml`'s, or A's `min_updater` is above B's own version; the locked bootloader lacks a valid signature of the project key or of the backup key (`keys/backup.pub.pem`); an input holds a private key (a PEM header with the first line of its body: the header alone is a string constant in the TLS library of every image); `THIRD-PARTY.md` is not the notices file `tools/release/licences.py` writes (it must start with its heading); or the tag differs from the version.

`verify` repeats the layout rules on the manifest's own numbers (with `--sdkconfig`, the table offset must be the build's) and also checks the hashes, `SHA256SUMS`, the blank `otadata`, that both binary tables hold the rows of `partitions.csv` and of the locked table, that `ota`, `updater`, `debug` and `notices` agree with the files and the images' descriptors, the signatures and the keys as above, and that **no file of the folder holds a private key**. The locked bootloader (`tools/release/locked/bootloader.bin`) is `make`'s default for `--bootloader-locked`.

## Choices

- **Partition-table tool** (both tables): ESP-IDF's `gen_esp32part.py` from `.embuild/espressif/esp-idf/*/components/partition_table/`: the job builds with it present (the `.embuild` cache or the build itself), it is the tool ESP-IDF's own build uses (its `partition-table.bin` is byte-identical), and it needs nothing installed. `espflash partition-table --to-binary` would need `cargo install espflash` on the runner for the same bytes.
- **Own workflow file**, not a job in `ci.yml`: a `tags:` trigger in `ci.yml` would start its other jobs on every tag, and the existing jobs stay as they are. The toolchain steps are repeated (not a reusable workflow, which would edit the firmware job).
- **One secret, `NOTA_RELEASE_KEY`, in the environment `release`:** the project key, read by the tag run's signing step only (the job names the environment for a pushed `v*` tag only). The draft is made with the job's own `github.token`, `contents: write` for this job only. "A tag run" is a pushed tag (`github.event_name == 'push'` and `github.ref` under `refs/tags/v`): a by-hand run on a tag's ref is a run by hand (throwaway key, no draft).
- **B and the sizes:** B comes from `cargo +esp fw-updater --locked` into the same `release` profile (one esp-idf-sys build, so the cache of `ci.yml`'s firmware job still serves); the padded images and both size gates are `tools/size/report.py --profile release --no-record`'s, the limits of the check set, so none is copied into the workflow. No job is added: B's build is the one added cost.

## The locked bootloader: when it is signed again

`tools/release/locked/bootloader.bin` is built and signed **by the maintainer, on their machine, not by the release job**: it carries the
project key's block and the backup key's, and the backup key never reaches the machine or the secret that holds the project key
(keys/README: the vault, `/dev/shm` for the run). `SOURCE.txt` beside it names the commit, the ESP-IDF version, the hashes of
`sdkconfig.locked` and `sdkconfig.defaults`, both sizes and the two key digests. The job copies the pair into the release and
`manifest.py verify` checks both blocks against `tools/release/keys/*.pub.pem`.

**Sign it again after** an ESP-IDF bump (`ESP_IDF_VERSION` in `.cargo/config.toml`) or any change of `sdkconfig.locked` (or of a line of
`sdkconfig.defaults` that reaches the bootloader). `tools/release/locked.sh --check` builds the locked kind, checks the size (an error over
61 440 B, a warning from 48 KiB) and says whether the committed `SOURCE.txt` still matches the IDF and `sdkconfig.locked`. `sign` is
the maintainer's command (fish):

    tools/release/locked.sh sign --project-key ~/.local/share/micronota/keys/project.pem --backup-key /dev/shm/nota-keys/backup.pem

(the tree must be clean; the keys must be the committed public halves; nothing is written on a refusal; then `git add tools/release/locked`
and commit).
