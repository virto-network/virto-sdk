use core::fmt::Debug;
pub use derive::Derive;

type Bytes<const N: usize> = [u8; N];

/// A key pair with a public key
pub trait Pair: Signer + Derive {
    type Public: Public;

    fn from_bytes(seed: &[u8]) -> Option<Self>
    where
        Self: Sized;

    fn public(&self) -> Self::Public;
}

pub trait Public: AsRef<[u8]> + Debug {}
impl<const N: usize> Public for Bytes<N> {}

pub trait Signature: AsRef<[u8]> + Debug + PartialEq {}
impl<const N: usize> Signature for Bytes<N> {}

/// Something that can sign messages and identify itself.
pub trait Signer {
    type Signature: Signature;

    /// A human-readable identifier for this signer (e.g. "//Alice", "ledger-1").
    fn account_id(&self) -> &str;

    fn sign_msg(
        &self,
        data: impl AsRef<[u8]>,
    ) -> impl core::future::Future<Output = Result<Self::Signature, SigningError>>;

    fn verify(
        &self,
        msg: impl AsRef<[u8]>,
        sig: impl AsRef<[u8]>,
    ) -> impl core::future::Future<Output = bool>;
}

#[derive(Debug)]
pub enum SigningError {
    Locked,
    NoAccount,
    /// The message is not a digest of the length the key signs: a secp256k1
    /// pair signs 32 bytes, the hash its chain makes of what is signed.
    NotADigest,
    /// A hardware signer (Ledger, Trezor) returned an error.
    Hardware(arrayvec::ArrayString<64>),
    /// The signature needs randomness and the build has no source of it:
    /// sr25519 signs only with the `rand` feature.
    NoRandomness,
}

impl core::fmt::Display for SigningError {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            SigningError::Locked => write!(f, "Wallet is locked"),
            SigningError::NoAccount => write!(f, "No account available"),
            SigningError::NotADigest => write!(f, "Not a digest of the length the key signs"),
            SigningError::Hardware(msg) => write!(f, "{}", msg),
            SigningError::NoRandomness => {
                write!(f, "No randomness to sign with: libwallet needs its `rand` feature")
            }
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for SigningError {}

/// Wrappers to represent any supported key pair.
pub mod any {
    use super::{Public, Signature, SigningError};
    use core::fmt;
    use zeroize::Zeroize;

    #[non_exhaustive]
    pub enum Pair {
        #[cfg(feature = "sr25519")]
        Sr25519(super::sr25519::Pair),
        #[cfg(feature = "secp256k1")]
        Secp256k1(super::secp256k1::Pair),
        #[cfg(feature = "ed25519")]
        Ed25519(super::ed25519::Pair),
    }

    impl Drop for Pair {
        fn drop(&mut self) {
            match self {
                #[cfg(feature = "sr25519")]
                Pair::Sr25519(ref mut kp) => kp.zeroize(),
                #[cfg(feature = "secp256k1")]
                Pair::Secp256k1(ref mut kp) => kp.zeroize(),
                #[cfg(feature = "ed25519")]
                Pair::Ed25519(ref mut kp) => kp.zeroize(),
            }
        }
    }

