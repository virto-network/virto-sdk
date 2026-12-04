# Changelog

## Unreleased

### License

- sube is now GPL-3.0-or-later, like the rest of the Virto SDK. Releases up
  to 1.0.0 remain Apache-2.0.

### Breaking changes

- A connection that loads full metadata asks the runtime for metadata V15
  (`Metadata_metadata_at_version(15)`), and takes `Metadata_metadata` only
  when the runtime refuses that call (the node's `operationError`, as for a
  function it does not have) or has no V15. Any other failure of that call is
  returned, not answered with V14. For Kreivo at spec 136, measured on a
  fork, this is about 24 KB more. `Metadata` has a new field, `apis`: the runtime APIs, which V15
  lists, with `Metadata::api_by_name`; it is empty for V14 and for metadata
  decoded for some pallets only, which stays V14. Signing takes the address
  and signature types V15 declares: for a runtime with `MultiAddress` and
  `MultiSignature`, as Kreivo, the bytes are the same; a runtime with other
  types now gets them right.
- Submitting is an explicit stage. Transactions go through `prepare_call`,
  `build_transaction`, `inspect_transaction` and `submit_transaction`, and
  only the last one sends anything; in 1.0.0, awaiting a `Sube::call`
  builder signed and submitted.
- `ExtrinsicAssembler::account` was replaced by the required
  `ExtrinsicAssembler::nonce_account`, which separates nonce identity from
  signing identity. There is no `account` alias; implementors rename the
  method and callers use `nonce_account`.
- `ExtrinsicAssembler::assemble` returns an `AssembledExtrinsic` instead of
  `Vec<u8>`. Besides the bytes it carries each extension's bytes and the
  `signing_account` and `scheme` that `EncodedExtrinsic::authorization`
  reports, so assemblers describe the identity they actually encoded; the
  unreleased `ExtrinsicAssembler::authorization` method was removed.
- `OneShotCall`, `CallBuilder` and `Sube::call` were removed. Use
  `Sube::prepare_call(path, &body)` (with `Text(..)` for a text body) and
  pass signing and options to `build_transaction`.
- `Backend::submit(ext, wait_for_finalization: bool) -> Result<()>` is now
  `Backend::submit(ext, wait_for: WaitFor, metadata: &Metadata) ->
  Result<TransactionReceipt>` and is the only submission method a backend
  implements; `metadata` decodes the inclusion block's events into the
  receipt. The unreleased `Backend::submit_transaction` and
  `Backend::enrich_receipt` hooks were folded into it. Applications should
  call `Sube::submit_transaction`, which also checks the runtime version and
  genesis hash the bytes were built for.
- `extrinsic::encode_extensions` returns `(extra, additional_signed,
  extensions)` instead of `(extra, additional_signed)`; the third item holds
  each extension's exact bytes. There is no separate
  `encode_extensions_detailed`.
- Transaction artifacts hold bytes only: `PreparedCall::hex` and
  `EncodedExtrinsic::hex` are methods instead of fields, and
  `EncodedExtension` has `extra`/`additional_signed` byte fields with
  `extra_hex()`/`additional_signed_hex()` methods.
- `Sube` no longer caches chain properties: `Sube::chain_properties`
  fetches them from the backend each call and returns an owned
  `ChainProperties`. There is no `Sube::cached_chain_properties`.
- `TransactionEvent` has no `data` field; it was always empty. The decoded
  fields are in `decoded`.
- `TransactionValidity` has no `Unknown` variant. An undecodable validation
  result leaves `TransactionReport::validity` as `None` with a warning, as an
  unavailable validation API already did.
- `TransactionOptions` keeps only the `nonce` and `immortal` builder
  methods; `tip`, `mortal` and `with_extension` were removed. Set the public
  `tip`, `mortality` and `extensions` fields directly.
- Transactions are mortal by default (64 blocks) instead of immortal.
- Mortal periods are limited to 4096 blocks (they were rounded up to a
  power of two up to 65536). Longer eras quantize their phase, so the
  runtime checked the signature against an earlier block than the one
  signed.
- `TransactionReceipt` gained `events_error`, which says why an included
  transaction's outcome is `Unknown`.
- `ChainContext` gained `checkpoint_number`, `checkpoint_hash`, `mortality`
  and `tip` fields.
- `Error` gained `RuntimeUpgrade` and `GenesisMismatch` variants.
- `Error` is `#[non_exhaustive]`: a `match` on it needs a wildcard arm, and
  a variant added later does not break it.
- A transaction the chain refuses before including it fails with
  `Error::TransactionInvalid`; it was `OperationFailed("tx invalid: …")`.
  The variant has the node's words and the `ValidityError` the runtime
  answers when asked again, at the best block the client knows of or else
  the finalized one, if it refuses the transaction there.
