//! Values of the substrate-keys authenticator, for a signature that was made
//! elsewhere.
//!
//! [`WalletDevice`](crate::wallet::WalletDevice) signs and builds these in
//! one step. Use the functions here when the key answers apart from the
//! code that builds the transaction: sign
//! [`ChallengeRequest::signed_message`] and pass the signature in. For an
//! ECDSA key see [`SignatureType::Ecdsa`] for what is signed.

use alloc::format;

use blake2::{Blake2b256, Digest};
use sube::{DynValue, Error, Result};

use crate::DeviceId;
use crate::workflow::{ChallengeRequest, DeviceAttestation};

/// Variant of key devices in the runtime's attestation and credential enums.
pub const VARIANT: &str = "SubstrateKey";

/// Substrate `MultiSignature` variant.
///
/// Must be specified explicitly at credential construction. The libwallet
/// `Signer` trait does not reliably expose the underlying algorithm (a
/// `DerivedSigner` returns its derivation path from `account_id()`, not the
/// algorithm name), and guessing wrong produces credentials that fail
/// on-chain verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SignatureType {
    Sr25519,
    Ed25519,
    /// The runtime verifies this signature against the blake2-256 hash of
    /// the message. A signer that signs a digest as it is given, as
    /// libwallet's secp256k1 pair does, signs that hash; one that hashes
    /// what it signs, as sp-core's pair does, signs the message.
    Ecdsa,
}

impl SignatureType {
    fn variant_name(self) -> &'static str {
        match self {
            Self::Sr25519 => "Sr25519",
            Self::Ed25519 => "Ed25519",
            Self::Ecdsa => "Ecdsa",
        }
    }

    /// Length in bytes of a signature and of a public key of this type.
    fn lengths(self) -> (usize, usize) {
        match self {
            Self::Sr25519 | Self::Ed25519 => (64, 32),
            Self::Ecdsa => (65, 33),
        }
    }
}

/// The device id of a key: the public key itself for sr25519 and ed25519,
/// its blake2-256 hash for a 33-byte ECDSA key.
pub fn device_id(public_key: &[u8]) -> DeviceId {
    DeviceId(match <[u8; 32]>::try_from(public_key) {
        Ok(public) => public,
        Err(_) => Blake2b256::digest(public_key).into(),
    })
}

/// `signature` as a `MultiSignature` value. One of another length is
/// refused: it would be written as it comes, into bytes the runtime cannot
/// read.
fn signature_value(kind: SignatureType, signature: &[u8]) -> Result<DynValue> {
    let (length, _) = kind.lengths();
    if signature.len() != length {
        return Err(Error::Signing(format!(
            "{} bytes are not a {} signature, which has {length}",
            signature.len(),
            kind.variant_name(),
        )));
    }
    Ok(DynValue::obj(&[(
        kind.variant_name(),
        DynValue::from(signature),
    )]))
}

/// The attestation that registers the key `public_key`, given its
/// `signature` over `request.signed_message()`.
///
/// Fails if either is not as long as `kind` makes them. The signature
/// itself is verified by the runtime, not here.
pub fn attestation(
    request: &ChallengeRequest,
    public_key: &[u8],
    kind: SignatureType,
    signature: &[u8],
) -> Result<DeviceAttestation> {
    let (_, length) = kind.lengths();
    if public_key.len() != length {
        return Err(Error::Signing(format!(
            "{} bytes are not a {} public key, which has {length}",
            public_key.len(),
            kind.variant_name(),
        )));
    }
    let signature = signature_value(kind, signature)?;
    let device_id = device_id(public_key);
    Ok(DeviceAttestation {
        device_id,
        variant: VARIANT.into(),
        // substrate-keys `KeyRegistration { public, message, signature }`.
        payload: DynValue::obj(&[
            ("public", DynValue::from(device_id.0)),
            ("message", request.message_value()),
            ("signature", signature),
        ]),
    })
}

/// The credential that answers `request`, given the key's `signature` over
/// `request.signed_message()`.
///
/// Fails if `signature` is not as long as `kind` makes it. The signature
/// itself is verified by the runtime, not here.
pub fn credential(
    request: &ChallengeRequest,
    kind: SignatureType,
    signature: &[u8],
) -> Result<DynValue> {
    let signature = signature_value(kind, signature)?;
    // substrate-keys `KeySignature { user_id, message, signature }`.
    Ok(DynValue::obj(&[(
        VARIANT,
        DynValue::obj(&[
            ("user_id", DynValue::from(request.user_id.0)),
            ("message", request.message_value()),
            ("signature", signature),
        ]),
    )]))
}
