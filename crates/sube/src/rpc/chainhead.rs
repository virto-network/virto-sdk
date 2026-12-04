//! ChainHead v1 session manager.
//!
//! Manages a `chainHead_v1_follow` subscription and provides high-level
//! methods for storage queries, runtime calls, and block tracking.
//!
//! Pin strategy: we only keep the latest finalized block pinned.
//! Between operations we drain queued events and unpin everything
//! except the current finalized block.

use alloc::{collections::BTreeMap, collections::VecDeque, format, string::String, vec::Vec};

use codec::Decode;

use super::{
    Rpc, RpcSubscription, extract_json_object, extract_json_str, extract_json_string,
    result_as_str, to_hex,
};
use crate::BlockHash;
use crate::meta::{self, Metadata};
use crate::prelude::*;

/// A chain event visible to users — new blocks, finalization, best block changes.
#[derive(Debug, Clone)]
pub enum ChainEvent {
    /// A new block was imported.
    NewBlock {
        hash: BlockHash,
        parent: BlockHash,
        number: u64,
        /// True if the runtime was upgraded in this block.
        is_new_runtime: bool,
    },
    /// The best (head) block changed.
    BestBlock { hash: BlockHash },
    /// One or more blocks were finalized.
    Finalized {
        /// Block hashes that were finalized (in order).
        hashes: Vec<BlockHash>,
        /// Block hashes that were pruned (fork branches).
        pruned: Vec<BlockHash>,
    },
}

/// Decoded block header fields.
#[derive(Debug, Clone)]
pub struct BlockHeader {
    pub parent_hash: BlockHash,
    pub number: u64,
    pub state_root: [u8; 32],
    pub extrinsics_root: [u8; 32],
}

/// A chainHead session that manages a `chainHead_v1_follow` subscription.
pub struct ChainHead<R> {
    rpc: R,
    follow_sub_id: String,
    /// The latest finalized block, kept pinned. `None` until the node
    /// reports one.
    finalized_hash: Option<BlockHash>,
    /// The best block the node reported last, `None` until it reports one.
    /// It stays pinned: a block is unpinned once pruned or finalized past.
    best_hash: Option<BlockHash>,
    genesis_hash: BlockHash,
    /// Accumulates storage items for in-progress operations.
    storage_accum: BTreeMap<String, Vec<StorageItem>>,
    /// Block hashes that are pinned on the server but we don't need.
    /// Unpinned lazily in bulk before each operation.
    pending_unpin: Vec<BlockHash>,
    /// Set when the follow subscription stopped, or when a follow event
    /// that pins or unpins blocks could not be read. Only
    /// `prepare_operation` acts on it: it follows the chain again before
    /// the next storage read or runtime call, at the finalized block or at
    /// an explicit hash. `header`, `next_chain_event` and archive reads do
    /// not.
    needs_refollow: bool,
    /// A block kept pinned even when it is queued for unpinning, e.g. a
    /// transaction's block while its events are read.
    held: Option<BlockHash>,
    /// User-visible events buffered during internal operations.
    event_queue: VecDeque<ChainEvent>,
}

/// Result from a chainHead operation.
enum OperationResult {
    StorageItems(Vec<StorageItem>),
    CallDone(String),
    /// The node's `operationError`: the operation ran and failed, as a
    /// runtime call of a function the runtime does not have.
    Refused(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct StorageItem {
    pub key: String,
    pub value: Option<String>,
}

// --- Follow event types ---

/// Parsed follow event — block hashes are decoded, other string values
/// borrow from the JSON input. Consumed immediately; values that must
/// outlive the JSON are cloned at the call site.
#[derive(Debug)]
enum FollowEvent<'a> {
    Initialized {
        finalized_block_hashes: Vec<BlockHash>,
    },
    NewBlock {
        block_hash: BlockHash,
        parent_block_hash: BlockHash,
        has_new_runtime: bool,
    },
    BestBlockChanged {
        best_block_hash: BlockHash,
    },
    Finalized {
        finalized_block_hashes: Vec<BlockHash>,
        pruned_block_hashes: Vec<BlockHash>,
    },
    Stop,
    OperationCallDone {
        operation_id: &'a str,
        output: &'a str,
    },
    OperationStorageItems {
        operation_id: &'a str,
        items: Vec<StorageItem>,
    },
    OperationStorageDone {
        operation_id: &'a str,
    },
    OperationError {
        operation_id: &'a str,
        error: &'a str,
    },
    OperationInaccessible {
        operation_id: &'a str,
    },
    OperationWaitingForContinue {
        operation_id: &'a str,
    },
}

/// Deserialize storage items from a JSON `"items":[...]` array.
///
/// Each item is `{"key":"0x...","value":"0x..."}` with optional value.
fn parse_storage_items(json: &str) -> Vec<StorageItem> {
    let arr = match extract_json_object(json, "\"items\":") {
        Some(a) => a,
        None => return Vec::new(),
    };
    let arr = arr.trim();
    if !arr.starts_with('[') || !arr.ends_with(']') {
        return Vec::new();
    }
    // Each item is a simple flat object with "key" and optional "value".
    // We find each {...} and extract fields with the standard helper.
    let mut items = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, ch) in arr.char_indices() {
        match ch {
            '{' => {
                if depth == 0 {
                    start = i;
                }
                depth += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let obj = &arr[start..=i];
                    let key = extract_json_string(obj, "\"key\":\"").unwrap_or_default();
                    let value = extract_json_string(obj, "\"value\":\"");
                    items.push(StorageItem { key, value });
                }
            }
            _ => {}
        }
    }
    items
}

/// A block hash as a node sends it: `0x` and 64 hex digits, in either case.
fn parse_block_hash(field: &str, text: &str) -> crate::Result<BlockHash> {
    let mut hash = [0u8; 32];
    text.strip_prefix("0x")
        .and_then(|digits| hex::decode_to_slice(digits, &mut hash).ok())
        .ok_or_else(|| crate::Error::Decode(format!("{field} is not a 32-byte hex hash")))?;
    Ok(hash)
}

/// The block hashes in `array`, a raw JSON array whose every element must
/// be a block hash string.
fn parse_hash_array(array: &str, field: &str) -> crate::Result<Vec<BlockHash>> {
    let not_hashes = || crate::Error::Decode(format!("{field} is not an array of block hashes"));
    let inner = array
        .trim()
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .ok_or_else(not_hashes)?
        .trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    // A block hash has no comma, so any element that holds one fails below.
    inner
        .split(',')
        .map(|element| {
            let hash = element
                .trim()
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
                .ok_or_else(not_hashes)?;
            parse_block_hash(field, hash)
        })
        .collect()
}

/// The block hashes in the required array field `field` of `json`.
fn parse_block_hashes(json: &str, field: &str) -> crate::Result<Vec<BlockHash>> {
    let array = extract_json_object(json, &format!("\"{field}\":"))
        .ok_or_else(|| crate::Error::Decode(format!("missing {field}")))?;
    parse_hash_array(&array, field)
}

/// The block hash in the JSON string field after `marker`.
fn json_block_hash(json: &str, marker: &str, field: &str) -> crate::Result<BlockHash> {
    let hash = extract_json_str(json, marker)
        .ok_or_else(|| crate::Error::Decode(format!("missing {field}")))?;
    parse_block_hash(field, hash)
}

/// Whether a follow event pins or unpins blocks, so that missing it leaves
/// a session's pins unknown. `bestBlockChanged` does neither.
fn is_block_event(json: &str) -> bool {
    matches!(
        extract_json_str(json, "\"event\":\""),
        Some("initialized" | "newBlock" | "finalized")
    )
}

fn parse_follow_event(json: &str) -> Result<FollowEvent<'_>, crate::Error> {
    let event = extract_json_str(json, "\"event\":\"")
        .ok_or_else(|| crate::Error::Decode("missing event field".into()))?;
    match event {
        "initialized" => {
            let finalized_block_hashes = parse_block_hashes(json, "finalizedBlockHashes")?;
            if finalized_block_hashes.is_empty() {
                return Err(crate::Error::Decode(
                    "initialized event has no finalizedBlockHashes".into(),
                ));
            }
            Ok(FollowEvent::Initialized {
                finalized_block_hashes,
            })
        }
        "newBlock" => Ok(FollowEvent::NewBlock {
            block_hash: json_block_hash(json, "\"blockHash\":\"", "blockHash")?,
            parent_block_hash: json_block_hash(json, "\"parentBlockHash\":\"", "parentBlockHash")?,
            has_new_runtime: json.contains("\"newRuntime\":")
                && !json.contains("\"newRuntime\":null"),
        }),
        "bestBlockChanged" => Ok(FollowEvent::BestBlockChanged {
            best_block_hash: json_block_hash(json, "\"bestBlockHash\":\"", "bestBlockHash")?,
        }),
        "finalized" => Ok(FollowEvent::Finalized {
            finalized_block_hashes: parse_block_hashes(json, "finalizedBlockHashes")?,
            pruned_block_hashes: parse_block_hashes(json, "prunedBlockHashes")?,
        }),
        "stop" => Ok(FollowEvent::Stop),
        "operationCallDone" => Ok(FollowEvent::OperationCallDone {
            operation_id: extract_json_str(json, "\"operationId\":\"")
                .ok_or_else(|| crate::Error::Decode("missing operationId".into()))?,
            output: extract_json_str(json, "\"output\":\"")
                .ok_or_else(|| crate::Error::Decode("missing output".into()))?,
        }),
        "operationStorageItems" => Ok(FollowEvent::OperationStorageItems {
            operation_id: extract_json_str(json, "\"operationId\":\"")
                .ok_or_else(|| crate::Error::Decode("missing operationId".into()))?,
            items: parse_storage_items(json),
        }),
        "operationStorageDone" => Ok(FollowEvent::OperationStorageDone {
            operation_id: extract_json_str(json, "\"operationId\":\"")
                .ok_or_else(|| crate::Error::Decode("missing operationId".into()))?,
        }),
        "operationError" => Ok(FollowEvent::OperationError {
            operation_id: extract_json_str(json, "\"operationId\":\"")
                .ok_or_else(|| crate::Error::Decode("missing operationId".into()))?,
            error: extract_json_str(json, "\"error\":\"").unwrap_or("unknown error"),
        }),
        "operationInaccessible" => Ok(FollowEvent::OperationInaccessible {
            operation_id: extract_json_str(json, "\"operationId\":\"")
                .ok_or_else(|| crate::Error::Decode("missing operationId".into()))?,
        }),
        "operationWaitingForContinue" => Ok(FollowEvent::OperationWaitingForContinue {
            operation_id: extract_json_str(json, "\"operationId\":\"")
                .ok_or_else(|| crate::Error::Decode("missing operationId".into()))?,
        }),
        other => Err(crate::Error::Decode(format!(
            "unknown follow event: {other}"
        ))),
    }
}

#[derive(Debug)]
enum OperationStarted<'a> {
    Started { operation_id: &'a str },
    LimitReached,
}

fn parse_operation_started(json: &str) -> Result<OperationStarted<'_>, crate::Error> {
    let result = extract_json_str(json, "\"result\":\"")
        .ok_or_else(|| crate::Error::Decode("missing result in operation response".into()))?;
    match result {
        "started" => Ok(OperationStarted::Started {
            operation_id: extract_json_str(json, "\"operationId\":\"")
                .ok_or_else(|| crate::Error::Decode("missing operationId".into()))?,
        }),
        "limitReached" => Ok(OperationStarted::LimitReached),
        other => Err(crate::Error::Decode(format!(
            "unknown operation result: {other}"
        ))),
    }
}

// --- Archive storage event types ---

/// An `archive_v1_storageEvent`: one `storage` event per item, then
/// `storageDone`.
#[derive(Debug)]
enum ArchiveStorageEvent<'a> {
    Storage(StorageItem),
    Done,
    Error { error: &'a str },
}

fn parse_archive_storage_event(json: &str) -> Result<ArchiveStorageEvent<'_>, crate::Error> {
    let event = extract_json_str(json, "\"event\":\"")
        .ok_or_else(|| crate::Error::Decode("missing event field".into()))?;
    match event {
        "storage" => Ok(ArchiveStorageEvent::Storage(StorageItem {
            key: extract_json_string(json, "\"key\":\"")
                .ok_or_else(|| crate::Error::Decode("storage event without a key".into()))?,
            value: extract_json_string(json, "\"value\":\""),
        })),
        "storageDone" => Ok(ArchiveStorageEvent::Done),
        "storageError" => Ok(ArchiveStorageEvent::Error {
            error: extract_json_str(json, "\"error\":\"").unwrap_or("unknown error"),
        }),
        other => Err(crate::Error::Decode(format!(
            "unknown archive event: {other}"
        ))),
    }
}

/// Take the queued unpins, except `held`, which stays queued.
fn take_unpins(pending: &mut Vec<BlockHash>, held: Option<&BlockHash>) -> Vec<BlockHash> {
    let hashes = core::mem::take(pending);
    let Some(held) = held else {
        return hashes;
    };
    // The held block is unpinned by a later flush, once released.
    let (kept, unpin) = hashes.into_iter().partition(|hash| hash == held);
    *pending = kept;
    unpin
}

// --- Transaction watch event types ---

#[derive(Debug, Clone)]
struct TxBlock {
    hash: BlockHash,
    index: u32,
}

