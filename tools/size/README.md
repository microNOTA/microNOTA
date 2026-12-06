# Size report

`report.py` (standard library only) measures a firmware build: the **app image** (what is flashed), the ELF's sections, and
which Rust crate or IDF component owns the bytes. The check set runs it as the steps `size` (after `fw`) and `size-np` (after
the build without placeholders); by hand, after a build:

    python3 -I tools/size/report.py                       # profile release (the default image)
    python3 -I tools/size/report.py --profile release-np  # the build without placeholders
    python3 -I tools/size/report.py --show <commit>       # a recorded report again (add --profile release-np)

It prints, in this order: the image bytes, the distance of A to its limit (6 815 744 B, 6.5 MiB) and of B (the updater) to
its limit (917 504 B, 896 KiB), **both limits fail: over either the command exits 1**; the sections, the top 30
owners with the rest summed, the sum check, and the change against the nearest recorded commit. The last line is the one
the step shows: `size release: image N B, A +N B, B +N B, K WARN` (`no B` when the build has no updater; `FAIL A over its limit`
or `FAIL B …` after it). B is measured when the ELF `updater` (the firmware's second `[[bin]]`) is beside the app's in the profile's
directory, or named with `--updater-elf` (`--updater-image` takes its padded image); only its image size is measured, its
owners are not.

## What the numbers are

- **Image:** `esptool elf2image --flash_mode dio --flash_freq 80m --flash_size 8MB --secure-pad-v2` (padded as secure boot
  needs it, 37 KB larger than the unpadded one today; not `espflash save-image`) from the `.embuild/espressif/python_env`
  Python of the IDF line in `.cargo/config.toml` (as CI's size gate), into `target/check/size/<profile>.bin`. `--image FILE` takes an existing one (the tests do); `--target-dir DIR` measures another cargo target
  directory (a variant build's `target/<dir>`; its record and image are `<commit>.<profile>.<dir>.json` and `<profile>.<dir>.bin`, so the product's are never overwritten; the compiler and the C library are the build's own: `esp-idf-build.json`'s
  `compiler`, picolibc's tree when the sdkconfig selects it, and a byte-identical archive under a second name is read once).
- **Sections** (from the ELF's section headers): flash code (`.flash.text`), flash read-only data (`.flash.rodata`,
  `.flash.appdesc`), internal RAM code (`.iram0.vectors`, `.iram0.text`) and data (`.dram0.data`), RTC, and beside the image the
  RAM that is not in it: `.dram0.bss` and `.ext_ram.bss` (PSRAM; 0 today: the heap lives there, not static data). Dummy
  sections that only reserve address space are not counted.
- **Owners** (from `.symtab` with sizes; an alias or a symbol inside another is counted once):
  `rust:<crate>` by the symbol's first crate root (legacy `_ZN` and v0 `_R` mangling; a generic instance counts for the crate
  that defines the generic, unlike `cargo-bloat`, see below), `idf:<component>` and `tool:<lib>` by the `lib*.a` archives that define a
  C symbol (the esp-idf-sys build output, the prebuilt Wi-Fi/PHY libraries its `output` file hands the linker, the toolchain's
  `libc`, `libm`, `libgcc`; a name in several archives is told apart by size, then by the object file the symbol table names),
  `other` (a symbol no archive claims), and `(no symbol)`: the bytes no symbol covers.
- **`(no symbol)` is large (about 700 kB of 4.3 MB, almost all read-only data: merged string literals and Rust constants
  have no symbol).** It is shown as a row of its own and counted in the sum; a crate's rodata growth therefore shows in the
  `section flash read-only data` row, not in its own. The sum check compares the owner table with the sections'
  total (within 1 %); a table that is off is marked `OFF`.
- **WARN:** a growth over the warning threshold (32 KiB, exactly 32 KiB is not over) of the image, of a section, or of an owner
  against the baseline is a `WARN` row; a shrink never is; WARN never fails.

## The record

For a clean tree (`git status --porcelain` empty) the report writes
`<git common dir>/check-sizes/<commit>.<profile>.json` (beside `check-passed`; shared by every worktree; the profile is
`release` or `release-np`). JSON, format 1, written atomically:

| Field | Meaning |
|-------|---------|
| `format` | 1 |
| `commit`, `profile` | the full commit id and the cargo profile |
| `image_bytes` | the size of the app image: **what `devrun.size_record_lookup()` reads** |
| `elf_bytes`, `size_a_bytes`, `size_b_bytes` | the ELF file, the limits of A and of B (older records have `slot_bytes` and `ota_bytes` instead) |
| `updater_image_bytes` | the padded size of B's image; absent when the build has no updater |
| `sections` | bytes per group: `flash_text`, `flash_rodata`, `iram`, `dram_data`, `rtc`, `dram_bss`, `ext_bss` |
| `sections_total` | the sum of `sections` (the sum check's total) |
| `owners` | bytes per owner, all of them: `rust:<crate>`, `idf:<component>`, `tool:<lib>`, `other`, `(no symbol)` |
| `archives` | how many `lib*.a` archives were read (0 means every C symbol is `other`) |

**The baseline** is the nearest commit of `git rev-list --first-parent main` that has a record for the profile and is an
ancestor of the measured commit (else the nearest one at all), never the commit itself. `--baseline <commit>` names one.
A tree with uncommitted changes prints the report and writes no record.

## Tests

`tools/size/tests/test_report.py` (the `py` step) writes a small ELF and `ar` archive itself, and a git repository with a
`main` branch: the sections and owners add up, an alias is counted once, 40 KiB more in one crate is `WARN` (a shrink and
exactly 32 KiB are not, an unchanged build is the control), an A over its limit or a B over its limit fails the command (exactly the limit fits), both
distances are on every report, the image is padded with `--secure-pad-v2`, an owner table that is off is marked, a dirty tree writes no record, and the baseline rule.

## Reading the first report, and `cargo-bloat`

The report is the tool of record: `cargo-bloat` 0.12.1 reads only `.flash.text` of our ELF (it fails with "symbols section is
missing" until told the section), sees no rodata, no gaps and no C component, forces `strip = false` and relinks at every call
(about 2.5 minutes, against the report's 5 seconds). Its one gain is the **instantiation view**: a generic instance counts for
the crate that instantiated it (`serde_json`'s `from_slice::<DataFile>` is `nota_core`'s), while this report counts it for the
crate that defines the generic (`serde_json`); in `.flash.text` about 650 kB move that way. For a drill-down by crate or
function, once, in a worktree with its own `target/` (`. ~/export-esp.sh` first):

    cargo +esp bloat -p firmware --release --target xtensa-esp32s3-espidf -Z build-std=std,panic_abort --locked \
        --symbols-section .flash.text --crates -n 30          # without --crates: the functions; --message-format json

Not a check step.
