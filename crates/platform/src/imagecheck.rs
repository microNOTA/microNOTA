// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The image check's board half: [`Mbedtls`] implements
//! `update::check::Verifier` on mbedTLS 4.1.1 (a `SubjectPublicKeyInfo` DER of the block's modulus, `mbedtls_pk_verify_ext`
//! RSA-PSS over the digest as the message hash; no RSA crate) and overrides its SHA-256 with the PSA hash, which runs on the chip's
//! accelerator; [`trusted`] builds `Expect::trusted` from the built-in digests, the owner's and the eFuse slots; with
//! `dev-console` [`selftest`] runs signed fixtures through the real verifier and logs `imagecheck selftest ok|FAIL <name>`.

use core::fmt;
use core::mem::MaybeUninit;

use esp_idf_svc::sys;
use nota_core::update::check::{self, Verifier};
use nota_core::update::image::{self, ImageError, ReadAt, SigBlock, RSA_BYTES};

use crate::lockdown;

/// `PSA_ALG_SHA_256`; the PSA macros are not in the bindings.
const PSA_ALG_SHA_256: u32 = 0x0200_0009;
/// One read of the image per hash update: the card or flash read, not the accelerator, is what costs.
const HASH_READ: usize = 4096;
/// The only exponent secure boot v2 uses; the DER below carries it.
const EXPONENT: u32 = 65_537;

/// The PSA crypto core would not start (the status is mbedTLS's).
#[derive(Debug)]
pub struct CryptoError(i32);

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "psa_crypto_init: {}", self.0)
    }
}

impl std::error::Error for CryptoError {}

/// The RSA-PSS verifier and the hardware SHA-256 of the image check.
pub struct Mbedtls(());

impl Mbedtls {
    /// Starts the PSA crypto core (idempotent), which the hash and the verify need.
    pub fn new() -> Result<Mbedtls, CryptoError> {
        // SAFETY: no arguments; initialises mbedTLS's PSA core, safe to repeat.
        let status = unsafe { sys::psa_crypto_init() };
        if status == 0 {
            Ok(Mbedtls(()))
        } else {
            Err(CryptoError(status))
        }
    }
}

impl Verifier for Mbedtls {
    fn verify(&self, block: &SigBlock, digest: &[u8; 32]) -> bool {
        verify_pss(&block.n, block.e, &block.signature, digest)
    }

    /// The PSA hash in `HASH_READ` pieces; any accelerator error hashes the same bytes in software instead (a read error stays one).
    fn sha256(&self, len: u64, read: &mut ReadAt<'_>) -> Result<[u8; 32], ImageError> {
        match psa_sha256(len, read) {
            Ok(Some(hash)) => Ok(hash),
            Ok(None) => {
                log::warn!("imagecheck: the PSA hash failed, hashing in software");
                image::sha256_software(len, read)
            }
            Err(e) => Err(e),
        }
    }
}

/// `Ok(None)` when the PSA hash itself failed, `Err` when the image could not be read.
fn psa_sha256(len: u64, read: &mut ReadAt<'_>) -> Result<Option<[u8; 32]>, ImageError> {
    let Some(mut hash) = Sha256::new() else {
        return Ok(None);
    };
    let mut buf = vec![0u8; HASH_READ];
    let mut at = 0u64;
    while at < len {
        let n = buf.len().min((len - at) as usize);
        read(at, &mut buf[..n])?;
        if !hash.update(&buf[..n]) {
            return Ok(None);
        }
        at += n as u64;
        nota_core::pause::point();
    }
    Ok(hash.finish())
}

/// A PSA hash operation, aborted when dropped.
struct Sha256 {
    op: sys::psa_hash_operation_t,
}

impl Sha256 {
    fn new() -> Option<Sha256> {
        // SAFETY: an all-zero `psa_hash_operation_t` is its documented initial value.
        let mut op: sys::psa_hash_operation_t = unsafe { MaybeUninit::zeroed().assume_init() };
        // SAFETY: `op` is a live, initialised operation.
        let status = unsafe { sys::psa_hash_setup(&mut op, PSA_ALG_SHA_256) };
        (status == 0).then_some(Sha256 { op })
    }

    fn update(&mut self, data: &[u8]) -> bool {
        // SAFETY: `data` is a live slice of the length given; the operation was set up.
        unsafe { sys::psa_hash_update(&mut self.op, data.as_ptr(), data.len()) == 0 }
    }

