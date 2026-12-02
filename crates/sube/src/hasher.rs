use crate::metadata::Hasher;
use crate::prelude::*;
use blake2::{
    Blake2b, Digest,
    digest::{
        Output,
        typenum::{U16, U32},
    },
};
use core::hash::Hasher as _;

/// Hashes `input` with `hasher`, as the bytes they are. The concat hashers
/// append the input to its hash.
pub fn hash<I: AsRef<[u8]>>(hasher: &Hasher, input: I) -> Vec<u8> {
    let input = input.as_ref();

    #[inline]
    fn digest<T: Digest>(input: &[u8]) -> Output<T> {
        let mut hasher = T::new();
        hasher.update(input);
        hasher.finalize()
    }

    match hasher {
        Hasher::Blake2_128 => digest::<Blake2b<U16>>(input).to_vec(),
        Hasher::Blake2_256 => digest::<Blake2b<U32>>(input).to_vec(),
        Hasher::Blake2_128Concat => [digest::<Blake2b<U16>>(input).as_slice(), input].concat(),
        Hasher::Twox128 => twox_hash(input),
        Hasher::Twox256 => twox256_hash(input),
        Hasher::Twox64Concat => twox_hash_concat(input),
        Hasher::Identity => input.into(),
    }
}

fn twox_hash_concat(input: &[u8]) -> Vec<u8> {
    let mut dest = [0; 8];
    let mut h = twox_hash::XxHash64::with_seed(0);

    h.write(input);
    let r = h.finish();
    dest.copy_from_slice(&r.to_le_bytes());
    [dest.as_ref(), input].concat()
}

fn twox256_hash(input: &[u8]) -> Vec<u8> {
    let mut dest = [0u8; 32];
    for (i, chunk) in dest.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        let mut h = twox_hash::XxHash64::with_seed(i as u64);
        h.write(input);
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    dest.into()
}

fn twox_hash(input: &[u8]) -> Vec<u8> {
    let mut dest: [u8; 16] = [0; 16];

    let mut h0 = twox_hash::XxHash64::with_seed(0);
    let mut h1 = twox_hash::XxHash64::with_seed(1);
    h0.write(input);
    h1.write(input);
    let r0 = h0.finish();
    let r1 = h1.finish();

    let (first, last) = dest.split_at_mut(8);
    first.copy_from_slice(&r0.to_le_bytes());
    last.copy_from_slice(&r1.to_le_bytes());
    dest.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hex_literal::hex;

    /// Bytes that start with `0x` are hashed as they are, as Substrate
    /// does: the encoding of the number 30768 starts with them, and so does
    /// a call whose pallet index is 48 and call index 120. Values by sp-core
    /// 38.1.0's `blake2_128` and `twox_64`.
    #[test]
    fn bytes_that_start_with_0x_are_hashed_as_they_are() {
        assert_eq!(
            hash(&Hasher::Blake2_128, b"0x68656c6c6f"),
            hex!("716c0f60241f8d99086def50fdc58cd2")
        );
        assert_eq!(
            hash(&Hasher::Twox64Concat, 30768u32.to_le_bytes()),
            hex!("9ab4e7b4f2adcb5530780000")
        );
    }

    #[test]
    fn hash_blake256() {
        let out = hash(&Hasher::Blake2_256, b"hello");
        assert_eq!(out.len(), 32);
    }

    /// Known-answer vectors (RFC 7693 BLAKE2b with the digest length set in the
    /// parameter block, as Substrate's `blake2_128`/`blake2_256` do).
    #[test]
    fn hash_blake2_known_answers() {
        assert_eq!(
            hash(&Hasher::Blake2_128, b"hello"),
            hex!("46fb7408d4f285228f4af516ea25851b")
        );
        assert_eq!(
            hash(&Hasher::Blake2_256, b"hello"),
            hex!("324dcf027dd4a30a932c441f365a25e86b173defa4b8e58948253471b81b72cf")
        );
        assert_eq!(
            hash(&Hasher::Blake2_128Concat, b"hello"),
            [
                hex!("46fb7408d4f285228f4af516ea25851b").as_slice(),
                b"hello"
            ]
            .concat()
        );
    }

    #[test]
    fn hash_blake128_concat_includes_input() {
        let input = b"hello";
        let out = hash(&Hasher::Blake2_128Concat, input);
        // 16 bytes hash + original input
        assert_eq!(out.len(), 16 + input.len());
        assert_eq!(&out[16..], input);
    }

    #[test]
    fn hash_twox128() {
        let out = hash(&Hasher::Twox128, b"System");
        assert_eq!(out.len(), 16);
        // Well-known twox128 hash of "System"
        assert_eq!(out, hex!("26aa394eea5630e07c48ae0c9558cef7"));
    }

    #[test]
    fn hash_twox64_concat_includes_input() {
        let input = b"hello";
        let out = hash(&Hasher::Twox64Concat, input);
        // 8 bytes hash + original input
        assert_eq!(out.len(), 8 + input.len());
        assert_eq!(&out[8..], input);
    }

    #[test]
    fn hash_identity_passthrough() {
        let input = b"unchanged";
        let out = hash(&Hasher::Identity, input);
        assert_eq!(out, input);
    }

    #[test]
    fn hash_twox256() {
        let out = hash(&Hasher::Twox256, b"hello");
        assert_eq!(out.len(), 32);
        // First 16 bytes should match twox128
        let twox128 = hash(&Hasher::Twox128, b"hello");
        assert_eq!(&out[..16], &twox128[..]);
    }
}
