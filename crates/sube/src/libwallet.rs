//! Adapter for using a `libwallet` signer with ordinary V4 transactions.
//!
//! This optional module intentionally contains no pallet-pass knowledge.

use crate::prelude::*;
use crate::{Error, Result, Signer};
use blake2::{Blake2b, Digest, digest::typenum::U32};
use libwallet::Signer as WalletSigner;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignatureScheme {
    Sr25519,
    Ed25519,
    /// The signer is given the blake2-256 hash of the payload, which is
    /// what a chain verifies an ECDSA signature against, and must sign those
    /// 32 bytes as they are, without hashing them: libwallet's secp256k1
    /// pair does. A signer that hashes what it is given makes a signature
    /// the chain refuses.
    Ecdsa,
}

impl SignatureScheme {
    fn metadata_name(self) -> &'static str {
        match self {
            Self::Sr25519 => "Sr25519",
            Self::Ed25519 => "Ed25519",
            Self::Ecdsa => "Ecdsa",
        }
    }
}

/// Associates a libwallet signer with its on-chain AccountId32.
///
/// Keeping the account explicit also supports hardware/remote signers whose
/// generic signing trait deliberately does not export a private or public key.
pub struct LibwalletSigner<S> {
    signer: S,
    account: [u8; 32],
    scheme: SignatureScheme,
}

impl<S> LibwalletSigner<S> {
    pub fn new(signer: S, account: [u8; 32], scheme: SignatureScheme) -> Self {
        Self {
            signer,
            account,
            scheme,
        }
    }

    pub fn inner(&self) -> &S {
        &self.signer
    }

    pub fn into_inner(self) -> S {
        self.signer
    }
}

impl<S: WalletSigner> Signer for LibwalletSigner<S> {
    type Account = [u8; 32];
    type Signature = S::Signature;

    async fn sign(&self, data: impl AsRef<[u8]>) -> Result<Self::Signature> {
        // A chain verifies an ECDSA signature against the blake2-256 hash of
        // what was signed, and the signer of that scheme signs the digest it
        // is given. The other schemes sign the message.
        let digest;
        let data = match self.scheme {
            SignatureScheme::Ecdsa => {
                digest = Blake2b::<U32>::digest(data.as_ref());
                digest.as_slice()
            }
            SignatureScheme::Sr25519 | SignatureScheme::Ed25519 => data.as_ref(),
        };
        self.signer
            .sign_msg(data)
            .await
            .map_err(|error| Error::Signing(error.to_string()))
    }

    fn account(&self) -> Self::Account {
        self.account
    }

    fn signature_variant(&self) -> &str {
        self.scheme.metadata_name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::RefCell;

    /// A signer that keeps what it was asked to sign.
    #[derive(Default)]
    struct Recorder(RefCell<Vec<u8>>);

    impl libwallet::Signer for Recorder {
        type Signature = [u8; 65];

        fn account_id(&self) -> &str {
            "recorder"
        }

        async fn sign_msg(
            &self,
            message: impl AsRef<[u8]>,
        ) -> core::result::Result<Self::Signature, libwallet::SigningError> {
            *self.0.borrow_mut() = message.as_ref().to_vec();
            Ok([0; 65])
        }

        async fn verify(&self, _: impl AsRef<[u8]>, _: impl AsRef<[u8]>) -> bool {
            false
        }
    }

    fn signed(scheme: SignatureScheme, payload: &[u8]) -> Vec<u8> {
        let signer = LibwalletSigner::new(Recorder::default(), [0; 32], scheme);
        smol::block_on(signer.sign(payload)).expect("signed");
        signer.into_inner().0.into_inner()
    }

    /// An ECDSA signer is given the blake2-256 hash of the payload, which is
    /// what a chain verifies the signature against; the others the payload.
    #[test]
    fn an_ecdsa_signer_signs_the_hash_of_the_payload() {
        let payload = b"a signature payload of some length";
        // blake2b-256 of the payload, by `b2sum -l 256`.
        let hash =
            hex_literal::hex!("549b5ef98618568332b79d47ef0786a1cb7c6392f29d0dd6f57594f1dcecbe05");
        assert_eq!(signed(SignatureScheme::Ecdsa, payload), hash);
        assert_eq!(signed(SignatureScheme::Sr25519, payload), payload);
        assert_eq!(signed(SignatureScheme::Ed25519, payload), payload);
    }
}
