//! Development operations on a fork: what no account can do on a chain, such
//! as creating a funded account or letting time pass.
//!
//! They are synchronous and change the fork directly, so none of them is to
//! be called while a sube future on the same fork is being polled. Storage is
//! written at the head without building a block, as [`Fork::set_storage`]
//! does: build one when something waits for a new block.
//!
//! [`Fork::set_storage`]: crate::fork::Fork::set_storage

use alloc::format;

use scales::{TypeDef, TypeId};

use crate::fork::{Diff, SharedFork};
use crate::metadata::{KeyValue, StorageKey};
use crate::{DynValue, Error, Metadata, Result};

/// `ExtraFlags` of an account created since pallet-balances stopped counting
/// the reserved balance among the reference counters.
const NEW_LOGIC: u128 = 1 << 127;

/// The development operations of a fork whose runtime `metadata` describes.
#[derive(Clone, Copy)]
pub struct Dev<'a> {
    fork: &'a SharedFork,
    metadata: &'a Metadata,
}

impl core::fmt::Debug for Dev<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Dev").finish_non_exhaustive()
    }
}

impl<'a> Dev<'a> {
    /// `metadata` must be the fork's: [`Sube::dev`](crate::Sube::dev) pairs them.
    pub fn new(fork: &'a SharedFork, metadata: &'a Metadata) -> Self {
        Self { fork, metadata }
    }

    /// Create `account` holding `free` of the native token, and count it in
    /// the total issuance: the runtime refuses to move more than it issued.
    /// The account is written as pallet-balances keeps it in
    /// `System.Account`, with one provider reference, whatever `free` is:
    /// give it at least the existential deposit, as the runtime would.
    ///
    /// An account that exists is refused, since its nonce and reference
    /// counters would be overwritten: transfer to it instead. So are an
    /// `account` that is not as long as the runtime's account id, a `free`
    /// that does not fit its balance, and a runtime that keeps balances
    /// elsewhere.
    pub fn endow(&self, account: &[u8], free: u128) -> Result<()> {
        let entry = self.entry(
            "System",
            "Account",
            &[format!("0x{}", hex::encode(account))],
        )?;
        let issuance = self.entry("Balances", "TotalIssuance", &[])?;
        // A key is written as it comes: one of another length would be an
        // entry the runtime cannot read.
        let id = match entry.args.first() {
            Some(KeyValue::Value((ty, ..))) => *ty,
            _ => return Err(Error::Encode("System.Account is not a map".into())),
        };
        let id_len = scales::Value::new(account, id, &self.metadata.registry).size();
        if id_len.ok() != Some(account.len()) {
            return Err(Error::Encode(format!(
                "{} bytes are not an account id",
                account.len()
            )));
        }
        if !self.keeps_balances(entry.ty) {
            return Err(Error::Encode(
                "System.Account holds no balance in this runtime".into(),
            ));
        }
        if self.read(&entry).is_some() {
            return Err(Error::OperationFailed("the account already exists".into()));
        }
        let issued = match self.read(&issuance) {
            Some(bytes) => unsigned(&bytes)
                .ok_or_else(|| Error::Decode("Balances.TotalIssuance is not an integer".into()))?,
            None => 0,
        };
        // What fits the issuance fits the account, a balance of the same type.
        let issued = issued
            .checked_add(free)
            .filter(|issued| self.fits(issuance.ty, *issued))
            .ok_or_else(|| Error::OperationFailed("the total issuance would overflow".into()))?;

        // Every integer as 128 bits: the registry narrows it to the runtime's.
        let n = DynValue::U128;
        let info = DynValue::obj(&[
            ("nonce", n(0)),
            ("consumers", n(0)),
            ("providers", n(1)),
            ("sufficients", n(0)),
            (
                "data",
                DynValue::obj(&[
                    ("free", n(free)),
                    ("reserved", n(0)),
                    ("frozen", n(0)),
                    ("flags", n(NEW_LOGIC)),
                ]),
            ),
        ]);
        let mut diff = Diff::default();
        diff.insert(entry.key(), self.encode(&entry, &info)?);
        diff.insert(issuance.key(), self.encode(&issuance, &n(issued))?);
        self.fork.borrow_mut().set_storage(diff).map_err(node)
    }