    impl fmt::Debug for Pair {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                #[cfg(feature = "sr25519")]
                Pair::Sr25519(_) => f.debug_tuple("Sr25519").field(&"<redacted>").finish(),
                #[cfg(feature = "secp256k1")]
                Pair::Secp256k1(_) => f.debug_tuple("Secp256k1").field(&"<redacted>").finish(),
                #[cfg(feature = "ed25519")]
                Pair::Ed25519(_) => f.debug_tuple("Ed25519").field(&"<redacted>").finish(),
            }
        }
    }

    impl super::Pair for Pair {
        type Public = AnyPublic;

        fn from_bytes(seed: &[u8]) -> Option<Self> {
            #[cfg(feature = "sr25519")]
            if let Some(p) = <super::sr25519::Pair as super::Pair>::from_bytes(seed) {
                return Some(Self::Sr25519(p));
            }
            #[cfg(feature = "secp256k1")]
            if let Some(p) = <super::secp256k1::Pair as super::Pair>::from_bytes(seed) {
                return Some(Self::Secp256k1(p));
            }
            #[cfg(feature = "ed25519")]
            if let Some(p) = <super::ed25519::Pair as super::Pair>::from_bytes(seed) {
                return Some(Self::Ed25519(p));
            }
            None
        }

        fn public(&self) -> Self::Public {
            match self {
                #[cfg(feature = "sr25519")]
                Pair::Sr25519(p) => AnyPublic::Sr25519(p.public()),
                #[cfg(feature = "secp256k1")]
                Pair::Secp256k1(p) => AnyPublic::Secp256k1(p.public()),
                #[cfg(feature = "ed25519")]
                Pair::Ed25519(p) => AnyPublic::Ed25519(p.public()),
            }
        }
    }

    impl super::Derive for Pair {
        type Pair = Pair;

        fn derive(&self, path: &str) -> Self::Pair {
            match self {
                #[cfg(feature = "sr25519")]
                Pair::Sr25519(kp) => Pair::Sr25519(kp.derive(path)),
                #[cfg(feature = "secp256k1")]
                Pair::Secp256k1(kp) => Pair::Secp256k1(kp.derive(path)),
                #[cfg(feature = "ed25519")]
                Pair::Ed25519(kp) => Pair::Ed25519(kp.derive(path)),
            }
        }
    }

    #[cfg(feature = "sr25519")]
    impl From<super::sr25519::Pair> for Pair {
        fn from(p: super::sr25519::Pair) -> Self {
            Self::Sr25519(p)
        }
    }

    #[cfg(feature = "secp256k1")]
    impl From<super::secp256k1::Pair> for Pair {
        fn from(p: super::secp256k1::Pair) -> Self {
            Self::Secp256k1(p)
        }
    }

    #[cfg(feature = "ed25519")]
    impl From<super::ed25519::Pair> for Pair {
        fn from(p: super::ed25519::Pair) -> Self {
            Self::Ed25519(p)
        }
    }

    impl super::Signer for Pair {
        type Signature = AnySignature;

        fn account_id(&self) -> &str {
            match self {
                #[cfg(feature = "sr25519")]
                Pair::Sr25519(_) => "sr25519",
                #[cfg(feature = "secp256k1")]
                Pair::Secp256k1(_) => "secp256k1",
                #[cfg(feature = "ed25519")]
                Pair::Ed25519(_) => "ed25519",
            }
        }

        async fn sign_msg(&self, msg: impl AsRef<[u8]>) -> Result<Self::Signature, SigningError> {
            match self {
                #[cfg(feature = "sr25519")]
                Pair::Sr25519(p) => Ok(AnySignature::Sr25519(p.sign_msg(msg).await?)),
                #[cfg(feature = "secp256k1")]
                Pair::Secp256k1(p) => Ok(AnySignature::Secp256k1(p.sign_msg(msg).await?)),
                #[cfg(feature = "ed25519")]
                Pair::Ed25519(p) => Ok(AnySignature::Ed25519(p.sign_msg(msg).await?)),
            }
        }

        async fn verify(&self, msg: impl AsRef<[u8]>, sig: impl AsRef<[u8]>) -> bool {
            match self {
                #[cfg(feature = "sr25519")]
                Pair::Sr25519(p) => super::Signer::verify(p, msg, sig).await,
                #[cfg(feature = "secp256k1")]
                Pair::Secp256k1(p) => super::Signer::verify(p, msg, sig).await,
                #[cfg(feature = "ed25519")]
                Pair::Ed25519(p) => super::Signer::verify(p, msg, sig).await,
            }
        }
    }

    #[derive(Debug)]
    #[non_exhaustive]
    pub enum AnyPublic {
        #[cfg(feature = "sr25519")]
        Sr25519(super::Bytes<{ super::sr25519::SEED_LEN }>),
        #[cfg(feature = "secp256k1")]
        Secp256k1(super::Bytes<33>),
        #[cfg(feature = "ed25519")]
        Ed25519(super::Bytes<32>),
    }

    impl AsRef<[u8]> for AnyPublic {
        fn as_ref(&self) -> &[u8] {
            match self {
                #[cfg(feature = "sr25519")]
                AnyPublic::Sr25519(p) => p.as_ref(),
                #[cfg(feature = "secp256k1")]
                AnyPublic::Secp256k1(p) => p.as_ref(),
                #[cfg(feature = "ed25519")]
                AnyPublic::Ed25519(p) => p.as_ref(),
            }
        }
    }

    impl fmt::Display for AnyPublic {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            for b in self.as_ref() {
                write!(f, "{:02X}", b)?;
            }
            Ok(())
        }
    }
    impl Public for AnyPublic {}

    #[derive(Debug, PartialEq)]
    #[non_exhaustive]
    pub enum AnySignature {
        #[cfg(feature = "sr25519")]
        Sr25519(super::Bytes<{ super::sr25519::SIG_LEN }>),
        #[cfg(feature = "secp256k1")]
        Secp256k1(super::Bytes<{ super::secp256k1::SIG_LEN }>),
        #[cfg(feature = "ed25519")]
        Ed25519(super::Bytes<{ super::ed25519::SIG_LEN }>),
    }

    impl AsRef<[u8]> for AnySignature {
        fn as_ref(&self) -> &[u8] {
            match self {
                #[cfg(feature = "sr25519")]
                AnySignature::Sr25519(s) => s.as_ref(),
                #[cfg(feature = "secp256k1")]
                AnySignature::Secp256k1(s) => s.as_ref(),
                #[cfg(feature = "ed25519")]
                AnySignature::Ed25519(s) => s.as_ref(),
            }
        }
    }


    impl Signature for AnySignature {}
}

