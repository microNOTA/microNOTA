# The guard

`guard.py` (standard library only) keeps the development process out of the public code: requirement, decision, task and
scenario numbers, spike names, spelled parameter names, pointers to the project's private planning documents and the
project's old name. Code says the fact itself ("measured on the board: 390 ms after the tone's end"), never where it was
decided. The check set runs it as the quick step `guard`; by hand:

    python3 -I tools/guard/guard.py                  # every public path: enforced paths fail, the rest print a count
    python3 -I tools/guard/guard.py --list crates/audio   # every hit under a file or folder, to clean it up (exits 0)
    python3 -I tools/guard/guard.py --all-enforce    # every path fails (the export check and the public CI)
    python3 -I tools/guard/guard.py --all-enforce --if-public   # the same, but only in a tree without an allow-list (CI's one file serves both repositories)
    python3 -I tools/guard/guard.py --spdx           # the licence-header check (on in patterns.toml; forces it on)

A hit prints `path:line: rule: text` (a file or folder name: `path (name): rule: text`). The last line is the one the step
shows: `guard ok: 0 hits in enforced paths, N hits in K report-only files` (`guard FAIL: …` and exit 1 when an enforced path
has a hit; exit 2 for a broken pattern or look-alike line).

## What it reads

- **The paths:** the tracked files (`git ls-files`); in the private repository only the ones `tools/publish/allow.txt` marks
  public, when that file exists. Contents come from the working tree, so an edit counts before its commit. A file with a NUL
  byte in its first 8 KiB is binary: only its name is checked.
- **`patterns.toml`:** the expressions. `[[content]]` runs on every text file and on every file and folder name, `[[name]]`
  on names only; a folder's name hit is reported once, not for each file in it. Where two matches overlap, the longer one is
  the hit (a feature and task pair is one hit). `[spdx]` holds the licence header and the file types that need it (on: a source file
  without the header is a hit that fails in every path, not only the enforced ones). Files `REUSE.toml` annotates and `*.lock` are exempt, except where
  an annotation only adds to the file's header (`precedence = "aggregate"`: the glyph tables and `tzdb.rs`); the header comes
  first, after a shebang.
- **`lookalikes.txt`:** `path:regex` lines for text that matches a pattern but is no process reference (a register, a font
  name, a test vector). A hit passes when a match of the regex on the same line covers it, and only in the paths given
  (`*` one name, `**` any depth, `dir/` a folder). Most look-alikes need no line: the patterns already let a hex value, a GPIO
  number, `ESP32-S3` or a code-form constant (`P_REC_START`) pass. Every line has a comment saying why; keep it short.
- **`enforce.txt`:** the paths in failing mode, one a line (`dir/` a folder, `!path` takes one back out, the last matching
  line wins). Every public path is listed (one line, `**`); a path taken out with `!path` only reports, which is how a
  batch of new files can be swept in steps.

`patterns.toml` and `lookalikes.txt` hold the words the guard looks for, so only their names are checked. Its own tests write
those words in two parts and check that `tools/guard/` has no hit.

## Tests

    python3 -I -m unittest discover -s tools/guard/tests -p 'test_*.py'

A case the guard finds and a look-alike it lets pass for every pattern, the names, binary files, the modes, the allow-list,
the look-alikes, the licence header in each comment form, and the guard's own folder. The check set's `py` step runs them.
On the whole tree the scan takes about 2 s (eight processes; 10 s in one).
