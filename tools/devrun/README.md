# devrun: board runs from a run file

One command builds the image from the **committed** tree of this worktree, flashes the board, guides the person at the board
through their steps and writes a run folder with a log. The standing permission to flash is limited by code and tests (below).
Standard library only; the entry is a POSIX `sh` wrapper that runs `python3 -I devrun.py`. A complete example of the
run file format is `tools/devrun/examples/smoke.toml`.

```
tools/devrun/devrun run <file>.toml                 # the one command (fish-safe)
tools/devrun/devrun run <file> --dry-run            # prints build, flash, fakes, steps; touches nothing
tools/devrun/devrun compare BEFORE AFTER [-o FILE]  # before/after table of two runs (below)
```

`devrun runbook <file>.toml` prints the steps for the person at the board (they are also written to the run folder as `runbook.md`).

Exit codes: 0 PASS, 1 FAIL (a failed build or flash or step, a check), 2 refused (before anything was built).
A run ends with the analysis, the secret sweep and one verdict line: PASS only when the build, the flash, every step, every check and the sweep passed.

## The run file

```toml
extends = "base.toml"         # optional: a run file beside this one (one level); see "Variants"
[run]
name = "regression"           # run folder: /tmp/opencode/devrun/<name>-<nnnn>/; a-z 0-9 _ -
user_minutes = 12             # the person's time; over 15 is refused; the wait steps may not exceed it
logs = ["NOTA/TELEM.TXT", "NOTA/LOG/FLD_*.LOG"]   # what the card step copies (relative globs); afterwards the card is emptied, unless keep_card = true

[build]                       # all keys optional
features = ["fieldlog", "fake-service"]           # must be features of firmware/Cargo.toml; `dev-console` is added by the harness (the development key signs the update runs' images), except to the field image and a `bin` build
image = "release"             # "field": the field-test image, `cargo +esp fw-field` (profile release-fld, fieldlog, no defaults); `features` add to it (fake-service, dev-prefill)
default_features = true       # false = --no-default-features (without placeholders); not with image = "field"
sdkconfig = []                # overlays after sdkconfig.defaults; tracked files
rustflags = []                # extra target rustflags (--config); non-empty needs target_dir
replace_rustflags = false     # true: rustflags go to RUSTFLAGS and replace .cargo/config.toml's
target_dir = ""               # a separate cargo target dir, so a variant stays warm (the overlays are then absolute paths)
bin = ""                      # one [[bin]] of firmware/Cargo.toml (a throwaway device check) instead of the firmware; its ELF is flashed
updater = false               # true: the updater is built from the same commit (`--bin updater --no-default-features --features updater,dev-console`, the same sdkconfig) after the app and flashed into the `updater` slot before it (only its own ELF `updater.elf`, only that slot); not with `bin` or the field image
sign_app = false              # true: the build's app is also made into a padded image signed with the development key (`firmware.signed.bin`, tools/release/keys/dev.local.pem; `relimages.py`'s pipeline) and written over `app0` after the flash with `espflash write-bin <app0 offset> <file>`, because an update keeps the running app as OLD.BIN only if it has its signature block, which `espflash flash` of an ELF does not make; not with `bin` or the field image
env = {}                      # build-time variables (their values are never written to run.log)

[fakes]                       # optional; started before the flash by fakes.py
lan = { boardset = "<name>", args = [] }          # a board set module under tools/fakeservice/boardsets/<name>.py `cases <run>/fakes/lan`; fakeservice.py <args>
release = { set = "m2", images = "/tmp/images", make_args = ["--a-size", "4400000"], args = [] }
                              # the release stand-in: a release board set module (`boardsets/<name>.py cases <run>/fakes/release --set <all|m2|unfit|older|failure> <make_args>
                              # <images>)` (fixture releases; real signed images from the folder's `<tag>-a.bin` and `-b.bin`, made by relimages.py), then
                              # `releasefake.py --dir <run>/fakes/release/releases --files-host <host of fake.local.toml> <args>` (API port 8444, files port 8445),
                              # log `fakes/release.log`; the build config needs `release_url = "https://<LAN IP>:8444"` (below)
caldav = false
caldav_seed = []              # with caldav = true: tools/caldav/seed.py's arguments, run once the server listens (3 000 objects take about 7 minutes)