/// The sr25519 key pair, for a caller that knows its algorithm and does not
/// go through [`any::Pair`].
#[cfg(feature = "sr25519")]
pub mod sr25519 {
    use super::{derive::Junction, Bytes, Derive, Signer};
    use schnorrkel::{
        derive::{ChainCode, Derivation},
        ExpansionMode, Keypair, MiniSecretKey, SecretKey, MINI_SECRET_KEY_LENGTH,
    };
    use zeroize::{Zeroize, Zeroizing};

    pub(super) const SEED_LEN: usize = MINI_SECRET_KEY_LENGTH;
    pub(super) const SIG_LEN: usize = 64;
    pub type Public = Bytes<32>;
    pub type Signature = Bytes<64>;
    const SIGNING_CTX: &[u8] = b"substrate";

    /// A key pair made from a seed with [`from_bytes`], which takes its
    /// first 32 bytes, or derived from another pair. Its secret key cannot
    /// be read, it is not `Clone`, and its `Debug` output is the public key.
    /// The secret key is wiped when the pair is dropped.
    ///
    /// Deriving with a path that has no junction, such as an empty one,
    /// gives a pair of the same key.
    ///
    /// [`from_bytes`]: crate::Pair::from_bytes
    pub struct Pair {
        keypair: Keypair,
    }

    impl super::Pair for Pair {
        type Public = Public;

        fn from_bytes(bytes: &[u8]) -> Option<Self> {
            let minikey = MiniSecretKey::from_bytes(bytes.get(..SEED_LEN)?).ok()?;
            Some(Pair {
                keypair: minikey.expand_to_keypair(ExpansionMode::Ed25519),
            })
        }

        fn public(&self) -> Self::Public {
            self.keypair.public.to_bytes()
        }
    }

    impl Signer for Pair {
        type Signature = Signature;

        fn account_id(&self) -> &str {
            "sr25519"
        }

        /// Signs with a nonce that takes randomness from the system, which
        /// the `rand` feature provides. Without it this is
        /// [`SigningError::NoRandomness`](super::SigningError::NoRandomness).
        async fn sign_msg(&self, msg: impl AsRef<[u8]>) -> Result<Self::Signature, super::SigningError> {
            // schnorrkel panics when it has no system randomness, and has it
            // through this feature.
            #[cfg(feature = "rand")]
            {
                let context = schnorrkel::signing_context(SIGNING_CTX);
                Ok(self.keypair.sign(context.bytes(msg.as_ref())).to_bytes())
            }
            #[cfg(not(feature = "rand"))]
            {
                let _ = msg;
                Err(super::SigningError::NoRandomness)
            }
        }

