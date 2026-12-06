# Contributing to microNOTA

Thank you for looking at microNOTA, an open-source pocket voice recorder written in Rust on ESP-IDF. Bug reports, questions,
documentation fixes and code are all welcome. By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Before you start

- **A bug or an idea:** open an issue and pick the matching form. For anything bigger than a small fix, say what you plan to do
  before you spend a weekend on it: the project is small, has a fixed shape (a very energy-efficient recorder first, everything else
  optional) and not every good idea fits.
- **A security problem:** do not open an issue. Follow [`SECURITY.md`](SECURITY.md).
- **Where things are:** [`AGENTS.md`](AGENTS.md) is the project's rulebook: the hardware, the repository map, the commands and the
  conventions. Each crate has its own `AGENTS.md` with the rules and measured facts of that area. The board's facts (pins, buses,
  memory, timings) are in [`docs/hardware.md`](docs/hardware.md). [`docs/architecture.md`](docs/architecture.md) explains how the
  parts fit together, [`docs/building.md`](docs/building.md) the build from a clean machine, and [`docs/card.md`](docs/card.md),
  [`docs/web.md`](docs/web.md) and [`docs/api.md`](docs/api.md) the card's files, the device's page and its API.

## Build and test

You need Linux, the pinned Rust toolchain (`rust-toolchain.toml`) and, for the firmware, the Espressif `esp` toolchain installed
by `espup`, plus `ldproxy` and Python 3. Each shell that builds firmware needs `. ~/export-esp.sh` first. The exact versions and
every command are in `AGENTS.md` §4; the ones you use most:

```sh
cargo test --locked                  # the host tests: every rule lives in portable crates and is tested here
cargo +esp fw --locked               # the firmware build
tools/check.sh --list                # every step of the full check set, with its command
tools/check.sh                       # the full check set
tools/check.sh --run-tests -p nota-core   # one crate's tests, faster
```

You can work on most of the code without a board: the rules, the screens (as images), the web page and the simulator all run on
the host. A change that only the board can show (audio, power, the display, the radio) says in its pull request what you ran and
what you saw, and what you could not check.

**A change is done when every step of `tools/check.sh --list` passes.** If a step cannot run on your machine (the ESP builds are
the usual one), say which in the pull request and the maintainer runs it.

## Conventions

The full list is `AGENTS.md` §5. In short:

- **Rust style:** `rustfmt` defaults (`cargo fmt --all`), `clippy` clean with `-D warnings`, `thiserror` for library errors, `log`
  for logging. Match the surrounding code, keep functions short, no commented-out code, comments only for a non-obvious *why*.
- **Tests come with the behaviour.** A new rule or a fixed bug gets a test in the same change; a changed screen gets its snapshot
  golden updated (`UPDATE_SNAPSHOTS=1 cargo test -p nota-ui-snapshots`) and you look at the new image before you commit it.
- **Every source file** starts with the two licence lines (copy a neighbour's) and then a `//!` line saying what the module holds.
  The check set fails without them.
- **Errors:** handle every `Result`. No `unwrap()`, `expect()` or `panic!` on a recoverable path in firmware code, and no silent
  swallowing of an error.
- **`unsafe`** lives only in `nota-platform`, each block with a `// SAFETY:` comment.
- **Energy is a feature.** A change that adds a wake-up, a timer, polling, a refresh or a powered peripheral says what it costs
  in battery and why it is worth it. The device sleeps by default; the radio is on only for the moments `AGENTS.md` §3 lists, and
  never Bluetooth.
- **Never commit a secret:** a Wi-Fi password, an API key, a token, or a log that holds one. Developer pre-fills go in the
  git-ignored `*.local.*` files.
- **Ask first** (open an issue) before adding a crate or a registry component, changing the partition table, an on-disk format or
  the NVS key layout, adding `unsafe` outside the platform crate, or anything that would spend real API credits in a test (tests
  use recorded fixtures or a fake service).
- **Text:** English only for now.

## Commits and the sign-off

Commit messages follow Conventional Commits (`feat(ui): …`, `fix(audio): …`) and say in plain words what changed and why.

**Every commit needs a sign-off**: add `-s` to the commit,

```sh
git commit -s -m "fix(audio): keep the last block of a recording"
```

which appends a `Signed-off-by: Your Name <you@example.org>` line. It states that you wrote the change, or have the right to
submit it, under the project's licence, as the [Developer Certificate of Origin](https://developercertificate.org/) puts it. Use
your real name and an address you can be reached at; the address of the commit's author should be the one you sign with. To
sign off commits you already made: `git rebase --signoff main`.

Your contribution is licensed under the project's licence, **GPL-3.0-or-later** (see [`LICENSE`](LICENSE)), the same as the rest
of the code.

## The contributor licence agreement

You keep the copyright in what you write. The project's owner also asks for the permission in [`CLA.md`](CLA.md): a perpetual,
worldwide licence to use, change, distribute and relicense your contribution under any terms, proprietary ones too (so the owner
can, for example, build a closed-source product for a customer from the same code). The open GPL-3.0-or-later version stays
available to everyone. Read the short text before you send anything; if you work for an employer, make sure you may agree to it.

**A pull request without agreement to it is not taken**: tick the box in the pull request template. The sign-off above stays
required as well; the two say different things (the sign-off is that the work is yours to give, the agreement is what you give).
The maintainer checks the box before applying a change, and the import tool refuses a pull request whose description does not
have it ticked. A change you cannot agree to this for (your employer says no, or the code is not yours) cannot go in.

## Pull requests

1. Fork the repository, branch from `main`, make your change in small commits and run the check set.
2. Open a pull request against `main` and fill in its template.
3. **Keep your branch rebased on `main`.** A pull request that contains a merge commit is asked to be rebased: merge commits have
   no sign-off and the project's history has none.

Pull requests are **not merged with GitHub's merge button**. When the maintainer accepts one, they apply your change by hand,
keeping you as its author with a `Co-authored-by` line, and it reaches `main` with the next update of the repository, a short
while later. The pull request is then closed with a note saying where the change went, so a closed pull request is not a rejected
one: read the note. A commit without a sign-off is declined with a note saying so.

*Maintainer note:* on a machine that is also used for work, the repository's own `git config user.name` and `git config user.email`
must be the private ones (the project's, not the employer's); the import tool refuses to commit under any other address.

Review comments are answered in the pull request; push the changes as new commits (or amend) and say what changed.

## Questions

For a question about using or building microNOTA, open an issue.
