Small encrypted card image for the recovery tool's tests.

encrypted.img    the card: sector 0 header, zeros to sector 8, then the XTS-encrypted volume
plain-volume.img the volume as the computer should see it: FAT12, 128 sectors, files HELLO.TXT (1300 bytes) and DATA.BIN (700 bytes)
recovery code    000G-40R4-0M30-E209-185G-R38E-1W0

The secret is bytes 0 to 15, a test value that protects nothing. The files are built by
crates/core/src/cardcrypt/tests/image.rs; regenerate after a deliberate format change with
UPDATE_CARDCRYPT_FIXTURE=1 cargo test -p nota-core cardcrypt::tests::image
HELLO.TXT byte i is (i * 31 + 72) mod 256; DATA.BIN byte i is (i * 31 + 68) mod 256 (first letter of the name added).
