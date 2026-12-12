//! TEA / ECB / 8-byte blocks / 32 rounds (not XTEA).
//!
//! \[CONFIRMED] The key, delta and self-test vector `TEA_Enc(00×8) == 38 90 c4 99 a3 60 aa ad`
//! come from Studio's `kwdm.dylib` and were verified on hardware on macOS and Linux. The two 32-bit halves
//! of a block are read and written little-endian; all additions and subtractions wrap.

/// Raw key bytes; split little-endian into four 32-bit words they give [`KEY`].
pub const KEY_BYTES: [u8; 16] = [
    0xca, 0xba, 0xa5, 0xca, 0x6d, 0x8a, 0x2a, 0xbc, 0xba, 0x9e, 0x5a, 0xca, 0xca, 0x8b, 0xb8, 0x9b,
];
/// The four key words.
pub const KEY: [u32; 4] = [0xCAA5_BACA, 0xBC2A_8A6D, 0xCA5A_9EBA, 0x9BB8_8BCA];
/// Standard TEA delta.
pub const DELTA: u32 = 0x9E37_79B9;
/// Number of rounds.
pub const ROUNDS: u32 = 32;
/// Initial sum for decryption, equal to `DELTA * ROUNDS` (wrapping).
pub const DECRYPT_SUM: u32 = 0xC6EF_3720;

fn split(block: &[u8; 8]) -> (u32, u32) {
    (
        u32::from_le_bytes([block[0], block[1], block[2], block[3]]),
        u32::from_le_bytes([block[4], block[5], block[6], block[7]]),
    )
}

fn join(block: &mut [u8; 8], v0: u32, v1: u32) {
    block[..4].copy_from_slice(&v0.to_le_bytes());
    block[4..].copy_from_slice(&v1.to_le_bytes());
}

/// Encrypt one 8-byte block in place.
pub fn encrypt_block(block: &mut [u8; 8]) {
    let (mut v0, mut v1) = split(block);
    let mut sum: u32 = 0;
    for _ in 0..ROUNDS {
        sum = sum.wrapping_add(DELTA);
        v0 = v0.wrapping_add(
            (v1 << 4).wrapping_add(KEY[0]) ^ v1.wrapping_add(sum) ^ (v1 >> 5).wrapping_add(KEY[1]),
        );
        v1 = v1.wrapping_add(
            (v0 << 4).wrapping_add(KEY[2]) ^ v0.wrapping_add(sum) ^ (v0 >> 5).wrapping_add(KEY[3]),
        );
    }
    join(block, v0, v1);
}

/// Decrypt one 8-byte block in place.
pub fn decrypt_block(block: &mut [u8; 8]) {
    let (mut v0, mut v1) = split(block);
    let mut sum: u32 = DECRYPT_SUM;
    for _ in 0..ROUNDS {
        v1 = v1.wrapping_sub(
            (v0 << 4).wrapping_add(KEY[2]) ^ v0.wrapping_add(sum) ^ (v0 >> 5).wrapping_add(KEY[3]),
        );
        v0 = v0.wrapping_sub(
            (v1 << 4).wrapping_add(KEY[0]) ^ v1.wrapping_add(sum) ^ (v1 >> 5).wrapping_add(KEY[1]),
        );
        sum = sum.wrapping_sub(DELTA);
    }
    join(block, v0, v1);
}

/// Encrypt every complete block in place; a tail shorter than 8 bytes is left as is.
pub fn encrypt_in_place(data: &mut [u8]) {
    for block in data.as_chunks_mut::<8>().0 {
        encrypt_block(block);
    }
}

/// Decrypt every complete block in place; a tail shorter than 8 bytes is left as is.
pub fn decrypt_in_place(data: &mut [u8]) {
    for block in data.as_chunks_mut::<8>().0 {
        decrypt_block(block);
    }
}

/// Return an encrypted copy; see [`encrypt_in_place`].
pub fn encrypt(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    encrypt_in_place(&mut out);
    out
}

/// Return a decrypted copy; see [`decrypt_in_place`].
pub fn decrypt(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    decrypt_in_place(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_words_are_little_endian_view_of_key_bytes() {
        for (i, word) in KEY.iter().enumerate() {
            let bytes: [u8; 4] = KEY_BYTES[i * 4..i * 4 + 4].try_into().unwrap();
            assert_eq!(*word, u32::from_le_bytes(bytes));
        }
        assert_eq!(DECRYPT_SUM, DELTA.wrapping_mul(ROUNDS));
    }

    #[test]
    fn confirmed_zero_vector() {
        let ciphertext = [0x38, 0x90, 0xC4, 0x99, 0xA3, 0x60, 0xAA, 0xAD];
        assert_eq!(encrypt(&[0; 8]), ciphertext);
        assert_eq!(decrypt(&ciphertext), [0; 8]);
    }

    #[test]
    fn round_trip_keeps_partial_tail_untouched() {
        let input: Vec<u8> = (0..67).collect();
        let encrypted = encrypt(&input);
        assert_eq!(&encrypted[64..], &[64, 65, 66]);
        assert_ne!(&encrypted[..64], &input[..64]);
        assert_eq!(decrypt(&encrypted), input);
    }
}