        async fn verify(&self, msg: impl AsRef<[u8]>, sig: impl AsRef<[u8]>) -> bool {
            let sig = match schnorrkel::Signature::from_bytes(sig.as_ref()) {
                Ok(s) => s,
                Err(_) => return false,
            };
            self.keypair
                .public
                .verify_simple(SIGNING_CTX, msg.as_ref(), &sig)
                .is_ok()
        }
    }

    impl Derive for Pair {
        type Pair = Self;

        fn derive(&self, path: &str) -> Self
        where
            Self: Sized,
        {
            let secret = super::derive::parse_substrate_junctions(path).fold(
                self.keypair.secret.clone(),
                |key, (part, hard)| {
                    if hard {
                        key.hard_derive_mini_secret_key(Some(ChainCode(part)), [])
                            .0
                            .expand(ExpansionMode::Ed25519)
                    } else {
                        derive_simple(key, part)
                    }
                },
            );
            Pair {
                keypair: secret.into(),
            }
        }
    }

    impl Zeroize for Pair {
        fn zeroize(&mut self) {
            self.keypair.zeroize();
        }
    }

    impl Drop for Pair {
        fn drop(&mut self) {
            // schnorrkel wipes the secret key when the key pair is dropped.
            // It is done here as well, as the other pairs do.
            self.zeroize();
        }
    }

