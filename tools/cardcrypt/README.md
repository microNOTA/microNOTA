# The encrypted card's recovery tool

If the board is dead, an encrypted card is still yours: `recover.py` turns an image of the card (or the card itself) into a
plain image a computer mounts, with the **recovery code** the page showed once. The layout it reads is described in `recover.py`'s header; the code that writes it is
`crates/core/src/cardcrypt/`.

It never writes to the card or the image (both are opened read-only), never overwrites a file without `--force`, never writes
to a device, and never prints or logs the code. It is the one Python tool that needs more than the standard library: the
package **`cryptography`** (OpenSSL's AES-XTS).

## Install (once)

    python3 -m pip install --user cryptography

Without it the tool prints a `WARN` line and exits with status 2; `info` and `check` still work.

## Use

Make an image of the card first (the reader may be `/dev/sda`, `/dev/mmcblk0`; the card must not be mounted; `lsblk` names
it; take care to read the *card*, not a disk of the computer). Reading needs the right to read the device (`sudo`):

    sudo dd if=/dev/mmcblk0 of=card.img bs=1M status=progress

Then, from a checkout of the project (these lines are fish-safe):

    python3 -I tools/cardcrypt/recover.py info card.img
    python3 -I tools/cardcrypt/recover.py check card.img
    python3 -I tools/cardcrypt/recover.py decrypt card.img plain.img

`decrypt` asks for the code on the terminal (not echoed); `--code-file FILE` reads it from a file instead (delete the file
afterwards). Case, `-`, spaces and the look-alike letters (`O` for 0, `I` or `L` for 1) do not matter; one wrong character is
refused with "does not check", a code that is valid but another card's with "belongs to another card", and nothing is written
either way. The card itself may be named in place of `card.img` (`sudo python3 -I tools/cardcrypt/recover.py decrypt /dev/mmcblk0 plain.img`),
which skips the copy but needs the same rights.

`plain.img` is the card's volume (the sectors from the header's `data_lba` on): a FAT file system without a partition table.
Mount it read-only:

    sudo mount -o loop,ro plain.img /mnt

or open it with a file manager's "mount disk image"; `fsck.fat -n plain.img` checks it. It is as large as the card; decrypting runs at about 100 MiB/s (measured on 32 MiB: 103 MiB/s, so about
10 seconds a gigabyte).

A short image (a copy that stopped early) prints a `WARN` line and converts what it holds; the files near the end may be missing.

## Tests

`tools/cardcrypt/tests/test_recover.py`, run by the `py` step (`tools/check.sh --py`). They decrypt the committed image
`crates/core/tests/fixtures/cardcrypt/encrypted.img` (made by the Rust code with RustCrypto's AES; the tool uses OpenSSL's, so
the pass is two implementations agreeing) with its test code, which protects nothing, and compare it byte for byte with
`plain-volume.img`; a wrong code, a damaged header, another format, a plain card, a short image and the output rules are cases
too. **Where `cryptography` is missing the decrypting cases print a `WARN` line and are skipped (never silently passed);** the
code, key check and header cases need only the standard library.