[[step]]
kind = "flash"               # exactly one; `files = "/abs/release/folder"` makes it an install by the person at the board: see "The release install"
[[step]]
kind = "user"                # say: shown, then Enter
say = "Wait for Home."
[[step]]
kind = "wait"                # seconds (counted down), why (optional)
seconds = 40
[[step]]
kind = "http"                # get = [paths]: asked of the board (host and token from board.local.toml)
get = ["/api/v1/tasks"]
[[step]]
kind = "page"                # token = false (optional): needs no API token in board.local.toml; do = an action of the LAN fake's board set (needs [fakes] lan): `boardsets/<set>.py page <do> --url http://<host>
do = "sections"              # --out <run>/page/NN-<do>.md` drives the board's page and writes a table of checks (added to checks.md); the
                             # token and the page password go by environment (NOTA_BOARD_TOKEN, NOTA_PAGE_PASSWORD), never on the command line;
                             # exit 1 (a check) or any other (it stopped, PAGE_TIMEOUT_S 300) fails the run
[[step]]
kind = "improv"              # the Improv Wi-Fi client on the console port: after the flash, while the board runs its first setup;
                             # expect = "joined" (default) | "failed", within = seconds for the join and the clock sync (5 to 300, default 60); see "The improv step"
[[step]]
kind = "fake"                # expect = ["POST /v1/responses 200", …], within = seconds (default 0), hint = text (all but expect optional):
                             # the LAN fake's own log (fakes/lan.log) must hold each request; else the run stops, later steps are
                             # skipped except card and note (the logs are still read), and the verdict is FAIL
                             # log = "release": the stand-in's log (fakes/release.log) instead (needs [fakes] release); exactly = ["GET /repos/o/r/releases 200 x1"]:
                             # the request must be in the log exactly that often at the step (x0 too: "no second look"), waited for within the time; expect or exactly is needed
[[step]]
kind = "card"                # the person puts the card in the reader; card.py copies `logs` read-only
encrypted = true             # optional: an encrypted card; nothing is mounted (see card.py below)
[[step]]
kind = "note"                # say: text only

[[check]]                    # value from tools/fieldlog/analyse.py's REGISTRY, op one of < <= == >= >, limit a number
value = "stk_app.min"
op = ">="
limit = 2048

[[line]]                     # lines the field log does not hold: how often a regular expression matches, and every number it captures
name = "look-stack"          # 1 to 40 characters of a-z 0-9 _ -, unique
source = "console"           # console (console.txt without its time and colour codes; a dev-console build) | release (fakes/release.log) | lan (fakes/lan.log)
                             # | card (what the card step copied: `<path> <size>` per file, and `<path>: <line>` for each line of a .TXT up to 4 KiB)
pattern = 'update: look ended .*stack never below (\d+) B free'   # Python `re.search` per line
min = 1                      # default 1; max optional; a missing source file fails the check (no data), never passes it
op = ">="                    # optional, with limit: group 1 of every match, as a number, must keep it (the pattern needs the group)
limit = 2048
```

The `[[line]]` verdicts are a table in `checks.md` (under "Line checks") and fail the run like a `[[check]]`. The console is a source here only
because the update's lines (the self-test, the look's, install's and trial's stack margins, the updater's screen and end) are written nowhere else; the
console thread opens the port a moment after a start, so the first lines of a start can be missing (use a floor of 1, not the number of starts).

Refused before anything runs (exit 2, every reason listed): an unreadable file, an unknown table, key or step kind, a check
value outside the analyser's registry (imported, not copied) or a bad op, `user_minutes` over 15, waits over `user_minutes`,
not exactly one `flash` step, no `[[check]]`. A file without a `user` or `card` step is one **an agent may start itself**;
`devrun --help` shows the command that says which.

## The improv step (`improv.py`)

What the website's flasher does after an install, played from the run file: the harness is an **Improv Wi-Fi serial client** on the console
port (`/dev/ttyACM0`), so a board run can put a blank board on the home network without the browser. It needs
`wifi_ssid` (and `wifi_password`, empty for an open network) in `board.local.toml` and a build whose first setup is not done (a board with
`setup.done` answers *provisioned* and fails the first row). The step, in order, each a row of a table
(`improv/NN-<expect>.md`, added to `checks.md` under "Improv steps"):

1. `state`: *request current state* (sent again every 2 s for 20 s while the board boots) is answered with error *none*, state *ready*.
2. `device-info`: the strings are `microNOTA`, a version, `ESP32-S3` and the device name.
3. `wifi-accepted`: the Wi-Fi command is answered with error *none*, state *provisioning*.
4. `expect = "joined"`: `joined` (state *provisioned*, then the result with the page's address), `address` (`http://a.b.c.d/`) and, when
   `board.local.toml` has a `host`, `address-is-the-boards`; the address also stands in for a missing `host` for the later `http` and `page` steps.
   `expect = "failed"`: the same network with a **wrong password** (`not-the-password`), and `join-failed` (error *unable to connect*, then *ready* again).
   "Nothing was saved" is not seen here: a following `page` step reads the networks list.
