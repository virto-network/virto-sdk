# Changelog

## Unreleased

- libwallet declares GPL-3.0-or-later, like the rest of the Virto SDK.
- The typed key pairs are public as `libwallet::sr25519`, `ed25519` and
  `secp256k1`, each with its `Pair`, `Public` and `Signature`, for a caller
  that knows its algorithm.

### Fixed

- The `Pass` and `OSKeyring` stores made with a language wrote a new phrase
  over the stored one whenever reading it failed, for instance with the GPG
  key away or the agent locked, so the accounts of the old phrase were lost.
  A phrase is now generated only when the store has no entry. Any other
  failure is an error, as it is without a language.
- `Pass` puts a generated phrase only where no file is. Vaults that unlock an
  account with no entry at the same time make one entry, and each answers
  with it or with an error; each used to answer with a phrase of its own, of
  which one was kept.
- `Pass` answers `Error::Encrypt` for a store with no key to encrypt for,
  such as one without a `.gpg-id`. Generating in one panicked.

### Breaking changes

- A `Pass` account reads the file it writes, `libwallet_accounts/<name>.gpg`
  in the store for the first 32 bytes of the name, and no other. Reading
  used to take the only secret anywhere in the store whose path contained
  the name, so `ali` unlocked `alice`, and answered `AmbiguousMatch`, not
  `NotFound`, when there was none. A vault made with a language now writes a
  new entry for such a name, where it read the other one. A `$VAR` in a name
  is no longer expanded when writing. A name with a part that is `..`, such
  as `../alice`, is `Error::SecretPath`, and one that ends in `/`, which
  could not be written, is the entry of the name before it.
- `sr25519::Pair`, the payload of `any::Pair::Sr25519`, is a type of its own
  and no longer `schnorrkel::Keypair`. It is made from a seed or derived from
  another pair: a schnorrkel key pair or an expanded secret key cannot be
  turned into one, and `any::Pair` is no longer `From<schnorrkel::Keypair>`.
  Its secret key cannot be read, it is not `Clone`, and its `Debug` output is
  the public key, where schnorrkel's printed the secret key. It implements
  `Zeroize` and is wiped when dropped.
  Code that took the schnorrkel key pair out of `any::Pair::Sr25519` loses
  what only schnorrkel offers: its public and secret key fields, its bytes,
  signing with another context, and VRF.
- A secp256k1 pair, and so the Ethereum, Bitcoin and Cosmos signers, signs
  and verifies a digest of 32 bytes and nothing else. `sign_msg` with any
  other length is the new `SigningError::NotADigest`, and `verify` is
  `false`. `sign_msg` took 16 bytes or more and `verify` any length; both
  used the first 32 bytes, padding fewer with zeros, so the signature of a
  longer message was one of every message with the same first 32 bytes. A
  caller hashes what it signs as its chain does, which the pair never did.
  Code that matches every variant of `SigningError` has one more.
- **Substrate keys of paths with a long name change.** For a junction name
  of 32 bytes or more, the junction is the blake2-256 hash of the name's
  SCALE encoding, as in Substrate. libwallet cut the name to 31 bytes, so
  `//<31 bytes>-one` and `//<31 bytes>-two` were one key, and neither was
  the key sp-core derives. Shorter names, and numbers that fit a `u64`
  however long they are written, derive the keys they did. To keep using an
  account of such a path, derive it with the name cut to its first 31 bytes,
  which gives the old key. Two kinds of name have no such path: one in which
  a character lies across the 31st and 32nd bytes, and one whose first 31
  bytes read as a number. The `sr25519` feature now depends on `blake2`.
- Signing with an sr25519 pair in a build without the `rand` feature is the
  new `SigningError::NoRandomness`; it was a panic inside schnorrkel. The
  default features are such a build. A build that turned on schnorrkel's
  `getrandom` feature itself, or had it from another crate, and not `rand`,
  signed and now has to turn `rand` on. Code that matches every variant of
  `SigningError` has one more.

## 0.4.0

### Breaking changes

- **Ethereum, Bitcoin, Solana and Cosmos accounts change.** These vaults now
  derive their seed with standard BIP39 (PBKDF2 over the mnemonic *phrase*), so
  a phrase produces the same accounts as MetaMask, Ledger, Phantom and other
  BIP39 wallets. They previously used the Substrate seed (PBKDF2 over the
  mnemonic *entropy*), so accounts derived by earlier versions will not match.
  libwallet can no longer sign for an old account. To move its funds, derive
  its private key with `seed_from_entropy`, the chain's BIP32/SLIP-10 path and
  `bip32::ExtendedKey` or `bip32::Slip10Key`, and import that key into another
  wallet. Substrate accounts are unchanged.
- These vaults need entropy of a BIP39 length (16 to 32 bytes, in steps of 4,
  i.e. 12 to 24 words). Other lengths, such as a 64-byte `Simple` store, now
  fail with `VaultError::Derivation`. They derive with an empty BIP39
  passphrase.
- The non-Substrate chain features (`ethereum`, `bitcoin`, `solana`, `cosmos`)
  now enable `mnemonic`.
- `Language` is now `bip0039::BuiltInLanguage` and no longer implements
  `Default`; use `Language::English`.
- `util::gen_phrase` returns `AnyMnemonic`. `Mnemonic` is the English mnemonic
  type, as before.
- secp256k1 `verify` treats the message as a prehash, matching `sign_msg`.
  Previously it hashed the message with SHA-256 first, so it rejected
  signatures produced by `sign_msg`.

### Added

- `bip39_seed` derives the standard BIP39 seed from mnemonic entropy.
- Known-answer tests (`tests/golden_vectors.rs`) pinning seeds, keys and
  deterministic signatures for every chain.

### Maintenance

- Dependencies updated: `k256` 0.14, `ed25519-dalek` 3, `hmac` 0.13,
  `pbkdf2` 0.13, `sha2` 0.11, `sha3` 0.12, `bip0039` 0.14, `keyring` 4,
  `prs-lib` 0.5.
- `keyring` 4 finds credentials stored by `keyring` 1 (verified against the
  Linux Secret Service). `OSKeyring::new` stays infallible: a credential store
  that fails to initialize is reported as `Error::Keyring` on first use.
- secp256k1 signing still rejects prehashes shorter than 16 bytes.
