github-releases.json  The answer of GET /repos/{owner}/{repo}/releases in the shape GitHub documents (docs.github.com/en/rest/releases/releases,
                      "List releases", the response schema as the page stood on 2026-11-07: every documented release, asset and user field,
                      GitHub's octocat user values). The page gave the schema, not a recorded body, so the values are ours: six releases of
                      microNOTA/microNOTA, generated once by a script (not kept), the cases are:
                        v0.3.0-rc.1 pre-release; v0.2.1 draft (skipped); v0.2.0 stable with escapes, a surrogate pair and a 2 KB body;
                        v0.1.5 without manifest.json (skipped); v0.1.0 stable; v0.0.9 with an http:// asset (skipped).
manifest-2.json       The manifest.json of a real `tools/release/manifest.py make` run (format 2, version 0.1.0, signer project): the signed fixture images of tools/release/tests/fixtures/ (a-0.1.0.bin, b-0.1.0.bin, boot-locked.bin), a
                      14 448-byte bootloader of 0xE9 and 0x01 bytes, stand-in ELFs, `--tag v0.1.0`, `--sdkconfig sdkconfig.defaults`, `--project-key proj.pub.pem`,
                      `--backup-key back.pub.pem`, a Cargo.toml of version 0.1.0 and the commit 0123456789abcdef0123456789abcdef01234567. The reader
                      tests assert its values (version 0.1.0, ota.size 8192, the hash's first and last byte); the app part above `ota` carries the
                      same names on purpose.
