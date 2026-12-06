// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The DMA run cipher: the CFB-128 and CBC identities give `Xts`'s bytes, the known answer made with OpenSSL
//! comes out, and a refusing chip or a wrong buffer is an error, never a half-written run.

use super::{test_secret, SoftAes};
use crate::agenda::journal::Crc32;
use crate::cardcrypt::{
    known_answer, Aes128Port, BulkPort, DmaError, DmaXts, PortError, Xts, KNOWN_FIRST, RUN_BYTES,
    RUN_SECTORS, SECTOR_SIZE,
};

/// The two DMA modes by hand over the software block cipher: what the chip's engine does, block after block.
struct SoftBulk {
    aes: SoftAes,
}

impl BulkPort for SoftBulk {
    fn new(key: &[u8; 16]) -> Self {
        SoftBulk {
            aes: SoftAes::new(key),
        }
    }

    fn encrypt_block(&self, block: &mut [u8; 16]) -> Result<(), PortError> {
        self.aes.encrypt_block(block);
        Ok(())
    }

    fn cfb128_decrypt(
        &self,
        iv: &[u8; 16],
        input: &[u8],
        output: &mut [u8],
    ) -> Result<(), PortError> {
        if input.len() != output.len() || input.len() % 16 != 0 {
            return Err(PortError(-0x6e));
        }
        let mut shift = *iv;
        for (i, o) in input.chunks_exact(16).zip(output.chunks_exact_mut(16)) {
            let mut stream = shift;
            self.aes.encrypt_block(&mut stream);
            for ((o, i), s) in o.iter_mut().zip(i).zip(stream) {
                *o = i ^ s;
            }
            shift.copy_from_slice(i);
        }
        Ok(())
    }

    fn cbc_decrypt(&self, iv: &[u8; 16], input: &[u8], output: &mut [u8]) -> Result<(), PortError> {
        if input.len() != output.len() || input.len() % 16 != 0 {
            return Err(PortError(-0x6e));
        }
        let mut previous = *iv;
        for (i, o) in input.chunks_exact(16).zip(output.chunks_exact_mut(16)) {
            let mut block: [u8; 16] = i.try_into().unwrap_or_default();
            self.aes.decrypt_block(&mut block);
            for ((o, b), p) in o.iter_mut().zip(block).zip(previous) {
                *o = b ^ p;
            }
            previous.copy_from_slice(i);
        }
        Ok(())
    }
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(7).wrapping_add(seed))
        .collect()
}

fn dma() -> DmaXts<SoftBulk> {
    DmaXts::new(&test_secret().keys())
}

#[test]
fn the_known_answer_is_openssls() {
    let mut data = vec![0u8; RUN_BYTES];
    let mut scratch = vec![0u8; RUN_BYTES + 16];
    assert!(known_answer::<SoftBulk>(&mut data, &mut scratch));
    let reference = Xts::<SoftAes>::new(&test_secret().keys());
    let mut plain = pattern(RUN_BYTES, 3);
    assert_eq!(reference.encrypt_run(KNOWN_FIRST, &mut plain), Ok(()));
    assert_eq!(
        Crc32::of(&plain),
        0xe83b_8e04,
        "the constant is the reference cipher's too"
    );
}

#[test]
fn the_known_answer_fails_for_a_wrong_cipher_or_buffer() {
    let mut data = vec![0u8; RUN_BYTES];
    let mut scratch = vec![0u8; RUN_BYTES];
    struct Broken(SoftBulk);
    impl BulkPort for Broken {
        fn new(key: &[u8; 16]) -> Self {
            Broken(SoftBulk::new(key))
        }
        fn encrypt_block(&self, block: &mut [u8; 16]) -> Result<(), PortError> {
            self.0.encrypt_block(block)
        }
        fn cfb128_decrypt(&self, iv: &[u8; 16], i: &[u8], o: &mut [u8]) -> Result<(), PortError> {
            self.0.cfb128_decrypt(iv, i, o)?;
            o[100] ^= 1;
            Ok(())
        }
        fn cbc_decrypt(&self, iv: &[u8; 16], i: &[u8], o: &mut [u8]) -> Result<(), PortError> {
            self.0.cbc_decrypt(iv, i, o)
        }
    }
    assert!(!known_answer::<Broken>(&mut data, &mut scratch));
    let mut short = vec![0u8; RUN_BYTES - 16];
    assert!(!known_answer::<SoftBulk>(&mut short, &mut scratch));
}

