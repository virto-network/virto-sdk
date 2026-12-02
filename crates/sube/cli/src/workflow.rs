use anyhow::Result;

#[cfg(feature = "pass")]
use crate::profiles;

#[cfg(feature = "wallet")]
pub fn import_wallet_profile(
    profile_path: &std::path::Path,
    genesis_hash: sube::BlockHash,
    name: String,
    mnemonic: &str,
) -> Result<crate::profiles::Profiles> {
    use libwallet::MutableKeyStore;

    let mnemonic: libwallet::Mnemonic = mnemonic
        .parse()
        .map_err(|_| anyhow::anyhow!("mnemonic is invalid"))?;
    // The account wallets show for the mnemonic.
    let key = crate::profiles::WalletKey::Root;
    let (_, account) = crate::signers::wallet_key(mnemonic.entropy(), key)?;

    let mut profiles = crate::profiles::Profiles::load(profile_path)?;
    if profiles.find(&name).is_some() {
        anyhow::bail!("profile {name:?} already exists");
    }
    let profile = crate::profiles::WalletProfile::new(name, genesis_hash, key, account);
    // The entry is new, so rolling it back can't remove another wallet's.
    let mut keys = libwallet::vault::OSKeyring::<()>::new(&profile.secure_entry(), None);
    keys.update(mnemonic.phrase())?;
    profiles.upsert(crate::profiles::Profile::Wallet(profile));
    if let Err(error) = profiles.save(profile_path) {
        let _ = keys.delete();
        return Err(error);
    }
    Ok(profiles)
}

#[cfg(feature = "wallet")]
pub async fn activate_existing_profile(
    chain: &mut sube::Sube,
    profile_path: &std::path::Path,
    genesis_hash: sube::BlockHash,
    name: &str,
) -> Result<crate::profiles::Profiles> {
    let mut profiles = crate::profiles::Profiles::load(profile_path)?;
    let selected = profiles
        .find(name)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("profile {name:?} not found"))?;
    if selected.genesis_hash() != genesis_hash {
        anyhow::bail!("profile genesis hash does not match the connected chain");
    }
    match selected {
        crate::profiles::Profile::Wallet(profile) => {
            let _ = crate::signers::wallet_signer(&profile).await?;
        }
        #[cfg(feature = "pass")]
        crate::profiles::Profile::Pass(profile) => match &profile.session {
            // Without a session, the device signs each call.
            None => {
                if !device_registered(chain, profile.pass_account, profile.device_id).await? {
                    anyhow::bail!("the pass profile's device is not registered on chain");
                }
            }
            Some(session) => {
                use sube::Backend;

                let checkpoint = chain.backend().block_info(None).await?;
                if session.expires_at <= checkpoint.number {
                    anyhow::bail!("pass session expired; register or update it before activation");
                }
                let policy = parse_session_policy(chain.metadata(), &session.policy)?;
                if !on_chain_session_matches(chain, &profile, session, &policy).await {
                    anyhow::bail!(
                        "local pass session does not exactly match on-chain storage; register or update it before activation"
                    );
                }
                let _ =
                    crate::signers::load_session_signer(&profile.session_entry(), session.account)
                        .await?;
            }
        },
    }
    profiles.activate(name, genesis_hash)?;
    profiles.save(profile_path)?;
    Ok(profiles)
}

/// Parse a session policy. Sessions are always scoped, so `admin` is refused
/// here, before anything is prompted or signed.
#[cfg(feature = "pass")]
pub fn parse_session_policy(metadata: &sube::Metadata, text: &str) -> Result<pass::DeviceFilter> {
    match pass::DeviceFilter::parse(metadata, text)? {
        pass::DeviceFilter::Admin => {
            anyhow::bail!("Admin sessions are not permitted; use calls:... or pallets:...")
        }
        policy => Ok(policy),
    }
}

#[cfg(feature = "pass")]
pub enum SessionPreparation {
    Reused(crate::profiles::Profiles),
    Review(Box<Staged>),
}

/// The local change a staged transaction makes once it finalizes, applied
/// to the named profile as stored at that time.
#[cfg(feature = "pass")]
pub enum PendingEffect {
    /// Record `session` and connect the profile; `new_seed` is the session
    /// key to store when it is not stored yet.
    Session {
        profile: String,
        session: crate::profiles::SessionProfile,
        new_seed: Option<zeroize::Zeroizing<[u8; 32]>>,
    },
    /// The new pass profile.
    Enrollment(Box<crate::profiles::PassProfile>),
    DeviceAddition {
        profile: String,
        device: crate::profiles::DeviceRecord,
    },
    DeviceRemoval {
        profile: String,
        device_id: [u8; 32],
    },
}

/// Without pass support no transaction changes local state.
#[cfg(not(feature = "pass"))]
pub enum PendingEffect {}

#[cfg(feature = "pass")]
impl PendingEffect {
    pub fn finalized_message(&self) -> &'static str {
        match self {
            Self::Session { .. } => "Finalized session persisted and profile connected.",
            Self::Enrollment { .. } => "Finalized enrollment persisted as a pass profile.",
            Self::DeviceAddition { .. } => "Finalized device addition persisted.",
            Self::DeviceRemoval { .. } => "Finalized device removal persisted.",
        }
    }
}

#[cfg(feature = "pass")]
pub struct EnrollmentRequest {
    pub name: String,
    /// Exact 32-byte hex; `None` derives it from `name` with [`user_id_for`].
    pub user_id: Option<String>,
    /// Wallet profile paying for registration; `None` uses the active
    /// wallet profile, or the only one on this chain.
    pub registrar: Option<String>,
    pub device: crate::profiles::DeviceProviderProfile,
}

#[cfg(feature = "pass")]
pub struct DeviceAdditionRequest {
    pub profile: String,
    pub device: crate::profiles::DeviceProviderProfile,
    pub filter: String,
    pub admin_confirmed: bool,
}

#[cfg(feature = "pass")]
pub struct DeviceRemovalRequest {
    pub profile: String,
    pub device_id: [u8; 32],
}

