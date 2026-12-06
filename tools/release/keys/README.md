# Signing keys

Secure boot v2 keys (RSA-3072, PSS). **Only public halves are in the repository**; a private half never enters a checkout's
tracked files, a log, an artifact, a chat or an agent's reach (`tools/release/tests/test_keys.py` fails on any tracked
file under `tools/release/` that holds a PEM private key).

| File | What | Its private half |
|------|------|------------------|
| `project.pub.pem` | the project's release key: signs A and B on a tag run, and the locked bootloader; secure boot slot 0 | the user's machine, outside any checkout, and the Actions secret `NOTA_RELEASE_KEY` (only a pushed tag's signing step reads it) |
| `backup.pub.pem` | the backup project key: signs only when the project key is lost; with it, the locked bootloader; slot 1 | **only in the user's self-hosted Bitwarden** (an attachment) and a second copy, never on the disk of the machine that holds the project key |
| `dev.pub.pem` | the development key: images for board runs; trusted only by `dev-console` builds, never by a release | `dev.local.pem` here, git-ignored (`*.local.*`); `tools/worktree.sh` copies it from the main checkout |

The digests the device trusts (and secure boot burns into eFuse) are SHA-256 over each key's public fields:
`python3 -m espsecure digest-sbv2-public-key --keyfile <key>.pub.pem --output <file>`. A key in a burned slot cannot be
replaced, only revoked: losing a private half is final, so each has a second copy as below. The committed
keys (2026-11-13): project `b7eb82e46c3302202a64bfb267d40bd817e262e5f86c1cf0333632f7990f9cb3`, backup
`c0fe3119c73168b84e1037f4ed23f80db9a03bae0c07ebebac52fa54858c0920`.

## The user's steps: the project and backup keys (once; done 2026-11-13)

Fish, from a checkout of this repository on a task branch. Python is the IDF's (esptool 5.6.0, `espsecure` in it). The
backup key is made in `/dev/shm` (RAM), so it never touches the disk. Take the computer off the network (Wi-Fi off, cable
out) for steps 1 and 2.

    set py $PWD/.embuild/espressif/python_env/idf6.0_py3.13_env/bin/python3
    umask 077
    set t /dev/shm/nota-keys
    mkdir $t

1. **The project key**, outside any checkout, readable only by you:

       mkdir -p ~/.local/share/micronota/keys
       $py -m espsecure generate-signing-key --version 2 --scheme rsa3072 ~/.local/share/micronota/keys/project.pem
       $py -m espsecure extract-public-key --version 2 --keyfile ~/.local/share/micronota/keys/project.pem tools/release/keys/project.pub.pem

2. **The backup key**, in RAM:

       $py -m espsecure generate-signing-key --version 2 --scheme rsa3072 $t/backup.pem
       $py -m espsecure extract-public-key --version 2 --keyfile $t/backup.pem tools/release/keys/backup.pub.pem

3. **Store them** (network back on): attach `$t/backup.pem` to a Bitwarden item "microNOTA backup signing key" and
   `~/.local/share/micronota/keys/project.pem` to "microNOTA project signing key" (the spare copy); keep a second copy of
   the backup key elsewhere. The vault server's backups must hold the attachments (Vaultwarden: `attachments/` beside the
   database). Download the backup attachment again to `$t/check.pem` and check it before deleting the RAM copy:

       $py -m espsecure extract-public-key --version 2 --keyfile $t/check.pem $t/check.pub.pem
       cmp $t/check.pub.pem tools/release/keys/backup.pub.pem && echo "backup attachment OK"
       rm -r $t

   The backup key comes back (into `/dev/shm`, deleted after) only to sign the locked bootloader
   (`tools/release/locked.sh sign` takes the key's path; the script refuses a key inside a checkout and one that is not the committed public half) or to replace a lost project key.

4. **Check and commit** the two public halves:

       head -n 1 tools/release/keys/project.pub.pem tools/release/keys/backup.pub.pem   # each: -----BEGIN PUBLIC KEY-----
       python3 -I -m unittest discover -s tools/release/tests -p test_keys.py
       git add tools/release/keys/project.pub.pem tools/release/keys/backup.pub.pem

The project key's private half goes into the secret `NOTA_RELEASE_KEY` when the release workflow needs it (`gh secret set
NOTA_RELEASE_KEY < ~/.local/share/micronota/keys/project.pem`), never earlier and never into another secret.

## The development key (any developer, git-ignored)

In the main checkout (new worktrees copy it from there; without it they cannot sign a board image):

    cd tools/release/keys
    umask 077
    ../../../.embuild/espressif/python_env/idf6.0_py3.13_env/bin/python3 -m espsecure generate-signing-key --version 2 --scheme rsa3072 dev.local.pem
    ../../../.embuild/espressif/python_env/idf6.0_py3.13_env/bin/python3 -m espsecure extract-public-key --version 2 --keyfile dev.local.pem dev.pub.pem

`dev.pub.pem` is committed (its digest goes into `dev-console` builds); a new development key needs a new `dev.pub.pem`
commit, and images signed with the old one stop being trusted by new builds. The committed one (2026-11-13) has the
digest `f22e7eb61761bf5141aa207b48a3d760bead3b4e2c85d8ae45027666e14af5b9`.
