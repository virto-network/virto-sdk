//! Scoped session registration and authorization.

use alloc::string::String;
use alloc::{format, vec};

use blake2::{Blake2b256, Digest};
use codec::Encode;
use sube::extrinsic::{ChainContext, assemble_signed_v4};
use sube::metadata::ExtrinsicMeta;
use sube::{DynValue, Error, ExtrinsicAssembler, Metadata, PreparedCall, Registry, Result, Signer};

use crate::config::{PassRuntimeConfig, body};
use crate::{Account, DeviceFilter};

/// V4 session authorization: the pass account supplies the nonce while the
/// session account is encoded and signs the extrinsic.
///
/// Calls outside the session's filter are refused before signing, and an
/// `Admin` filter, which would allow every call, is refused outright.
pub struct SessionAuthorizer<S> {
    pass_account: Account,
    signer: S,
    filter: DeviceFilter,
}

impl<S> SessionAuthorizer<S> {
    pub fn new(pass_account: Account, signer: S, filter: DeviceFilter) -> Result<Self> {
        if matches!(filter, DeviceFilter::Admin) {
            return Err(Error::OperationFailed(
                "Admin sessions are not permitted".into(),
            ));
        }
        Ok(Self {
            pass_account,
            signer,
            filter,
        })
    }
}

impl<S: Signer> ExtrinsicAssembler for SessionAuthorizer<S> {
    type Account = [u8; 32];

    fn nonce_account(&self) -> Self::Account {
        self.pass_account.0
    }

    async fn assemble(
        &self,
        encoded_call: &[u8],
        meta: &ExtrinsicMeta,
        registry: &Registry,
        ctx: &ChainContext,
        overrides: &[(String, DynValue)],
    ) -> Result<sube::extrinsic::AssembledExtrinsic> {
        if !self.filter.allows(encoded_call) {
            return Err(Error::OperationFailed(
                "call is outside the local session policy".into(),
            ));
        }
        assemble_signed_v4(&self.signer, encoded_call, meta, registry, ctx, overrides).await
    }
}

pub fn session_duration(config: &PassRuntimeConfig, requested: Option<u32>) -> Result<u32> {
    match requested {
        Some(0) => Err(Error::BadInput),
        Some(duration) if duration > config.max_session_duration => {
            Err(Error::OperationFailed(format!(
                "requested session duration {duration} exceeds runtime maximum {}",
                config.max_session_duration
            )))
        }
        Some(duration) => Ok(duration),
        None => Ok(config.max_session_duration),
    }
}

pub fn prepare_add_session_key(
    metadata: &Metadata,
    config: &PassRuntimeConfig,
    session_account: [u8; 32],
    filter: &DeviceFilter,
    requested_duration: Option<u32>,
) -> Result<PreparedCall> {
    if matches!(filter, DeviceFilter::Admin) {
        return Err(Error::OperationFailed(
            "Admin sessions are not permitted".into(),
        ));
    }
    // Without a filter argument pallet-pass grants an Admin session key, so
    // never fall back to a filterless call.
    let Some(filter_field) = ["filter", "policy"]
        .into_iter()
        .find(|field| config.add_session_key.has_field(field))
    else {
        return Err(Error::Mapping(format!(
            "{}::{} takes no session filter; refusing to create an unrestricted session",
            config.pallet, config.add_session_key.name
        )));
    };
    let duration = session_duration(config, requested_duration)?;
    let fields = vec![
        (
            "session",
            DynValue::obj(&[("Id", DynValue::from(session_account))]),
        ),
        // A bare value for an `Option` field is encoded as `Some(value)`.
        ("duration", DynValue::from(duration)),
        (filter_field, filter.runtime_value()),
    ];
    sube::extrinsic::prepare_call(
        metadata,
        &format!("{}/{}", config.pallet, config.add_session_key.name),
        &body(fields),
    )
}

/// Prepare the removal of the session key `session_key` before its time.
///
/// Only Root may dispatch it: through governance, or on a fork. An account
/// cannot end its own session with it.
pub fn prepare_remove_session_key(
    metadata: &Metadata,
    config: &PassRuntimeConfig,
    session_key: [u8; 32],
) -> Result<PreparedCall> {
    sube::extrinsic::prepare_call(
        metadata,
        &format!("{}/remove_session_key", config.pallet),
        &body(vec![("session_key", DynValue::from(session_key))]),
    )
}

/// The name of the scheduler task that removes `session_key` when its
/// session ends: pallet-pass schedules it when the key is added. Whoever
/// may cancel a named task (Root) keeps the session alive by cancelling it.
pub fn removal_task_name(session_key: [u8; 32]) -> [u8; 32] {
    Blake2b256::digest(("remove_session_key", session_key).encode()).into()
}

