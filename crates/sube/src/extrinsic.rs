use alloc::rc::Rc;

use crate::BlockHash;
use crate::hasher::hash;
use crate::metadata::{self as meta, Hasher, SignedExtensionMeta, TypeId};
use crate::prelude::*;
use crate::{Backend, Error, Metadata, Response, Result};

use crate::value::DynValue;
use codec::{Compact, Encode};
use scales::Value;
use serde::Serialize;

/// Encode a call body into SCALE bytes given the call variant name and type.
///
/// Implemented for:
/// - Any `serde::Serialize` type (JSON values, structs, etc.) — wraps as `{"variant": body}`
/// - [`Text`] wrapper — parses from scales text format
pub trait EncodeCall {
    fn encode_call(
        &self,
        variant: &str,
        registry: &scales::Registry,
        calls_ty: TypeId,
    ) -> Result<Vec<u8>>;
}

/// Blanket impl for serde types — wraps body as `{"variant": body}` for scales serialization.
impl<T: Serialize> EncodeCall for T {
    fn encode_call(
        &self,
        variant: &str,
        registry: &scales::Registry,
        calls_ty: TypeId,
    ) -> Result<Vec<u8>> {
        // Wraps body as {"VariantName": body} for scales SCALE encoding.
        use alloc::collections::BTreeMap;
        let mut map = BTreeMap::new();
        map.insert(variant, self);
        scales::to_vec_with_info(&map, Some((registry, calls_ty)))
            .map_err(|e| Error::Encode(e.to_string()))
    }
}

/// A call body in scales text format.
///
/// The text represents just the fields of the call variant, e.g.:
/// ```text
/// (dest:MultiAddress::Id(0xd435...);value:1000000000000)
/// ```
///
/// The variant name is prepended automatically from the URL path.
#[derive(Debug)]
pub struct Text<'a>(pub &'a str);

// Override the blanket impl — Text uses from_text instead of serde.
// Since the blanket impl covers `&T where T: Serialize` and `str` is Serialize,
// we can't directly override. Instead Text is a newtype that is NOT Serialize.
impl EncodeCall for Text<'_> {
    fn encode_call(
        &self,
        variant: &str,
        registry: &scales::Registry,
        calls_ty: TypeId,
    ) -> Result<Vec<u8>> {
        // Look up the variant name in the call enum to build the full text
        let vdef = match registry.resolve(calls_ty) {
            Some(scales::TypeDef::Variant(vdef)) => vdef,
            _ => return Err(Error::Encode("calls type is not a variant".into())),
        };
        let full_text = alloc::format!("{}::{}{}", vdef.name(), variant, self.0);
        scales::from_text(&full_text, registry, calls_ty).map_err(|e| Error::Encode(e.to_string()))
    }
}

/// A metadata-validated runtime call. Preparing a call never signs or submits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedCall {
    pub pallet: String,
    pub call: String,
    pub bytes: Vec<u8>,
}

impl PreparedCall {
    /// `0x`-prefixed hex of the encoded call.
    pub fn hex(&self) -> String {
        to_hex(&self.bytes)
    }
}

fn to_hex(bytes: &[u8]) -> String {
    format!("0x{}", hex::encode(bytes))
}

/// Transaction lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mortality {
    Immortal,
    /// Valid for `period` blocks from the checkpoint. The period is rounded
    /// up to a power of two and limited to 4..=4096 blocks: longer eras are
    /// quantized, so they would have to be signed against an earlier block
    /// than the checkpoint.
    Mortal {
        period: u64,
    },
}

/// Options used while signing and encoding a transaction.
#[derive(Clone, Debug)]
pub struct TransactionOptions {
    pub nonce: Option<u64>,
    pub tip: u64,
    /// Extension "extra" values by identifier, overriding the defaults; the
    /// first entry for an identifier is used.
    pub extensions: Vec<(String, DynValue)>,
    pub mortality: Mortality,
}

impl Default for TransactionOptions {
    fn default() -> Self {
        Self {
            nonce: None,
            tip: 0,
            extensions: Vec::new(),
            mortality: Mortality::Mortal { period: 64 },
        }
    }
}

impl TransactionOptions {
    pub fn nonce(mut self, nonce: u64) -> Self {
        self.nonce = Some(nonce);
        self
    }

    pub fn immortal(mut self) -> Self {
        self.mortality = Mortality::Immortal;
        self
    }
}

/// Identities involved in authorizing an extrinsic.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuthorizationSummary {
    pub signing_account: Vec<u8>,
    pub nonce_account: Vec<u8>,
    pub scheme: Option<String>,
}

/// Exact metadata-ordered bytes contributed by one transaction extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedExtension {
    pub identifier: String,
    pub extra: Vec<u8>,
    pub additional_signed: Vec<u8>,
}

impl EncodedExtension {
    /// `0x`-prefixed hex of the bytes this extension adds to the extrinsic.
    pub fn extra_hex(&self) -> String {
        to_hex(&self.extra)
    }

    /// `0x`-prefixed hex of the bytes this extension adds to the signed payload.
    pub fn additional_signed_hex(&self) -> String {
        to_hex(&self.additional_signed)
    }
}

/// Inner extrinsic bytes and the extension bytes used to assemble them.
#[derive(Clone, Debug)]
pub struct AssembledExtrinsic {
    pub bytes: Vec<u8>,
    pub extensions: Vec<EncodedExtension>,
    /// Identity whose authorization the bytes carry: the account encoded
    /// with a signature, or e.g. a pass device id.
    pub signing_account: Vec<u8>,
    /// How that identity authorizes: a signature variant such as
    /// `Sr25519`, or an authenticating extension such as `PassAuthenticate`.
    pub scheme: String,
}