#[derive(Debug)]
#[allow(dead_code)]
enum TxEvent<'a> {
    Validated,
    Broadcasted,
    BestChainBlockIncluded { block: Option<TxBlock> },
    Finalized { block: TxBlock },
    Invalid { error: &'a str },
    Dropped { error: &'a str },
    Error { error: &'a str },
}

fn parse_tx_event(json: &str) -> Result<TxEvent<'_>, crate::Error> {
    let event = extract_json_str(json, "\"event\":\"")
        .ok_or_else(|| crate::Error::Decode("missing event field".into()))?;
    match event {
        "validated" => Ok(TxEvent::Validated),
        "broadcasted" => Ok(TxEvent::Broadcasted),
        "bestChainBlockIncluded" => Ok(TxEvent::BestChainBlockIncluded {
            block: parse_tx_block(json)?,
        }),
        "finalized" => Ok(TxEvent::Finalized {
            block: parse_tx_block(json)?
                .ok_or_else(|| crate::Error::Decode("finalized event has no block".into()))?,
        }),
        "invalid" => Ok(TxEvent::Invalid {
            error: extract_json_str(json, "\"error\":\"").unwrap_or("unknown"),
        }),
        "dropped" => Ok(TxEvent::Dropped {
            error: extract_json_str(json, "\"error\":\"").unwrap_or(""),
        }),
        "error" => Ok(TxEvent::Error {
            error: extract_json_str(json, "\"error\":\"").unwrap_or("unknown"),
        }),
        other => Err(crate::Error::Decode(format!("unknown tx event: {other}"))),
    }
}

/// The block a transaction event names, `None` when it names none. A
/// block without a string `hash` or a numeric `index` also reads as
/// `None`; a `hash` string that is not a block hash is an error.
fn parse_tx_block(json: &str) -> crate::Result<Option<TxBlock>> {
    let Some(block) = extract_json_object(json, "\"block\":") else {
        return Ok(None);
    };
    if block == "null" {
        return Ok(None);
    }
    let Some(hash) = extract_json_str(&block, "\"hash\":\"") else {
        return Ok(None);
    };
    let hash = parse_block_hash("transaction block hash", hash)?;
    let Some(index) = extract_json_object(&block, "\"index\":").and_then(|i| i.parse().ok()) else {
        return Ok(None);
    };
    Ok(Some(TxBlock { hash, index }))
}

impl<R> ChainHead<R> {
    /// The JSON-RPC transport this session runs on.
    #[cfg(feature = "fork")]
    pub(crate) fn rpc(&self) -> &R {
        &self.rpc
    }

    /// The pinned finalized block operations run at.
    fn finalized(&self) -> crate::Result<BlockHash> {
        self.finalized_hash
            .ok_or_else(|| crate::Error::Node("no finalized block is pinned".into()))
    }

    /// Note a follow event that doesn't parse. After one that pins or
    /// unpins blocks, `prepare_operation` follows the chain again.
    fn follow_event_unreadable(&mut self, json: &str, error: &crate::Error) {
        log::warn!("follow event: {error}");
        if is_block_event(json) {
            self.needs_refollow = true;
        }
    }

    /// Parse a follow event, failing on one that doesn't parse after
    /// noting it as [`follow_event_unreadable`](Self::follow_event_unreadable) does.
    fn read_follow_event<'a>(&mut self, json: &'a str) -> crate::Result<FollowEvent<'a>> {
        parse_follow_event(json).map_err(|error| {
            self.follow_event_unreadable(json, &error);
            crate::Error::Decode(format!("follow event: {error}"))
        })
    }
}

impl<R: Rpc + RpcSubscription> ChainHead<R> {
    /// Create a new ChainHead session. Fetches genesis hash and starts follow subscription.
    pub async fn new(mut rpc: R) -> crate::Result<Self> {
        let result = rpc
            .rpc("chainSpec_v1_genesisHash", "[]")
            .await
            .map_err(|e| crate::Error::Node(e.to_string()))?;
        let genesis_hex = result_as_str(&result)
            .ok_or_else(|| crate::Error::Decode("genesis hash not a string".into()))?;
        let genesis_hash = parse_block_hash("genesis hash", genesis_hex)?;

        let follow_sub_id = rpc
            .subscribe("chainHead_v1_follow", "[true]")
            .await
            .map_err(|e| crate::Error::Node(format!("follow subscribe failed: {e}")))?;

        let mut ch = ChainHead {
            rpc,
            follow_sub_id,
            finalized_hash: None,
            best_hash: None,
            genesis_hash,
            storage_accum: BTreeMap::new(),
            pending_unpin: Vec::new(),
            needs_refollow: false,
            held: None,
            event_queue: VecDeque::new(),
        };

        ch.wait_initialized().await?;

        Ok(ch)
    }

    /// Poll the subscription until the initialized event arrives.
    async fn wait_initialized(&mut self) -> crate::Result<()> {
        loop {
            let (_, event_json) = self.next_follow_event().await?;
            let event = self.read_follow_event(&event_json)?;

            if let FollowEvent::Initialized {
                finalized_block_hashes,
                ..
            } = event
            {
                if let Some(h) = finalized_block_hashes.last() {
                    self.finalized_hash = Some(*h);
                }
                // Queue unpin for all initialized blocks except the latest finalized
                for h in finalized_block_hashes.iter().rev().skip(1) {
                    self.pending_unpin.push(*h);
                }
                return Ok(());
            }
        }
    }

    /// Wait for the next event on the follow subscription, buffering events
    /// from other subscriptions for later retrieval.
    async fn next_follow_event(&mut self) -> crate::Result<(String, String)> {
        loop {
            let (sub_id, value) = self.rpc.next_event().await.ok_or(crate::Error::Node(
                "subscription closed before receiving event".into(),
            ))?;
            if sub_id == self.follow_sub_id {
                return Ok((sub_id, value));
            }
            // Buffer events from other subscriptions
            self.rpc_rebuffer(sub_id, value);
        }
    }

    /// Put an event back into the transport's buffer for later retrieval.
    fn rpc_rebuffer(&mut self, _sub_id: String, _value: String) {
        // Events from non-follow subscriptions are currently discarded.
        // Archive operations use wait_for_archive_event which handles routing.
        log::trace!("discarding event from non-follow subscription");
    }