#[cfg(feature = "pass")]
pub async fn prepare_enrollment(
    chain: &mut sube::Sube,
    chain_url: &str,
    profile_path: &std::path::Path,
    genesis_hash: sube::BlockHash,
    request: EnrollmentRequest,
) -> Result<Staged> {
    use sube::Backend;

    let profiles = crate::profiles::Profiles::load(profile_path)?;
    let config = pass::PassRuntimeConfig::discover(chain.metadata())?;
    let checkpoint = chain.backend().block_info(None).await?;
    let context = u32::try_from(checkpoint.number)
        .map_err(|_| anyhow::anyhow!("pass context exceeds u32"))?;
    let user_id = match request.user_id.as_deref().map(str::trim) {
        None | Some("") => user_id_for(&request.name),
        Some(exact) => {
            pass::HashedUserId::from_exact(&hex::decode(exact.trim_start_matches("0x"))?)?
        }
    };
    if profiles.find(&request.name).is_some() {
        anyhow::bail!("profile {:?} already exists", request.name);
    }
    let pass_account = config.derive_account(user_id);
    if account_exists(chain, pass_account.0).await? {
        anyhow::bail!(
            "pass account 0x{} for this user ID already exists on chain; choose another \
             profile name or an explicit user ID",
            hex::encode(pass_account.0)
        );
    }
    let registrar_name = match request.registrar {
        Some(name) => name,
        None => default_registrar(&profiles, genesis_hash)?,
    };
    let registrar_profile = wallet_profile(&profiles, &registrar_name, genesis_hash)?.clone();
    // Checks the runtime accepts the device before prompting it.
    let device = crate::device::Device::open(&profiles, genesis_hash, &request.device).await?;
    let draft = pass::workflow::prepare_enrollment(
        chain.metadata(),
        &config,
        user_id,
        context,
        checkpoint.hash,
        &device,
    )
    .await?;
    let registrar = crate::signers::wallet_signer(&registrar_profile).await?;
    let prepared = prepare_transaction(
        chain,
        chain_url,
        &draft.call,
        &registrar_name,
        &registrar,
        sube::TransactionOptions::default(),
    )
    .await?;
    Ok(Staged {
        prepared,
        notes: vec![
            format!("User ID: 0x{}", hex::encode(user_id.0)),
            format!("Paid by: {registrar_name}"),
            format!(
                "Predicted pass account: 0x{}",
                hex::encode(draft.predicted_account.0)
            ),
            "The pass account starts without funds: transfer some to it before it \
             sends calls, unless a community pays its fees."
                .into(),
        ],
        effect: Some(PendingEffect::Enrollment(Box::new(
            crate::profiles::PassProfile {
                name: request.name,
                genesis_hash,
                pass_account: draft.predicted_account.0,
                user_id: user_id.0,
                device_id: draft.attestation.device_id.0,
                device: device.stored_profile()?,
                additional_devices: Vec::new(),
                session: None,
            },
        ))),
    })
}

#[cfg(feature = "pass")]
pub async fn prepare_device_addition(
    chain: &mut sube::Sube,
    chain_url: &str,
    profile_path: &std::path::Path,
    genesis_hash: sube::BlockHash,
    request: DeviceAdditionRequest,
) -> Result<Staged> {
    use pass::DeviceAuthenticator;
    use sube::Backend;

    let profiles = crate::profiles::Profiles::load(profile_path)?;
    let profile = pass_profile(&profiles, &request.profile, genesis_hash)?.clone();
    let config = pass::PassRuntimeConfig::discover(chain.metadata())?;
    let checkpoint = chain.backend().block_info(None).await?;
    let context = u32::try_from(checkpoint.number)
        .map_err(|_| anyhow::anyhow!("pass context exceeds u32"))?;
    let filter = pass::DeviceFilter::parse(chain.metadata(), &request.filter)?;
    let device = crate::device::Device::open(&profiles, genesis_hash, &request.device).await?;
    let variant = device.variant();
    if !config.supports_attestation(variant) {
        anyhow::bail!("runtime does not advertise {variant} device registration");
    }
    let attestation_request = pass::workflow::ChallengeRequest::enrollment(
        pass::HashedUserId(profile.user_id),
        pass::Account(profile.pass_account),
        config.authority_id,
        context,
        &checkpoint.hash,
    );
    let attestation = device.attest(&attestation_request).await?;
    let call = pass::workflow::prepare_add_device(
        chain.metadata(),
        &config,
        &attestation,
        &filter,
        request.admin_confirmed,
    )?;
    let prepared = prepare_profile_device_transaction(
        chain,
        chain_url,
        &profiles,
        &profile,
        &config,
        context,
        checkpoint.hash,
        &call,
    )
    .await?;
    Ok(Staged {
        prepared,
        notes: vec![format!(
            "New device ID: 0x{}",
            hex::encode(attestation.device_id.0)
        )],
        effect: Some(PendingEffect::DeviceAddition {
            profile: profile.name,
            device: crate::profiles::DeviceRecord {
                device_id: attestation.device_id.0,
                device: device.stored_profile()?,
            },
        }),
    })
}

#[cfg(feature = "pass")]
pub async fn prepare_device_removal(
    chain: &mut sube::Sube,
    chain_url: &str,
    profile_path: &std::path::Path,
    genesis_hash: sube::BlockHash,
    request: DeviceRemovalRequest,
) -> Result<Staged> {
    use sube::Backend;

    let profiles = crate::profiles::Profiles::load(profile_path)?;
    let profile = pass_profile(&profiles, &request.profile, genesis_hash)?.clone();
    let known = profile.device_id == request.device_id
        || profile
            .additional_devices
            .iter()
            .any(|device| device.device_id == request.device_id);
    if !known {
        anyhow::bail!("selected device is not recorded in the local pass profile");
    }
    let config = pass::PassRuntimeConfig::discover(chain.metadata())?;
    let checkpoint = chain.backend().block_info(None).await?;
    let context = u32::try_from(checkpoint.number)
        .map_err(|_| anyhow::anyhow!("pass context exceeds u32"))?;
    let call = pass::workflow::prepare_remove_device(
        chain.metadata(),
        &config,
        pass::DeviceId(request.device_id),
    )?;
    let prepared = prepare_profile_device_transaction(
        chain,
        chain_url,
        &profiles,
        &profile,
        &config,
        context,
        checkpoint.hash,
        &call,
    )
    .await?;
    let notes = if request.device_id == profile.device_id {
        vec![
            "Warning: this removes the primary device; the first additional device, if any, becomes primary. Without one the profile becomes unusable.".into(),
        ]
    } else {
        Vec::new()
    };
    Ok(Staged {
        prepared,
        notes,
        effect: Some(PendingEffect::DeviceRemoval {
            profile: profile.name,
            device_id: request.device_id,
        }),
    })
}

