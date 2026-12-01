use core::marker::PhantomData;

use crate::Language;
use prs_lib::{
    crypto::{self, IsContext, Proto},
    store::Store,
    Plaintext,
};

/// A key store backed by a `pass`-compatible GPG repository.
/// Wrap with `Substrate<Pass<..>>` to produce substrate-compatible signers.
pub struct Pass<Id> {
    store: Store,
    entropy: Option<zeroize::Zeroizing<Vec<u8>>>,
    auto_generate: Option<Language>,
    account: Option<arrayvec::ArrayString<32>>,
    _phantom_data: PhantomData<Id>,
}

const DEFAULT_DIR: &str = "libwallet_accounts/";

impl<Id> Pass<Id> {
    /// A store at `store_path`. With a language, unlocking an account that
    /// has no entry writes one with a new phrase in that language; an entry
    /// that is there and cannot be read is an error and is left as it is.
    pub fn new<P: AsRef<str>>(store_path: P, lang: impl Into<Option<Language>>) -> Self {
        let store = Store::open(store_path).unwrap();

        Pass {
            store,
            entropy: None,
            auto_generate: lang.into(),
            account: None,
            _phantom_data: Default::default(),
        }
    }

    /// The entry to use, `default` when none is named. An entry is found by
    /// its whole name.
    pub fn account(mut self, name: &str) -> Self {
        let mut buf = arrayvec::ArrayString::new();
        let len = name.len().min(32);
        let _ = buf.try_push_str(&name[..len]);
        self.account = Some(buf);
        self
    }

    fn load_entropy(&mut self) -> Result<(), Error> {
        let account = self.account.as_deref().unwrap_or("default");

        // Only an entry that is not there is made: one that cannot be read,
        // for a key that is missing or an agent that is locked, still holds
        // a secret.
        let stored = match (self.get_phrase(account), self.auto_generate) {
            (Err(Error::NotFound), Some(language)) => self.generate_phrase(account, language)?,
            (stored, _) => stored?,
        };

        if let Some(raw) = crate::chain::decode_raw_secret(&stored) {
            self.entropy = Some(zeroize::Zeroizing::new(raw));
            return Ok(());
        }

        let mnemonic = stored
            .parse::<crate::Mnemonic>()
            .map_err(|_| Error::Plaintext)?;

        self.entropy = Some(zeroize::Zeroizing::new(mnemonic.entropy().to_vec()));
        Ok(())
    }

    fn get_phrase(&self, account: &str) -> Result<String, Error> {
        // The file `upsert` and `generate_phrase` write, and no other: an
        // entry is found by its whole name.
        let path = self.secret_path(account, false)?;
        if !is_there(&path)? {
            return Err(Error::NotFound);
        }
        let plaintext = crypto::context(&crypto::Config::from(Proto::Gpg))
            .map_err(|_e| Error::Decrypt)?
            .decrypt_file(&path)
            .map_err(|_e| Error::Decrypt)?;

        plaintext
            .unsecure_to_str()
            .map(|s| s.to_string())
            .map_err(|_e| Error::Plaintext)
    }

    fn secret_path(&self, account: &str, create_dirs: bool) -> Result<std::path::PathBuf, Error> {
        let mut secret_path = String::from(DEFAULT_DIR);
        secret_path.push_str(account);
        self.store
            .normalize_secret_path(secret_path, None, create_dirs)
            .map_err(|_| Error::SecretPath)
    }

    fn atomic_upsert(&self, account: &str, value: String) -> Result<(), Error> {
        let target = self.secret_path(account, true)?;
        let temporary = target.with_extension("gpg.libwallet-tmp");
        let plaintext = Plaintext::from(value);
        let result = crypto::context(&crypto::Config::from(Proto::Gpg))
            .map_err(|_| Error::Encrypt)?
            .encrypt_file(
                &self.store.recipients().map_err(|_| Error::Encrypt)?,
                plaintext,
                &temporary,
            )
            .map_err(|_| Error::Encrypt);
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
            return result;
        }
        std::fs::rename(&temporary, &target).map_err(|_| {
            let _ = std::fs::remove_file(&temporary);
            Error::Store
        })
    }

    /// Write a new phrase as the account's entry, which must not exist.
    #[cfg(all(feature = "rand", feature = "mnemonic"))]
    fn generate_phrase(&self, account: &str, lang: Language) -> Result<String, Error> {
        if is_there(&self.secret_path(account, false)?)? {
            return Err(Error::Store);
        }
        let phrase = crate::util::gen_phrase(&mut rand_core::OsRng, lang);
        self.atomic_upsert(account, phrase.to_string())?;
        Ok(phrase.phrase().to_string())
    }
}

/// Whether something is at `path`, be it a link to a file that is away. Only
/// an answer that nothing is there says so: a directory that cannot be read
/// is an error.
fn is_there(path: &std::path::Path) -> Result<bool, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Error::Store),
    }
}

#[derive(Debug)]
pub enum Error {
    Store,
    NotFound,
    /// No longer returned: an entry is found by its whole name.
    AmbiguousMatch,
    SecretPath,
    Encrypt,
    Decrypt,
    Plaintext,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            Error::Store => write!(f, "Store load error"),
            Error::NotFound => write!(f, "Secret not found"),
            Error::AmbiguousMatch => write!(f, "Multiple secrets match, specify a unique name"),
            Error::SecretPath => write!(f, "Could not unwrap the secret path"),
            Error::Encrypt => write!(f, "Could not encrypt the secret"),
            Error::Decrypt => write!(f, "Could not decrypt the secret"),
            Error::Plaintext => write!(f, "Could not generate or unwrap the plaintext"),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for Error {}

impl<Id> crate::chain::KeyStore for Pass<Id> {
    type Error = Error;
    fn unlock(&mut self) -> Result<&[u8], Self::Error> {
        if self.entropy.is_none() {
            self.load_entropy()?;
        }
        self.entropy
            .as_deref()
            .map(Vec::as_slice)
            .ok_or(Error::NotFound)
    }
}

impl<Id> crate::chain::MutableKeyStore for Pass<Id> {
    type Error = Error;

    fn upsert(&mut self, secret: &[u8]) -> Result<(), Self::Error> {
        let account = self.account.as_deref().unwrap_or("default");
        self.atomic_upsert(account, crate::chain::encode_raw_secret(secret))?;
        self.entropy = None;
        Ok(())
    }

    fn delete(&mut self) -> Result<(), Self::Error> {
        let account = self.account.as_deref().unwrap_or("default");
        let path = self.secret_path(account, false)?;
        match std::fs::remove_file(path) {
            Ok(()) => {
                self.entropy = None;
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.entropy = None;
                Ok(())
            }
            Err(_) => Err(Error::Store),
        }
    }
}