#[test]
fn a_run_is_what_xts_gives_for_every_length_and_start() {
    let reference = Xts::<SoftAes>::new(&test_secret().keys());
    let cipher = dma();
    let mut scratch = vec![0u8; RUN_BYTES + 16];
    for sectors in 1..=RUN_SECTORS {
        for first in [0u64, 1, 7, 12_345, u64::from(u32::MAX) - 3, u64::MAX - 20] {
            let plain = pattern(sectors * SECTOR_SIZE, sectors as u8);
            let mut expect = plain.clone();
            assert_eq!(reference.encrypt_run(first, &mut expect), Ok(()));
            let mut got = plain.clone();
            assert_eq!(cipher.encrypt_run(first, &mut got, &mut scratch), Ok(()));
            assert_eq!(got, expect, "encrypt {sectors} sectors from {first}");
            assert_eq!(cipher.decrypt_run(first, &mut got, &mut scratch), Ok(()));
            assert_eq!(got, plain, "decrypt {sectors} sectors from {first}");
            let mut decrypted = expect.clone();
            assert_eq!(
                cipher.decrypt_run(first, &mut decrypted, &mut scratch),
                Ok(())
            );
            assert_eq!(decrypted, plain);
        }
    }
}

#[test]
fn a_run_equals_its_sectors_one_by_one() {
    let cipher = dma();
    let mut scratch = vec![0u8; RUN_BYTES];
    let plain = pattern(RUN_BYTES, 99);
    let mut whole = plain.clone();
    assert_eq!(cipher.encrypt_run(40, &mut whole, &mut scratch), Ok(()));
    for (n, (p, w)) in plain
        .chunks_exact(SECTOR_SIZE)
        .zip(whole.chunks_exact(SECTOR_SIZE))
        .enumerate()
    {
        let mut one = p.to_vec();
        assert_eq!(
            cipher.encrypt_run(40 + n as u64, &mut one, &mut scratch),
            Ok(())
        );
        assert_eq!(one, w, "sector {n} depends only on its own number");
    }
}

#[test]
fn a_wrong_length_or_scratch_changes_nothing() {
    let cipher = dma();
    let mut scratch = vec![0u8; RUN_BYTES];
    for len in [0, 1, 15, 16, 511, 513, RUN_BYTES + SECTOR_SIZE] {
        let mut data = pattern(len, 5);
        let before = data.clone();
        assert_eq!(
            cipher.encrypt_run(0, &mut data, &mut scratch),
            Err(DmaError::Length),
            "{len} bytes"
        );
        assert_eq!(
            cipher.decrypt_run(0, &mut data, &mut scratch),
            Err(DmaError::Length)
        );
        assert_eq!(data, before);
    }
    let mut data = pattern(2 * SECTOR_SIZE, 5);
    let mut small = vec![0u8; 2 * SECTOR_SIZE - 16];
    assert_eq!(
        cipher.encrypt_run(0, &mut data, &mut small),
        Err(DmaError::Length)
    );
}

/// A chip whose DMA calls always fail.
struct Refusing(SoftBulk);

impl BulkPort for Refusing {
    fn new(key: &[u8; 16]) -> Self {
        Refusing(SoftBulk::new(key))
    }
    fn encrypt_block(&self, block: &mut [u8; 16]) -> Result<(), PortError> {
        self.0.encrypt_block(block)
    }
    fn cfb128_decrypt(&self, _: &[u8; 16], _: &[u8], _: &mut [u8]) -> Result<(), PortError> {
        Err(PortError(-0x6e))
    }
    fn cbc_decrypt(&self, _: &[u8; 16], _: &[u8], _: &mut [u8]) -> Result<(), PortError> {
        Err(PortError(-0x6e))
    }
}

#[test]
fn a_chip_that_refuses_is_an_error_not_a_silent_zero_block() {
    let cipher = DmaXts::<Refusing>::new(&test_secret().keys());
    let mut scratch = vec![0u8; RUN_BYTES];
    let mut data = pattern(SECTOR_SIZE, 5);
    let before = data.clone();
    assert_eq!(
        cipher.encrypt_run(3, &mut data, &mut scratch),
        Err(DmaError::Port(PortError(-0x6e)))
    );
    assert_eq!(
        cipher.decrypt_run(3, &mut data, &mut scratch),
        Err(DmaError::Port(PortError(-0x6e)))
    );
    assert_eq!(data, before, "the tweaks are taken off again");
}