#[cfg(feature = "pass")]
pub async fn prepare_pass_session(
    chain: &mut sube::Sube,
    chain_url: &str,
    profile_path: &std::path::Path,
    genesis_hash: sube::BlockHash,
    name: &str,
    policy_text: &str,
    requested_duration: Option<u32>,
) -> Result<SessionPreparation> {
    use sube::{Backend, Signer};

    let mut profiles = crate::profiles::Profiles::load(profile_path)?;
    let profile = match profiles.find(name).cloned() {
        Some(crate::profiles::Profile::Pass(profile)) => profile,
        _ => anyhow::bail!("pass profile {name:?} not found"),
    };
    if profile.genesis_hash != genesis_hash {
        anyhow::bail!("profile genesis hash does not match the connected chain");
    }
    let policy = parse_session_policy(chain.metadata(), policy_text)?;
    let config = pass::PassRuntimeConfig::discover(chain.metadata())?;
    let duration = pass::session::session_duration(&config, requested_duration)?;
    let checkpoint = chain.backend().block_info(None).await?;

    if let Some(session) = &profile.session
        && reusable_session(
            chain.metadata(),
            session,
            &policy,
            requested_duration,
            checkpoint.number,
        )
        && on_chain_session_matches(chain, &profile, session, &policy).await
        && crate::signers::load_session_signer(&profile.session_entry(), session.account)
            .await
            .is_ok()
    {
        profiles.activate(name, genesis_hash)?;
        profiles.save(profile_path)?;
        return Ok(SessionPreparation::Reused(profiles));
    }

    let existing_account = profile.session.as_ref().map(|session| session.account);
    let mut notes = Vec::new();
    let (session_signer, new_seed) = if let Some(expected) = existing_account {
        match crate::signers::load_session_signer(&profile.session_entry(), expected).await {
            Ok(signer) => (signer, None),
            Err(error) => {
                notes.push(format!(
                    "Stored session key is unavailable or invalid ({error}); registering a replacement"
                ));
                let (signer, seed) = crate::signers::generate_session_signer().await?;
                (signer, Some(zeroize::Zeroizing::new(seed)))
            }
        }
    } else {
        let (signer, seed) = crate::signers::generate_session_signer().await?;
        (signer, Some(zeroize::Zeroizing::new(seed)))
    };
    let session_account = session_signer.account();
    let call = pass::session::prepare_add_session_key(
        chain.metadata(),
        &config,
        session_account,
        &policy,
        Some(duration),
    )?;
    let context = u32::try_from(checkpoint.number)
        .map_err(|_| anyhow::anyhow!("pass context exceeds u32"))?;
    let prepared = prepare_profile_device_transaction(
        chain,
        chain_url,
        &profiles,
        &profile,
        &config,
        context,
        checkpoint.hash,
        &call,
    )
    .await?;
    let effect = PendingEffect::Session {
        profile: profile.name,
        session: crate::profiles::SessionProfile {
            account: session_account,
            policy: policy_text.into(),
            expires_at: checkpoint.number.saturating_add(u64::from(duration)),
        },
        new_seed,
    };
    Ok(SessionPreparation::Review(Box::new(Staged {
        prepared,
        notes,
        effect: Some(effect),
    })))
}

/// Persist `effect` once its transaction finalized successfully. When the
/// transaction's events couldn't be read, its outcome is unknown and the
/// effect is looked up in chain state instead, so that e.g. a registered
/// session's new key isn't discarded.
#[cfg(feature = "pass")]
pub async fn persist_effect(
    chain: &mut sube::Sube,
    profile_path: &std::path::Path,
    receipt: &sube::TransactionReceipt,
    effect: PendingEffect,
) -> Result<crate::profiles::Profiles> {
    if receipt.finalized_block_hash.is_some()
        && matches!(receipt.dispatch_outcome, sube::DispatchOutcome::Unknown)
    {
        if effect_on_chain(chain, profile_path, &effect).await? {
            return apply_effect(profile_path, effect);
        }
        anyhow::bail!(
            "the operation's outcome is unknown ({}) and its effect isn't visible on chain; \
             local profile remains unchanged",
            receipt
                .events_error
                .as_deref()
                .unwrap_or("no dispatch event")
        );
    }
    apply_finalized_effect(profile_path, receipt, effect)
}

/// Whether chain state shows `effect`: the session key, or the device
/// added, enrolled or removed.
#[cfg(feature = "pass")]
async fn effect_on_chain(
    chain: &mut sube::Sube,
    profile_path: &std::path::Path,
    effect: &PendingEffect,
) -> Result<bool> {
    let profiles = crate::profiles::Profiles::load(profile_path)?;
    let pass_account = |name: &str| -> Result<[u8; 32]> {
        match profiles.find(name) {
            Some(crate::profiles::Profile::Pass(profile)) => Ok(profile.pass_account),
            _ => anyhow::bail!("pass profile {name:?} not found"),
        }
    };
    Ok(match effect {
        PendingEffect::Session {
            profile, session, ..
        } => {
            let Some(crate::profiles::Profile::Pass(profile)) = profiles.find(profile) else {
                anyhow::bail!("pass profile {profile:?} not found");
            };
            let policy = parse_session_policy(chain.metadata(), &session.policy)?;
            on_chain_session_matches(chain, profile, session, &policy).await
        }
        PendingEffect::Enrollment(profile) => {
            device_registered(chain, profile.pass_account, profile.device_id).await?
        }
        PendingEffect::DeviceAddition { profile, device } => {
            device_registered(chain, pass_account(profile)?, device.device_id).await?
        }
        PendingEffect::DeviceRemoval { profile, device_id } => {
            !device_registered(chain, pass_account(profile)?, *device_id).await?
        }
    })
}

/// Whether `Pass::Devices(pass_account, device_id)` exists.
/// Wallet profiles on this chain that can pay for enrollment, the active
/// profile first.
#[cfg(feature = "pass")]
pub fn registrar_candidates(
    store: &profiles::Profiles,
    genesis_hash: sube::BlockHash,
) -> Vec<String> {
    let mut names: Vec<String> = store
        .profiles
        .iter()
        .filter_map(|profile| match profile {
            profiles::Profile::Wallet(wallet) if wallet.genesis_hash == genesis_hash => {
                Some(wallet.name.clone())
            }
            _ => None,
        })
        .collect();
    if let Some(active) = names
        .iter()
        .position(|name| Some(name) == store.active.as_ref())
    {
        names[..=active].rotate_right(1);
    }
    names
}

/// The active wallet profile if it is on this chain, else the only one.
#[cfg(feature = "pass")]
fn default_registrar(store: &profiles::Profiles, genesis_hash: sube::BlockHash) -> Result<String> {
    let candidates = registrar_candidates(store, genesis_hash);
    match candidates.first() {
        Some(first) if candidates.len() == 1 || store.active.as_ref() == Some(first) => {
            Ok(first.clone())
        }
        Some(_) => anyhow::bail!(
            "several wallet profiles could pay for enrollment ({}); choose one with --registrar",
            candidates.join(", ")
        ),
        None => anyhow::bail!("no wallet profile on this chain can pay for enrollment"),
    }
}

/// The hashed user ID for a user name: SHA-256 of its UTF-8 bytes, as the
/// former JS server SDK derived it.
#[cfg(feature = "pass")]
pub fn user_id_for(name: &str) -> pass::HashedUserId {
    use sha2::Digest;
    pass::HashedUserId(sha2::Sha256::digest(name.as_bytes()).into())
}

