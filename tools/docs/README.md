# tools/docs

Two small checks for the documentation, standard library only, no network.

## Screenshots: `shots.py`

The README and the docs show the device's screens. They are not photos or hand-made pictures: `docs/images/<name>.png` is a
snapshot golden (`crates/ui-snapshots/golden/`) enlarged to 400 × 400, each pixel a 2 × 2 block, so a picture in the docs shows
the same pixels the snapshot tests hold.

```sh
python3 tools/docs/shots.py            # write docs/images/ from the list
python3 tools/docs/shots.py --check    # fail when an image is not its golden at 2x, is missing, or is not listed
```

- **The list** is `tools/docs/shots.txt`: one `<golden name> <image name>` a line (`home home`, `rec_loud recording`). To show a
  new screen, add a line, run the script and commit the image. A golden that changes (the screen was redrawn on purpose) makes
  `--check` fail until the images are written again.
- The check compares **pixels**, not bytes, so another zlib's compression of the same picture passes; the writer itself is
  byte-reproducible (one chunk of each kind, zlib level 9).
- The goldens are 200 × 200 one-bit grayscale PNGs; the script reads and writes just that format.

## Links: `links.py`

```sh
python3 tools/docs/links.py            # every public Markdown file; exit 0 when every link resolves
```

- **Which files:** the public tracked files (what `tools/publish/allow.txt` marks public when the file is there, every tracked file
  otherwise, every file without git). A link to a file outside that set fails, so a link to a private file is found here and not
  after the publication.
- **Relative links** (inline, image, reference definition, `<a href>`, `<img src>`) must name a file or a folder of that set; a
  leading `/` is the repository root. An `#anchor` on a Markdown file must be one of its headings (GitHub's slug: lower case,
  punctuation dropped, spaces to hyphens, a repeated heading gets `-1`, `-2`) or an explicit `<a name>`/`id`. A code file takes
  only a line anchor (`#L12`, `#L12-L20`). A folder takes none.
- **Absolute links** (inline, autolink, reference, bare `https://…` in prose) must be `https://` and name a host of
  `tools/docs/hosts.txt` (`host`, `host/path/prefix`, or `*.host` for subdomains). They are not fetched. `mailto:` passes; any other
  scheme fails.
- Text in code (fenced blocks, backticks) is not a link: put an address you only mean as an example (`http://127.0.0.1:8090/`) in
  backticks. A `[text][label]` needs its `[label]: …` definition.

A new host is a line in `hosts.txt`, added in the change that links to it.

## Tests

`python3 -I -m unittest discover -s tools/docs/tests -p 'test_*.py'` (part of `tools/check.sh --py`). They also run both checks on
this tree. `check.sh` runs the two checks as the quick steps `shots` and `links`; `links` runs even when only Markdown changed.