    /// The head's `Timestamp.Now`: milliseconds since the Unix epoch.
    pub fn timestamp(&self) -> Result<u64> {
        let now = self.entry("Timestamp", "Now", &[])?;
        let bytes = self
            .read(&now)
            .ok_or_else(|| Error::Decode("the head has no timestamp".into()))?;
        unsigned(&bytes)
            .and_then(|now| u64::try_from(now).ok())
            .ok_or_else(|| Error::Decode("Timestamp.Now is not a 64-bit integer".into()))
    }

    /// Build a block that lands `relay_blocks` relay chain blocks after the
    /// head, and never fewer than one. A runtime whose clock is the relay
    /// chain sees that much time pass, [`SLOT_DURATION_MS`] a block. A jump
    /// already asked of the fork with `time_travel` is added to it.
    ///
    /// What the runtime does with a long gap is its own: a scheduler that
    /// follows the relay chain serves the skipped agendas some per block, so
    /// what was scheduled inside the gap runs over the following blocks, not
    /// in this one.
    ///
    /// [`SLOT_DURATION_MS`]: crate::fork::SLOT_DURATION_MS
    pub fn advance(&self, relay_blocks: u32) -> Result<()> {
        let mut fork = self.fork.borrow_mut();
        fork.time_travel(relay_blocks);
        fork.new_block().map_err(node)?;
        Ok(())
    }

    fn entry(
        &self,
        pallet: &str,
        item: &str,
        keys: &[alloc::string::String],
    ) -> Result<StorageKey> {
        let meta = self
            .metadata
            .pallet_by_name(pallet)
            .ok_or_else(|| Error::PalletNotFound(pallet.into()))?;
        StorageKey::build_with_registry(&self.metadata.registry, meta, item, keys)
    }

    /// Whether the value of `System.Account` has the `data` of
    /// pallet-balances: a struct, where a runtime without it has a unit.
    fn keeps_balances(&self, info: TypeId) -> bool {
        let registry = &self.metadata.registry;
        let Some(TypeDef::Struct(fields)) = registry.resolve(info) else {
            return false;
        };
        fields
            .iter()
            .find(|field| field.name == "data")
            .is_some_and(|data| matches!(registry.resolve(data.ty), Some(TypeDef::Struct(_))))
    }

    /// Whether `value` fits the unsigned integer type `ty`.
    fn fits(&self, mut ty: TypeId, value: u128) -> bool {
        let registry = &self.metadata.registry;
        let bits = loop {
            match registry.resolve(ty) {
                Some(TypeDef::StructNewType(inner)) => ty = inner,
                Some(TypeDef::U8) => break 8,
                Some(TypeDef::U16) => break 16,
                Some(TypeDef::U32) => break 32,
                Some(TypeDef::U64) => break 64,
                Some(TypeDef::U128) => break 128,
                _ => return false,
            }
        };
        value <= u128::MAX >> (128 - bits)
    }

    fn read(&self, entry: &StorageKey) -> Option<alloc::vec::Vec<u8>> {
        let fork = self.fork.borrow();
        fork.storage(fork.head_index(), None, &entry.key())
    }

    fn encode(&self, entry: &StorageKey, value: &DynValue) -> Result<alloc::vec::Vec<u8>> {
        scales::to_vec_with_info(value, Some((&self.metadata.registry, entry.ty)))
            .map_err(|error| Error::Encode(error.to_string()))
    }
}

/// A little-endian unsigned integer of up to 128 bits.
fn unsigned(bytes: &[u8]) -> Option<u128> {
    let mut wide = [0u8; 16];
    wide.get_mut(..bytes.len())?.copy_from_slice(bytes);
    Some(u128::from_le_bytes(wide))
}

fn node(error: crate::fork::Error) -> Error {
    Error::Node(error.to_string())
}