    impl core::fmt::Debug for Pair {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str("sr25519::Pair(0x")?;
            for byte in self.keypair.public.to_bytes() {
                write!(f, "{byte:02x}")?;
            }
            f.write_str(")")
        }
    }

    fn derive_simple(key: SecretKey, j: Junction) -> SecretKey {
        use rand_chacha::rand_core::SeedableRng;
        // Seed from secret key bytes for a per-key deterministic nonce
        // instead of a globally predictable zero seed.
        let key_bytes = Zeroizing::new(key.to_bytes());
        let mut seed = Zeroizing::new([0u8; 32]);
        seed.copy_from_slice(&key_bytes[..32]);
        let rng = rand_chacha::ChaChaRng::from_seed(*seed);
        key.derived_key_simple_rng(ChainCode(j), [], rng).0
    }

    #[cfg(test)]
    mod tests {
        use crate::{Derive, Pair};

        /// Signing draws system randomness, which only `rand` enables.
        #[test]
        #[cfg(feature = "rand")]
        fn sign_and_verify() {
            use crate::Signer;
            let pair: super::Pair = Pair::from_bytes(&[7; 32]).unwrap();
            smol::block_on(async {
                let signature = Signer::sign_msg(&pair, b"a message").await.unwrap();
                assert!(Signer::verify(&pair, b"a message", signature).await);
                assert!(!Signer::verify(&pair, b"another message", signature).await);
            });
        }

        /// Without `rand` there is nothing to sign with, which is an error
        /// and not schnorrkel's panic. Deriving needs no randomness.
        #[test]
        #[cfg(not(feature = "rand"))]
        fn signing_without_randomness_is_an_error() {
            use crate::{Signer, SigningError};
            let pair: super::Pair = Pair::from_bytes(&[7; 32]).unwrap();
            let child = pair.derive("//hard/soft");
            assert_ne!(child.public(), pair.public());
            smol::block_on(async {
                let signed = Signer::sign_msg(&pair, b"a message").await;
                assert!(matches!(signed, Err(SigningError::NoRandomness)));
            });
        }

        #[test]
        fn derive_substrate_keypair() {
            // "rotate increase color sustain print future moon rigid hunt wild diagram online"
            let seed = b"\x70\x8a\x2b\xe9\x96\xb8\x7d\x1e\x7b\xb2\x3f\x3c\xfa\x9b\xac\x80\x4c\x83\x35\x9e\x30\x85\x98\xb0\xcb\x20\x72\x82\x90\x68\x47\x57";

            for (path, pubkey) in [
                // from subkey
                (
                    "//test",
                    b"\x0a\x04\x17\x5e\x09\x7c\x49\x26\x45\xa9\x8e\x1f\x28\x18\xa3\x95\x07\xb9\xfc\xba\x02\x03\x4d\x24\x4d\x27\xa3\x4d\xd3\xea\x2a\x11",
                ), (
                    "/test",
                    b"\x9e\x75\x15\xf2\x87\x0a\xee\x0c\x54\x5f\x84\x35\x1f\xd4\xed\xd3\xc2\x48\x26\x8d\x2c\xb5\xfd\x97\x88\x55\x12\x10\xb8\x99\x9b\x76",
                ), (
                    "//test//123",
                    b"\x50\xb3\x99\x79\xff\x3b\x54\x7d\x41\x7c\x8e\xda\xe8\xab\x84\x21\x0a\x6d\xef\x64\x14\x3f\x3e\xdc\x46\x7a\xf5\x2a\xf5\x53\x72\x06",
                ), (
                    "//test/123",
                    b"\x7a\x39\xc7\x6b\x2a\x0c\x25\xc7\x37\x92\x0d\x5a\x4c\xc4\x07\x6e\xdd\x7a\xe2\xf0\x48\x99\x9b\x92\x54\xa7\xe6\x11\xcf\xf8\x78\x3a",
                ), (
                    "/test/123",
                    b"\x48\xce\x4b\x7e\x7c\xe5\x87\xf6\xad\x1e\x14\x96\x51\x77\x94\xf1\x28\x82\xb9\xff\x69\xc9\x11\xf7\xda\x7c\x15\x7a\xdc\x9d\x24\x4e",
                ),
            ] {
                let root: super::Pair = Pair::from_bytes(seed).unwrap();
                let derived = root.derive(path);
                assert_eq!(&derived.public(), pubkey);
            }
        }

        #[test]
        #[cfg(all(feature = "substrate", feature = "mnemonic"))]
        fn derive_keypair_from_phrase() {
            use crate::Mnemonic;
            let phrase =
                "rotate increase color sustain print future moon rigid hunt wild diagram online";

            for (path, pubkey) in [
                (
                    "//test",
                    b"\x0a\x04\x17\x5e\x09\x7c\x49\x26\x45\xa9\x8e\x1f\x28\x18\xa3\x95\x07\xb9\xfc\xba\x02\x03\x4d\x24\x4d\x27\xa3\x4d\xd3\xea\x2a\x11",
                ), (
                    "/test",
                    b"\x9e\x75\x15\xf2\x87\x0a\xee\x0c\x54\x5f\x84\x35\x1f\xd4\xed\xd3\xc2\x48\x26\x8d\x2c\xb5\xfd\x97\x88\x55\x12\x10\xb8\x99\x9b\x76",
                ), (
                    "//test//123",
                    b"\x50\xb3\x99\x79\xff\x3b\x54\x7d\x41\x7c\x8e\xda\xe8\xab\x84\x21\x0a\x6d\xef\x64\x14\x3f\x3e\xdc\x46\x7a\xf5\x2a\xf5\x53\x72\x06",
                ), (
                    "//test/123",
                    b"\x7a\x39\xc7\x6b\x2a\x0c\x25\xc7\x37\x92\x0d\x5a\x4c\xc4\x07\x6e\xdd\x7a\xe2\xf0\x48\x99\x9b\x92\x54\xa7\xe6\x11\xcf\xf8\x78\x3a",
                ), (
                    "/test/123",
                    b"\x48\xce\x4b\x7e\x7c\xe5\x87\xf6\xad\x1e\x14\x96\x51\x77\x94\xf1\x28\x82\xb9\xff\x69\xc9\x11\xf7\xda\x7c\x15\x7a\xdc\x9d\x24\x4e",
                ),
            ] {
                let phrase = Mnemonic::from_phrase(phrase).unwrap();
                let seed = crate::seed_from_entropy(phrase.entropy(), "");

                let root: super::Pair = Pair::from_bytes(&*seed).expect("valid seed");
                let derived = root.derive(path);
                assert_eq!(&derived.public(), pubkey);
            }
        }
    }
}

/// The ed25519 key pair, for a caller that knows its algorithm and does not
/// go through [`any::Pair`].
#[cfg(feature = "ed25519")]
pub mod ed25519 {
    use super::{Bytes, Signer};
    use zeroize::Zeroize;

