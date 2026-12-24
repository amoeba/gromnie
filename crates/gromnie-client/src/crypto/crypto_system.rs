#![allow(
    deprecated,
    reason = "rand_isaac is unmaintained, but AC's checksums require ISAAC"
)]

use rand_core::{Rng, SeedableRng};
use rand_isaac::IsaacRng;

/// Wrapper around ISAAC random number generator for checksum encryption
/// Mirrors the C# CryptoSystem class used in actestclient
#[derive(Clone, Debug)]
pub struct CryptoSystem {
    rng: IsaacRng,
}

impl CryptoSystem {
    /// Create a new CryptoSystem with the given seed
    /// The seed is used to initialize the ISAAC RNG
    pub fn new(seed: u32) -> Self {
        // Convert u32 seed to [u8; 32] for IsaacRng::from_seed
        // Replicate the seed across the byte array
        let mut seed_array = [0u8; 32];
        seed_array[0..4].copy_from_slice(&seed.to_le_bytes());
        seed_array[4..8].copy_from_slice(&seed.to_le_bytes());
        seed_array[8..12].copy_from_slice(&seed.to_le_bytes());
        seed_array[12..16].copy_from_slice(&seed.to_le_bytes());
        seed_array[16..20].copy_from_slice(&seed.to_le_bytes());
        seed_array[20..24].copy_from_slice(&seed.to_le_bytes());
        seed_array[24..28].copy_from_slice(&seed.to_le_bytes());
        seed_array[28..32].copy_from_slice(&seed.to_le_bytes());

        let rng = IsaacRng::from_seed(seed_array);
        CryptoSystem { rng }
    }

    /// Get the next encryption key from the ISAAC sequence
    /// This advances the RNG state, so each call produces a different value
    pub fn get_send_key(&mut self) -> u32 {
        self.rng.next_u32()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_crypto_system_sequence() {
        let mut crypto = CryptoSystem::new(0x12345678);

        // Each call should produce a different value
        let key1 = crypto.get_send_key();
        let key2 = crypto.get_send_key();
        let key3 = crypto.get_send_key();

        assert_ne!(key1, key2);
        assert_ne!(key2, key3);
        assert_ne!(key1, key3);
    }

    #[test]
    fn test_crypto_system_deterministic() {
        let mut crypto1 = CryptoSystem::new(0x12345678);
        let mut crypto2 = CryptoSystem::new(0x12345678);

        // Same seed should produce same sequence
        assert_eq!(crypto1.get_send_key(), crypto2.get_send_key());
        assert_eq!(crypto1.get_send_key(), crypto2.get_send_key());
        assert_eq!(crypto1.get_send_key(), crypto2.get_send_key());
    }

    /// The server generates the same keys, so any other sequence would make it
    /// reject the client's packets.
    #[test]
    fn keys_match_the_known_sequence() {
        // ISAAC makes 256 keys at a time, so this checks two batches.
        for (seed, first, second) in [
            (
                0,
                [0x182600f3, 0x300b4a8d, 0x301b6622, 0xb08acd21],
                [0x7a68710f, 0x6554abda, 0x90c10757, 0x0b5e435f],
            ),
            (
                0x12345678,
                [0x7e9e3857, 0xb04a321e, 0x68e4a86b, 0x5ab11836],
                [0x96eaa24e, 0x70e10a85, 0xad2611f5, 0xc352d1a1],
            ),
        ] {
            let mut crypto = CryptoSystem::new(seed);
            let keys: Vec<u32> = (0..260).map(|_| crypto.get_send_key()).collect();
            assert_eq!(keys[..4], first);
            assert_eq!(keys[256..], second);
        }
    }
}