/// Whether `account` already exists on chain, so registering it would fail.
#[cfg(feature = "pass")]
async fn account_exists(chain: &mut sube::Sube, account: [u8; 32]) -> Result<bool> {
    let path = format!("System/Account/0x{}", hex::encode(account));
    let sube::Response::Value(entry, meta) = chain.query(&path).await? else {
        return Ok(false);
    };
    let info = sube::Value::new(&entry.data, entry.ty, &meta.registry);
    // Registration creates the account, which System does only while it has
    // no providers and no sufficients.
    let refs = |field| {
        info.field(field)
            .and_then(|count| count.as_u32())
            .ok_or_else(|| anyhow::anyhow!("System.Account has no {field}"))
    };
    let total = refs("providers")? + refs("sufficients")?;
    Ok(total > 0)
}

#[cfg(feature = "pass")]
pub async fn device_registered(
    chain: &mut sube::Sube,
    pass_account: [u8; 32],
    device_id: [u8; 32],
) -> Result<bool> {
    let path = format!(
        "Pass/Devices/0x{}/0x{}",
        hex::encode(pass_account),
        hex::encode(device_id)
    );
    match chain.query(&path).await? {
        sube::Response::Value(..) => Ok(true),
        sube::Response::None | sube::Response::Void => Ok(false),
        other => anyhow::bail!("unexpected Pass::Devices response: {other:?}"),
    }
}

#[cfg(feature = "pass")]
pub fn apply_finalized_effect(
    profile_path: &std::path::Path,
    receipt: &sube::TransactionReceipt,
    effect: PendingEffect,
) -> Result<crate::profiles::Profiles> {
    if receipt.finalized_block_hash.is_none() {
        anyhow::bail!("operation did not finalize; local profile remains unchanged");
    }
    match &receipt.dispatch_outcome {
        sube::DispatchOutcome::Success => apply_effect(profile_path, effect),
        sube::DispatchOutcome::Failed(error) => {
            anyhow::bail!("operation failed: {error}; local profile remains unchanged")
        }
        sube::DispatchOutcome::Unknown => anyhow::bail!(
            "the operation's outcome is unknown ({}); local profile remains unchanged",
            receipt
                .events_error
                .as_deref()
                .unwrap_or("no dispatch event")
        ),
    }
}

#[cfg(feature = "pass")]
fn apply_effect(
    profile_path: &std::path::Path,
    effect: PendingEffect,
) -> Result<crate::profiles::Profiles> {
    use libwallet::MutableKeyStore;

    let mut profiles = crate::profiles::Profiles::load(profile_path)?;
    match effect {
        PendingEffect::Session {
            profile: name,
            session,
            new_seed,
        } => {
            let profile = profiles.pass_mut(&name)?;
            profile.session = Some(session);
            let (genesis_hash, entry) = (profile.genesis_hash, profile.session_entry());
            profiles.activate(&name, genesis_hash)?;
            let mut keys = libwallet::vault::OSKeyring::<()>::new(&entry, None);
            if let Some(seed) = &new_seed {
                keys.upsert(seed.as_slice())?;
            }
            if let Err(error) = profiles.save(profile_path) {
                // Do not keep a key the profile does not refer to.
                if new_seed.is_some() {
                    let _ = keys.delete();
                }
                return Err(error);
            }
        }
        PendingEffect::Enrollment(profile) => {
            profiles.upsert(crate::profiles::Profile::Pass(*profile));
            profiles.save(profile_path)?;
        }
        PendingEffect::DeviceAddition { profile, device } => {
            let profile = profiles.pass_mut(&profile)?;
            profile
                .additional_devices
                .retain(|known| known.device_id != device.device_id);
            profile.additional_devices.push(device);
            profiles.save(profile_path)?;
        }
        PendingEffect::DeviceRemoval { profile, device_id } => {
            profiles.pass_mut(&profile)?.remove_device(device_id);
            profiles.save(profile_path)?;
        }
    }
    Ok(profiles)
}

/// Whether the stored session can stand in for the one requested, as far as
/// the local profile tells. An explicit duration always registers a new
/// session, since the stored one's remaining lifetime is unrelated to it.
#[cfg(feature = "pass")]
fn reusable_session(
    metadata: &sube::Metadata,
    session: &crate::profiles::SessionProfile,
    policy: &pass::DeviceFilter,
    requested_duration: Option<u32>,
    now: u64,
) -> bool {
    // The runtime stores the filter as sets, so compare it in that form. A
    // stored policy that no longer parses is simply not reused.
    let same_policy = parse_session_policy(metadata, &session.policy)
        .is_ok_and(|local| local.runtime_value() == policy.runtime_value());
    requested_duration.is_none() && same_policy && session.expires_at > now
}

#[cfg(feature = "pass")]
/// Delete the local session secret of `name`. `genesis_hash`, when known,
/// must match the profile's chain; forgetting needs no connection.
pub fn forget_pass_session(
    profile_path: &std::path::Path,
    genesis_hash: Option<sube::BlockHash>,
    name: &str,
) -> Result<crate::profiles::Profiles> {
    use libwallet::MutableKeyStore;

    let mut profiles = crate::profiles::Profiles::load(profile_path)?;
    let profile = profiles.pass_mut(name)?;
    if genesis_hash.is_some_and(|genesis_hash| genesis_hash != profile.genesis_hash) {
        anyhow::bail!("profile genesis hash does not match the connected chain");
    }
    let mut keys = libwallet::vault::OSKeyring::<()>::new(&profile.session_entry(), None);
    keys.delete()?;
    profile.session = None;
    profiles.save(profile_path)?;
    Ok(profiles)
}

/// Sign `call` as `profile` through its primary device.
#[cfg(feature = "pass")]
#[allow(clippy::too_many_arguments)]
pub async fn prepare_profile_device_transaction(
    chain: &mut sube::Sube,
    chain_url: &str,
    profiles: &crate::profiles::Profiles,
    profile: &crate::profiles::PassProfile,
    config: &pass::PassRuntimeConfig,
    context: u32,
    block_hash: sube::BlockHash,
    call: &sube::PreparedCall,
) -> Result<PreparedTransaction> {
    use pass::DeviceAuthenticator;

    let device =
        crate::device::Device::open(profiles, profile.genesis_hash, &profile.device).await?;
    let variant = device.variant();
    if !config.supports_credential(variant) {
        anyhow::bail!("runtime does not advertise {variant} authentication");
    }
    let authorizer = pass::PassAuthenticator::new(
        &device,
        pass::Account(profile.pass_account),
        pass::DeviceId(profile.device_id),
        pass::HashedUserId(profile.user_id),
        config.authority_id,
        context,
        block_hash,
    );
    prepare_transaction(
        chain,
        chain_url,
        call,
        &profile.name,
        &authorizer,
        sube::TransactionOptions::default(),
    )
    .await
}

/// A signed transaction to review, with the notes shown above it and the
/// local change to apply once it finalizes.
pub struct Staged {
    pub prepared: PreparedTransaction,
    pub notes: Vec<String>,
    pub effect: Option<PendingEffect>,
}

impl Staged {
    pub fn review_text(&self) -> String {
        let mut text = String::new();
        for note in &self.notes {
            text.push_str(note);
            text.push('\n');
        }
        if !self.notes.is_empty() {
            text.push('\n');
        }
        text.push_str(&self.prepared.review_text());
        text
    }
}