    pub(super) const SEED_LEN: usize = 32;
    pub(super) const SIG_LEN: usize = 64;
    pub type Public = Bytes<32>;
    pub type Signature = Bytes<SIG_LEN>;

    pub struct Pair {
        secret: ed25519_dalek::SigningKey,
    }

    impl super::Pair for Pair {
        type Public = Public;

        fn from_bytes(bytes: &[u8]) -> Option<Self> {
            let seed: [u8; 32] = bytes.get(..SEED_LEN)?.try_into().ok()?;
            Some(Pair {
                secret: ed25519_dalek::SigningKey::from_bytes(&seed),
            })
        }

        fn public(&self) -> Self::Public {
            self.secret.verifying_key().to_bytes()
        }
    }

    impl Signer for Pair {
        type Signature = Signature;

        fn account_id(&self) -> &str {
            "ed25519"
        }

        async fn sign_msg(&self, msg: impl AsRef<[u8]>) -> Result<Self::Signature, super::SigningError> {
            use ed25519_dalek::Signer;
            let sig = self.secret.sign(msg.as_ref());
            Ok(sig.to_bytes())
        }

        async fn verify(&self, msg: impl AsRef<[u8]>, sig: impl AsRef<[u8]>) -> bool {
            use ed25519_dalek::Verifier;
            let Ok(sig) = ed25519_dalek::Signature::from_slice(sig.as_ref()) else {
                return false;
            };
            self.secret.verifying_key().verify(msg.as_ref(), &sig).is_ok()
        }
    }

    impl super::Derive for Pair {
        type Pair = Self;
        fn derive(&self, _path: &str) -> Self {
            // SLIP-0010 derivation handled by chain-specific vault wrapper
            Pair { secret: self.secret.clone() }
        }
    }

    impl zeroize::Zeroize for Pair {
        fn zeroize(&mut self) {
            // Overwrite the signing key bytes. ed25519-dalek also zeroizes
            // on its own Drop, but we do it explicitly for defense-in-depth.
            let zero_key = ed25519_dalek::SigningKey::from_bytes(&[0u8; 32]);
            self.secret = zero_key;
        }
    }

    impl Drop for Pair {
        fn drop(&mut self) {
            self.zeroize();
        }
    }

    impl core::fmt::Debug for Pair {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.debug_struct("ed25519::Pair").field("key", &"<redacted>").finish()
        }
    }
}

/// The secp256k1 key pair, for a caller that knows its algorithm and does
/// not go through [`any::Pair`].
#[cfg(feature = "secp256k1")]
pub mod secp256k1 {
    use super::{Bytes, Signer};
    use k256::ecdsa::{self, signature::hazmat::PrehashVerifier};
    use zeroize::Zeroize;

    pub(super) const SEED_LEN: usize = 32;
    pub(super) const SIG_LEN: usize = 65; // r(32) + s(32) + recovery_id(1)
    pub type Public = Bytes<33>; // compressed public key
    pub type Signature = Bytes<SIG_LEN>;

    /// The length of what a pair signs: the digest its chain makes.
    const DIGEST_LEN: usize = 32;

    /// A key pair that signs a digest. [`sign_msg`] and [`verify`] take the
    /// 32 bytes the chain hashes what is signed to (Keccak-256 for an
    /// Ethereum transaction, SHA-256 for a Cosmos one, blake2-256 for a
    /// Substrate one) and do not hash them again. Anything that is not 32
    /// bytes long is not signed, and does not verify.
    ///
    /// [`sign_msg`]: crate::Signer::sign_msg
    /// [`verify`]: crate::Signer::verify
    pub struct Pair {
        secret: k256::ecdsa::SigningKey,
    }

    impl super::Pair for Pair {
        type Public = Public;

        fn from_bytes(bytes: &[u8]) -> Option<Self> {
            let secret = ecdsa::SigningKey::from_slice(bytes.get(..SEED_LEN)?).ok()?;
            Some(Pair { secret })
        }

        fn public(&self) -> Self::Public {
            let vk = self.secret.verifying_key();
            let compressed = vk.to_sec1_point(true);
            let mut key = [0u8; 33];
            key.copy_from_slice(compressed.as_bytes());
            key
        }
    }

