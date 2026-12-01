//! Device provider backed by [`libwallet`] signers.
//!
//! Works with any [`libwallet::Signer`] — software keys (Sr25519, Ed25519, Ecdsa),
//! hardware wallets (Ledger, Trezor), or derived keys from any vault.
//!
//! # Example
//!
//! ```rust,ignore
//! use pass::wallet::{SignatureType, WalletDevice};
//!
//! // Registers through `pass::workflow::prepare_enrollment` and authenticates
//! // through `pass::PassAuthenticator`.
//! let device = WalletDevice::new(&signer, signer.public(), SignatureType::Sr25519);
//! let device_id = device.device_id();
//! ```

use alloc::vec::Vec;

use blake2::{Blake2b256, Digest};

use crate::DeviceId;
use crate::key;
pub use crate::key::SignatureType;
use crate::workflow::{ChallengeRequest, DeviceAttestation, DeviceAuthenticator};
use sube::{DynValue, Error, Result};

/// Substrate-key device provider used for both registration and direct
/// authentication. The public key is explicit because libwallet's generic
/// signer trait intentionally does not require exporting it.
///
/// The signer of an [`SignatureType::Ecdsa`] device is given the blake2-256
/// hash of the message, which the runtime verifies that signature against,
/// and must sign those 32 bytes as they are: libwallet's secp256k1 pair
/// does. A signer that hashes what it is given is not for this type; sign
/// with it apart and use [`key`].
pub struct WalletDevice<'a, S: libwallet::Signer> {
    signer: &'a S,
    public_key: Vec<u8>,
    signature_type: SignatureType,
}

impl<'a, S: libwallet::Signer> WalletDevice<'a, S> {
    pub fn new(signer: &'a S, public_key: impl AsRef<[u8]>, signature_type: SignatureType) -> Self {
        Self {
            signer,
            public_key: public_key.as_ref().to_vec(),
            signature_type,
        }
    }

    /// The device's `AccountId32`, which the substrate-keys authenticator
    /// uses as its device id; see [`key::device_id`].
    pub fn device_id(&self) -> DeviceId {
        key::device_id(&self.public_key)
    }

    /// Sign the request's `SignedMessage`: the message itself, or for ECDSA
    /// its blake2-256 hash, which is what the runtime verifies that
    /// signature against. The signer of an ECDSA device signs those 32 bytes
    /// as they are, as libwallet's secp256k1 pair does.
    async fn sign(&self, request: &ChallengeRequest) -> Result<S::Signature> {
        let message = request.signed_message();
        let message = match self.signature_type {
            SignatureType::Ecdsa => Blake2b256::digest(&message).to_vec(),
            _ => message,
        };
        self.signer
            .sign_msg(message)
            .await
            .map_err(|error| Error::Signing(alloc::format!("{error}")))
    }
}