/// Sign `call` with the active profile: a wallet directly, or a pass
/// profile through its local session. `None` when no profile is active.
#[cfg(feature = "wallet")]
pub async fn prepare_with_active_profile(
    chain: &mut sube::Sube,
    chain_url: &str,
    profile_path: &std::path::Path,
    call: &sube::PreparedCall,
) -> Result<Option<PreparedTransaction>> {
    let profiles = crate::profiles::Profiles::load(profile_path)?;
    let Some(profile) = profiles.active() else {
        return Ok(None);
    };
    if profile.genesis_hash() != chain_genesis(chain).await? {
        anyhow::bail!("active profile genesis hash does not match the connected chain");
    }
    let options = sube::TransactionOptions::default();
    let prepared = match profile {
        crate::profiles::Profile::Wallet(profile) => {
            let signer = crate::signers::wallet_signer(profile).await?;
            prepare_transaction(chain, chain_url, call, &profile.name, &signer, options).await?
        }
        #[cfg(feature = "pass")]
        crate::profiles::Profile::Pass(profile) => match &profile.session {
            Some(session) => {
                let policy = parse_session_policy(chain.metadata(), &session.policy)?;
                let signer =
                    crate::signers::load_session_signer(&profile.session_entry(), session.account)
                        .await?;
                let authorizer = pass::SessionAuthorizer::new(
                    pass::Account(profile.pass_account),
                    signer,
                    policy,
                )?;
                prepare_transaction(chain, chain_url, call, &profile.name, &authorizer, options)
                    .await?
            }
            // Without a session, the device authenticates the call itself.
            None => {
                use sube::Backend;
                let config = pass::PassRuntimeConfig::discover(chain.metadata())?;
                let checkpoint = chain.backend().block_info(None).await?;
                let context = u32::try_from(checkpoint.number)
                    .map_err(|_| anyhow::anyhow!("pass context exceeds u32"))?;
                prepare_profile_device_transaction(
                    chain,
                    chain_url,
                    &profiles,
                    profile,
                    &config,
                    context,
                    checkpoint.hash,
                    call,
                )
                .await?
            }
        },
    };
    Ok(Some(prepared))
}

/// One signed transaction together with the non-mutating diagnostics shown
/// before submission.
pub struct PreparedTransaction {
    pub transaction: sube::EncodedExtrinsic,
    pub report: sube::TransactionReport,
    pub authorizer: String,
    pub chain_url: String,
}

impl PreparedTransaction {
    pub fn artifact(&self) -> serde_json::Value {
        transaction_artifact(
            &self.chain_url,
            &self.authorizer,
            &self.transaction,
            &self.report,
        )
    }

    pub fn review_text(&self) -> String {
        review_text(
            &self.chain_url,
            &self.authorizer,
            &self.transaction,
            &self.report,
        )
    }

    /// Fails, without submitting, when the chain's validation rejected the
    /// reviewed transaction.
    pub fn ensure_not_rejected(&self) -> Result<()> {
        let Some(sube::TransactionValidity::Invalid(reason)) = &self.report.validity else {
            return Ok(());
        };
        let hint = if reason.starts_with("Invalid::Payment") {
            "; the signing account can't pay the fee, so fund it first"
        } else {
            ""
        };
        anyhow::bail!("the chain rejects this transaction: {reason}{hint}; nothing was submitted")
    }
}

pub async fn prepare_transaction(
    chain: &mut sube::Sube,
    chain_url: &str,
    call: &sube::PreparedCall,
    authorizer_name: &str,
    authorizer: &(impl sube::ExtrinsicAssembler + ?Sized),
    options: sube::TransactionOptions,
) -> Result<PreparedTransaction> {
    let transaction = chain.build_transaction(call, authorizer, options).await?;
    // A known-invalid transaction is still reviewed; `submit_transaction`
    // refuses to send it.
    let report = chain.inspect_transaction(&transaction).await?;
    Ok(PreparedTransaction {
        transaction,
        report,
        authorizer: authorizer_name.into(),
        chain_url: chain_url.into(),
    })
}

pub async fn submit_transaction(
    chain: &mut sube::Sube,
    prepared: &PreparedTransaction,
    wait_for: sube::WaitFor,
) -> Result<sube::TransactionReceipt> {
    prepared.ensure_not_rejected()?;
    chain
        .submit_transaction(&prepared.transaction, wait_for)
        .await
        .map_err(Into::into)
}

pub fn transaction_artifact(
    chain_url: &str,
    authorizer: &str,
    extrinsic: &sube::EncodedExtrinsic,
    report: &sube::TransactionReport,
) -> serde_json::Value {
    serde_json::json!({
        "version": 1,
        "chain": chain_url,
        "genesisHash": format!("0x{}", hex::encode(extrinsic.genesis_hash)),
        "specVersion": extrinsic.spec_version,
        "transactionVersion": extrinsic.transaction_version,
        "checkpoint": {
            "number": extrinsic.checkpoint_number,
            "hash": format!("0x{}", hex::encode(extrinsic.checkpoint_hash)),
            "expiresAt": extrinsic.expires_at,
        },
        "authorizer": authorizer,
        "signingAccount": format!("0x{}", hex::encode(&extrinsic.authorization.signing_account)),
        "nonceAccount": format!("0x{}", hex::encode(&extrinsic.authorization.nonce_account)),
        "signatureScheme": extrinsic.authorization.scheme,
        "nonce": extrinsic.nonce,
        "call": {
            "pallet": extrinsic.call.pallet,
            "name": extrinsic.call.call,
            "hex": extrinsic.call.hex(),
        },
        "extensions": extrinsic.extensions.iter().map(|extension| serde_json::json!({
            "identifier": extension.identifier,
            "extraHex": extension.extra_hex(),
            "additionalSignedHex": extension.additional_signed_hex(),
        })).collect::<Vec<_>>(),
        "extrinsicHex": extrinsic.hex(),
        "fee": report.partial_fee.map(|fee| fee.to_string()),
        "weight": report.weight.as_ref().map(|weight| serde_json::json!({
            "refTime": weight.ref_time,
            "proofSize": weight.proof_size,
        })),
        "validity": report.validity.as_ref().map(|validity| format!("{validity:?}")),
        "warnings": report.warnings,
        "submitted": false,
    })
}