/// Identity and denomination properties reported by the chain.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChainProperties {
    pub ss58_format: Option<u16>,
    pub token_symbols: Vec<String>,
    pub token_decimals: Vec<u32>,
}

/// Fully encoded, SCALE length-prefixed extrinsic. Building does not submit it.
#[derive(Clone, Debug)]
pub struct EncodedExtrinsic {
    pub bytes: Vec<u8>,
    pub call: PreparedCall,
    pub checkpoint_hash: BlockHash,
    pub checkpoint_number: u64,
    pub expires_at: Option<u64>,
    pub genesis_hash: BlockHash,
    pub spec_version: u32,
    pub transaction_version: u32,
    pub nonce: u64,
    pub authorization: AuthorizationSummary,
    pub extensions: Vec<EncodedExtension>,
}

impl EncodedExtrinsic {
    /// Length-prefix an extrinsic assembled for `call` in `ctx`, for
    /// [`Sube::submit_transaction`](crate::Sube::submit_transaction).
    ///
    /// [`build_transaction`] does this itself. Use it when the assembly
    /// happens apart from the chain, for example when a device answers a
    /// challenge in a later request. `nonce_account` is the account whose
    /// nonce `ctx` carries.
    pub fn from_assembled(
        assembled: AssembledExtrinsic,
        call: &PreparedCall,
        ctx: &ChainContext,
        nonce_account: &[u8],
    ) -> Result<Self> {
        let len = Compact(
            u32::try_from(assembled.bytes.len())
                .map_err(|_| Error::Encode("extrinsic too large".into()))?,
        )
        .encode();
        Ok(Self {
            bytes: [len, assembled.bytes].concat(),
            call: call.clone(),
            checkpoint_hash: ctx.checkpoint_hash,
            checkpoint_number: ctx.checkpoint_number,
            expires_at: ctx.expires_at(),
            genesis_hash: ctx.genesis_hash,
            spec_version: ctx.spec_version,
            transaction_version: ctx.tx_version,
            nonce: ctx.account_nonce,
            authorization: AuthorizationSummary {
                signing_account: assembled.signing_account,
                nonce_account: nonce_account.to_vec(),
                scheme: Some(assembled.scheme),
            },
            extensions: assembled.extensions,
        })
    }

    /// `0x`-prefixed hex of the length-prefixed extrinsic.
    pub fn hex(&self) -> String {
        to_hex(&self.bytes)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransactionWeight {
    pub ref_time: u64,
    pub proof_size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransactionValidity {
    Valid,
    Invalid(String),
}

/// Why the runtime refuses a transaction: `sp_runtime`'s
/// `TransactionValidityError`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidityError {
    Invalid(InvalidTransaction),
    Unknown(UnknownTransaction),
}

/// `sp_runtime`'s `InvalidTransaction`: the transaction can never be valid
/// as it is, or not at this block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum InvalidTransaction {
    Call,
    Payment,
    Future,
    Stale,
    BadProof,
    AncientBirthBlock,
    ExhaustsResources,
    Custom(u8),
    BadMandatory,
    MandatoryValidation,
    BadSigner,
    IndeterminateImplicit,
    UnknownOrigin,
}

/// `sp_runtime`'s `UnknownTransaction`: the runtime cannot tell whether the
/// transaction is valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnknownTransaction {
    CannotLookup,
    NoUnsignedValidator,
    Custom(u8),
}

impl ValidityError {
    /// Reads an encoded `TransactionValidityError`; `None` for an encoding
    /// this version does not know.
    pub fn decode(encoded: &[u8]) -> Option<Self> {
        use InvalidTransaction as I;
        use UnknownTransaction as U;
        let (kind, rest) = encoded.split_first()?;
        let (variant, rest) = rest.split_first()?;
        Some(match (kind, variant) {
            (0, 0) => Self::Invalid(I::Call),
            (0, 1) => Self::Invalid(I::Payment),
            (0, 2) => Self::Invalid(I::Future),
            (0, 3) => Self::Invalid(I::Stale),
            (0, 4) => Self::Invalid(I::BadProof),
            (0, 5) => Self::Invalid(I::AncientBirthBlock),
            (0, 6) => Self::Invalid(I::ExhaustsResources),
            (0, 7) => Self::Invalid(I::Custom(*rest.first()?)),
            (0, 8) => Self::Invalid(I::BadMandatory),
            (0, 9) => Self::Invalid(I::MandatoryValidation),
            (0, 10) => Self::Invalid(I::BadSigner),
            (0, 11) => Self::Invalid(I::IndeterminateImplicit),
            (0, 12) => Self::Invalid(I::UnknownOrigin),
            (1, 0) => Self::Unknown(U::CannotLookup),
            (1, 1) => Self::Unknown(U::NoUnsignedValidator),
            (1, 2) => Self::Unknown(U::Custom(*rest.first()?)),
            _ => return None,
        })
    }
}

/// As the runtime names it, e.g. `Invalid::Payment` or `Unknown::Custom(3)`.
impl core::fmt::Display for ValidityError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Invalid(InvalidTransaction::Custom(code)) => {
                write!(f, "Invalid::Custom({code})")
            }
            Self::Unknown(UnknownTransaction::Custom(code)) => {
                write!(f, "Unknown::Custom({code})")
            }
            Self::Invalid(invalid) => write!(f, "Invalid::{invalid:?}"),
            Self::Unknown(unknown) => write!(f, "Unknown::{unknown:?}"),
        }
    }
}

/// Names an encoded `sp_runtime::TransactionValidityError`, followed by its
/// hex, e.g. `Invalid::Payment (0x0001)`; unknown encodings are only hex.
pub fn describe_validity_error(encoded: &[u8]) -> String {
    let hex = to_hex(encoded);
    match ValidityError::decode(encoded) {
        Some(error) => format!("{error} ({hex})"),
        None => hex,
    }
}