impl<S: libwallet::Signer> DeviceAuthenticator for WalletDevice<'_, S> {
    fn variant(&self) -> &'static str {
        key::VARIANT
    }

    async fn attest(&self, request: &ChallengeRequest) -> Result<DeviceAttestation> {
        let signature = self.sign(request).await?;
        key::attestation(
            request,
            &self.public_key,
            self.signature_type,
            signature.as_ref(),
        )
    }

    async fn assert(&self, request: &ChallengeRequest) -> Result<DynValue> {
        let signature = self.sign(request).await?;
        key::credential(request, self.signature_type, signature.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockSigner;

    impl libwallet::Signer for MockSigner {
        type Signature = [u8; 64];

        fn account_id(&self) -> &str {
            "mock"
        }

        async fn sign_msg(
            &self,
            _: impl AsRef<[u8]>,
        ) -> core::result::Result<Self::Signature, libwallet::SigningError> {
            Ok([9; 64])
        }

        async fn verify(&self, _: impl AsRef<[u8]>, _: impl AsRef<[u8]>) -> bool {
            true
        }
    }

    #[test]
    fn substrate_key_enrollment_and_assertion_use_one_device_identity() {
        let device = WalletDevice::new(&MockSigner, [7; 32], SignatureType::Sr25519);
        let attestation_request = ChallengeRequest {
            user_id: crate::HashedUserId([1; 32]),
            authority_id: crate::AuthorityId([3; 32]),
            context: 4,
            challenge: [6; 32],
        };
        let attestation =
            futures_lite::future::block_on(device.attest(&attestation_request)).unwrap();
        assert_eq!(attestation.device_id, device.device_id());
        assert_eq!(attestation.variant, "SubstrateKey");

        let assertion_request = ChallengeRequest {
            user_id: attestation_request.user_id,
            authority_id: attestation_request.authority_id,
            context: attestation_request.context,
            challenge: [9; 32],
        };
        // substrate-keys `KeySignature { user_id, message, signature }`.
        assert_eq!(
            futures_lite::future::block_on(device.assert(&assertion_request)).unwrap(),
            DynValue::obj(&[(
                "SubstrateKey",
                DynValue::obj(&[
                    ("user_id", DynValue::from([1u8; 32])),
                    (
                        "message",
                        DynValue::obj(&[
                            ("context", DynValue::from(4u32)),
                            ("challenge", DynValue::from([9u8; 32])),
                            ("authority_id", DynValue::from([3u8; 32])),
                        ])
                    ),
                    (
                        "signature",
                        DynValue::obj(&[("Sr25519", DynValue::from([9u8; 64].as_slice()))])
                    ),
                ])
            )])
        );
    }

    /// A signer that keeps what it was asked to sign, and answers with a
    /// signature of `N` bytes.
    #[derive(Default)]
    struct Recorder<const N: usize>(core::cell::RefCell<Vec<u8>>);

    impl<const N: usize> libwallet::Signer for Recorder<N> {
        type Signature = [u8; N];

        fn account_id(&self) -> &str {
            "recorder"
        }

        async fn sign_msg(
            &self,
            message: impl AsRef<[u8]>,
        ) -> core::result::Result<Self::Signature, libwallet::SigningError> {
            *self.0.borrow_mut() = message.as_ref().to_vec();
            Ok([0; N])
        }

        async fn verify(&self, _: impl AsRef<[u8]>, _: impl AsRef<[u8]>) -> bool {
            false
        }
    }

    /// What a key of `kind` is asked to sign for `request`.
    fn asked<const N: usize>(
        request: &ChallengeRequest,
        kind: SignatureType,
        public: &[u8],
    ) -> Vec<u8> {
        let signer = Recorder::<N>::default();
        let device = WalletDevice::new(&signer, public, kind);
        futures_lite::future::block_on(device.attest(request)).unwrap();
        signer.0.into_inner()
    }

    /// An ECDSA key is given the blake2-256 hash of the message, which is
    /// what the runtime verifies its signature against; the others the
    /// message.
    #[test]
    fn an_ecdsa_key_signs_the_hash_of_the_message() {
        let request = ChallengeRequest {
            user_id: crate::HashedUserId([1; 32]),
            authority_id: crate::AuthorityId([3; 32]),
            context: 4,
            challenge: [6; 32],
        };
        let message = request.signed_message();
        // blake2b-256 of the 68 bytes of the message: context 4, challenge
        // of sixes, authority of threes. By `b2sum -l 256`.
        let hash = "c7e7370675b14e8c66f9a096b015606e8852ffbb5b36b4d10066ade36f8399e2";
        let ecdsa = asked::<65>(&request, SignatureType::Ecdsa, &[2; 33]);
        assert_eq!(hex::encode(ecdsa), hash);
        assert_eq!(
            asked::<64>(&request, SignatureType::Sr25519, &[2; 32]),
            message
        );
        assert_eq!(
            asked::<64>(&request, SignatureType::Ed25519, &[2; 32]),
            message
        );
    }
}