    fn finish(mut self) -> Option<[u8; 32]> {
        let mut out = [0u8; 32];
        let mut len = 0usize;
        // SAFETY: `out` has the 32 bytes the call is told; `len` receives the length.
        let status = unsafe { sys::psa_hash_finish(&mut self.op, out.as_mut_ptr(), 32, &mut len) };
        (status == 0 && len == 32).then_some(out)
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        // SAFETY: aborting a finished or a live operation is allowed and frees what it holds.
        unsafe { sys::psa_hash_abort(&mut self.op) };
    }
}

/// `SubjectPublicKeyInfo` of an RSA-3072 key (`n` big endian with its zero byte in front, `e` 65537): what
/// `mbedtls_pk_parse_public_key` reads (422 bytes).
fn public_key_der(n_be: &[u8; RSA_BYTES]) -> Vec<u8> {
    const HEADER: [u8; 33] = [
        0x30, 0x82, 0x01, 0xA2, // SEQUENCE
        0x30, 0x0D, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01, 0x05,
        0x00, // rsaEncryption, NULL
        0x03, 0x82, 0x01, 0x8F, 0x00, // BIT STRING
        0x30, 0x82, 0x01, 0x8A, // RSAPublicKey
        0x02, 0x82, 0x01, 0x81, 0x00, // INTEGER n
    ];
    let mut der = HEADER.to_vec();
    der.extend_from_slice(n_be);
    der.extend_from_slice(&[0x02, 0x03, 0x01, 0x00, 0x01]);
    der
}

/// RSASSA-PSS (SHA-256, MGF1-SHA-256) of `digest` as the message hash; `n` and `signature` little-endian as a block stores them.
/// Any error, an exponent other than 65537 or a modulus without its top bit (not RSA-3072) is `false`.
fn verify_pss(
    n_le: &[u8; RSA_BYTES],
    e: u32,
    signature_le: &[u8; RSA_BYTES],
    digest: &[u8; 32],
) -> bool {
    let mut n_be = *n_le;
    n_be.reverse();
    if e != EXPONENT || n_be[0] & 0x80 == 0 {
        return false;
    }
    let mut signature_be = *signature_le;
    signature_be.reverse();
    let der = public_key_der(&n_be);
    let mut pk = MaybeUninit::<sys::mbedtls_pk_context>::zeroed();
    // SAFETY: `pk` is zeroed storage that `mbedtls_pk_init` fills in; it is freed below on every path.
    unsafe { sys::mbedtls_pk_init(pk.as_mut_ptr()) };
    // SAFETY: `der`, `digest` and `signature_be` are live slices of the lengths given; `pk` was initialised.
    let ok = unsafe {
        sys::mbedtls_pk_parse_public_key(pk.as_mut_ptr(), der.as_ptr(), der.len()) == 0
            && sys::mbedtls_pk_verify_ext(
                sys::mbedtls_pk_sigalg_t_MBEDTLS_PK_SIGALG_RSA_PSS,
                pk.as_mut_ptr(),
                sys::mbedtls_md_type_t_MBEDTLS_MD_SHA256,
                digest.as_ptr(),
                digest.len(),
                signature_be.as_ptr(),
                signature_be.len(),
            ) == 0
    };
    // SAFETY: `pk` was initialised above and is not used afterwards.
    unsafe { sys::mbedtls_pk_free(pk.as_mut_ptr()) };
    ok
}

/// `Expect::trusted`: the chip's eFuse slots when secure boot is on, else `built_in` and the owner's digest
/// (`PlatformSettings::owner_key_digest`). An eFuse that cannot be read is an error; the caller refuses the image.
pub fn trusted(
    built_in: &[[u8; 32]],
    owner: Option<[u8; 32]>,
) -> Result<Vec<[u8; 32]>, sys::EspError> {
    let chip = lockdown::read()?;
    Ok(check::trusted_digests(&chip, built_in, owner))
}

#[cfg(feature = "dev-console")]
pub use selftest::selftest;

/// The `dev-console` start-up self-test (signed fixtures through the real verifier).
#[cfg(feature = "dev-console")]
mod selftest {
    use std::time::Instant;