    impl Signer for Pair {
        type Signature = Signature;

        fn account_id(&self) -> &str {
            "secp256k1"
        }

        async fn sign_msg(&self, msg: impl AsRef<[u8]>) -> Result<Self::Signature, super::SigningError> {
            let prehash = msg.as_ref();
            // ECDSA signs the leftmost 32 bytes of what it is given, and
            // fewer padded with zeros: of a message that is not a digest it
            // would sign a part, which is a signature of every message with
            // that part.
            if prehash.len() != DIGEST_LEN {
                return Err(super::SigningError::NotADigest);
            }
            let (sig, recid) = self.secret.sign_prehash_recoverable(prehash);
            let mut out = [0u8; SIG_LEN];
            out[..64].copy_from_slice(&sig.to_bytes());
            out[64] = recid.to_byte();
            Ok(out)
        }

        async fn verify(&self, msg: impl AsRef<[u8]>, sig: impl AsRef<[u8]>) -> bool {
            let sig_bytes = sig.as_ref();
            if sig_bytes.len() < 64 || msg.as_ref().len() != DIGEST_LEN {
                return false;
            }
            let Ok(sig) = ecdsa::Signature::from_slice(&sig_bytes[..64]) else {
                return false;
            };
            // `sign_msg` treats `msg` as a prehash (the chain-specific digest),
            // so verification must not hash it again.
            self.secret.verifying_key().verify_prehash(msg.as_ref(), &sig).is_ok()
        }
    }

    impl super::Derive for Pair {
        type Pair = Self;

        fn derive(&self, _path: &str) -> Self {
            // BIP32 derivation is handled by the chain-specific vault wrapper,
            // not by the raw key pair. This is a no-op placeholder.
            Pair {
                secret: self.secret.clone(),
            }
        }
    }

    impl zeroize::Zeroize for Pair {
        fn zeroize(&mut self) {
            // Overwrite with a known valid key. k256::SigningKey also zeroizes
            // on its own Drop, but we do it explicitly for defense-in-depth.
            if let Ok(zero) = ecdsa::SigningKey::from_slice(&[1u8; 32]) {
                self.secret = zero;
            }
        }
    }

    impl Drop for Pair {
        fn drop(&mut self) {
            self.zeroize();
        }
    }

    impl core::fmt::Debug for Pair {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.debug_struct("secp256k1::Pair").field("key", &"<redacted>").finish()
        }
    }
}

mod derive {
    use super::Bytes;
    #[cfg(feature = "sr25519")]
    use blake2::{digest::consts::U32, Blake2b, Digest};

    /// Something to derive key pairs form
    pub trait Derive {
        type Pair: super::Signer;

        fn derive(&self, path: &str) -> Self::Pair
        where
            Self: Sized;
    }

    const JUNCTION_LEN: usize = 32;
    pub(super) type Junction = Bytes<JUNCTION_LEN>;