pub const FORGET_SESSION_WARNING: &str = "The local session secret was deleted. pallet-pass currently leaves the on-chain session present until its scheduled expiry.";

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    struct MockSigner;

    impl sube::Signer for MockSigner {
        type Account = [u8; 32];
        type Signature = [u8; 64];

        async fn sign(&self, _: impl AsRef<[u8]>) -> Result<Self::Signature> {
            Ok([9; 64])
        }

        fn account(&self) -> Self::Account {
            [3; 32]
        }
    }

    fn call_filter() -> DeviceFilter {
        DeviceFilter::Calls(vec![crate::CallIndex { pallet: 5, call: 2 }])
    }

    fn context() -> ChainContext {
        ChainContext {
            spec_version: 1,
            tx_version: 1,
            genesis_hash: [1; 32],
            account_nonce: 0,
            checkpoint_number: 0,
            checkpoint_hash: [1; 32],
            mortality: sube::Mortality::Immortal,
            tip: 0,
        }
    }

    fn kreivo() -> (Metadata, PassRuntimeConfig) {
        let metadata =
            Metadata::from_bytes(include_bytes!("../../sube/tests/fixtures/kreivo.scale")).unwrap();
        let config = PassRuntimeConfig::discover(&metadata).unwrap();
        (metadata, config)
    }

    #[test]
    fn a_session_key_is_removed_by_the_pallets_call() {
        let (metadata, config) = kreivo();
        let call = prepare_remove_session_key(&metadata, &config, [5; 32]).unwrap();
        // Pass (6) / remove_session_key (4)
        let mut expected = vec![6, 4];
        expected.extend([5; 32]);
        assert_eq!(call.bytes, expected);
    }

    #[test]
    fn the_removal_task_is_named_as_pallet_pass_names_it() {
        // blake2_256 of the SCALE encoding of ("remove_session_key", key):
        // the text after its compact length, then the key.
        let key: [u8; 32] = core::array::from_fn(|index| index as u8);
        assert_eq!(
            hex::encode(removal_task_name(key)),
            "0bf2055f6e6cb9362dddc38f20fd1bcfb777dc6d7ca0e26ec0ff53e56d294b59"
        );
    }

    #[test]
    fn admin_sessions_are_rejected() {
        let (metadata, config) = kreivo();
        let error =
            prepare_add_session_key(&metadata, &config, [1; 32], &DeviceFilter::Admin, None)
                .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Admin sessions are not permitted"),
            "{error}"
        );
    }

    #[test]
    fn admin_session_authorizers_are_refused() {
        // A hand-edited stored policy must not yield an allow-all signer.
        let error = SessionAuthorizer::new(Account([2; 32]), MockSigner, DeviceFilter::Admin)
            .err()
            .expect("an Admin session authorizer");
        assert!(
            error
                .to_string()
                .contains("Admin sessions are not permitted"),
            "{error}"
        );
    }

    #[test]
    fn session_authorizer_refuses_calls_outside_its_filter() {
        let (metadata, _) = kreivo();
        let authorizer =
            SessionAuthorizer::new(Account([2; 32]), MockSigner, call_filter()).unwrap();
        let error = futures_lite::future::block_on(authorizer.assemble(
            &[5, 3, 9],
            &metadata.extrinsic,
            &metadata.registry,
            &context(),
            &[],
        ))
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("outside the local session policy"),
            "{error}"
        );
    }

    #[test]
    fn session_signer_and_nonce_identities_are_distinct() {
        let (metadata, _) = kreivo();
        let authorizer =
            SessionAuthorizer::new(Account([2; 32]), MockSigner, call_filter()).unwrap();
        assert_eq!(authorizer.nonce_account(), [2; 32]);
        let assembled = futures_lite::future::block_on(authorizer.assemble(
            &[5, 2, 9],
            &metadata.extrinsic,
            &metadata.registry,
            &context(),
            &[],
        ))
        .unwrap();
        assert_eq!(assembled.signing_account, vec![3; 32]);
        assert_eq!(assembled.scheme, "Sr25519");
    }

    #[test]
    fn session_call_without_a_filter_argument_is_refused() {
        // Runtimes without `add_session_key_with_filter` only offer the
        // filterless call, which would grant an Admin session.
        let (metadata, mut config) = kreivo();
        config
            .add_session_key
            .fields
            .retain(|field| field != "filter");
        let filter = DeviceFilter::Pallets(vec![10]);
        let error =
            prepare_add_session_key(&metadata, &config, [1; 32], &filter, None).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("refusing to create an unrestricted session"),
            "{error}"
        );
    }
}