5. `password-not-echoed`: none of the board's bytes holds the password sent.

The password goes to the port and nowhere else (not `run.log`, the table, a command line or an error text; the network name neither); `secrets.py`
sweeps both as before. The port is shared with `console.py`: its `tap()` hands the step the raw bytes it reads, its `write()` sends the requests
in 32-byte pieces (the chip's USB Serial/JTAG buffer), so the console capture goes on and holds the board's frames as text. The step is the console's
one use as a source of a check. A run file with an `improv` step is refused before the build without `console.py`/`improv.py`, without `wifi_ssid`,
with a name over 32 bytes or (for `joined`) a password of 1 to 7 or over 63 bytes (the board's own Wi-Fi rules); an `improv` step before the `flash` step is refused.
`tests/test_improv.py` holds the recorded byte stream (two sessions with log text between the frames) and the client's flows against a model of the board.

## The release install (`flash` with `files`)

A first install from a release's files with the documented lines needs no build and no flash by the harness: a `flash` step with
`files = "<folder>"` (absolute or `~/`; no spaces) is the person's own install. The run refuses a folder without `manifest.json` before it makes anything
(a dry run does not look); at the step the harness runs `tools/release/manifest.py verify <folder>` (a folder that does not verify fails the run
before the person is asked), prints the `flash-line` of the manifest and the erase line for a blank board (`esptool --chip esp32s3 erase-flash`),
asks the person to wake the board with the short chord (a blank board draws the hello screen and sleeps within seconds), waits for Enter and for `/dev/ttyACM0` (up to 30 s) and only then starts the console capture, so the
`improv` step finds the board in its first setup (the tutorial). `run.log` names the folder's manifest (format, version, tag, commit, signer). Such a run file has
no `[build]` and no `[run] logs` (nothing is built, the product image writes no card log) and needs no `[[check]]`: its verdict is the `improv`
and `page` tables of `checks.md`; with a `[[check]]` it still reads a card step's logs as before. An agent never starts it (the person installs).
`page` steps of such a run take `token = false` (no API token exists before the page password) and the conductor gets the Improv network in
`NOTA_WIFI_SSID` and `NOTA_WIFI_PASSWORD` (to look for them in the pages).

## Variants (`extends`)

A run file that names another in `extends` (a file name beside it, one level only) is that file with its own `[run]`,
`[build]` and `[fakes]` keys over the other's, its own `[[step]]` list if it has one, and the other's `[[check]]` tables
but those of a value it checks itself, then its own (the analyser's `load_checks` reads them so; the harness copies the
other file into the run folder beside `runfile.toml`).

## The git rule and the build

`git status --porcelain --untracked-files=no` must be empty and `HEAD` must be a branch: else exit 2, no build, no folder (also with
`--dry-run`). The build runs in this worktree: `bash -c '. ~/export-esp.sh && cargo +esp build -p firmware --release --target
xtensa-esp32s3-espidf -Zbuild-std=std,panic_abort --locked …'` with the run file's features, `ESP_IDF_SDKCONFIG_DEFAULTS=sdkconfig.defaults;<overlays>`,
rustflags (`--config target.xtensa-esp32s3-espidf.rustflags=[…]`, which cargo joins with the config's; with `replace_rustflags` the
variable `RUSTFLAGS`, which replaces them), `--bin` and `--target-dir` (then `ESP_IDF_SDKCONFIG_DEFAULTS` holds absolute
paths: `esp-idf-sys` resolves a relative one six levels above its `out/`, right only for `target/`). `firmware` and `bootloader.bin` are copied to
`firmware.elf` and `bootloader.bin` in the run folder. `run.log` names the branch, commit, features, overlays, flags and both SHA-256s.

## The flash and its limits (`flash.py`)

The only command the harness runs that writes to the board (the guard below only reads):

```
espflash flash --port /dev/ttyACM0 --skip-update-check --flash-mode dio --flash-freq 80mhz --flash-size 8mb
    --bootloader <run>/bootloader.bin --partition-table partitions.csv --partition-table-offset 0x10000
    --target-app-partition app0 <run>/firmware.elf
```

`check_command` accepts exactly that shape (checked when the plan is made and again just before it runs): the port is
`/dev/ttyACM0` only; both images are inside the run folder (real paths, so a `..` or a symlink out is refused) and named
`bootloader.bin` and `firmware.elf`; the table is the tracked `partitions.csv` at `CONFIG_PARTITION_TABLE_OFFSET` of the tracked
`sdkconfig.defaults` (a missing line is a refusal, never `0x8000`; a run file's overlay that sets it is refused); the app goes to
`app0` (`firmware.elf`), or, for a run file with `updater = true`, the updater to `updater` (`updater.elf`) as a second command that runs first (the guard reads the board once; no other slot, `nvs`, `otadata`, `reserve` or `coredump`, is ever named). **`write-bin` (`sign_app = true`):** exactly `espflash write-bin --port /dev/ttyACM0 --skip-update-check <app0 offset> <run>/firmware.signed.bin`, run last; the offset is the `app0` row of the tracked `partitions.csv`, the file must be inside the run folder, named so and fit the slot, and the word is refused in every other command (`check_write_command`, a test for each refusal); no argument contains `erase`, `write-bin` or `no-verify` (so no `erase-flash`, `erase-region`,
`--erase-parts`, `--erase-data-parts`). `tests/test_flash.py` has a refusal for each. `espflash flash` writes the bootloader, the
table and the app only: it never erases `otadata`.

**The layout guard:** just before the flash, `espflash read-flash --port /dev/ttyACM0
--skip-update-check 0x10000 0x1000 <run>/board-0x10000.bin` reads the board's table (read-only, one sector, into the run folder;
the read resets the board). A table whose `nvs` row differs from `partitions.csv` is refused; with no table there, a second read
at `0x8000` tells an unmoved board (the old layout's table: refused, the board must be moved once by hand with its `nvs` copied) from a blank one (flashed). A failed read flashes nothing. A refusal fails the run as `flash refused: …`.
**A board new from Waveshare** carries its factory table at `0x8000` and is refused like an unmoved one: erase it once
by hand (`espflash erase-flash --port /dev/ttyACM0`, never the harness), then it is a blank board. The dry run prints the read. A missing `/dev/ttyACM0` (only an `exists` check, the port is never opened here) becomes the step "wake the
board with the short chord, then press Enter". Every command and step is a `run.log` line with the computer's time.

## Run files

A run file is a TOML file as described above; see `tools/devrun/examples/smoke.toml` for a generic run of the product image. Run files that
depend on a particular fake, board state or card preparation say so in a comment header ("Before the command": the config files, the card's state, the board's settings).
A board set module `tools/fakeservice/boardsets/<name>.py` provides the LAN fake's cases (`cases`) and the `page` actions of a run file that names it.

Notes that hold for any run file:

- **A compared run is run as written.** A step the file does not have (a browser login in the web wait moved three values) makes the before/after not the same run; and the card is cleared after every run, an interrupted one too. The size record of the commit (`tools/check.sh --at <branch>`, or `cargo +esp fw --locked` then `python3 -I tools/size/report.py` on the clean tree) is needed for `image_bytes`; without it that check is `FAIL no data`.
- **The product build is `image = "field"`:** it is the one build the harness makes without `dev-console`, so the USB drive starts by itself and the console port is the drive's while it runs (the capture loses the port and finds it again after the stop; `[[line]]` can read what is on `console.txt`). A check that needs the console wants a `dev-console` build.
- **The card step reads `/dev/mmcblk0p1` only:** with a USB reader (`/dev/sda1`) it fails and the logs are copied by hand into `<run>/card/NOTA/` and read with `analyse.py … --since-power-on --assert <run>/runfile.toml`.
- **Cuts of power** (a USB cable and the LiPo's connector out together) and other manual steps are `user` steps with their own `say` text.
- **An encrypted card cannot be read by the card step** without the recovery code, and a board whose card is encrypted writes no field log: a run on such a card needs an `encrypted = true` card step (below) and `[[line]]` checks on the console.
- **Real signed images of another version** for the release stand-in come from `relimages.py` (below), once per commit of the firmware.
- The fake is started without `-I` (it imports its sibling modules).

## usbdrive.py: the computer's side of a USB drive run

`usbdrive.py` is standard library only and never run by the harness (a run holds the port). `usbdrive.py drive [--run PREFIX] [--delete-oldest-memo] [--put FILE] [--no-rate] [--mib N] [--console SECONDS]`
finds the board's drive (SCSI vendor `NOTA`), mounts it through udisks (or takes the desktop's mount), lists the card, checks every memo's WAV header (16 kHz, 16-bit, mono, the data chunk fits the file),
removes what an earlier `pull` left, then the options in this order: `--put` (to `NOTA/FIRMWARE.BIN`, read back by checksum), `--delete-oldest-memo` (the lowest `Rnnnnnnn.WAV` and its `TX/` and `ORG/` companions),
the rate (`--mib` MiB, default 16, O_DIRECT write, O_DIRECT read, compared, removed), and ejects (udisks' `Drive.Eject`). `usbdrive.py pull` writes a 128 MiB file in 1 MiB steps, says `PULL THE CABLE NOW`
after 8 MiB and expects the write to fail (exit 0). `--console SECONDS` reads `/dev/ttyACM0` after the eject (hand-run only). The result is one JSON line and
`usbdrive-<time>-<mode>.json` in the newest `/tmp/opencode/devrun/<PREFIX>-*` folder. Tests: `tests/test_usbdrive.py` (the parts that need no drive).

## cardprep.py: the card for a run's steps

`python3 -I tools/devrun/cardprep.py [--init] [--firmware FILE] [--fill] [--unfill] [--clear-upd]` is one command at a step that changes the card (it is not a run step and
never reads a log): the card in the computer's reader is mounted read-write with `udisksctl` (through `card.py`), must hold a `NOTA` folder at its root (`--init` makes it on a card whose
root is empty, the state a run leaves it in; any other card is left alone, in words), gets the actions in the order `--clear-upd` (`NOTA/UPD/NEW.BIN`, `NEW.TMP`, `OLD.BIN`, `NOTA/FIRMWARE.BIN`;
`PLAN.TXT` stays), `--unfill`, `--firmware` (copies a release image of at most 8 MiB to `NOTA/FIRMWARE.BIN`), `--fill` (filler files `FILL0000.BIN` ... at the root, 2 GiB each,
made with `posix_fallocate`, so no data is written: until 8 MiB are free, under the update's 16 MiB), is synced and unmounted. Nothing outside the mount point is touched. FAT32's `fallocate` takes
a second on this computer's kernel. Tests: `tests/test_cardprep.py`.

## relimages.py: real signed images of another version

`python3 -I tools/devrun/relimages.py <run file> <version>... [--out /tmp/opencode/f10-images]` builds the committed tree at each version (the version is
`CARGO_PKG_VERSION`, so another version is another build) in the sibling worktree `<checkout>-relimages` (made on first use, `.embuild` reflinked, a cold first
build of about 25 minutes, later ones incremental): the four places of `docs/release.md` step 1 are set, the app and the updater are built exactly as the run file builds
them (its features, `NOTA_CONFIG` of `fake.local.toml`; the updater with `updater`), `esptool elf2image --secure-pad-v2` and `espsecure sign_data` with the development key make
`<out>/v<version>-a.bin` and `-b.bin` (`imagecheck.py descriptor` checks each: the version, the kind), and the tree's files are put back. It refuses a detached
head, a tracked change and a version that is none. The stand-in hands the files to `make_releases.py` as `--app-image` and `--updater-image`;
only `dev-console` builds trust the development key. Tests: `tests/test_relimages.py` (stub builds and tools).

## fake.local.toml (git-ignored): the build config of a run with the LAN fake

The firmware reads `tx_service_url` only in a `dev-prefill` build, from the file `NOTA_CONFIG` names; without it a `fake-service` build sends the memo, with the
person's own key, to the **real** service (the serial line `build configuration: … tx_service_url: <none>` shows it). So a run file with
`[fakes] lan` and `fake-service` in its features must also have `dev-prefill`, and the harness sets `NOTA_CONFIG` to this file and refuses the run (exit 2,
before anything is built) when the file is missing, holds a key that is a secret (the image is kept in the run folder, where the sweep would delete it), is not
an `https://` URL, or names another port than the fake's `--port`. With `[fakes] release` the file also needs `release_url = "https://192.168.1.5:8444"` (the
stand-in's API port; `tx_service_url` is then needed only for a LAN fake) and the stand-in's redirect and certificate name that host. The file is `tx_service_url = "https://192.168.1.5:8080"`, optionally `tx_api_key = "fake-key"` (only a value that starts with `fake` is accepted: the fake takes any
key, and the board's pre-fill writes it once, only into an empty store, so a board without a key gets one and a board with a key keeps its own), and nothing else; a `dev-prefill` build also reads `tz` from it.

## board.local.toml (git-ignored, `*.local.*`)

```toml
# board.local.toml: the board's page address and an API token for the http step; never commit it
host = "192.168.1.50"        # optional: left out, the http step asks for the address typed from the web screen; a plain IP (nota.local needs mDNS)
token = "paste an API token made on the page"
password = ""                 # optional: the page password, for a page step's login (a secret: swept like the token)
card_label = ""               # optional: the card's volume label, checked by the card step (the spare card has none)
wifi_ssid = ""                # an improv step: the home network the board is told to join (not swept; never printed)
wifi_password = ""            # an improv step: its password, empty for an open network (a secret: swept; sent to the port only)
```

## The run's parts

In order: validate, git rule, build, **fakes**, flash, **console**, steps, stop, **analysis**, **sweep**, verdict.
`devrun.py` loads these siblings by path; `devrun.finish(ctx)` is the end of a run. Every outside effect goes through `devrun.Env`
(`runner`, `flash_runner`, `capture`, `input`, `sleep`, `exists`, `out`, `http`, `hooks`, `size_lookup`), so the host tests run the whole flow
on stand-ins.

- `fakes.py` (`start(rf, repo, run_dir, log)` → `.stop()`): runs the board set's `cases <run>/fakes/lan`, starts `fakeservice.py` with the
  run file's arguments plus `--evalset-cases` and `--evalset-answers` (the board set's output), waits until its port answers (`--port`,
  default 8443; `--port 0` and a port that already answers are refused), keeps the logs in `<run>/fakes/`, stops the process groups at the
  end and on Ctrl-C. A fake that does not start fails the run before the flash. `--api-key` and `--outlet-token` values are `<hidden>` in
  `run.log` and the dry run. **CalDAV** (`caldav = true`, `fakes.caldav_hook`): `tools/caldav/reset.sh` (stops an earlier
  server and rewrites the seed), then `tools/caldav/start.sh` with `CALDAV_LOG=<run>/fakes/caldav.log` (the request log, passwords masked),
  then the wait for `CALDAV_PORT` (default 5232), then with `caldav_seed` `python3 -I tools/caldav/seed.py <args> --base-url
  https://127.0.0.1:<port>` to its end (output in `fakes/setup.log`); a port that still answers after the reset, a missing script, a failing
  reset or seed, a server that exits (no venv, no certificate) or never listens fails the run before the flash. It is stopped with the LAN fake.
- `console.py` (`start(run_dir, log)` → `.stop()`): after the flash a thread reads `/dev/ttyACM0` (`os.open` read-only, `termios` raw) into
  `console.txt` as `<ISO time>  <text>`; on a loss it writes `-- console lost` and tries the path every 200 ms (`-- console reopened`).
  Never a failure of the run and never the source of a check, but for the `improv` step (`tap()`, `write()`, above) and `[[line]]` checks.
- `card.py` (`copy_logs(rf, run_dir, log, board, env)` → problems): asks for the card, waits for `/dev/mmcblk0p1`, `udisksctl mount -b … -o ro`,
  `findmnt -n -r -o TARGET,OPTIONS,LABEL -S …`, copies the run file's `logs` globs to `<run>/card/` (same relative names), `udisksctl unmount`.
  A mount without `ro` is unmounted and fails the run; with a `card_label` set, a card with another volume label is not read (none by default); a card mounted by someone else
  is used only when read-only and left mounted. **The card is emptied at the run's last card step** (every run uses the dedicated test board with its spare card): after the logs are copied and the read-only mount is unmounted, the harness mounts the card read-write once more (`udisksctl mount -b /dev/mmcblk0p1`; findmnt must say `rw`), checks that its root has a `NOTA` folder (any other card is left alone, said in words), deletes every entry of the root (a symlink is unlinked, never followed), syncs and unmounts. Never when the logs were not copied, the label check failed, the card was mounted by something else, or more steps follow the card step (it goes back into the board). `[run] keep_card = true` keeps the card as it is. The next run starts on an empty card: the first start creates `NOTA/`.
- The analysis: `tools/fieldlog/analyse.py --assert runfile.toml` over `card/**/TELEM.TXT`, `FLD_nnnn.LOG` and a throwaway device check's run log `<TAG>_nnnn.LOG` (its `RESULT` lines are the checks' `run.<key>` values; the console is never read)
  writes `report.md`, `checks.md` and `values.json` into the run folder, with `image_bytes` from `env.size_lookup` and **always with `--since-power-on`** (the sessions before the run's power-on start, the old image's, are left out; see `tools/fieldlog/README.md`). `size_record_lookup(repo, commit, profile)` reads `<git common dir>/check-sizes/<commit>.<profile>.json` (`release`, or `release-np` for a run file with `default_features = false`: the product image, not the run's own with `fieldlog`); no record, no `image_bytes`, and `run.log` says so. A run with
  no such file cannot pass: an agent-startable run (no `card` step) has nothing to read yet.
- **An encrypted card** (`card` step with `encrypted = true`): nothing is mounted. `lsblk -n -r -o NAME,TYPE,FSTYPE /dev/mmcblk0`
  must show no partition and no file system (a card taken out alone shows nothing usable); then the harness runs, on the person's
  terminal, `sudo dd if=/dev/mmcblk0 of=<run>/image/card.img bs=1M count=512 status=progress` (the person's password; the card is only read)
  and `python3 -I tools/cardcrypt/recover.py decrypt <run>/image/card.img <run>/image/plain.img`, which asks for the recovery code (never
  on a command line or in a file). The plain image is extended (sparse) to the volume's size from the header so that **`7z`** (needed on
  the computer) opens the file system, the `logs` globs are extracted into `<run>/card/`, and the image is cut back. The card is never
  written and never emptied. The first 512 MiB hold the file system's tables and a run's files (FatFs takes clusters from the front).
  Tests: `tests/test_card_encrypted.py` (a fixture image; the real `7z` when installed).
- `secrets.py`: the needles (six characters or more) are the string values of `firmware/nota.local.toml` and `board.local.toml` except under
  `host`, `card_label`, `wifi_ssid`, `tz`, `ntp_servers`, `log_level`, `tx_service_url` (a new key is a secret), the fake's `--api-key` and
  `--outlet-token` (and `FAKESERVICE_KEY`, `FAKEOUTLET_TOKEN`), the run file's build `env` values and `tools/caldav/config.local/secret`.
  Every file of the run folder holding one (copied card files and images too; not the harness's own `runfile.toml` and the steps file) is
  deleted and the run fails naming the file, never the secret.
- `compare.py`: `devrun compare BEFORE AFTER [-o FILE]` (run folders or `values.json`) writes `before-after.md` into AFTER's folder: one row per
  value, the tolerance of its kind (time +10 % or +50 ms the larger, heap −2 KiB, stack −256 B, size +64 KiB,
  awake time +5 %, `heapuse` (the TLS heaps) +2 KiB, `none` equal); the edge passes; a value on one side only, or a changed kind or unit, is a FAIL. Exit 0, 1 or 2.

Tests: `python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'` (part of `tools/check.sh --py`); no test opens the port.