    #[cfg(feature = "sr25519")]
    pub(super) fn parse_substrate_junctions(
        path: &str,
    ) -> impl Iterator<Item = (Junction, bool)> + '_ {
        path.split_inclusive('/')
            .flat_map(|s| if s == "/" { "" } else { s }.split('/')) // "//Alice//Bob" -> ["","","Alice","","","Bob"]
            .scan(0u8, |j, part| {
                Some(if part.is_empty() {
                    *j += 1;
                    None
                } else {
                    let hard = *j > 1;
                    *j = 0;
                    Some((encoded_junction(part), hard))
                })
            })
            .flatten()
    }

    /// The 32 bytes a junction stands for, as Substrate makes them: a
    /// number as a little-endian `u64`, and any other name as its SCALE
    /// encoding, the compact length and then the bytes. An encoding longer
    /// than 32 bytes, which is that of a name of 32 bytes or more, is
    /// replaced by its blake2-256 hash.
    #[cfg(feature = "sr25519")]
    fn encoded_junction(part: &str) -> Junction {
        let mut code = [0; JUNCTION_LEN];
        if let Ok(n) = part.parse::<u64>() {
            code[..8].copy_from_slice(&n.to_le_bytes());
            return code;
        }
        let (prefix, prefix_len) = compact_length(part.len());
        let prefix = &prefix[..prefix_len];
        if prefix.len() + part.len() > JUNCTION_LEN {
            let mut hash = Blake2b::<U32>::new();
            hash.update(prefix);
            hash.update(part.as_bytes());
            code.copy_from_slice(&hash.finalize());
        } else {
            code[..prefix.len()].copy_from_slice(prefix);
            code[prefix.len()..prefix.len() + part.len()].copy_from_slice(part.as_bytes());
        }
        code
    }

    /// The SCALE compact encoding of a length, and how many of the bytes it
    /// takes.
    #[cfg(feature = "sr25519")]
    fn compact_length(len: usize) -> ([u8; 9], usize) {
        let len = len as u64;
        let mut out = [0; 9];
        let used = if len < 1 << 6 {
            out[0] = (len as u8) << 2;
            1
        } else if len < 1 << 14 {
            out[..2].copy_from_slice(&((len as u16) << 2 | 0b01).to_le_bytes());
            2
        } else if len < 1 << 30 {
            out[..4].copy_from_slice(&((len as u32) << 2 | 0b10).to_le_bytes());
            4
        } else {
            // The length in as few bytes as hold it, four at least, after
            // a byte that says how many.
            let bytes = (8 - len.leading_zeros() as usize / 8).max(4);
            out[0] = ((bytes - 4) as u8) << 2 | 0b11;
            out[1..=bytes].copy_from_slice(&len.to_le_bytes()[..bytes]);
            bytes + 1
        };
        (out, used)
    }

    #[cfg(all(test, feature = "sr25519"))]
    mod tests {
        use super::*;
        extern crate alloc;
        use alloc::vec::Vec;

        #[test]
        fn substrate_junctions() {
            let path = "//Alice//Bob/123//loremipsumdolor";
            let out: Vec<_> = parse_substrate_junctions(path).map(|(_, h)| h).collect();
            assert_eq!(out, vec![true, true, false, true]);
        }

        /// A length as SCALE writes it, at each change of form.
        #[test]
        fn a_length_is_scale_compact() {
            let compact = |len| {
                let (bytes, used) = compact_length(len);
                bytes[..used].to_vec()
            };
            assert_eq!(compact(0), [0x00]);
            assert_eq!(compact(31), [0x7c]);
            assert_eq!(compact(63), [0xfc]);
            assert_eq!(compact(64), [0x01, 0x01]);
            assert_eq!(compact(16383), [0xfd, 0xff]);
            assert_eq!(compact(16384), [0x02, 0x00, 0x01, 0x00]);
            assert_eq!(compact((1 << 30) - 1), [0xfe, 0xff, 0xff, 0xff]);
            assert_eq!(compact(1 << 30), [0x03, 0x00, 0x00, 0x00, 0x40]);
            #[cfg(target_pointer_width = "64")]
            assert_eq!(compact(1 << 32), [0x07, 0x00, 0x00, 0x00, 0x00, 0x01]);
        }

        /// A name of up to 31 bytes is its length and itself; a longer one
        /// is the blake2-256 hash of that.
        #[test]
        fn a_long_name_is_hashed() {
            let name = "a".repeat(31);
            let code = encoded_junction(&name);
            assert_eq!(code[0], 31 << 2);
            assert_eq!(&code[1..], name.as_bytes());

            // The hashes are `b2sum -l 256` of the byte 0x80 before 32
            // letters, and of the bytes 0x01 0x01 before 64.
            let hex = |code: Junction| {
                code.iter()
                    .map(|byte| alloc::format!("{byte:02x}"))
                    .collect::<alloc::string::String>()
            };
            assert_eq!(
                hex(encoded_junction(&"x".repeat(32))),
                "0fc385f05c9193d62e98dec8d55e8a4f7a4bb08173b78be83dfceadf41a15238"
            );
            assert_eq!(
                hex(encoded_junction(&"x".repeat(64))),
                "483c9e03321210a49ee7cf7c1bc61dc0e83b46816a27b869143a3db43ac0040f"
            );
        }
    }
}
