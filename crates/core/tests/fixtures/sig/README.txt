Signature fixtures made by espsecure.

app-0.1.0-two-keys.bin  a synthetic ESP32-S3 app image (header, two segments, checksum, appended hash; version 0.1.0, our
                        descriptor of kind A, board `K_BOARD_ID`), padded to 4096 bytes, plus a signature sector with two RSA-3072
                        secure boot v2 blocks (key1, key2). 8192 bytes.
key1.pub.pem, key2.pub.pem   the public halves; key1.digest, key2.digest the 32-byte key digests (`espsecure digest_sbv2_public_key`)
The private keys were throwaway keys, made for this fixture and deleted; they protect nothing and are not in the repository.

Commands (the IDF python env: .embuild/espressif/python_env/idf6.0_py3.13_env/bin/python3; its `espsecure` script has a
stale shebang in a copied worktree, `python3 -m espsecure` works):
  cargo test -p nota-core --lib -- --ignored dump_fixture_image        # /tmp/opencode/unsigned-fixture.bin (688 bytes)
  python3 -m esptool image-info /tmp/opencode/unsigned-fixture.bin        # checksum and hash valid, version 0.1.0
  python3 -m espsecure generate_signing_key --version 2 --scheme rsa3072 key1.pem   # and key2.pem
  python3 -m espsecure sign_data --version 2 --keyfile key1.pem --keyfile key2.pem --output app-0.1.0-two-keys.bin /tmp/opencode/unsigned-fixture.bin
  python3 -m espsecure extract-public-key --version 2 --keyfile key1.pem key1.pub.pem
  python3 -m espsecure digest_sbv2_public_key --keyfile key1.pem --output key1.digest
Check: python3 -m espsecure verify_signature --version 2 --keyfile key1.pub.pem app-0.1.0-two-keys.bin   (key2 likewise)

The others (all from the same unsigned image, version 0.1.0, `dump_fixture_image` above; kind A, min_updater 1, `K_BOARD_ID`):
  good.bin                  signed by the stand-in key `standin` (a throwaway; standin.pub.pem, standin.digest)
  flipped.bin               good.bin with bit 0 of byte 0x300 flipped (the signed part): the block names another digest
  forged-signature.bin      good.bin with bit 0 of byte 5 of the signature flipped and the block's CRC-32 made valid again:
                            only the RSA step can tell (parsing and the digest comparison pass)
  unknown-key.bin           signed by the throwaway `stranger` key (stranger.pub.pem, stranger.digest)
  dev-key.bin               signed by the development key (tools/release/keys/dev.local.pem; dev.digest is the digest of
                            tools/release/keys/dev.pub.pem)
  stranger-then-standin.bin two blocks: stranger first, standin second
Commands (WORK is a scratch folder; PY the IDF python env):
  $PY -m espsecure generate_signing_key --version 2 --scheme rsa3072 standin.pem          # and stranger.pem; deleted after
  $PY -m espsecure extract_public_key --version 2 --keyfile standin.pem standin.pub.pem
  $PY -m espsecure digest_sbv2_public_key --keyfile standin.pem --output standin.digest
  $PY -m espsecure digest_sbv2_public_key --keyfile tools/release/keys/dev.pub.pem --output dev.digest
  $PY -m espsecure sign_data --version 2 --keyfile standin.pem --output good.bin unsigned.bin
  $PY -m espsecure sign_data --version 2 --keyfile stranger.pem --output unknown-key.bin unsigned.bin
  $PY -m espsecure sign_data --version 2 --keyfile tools/release/keys/dev.local.pem --output dev-key.bin unsigned.bin
  $PY -m espsecure sign_data --version 2 --keyfile stranger.pem --keyfile standin.pem --output stranger-then-standin.bin unsigned.bin
  flipped.bin and forged-signature.bin: a bit flipped in a copy of good.bin (the forged one also gets zlib.crc32 of its
  first 1196 block bytes written at block byte 1196).
Check: tools/release/tests/test_sig_fixtures.py (the `py` step): every image verifies or fails with the key it claims.

The owner's key on the page (throwaway keys made with openssl, their private halves deleted):
  rsa4096.pub.pem           `openssl genrsa 4096 | openssl rsa -pubout`: a public key of another size (refused with its reason)
  rsa3072-pkcs1.pub.pem     `openssl genrsa 3072 | openssl rsa -RSAPublicKey_out`: an RSA-3072 key in the `RSA PUBLIC KEY` (PKCS#1) form, not SubjectPublicKeyInfo