    /// Fetch and decode the block header at a pinned block hash.
    pub async fn header(&mut self, block_hash: &BlockHash) -> crate::Result<BlockHeader> {
        let result = self
            .rpc
            .rpc(
                "chainHead_v1_header",
                &format!(r#"["{}","{}"]"#, self.follow_sub_id, to_hex(block_hash)),
            )
            .await
            .map_err(|e| crate::Error::Node(format!("header: {e}")))?;

        let hex: String = result_as_str(&result)
            .map(Into::into)
            .ok_or_else(|| crate::Error::Decode("header response not a string".into()))?;

        decode_header(&hex)
    }

    /// Wait for the next user-visible chain event.
    ///
    /// Drains buffered events first, then reads from the follow subscription.
    /// Internal operation events are handled transparently.
    ///
    /// `NewBlock` events have `number: 0` — call [`header()`](Self::header)
    /// with the hash to get the block number if needed.
    pub async fn next_chain_event(&mut self) -> crate::Result<ChainEvent> {
        if let Some(event) = self.event_queue.pop_front() {
            return Ok(event);
        }
        loop {
            let (sub_id, event_json) = self
                .rpc
                .next_event()
                .await
                .ok_or(crate::Error::SubscriptionClosed)?;

            if sub_id != self.follow_sub_id {
                continue;
            }

            let event = self.read_follow_event(&event_json)?;

            match event {
                FollowEvent::Stop => {
                    self.needs_refollow = true;
                    return Err(crate::Error::SubscriptionClosed);
                }
                // Skip internal operation events
                FollowEvent::OperationStorageItems { .. }
                | FollowEvent::OperationStorageDone { .. }
                | FollowEvent::OperationCallDone { .. }
                | FollowEvent::OperationError { .. }
                | FollowEvent::OperationInaccessible { .. }
                | FollowEvent::OperationWaitingForContinue { .. } => continue,
                other => {
                    self.record_lifecycle_event(other);
                    if let Some(event) = self.event_queue.pop_front() {
                        return Ok(event);
                    }
                }
            }
        }
    }

    /// Return a buffered chain event without blocking.
    pub fn try_next_chain_event(&mut self) -> Option<ChainEvent> {
        self.event_queue.pop_front()
    }

    /// Flush all pending unpins in a single batch RPC call.
    async fn flush_unpins(&mut self) {
        let hashes = take_unpins(&mut self.pending_unpin, self.held.as_ref());
        if hashes.is_empty() {
            return;
        }
        log::debug!("unpinning {} blocks", hashes.len());
        // Build the hash array as a JSON string
        let mut hash_arr = String::from("[");
        for (i, h) in hashes.iter().enumerate() {
            if i > 0 {
                hash_arr.push(',');
            }
            hash_arr.push('"');
            hash_arr.push_str(&to_hex(h));
            hash_arr.push('"');
        }
        hash_arr.push(']');
        let _ = self
            .rpc
            .rpc(
                "chainHead_v1_unpin",
                &format!(r#"["{}",{}]"#, self.follow_sub_id, hash_arr),
            )
            .await;
    }

    /// Record a lifecycle event. Updates internal state, queues unpins,
    /// and buffers user-visible chain events.
    fn record_lifecycle_event(&mut self, event: FollowEvent<'_>) {
        match event {
            FollowEvent::Initialized {
                finalized_block_hashes,
                ..
            } => {
                if let Some(h) = finalized_block_hashes.last() {
                    self.finalized_hash = Some(*h);
                }
            }
            FollowEvent::NewBlock {
                block_hash,
                parent_block_hash,
                has_new_runtime,
            } => {
                self.event_queue.push_back(ChainEvent::NewBlock {
                    hash: block_hash,
                    parent: parent_block_hash,
                    number: 0, // resolved in next_chain_event via header RPC
                    is_new_runtime: has_new_runtime,
                });
                // Don't unpin new blocks — keep them queryable until finalized/pruned
            }
            FollowEvent::Finalized {
                finalized_block_hashes,
                pruned_block_hashes,
            } => {
                // With no finalized hashes the current finalized block stays.
                if !finalized_block_hashes.is_empty()
                    && let Some(old) = self.finalized_hash.take()
                {
                    self.pending_unpin.push(old);
                }
                for h in &pruned_block_hashes {
                    self.pending_unpin.push(*h);
                }
                for h in finalized_block_hashes.iter().rev().skip(1) {
                    self.pending_unpin.push(*h);
                }

                if let Some(new) = finalized_block_hashes.last() {
                    self.finalized_hash = Some(*new);
                    // Remove the new finalized hash from unpin queue — we need it pinned
                    self.pending_unpin.retain(|h| h != new);
                }

                self.event_queue.push_back(ChainEvent::Finalized {
                    hashes: finalized_block_hashes,
                    pruned: pruned_block_hashes,
                });
            }
            FollowEvent::BestBlockChanged { best_block_hash } => {
                self.best_hash = Some(best_block_hash);
                self.event_queue.push_back(ChainEvent::BestBlock {
                    hash: best_block_hash,
                });
            }
            _ => {}
        }
    }

    /// Drain queued events and flush all pending unpins. If the
    /// subscription was stopped or a block event could not be read,
    /// follow the chain again.
    async fn prepare_operation(&mut self) -> crate::Result<()> {
        let mut stopped = false;

        while let Some((sub_id, event_json)) = self.rpc.try_next_event() {
            if sub_id != self.follow_sub_id {
                continue;
            }
            let event = match parse_follow_event(&event_json) {
                Ok(e) => e,
                Err(error) => {
                    self.follow_event_unreadable(&event_json, &error);
                    continue;
                }
            };
            if matches!(event, FollowEvent::Stop) {
                stopped = true;
                break;
            }
            self.record_lifecycle_event(event);
        }

        self.flush_unpins().await;

        if stopped || self.needs_refollow {
            self.needs_refollow = false;
            // Unsubscribe old follow before creating a new one
            let _ = self
                .rpc
                .unsubscribe("chainHead_v1_unfollow", &self.follow_sub_id)
                .await;
            self.follow_sub_id = self
                .rpc
                .subscribe("chainHead_v1_follow", "[true]")
                .await
                .map_err(|e| crate::Error::Node(format!("refollow failed: {e}")))?;
            self.finalized_hash = None;
            self.best_hash = None;
            self.pending_unpin.clear();
            self.wait_initialized().await?;
            self.flush_unpins().await;
        }

        Ok(())
    }

    /// [`prepare_operation`](Self::prepare_operation), then the pinned
    /// finalized block to operate at.
    async fn prepare_at_finalized(&mut self) -> crate::Result<BlockHash> {
        self.prepare_operation().await?;
        self.finalized()
    }

    /// Poll the subscription until we get a result for the given operation,
    /// processing other follow events as side effects.
    async fn wait_for_operation(&mut self, target: &str) -> crate::Result<OperationResult> {
        loop {
            let (sub_id, event_json) = self
                .rpc
                .next_event()
                .await
                .ok_or(crate::Error::SubscriptionClosed)?;

            // Skip events from non-follow subscriptions
            if sub_id != self.follow_sub_id {
                continue;
            }

            let event = self.read_follow_event(&event_json)?;

            match event {
                FollowEvent::Stop => {
                    // The next operation follows the chain again.
                    self.needs_refollow = true;
                    return Err(crate::Error::SubscriptionClosed);
                }
                FollowEvent::OperationStorageItems {
                    operation_id,
                    items,
                } => {
                    let entry = self
                        .storage_accum
                        .entry(operation_id.to_string())
                        .or_default();
                    for item in items {
                        entry.push(item);
                    }
                }
                FollowEvent::OperationStorageDone { operation_id } => {
                    let items = self.storage_accum.remove(operation_id).unwrap_or_default();
                    if operation_id == target {
                        return Ok(OperationResult::StorageItems(items));
                    }
                }
                FollowEvent::OperationCallDone {
                    operation_id,
                    output,
                } => {
                    if operation_id == target {
                        return Ok(OperationResult::CallDone(output.into()));
                    }
                }
                FollowEvent::OperationError {
                    operation_id,
                    error,
                } => {
                    if operation_id == target {
                        return Ok(OperationResult::Refused(error.into()));
                    }
                }
                FollowEvent::OperationInaccessible { operation_id } => {
                    if operation_id == target {
                        return Ok(OperationResult::Error("block inaccessible".into()));
                    }
                }
                FollowEvent::OperationWaitingForContinue { operation_id } => {
                    if operation_id == target {
                        let _ = self
                            .rpc
                            .rpc(
                                "chainHead_v1_continue",
                                &format!(r#"["{}","{}"]"#, self.follow_sub_id, operation_id),
                            )
                            .await;
                    }
                }
                other => self.record_lifecycle_event(other),
            }
        }
    }

    /// Send a storage query at a specific pinned block hash and wait for results.
    async fn storage_at_hash(
        &mut self,
        hash: &BlockHash,
        keys: &[String],
    ) -> crate::Result<Vec<StorageItem>> {
        // Drain buffered events and flush unpins before querying, except
        // the block being queried.
        self.held = Some(*hash);
        let result = match self.prepare_operation().await {
            Ok(_) => self.storage_with_hash(hash, keys).await,
            Err(error) => Err(error),
        };
        self.held = None;
        result
    }

    /// Read storage at `hash`, a block reported by another subscription
    /// (e.g. a transaction watch), keeping it pinned while reading. Falls
    /// back to the archive API, which not every node offers.
    async fn storage_at_reported_block(
        &mut self,
        hash: &BlockHash,
        keys: &[String],
    ) -> crate::Result<Vec<StorageItem>> {
        self.held = Some(*hash);
        let result = self.storage_at_held_block(hash, keys).await;
        self.held = None;
        match result {
            Ok(items) => Ok(items),
            Err(error) => self.archive_storage(hash, keys).await.map_err(|archive| {
                crate::Error::Node(format!("{error}; archive fallback: {archive}"))
            }),
        }
    }

    async fn storage_at_held_block(
        &mut self,
        hash: &BlockHash,
        keys: &[String],
    ) -> crate::Result<Vec<StorageItem>> {
        // Transaction and follow events come on separate subscriptions, so
        // the follow subscription may announce (and pin) the block shortly
        // after the watch reported it.
        const ATTEMPTS: usize = 4;
        let mut attempt = 1;
        loop {
            self.prepare_operation().await?;
            match self.storage_with_hash(hash, keys).await {
                Ok(items) => return Ok(items),
                Err(error) if attempt == ATTEMPTS => return Err(error),
                Err(_) => {
                    attempt += 1;
                    self.next_lifecycle_event().await?;
                }
            }
        }
    }

    /// Wait for and record the next follow event.
    async fn next_lifecycle_event(&mut self) -> crate::Result<()> {
        let (_, event_json) = self.next_follow_event().await?;
        match self.read_follow_event(&event_json)? {
            FollowEvent::Stop => self.needs_refollow = true,
            event => self.record_lifecycle_event(event),
        }
        Ok(())
    }

    /// Send a storage query and wait for results.
    async fn storage(&mut self, keys: &[String]) -> crate::Result<Vec<StorageItem>> {
        let hash = self.prepare_at_finalized().await?;
        self.storage_with_hash(&hash, keys).await
    }

    /// Query storage at a given block hash (must be pinned).
    async fn storage_with_hash(
        &mut self,
        hash: &BlockHash,
        keys: &[String],
    ) -> crate::Result<Vec<StorageItem>> {
        let mut items_json = String::from("[");
        for (i, k) in keys.iter().enumerate() {
            if i > 0 {
                items_json.push(',');
            }
            items_json.push_str(&format!(r#"{{"key":"{}","type":"value"}}"#, k));
        }
        items_json.push(']');

        let result = self
            .rpc
            .rpc(
                "chainHead_v1_storage",
                &format!(
                    r#"["{}","{}",{},null]"#,
                    self.follow_sub_id,
                    to_hex(hash),
                    items_json
                ),
            )
            .await
            .map_err(|e| crate::Error::Node(e.to_string()))?;

        let started = parse_operation_started(&result)
            .map_err(|e| crate::Error::Node(format!("bad storage response: {e}")))?;

        match started {
            OperationStarted::Started { operation_id } => {
                match self.wait_for_operation(operation_id).await? {
                    OperationResult::StorageItems(items) => Ok(items),
                    OperationResult::Error(e) | OperationResult::Refused(e) => {
                        Err(crate::Error::Node(e))
                    }
                    _ => Err(crate::Error::Node("unexpected result".into())),
                }
            }
            OperationStarted::LimitReached => Err(crate::Error::Node(
                "chainHead operation limit reached".into(),
            )),
        }
    }

    /// Query storage using descendantsValues type.
    async fn storage_descendants(&mut self, prefix: &str) -> crate::Result<Vec<StorageItem>> {
        let hash = self.prepare_at_finalized().await?;
        let items_json = format!(r#"[{{"key":"{}","type":"descendantsValues"}}]"#, prefix);

        let result = self
            .rpc
            .rpc(
                "chainHead_v1_storage",
                &format!(
                    r#"["{}","{}",{},null]"#,
                    self.follow_sub_id,
                    to_hex(&hash),
                    items_json
                ),
            )
            .await
            .map_err(|e| crate::Error::Node(e.to_string()))?;

        let started = parse_operation_started(&result)
            .map_err(|e| crate::Error::Node(format!("bad storage response: {e}")))?;

        match started {
            OperationStarted::Started { operation_id } => {
                match self.wait_for_operation(operation_id).await? {
                    OperationResult::StorageItems(items) => Ok(items),
                    OperationResult::Error(e) | OperationResult::Refused(e) => {
                        Err(crate::Error::Node(e))
                    }
                    _ => Err(crate::Error::Node("unexpected result".into())),
                }
            }
            OperationStarted::LimitReached => Err(crate::Error::Node(
                "chainHead operation limit reached".into(),
            )),
        }
    }

    /// Execute a runtime call at a specific pinned block hash.
    pub async fn runtime_call_at(
        &mut self,
        block_hash: &BlockHash,
        function: &str,
        call_data: &str,
    ) -> crate::Result<Vec<u8>> {
        self.prepare_operation().await?;
        self.runtime_call_with_hash(block_hash, function, call_data)
            .await
    }

    /// Execute a runtime call at the current finalized block.
    async fn runtime_call(&mut self, function: &str, call_data: &str) -> crate::Result<Vec<u8>> {
        let hash = self.prepare_at_finalized().await?;
        self.runtime_call_with_hash(&hash, function, call_data)
            .await
    }

    async fn runtime_call_with_hash(
        &mut self,
        hash: &BlockHash,
        function: &str,
        call_data: &str,
    ) -> crate::Result<Vec<u8>> {
        self.runtime_call_outcome(hash, function, call_data)
            .await?
            .map_err(crate::Error::Node)
    }

    /// A runtime call's output, or `Ok(Err(..))` with the node's message
    /// when the call ran and failed (`operationError`), as a call of a
    /// function the runtime does not have does. Any other failure, of the
    /// transport or the node, is an `Err`.
    async fn runtime_call_outcome(
        &mut self,
        hash: &BlockHash,
        function: &str,
        call_data: &str,
    ) -> crate::Result<core::result::Result<Vec<u8>, String>> {
        let result = self
            .rpc
            .rpc(
                "chainHead_v1_call",
                &format!(
                    r#"["{}","{}","{}","{}"]"#,
                    self.follow_sub_id,
                    to_hex(hash),
                    function,
                    call_data
                ),
            )
            .await
            .map_err(|e| crate::Error::Node(e.to_string()))?;

        let started = parse_operation_started(&result)
            .map_err(|e| crate::Error::Node(format!("bad call response: {e}")))?;

        match started {
            OperationStarted::Started { operation_id } => {
                match self.wait_for_operation(operation_id).await? {
                    OperationResult::CallDone(hex_output) => {
                        hex::decode(hex_output.trim_start_matches("0x"))
                            .map(Ok)
                            .map_err(|_| crate::Error::Decode("runtime call hex decode".into()))
                    }
                    OperationResult::Refused(e) => Ok(Err(e)),
                    OperationResult::Error(e) => Err(crate::Error::Node(e)),
                    _ => Err(crate::Error::Node("unexpected result".into())),
                }
            }
            OperationStarted::LimitReached => Err(crate::Error::Node(
                "chainHead operation limit reached".into(),
            )),
        }
    }

    // --- Archive API methods ---

    /// Resolve a block number to a block hash via `archive_v1_hashByHeight`.
    async fn archive_hash_by_height(&mut self, height: u64) -> crate::Result<BlockHash> {
        let result = self
            .rpc
            .rpc("archive_v1_hashByHeight", &format!("[{}]", height))
            .await
            .map_err(|e| crate::Error::Node(format!("archive_v1_hashByHeight: {e}")))?;

        // An array of hashes (usually one for the canonical chain), empty
        // or `null` when there is no block at that height.
        if result.trim() == "null" {
            return Err(crate::Error::BadBlockNumber);
        }
        parse_hash_array(&result, "archive_v1_hashByHeight result")?
            .into_iter()
            .next()
            .ok_or(crate::Error::BadBlockNumber)
    }

    /// Query storage at a historical block via `archive_v1_storage` (subscription-based).
    async fn archive_storage(
        &mut self,
        block_hash: &BlockHash,
        keys: &[String],
    ) -> crate::Result<Vec<StorageItem>> {
        let mut items_json = String::from("[");
        for (i, k) in keys.iter().enumerate() {
            if i > 0 {
                items_json.push(',');
            }
            items_json.push_str(&format!(r#"{{"key":"{}","type":"value"}}"#, k));
        }
        items_json.push(']');

        let archive_sub_id = self
            .rpc
            .subscribe(
                "archive_v1_storage",
                &format!(r#"["{}",{}]"#, to_hex(block_hash), items_json),
            )
            .await
            .map_err(|e| crate::Error::Node(format!("archive_v1_storage: {e}")))?;

        self.wait_for_archive_storage(&archive_sub_id).await
    }

    /// Wait for archive storage events, routing follow events to lifecycle handling.
    async fn wait_for_archive_storage(
        &mut self,
        archive_sub_id: &str,
    ) -> crate::Result<Vec<StorageItem>> {
        let mut result_items = Vec::new();

        loop {
            let (sub_id, event_json) = self
                .rpc
                .next_event()
                .await
                .ok_or(crate::Error::SubscriptionClosed)?;

            if sub_id == archive_sub_id {
                let event = parse_archive_storage_event(&event_json)
                    .map_err(|e| crate::Error::Decode(format!("archive event: {e}")))?;

                match event {
                    ArchiveStorageEvent::Storage(item) => result_items.push(item),
                    ArchiveStorageEvent::Done => return Ok(result_items),
                    ArchiveStorageEvent::Error { error } => {
                        return Err(crate::Error::Node(format!("archive storage: {error}")));
                    }
                }
            } else if sub_id == self.follow_sub_id {
                // Process follow events that arrive while waiting for archive results
                match parse_follow_event(&event_json) {
                    Ok(FollowEvent::Stop) => self.needs_refollow = true,
                    Ok(other) => self.record_lifecycle_event(other),
                    Err(error) => self.follow_event_unreadable(&event_json, &error),
                }
            }
            // Events from unknown subscriptions are discarded
        }
    }
}

// --- Public query-at-hash ---

/// Decode a SCALE-encoded block header from hex.
fn decode_header(hex: &str) -> crate::Result<BlockHeader> {
    let bytes = hex::decode(hex.trim_start_matches("0x"))
        .map_err(|_| crate::Error::Decode("header hex".into()))?;
    let mut cursor = &bytes[..];

    // parent_hash: 32 bytes
    if cursor.len() < 32 {
        return Err(crate::Error::Decode(
            "header too short for parent_hash".into(),
        ));
    }
    let mut parent_hash = [0u8; 32];
    parent_hash.copy_from_slice(&cursor[..32]);
    cursor = &cursor[32..];

    // number: Compact<u64>
    let number = <codec::Compact<u64>>::decode(&mut cursor)
        .map_err(|_| crate::Error::Decode("header block number".into()))?
        .0;

    // state_root: 32 bytes
    if cursor.len() < 32 {
        return Err(crate::Error::Decode(
            "header too short for state_root".into(),
        ));
    }
    let mut state_root = [0u8; 32];
    state_root.copy_from_slice(&cursor[..32]);
    cursor = &cursor[32..];

    // extrinsics_root: 32 bytes
    if cursor.len() < 32 {
        return Err(crate::Error::Decode(
            "header too short for extrinsics_root".into(),
        ));
    }
    let mut extrinsics_root = [0u8; 32];
    extrinsics_root.copy_from_slice(&cursor[..32]);

    Ok(BlockHeader {
        parent_hash,
        number,
        state_root,
        extrinsics_root,
    })
}

impl<R: Rpc + RpcSubscription> ChainHead<R> {
    /// Query storage items at a specific block hash (must be a pinned hash
    /// from a recent `NewBlock` event that hasn't been finalized/pruned yet).
    pub async fn get_storage_at_hash(
        &mut self,
        block_hash: &BlockHash,
        keys: Vec<crate::RawKey>,
    ) -> crate::Result<Vec<(crate::RawKey, Option<crate::RawValue>)>> {
        let hex_keys: Vec<String> = keys.iter().map(|k| to_hex(k)).collect();
        let items = self.storage_at_hash(block_hash, &hex_keys).await?;
        decode_storage_items(&keys, &items)
    }

    /// Why the runtime refuses `ext`, if it does and can be asked: at the
    /// best block, which is where a node validates what it is sent, or at
    /// the finalized one when the best block is unknown or cannot be asked.
    async fn validity_error(&mut self, ext: &[u8]) -> Option<crate::ValidityError> {
        self.prepare_operation().await.ok()?;
        let finalized = self.finalized_hash;
        let mut output = None;
        if let Some(best) = self.best_hash
            && Some(best) != finalized
        {
            output = self.validate_at(&best, ext).await;
        }
        if output.is_none()
            && let Some(finalized) = finalized
        {
            output = self.validate_at(&finalized, ext).await;
        }
        match output?.split_first() {
            Some((1, error)) => crate::ValidityError::decode(error),
            _ => None,
        }
    }

    /// What `TaggedTransactionQueue_validate_transaction` answers for `ext`
    /// at the block `at`, if it can be asked there.
    async fn validate_at(&mut self, at: &BlockHash, ext: &[u8]) -> Option<Vec<u8>> {
        // validate_transaction(TransactionSource::External, extrinsic, at)
        let mut input = vec![2u8];
        input.extend_from_slice(ext);
        input.extend_from_slice(at);
        self.runtime_call_with_hash(
            at,
            "TaggedTransactionQueue_validate_transaction",
            &to_hex(&input),
        )
        .await
        .ok()
    }

    async fn watch_transaction(
        &mut self,
        ext: &[u8],
        wait_for: crate::WaitFor,
    ) -> crate::Result<crate::TransactionReceipt> {
        let hex = to_hex(ext);
        let sub_id = self
            .rpc
            .subscribe(
                "transactionWatch_v1_submitAndWatch",
                &format!(r#"["{}"]"#, hex),
            )
            .await
            .map_err(|e| crate::Error::Node(format!("tx watch: {e}")))?;

        let mut receipt = crate::TransactionReceipt::default();

        loop {
            let (event_sub_id, event_json) = self
                .rpc
                .next_event()
                .await
                .ok_or(crate::Error::SubscriptionClosed)?;

            if event_sub_id == sub_id {
                let event = parse_tx_event(&event_json)
                    .map_err(|e| crate::Error::Decode(format!("tx event: {e}")))?;
                match event {
                    TxEvent::BestChainBlockIncluded { block: Some(block) } => {
                        receipt.best_block_hash = Some(block.hash);
                        receipt.extrinsic_index = Some(block.index);
                        if matches!(wait_for, crate::WaitFor::BestBlock) {
                            return Ok(receipt);
                        }
                    }
                    TxEvent::BestChainBlockIncluded { block: None } => {
                        // A previous best-chain inclusion was retracted.
                        receipt.best_block_hash = None;
                        receipt.extrinsic_index = None;
                    }
                    TxEvent::Finalized { block } => {
                        receipt.finalized_block_hash = Some(block.hash);
                        receipt.extrinsic_index = Some(block.index);
                        return Ok(receipt);
                    }
                    TxEvent::Invalid { error } => {
                        return Err(crate::Error::TransactionInvalid {
                            reason: error.into(),
                            validity: None,
                        });
                    }
                    TxEvent::Dropped { error } => {
                        return Err(crate::Error::OperationFailed(format!(
                            "tx dropped: {error}"
                        )));
                    }
                    TxEvent::Error { error } => {
                        return Err(crate::Error::OperationFailed(format!("tx error: {error}")));
                    }
                    TxEvent::Validated | TxEvent::Broadcasted => {}
                }
            } else if event_sub_id == self.follow_sub_id {
                match parse_follow_event(&event_json) {
                    Ok(FollowEvent::Stop) => self.needs_refollow = true,
                    Ok(other) => self.record_lifecycle_event(other),
                    Err(error) => self.follow_event_unreadable(&event_json, &error),
                }
            }
        }
    }
}

fn decode_storage_items(
    keys: &[crate::RawKey],
    items: &[StorageItem],
) -> crate::Result<Vec<(crate::RawKey, Option<crate::RawValue>)>> {
    let mut result = Vec::new();
    for key in keys {
        let search_key = hex::encode(key);
        let value = items
            .iter()
            .find(|item| item.key.trim_start_matches("0x") == search_key)
            .and_then(|item| {
                item.value
                    .as_ref()
                    .map(|v| hex::decode(v.trim_start_matches("0x")).unwrap_or_default())
            });
        result.push((key.clone(), value));
    }
    Ok(result)
}

// --- Backend implementation ---

impl<R: Rpc + RpcSubscription> crate::Backend for ChainHead<R> {
    async fn runtime_version(&mut self) -> crate::Result<(u32, u32)> {
        let output = self.runtime_call("Core_version", "0x").await?;
        decode_runtime_version(&output)
            .ok_or_else(|| crate::Error::Decode("Core_version result".into()))
    }

    async fn get_storage_items(
        &mut self,
        keys: Vec<crate::RawKey>,
        block: Option<u32>,
    ) -> crate::Result<Vec<(crate::RawKey, Option<crate::RawValue>)>> {
        let hex_keys: Vec<String> = keys.iter().map(|k| to_hex(k)).collect();

        let items = match block {
            None => self.storage(&hex_keys).await?,
            Some(n) => {
                let hash = self.archive_hash_by_height(n as u64).await?;
                self.archive_storage(&hash, &hex_keys).await?
            }
        };

        decode_storage_items(&keys, &items)
    }

    async fn get_keys_paged(
        &mut self,
        from: crate::RawKey,
        _size: u16,
        _to: Option<crate::RawKey>,
    ) -> crate::Result<Vec<crate::RawKey>> {
        let prefix = to_hex(&from);

        let items = self.storage_descendants(&prefix).await?;

        items
            .into_iter()
            .map(|item| {
                hex::decode(item.key.trim_start_matches("0x"))
                    .map_err(|_| crate::Error::Decode("hex decode failed".into()))
            })
            .collect()
    }

    async fn inspect_transaction(
        &mut self,
        ext: &crate::EncodedExtrinsic,
    ) -> crate::Result<crate::TransactionReport> {
        let mut report = crate::TransactionReport::default();

        // TransactionPaymentApi::query_info(Extrinsic, u32).
        let mut payment_input = ext.bytes.clone();
        let encoded_len = u32::try_from(ext.bytes.len())
            .map_err(|_| crate::Error::Encode("extrinsic too large".into()))?;
        payment_input.extend_from_slice(&encoded_len.to_le_bytes());
        match self
            .runtime_call("TransactionPaymentApi_query_info", &to_hex(&payment_input))
            .await
        {
            Ok(output) => match decode_dispatch_info(&output) {
                Some((weight, partial_fee)) => {
                    report.weight = Some(weight);
                    report.partial_fee = Some(partial_fee);
                }
                None => report
                    .warnings
                    .push("transaction-payment API returned an unknown result shape".into()),
            },
            Err(error) => report
                .warnings
                .push(format!("transaction-payment API unavailable: {error}")),
        }

        // TaggedTransactionQueue::validate_transaction(
        //   TransactionSource::External, Extrinsic, checkpoint_hash
        // ).
        let mut validity_input = vec![2u8];
        validity_input.extend_from_slice(&ext.bytes);
        validity_input.extend_from_slice(&ext.checkpoint_hash);
        match self
            .runtime_call(
                "TaggedTransactionQueue_validate_transaction",
                &to_hex(&validity_input),
            )
            .await
        {
            Ok(output) if output.first() == Some(&0) => {
                report.validity = Some(crate::TransactionValidity::Valid)
            }
            Ok(output) if output.first() == Some(&1) => {
                report.validity = Some(crate::TransactionValidity::Invalid(
                    crate::extrinsic::describe_validity_error(&output[1..]),
                ))
            }
            Ok(_) => {
                report
                    .warnings
                    .push("validation API returned an unknown result shape".into());
            }
            Err(error) => {
                report.validity = None;
                report
                    .warnings
                    .push(format!("validation API unavailable: {error}"));
            }
        }

        Ok(report)
    }

    async fn submit(
        &mut self,
        ext: &[u8],
        wait_for: crate::WaitFor,
        metadata: &Metadata,
    ) -> crate::Result<crate::TransactionReceipt> {
        let mut receipt = match self.watch_transaction(ext, wait_for).await {
            Err(crate::Error::TransactionInvalid { reason, .. }) => {
                let validity = self.validity_error(ext).await;
                return Err(crate::Error::TransactionInvalid { reason, validity });
            }
            watched => watched?,
        };
        let Some(block_hash) = receipt.finalized_block_hash.or(receipt.best_block_hash) else {
            return Ok(receipt);
        };
        let Some(extrinsic_index) = receipt.extrinsic_index else {
            return Ok(receipt);
        };

        let unavailable = |mut receipt: crate::TransactionReceipt, why: String| {
            receipt.events_error = Some(why);
            Ok(receipt)
        };
        let key = match crate::resolve_query(metadata, "system/events") {
            Ok(crate::ResolvedQuery::Storage(key)) => key,
            _ => return unavailable(receipt, "metadata has no System.Events storage".into()),
        };
        let key_bytes = key.key();
        let items = match self
            .storage_at_reported_block(&block_hash, &[to_hex(&key_bytes)])
            .await
        {
            Ok(items) => items,
            Err(error) => {
                return unavailable(receipt, format!("reading System.Events failed: {error}"));
            }
        };
        let Some(raw) = items
            .iter()
            .find(|item| item.key.trim_start_matches("0x") == hex::encode(&key_bytes))
            .and_then(|item| item.value.as_deref())
            .and_then(|value| hex::decode(value.trim_start_matches("0x")).ok())
        else {
            return unavailable(receipt, "System.Events is empty at the block".into());
        };

        let records = scales::Value::new(&raw, key.ty, &metadata.registry);
        let Some(records) = records.sequence_iter() else {
            return unavailable(receipt, "System.Events doesn't decode".into());
        };
        for record in records {
            let Some(phase) = record.field("phase") else {
                continue;
            };
            if phase.variant_name() != Some("ApplyExtrinsic")
                || phase.variant_data().and_then(|value| value.as_u32()) != Some(extrinsic_index)
            {
                continue;
            }

            let Some(event) = record.field("event") else {
                continue;
            };
            let Some(pallet) = event.variant_name() else {
                continue;
            };
            let Some(pallet_event) = event.variant_data() else {
                continue;
            };
            let Some(variant) = pallet_event.variant_name() else {
                continue;
            };

            if pallet.eq_ignore_ascii_case("System") && variant == "ExtrinsicSuccess" {
                receipt.dispatch_outcome = crate::DispatchOutcome::Success;
            } else if pallet.eq_ignore_ascii_case("System") && variant == "ExtrinsicFailed" {
                let error = resolve_dispatch_error(&pallet_event, metadata).unwrap_or_else(|| {
                    scales::to_text(&pallet_event)
                        .ok()
                        .unwrap_or_else(|| "runtime dispatch error".into())
                });
                receipt.dispatch_outcome = crate::DispatchOutcome::Failed(error);
            }

            receipt.events.push(crate::TransactionEvent {
                pallet: pallet.into(),
                variant: variant.into(),
                decoded: scales::to_text(&pallet_event).ok(),
            });
        }

        if matches!(receipt.dispatch_outcome, crate::DispatchOutcome::Unknown) {
            receipt.events_error = Some(format!(
                "no ExtrinsicSuccess or ExtrinsicFailed event for extrinsic {extrinsic_index}"
            ));
        }
        Ok(receipt)
    }

    async fn chain_properties(&mut self) -> crate::Result<crate::ChainProperties> {
        let raw = self
            .rpc
            .rpc("system_properties", "[]")
            .await
            .map_err(|error| crate::Error::Node(error.to_string()))?;
        let ss58_format = property_value(&raw, "ss58Format")
            .and_then(|value| parse_unsigned_values(&value).into_iter().next())
            .and_then(|value| u16::try_from(value).ok());
        let token_symbols = property_value(&raw, "tokenSymbol")
            .map(|value| parse_string_values(&value))
            .unwrap_or_default();
        let token_decimals = property_value(&raw, "tokenDecimals")
            .map(|value| parse_unsigned_values(&value))
            .unwrap_or_default();
        Ok(crate::ChainProperties {
            ss58_format,
            token_symbols,
            token_decimals,
        })
    }

    async fn metadata(&mut self) -> crate::Result<Metadata> {
        let raw = self.fetch_full_metadata().await?;
        meta::from_bytes(&raw)
    }

    async fn block_info(&mut self, at: Option<u32>) -> crate::Result<meta::BlockInfo> {
        match at {
            Some(0) => Ok(meta::BlockInfo {
                number: 0,
                hash: self.genesis_hash,
                parent: self.genesis_hash,
            }),
            None => {
                // Take the follow events already delivered first: blocks
                // finalized since the last operation would otherwise be
                // missed, and a transaction anchored at a stale head.
                let finalized_hash = self.prepare_at_finalized().await?;
                let header = self.header(&finalized_hash).await?;
                Ok(meta::BlockInfo {
                    number: header.number,
                    hash: finalized_hash,
                    parent: header.parent_hash,
                })
            }
            Some(n) => {
                let hash = self.archive_hash_by_height(n as u64).await?;
                Ok(meta::BlockInfo {
                    number: n as u64,
                    hash,
                    parent: hash, // parent not resolved — would need archive_v1_header
                })
            }
        }
    }
}

fn property_value(json: &str, name: &str) -> Option<String> {
    extract_json_object(json, &format!("\"{name}\":"))
}

fn parse_unsigned_values(raw: &str) -> Vec<u32> {
    raw.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .filter_map(|value| value.trim().parse().ok())
        .collect()
}

fn parse_string_values(raw: &str) -> Vec<String> {
    raw.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .filter_map(|value| super::parse_json_string(value.trim()))
        .collect()
}

fn resolve_dispatch_error(failed_event: &scales::Value<'_>, metadata: &Metadata) -> Option<String> {
    let error = failed_event.variant_field_at(0)?;
    let variant = error.variant_name()?;
    if variant != "Module" {
        return Some(variant.into());
    }

    let module = error.variant_field_at(0)?;
    let pallet_index = module
        .field("index")
        .or_else(|| module.field_at(0))?
        .as_u8()?;
    let encoded_error = module.field("error").or_else(|| module.field_at(1))?;
    let error_index = encoded_error
        .array_get(0)
        .and_then(|value| value.as_u8())
        .or_else(|| encoded_error.as_u8())?;
    resolve_module_error(metadata, pallet_index, error_index)
}

fn resolve_module_error(metadata: &Metadata, pallet_index: u8, error_index: u8) -> Option<String> {
    let pallet = metadata
        .pallets
        .iter()
        .find(|pallet| pallet.index == pallet_index)?;
    let errors_ty = pallet.errors_ty?;
    let scales::TypeDef::Variant(errors) = metadata.registry.resolve(errors_ty)? else {
        return None;
    };
    let error = errors.variant(error_index).ok()?;
    Some(format!("{}::{}", pallet.name, error.name()))
}

/// The metadata in the answer of `Metadata_metadata_at_version`, an
/// `Option<OpaqueMetadata>`: `0x00`, or `0x01` and a byte vector with a
/// compact length.
fn opaque_option(output: &[u8]) -> crate::Result<Option<Vec<u8>>> {
    let bad = || crate::Error::Decode("metadata at version: not an Option<OpaqueMetadata>".into());
    let (&tag, mut rest) = output.split_first().ok_or_else(bad)?;
    match tag {
        0 if rest.is_empty() => Ok(None),
        1 => {
            let len = <codec::Compact<u32>>::decode(&mut rest)
                .map_err(|_| bad())?
                .0;
            if usize::try_from(len).ok() != Some(rest.len()) {
                return Err(bad());
            }
            Ok(Some(rest.to_vec()))
        }
        _ => Err(bad()),
    }
}

// --- Two-request metadata fetch helpers ---

impl<R: Rpc + RpcSubscription> ChainHead<R> {
    /// Fetch metadata V15, with the runtime APIs and the extrinsic's address
    /// and signature types. When the runtime refuses
    /// `Metadata_metadata_at_version` (`operationError`, as for a function
    /// it does not have) or has no V15, this is what `Metadata_metadata`
    /// gives. Any other failure is returned: a node that cannot answer now
    /// does not get V14 instead.
    async fn fetch_full_metadata(&mut self) -> crate::Result<Vec<u8>> {
        let hash = self.prepare_at_finalized().await?;
        // The version is a u32, 15 in little endian.
        let answer = self
            .runtime_call_outcome(&hash, "Metadata_metadata_at_version", "0x0f000000")
            .await?;
        match answer {
            Ok(output) => match opaque_option(&output)? {
                Some(metadata) => return Ok(metadata),
                None => log::warn!("the runtime has no metadata V15; loading its default metadata"),
            },
            Err(refusal) => {
                log::warn!("metadata V15 was refused ({refusal}); loading the default metadata");
            }
        }
        self.fetch_raw_metadata().await
    }

    /// Fetch raw metadata bytes, stripping the compact length prefix.
    async fn fetch_raw_metadata(&mut self) -> crate::Result<Vec<u8>> {
        let raw = self.runtime_call("Metadata_metadata", "0x").await?;
        let mut cursor = raw.as_slice();
        let _len = <codec::Compact<u32>>::decode(&mut cursor)
            .map_err(|_| crate::Error::Decode("compact prefix".into()))?;
        Ok(cursor.to_vec())
    }

    /// Scan pallet names from metadata without decoding types.
    pub async fn scan_pallets(&mut self) -> crate::Result<Vec<String>> {
        let raw = self.fetch_raw_metadata().await?;
        let pallets =
            scales::frame::metadata::scan_pallets(&raw).map_err(|_| crate::Error::BadMetadata)?;
        Ok(pallets.into_iter().map(|p| p.name).collect())
    }

    /// Fetch metadata keeping only the specified pallets and their referenced types.
    pub async fn metadata_filtered(&mut self, pallets: &[&str]) -> crate::Result<Metadata> {
        let raw = self.fetch_raw_metadata().await?;
        meta::from_bytes_filtered(&raw, pallets)
    }
}

// --- Streaming metadata (edge backend, memory-constrained) ---

#[cfg(feature = "ws-edge")]
impl<T: embedded_io_async::Read + embedded_io_async::Write> ChainHead<super::edge::Backend<T>> {
    /// Fetch filtered metadata via two streaming passes.
    ///
    /// Pass 1: scan type references + decode pallets (~35KB peak).
    /// Pass 2: decode only needed types (~80KB peak).
    /// Never holds the full metadata blob in memory.
    /// Pass 1: scan pallets from metadata, return needed type IDs + type count.
    /// Drop the connection after this to free heap for pass 2.
    pub async fn metadata_scan_pallets(
        &mut self,
        pallet_filter: &[&str],
    ) -> crate::Result<(alloc::collections::BTreeSet<u32>, u32)> {
        use scales::frame::streaming_metadata;

        log::info!("metadata: pass 1 — scanning pallets");
        self.send_runtime_call("Metadata_metadata", "0x").await?;
        let scan = {
            let mut hex_reader = super::edge::HexFrameReader::new(&mut self.rpc);
            skip_opaque_prefix(&mut hex_reader).await?;
            let result = Box::pin(streaming_metadata::scan_pallets_streaming(
                &mut hex_reader,
                pallet_filter,
            ))
            .await
            .map_err(|e| crate::Error::Decode(alloc::format!("scan: {e}")))?;
            hex_reader.finish().await;
            result
        };
        log::info!(
            "metadata: {} pallets, {} types",
            scan.pallets.len(),
            scan.type_count
        );

        let root = scales::frame::metadata::collect_storage_type_ids(&scan.pallets);
        let mut needed = alloc::collections::BTreeSet::new();
        for id in root {
            needed.insert(id);
        }
        log::info!("metadata: {} root type IDs", needed.len());
        Ok((needed, scan.type_count))
    }

    /// Pass 2+3: decode filtered types and re-decode pallets.
    /// Call on a FRESH connection (after dropping pass 1's connection to free heap).
    pub async fn metadata_decode_filtered(
        &mut self,
        pallet_filter: &[&str],
        needed_ids: &alloc::collections::BTreeSet<u32>,
        type_count: u32,
        registry: &mut scales::Registry,
    ) -> crate::Result<Metadata> {
        use scales::frame::streaming_metadata;

        // Pass 2: decode types into pre-allocated registry
        log::info!("metadata: pass 2 — decoding filtered types");
        self.send_runtime_call("Metadata_metadata", "0x").await?;
        let id_map = {
            let mut hex_reader = super::edge::HexFrameReader::new(&mut self.rpc);
            skip_opaque_prefix(&mut hex_reader).await?;
            let result = Box::pin(streaming_metadata::decode_filtered_to_registry(
                &mut hex_reader,
                needed_ids,
                type_count,
                registry,
            ))
            .await
            .map_err(|e| crate::Error::Decode(alloc::format!("decode: {e}")))?;
            hex_reader.finish().await;
            result
        };
        registry.remap_ids(&|id| id_map.get(&id).copied().unwrap_or(id));
        registry.postprocess();
        log::info!("metadata: registry built");

        // Pass 3: re-decode pallets
        log::info!("metadata: pass 3 — re-decoding pallets");
        self.send_runtime_call("Metadata_metadata", "0x").await?;
        let scan = {
            let mut hex_reader = super::edge::HexFrameReader::new(&mut self.rpc);
            skip_opaque_prefix(&mut hex_reader).await?;
            let result = Box::pin(streaming_metadata::scan_pallets_streaming(
                &mut hex_reader,
                pallet_filter,
            ))
            .await
            .map_err(|e| crate::Error::Decode(alloc::format!("rescan: {e}")))?;
            hex_reader.finish().await;
            result
        };

        let remap = |id: u32| id_map.get(&id).copied().unwrap_or(id);
        let pallets = scales::frame::metadata::remap_pallet_ids(scan.pallets, &remap);
        let extrinsic = scales::frame::metadata::remap_extrinsic_ids(scan.extrinsic, &remap);
        log::info!("metadata: ready ({} pallets)", pallets.len());
        // Take the filled registry out, replacing with empty
        let built_registry = core::mem::replace(registry, scales::Registry::with_capacity(0));
        Ok(meta::from_raw(pallets, extrinsic, built_registry))
    }

    /// Send a runtime call RPC request without reading the response.
    ///
    /// The response and the operationCallDone notification will both
    /// arrive as WebSocket frames — HexFrameReader handles them,
    /// skipping the non-hex response and processing the hex notification.
    async fn send_runtime_call(&mut self, function: &str, call_data: &str) -> crate::Result<()> {
        // Use finalized hash directly — don't flush unpins (which calls rpc()
        // and could try to parse a large buffered notification, blowing the stack).
        let hash = self.finalized()?;
        let id = self.rpc.next_id;
        self.rpc.next_id += 1;
        log::info!("RPC `chainHead_v1_call` (ID={})", id);

        let mut msg = String::new();
        super::format_request(
            &mut msg,
            id,
            "chainHead_v1_call",
            &alloc::format!(
                r#"["{}","{}","{}","{}"]"#,
                self.follow_sub_id,
                to_hex(&hash),
                function,
                call_data
            ),
        );
        self.rpc
            .send_text(msg.as_bytes())
            .await
            .map_err(|e| crate::Error::Node(alloc::format!("rpc send: {e}")))?;
        Ok(())
    }
}

#[cfg(feature = "ws-edge")]
async fn skip_opaque_prefix<R: embedded_io_async::Read>(reader: &mut R) -> crate::Result<()> {
    // Read and skip the compact u32 length prefix of OpaqueMetadata.
    let mut b = [0u8; 1];
    reader
        .read_exact(&mut b)
        .await
        .map_err(|_| crate::Error::Decode("opaque prefix read".into()))?;
    let mode = b[0] & 0x03;
    let skip = match mode {
        0 => 0,
        1 => 1,
        2 => 3,
        _ => ((b[0] >> 2) + 4) as usize,
    };
    log::debug!(
        "opaque prefix: byte=0x{:02x} mode={} skip={}",
        b[0],
        mode,
        skip
    );
    for _ in 0..skip {
        reader
            .read_exact(&mut b)
            .await
            .map_err(|_| crate::Error::Decode("opaque prefix skip".into()))?;
    }
    Ok(())
}

// --- ChainSession trait ---

/// Extended backend operations available when a ChainHead subscription is active.
///
/// Implemented by [`ChainHead<R>`] and [`AnyBackend`](crate::backend::AnyBackend).
/// This trait is what allows [`Sube<B>`](crate::Sube) to provide chain-event
/// streaming and block-pinned queries generically.
#[allow(async_fn_in_trait)]
pub trait ChainSession: crate::Backend {
    async fn next_chain_event(&mut self) -> crate::Result<ChainEvent>;
    fn try_next_chain_event(&mut self) -> Option<ChainEvent>;
    async fn header(&mut self, block_hash: &BlockHash) -> crate::Result<BlockHeader>;
    async fn runtime_call_at(
        &mut self,
        block_hash: &BlockHash,
        function: &str,
        call_data: &str,
    ) -> crate::Result<Vec<u8>>;
    async fn scan_pallets(&mut self) -> crate::Result<Vec<String>>;
    async fn metadata_filtered(&mut self, pallets: &[&str]) -> crate::Result<Metadata>;
    async fn get_storage_at_hash(
        &mut self,
        block_hash: &BlockHash,
        keys: Vec<crate::RawKey>,
    ) -> crate::Result<Vec<(crate::RawKey, Option<crate::RawValue>)>>;
}

impl<R: Rpc + RpcSubscription> ChainSession for ChainHead<R> {
    async fn next_chain_event(&mut self) -> crate::Result<ChainEvent> {
        self.next_chain_event().await
    }
    fn try_next_chain_event(&mut self) -> Option<ChainEvent> {
        self.try_next_chain_event()
    }
    async fn header(&mut self, block_hash: &BlockHash) -> crate::Result<BlockHeader> {
        self.header(block_hash).await
    }
    async fn runtime_call_at(
        &mut self,
        block_hash: &BlockHash,
        function: &str,
        call_data: &str,
    ) -> crate::Result<Vec<u8>> {
        self.runtime_call_at(block_hash, function, call_data).await
    }
    async fn scan_pallets(&mut self) -> crate::Result<Vec<String>> {
        self.scan_pallets().await
    }
    async fn metadata_filtered(&mut self, pallets: &[&str]) -> crate::Result<Metadata> {
        self.metadata_filtered(pallets).await
    }
    async fn get_storage_at_hash(
        &mut self,
        block_hash: &BlockHash,
        keys: Vec<crate::RawKey>,
    ) -> crate::Result<Vec<(crate::RawKey, Option<crate::RawValue>)>> {
        self.get_storage_at_hash(block_hash, keys).await
    }
}

/// `(spec_version, transaction_version)` from a SCALE `RuntimeVersion`:
/// `spec_name, impl_name: String, authoring_version, spec_version,
/// impl_version: u32, apis: Vec<([u8; 8], u32)>, transaction_version: u32, ..`.
fn decode_runtime_version(mut input: &[u8]) -> Option<(u32, u32)> {
    let input = &mut input;
    String::decode(input).ok()?;
    String::decode(input).ok()?;
    u32::decode(input).ok()?;
    let spec_version = u32::decode(input).ok()?;
    u32::decode(input).ok()?;
    Vec::<([u8; 8], u32)>::decode(input).ok()?;
    let transaction_version = u32::decode(input).ok()?;
    Some((spec_version, transaction_version))
}

/// Weight and partial fee from a SCALE `RuntimeDispatchInfo`:
/// `weight: { ref_time, proof_size: Compact<u64> }, class: u8, partial_fee: u128`.
fn decode_dispatch_info(mut input: &[u8]) -> Option<(crate::TransactionWeight, u128)> {
    let input = &mut input;
    let ref_time = codec::Compact::<u64>::decode(input).ok()?.0;
    let proof_size = codec::Compact::<u64>::decode(input).ok()?.0;
    u8::decode(input).ok()?;
    let partial_fee = u128::decode(input).ok()?;
    input.is_empty().then_some((
        crate::TransactionWeight {
            ref_time,
            proof_size,
        },
        partial_fee,
    ))
}

#[cfg(test)]
mod transaction_watch_tests {
    use super::*;

    /// As sent by Polkadot's archive node.
    #[test]
    fn parses_archive_storage_events() {
        let storage = r#"{"event":"storage","key":"0x26aa","value":"0x0102"}"#;
        match parse_archive_storage_event(storage).unwrap() {
            ArchiveStorageEvent::Storage(item) => {
                assert_eq!(item.key, "0x26aa");
                assert_eq!(item.value.as_deref(), Some("0x0102"));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            parse_archive_storage_event(r#"{"event":"storageDone"}"#).unwrap(),
            ArchiveStorageEvent::Done
        ));
        assert!(matches!(
            parse_archive_storage_event(r#"{"event":"storageError","error":"boom"}"#).unwrap(),
            ArchiveStorageEvent::Error { error: "boom" }
        ));
    }

    #[test]
    fn held_blocks_stay_pinned_until_released() {
        let (a, tx, b) = ([0xa; 32], [0x7c; 32], [0xb; 32]);
        let mut pending = vec![a, tx, b];
        assert_eq!(take_unpins(&mut pending, Some(&tx)), [a, b]);
        assert_eq!(pending, [tx]);
        assert_eq!(take_unpins(&mut pending, None), [tx]);
        assert!(pending.is_empty());
    }

    fn hash_hex(byte: &str) -> String {
        format!("0x{}", byte.repeat(32))
    }

    #[test]
    fn follow_events_carry_hash_bytes_in_either_case() {
        let lower = format!(
            r#"{{"event":"newBlock","blockHash":"{}","parentBlockHash":"{}","newRuntime":null}}"#,
            hash_hex("ab"),
            hash_hex("0c")
        );
        let upper = lower.replace("ab", "AB").replace("0c", "0C");
        for json in [lower, upper] {
            match parse_follow_event(&json).unwrap() {
                FollowEvent::NewBlock {
                    block_hash,
                    parent_block_hash,
                    has_new_runtime: false,
                } => assert_eq!((block_hash, parent_block_hash), ([0xab; 32], [0x0c; 32])),
                other => panic!("{other:?}"),
            }
        }

        let finalized = format!(
            r#"{{"event":"finalized","finalizedBlockHashes":["{}","{}"],"prunedBlockHashes":["{}"]}}"#,
            hash_hex("01"),
            hash_hex("Fe"),
            hash_hex("03")
        );
        match parse_follow_event(&finalized).unwrap() {
            FollowEvent::Finalized {
                finalized_block_hashes,
                pruned_block_hashes,
            } => {
                assert_eq!(finalized_block_hashes, [[0x01; 32], [0xfe; 32]]);
                assert_eq!(pruned_block_hashes, [[0x03; 32]]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn follow_events_with_malformed_hashes_are_errors() {
        let good = hash_hex("ab");
        let malformed = [
            "0xabc".to_string(),
            format!("0x{}", "ab".repeat(33)),
            format!("0x{}", "zz".repeat(32)),
            "ab".repeat(32),
            format!("0X{}", "ab".repeat(32)),
            String::new(),
        ];
        for bad in &malformed {
            let events = [
                format!(r#"{{"event":"initialized","finalizedBlockHashes":["{good}","{bad}"]}}"#),
                format!(
                    r#"{{"event":"newBlock","blockHash":"{bad}","parentBlockHash":"{good}","newRuntime":null}}"#
                ),
                format!(
                    r#"{{"event":"newBlock","blockHash":"{good}","parentBlockHash":"{bad}","newRuntime":null}}"#
                ),
                format!(r#"{{"event":"bestBlockChanged","bestBlockHash":"{bad}"}}"#),
                format!(
                    r#"{{"event":"finalized","finalizedBlockHashes":["{good}"],"prunedBlockHashes":["{bad}"]}}"#
                ),
                format!(
                    r#"{{"event":"finalized","finalizedBlockHashes":["{bad}"],"prunedBlockHashes":[]}}"#
                ),
            ];
            for json in &events {
                assert!(
                    matches!(parse_follow_event(json), Err(crate::Error::Decode(_))),
                    "{json}"
                );
            }
            let tx = format!(r#"{{"event":"finalized","block":{{"hash":"{bad}","index":1}}}}"#);
            assert!(
                matches!(parse_tx_event(&tx), Err(crate::Error::Decode(_))),
                "{tx}"
            );
            let tx = tx.replace("finalized", "bestChainBlockIncluded");
            assert!(
                matches!(parse_tx_event(&tx), Err(crate::Error::Decode(_))),
                "{tx}"
            );
        }
    }

    #[test]
    fn decodes_runtime_version() {
        use codec::Encode;
        let mut bytes = ("kreivo", "kreivo-impl", 1u32, 1_007u32, 0u32).encode();
        bytes.extend(vec![([7u8; 8], 2u32)].encode());
        bytes.extend((3u32, 1u8).encode()); // transaction_version, state_version
        assert_eq!(decode_runtime_version(&bytes), Some((1_007, 3)));
        assert_eq!(decode_runtime_version(&bytes[..10]), None);
    }

    #[test]
    fn decodes_compact_dispatch_info() {
        use codec::{Compact, Encode};
        let bytes = (Compact(123_456_789u64), Compact(3_593u64), 0u8, 42_000u128).encode();
        let (weight, fee) = decode_dispatch_info(&bytes).unwrap();
        assert_eq!(
            (weight.ref_time, weight.proof_size, fee),
            (123_456_789, 3_593, 42_000)
        );
        // The old fixed-width reading would need at least 33 bytes.
        assert!(bytes.len() < 33);
        assert_eq!(decode_dispatch_info(&bytes[..bytes.len() - 1]), None);
    }

    #[test]
    fn parses_best_inclusion_and_retraction() {
        let included = format!(
            r#"{{"event":"bestChainBlockIncluded","block":{{"hash":"{}","index":3}}}}"#,
            hash_hex("AB")
        );
        match parse_tx_event(&included).unwrap() {
            TxEvent::BestChainBlockIncluded { block: Some(block) } => {
                assert_eq!(block.hash, [0xab; 32]);
                assert_eq!(block.index, 3);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        let retracted = r#"{"event":"bestChainBlockIncluded","block":null}"#;
        assert!(matches!(
            parse_tx_event(retracted).unwrap(),
            TxEvent::BestChainBlockIncluded { block: None }
        ));
    }

    #[test]
    fn finalized_requires_and_preserves_location() {
        let event = format!(
            r#"{{"event":"finalized","block":{{"hash":"{}","index":7}}}}"#,
            hash_hex("de")
        );
        match parse_tx_event(&event).unwrap() {
            TxEvent::Finalized { block } => {
                assert_eq!(block.hash, [0xde; 32]);
                assert_eq!(block.index, 7);
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(parse_tx_event(r#"{"event":"finalized"}"#).is_err());
    }

    #[test]
    fn module_errors_resolve_through_pallet_metadata() {
        let metadata =
            Metadata::from_bytes(include_bytes!("../../tests/fixtures/kreivo.scale")).unwrap();
        let pallet = metadata
            .pallet_by_name("Balances")
            .expect("Balances pallet");
        let errors_ty = pallet.errors_ty.expect("Balances errors");
        let scales::TypeDef::Variant(errors) =
            metadata.registry.resolve(errors_ty).expect("error type")
        else {
            panic!("pallet errors are not an enum");
        };
        let first = errors.variants().next().expect("at least one error");
        assert_eq!(
            resolve_module_error(&metadata, pallet.index, first.index()),
            Some(format!("Balances::{}", first.name()))
        );
    }

    #[test]
    fn parses_scalar_and_multi_token_chain_properties() {
        let properties = r#"{"ss58Format":2,"tokenSymbol":["KSM","USDT"],"tokenDecimals":[12,6]}"#;
        assert_eq!(
            property_value(properties, "ss58Format").map(|value| parse_unsigned_values(&value)),
            Some(vec![2])
        );
        assert_eq!(
            property_value(properties, "tokenSymbol").map(|value| parse_string_values(&value)),
            Some(vec!["KSM".into(), "USDT".into()])
        );
        assert_eq!(
            property_value(properties, "tokenDecimals").map(|value| parse_unsigned_values(&value)),
            Some(vec![12, 6])
        );
    }
}

#[cfg(test)]
mod validity_tests {
    use super::*;
    use crate::{InvalidTransaction, ValidityError};

    /// A node that answers `validate_transaction` by the block it is asked
    /// at, and refuses the call at a block it has no answer for.
    #[derive(Default)]
    struct Node {
        events: VecDeque<(String, String)>,
        answers: Vec<(String, &'static str)>,
        asked: Vec<String>,
    }

    impl Rpc for Node {
        async fn rpc(&mut self, method: &str, params: &str) -> crate::rpc::RpcResult<String> {
            match method {
                "chainSpec_v1_genesisHash" => Ok(format!("\"0x{}\"", "00".repeat(32))),
                "chainHead_v1_call" => {
                    let asked = |block: &str| params.contains(&format!("\"{block}\",\"Tagged"));
                    let block = [best(), finalized()].into_iter().find(|b| asked(b));
                    let block = block.expect("a block of this chain");
                    if params.contains("_validate_transaction") {
                        // The call data ends with the block it validates at.
                        let at = format!("{}\"]", &block[2..]);
                        assert!(params.ends_with(&at), "{params}");
                    }
                    self.asked.push(block.clone());
                    let answer = self.answers.iter().find(|(at, _)| *at == block);
                    let Some((_, output)) = answer else {
                        return Err(crate::rpc::JsonRpcError::new(-32801, "not pinned"));
                    };
                    let event = match *output {
                        STOP => r#"{"event":"stop"}"#.into(),
                        output => format!(
                            r#"{{"event":"operationCallDone","operationId":"op","output":"{output}"}}"#
                        ),
                    };
                    self.events.push_back(("follow".into(), event));
                    Ok(r#"{"result":"started","operationId":"op"}"#.into())
                }
                _ => Ok("null".into()),
            }
        }
    }

    impl RpcSubscription for Node {
        async fn subscribe(&mut self, method: &str, _: &str) -> crate::rpc::RpcResult<String> {
            Ok(if method == "chainHead_v1_follow" {
                "follow".into()
            } else {
                "tx".into()
            })
        }
        async fn next_event(&mut self) -> Option<(String, String)> {
            self.events.pop_front()
        }
        fn try_next_event(&mut self) -> Option<(String, String)> {
            self.events.pop_front()
        }
        async fn unsubscribe(&mut self, _: &str, _: &str) -> crate::rpc::RpcResult<()> {
            Ok(())
        }
    }

    fn finalized() -> String {
        format!("0x{}", "0f".repeat(32))
    }
    fn best() -> String {
        format!("0x{}", "0b".repeat(32))
    }
    const STALE: &str = "0x010003";
    const PAYMENT: &str = "0x010001";
    // `Ok(ValidTransaction)`: no priority, tags or longevity, propagated.
    const VALID: &str = "0x0000000000000000000000000000000000000001";
    /// Not an answer: the node stops the subscription instead.
    const STOP: &str = "stop";

    #[test]
    fn a_subscription_stopped_during_an_operation_is_followed_again() {
        smol::block_on(async {
            let mut node = Node {
                answers: vec![(finalized(), STOP)],
                ..Node::default()
            };
            node.events.push_back((
                "follow".into(),
                format!(
                    r#"{{"event":"initialized","finalizedBlockHashes":["{}"]}}"#,
                    finalized()
                ),
            ));
            let mut session = ChainHead::new(node).await.expect("follows");
            let call = session
                .runtime_call_with_hash(&[0x0f; 32], "TaggedTransactionQueue_x", "0x")
                .await;
            assert!(
                matches!(call, Err(crate::Error::SubscriptionClosed)),
                "{call:?}"
            );
            assert!(session.needs_refollow);
        });
    }

    /// What `submit` learns about a transaction the node calls invalid,
    /// with `best` as the best block if one was reported, and the blocks
    /// the runtime was asked at.
    fn refused(
        best_block: Option<String>,
        answers: &[(String, &'static str)],
    ) -> (Option<ValidityError>, Vec<String>) {
        smol::block_on(async {
            let mut node = Node {
                answers: answers.to_vec(),
                ..Node::default()
            };
            let follow = |event: String| ("follow".to_string(), event);
            node.events.push_back(follow(format!(
                r#"{{"event":"initialized","finalizedBlockHashes":["{}"]}}"#,
                finalized()
            )));
            let mut session = ChainHead::new(node).await.expect("follows");
            if let Some(best) = best_block {
                session.rpc.events.push_back(follow(format!(
                    r#"{{"event":"bestBlockChanged","bestBlockHash":"{best}"}}"#
                )));
            }
            session.rpc.events.push_back((
                "tx".into(),
                r#"{"event":"invalid","error":"Invalid transaction: Transaction is outdated"}"#
                    .into(),
            ));
            let watched = session
                .watch_transaction(&[1, 2, 3], crate::WaitFor::BestBlock)
                .await;
            assert!(
                matches!(
                    watched,
                    Err(crate::Error::TransactionInvalid { validity: None, .. })
                ),
                "{watched:?}"
            );
            let validity = session.validity_error(&[1, 2, 3]).await;
            (validity, session.rpc.asked.clone())
        })
    }

    /// With no finalized block known, as after a refollow that failed, the
    /// best block is still asked.
    #[test]
    fn without_a_finalized_block_the_best_block_is_asked() {
        smol::block_on(async {
            let mut node = Node {
                answers: vec![(best(), STALE)],
                ..Node::default()
            };
            node.events.push_back((
                "follow".into(),
                format!(
                    r#"{{"event":"initialized","finalizedBlockHashes":["{}"]}}"#,
                    finalized()
                ),
            ));
            let mut session = ChainHead::new(node).await.expect("follows");
            session.finalized_hash = None;
            session.best_hash = Some([0x0b; 32]);
            assert_eq!(
                session.validity_error(&[1, 2, 3]).await,
                Some(ValidityError::Invalid(InvalidTransaction::Stale))
            );
            assert_eq!(session.rpc.asked, vec![best()]);
        });
    }

    #[test]
    fn the_runtime_is_asked_at_the_best_block_where_the_node_validates() {
        let stale = Some(ValidityError::Invalid(InvalidTransaction::Stale));
        let payment = Some(ValidityError::Invalid(InvalidTransaction::Payment));
        let both = [(best(), STALE), (finalized(), PAYMENT)];

        // The finalized block is older and would name another cause.
        assert_eq!(refused(Some(best()), &both), (stale, vec![best()]));
        // What is valid at the best block is not asked about further back.
        let valid = [(best(), VALID), (finalized(), PAYMENT)];
        assert_eq!(refused(Some(best()), &valid), (None, vec![best()]));
        // A best block that cannot be asked, or none reported yet, leaves
        // the finalized one.
        let unpinned = [(finalized(), PAYMENT)];
        assert_eq!(
            refused(Some(best()), &unpinned),
            (payment, vec![best(), finalized()])
        );
        assert_eq!(refused(None, &both), (payment, vec![finalized()]));
        assert_eq!(
            refused(Some(finalized()), &both),
            (payment, vec![finalized()])
        );
        // No answer anywhere is no reason.
        assert_eq!(refused(None, &[]), (None, vec![finalized()]));
    }
}

#[cfg(test)]
mod follow_tests {
    use super::*;
    use crate::rpc::RpcResult;

    /// A node that gives each follow subscription a new id, records every
    /// request and answers each operation at once.
    #[derive(Default)]
    struct Wire {
        events: VecDeque<(String, String)>,
        requests: Vec<String>,
        follows: usize,
        operations: usize,
        /// The events each new follow subscription starts with, in turn.
        on_follow: VecDeque<Vec<String>>,
        genesis: Option<String>,
        hash_by_height: Option<String>,
    }

    impl Wire {
        fn follow_id(&self) -> String {
            format!("f{}", self.follows)
        }
        /// Send `event` on the current follow subscription.
        fn follow_event(&mut self, event: String) {
            let id = self.follow_id();
            self.events.push_back((id, event));
        }
        fn operation(&mut self, done: &str) -> RpcResult<String> {
            self.operations += 1;
            let id = format!("op{}", self.operations);
            self.follow_event(format!(
                r#"{{"event":"{done}","operationId":"{id}","output":"0x"}}"#
            ));
            Ok(format!(r#"{{"result":"started","operationId":"{id}"}}"#))
        }
    }

    impl Rpc for Wire {
        async fn rpc(&mut self, method: &str, params: &str) -> RpcResult<String> {
            if method == "chainSpec_v1_genesisHash" {
                return Ok(self.genesis.clone().unwrap_or(format!("\"{}\"", hash(0))));
            }
            self.requests.push(format!("{method} {params}"));
            match method {
                "chainHead_v1_storage" => self.operation("operationStorageDone"),
                "chainHead_v1_call" => self.operation("operationCallDone"),
                "chainHead_v1_header" => {
                    let mut header = vec![0x11; 32];
                    header.push(4); // Compact(1)
                    header.extend([0x22; 32]);
                    header.extend([0x33; 32]);
                    header.push(0); // no digest items
                    Ok(format!("\"{}\"", to_hex(&header)))
                }
                "archive_v1_hashByHeight" => Ok(self.hash_by_height.clone().unwrap_or("[]".into())),
                _ => Ok("null".into()),
            }
        }
    }

    impl RpcSubscription for Wire {
        async fn subscribe(&mut self, method: &str, params: &str) -> RpcResult<String> {
            self.requests.push(format!("{method} {params}"));
            Ok(match method {
                "chainHead_v1_follow" => {
                    self.follows += 1;
                    for event in self.on_follow.pop_front().unwrap_or_default() {
                        self.follow_event(event);
                    }
                    self.follow_id()
                }
                "archive_v1_storage" => {
                    let done = r#"{"event":"storageDone"}"#.to_string();
                    self.events.push_back(("archive".into(), done));
                    "archive".into()
                }
                _ => "tx".into(),
            })
        }
        async fn next_event(&mut self) -> Option<(String, String)> {
            self.events.pop_front()
        }
        fn try_next_event(&mut self) -> Option<(String, String)> {
            self.events.pop_front()
        }
        async fn unsubscribe(&mut self, method: &str, id: &str) -> RpcResult<()> {
            self.requests.push(format!("{method} {id}"));
            Ok(())
        }
    }

    fn hash(byte: u8) -> String {
        format!("0x{}", hex::encode([byte; 32]))
    }
    fn upper(byte: u8) -> String {
        format!("0x{}", hex::encode_upper([byte; 32]))
    }
    fn list(hashes: &[String]) -> String {
        let quoted: Vec<String> = hashes.iter().map(|h| format!("\"{h}\"")).collect();
        format!("[{}]", quoted.join(","))
    }
    fn initialized(hashes: &[String]) -> String {
        format!(
            r#"{{"event":"initialized","finalizedBlockHashes":{}}}"#,
            list(hashes)
        )
    }
    fn new_block(block: &str, parent: &str) -> String {
        format!(
            r#"{{"event":"newBlock","blockHash":"{block}","parentBlockHash":"{parent}","newRuntime":null}}"#
        )
    }
    fn best_block(block: &str) -> String {
        format!(r#"{{"event":"bestBlockChanged","bestBlockHash":"{block}"}}"#)
    }
    fn finalized(hashes: &[String], pruned: &[String]) -> String {
        format!(
            r#"{{"event":"finalized","finalizedBlockHashes":{},"prunedBlockHashes":{}}}"#,
            list(hashes),
            list(pruned)
        )
    }

    /// A session whose follow subscriptions start with `on_follow`, in turn.
    fn session(on_follow: Vec<Vec<String>>) -> ChainHead<Wire> {
        let node = Wire {
            on_follow: on_follow.into(),
            ..Wire::default()
        };
        smol::block_on(ChainHead::new(node)).expect("follows")
    }

    fn unpins(session: &ChainHead<Wire>) -> Vec<&String> {
        let requests = session.rpc.requests.iter();
        requests
            .filter(|r| r.starts_with("chainHead_v1_unpin"))
            .collect()
    }

    #[test]
    fn blocks_are_unpinned_by_hash_except_the_held_one() {
        smol::block_on(async {
            let mut session = session(vec![vec![initialized(&[hash(0xaa), hash(0xbb)])]]);
            assert_eq!(session.finalized_hash, Some([0xbb; 32]));

            // Upper-case hex from the node names the same blocks.
            session
                .rpc
                .follow_event(finalized(&[hash(0xcc), upper(0xdd)], &[upper(0xee)]));
            session.held = Some([0xee; 32]);
            session.prepare_operation().await.unwrap();
            assert_eq!(session.finalized_hash, Some([0xdd; 32]));
            let (a, b, c, e) = (hash(0xaa), hash(0xbb), hash(0xcc), hash(0xee));
            assert_eq!(
                unpins(&session),
                [&format!(r#"chainHead_v1_unpin ["f1",["{a}","{b}","{c}"]]"#)]
            );
            assert_eq!(session.pending_unpin, [[0xee; 32]]);

            session.held = None;
            session.prepare_operation().await.unwrap();
            assert_eq!(
                unpins(&session)[1],
                &format!(r#"chainHead_v1_unpin ["f1",["{e}"]]"#)
            );
            assert!(session.pending_unpin.is_empty());
            match session.try_next_chain_event() {
                Some(ChainEvent::Finalized { hashes, pruned }) => {
                    assert_eq!(hashes, [[0xcc; 32], [0xdd; 32]]);
                    assert_eq!(pruned, [[0xee; 32]]);
                }
                other => panic!("{other:?}"),
            }
        });
    }

    #[test]
    fn the_finalized_block_stays_pinned_when_an_event_names_it_again_or_none() {
        smol::block_on(async {
            let mut session = session(vec![vec![initialized(&[hash(0xaa)])]]);
            session.rpc.follow_event(finalized(&[hash(0xaa)], &[]));
            session.prepare_operation().await.unwrap();
            assert_eq!(session.finalized_hash, Some([0xaa; 32]));
            assert!(unpins(&session).is_empty());

            // No finalized hashes: only the pruned blocks are unpinned.
            session.rpc.follow_event(finalized(&[], &[hash(0xbb)]));
            session.prepare_operation().await.unwrap();
            assert_eq!(session.finalized_hash, Some([0xaa; 32]));
            let b = hash(0xbb);
            assert_eq!(
                unpins(&session),
                [&format!(r#"chainHead_v1_unpin ["f1",["{b}"]]"#)]
            );
            assert_eq!(session.rpc.follows, 1);
        });
    }

    #[test]
    fn hash_arrays_hold_only_block_hashes() {
        let (good, bad) = (hash(0xb1), "0x12");
        let events = [
            r#"{"event":"finalized","finalizedBlockHashes":[5],"prunedBlockHashes":[]}"#.into(),
            r#"{"event":"finalized","finalizedBlockHashes":null,"prunedBlockHashes":[]}"#.into(),
            r#"{"event":"finalized","prunedBlockHashes":[]}"#.into(),
            format!(r#"{{"event":"finalized","finalizedBlockHashes":["{good}"]}}"#),
            r#"{"event":"finalized"}"#.into(),
            format!(
                r#"{{"event":"finalized","finalizedBlockHashes":["{good}",5,"{good}"],"prunedBlockHashes":[]}}"#
            ),
            format!(
                r#"{{"event":"finalized","finalizedBlockHashes":[["{good}"]],"prunedBlockHashes":[]}}"#
            ),
            format!(
                r#"{{"event":"finalized","finalizedBlockHashes":"{good}","prunedBlockHashes":[]}}"#
            ),
            format!(
                r#"{{"event":"finalized","finalizedBlockHashes":["{good}"],"prunedBlockHashes":["{bad}"]}}"#
            ),
            initialized(&[]),
            r#"{"event":"initialized","finalizedBlockHashes":null}"#.into(),
            r#"{"event":"initialized"}"#.into(),
        ];
        for event in &events {
            assert!(
                matches!(parse_follow_event(event), Err(crate::Error::Decode(_))),
                "{event}"
            );
        }
        // An unreadable array is an unreadable block event.
        for event in events {
            let mut session = session(vec![
                vec![initialized(&[hash(0xa1)])],
                vec![initialized(&[hash(0xf1)])],
            ]);
            session.rpc.follow_event(new_block(&good, &hash(0xa1)));
            session.rpc.follow_event(event.clone());
            smol::block_on(session.prepare_operation()).unwrap();
            assert_eq!(session.rpc.follows, 2, "{event}");
            assert_eq!(session.finalized_hash, Some([0xf1; 32]), "{event}");
            assert!(unpins(&session).is_empty(), "{event}");
        }
    }

    #[test]
    fn unreadable_events_that_pin_or_unpin_blocks_make_the_session_follow_again() {
        let bad = "0x12";
        let cases = [
            (initialized(&[bad.into()]), 2),
            (new_block(bad, &hash(0xa1)), 2),
            (new_block(&hash(0xb1), bad), 2),
            (finalized(&[bad.into()], &[]), 2),
            (finalized(&[hash(0xb1)], &[bad.into()]), 2),
            // The best block is pinned by the events that report it.
            (best_block(bad), 1),
            (
                r#"{"event":"operationBodyDone","operationId":"x","value":[]}"#.into(),
                1,
            ),
        ];
        for (event, follows) in cases {
            let mut session = session(vec![
                vec![initialized(&[hash(0xa1)])],
                vec![initialized(&[hash(0xa2)])],
            ]);
            session.rpc.follow_event(event.clone());
            smol::block_on(session.prepare_operation()).unwrap();
            assert_eq!(session.rpc.follows, follows, "{event}");
        }
    }

    #[test]
    fn a_refollow_starts_over_on_the_new_subscription() {
        smol::block_on(async {
            let mut session = session(vec![
                vec![initialized(&[hash(0xaa), hash(0xbb)])],
                vec![initialized(&[hash(0xdd)])],
            ]);
            session.rpc.follow_event(best_block(&hash(0xcc)));
            // A held block stays queued past the flush before the refollow.
            session.held = Some([0xaa; 32]);
            session.rpc.follow_event(finalized(&["0x12".into()], &[]));
            session.prepare_operation().await.unwrap();
            assert_eq!(
                (session.rpc.follows, session.follow_sub_id.as_str()),
                (2, "f2")
            );
            assert_eq!(session.finalized_hash, Some([0xdd; 32]));
            assert_eq!(session.best_hash, None);
            assert!(session.pending_unpin.is_empty());
            assert!(
                session
                    .rpc
                    .requests
                    .contains(&"chainHead_v1_unfollow f1".to_string())
            );
            assert!(unpins(&session).is_empty());
            session.held = None;

            // Events of the old subscription are not this session's.
            let stale = finalized(&[hash(0xee)], &[]);
            session.rpc.events.push_back(("f1".into(), stale));
            session.prepare_operation().await.unwrap();
            assert_eq!(session.finalized_hash, Some([0xdd; 32]));

            // The best block event read before the refollow is still due.
            assert!(matches!(
                session.try_next_chain_event(),
                Some(ChainEvent::BestBlock { hash: [0xcc, ..] })
            ));
            assert!(session.try_next_chain_event().is_none());

            // Waiting for chain events reports an unreadable block event as
            // an error; reading a header doesn't follow again, an operation
            // does.
            session.rpc.follow_event(new_block("0x12", &hash(0xdd)));
            let event = session.next_chain_event().await;
            assert!(matches!(event, Err(crate::Error::Decode(_))), "{event:?}");
            assert!(session.needs_refollow);
            session.header(&[0xdd; 32]).await.unwrap();
            assert_eq!(session.rpc.follows, 2);
            session
                .rpc
                .on_follow
                .push_back(vec![initialized(&[hash(0xff)])]);
            session.storage(&[]).await.unwrap();
            assert_eq!(session.rpc.follows, 3);
            let f = hash(0xff);
            assert_eq!(
                session.rpc.requests.last().unwrap(),
                &format!(r#"chainHead_v1_storage ["f3","{f}",[],null]"#)
            );
        });
    }

    #[test]
    fn operations_at_an_explicit_block_need_no_finalized_block() {
        smol::block_on(async {
            // The node stops following and the new subscription ends before
            // it names a finalized block.
            let mut session = session(vec![vec![initialized(&[hash(0xa1)])], vec![]]);
            session.rpc.follow_event(r#"{"event":"stop"}"#.into());
            assert!(session.storage(&[]).await.is_err());
            assert_eq!(session.finalized_hash, None);

            let b = [0xb1; 32];
            assert!(session.get_storage_at_hash(&b, vec![]).await.is_ok());
            assert!(session.runtime_call_at(&b, "X", "0x").await.is_ok());
            assert!(session.storage_at_reported_block(&b, &[]).await.is_ok());
            let requests = &session.rpc.requests;
            assert!(!requests.iter().any(|r| r.starts_with("archive")));
            let storage = session.storage(&[]).await;
            assert!(
                matches!(&storage, Err(crate::Error::Node(e)) if e == "no finalized block is pinned"),
                "{storage:?}"
            );
        });
    }

    #[test]
    fn requests_name_blocks_in_lower_case_hex() {
        use crate::Backend;
        smol::block_on(async {
            let mut session = session(vec![vec![initialized(&[upper(0xab)])]]);
            let (a, c) = (hash(0xab), hash(0xcd));
            let header = session.header(&[0xcd; 32]).await.unwrap();
            assert_eq!((header.parent_hash, header.number), ([0x11; 32], 1));
            assert_eq!(
                (header.state_root, header.extrinsics_root),
                ([0x22; 32], [0x33; 32])
            );
            session.storage_with_hash(&[0xcd; 32], &[]).await.unwrap();
            session.storage_descendants("0x26").await.unwrap();
            session
                .runtime_call_with_hash(&[0xcd; 32], "X", "0x")
                .await
                .unwrap();
            session.archive_storage(&[0xcd; 32], &[]).await.unwrap();
            let info = session.block_info(None).await.unwrap();
            assert_eq!(
                (info.number, info.hash, info.parent),
                (1, [0xab; 32], [0x11; 32])
            );
            assert_eq!(
                session.rpc.requests[1..],
                [
                    format!(r#"chainHead_v1_header ["f1","{c}"]"#),
                    format!(r#"chainHead_v1_storage ["f1","{c}",[],null]"#),
                    format!(
                        r#"chainHead_v1_storage ["f1","{a}",[{{"key":"0x26","type":"descendantsValues"}}],null]"#
                    ),
                    format!(r#"chainHead_v1_call ["f1","{c}","X","0x"]"#),
                    format!(r#"archive_v1_storage ["{c}",[]]"#),
                    format!(r#"chainHead_v1_header ["f1","{a}"]"#),
                ]
            );
        });
    }

    #[test]
    fn unreadable_block_events_during_a_watch_or_an_archive_read_are_noted() {
        smol::block_on(async {
            let mut session = session(vec![vec![initialized(&[hash(0xa1)])]]);
            session.rpc.follow_event(new_block("0x12", &hash(0xa1)));
            let tx = |event: &str, block: &str| {
                let event = format!(r#"{{"event":"{event}","block":{block}}}"#);
                ("tx".to_string(), event)
            };
            let b1 = format!(r#"{{"hash":"{}","index":1}}"#, upper(0xb1));
            let b2 = format!(r#"{{"hash":"{}","index":2}}"#, hash(0xb2));
            session.rpc.events.extend([
                tx("bestChainBlockIncluded", &b1),
                tx("bestChainBlockIncluded", "null"),
                tx("finalized", &b2),
            ]);
            let receipt = session
                .watch_transaction(&[1], crate::WaitFor::Finalized)
                .await
                .unwrap();
            assert_eq!(receipt.best_block_hash, None);
            assert_eq!(receipt.finalized_block_hash, Some([0xb2; 32]));
            assert_eq!(receipt.extrinsic_index, Some(2));
            assert!(session.needs_refollow);

            session.needs_refollow = false;
            session
                .rpc
                .events
                .push_back(tx("bestChainBlockIncluded", &b1));
            let receipt = session
                .watch_transaction(&[1], crate::WaitFor::BestBlock)
                .await
                .unwrap();
            assert_eq!(receipt.best_block_hash, Some([0xb1; 32]));
            assert_eq!(receipt.extrinsic_index, Some(1));

            // A malformed hash in a transaction event fails the watch.
            let bad = r#"{"hash":"0x12","index":1}"#;
            session
                .rpc
                .events
                .push_back(tx("bestChainBlockIncluded", bad));
            let watched = session
                .watch_transaction(&[1], crate::WaitFor::Finalized)
                .await;
            assert!(
                matches!(watched, Err(crate::Error::Decode(_))),
                "{watched:?}"
            );

            session.rpc.follow_event(finalized(&["0x12".into()], &[]));
            let items = session.archive_storage(&[0xb1; 32], &[]).await.unwrap();
            assert!(items.is_empty());
            assert!(session.needs_refollow);
        });
    }

    #[test]
    fn hash_by_height_answers_are_block_hashes() {
        smol::block_on(async {
            let mut session = session(vec![vec![initialized(&[hash(0xa1)])]]);
            let mut answer = |text: &str| {
                session.rpc.hash_by_height = Some(text.into());
                smol::block_on(session.archive_hash_by_height(7))
            };
            assert_eq!(answer(&list(&[upper(0xab)])).unwrap(), [0xab; 32]);
            // Of several blocks at that height, the first is taken.
            assert_eq!(
                answer(&list(&[hash(0xab), hash(0xcd)])).unwrap(),
                [0xab; 32]
            );
            assert!(matches!(answer("[]"), Err(crate::Error::BadBlockNumber)));
            assert!(matches!(answer("null"), Err(crate::Error::BadBlockNumber)));
            for bad in [r#"["0x12"]"#, "[5]", r#""0x12""#] {
                assert!(matches!(answer(bad), Err(crate::Error::Decode(_))), "{bad}");
            }
        });
    }

    #[test]
    fn the_genesis_hash_is_a_block_hash() {
        let genesis = |text: String| {
            let node = Wire {
                genesis: Some(format!("\"{text}\"")),
                on_follow: vec![vec![initialized(&[hash(0xa1)])]].into(),
                ..Wire::default()
            };
            smol::block_on(ChainHead::new(node)).map(|session| session.genesis_hash)
        };
        assert_eq!(genesis(upper(0xab)).unwrap(), [0xab; 32]);
        for bad in [
            "ab".repeat(32),
            format!("0x0x{}", "ab".repeat(31)),
            format!("0x0x{}", "ab".repeat(32)),
            "0x12".into(),
        ] {
            assert!(
                matches!(genesis(bad.clone()), Err(crate::Error::Decode(_))),
                "{bad}"
            );
        }
    }
}

#[cfg(test)]
mod metadata_fetch_tests {
    use super::*;
    use crate::Backend;

    /// How the node answers a runtime call of one function.
    #[derive(Clone, Copy)]
    enum Answer {
        /// `operationCallDone` with this output.
        Done(&'static [u8]),
        /// `operationError`: the runtime has no such function.
        Refused,
        /// `operationInaccessible`.
        Inaccessible,
        /// The node takes no more operations.
        LimitReached,
        /// The request itself fails.
        Transport,
    }

    /// A node that answers runtime calls by function, and notes which
    /// functions it was asked.
    #[derive(Default)]
    struct Node {
        events: VecDeque<(String, String)>,
        answers: Vec<(&'static str, Answer)>,
        asked: Vec<String>,
    }

    impl Rpc for Node {
        async fn rpc(&mut self, method: &str, params: &str) -> crate::rpc::RpcResult<String> {
            match method {
                "chainSpec_v1_genesisHash" => Ok(format!("\"0x{}\"", "00".repeat(32))),
                "chainHead_v1_call" => {
                    let (function, answer) = self
                        .answers
                        .iter()
                        .find(|(function, _)| params.contains(&format!("\"{function}\"")))
                        .copied()
                        .expect("a function the test answers");
                    self.asked.push(function.into());
                    let event = match answer {
                        Answer::Done(output) => format!(
                            r#"{{"event":"operationCallDone","operationId":"op","output":"0x{}"}}"#,
                            hex::encode(output)
                        ),
                        Answer::Refused => r#"{"event":"operationError","operationId":"op","error":"Exported method not found"}"#.into(),
                        Answer::Inaccessible => {
                            r#"{"event":"operationInaccessible","operationId":"op"}"#.into()
                        }
                        Answer::LimitReached => return Ok(r#"{"result":"limitReached"}"#.into()),
                        Answer::Transport => {
                            return Err(crate::rpc::JsonRpcError::new(-32000, "connection lost"));
                        }
                    };
                    self.events.push_back(("follow".into(), event));
                    Ok(r#"{"result":"started","operationId":"op"}"#.into())
                }
                _ => Ok("null".into()),
            }
        }
    }

    impl RpcSubscription for Node {
        async fn subscribe(&mut self, _: &str, _: &str) -> crate::rpc::RpcResult<String> {
            Ok("follow".into())
        }
        async fn next_event(&mut self) -> Option<(String, String)> {
            self.events.pop_front()
        }
        fn try_next_event(&mut self) -> Option<(String, String)> {
            self.events.pop_front()
        }
        async fn unsubscribe(&mut self, _: &str, _: &str) -> crate::rpc::RpcResult<()> {
            Ok(())
        }
    }

    const V15: &[u8] = include_bytes!("../../tests/fixtures/kreivo.scale");
    /// Metadata V14 with nothing in it.
    const V14: &[u8] = b"meta\x0e\x00\x00\x00\x04\x00\x00";

    /// `bytes` with a compact length, as `Metadata_metadata` answers.
    fn prefixed(bytes: &[u8]) -> Vec<u8> {
        let mut out = codec::Encode::encode(&codec::Compact(u32::try_from(bytes.len()).unwrap()));
        out.extend(bytes);
        out
    }

    fn leak(bytes: Vec<u8>) -> &'static [u8] {
        Vec::leak(bytes)
    }

    /// What `metadata()` gives a node that answers `at_version` so, and
    /// gives V14 to `Metadata_metadata`; and the functions it was asked.
    fn load(at_version: Answer) -> (crate::Result<Metadata>, Vec<String>) {
        smol::block_on(async {
            let mut node = Node {
                answers: vec![
                    ("Metadata_metadata_at_version", at_version),
                    ("Metadata_metadata", Answer::Done(leak(prefixed(V14)))),
                ],
                ..Node::default()
            };
            node.events.push_back((
                "follow".into(),
                format!(
                    r#"{{"event":"initialized","finalizedBlockHashes":["0x{}"]}}"#,
                    "0f".repeat(32)
                ),
            ));
            let mut session = ChainHead::new(node).await.expect("follows");
            let metadata = session.metadata().await;
            (metadata, session.rpc.asked.clone())
        })
    }

    #[test]
    fn full_metadata_is_v15_when_the_runtime_has_it() {
        let mut some = vec![1];
        some.extend(prefixed(V15));
        let (metadata, asked) = load(Answer::Done(leak(some)));
        let metadata = metadata.expect("V15");
        assert!(metadata.api_by_name("ContractsApi").is_some());
        assert!(metadata.extrinsic.address_ty.is_some());
        assert!(metadata.extrinsic.signature_ty.is_some());
        assert_eq!(asked, ["Metadata_metadata_at_version"]);
    }

    #[test]
    fn a_runtime_without_v15_gives_its_default_metadata() {
        for answer in [Answer::Done(&[0]), Answer::Refused] {
            let (metadata, asked) = load(answer);
            let metadata = metadata.expect("V14");
            assert!(metadata.apis.is_empty());
            assert!(metadata.extrinsic.address_ty.is_none());
            assert_eq!(asked, ["Metadata_metadata_at_version", "Metadata_metadata"]);
        }
    }

    #[test]
    fn a_node_that_cannot_answer_does_not_give_v14_instead() {
        for answer in [
            Answer::Inaccessible,
            Answer::LimitReached,
            Answer::Transport,
            Answer::Done(&[1, 4, 0xff]),
            Answer::Done(&[2]),
        ] {
            let (metadata, asked) = load(answer);
            assert!(metadata.is_err());
            assert_eq!(asked, ["Metadata_metadata_at_version"]);
        }
    }

    #[test]
    fn another_call_the_runtime_refuses_is_a_node_error() {
        smol::block_on(async {
            let mut node = Node {
                answers: vec![("Core_version", Answer::Refused)],
                ..Node::default()
            };
            node.events.push_back((
                "follow".into(),
                format!(
                    r#"{{"event":"initialized","finalizedBlockHashes":["0x{}"]}}"#,
                    "0f".repeat(32)
                ),
            ));
            let mut session = ChainHead::new(node).await.expect("follows");
            let call = session.runtime_call("Core_version", "0x").await;
            assert!(
                matches!(&call, Err(crate::Error::Node(message)) if message == "Exported method not found"),
                "{call:?}"
            );
        });
    }

    #[test]
    fn the_answer_of_metadata_at_version_is_an_option_of_bytes() {
        assert_eq!(opaque_option(&[0]).unwrap(), None);
        assert_eq!(opaque_option(&[1, 2 << 2, 7, 8]).unwrap(), Some(vec![7, 8]));
        for bad in [
            &[][..],
            &[0, 0],
            &[1, 3 << 2, 7, 8],
            &[1, 1 << 2, 7, 8],
            &[2],
        ] {
            assert!(opaque_option(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn metadata_for_some_pallets_stays_v14() {
        smol::block_on(async {
            let mut node = Node {
                answers: vec![("Metadata_metadata", Answer::Done(leak(prefixed(V14))))],
                ..Node::default()
            };
            node.events.push_back((
                "follow".into(),
                format!(
                    r#"{{"event":"initialized","finalizedBlockHashes":["0x{}"]}}"#,
                    "0f".repeat(32)
                ),
            ));
            let mut session = ChainHead::new(node).await.expect("follows");
            session.scan_pallets().await.expect("scans");
            session
                .metadata_filtered(&["System"])
                .await
                .expect("decodes");
            assert_eq!(
                session.rpc.asked,
                ["Metadata_metadata", "Metadata_metadata"]
            );
        });
    }
}