- `scales` `RawPallet` gained an `errors_ty` field; filtered metadata keeps
  pallet error types so dispatch errors can be decoded.
- The minimum supported Rust version is now 1.91, because `smoldot-light` 4.0
  does not build on older compilers.
- Block hashes are `sube::BlockHash`, an alias of `[u8; 32]`, instead of
  hex strings: `hash` and `parent` of `ChainEvent::NewBlock`, `hash` of
  `ChainEvent::BestBlock`, `hashes` and `pruned` of `ChainEvent::Finalized`,
  `parent_hash` of `BlockHeader`, and `best_block_hash` and
  `finalized_block_hash` of `TransactionReceipt`. `BlockInfo`,
  `ChainContext` and `EncodedExtrinsic` use the alias too. The `state_root`
  and `extrinsics_root` hashes of `BlockHeader` are plain `[u8; 32]`, also
  instead of hex strings.
- `header`, `runtime_call_at` and `query_at_hash` of `Sube`, and `header`,
  `runtime_call_at` and `get_storage_at_hash` of `ChainHead` and the
  `ChainSession` trait, take the block hash as `&BlockHash`. Callers pass
  `&hash` from an event; `ChainSession` implementors change their
  signatures. To print a hash, format it, e.g.
  `format!("0x{}", hex::encode(hash))`.
- A block hash from a node, the genesis hash included, must be `0x` and 64
  hex digits, in either case. A list of block hashes (`finalizedBlockHashes`,
  `prunedBlockHashes`, the `archive_v1_hashByHeight` answer) must be a JSON
  array of such strings, and an `initialized` event must name at least one
  finalized block. Anything else is an `Error::Decode`, except that an empty
  or `null` `archive_v1_hashByHeight` answer is `Error::BadBlockNumber`, as
  before. Connecting with `ChainHead::new` fails with the error when the
  `initialized` event cannot be read. Hashes from a node that writes
  upper-case hex are printed and sent back in lower case.
- A follow event that cannot be read, now also for a malformed hash, is an
  `Error::Decode` from `ChainHead::next_chain_event` and from a storage
  read or runtime call that waits for its answer. It is skipped while a
  transaction is watched, archive storage is read, or queued events are
  taken before an operation. After an unreadable `initialized`, `newBlock`
  or `finalized` event, the next operation follows the chain again first:
  a `chainHead` storage read or runtime call, also one at an explicit block
  hash, `block_info(None)`, or reading the events of a submitted
  transaction.
  `header`, `next_chain_event` and archive reads do not. If following again
  gives no finalized block, an operation that needs one fails with
  `Error::Node("no finalized block is pinned")`.
- `submit` returns an `Error::Decode` when a transaction event names a
  malformed block hash, including a `bestChainBlockIncluded` event while it
  waits for finalization, although the transaction was already sent.
- A `finalized` event that names no finalized block keeps the current
  finalized block pinned; only its pruned blocks are unpinned.

### Added

- `fork` feature: `Sube::connect("fork:<snapshot>")` boots an in-process
  fork of a live chain with `sube-fork`, so development builds can use a
  fork and production builds a node or light client with the same code.
  `Sube::connect_fork` opens a session on a shared fork, `Sube::fork`
  returns it for dev operations, and `sube::fork` re-exports the engine.
- `Sube::dev` gives the development operations of a fork (`sube::dev::Dev`):
  `endow` creates a funded account and counts it in the issuance,
  `timestamp` reads the runtime's clock and `advance` builds a block a number
  of relay chain blocks later.
- Metadata-driven V4 address/signature encoding, 64-block mortal checkpoints,
  optional-extension `None` defaults, transaction diagnostics and receipts.
- `Signer::signature_variant` names the metadata signature variant a signer
  produces (`&str`, default `"Sr25519"`).
- Optional `libwallet` adapter for ordinary wallet signers.
- `EncodedExtrinsic::from_assembled` length-prefixes an extrinsic that was
  assembled apart from `build_transaction`, for `submit_transaction`.
  `ChainContext` is `Clone`, `Debug`, `PartialEq` and `Eq`, and
  `ChainContext::expires_at` gives the last block its transactions are valid
  in.
- Non-mutating `sube query` and `sube tx` CLI commands.
- `prepare_batch_all` and `Sube::prepare_batch_all` make one
  `Utility.batch_all` call of several prepared calls.
- `ValidityError` reads an encoded `TransactionValidityError`.

### Fixed