pub fn review_text(
    chain_url: &str,
    authorizer: &str,
    extrinsic: &sube::EncodedExtrinsic,
    report: &sube::TransactionReport,
) -> String {
    use std::fmt::Write;

    let mut output = String::new();
    let _ = writeln!(output, "Chain: {chain_url}");
    let _ = writeln!(output, "Genesis: 0x{}", hex::encode(extrinsic.genesis_hash));
    let _ = writeln!(output, "Authorizer: {authorizer}");
    let _ = writeln!(
        output,
        "Signing account: 0x{}",
        hex::encode(&extrinsic.authorization.signing_account)
    );
    let _ = writeln!(
        output,
        "Nonce account: 0x{} (nonce {})",
        hex::encode(&extrinsic.authorization.nonce_account),
        extrinsic.nonce
    );
    let _ = writeln!(
        output,
        "Call: {}::{}",
        extrinsic.call.pallet, extrinsic.call.call
    );
    let _ = writeln!(
        output,
        "Checkpoint: #{} 0x{}",
        extrinsic.checkpoint_number,
        hex::encode(extrinsic.checkpoint_hash)
    );
    let _ = writeln!(output, "Expires: {:?}", extrinsic.expires_at);
    let _ = writeln!(output, "Fee: {:?}", report.partial_fee);
    let _ = writeln!(output, "Weight: {:?}", report.weight);
    let _ = writeln!(output, "Validity: {:?}", report.validity);
    let _ = writeln!(output, "Extensions:");
    for extension in &extrinsic.extensions {
        let _ = writeln!(
            output,
            "  {} extra={} additional={}",
            extension.identifier,
            extension.extra_hex(),
            extension.additional_signed_hex()
        );
    }
    let _ = writeln!(output, "Call hex: {}", extrinsic.call.hex());
    let _ = writeln!(output, "Extrinsic hex: {}", extrinsic.hex());
    for warning in &report.warnings {
        let _ = writeln!(output, "Warning: {warning}");
    }
    output
}

pub fn receipt_json(receipt: &sube::TransactionReceipt) -> serde_json::Value {
    let hex_hash =
        |hash: &Option<sube::BlockHash>| hash.map(|hash| format!("0x{}", hex::encode(hash)));
    serde_json::json!({
        "bestBlockHash": hex_hash(&receipt.best_block_hash),
        "finalizedBlockHash": hex_hash(&receipt.finalized_block_hash),
        "extrinsicIndex": receipt.extrinsic_index,
        "dispatchOutcome": format!("{:?}", receipt.dispatch_outcome),
        "eventsError": receipt.events_error,
        "events": receipt.events.iter().map(|event| serde_json::json!({
            "pallet": event.pallet,
            "variant": event.variant,
            "decoded": event.decoded,
        })).collect::<Vec<_>>(),
    })
}

pub async fn chain_genesis(chain: &mut sube::Sube) -> Result<sube::BlockHash> {
    use sube::Backend;
    Ok(chain.backend().block_info(Some(0)).await?.hash)
}

#[cfg(feature = "pass")]
pub async fn on_chain_session_matches(
    chain: &mut sube::Sube,
    profile: &profiles::PassProfile,
    session: &profiles::SessionProfile,
    policy: &pass::DeviceFilter,
) -> bool {
    let Some(expected) = expected_session_value(chain.metadata(), policy) else {
        return false;
    };
    let path = format!("Pass/SessionKeys/0x{}", hex::encode(session.account));
    let Ok(sube::Response::Value(entry, _)) = chain.query(&path).await else {
        return false;
    };
    expected.matches(&entry.data, &profile.pass_account)
}

/// The expected `Pass::SessionKeys` value, which pallet-pass stores as
/// `(pass_account, expires_at, DeviceFilter)`.
#[cfg(feature = "pass")]
#[derive(Debug, PartialEq, Eq)]
pub struct ExpectedSessionValue {
    expiry_len: usize,
    filter: Vec<u8>,
}

#[cfg(feature = "pass")]
impl ExpectedSessionValue {
    /// Compares the owner and the SCALE-encoded filter exactly; the expiry
    /// is set by the runtime and only its width is checked.
    fn matches(&self, data: &[u8], pass_account: &[u8; 32]) -> bool {
        data.len() == 32 + self.expiry_len + self.filter.len()
            && data[..32] == pass_account[..]
            && data[32 + self.expiry_len..] == self.filter[..]
    }
}

/// Encode `filter` as the runtime's `DeviceFilter` stored in `SessionKeys`,
/// with the block-number width taken from metadata. `None` when the layout
/// is not the expected one.
#[cfg(feature = "pass")]
pub fn expected_session_value(
    metadata: &sube::Metadata,
    filter: &pass::DeviceFilter,
) -> Option<ExpectedSessionValue> {
    use sube::scales::TypeDef;
    let entry = metadata
        .pallet_by_name("Pass")?
        .storage
        .as_ref()?
        .entries
        .iter()
        .find(|entry| entry.name == "SessionKeys")?;
    let sube::metadata::StorageEntryType::Map { value, .. } = &entry.ty else {
        return None;
    };
    let registry = &metadata.registry;
    let Some(TypeDef::Tuple(fields)) = registry.resolve(*value) else {
        return None;
    };
    let expiry_len = match registry.resolve(*fields.get(1)?)? {
        TypeDef::U32 => 4,
        TypeDef::U64 => 8,
        _ => return None,
    };
    let filter =
        sube::scales::to_vec_with_info(&filter.runtime_value(), Some((registry, *fields.get(2)?)))
            .ok()?;
    Some(ExpectedSessionValue { expiry_len, filter })
}

#[cfg(feature = "pass")]
pub fn wallet_profile<'a>(
    store: &'a profiles::Profiles,
    name: &str,
    genesis_hash: sube::BlockHash,
) -> Result<&'a profiles::WalletProfile> {
    match store.find(name) {
        Some(profiles::Profile::Wallet(profile)) if profile.genesis_hash == genesis_hash => {
            Ok(profile)
        }
        Some(profiles::Profile::Wallet(_)) => {
            anyhow::bail!("wallet profile genesis hash does not match the connected chain")
        }
        _ => anyhow::bail!("wallet profile {name:?} not found"),
    }
}