/// Non-mutating fee/weight/validity diagnostics.
#[derive(Clone, Debug, Default)]
pub struct TransactionReport {
    pub partial_fee: Option<u128>,
    pub weight: Option<TransactionWeight>,
    /// `None` when the runtime's validation API is unavailable or its answer
    /// could not be decoded; `warnings` says which.
    pub validity: Option<TransactionValidity>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WaitFor {
    BestBlock,
    #[default]
    Finalized,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DispatchOutcome {
    Success,
    Failed(String),
    #[default]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransactionEvent {
    pub pallet: String,
    pub variant: String,
    /// The event's fields in scales text form.
    pub decoded: Option<String>,
}

/// Inclusion/finalization information returned by transaction watch.
#[derive(Clone, Debug, Default)]
pub struct TransactionReceipt {
    pub best_block_hash: Option<BlockHash>,
    pub finalized_block_hash: Option<BlockHash>,
    pub extrinsic_index: Option<u32>,
    pub dispatch_outcome: DispatchOutcome,
    pub events: Vec<TransactionEvent>,
    /// Why the outcome is [`DispatchOutcome::Unknown`] although the
    /// transaction was included, e.g. its block's events couldn't be read.
    pub events_error: Option<String>,
}

/// Chain context fetched once for extension defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainContext {
    pub spec_version: u32,
    pub tx_version: u32,
    pub genesis_hash: BlockHash,
    pub account_nonce: u64,
    pub checkpoint_number: u64,
    pub checkpoint_hash: BlockHash,
    pub mortality: Mortality,
    pub tip: u64,
}

impl ChainContext {
    /// The block at which a transaction built in this context stops being
    /// valid, the end of its era, or `None` for an immortal one.
    pub fn expires_at(&self) -> Option<u64> {
        expiry(self.checkpoint_number, self.mortality)
    }
}

/// Look up a caller-provided extension value by identifier.
fn find_override(extensions: &[(String, DynValue)], id: &str) -> Option<DynValue> {
    extensions
        .iter()
        .find(|(k, _)| k == id)
        .map(|(_, v)| v.clone())
}

/// Default value for a well-known extension's "extra" data.
/// `CheckMortality` is encoded by [`encode_extensions`] itself.
fn default_extra(identifier: &str, ctx: &ChainContext) -> Option<DynValue> {
    match identifier {
        "CheckNonce" => Some(DynValue::from(ctx.account_nonce)),
        "ChargeTransactionPayment" => Some(DynValue::from(ctx.tip)),
        "ChargeAssetTxPayment" => Some(DynValue::obj(&[
            ("tip", DynValue::from(ctx.tip)),
            ("asset_id", DynValue::Null),
        ])),
        _ => None,
    }
}

/// Default value for a well-known extension's "additional_signed" data.
fn default_additional(identifier: &str, ctx: &ChainContext) -> Option<DynValue> {
    match identifier {
        "CheckSpecVersion" => Some(DynValue::from(ctx.spec_version)),
        "CheckTxVersion" => Some(DynValue::from(ctx.tx_version)),
        // Genesis hash must be encoded as raw bytes — the target is a `[u8; 32]`
        // which scales does not accept as a hex string.
        "CheckGenesis" => Some(DynValue::from(ctx.genesis_hash)),
        "CheckMortality" => Some(DynValue::from(match ctx.mortality {
            Mortality::Immortal => ctx.genesis_hash,
            Mortality::Mortal { .. } => ctx.checkpoint_hash,
        })),
        _ => None,
    }
}

fn option_none(ty: TypeId, registry: &scales::Registry) -> Option<DynValue> {
    fn is_option(ty: TypeId, registry: &scales::Registry, depth: u8) -> bool {
        if depth == 8 {
            return false;
        }
        match registry.resolve(ty) {
            Some(scales::TypeDef::Variant(def))
                if def.variants().any(|variant| variant.name() == "None")
                    && def.variants().any(|variant| variant.name() == "Some") =>
            {
                true
            }
            Some(scales::TypeDef::StructNewType(inner)) | Some(scales::TypeDef::Compact(inner)) => {
                is_option(inner, registry, depth + 1)
            }
            Some(scales::TypeDef::Tuple(items)) | Some(scales::TypeDef::StructTuple(items))
                if items.len() == 1 =>
            {
                is_option(items[0], registry, depth + 1)
            }
            _ => false,
        }
    }

    is_option(ty, registry, 0).then_some(DynValue::Null)
}

/// Last block (exclusive) at which a transaction built at `checkpoint` is
/// valid: a mortal era is born at the checkpoint and dies `period` blocks
/// later.
fn expiry(checkpoint: u64, mortality: Mortality) -> Option<u64> {
    match mortality {
        Mortality::Immortal => None,
        Mortality::Mortal { period } => Some(checkpoint + normalize_period(period)),
    }
}

/// The longest era whose phase isn't quantized, so the era is born at the
/// checkpoint itself.
const MAX_PERIOD: u64 = 1 << 12;

fn normalize_period(period: u64) -> u64 {
    period
        .checked_next_power_of_two()
        .unwrap_or(MAX_PERIOD)
        .clamp(4, MAX_PERIOD)
}

/// Encode `sp_runtime::generic::Era::Mortal` using its compact two-byte format.
pub fn encode_mortal_era(period: u64, current: u64) -> [u8; 2] {
    let period = normalize_period(period);
    let phase = current % period;
    let encoded = (period.trailing_zeros() - 1) as u16 | ((phase << 4) as u16);
    encoded.to_le_bytes()
}

/// Encode the extra and additional_signed bytes of all extensions in
/// metadata order, along with the exact bytes each one contributed.
///
/// Pure and sync — no I/O needed, so it's testable in isolation.
pub fn encode_extensions(
    extensions: &[SignedExtensionMeta],
    registry: &scales::Registry,
    ctx: &ChainContext,
    overrides: &[(String, DynValue)],
) -> Result<(Vec<u8>, Vec<u8>, Vec<EncodedExtension>)> {
    let mut extra = Vec::new();
    let mut additional = Vec::new();
    let mut summaries = Vec::with_capacity(extensions.len());

    for ext in extensions {
        let mut extension_extra = Vec::new();
        let mut extension_additional = Vec::new();
        let override_value = find_override(overrides, &ext.identifier);
        // "extra" bytes — included in extrinsic body
        if meta::is_zero_size_type(ext.ty, registry) {
            // zero bytes, nothing to encode
        } else if ext.identifier == "CheckMortality" && override_value.is_none() {
            match ctx.mortality {
                // `Era` is encoded directly: the two-byte mortal form, or the
                // single byte 0x00 for `Era::Immortal`. Serializing
                // `{"Immortal": null}` added a stray `None` byte.
                Mortality::Mortal { period } => extension_extra
                    .extend_from_slice(&encode_mortal_era(period, ctx.checkpoint_number)),
                Mortality::Immortal => extension_extra.push(0x00),
            }
        } else {
            let value = override_value
                .or_else(|| default_extra(&ext.identifier, ctx))
                .or_else(|| option_none(ext.ty, registry))
                .ok_or_else(|| Error::MissingExtensionValue(ext.identifier.clone()))?;
            encode_typed(&mut extension_extra, &value, ext.ty, registry)?;
        }

        // "additional_signed" bytes — signing payload only
        if meta::is_zero_size_type(ext.additional_signed, registry) {
            // zero bytes
        } else {
            let value = default_additional(&ext.identifier, ctx)
                .or_else(|| option_none(ext.additional_signed, registry))
                .ok_or_else(|| {
                    Error::MissingExtensionValue(format!("{} (additional_signed)", ext.identifier))
                })?;
            encode_typed(
                &mut extension_additional,
                &value,
                ext.additional_signed,
                registry,
            )?;
        }

        extra.extend_from_slice(&extension_extra);
        additional.extend_from_slice(&extension_additional);
        summaries.push(EncodedExtension {
            identifier: ext.identifier.clone(),
            extra: extension_extra,
            additional_signed: extension_additional,
        });
    }

    Ok((extra, additional, summaries))
}

fn encode_typed(
    out: &mut Vec<u8>,
    value: &DynValue,
    ty: TypeId,
    registry: &scales::Registry,
) -> Result<()> {
    scales::to_bytes_with_info(out, value, Some((registry, ty)))
        .map_err(|e| Error::Encode(e.to_string()))
}

/// Metadata-validate and encode a call without signing it.
pub fn prepare_call<V>(meta: &Metadata, path: &str, body: &V) -> Result<PreparedCall>
where
    V: EncodeCall + ?Sized,
{
    let (pallet_name, call_name, keys) = crate::parse_uri(path).ok_or(Error::BadInput)?;
    if !keys.is_empty() {
        return Err(Error::BadInput);
    }
    let pallet = meta
        .pallet_by_name(&pallet_name)
        .ok_or_else(|| Error::PalletNotFound(pallet_name.clone()))?;
    let calls_ty = pallet.calls_ty.ok_or(Error::CallNotFound)?;
    let mut bytes = vec![pallet.index];
    bytes.extend(body.encode_call(&call_name.to_lowercase(), &meta.registry, calls_ty)?);
    Ok(PreparedCall {
        pallet: pallet.name.clone(),
        call: call_name,
        bytes,
    })
}

/// `Utility.batch_all` of `calls`: the chain applies all of them, in order,
/// or none. The batch is one call, so it is signed and paid for once.
///
/// What goes in a batch is the runtime's to say: an empty one is included
/// and pays its fee, and a `batch_all` inside another fails for a signed
/// origin.
pub fn prepare_batch_all(meta: &Metadata, calls: &[PreparedCall]) -> Result<PreparedCall> {
    const PALLET: &str = "Utility";
    const CALL: &str = "batch_all";
    let pallet = meta
        .pallet_by_name(PALLET)
        .ok_or_else(|| Error::PalletNotFound(PALLET.into()))?;
    let variant = match pallet.calls_ty.and_then(|ty| meta.registry.resolve(ty)) {
        Some(scales::TypeDef::Variant(calls)) => calls.variants().find(|v| v.name() == CALL),
        _ => None,
    }
    .ok_or(Error::CallNotFound)?;
    let count =
        u32::try_from(calls.len()).map_err(|_| Error::Encode("too many calls to batch".into()))?;
    // Its only argument is `calls: Vec<RuntimeCall>`.
    let mut bytes = vec![pallet.index, variant.index()];
    Compact(count).encode_to(&mut bytes);
    for call in calls {
        bytes.extend_from_slice(&call.bytes);
    }
    Ok(PreparedCall {
        pallet: pallet.name.clone(),
        call: CALL.into(),
        bytes,
    })
}

/// Sign and encode a prepared call without submitting it.
pub async fn build_transaction(
    chain: &mut (impl Backend + ?Sized),
    meta: &Rc<Metadata>,
    call: &PreparedCall,
    options: &TransactionOptions,
    assembler: &(impl crate::ExtrinsicAssembler + ?Sized),
) -> Result<EncodedExtrinsic> {
    let from_account = assembler.nonce_account();
    // Build chain context
    let ctx = build_context(chain, meta, options, from_account.as_ref()).await?;

    // Delegate assembly to the assembler
    let assembled = assembler
        .assemble(
            &call.bytes,
            &meta.extrinsic,
            &meta.registry,
            &ctx,
            &options.extensions,
        )
        .await?;

    EncodedExtrinsic::from_assembled(assembled, call, &ctx, from_account.as_ref())
}

/// Assemble a V4 signed extrinsic from a [`Signer`](crate::Signer).
///
/// Called by the blanket `ExtrinsicAssembler` impl for `Signer` types.
/// Also available for custom assemblers that need to fall back to V4.
pub async fn assemble_signed_v4(
    signer: &(impl crate::Signer + ?Sized),
    encoded_call: &[u8],
    meta: &meta::ExtrinsicMeta,
    registry: &scales::Registry,
    ctx: &ChainContext,
    overrides: &[(String, DynValue)],
) -> Result<AssembledExtrinsic> {
    // Encode extensions
    let (extra_bytes, additional_signed, extensions) =
        encode_extensions(&meta.extensions, registry, ctx, overrides)?;

    // Sign
    let signature_payload = [encoded_call, &extra_bytes, &additional_signed].concat();

    let payload = if signature_payload.len() > 256 {
        hash(&Hasher::Blake2_256, &signature_payload)
    } else {
        signature_payload
    };
    let signature = signer.sign(payload).await?;

    let from_account = signer.account();
    let scheme = signer.signature_variant();
    let address_bytes = encode_address(meta.address_ty, registry, from_account.as_ref())?;
    let signature_bytes =
        encode_signature(meta.signature_ty, registry, scheme, signature.as_ref())?;

    let bytes = [
        vec![0b10000000 | meta.version],
        address_bytes,
        signature_bytes,
        extra_bytes,
        encoded_call.to_vec(),
    ]
    .concat();
    Ok(AssembledExtrinsic {
        bytes,
        extensions,
        signing_account: from_account.as_ref().to_vec(),
        scheme: scheme.into(),
    })
}

/// Encode the signer's address as the metadata-declared address type. This
/// supports AccountId/newtype addresses as well as `MultiAddress`. V14
/// metadata declares no address type; Substrate runtimes then use
/// `MultiAddress`, whose `Id` variant is index 0.
fn encode_address(
    address_ty: Option<TypeId>,
    registry: &scales::Registry,
    account: &[u8],
) -> Result<Vec<u8>> {
    let Some(address_ty) = address_ty else {
        return Ok([&[0x00], account].concat());
    };
    let address_value = match registry.resolve(address_ty) {
        Some(scales::TypeDef::Variant(def)) => {
            let id = def
                .variants()
                .find(|variant| variant.name().eq_ignore_ascii_case("Id"))
                .ok_or_else(|| {
                    Error::Encode("address enum has no metadata-declared Id variant".into())
                })?;
            DynValue::obj(&[(id.name(), DynValue::from(account))])
        }
        _ => DynValue::from(account),
    };
    scales::to_vec_with_info(&address_value, Some((registry, address_ty)))
        .map_err(|error| Error::Encode(format!("address: {error}")))
}

/// Encode a signature as the metadata-declared signature type, using the
/// enum variant the signer selected. V14 metadata declares no signature type;
/// Substrate runtimes then use `MultiSignature` (Ed25519 = 0, Sr25519 = 1,
/// Ecdsa = 2).
fn encode_signature(
    signature_ty: Option<TypeId>,
    registry: &scales::Registry,
    requested: &str,
    signature: &[u8],
) -> Result<Vec<u8>> {
    let Some(signature_ty) = signature_ty else {
        let index = ["Ed25519", "Sr25519", "Ecdsa"]
            .iter()
            .position(|name| name.eq_ignore_ascii_case(requested))
            .ok_or_else(|| {
                Error::Encode(format!(
                    "signature variant {requested} is not a MultiSignature variant"
                ))
            })?;
        return Ok([&[index as u8], signature].concat());
    };
    let signature_value = match registry.resolve(signature_ty) {
        Some(scales::TypeDef::Variant(def)) => {
            let variant = def
                .variants()
                .find(|variant| variant.name().eq_ignore_ascii_case(requested))
                .ok_or_else(|| {
                    Error::Encode(format!(
                        "signature variant {requested} is absent from runtime metadata"
                    ))
                })?;
            DynValue::obj(&[(variant.name(), DynValue::from(signature))])
        }
        _ => DynValue::from(signature),
    };
    scales::to_vec_with_info(&signature_value, Some((registry, signature_ty)))
        .map_err(|error| Error::Encode(format!("signature: {error}")))
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    #[test]
    fn validity_errors_are_named() {
        assert_eq!(
            describe_validity_error(&[0, 1]),
            "Invalid::Payment (0x0001)"
        );
        assert_eq!(
            describe_validity_error(&[0, 7, 3]),
            "Invalid::Custom(3) (0x000703)"
        );
        assert_eq!(
            describe_validity_error(&[1, 0]),
            "Unknown::CannotLookup (0x0100)"
        );
        assert_eq!(describe_validity_error(&[0, 99]), "0x0063");
        assert_eq!(describe_validity_error(&[]), "0x");
    }

    #[test]
    fn validity_errors_are_read_by_variant() {
        use InvalidTransaction as I;
        let invalid = [
            I::Call,
            I::Payment,
            I::Future,
            I::Stale,
            I::BadProof,
            I::AncientBirthBlock,
            I::ExhaustsResources,
            I::Custom(9),
            I::BadMandatory,
            I::MandatoryValidation,
            I::BadSigner,
            I::IndeterminateImplicit,
            I::UnknownOrigin,
        ];
        for (index, expected) in (0u8..).zip(invalid) {
            assert_eq!(
                ValidityError::decode(&[0, index, 9]),
                Some(ValidityError::Invalid(expected))
            );
        }
        assert_eq!(
            ValidityError::decode(&[1, 1]),
            Some(ValidityError::Unknown(
                UnknownTransaction::NoUnsignedValidator
            ))
        );
        assert_eq!(
            ValidityError::decode(&[1, 2, 4]),
            Some(ValidityError::Unknown(UnknownTransaction::Custom(4)))
        );
        // A custom error without its code, and what this version does not know.
        assert_eq!(ValidityError::decode(&[0, 7]), None);
        assert_eq!(ValidityError::decode(&[0, 13]), None);
        assert_eq!(ValidityError::decode(&[2, 0]), None);
        assert_eq!(ValidityError::decode(&[0]), None);
    }

    fn test_ctx() -> ChainContext {
        ChainContext {
            spec_version: 100,
            tx_version: 2,
            genesis_hash: [0xab; 32],
            account_nonce: 42,
            checkpoint_number: 128,
            checkpoint_hash: [0xcd; 32],
            mortality: Mortality::Mortal { period: 64 },
            tip: 0,
        }
    }

    /// A signer that keeps what it was asked to sign.
    #[derive(Default)]
    struct Recorder(core::cell::RefCell<Vec<u8>>);

    impl crate::Signer for Recorder {
        type Account = [u8; 32];
        type Signature = [u8; 64];

        async fn sign(&self, data: impl AsRef<[u8]>) -> Result<Self::Signature> {
            *self.0.borrow_mut() = data.as_ref().to_vec();
            Ok([0; 64])
        }

        fn account(&self) -> Self::Account {
            [1; 32]
        }
    }

    /// A payload over 256 bytes is signed as its blake2-256 hash, also when
    /// it starts with the bytes `0x`, as one whose call has pallet index 48
    /// and call index 120 does.
    #[test]
    fn a_long_payload_that_starts_with_0x_is_signed_as_its_hash() {
        use blake2::{Blake2b, Digest, digest::typenum::U32};
        let meta = Metadata::from_bytes(include_bytes!("../tests/fixtures/kreivo.scale")).unwrap();
        let ctx = test_ctx();
        let (extra, additional, _) =
            encode_extensions(&meta.extrinsic.extensions, &meta.registry, &ctx, &[]).unwrap();
        let call = [b"0x".as_slice(), &[7; 298]].concat();
        let payload = [call.as_slice(), &extra, &additional].concat();
        assert!(payload.len() > 256);
        let signer = Recorder::default();
        smol::block_on(assemble_signed_v4(
            &signer,
            &call,
            &meta.extrinsic,
            &meta.registry,
            &ctx,
            &[],
        ))
        .unwrap();
        assert_eq!(
            signer.0.into_inner(),
            Blake2b::<U32>::digest(&payload).as_slice()
        );
    }

    #[test]
    fn a_batch_is_the_count_of_its_calls_and_then_the_calls() {
        let meta = Metadata::from_bytes(include_bytes!("../tests/fixtures/kreivo.scale")).unwrap();
        let first = prepare_call(&meta, "system/remark", &Text("(remark:0x01)")).unwrap();
        let second = prepare_call(&meta, "system/remark", &Text("(remark:0x0203)")).unwrap();
        // The indices of the call, as the general encoder writes them.
        let empty = prepare_call(
            &meta,
            "utility/batch_all",
            &DynValue::obj(&[("calls", DynValue::Seq(Vec::new()))]),
        )
        .unwrap();
        assert_eq!(empty.bytes.len(), 3);

        let batch = prepare_batch_all(&meta, &[first.clone(), second.clone()]).unwrap();
        assert_eq!(
            (batch.pallet.as_str(), batch.call.as_str()),
            ("Utility", "batch_all")
        );
        let mut expected = empty.bytes[..2].to_vec();
        expected.push(2 << 2);
        expected.extend(first.bytes);
        expected.extend(second.bytes);
        assert_eq!(batch.bytes, expected);
        assert_eq!(prepare_batch_all(&meta, &[]).unwrap().bytes, empty.bytes);
    }

    #[test]
    fn immortal_check_mortality_is_one_byte() {
        let meta = Metadata::from_bytes(include_bytes!("../tests/fixtures/kreivo.scale")).unwrap();
        let mortality = meta
            .extrinsic
            .extensions
            .iter()
            .find(|extension| extension.identifier == "CheckMortality")
            .unwrap();
        let ctx = ChainContext {
            mortality: Mortality::Immortal,
            ..test_ctx()
        };
        let (extra, additional, _) =
            encode_extensions(core::slice::from_ref(mortality), &meta.registry, &ctx, &[]).unwrap();
        assert_eq!(extra, [0x00]);
        assert_eq!(additional, ctx.genesis_hash);
    }

    #[test]
    fn mortal_check_mortality_encodes_the_checkpoint_era() {
        let meta = Metadata::from_bytes(include_bytes!("../tests/fixtures/kreivo.scale")).unwrap();
        let mortality = meta
            .extrinsic
            .extensions
            .iter()
            .find(|extension| extension.identifier == "CheckMortality")
            .unwrap();
        let (extra, additional, _) = encode_extensions(
            core::slice::from_ref(mortality),
            &meta.registry,
            &test_ctx(),
            &[],
        )
        .unwrap();
        assert_eq!(extra, encode_mortal_era(64, 128));
        assert_eq!(additional, [0xcd; 32]);
    }

    #[test]
    fn mortal_era_uses_period_and_checkpoint_phase() {
        assert_eq!(encode_mortal_era(64, 0), [0x05, 0x00]);
        assert_eq!(encode_mortal_era(64, 42), [0xa5, 0x02]);
        assert_eq!(encode_mortal_era(3, 5), encode_mortal_era(4, 5));
    }

    /// Eras longer than 4096 blocks quantize their phase: at 8192 blocks a
    /// checkpoint of 101 would be born at block 100, not at the block whose
    /// hash was signed.
    #[test]
    fn long_eras_are_capped_so_they_are_born_at_the_checkpoint() {
        // period 4096 (2^12 → 11), phase 101: (101 << 4) | 11 = 0x065b
        assert_eq!(encode_mortal_era(8192, 101), [0x5b, 0x06]);
        assert_eq!(encode_mortal_era(u64::MAX, 101), [0x5b, 0x06]);
        assert_eq!(
            expiry(101, Mortality::Mortal { period: 8192 }),
            Some(101 + 4096)
        );
    }

    #[test]
    fn default_extra_check_nonce() {
        let ctx = test_ctx();
        assert_eq!(
            default_extra("CheckNonce", &ctx),
            Some(DynValue::from(42u64))
        );
    }

    #[test]
    fn default_extra_charge_transaction_payment() {
        let ctx = test_ctx();
        assert_eq!(
            default_extra("ChargeTransactionPayment", &ctx),
            Some(DynValue::from(0u64))
        );
    }

    #[test]
    fn default_extra_unknown() {
        let ctx = test_ctx();
        assert_eq!(default_extra("UnknownExtension", &ctx), None);
    }

    #[test]
    fn default_additional_check_spec_version() {
        let ctx = test_ctx();
        assert_eq!(
            default_additional("CheckSpecVersion", &ctx),
            Some(DynValue::from(100u32))
        );
    }

    #[test]
    fn default_additional_check_tx_version() {
        let ctx = test_ctx();
        assert_eq!(
            default_additional("CheckTxVersion", &ctx),
            Some(DynValue::from(2u32))
        );
    }

    #[test]
    fn default_additional_check_genesis() {
        let ctx = test_ctx();
        assert_eq!(
            default_additional("CheckGenesis", &ctx),
            Some(DynValue::from([0xab; 32]))
        );
    }

    #[test]
    fn default_additional_unknown() {
        let ctx = test_ctx();
        assert_eq!(default_additional("UnknownExtension", &ctx), None);
    }

    #[test]
    fn find_override_present() {
        let overrides = vec![("CheckNonce".to_string(), DynValue::from(99u32))];
        assert_eq!(
            find_override(&overrides, "CheckNonce"),
            Some(DynValue::from(99u32))
        );
    }

    #[test]
    fn find_override_absent() {
        let overrides: Vec<(String, DynValue)> = vec![];
        assert_eq!(find_override(&overrides, "CheckNonce"), None);
    }

    #[test]
    fn metadata_typed_option_defaults_to_none() {
        let meta = Metadata::from_bytes(include_bytes!("../tests/fixtures/kreivo.scale")).unwrap();
        let extension = meta
            .extrinsic
            .extensions
            .iter()
            .find(|extension| option_none(extension.ty, &meta.registry).is_some())
            .unwrap();
        assert_eq!(
            option_none(extension.ty, &meta.registry),
            Some(DynValue::Null)
        );
    }

    /// `CheckNonce` is a newtype around `Compact<Nonce>`; a plain integer
    /// here made every signed transaction undecodable.
    #[test]
    fn mortal_transactions_expire_one_period_after_the_checkpoint() {
        assert_eq!(expiry(130, Mortality::Mortal { period: 64 }), Some(194));
        // Periods are rounded up to a power of two.
        assert_eq!(expiry(130, Mortality::Mortal { period: 50 }), Some(194));
        assert_eq!(expiry(130, Mortality::Immortal), None);
    }

    #[test]
    fn check_nonce_is_compact_encoded() {
        let meta = Metadata::from_bytes(include_bytes!("../tests/fixtures/kreivo.scale")).unwrap();
        let nonce = meta
            .extrinsic
            .extensions
            .iter()
            .find(|extension| extension.identifier == "CheckNonce")
            .unwrap();
        let (extra, _, _) = encode_extensions(
            core::slice::from_ref(nonce),
            &meta.registry,
            &test_ctx(),
            &[],
        )
        .unwrap();
        assert_eq!(extra, Compact(42u32).encode());
    }

    /// V14 metadata (what `Metadata_metadata` returns) declares no address or
    /// signature type.
    #[test]
    fn v14_address_and_signature_fall_back_to_multi_types() {
        let meta = Metadata::from_bytes(include_bytes!("../tests/fixtures/kreivo.scale")).unwrap();
        let registry = &meta.registry;
        assert_eq!(
            encode_address(None, registry, &[7; 32]).unwrap(),
            [&[0x00][..], &[7; 32]].concat()
        );
        for (variant, index) in [("Ed25519", 0u8), ("Sr25519", 1), ("Ecdsa", 2)] {
            assert_eq!(
                encode_signature(None, registry, variant, &[9; 64]).unwrap(),
                [&[index][..], &[9; 64]].concat()
            );
        }
        assert!(encode_signature(None, registry, "Eth", &[9; 64]).is_err());
    }

    /// Kreivo's metadata V15 declares `MultiAddress` and `MultiSignature`:
    /// a transaction signed with its types has the bytes the V14 fallback
    /// gives.
    #[test]
    fn kreivo_v15_address_and_signature_types_give_the_fallback_bytes() {
        let meta = Metadata::from_bytes(include_bytes!("../tests/fixtures/kreivo.scale")).unwrap();
        let registry = &meta.registry;
        let (address_ty, signature_ty) = (meta.extrinsic.address_ty, meta.extrinsic.signature_ty);
        assert!(address_ty.is_some() && signature_ty.is_some());
        assert_eq!(
            encode_address(address_ty, registry, &[7; 32]).unwrap(),
            encode_address(None, registry, &[7; 32]).unwrap()
        );
        for (variant, length) in [("Ed25519", 64), ("Sr25519", 64), ("Ecdsa", 65)] {
            let signature = vec![9; length];
            assert_eq!(
                encode_signature(signature_ty, registry, variant, &signature).unwrap(),
                encode_signature(None, registry, variant, &signature).unwrap(),
                "{variant}"
            );
        }
    }

    #[test]
    fn detailed_extension_summary_uses_exact_encoded_bytes() {
        let meta = Metadata::from_bytes(include_bytes!("../tests/fixtures/kreivo.scale")).unwrap();
        let (extra, additional, summaries) =
            encode_extensions(&meta.extrinsic.extensions, &meta.registry, &test_ctx(), &[])
                .unwrap();

        let summarized_extra = summaries
            .iter()
            .flat_map(|summary| summary.extra.iter().copied())
            .collect::<Vec<_>>();
        let summarized_additional = summaries
            .iter()
            .flat_map(|summary| summary.additional_signed.iter().copied())
            .collect::<Vec<_>>();
        assert_eq!(summarized_extra, extra);
        assert_eq!(summarized_additional, additional);
        let nonce = summaries
            .iter()
            .find(|summary| summary.identifier == "CheckNonce")
            .unwrap();
        assert_eq!(nonce.extra_hex(), "0xa8");
        assert_eq!(nonce.additional_signed_hex(), "0x");
        assert_eq!(
            summaries
                .iter()
                .map(|summary| summary.identifier.as_str())
                .collect::<Vec<_>>(),
            meta.extrinsic
                .extensions
                .iter()
                .map(|extension| extension.identifier.as_str())
                .collect::<Vec<_>>()
        );
    }
}

/// Fetch spec/tx version, genesis hash, and account nonce.
pub async fn build_context(
    chain: &mut (impl Backend + ?Sized),
    meta: &Rc<Metadata>,
    options: &TransactionOptions,
    account: &[u8],
) -> Result<ChainContext> {
    let (spec_version, tx_version) = runtime_versions(meta)?;

    // Genesis hash
    let genesis_block: Vec<u8> = chain.block_info(Some(0u32)).await?.into();
    let genesis_hash: BlockHash = genesis_block
        .try_into()
        .map_err(|_| Error::Decode("genesis block hash is not 32 bytes".into()))?;

    // Mortal transactions are anchored at the actual finalized header.
    let checkpoint = chain.block_info(None).await?;

    // Nonce
    let account_nonce =
        resolve_nonce(chain, meta, options.nonce, &options.extensions, account).await?;

    Ok(ChainContext {
        spec_version,
        tx_version,
        genesis_hash,
        account_nonce,
        checkpoint_number: checkpoint.number,
        checkpoint_hash: checkpoint.hash,
        mortality: options.mortality,
        tip: options.tip,
    })
}

/// Decode the runtime versions captured by the current metadata.
pub fn runtime_versions(meta: &Metadata) -> Result<(u32, u32)> {
    let system = meta
        .pallet_by_name("System")
        .ok_or(Error::PalletNotFound("System".into()))?;
    let version_const = system
        .constants
        .iter()
        .find(|c| c.name == "Version")
        .ok_or(Error::ConstantNotFound("System_Version".into()))?;
    let version = Value::new(&version_const.value, version_const.ty, &meta.registry);
    // Try direct field access first, fall back to DynValue conversion
    if let (Some(sv), Some(tv)) = (
        version.field("spec_version").and_then(|v| v.as_u32()),
        version
            .field("transaction_version")
            .and_then(|v| v.as_u32()),
    ) {
        Ok((sv, tv))
    } else {
        let dyn_val: DynValue = version
            .try_into()
            .map_err(|_| Error::Mapping("failed to decode System::Version".into()))?;
        let sv = dyn_val
            .get("spec_version")
            .and_then(|v| v.as_u64())
            .ok_or(Error::Mapping("spec_version not found".into()))? as u32;
        let tv = dyn_val
            .get("transaction_version")
            .and_then(|v| v.as_u64())
            .ok_or(Error::Mapping("transaction_version not found".into()))? as u32;
        Ok((sv, tv))
    }
}

/// Resolve nonce from: explicit field, extension override, or on-chain query.
async fn resolve_nonce(
    chain: &mut (impl Backend + ?Sized),
    meta: &Rc<Metadata>,
    nonce: Option<u64>,
    extensions: &[(String, DynValue)],
    account: &[u8],
) -> Result<u64> {
    if let Some(nonce) = nonce {
        return Ok(nonce);
    }
    if let Some(val) = find_override(extensions, "CheckNonce") {
        return val
            .as_u64()
            .ok_or(Error::Mapping("CheckNonce override is not a number".into()));
    }

    let response = crate::query(
        chain,
        meta,
        &format!("system/account/0x{}", hex::encode(account)),
        None,
    )
    .await?;

    match response {
        Response::Value(entry, meta) => {
            let value = entry.as_value(&meta.registry);
            if let Some(n) = value
                .field("nonce")
                .and_then(|v| v.as_u32().map(|n| n as u64).or_else(|| v.as_u64()))
            {
                return Ok(n);
            }
            let dyn_val: DynValue = value
                .try_into()
                .map_err(|_| Error::Mapping("failed to decode account info".into()))?;
            dyn_val
                .get("nonce")
                .and_then(|v| v.as_u64())
                .ok_or(Error::Mapping("nonce not found in account info".into()))
        }
        Response::None => {
            log::warn!("account not found, using nonce 0");
            Ok(0)
        }
        _ => Err(Error::AccountNotFound),
    }
}
