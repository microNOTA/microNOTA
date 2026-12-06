# `sdkconfig-applied`

`applied.py` (standard library only) proves that what we asked ESP-IDF for is what the build got. ESP-IDF drops or renames an
option it does not know without failing, so a line of `sdkconfig.defaults` can be ignored with no message in the build.

The check set runs it after each firmware build as the steps `sdkconfig-applied` (profile `release`) and
`sdkconfig-applied-np` (`release-np`); by hand, after a build:

    python3 -I tools/sdkconfig/applied.py                        # profile release
    python3 -I tools/sdkconfig/applied.py --profile release-np
    python3 -I tools/sdkconfig/applied.py --sdkconfig FILE --defaults sdkconfig.defaults [OVERLAY ...]   # any pair

## What it compares

- The generated `sdkconfig` is the newest `target/xtensa-esp32s3-espidf/<profile>/build/esp-idf-sys-*/out/sdkconfig`
  (`--target-dir` names another target directory, read-only).
- The defaults are the files that build loaded: `config_defaults` of the `out/build/project_description.json` next to the
  sdkconfig (5.5.5 and 6.0 both write it), else the `Loading defaults file …` lines of the build script's `output` (5.5.5
  prints them, 6.0's Kconfig tool does not): `sdkconfig.defaults` and any overlay (`tools/fake-sdkconfig.sh`), in load order, a later line winning. esp-idf-sys's own `gen-sdkconfig.defaults` (the optimisation
  level) is not ours and is skipped. A build whose list lacks `sdkconfig.defaults` is exit 2: the check never guesses which
  files were used.
- `CONFIG_X=v` must read `CONFIG_X=v` (numbers as numbers, so `0x10` equals `16`; strings as text). `# CONFIG_X is not set`
  and `CONFIG_X=n` must stay unset: `# CONFIG_X is not set` or no line at all (Kconfig drops an option whose dependency is off).
- A finding is one line, `<file>:<line>: CONFIG_X=v: what differs`; the last line is the summary the check set shows. Exit 1
  for a finding, 2 when nothing could be compared. A line that is wrong on the IDF in use is a finding to fix in the
  defaults or to record in the decision; the check is never loosened.

On ESP-IDF 6.0 the findings are the renamed options (plan 8.3): each gets 6.0's name with the same effect.

`tests/test_applied.py` (run by `tools/check.sh --py`) holds the synthetic pairs: one wrong value, one missing line, both
`is not set` directions, an overlay that wins and one that a build dropped.

`tests/test_locked.py` holds the locked kind's files in place: `sdkconfig.locked` (the options, the skip-validate line
switched off, no TLS shortcut), the `release-lk` profile and the `fw-locked` alias. The locked build is not part of the check set.