#[cfg(feature = "pass")]
pub fn pass_profile<'a>(
    store: &'a profiles::Profiles,
    name: &str,
    genesis_hash: sube::BlockHash,
) -> Result<&'a profiles::PassProfile> {
    match store.find(name) {
        Some(profiles::Profile::Pass(profile)) if profile.genesis_hash == genesis_hash => {
            Ok(profile)
        }
        Some(profiles::Profile::Pass(_)) => {
            anyhow::bail!("pass profile genesis hash does not match the connected chain")
        }
        _ => anyhow::bail!("pass profile {name:?} not found"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_json_writes_block_hashes_as_lower_case_hex() {
        let receipt = sube::TransactionReceipt {
            best_block_hash: Some([0xab; 32]),
            extrinsic_index: Some(2),
            dispatch_outcome: sube::DispatchOutcome::Success,
            ..Default::default()
        };
        let expected = r#"{
            "bestBlockHash": "0xabababababababababababababababababababababababababababababababab",
            "finalizedBlockHash": null,
            "extrinsicIndex": 2,
            "dispatchOutcome": "Success",
            "eventsError": null,
            "events": []
        }"#;
        assert_eq!(
            receipt_json(&receipt),
            serde_json::from_str::<serde_json::Value>(expected).unwrap()
        );
        assert_eq!(
            receipt_json(&receipt)["bestBlockHash"].to_string(),
            r#""0xabababababababababababababababababababababababababababababababab""#
        );
    }

    #[cfg(feature = "pass")]
    #[test]
    fn user_ids_are_the_sha256_of_the_name() {
        assert_eq!(
            hex::encode(user_id_for("abc").0),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[cfg(feature = "pass")]
    #[test]
    fn registrars_are_chain_wallets_with_the_active_one_first() {
        let wallet = |name: &str, genesis| {
            profiles::Profile::Wallet(profiles::WalletProfile::new(
                name.into(),
                genesis,
                profiles::WalletKey::Root,
                [2; 32],
            ))
        };
        let mut store = profiles::Profiles {
            profiles: vec![
                wallet("alice", [1; 32]),
                wallet("other-chain", [9; 32]),
                wallet("bob", [1; 32]),
                wallet("carol", [1; 32]),
            ],
            ..Default::default()
        };
        assert_eq!(
            registrar_candidates(&store, [1; 32]),
            ["alice", "bob", "carol"]
        );
        store.active = Some("carol".into());
        assert_eq!(
            registrar_candidates(&store, [1; 32]),
            ["carol", "alice", "bob"]
        );
        store.active = Some("other-chain".into());
        assert_eq!(
            registrar_candidates(&store, [1; 32]),
            ["alice", "bob", "carol"]
        );
        assert!(registrar_candidates(&store, [3; 32]).is_empty());
        assert!(default_registrar(&store, [1; 32]).is_err(), "ambiguous");
        store.active = Some("bob".into());
        assert_eq!(default_registrar(&store, [1; 32]).unwrap(), "bob");
        assert_eq!(default_registrar(&store, [9; 32]).unwrap(), "other-chain");
    }

    #[cfg(feature = "pass")]
    fn finalized_receipt() -> sube::TransactionReceipt {
        sube::TransactionReceipt {
            finalized_block_hash: Some([1; 32]),
            dispatch_outcome: sube::DispatchOutcome::Success,
            ..Default::default()
        }
    }

    #[cfg(feature = "pass")]
    fn test_profile() -> crate::profiles::PassProfile {
        crate::profiles::PassProfile {
            name: "pass".into(),
            genesis_hash: [1; 32],
            pass_account: [2; 32],
            user_id: [3; 32],
            device_id: [4; 32],
            device: crate::profiles::DeviceProviderProfile::SubstrateKey {
                wallet: "primary".into(),
            },
            additional_devices: Vec::new(),
            session: None,
        }
    }

    #[cfg(feature = "pass")]
    fn test_profile_path(label: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("sube-{label}-{}-{unique}.json", std::process::id()))
    }

    #[test]
    fn artifact_contains_both_identities_extensions_and_no_secret_fields() {
        let extrinsic = sube::EncodedExtrinsic {
            bytes: vec![1, 2],
            call: sube::PreparedCall {
                pallet: "Balances".into(),
                call: "transfer".into(),
                bytes: vec![5, 0],
            },
            checkpoint_hash: [3; 32],
            checkpoint_number: 10,
            expires_at: Some(64),
            genesis_hash: [4; 32],
            spec_version: 5,
            transaction_version: 6,
            nonce: 7,
            authorization: sube::AuthorizationSummary {
                signing_account: vec![8; 32],
                nonce_account: vec![9; 32],
                scheme: Some("Sr25519".into()),
            },
            extensions: vec![sube::EncodedExtension {
                identifier: "CheckNonce".into(),
                extra: vec![0x1c],
                additional_signed: vec![],
            }],
        };
        let artifact = transaction_artifact(
            "wss://example.invalid",
            "alice",
            &extrinsic,
            &sube::TransactionReport::default(),
        );
        assert_eq!(artifact["extensions"][0]["identifier"], "CheckNonce");
        assert_eq!(
            artifact["signingAccount"],
            format!("0x{}", hex::encode([8; 32]))
        );
        assert_eq!(
            artifact["nonceAccount"],
            format!("0x{}", hex::encode([9; 32]))
        );
        let encoded = artifact.to_string();
        assert!(!encoded.contains("mnemonic"));
        assert!(!encoded.contains("secret"));
    }

    #[cfg(feature = "pass")]
    #[test]
    fn device_changes_persist_only_after_successful_finalization() {
        let path = test_profile_path("device-finalization");
        let profile = test_profile();
        let mut profiles = crate::profiles::Profiles::default();
        profiles.upsert(crate::profiles::Profile::Pass(profile.clone()));
        profiles.save(&path).unwrap();
        let device = crate::profiles::DeviceRecord {
            device_id: [5; 32],
            device: crate::profiles::DeviceProviderProfile::SubstrateKey {
                wallet: "additional".into(),
            },
        };

        let error = apply_finalized_effect(
            &path,
            &sube::TransactionReceipt::default(),
            PendingEffect::DeviceAddition {
                profile: "pass".into(),
                device: device.clone(),
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("remains unchanged"));
        let unchanged = crate::profiles::Profiles::load(&path).unwrap();
        let crate::profiles::Profile::Pass(unchanged) = unchanged.find("pass").unwrap() else {
            panic!("expected pass profile")
        };
        assert!(unchanged.additional_devices.is_empty());

        let changed = apply_finalized_effect(
            &path,
            &finalized_receipt(),
            PendingEffect::DeviceAddition {
                profile: "pass".into(),
                device: device.clone(),
            },
        )
        .unwrap();
        let crate::profiles::Profile::Pass(changed) = changed.find("pass").unwrap() else {
            panic!("expected pass profile")
        };
        assert_eq!(changed.additional_devices.len(), 1);
        assert!(
            changed
                .additional_devices
                .iter()
                .any(|device| device.device_id == [5; 32])
        );

        // Applying the same addition twice records the device once.
        let again = apply_finalized_effect(
            &path,
            &finalized_receipt(),
            PendingEffect::DeviceAddition {
                profile: "pass".into(),
                device,
            },
        )
        .unwrap();
        let crate::profiles::Profile::Pass(again) = again.find("pass").unwrap() else {
            panic!("expected pass profile")
        };
        assert_eq!(again.additional_devices.len(), 1);
        let _ = std::fs::remove_file(path);
    }

    /// An effect names its profile, so changes stored while the transaction
    /// was pending survive it.
    #[cfg(feature = "pass")]
    #[test]
    fn effects_apply_to_the_profile_as_stored_when_they_finalize() {
        let path = test_profile_path("effect-current");
        let record = |id, wallet: &str| crate::profiles::DeviceRecord {
            device_id: [id; 32],
            device: crate::profiles::DeviceProviderProfile::SubstrateKey {
                wallet: wallet.into(),
            },
        };
        let mut profile = test_profile();
        profile
            .additional_devices
            .push(record(6, "added-meanwhile"));
        let mut profiles = crate::profiles::Profiles::default();
        profiles.upsert(crate::profiles::Profile::Pass(profile));
        profiles.save(&path).unwrap();

        let changed = apply_finalized_effect(
            &path,
            &finalized_receipt(),
            PendingEffect::DeviceAddition {
                profile: "pass".into(),
                device: record(5, "additional"),
            },
        )
        .unwrap();
        let crate::profiles::Profile::Pass(changed) = changed.find("pass").unwrap() else {
            panic!("expected pass profile")
        };
        assert_eq!(
            changed.additional_devices,
            [record(6, "added-meanwhile"), record(5, "additional")]
        );
        let _ = std::fs::remove_file(path);
    }

    #[cfg(feature = "pass")]
    #[test]
    fn removing_primary_promotes_one_known_additional_device() {
        let path = test_profile_path("device-promotion");
        let mut profile = test_profile();
        profile
            .additional_devices
            .push(crate::profiles::DeviceRecord {
                device_id: [5; 32],
                device: crate::profiles::DeviceProviderProfile::SubstrateKey {
                    wallet: "replacement".into(),
                },
            });
        let mut profiles = crate::profiles::Profiles::default();
        profiles.upsert(crate::profiles::Profile::Pass(profile.clone()));
        profiles.save(&path).unwrap();
        let changed = apply_finalized_effect(
            &path,
            &finalized_receipt(),
            PendingEffect::DeviceRemoval {
                profile: "pass".into(),
                device_id: [4; 32],
            },
        )
        .unwrap();
        let crate::profiles::Profile::Pass(changed) = changed.find("pass").unwrap() else {
            panic!("expected pass profile")
        };
        assert_eq!(changed.device_id, [5; 32]);
        assert_eq!(
            changed.device,
            crate::profiles::DeviceProviderProfile::SubstrateKey {
                wallet: "replacement".into()
            }
        );
        assert!(changed.additional_devices.is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[cfg(feature = "pass")]
    #[test]
    fn session_policies_are_never_admin() {
        let metadata =
            sube::Metadata::from_bytes(include_bytes!("../../tests/fixtures/kreivo.scale"))
                .unwrap();
        for admin in ["admin", "ADMIN"] {
            let error = parse_session_policy(&metadata, admin).unwrap_err();
            assert!(error.to_string().contains("Admin sessions"), "{error}");
        }
        assert!(matches!(
            parse_session_policy(&metadata, "calls:System/remark").unwrap(),
            pass::DeviceFilter::Calls(_)
        ));
    }

    #[cfg(feature = "pass")]
    #[test]
    fn sessions_are_reused_only_without_an_explicit_duration() {
        let metadata =
            sube::Metadata::from_bytes(include_bytes!("../../tests/fixtures/kreivo.scale"))
                .unwrap();
        let session = crate::profiles::SessionProfile {
            account: [1; 32],
            policy: "calls:System/remark".into(),
            expires_at: 200,
        };
        let policy = parse_session_policy(&metadata, "calls:System/remark").unwrap();
        assert!(reusable_session(&metadata, &session, &policy, None, 100));
        assert!(!reusable_session(
            &metadata,
            &session,
            &policy,
            Some(1),
            100
        ));
        assert!(!reusable_session(&metadata, &session, &policy, None, 200));
        let other = parse_session_policy(&metadata, "pallets:System").unwrap();
        assert!(!reusable_session(&metadata, &session, &other, None, 100));
    }

    #[cfg(feature = "pass")]
    #[test]
    fn session_value_comparison_is_exact() {
        let expected = ExpectedSessionValue {
            expiry_len: 4,
            // Calls variant (index 2) with one (5, 12) pair.
            filter: vec![2, 1 << 2, 5, 12],
        };
        let owner = [9u8; 32];
        let mut stored = owner.to_vec();
        stored.extend(99u32.to_le_bytes());
        stored.extend([2, 1 << 2, 5, 12]);
        assert!(expected.matches(&stored, &owner));
        // Different owner, different filter, or trailing bytes never match.
        assert!(!expected.matches(&stored, &[8u8; 32]));
        let mut other_filter = stored.clone();
        *other_filter.last_mut().unwrap() = 1;
        assert!(!expected.matches(&other_filter, &owner));
        let mut longer = stored.clone();
        longer.push(0);
        assert!(!expected.matches(&longer, &owner));
    }

    /// Read-only live check of the `Pass::Devices` lookup used to confirm
    /// effects whose transaction events couldn't be read.
    #[cfg(feature = "pass")]
    #[test]
    #[ignore = "requires network access to a chain with pallet-pass (SUBE_E2E_URL, default kreivo)"]
    fn live_device_lookup_resolves() {
        smol::block_on(async {
            let url = std::env::var("SUBE_E2E_URL").unwrap_or_else(|_| "wss://kreivo.io".into());
            let mut chain = sube::Sube::connect(&url).await.expect("connects");
            assert!(
                !device_registered(&mut chain, [0xee; 32], [0xee; 32])
                    .await
                    .unwrap()
            );
            let sube::Response::ValueSet(entries, _) =
                chain.query("Pass/Devices").await.expect("lists devices")
            else {
                panic!("expected the Devices entries");
            };
            let (keys, _) = entries.first().expect("a registered device");
            let key =
                |index: usize| -> [u8; 32] { keys[index].data.as_slice().try_into().unwrap() };
            assert!(device_registered(&mut chain, key(0), key(1)).await.unwrap());
        })
    }

    /// Read-only live check of how the CLI expects the runtime to store a
    /// session: the `SessionKeys` value layout it reads from metadata, against
    /// hand-written bytes.
    #[cfg(feature = "pass")]
    #[test]
    #[ignore = "requires network access to a chain with pallet-pass (SUBE_E2E_URL, default kreivo)"]
    fn live_session_keys_layout_matches_the_runtime() {
        smol::block_on(async {
            let url = std::env::var("SUBE_E2E_URL").unwrap_or_else(|_| "wss://kreivo.io".into());
            let chain = sube::Sube::connect(&url).await.expect("connects");
            let calls = pass::DeviceFilter::Calls(vec![
                pass::CallIndex {
                    pallet: 10,
                    call: 3,
                },
                pass::CallIndex { pallet: 5, call: 0 },
            ]);
            let pallets = pass::DeviceFilter::Pallets(vec![31, 10, 31]);
            // (pass account, u32 expiry, DeviceFilter); the filter's sets
            // are stored sorted and deduplicated.
            for (filter, encoded) in [
                (calls, vec![0x02, 2 << 2, 5, 0, 10, 3]),
                (pallets, vec![0x01, 2 << 2, 10, 31]),
            ] {
                assert_eq!(
                    expected_session_value(chain.metadata(), &filter),
                    Some(ExpectedSessionValue {
                        expiry_len: 4,
                        filter: encoded,
                    }),
                    "{filter:?}"
                );
            }
        })
    }
}