    use nota_core::params::{K_BOARD_ID, K_DATA_GEN, K_UPDATER_VERSION};
    use nota_core::update::check::{check, Expect, Refusal, Verifier};
    use nota_core::update::image::{self, ImageSource};

    use super::Mbedtls;

    const GOOD: &[u8] = include_bytes!("../../core/tests/fixtures/sig/good.bin");
    const FLIPPED: &[u8] = include_bytes!("../../core/tests/fixtures/sig/flipped.bin");
    const FORGED: &[u8] = include_bytes!("../../core/tests/fixtures/sig/forged-signature.bin");
    const UNKNOWN: &[u8] = include_bytes!("../../core/tests/fixtures/sig/unknown-key.bin");
    const STANDIN: [u8; 32] = *include_bytes!("../../core/tests/fixtures/sig/standin.digest");
    /// The RSA-3072 public operation and the image parsing want more than the main task's 8 KB.
    const STACK: usize = 16 * 1024;

    /// Runs the cases on a thread of its own (so the main task's stack is not at risk) and logs one line each:
    /// `imagecheck selftest ok <name> (<ms> ms)` or `imagecheck selftest FAIL <name> (<detail>)`.
    pub fn selftest() {
        let spawned = std::thread::Builder::new()
            .name("imagecheck".into())
            .stack_size(STACK)
            .spawn(run);
        match spawned.map(std::thread::JoinHandle::join) {
            Ok(Ok(())) => {}
            Ok(Err(_)) => log::error!("imagecheck selftest FAIL thread (panicked)"),
            Err(e) => log::error!("imagecheck selftest FAIL thread (not started: {e})"),
        }
    }

    fn run() {
        let verifier = match Mbedtls::new() {
            Ok(verifier) => verifier,
            Err(e) => {
                log::error!("imagecheck selftest FAIL init ({e})");
                return;
            }
        };
        let trusted = [STANDIN];
        let expect = Expect {
            board: K_BOARD_ID,
            device_gen: K_DATA_GEN,
            updater_version: K_UPDATER_VERSION,
            trusted: &trusted,
            manifest: None,
        };
        let cases: [(&str, &[u8], Result<(), Refusal>); 4] = [
            ("good", GOOD, Ok(())),
            ("flipped", FLIPPED, Err(Refusal::BadSignature)),
            ("forged", FORGED, Err(Refusal::BadSignature)),
            ("unknown", UNKNOWN, Err(Refusal::UnknownKey)),
        ];
        for (name, bytes, want) in cases {
            let started = Instant::now();
            let got = check(bytes, &expect, &verifier).map(|_| ());
            report(
                name,
                got == want,
                started,
                &format!("{got:?}, wanted {want:?}"),
            );
        }
        let started = Instant::now();
        report(
            "wrongdigest",
            !wrong_digest_verifies(&verifier),
            started,
            "the good block verified another digest",
        );
        let started = Instant::now();
        report(
            "hash",
            hashes_agree(&verifier),
            started,
            "the PSA hash differs from the software one",
        );
    }

    /// A control for the RSA step: the good block against a digest it did not sign.
    fn wrong_digest_verifies(verifier: &Mbedtls) -> bool {
        let Ok(seen) = image::inspect(GOOD) else {
            return true;
        };
        seen.blocks
            .first()
            .is_some_and(|block| verifier.verify(block, &[0u8; 32]))
    }

    /// The accelerator's SHA-256 equals the software one over lengths around its piece size.
    fn hashes_agree(verifier: &Mbedtls) -> bool {
        [0, 1, 4095, 4096, 4097, GOOD.len() as u64]
            .into_iter()
            .all(|len| {
                let mut read = |at, buf: &mut [u8]| GOOD.read_at(at, buf);
                let mut again = |at, buf: &mut [u8]| GOOD.read_at(at, buf);
                match (
                    verifier.sha256(len, &mut read),
                    image::sha256_software(len, &mut again),
                ) {
                    (Ok(hardware), Ok(software)) => hardware == software,
                    _ => false,
                }
            })
    }

    fn report(name: &str, passed: bool, started: Instant, detail: &str) {
        let ms = started.elapsed().as_millis();
        if passed {
            log::info!("imagecheck selftest ok {name} ({ms} ms)");
        } else {
            log::error!("imagecheck selftest FAIL {name} ({detail})");
        }
    }
}