- Bytes that start with `0x` are hashed as they are. sube read them as hex
  text: a storage key whose encoding starts with those bytes was hashed as
  nothing, or as the bytes the rest decodes to, so `System/BlockHash/30768`
  and `System/BlockHash/96304` asked for one wrong key, and so did an account
  that starts with them. A signature payload over 256 bytes that starts with
  them, which is one whose call has pallet index 48 and call index 120, was
  signed as the hash of something else, a signature the chain refuses.
- `LibwalletSigner` with `SignatureScheme::Ecdsa` gives the signer the
  blake2-256 hash of the payload, which a chain verifies an ECDSA signature
  against, to sign as it is. It gave the payload, of which libwallet's
  secp256k1 pair signed the first 32 bytes: no signature of that pair was
  valid on a chain. A signer that hashes what it is given, as sp-core's pair
  does, signed validly and now signs the hash of the hash: such a signer is
  not for this scheme.
- With the `libwallet` feature, `ws`, `wss` and `smoldot-std` turn on
  libwallet's `rand` feature, which an sr25519 pair needs to sign. With `ws`
  or `wss` and without it the first signature panicked, and sube's own tests
  did not show it, since they turn the feature on themselves. A build with
  another backend turns it on itself, and gets libwallet's
  `SigningError::NoRandomness` from signing until it does. So does a build
  that uses a libwallet pair with `smoldot-std` and without this feature: it
  signed, with the randomness smoldot turns on in schnorrkel.
- A storage query whose key text cannot be encoded as the key's type fails
  with `Error::Encode`. It used to be answered for another key, mostly an
  empty one: `System/Account/hello`, hex that is not hex, a number out of
  range.
- Signed transactions could not be built from V14 metadata (what
  `Metadata_metadata` returns), which declares no address or signature type;
  they now fall back to `MultiAddress::Id` and `MultiSignature`.
- Transaction extensions that are newtypes were serialized without type
  information: `CheckNonce` went out as 8 raw bytes instead of a compact
  integer, so no runtime could decode the transaction.
- Struct fields given as a map were encoded by position, ignoring their
  names: a misnamed field encoded silently into wrong bytes, and JSON
  bodies (whose keys are sorted) failed or mis-encoded. Fields are now
  matched by name; unknown or missing fields are errors, and a missing
  `Option` field is `None`. An `Option` takes a bare value, not
  `{"Some": ..}`.
- Serializing dynamic values for types wrapped in more than one newtype (e.g.
  a `BoundedBTreeSet` of tuples) produced wrong SCALE bytes.
- A serialized Rust `Option` with type information got its `Some` tag twice,
  and a null for an `Option` type was encoded as `Some` with no payload; it
  is now `None`.
- Receipts never had events: they were read through `archive_v1_storage`
  with the wrong event names, and the error was dropped. Events are now read
  at the transaction's block with `chainHead_v1_storage`, falling back to the
  archive API, which not every node offers.
- Queries at a block hash hold that block's pin, so the unpin flush before
  the query can't release it.

### Maintenance

- Dependencies updated: `blake2` 0.11, `smoldot-light` 4.0, `gloo-net` 0.8,
  `mbedtls-rs` 0.3 (`ws-edge`). Storage hashing output is unchanged and now
  covered by BLAKE2 known-answer tests.
- The workspace uses the MSRV-aware resolver (`resolver = "3"`), so fresh
  resolves pick dependency versions compatible with the declared
  `rust-version`.
- The bare-metal QEMU smoke test applies its linker script from `build.rs`, so
  it no longer depends on the directory cargo runs from.
- Fixed lints reported by newer Clippy releases.

## 1.0.0

First stable release.

### Breaking changes

- The default feature set is empty. Enable `wss`, `ws-web`, `ws-edge`, or a
  smoldot feature for a connected backend.
- `SignerFn::new` accepts an exact `[u8; 32]` account ID; the panicking generic
  tuple conversion was removed.
- `Signer::sign` and `ExtrinsicAssembler::assemble` are async trait methods.
- `Sube::set_metadata` replaces mutable access to its internal `Rc`.
- The lossy `Response -> Vec<u8>` conversion was removed. Use
  `Response::into_value` or match the response explicitly.
- Embedded `connect_edge` consumes `EdgeResources` containing unique static
  stack/RX/TX resources. `EdgeNet` was removed, and `wss://` now requires an
  explicit DER-encoded CA certificate instead of disabling verification.

### Maintenance

- Metadata is owned per connection rather than stored in an unsafe global
  cache, preventing stale runtime and cross-chain metadata reuse.
- Query resolution is shared across normal and block-hash queries.
- JSON-RPC envelopes are parsed structurally, including nested and escaped
  values.
- Native TLS uses Rustls/WebPKI; edge transport dependencies and smoldot are
  updated to their current release lines.
- The CLI is part of the workspace and keeps the non-`Send` client entirely on
  its worker thread.
