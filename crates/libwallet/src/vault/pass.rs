use core::marker::PhantomData;
use core::sync::atomic::{AtomicU64, Ordering};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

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

/// Where in the store the entries are, each in a file named after its
/// account with this extension.
const DEFAULT_DIR: &str = "libwallet_accounts";
const SECRET_EXTENSION: &str = "gpg";

impl<Id> Pass<Id> {
    /// A store at `store_path`. With a language, unlocking an account that
    /// has no entry writes one with a new phrase in that language. An entry
    /// that is there and cannot be read is an error, and is left as it is.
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

    /// The entry to use, `default` when none is named: the file
    /// `libwallet_accounts/<name>.gpg` of the store, for the first 32 bytes
    /// of `name`. A name is a relative path of plain parts, so `team/alice`
    /// is one and `../alice` is not: such a name is [`Error::SecretPath`]
    /// when the vault is used.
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
        // for a key that is away or an agent that is locked, still holds a
        // secret.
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
        // The file `upsert` and `generate_phrase` write, and no other.
        let path = self.secret_path(account)?;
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

    /// The file of an account's entry. It is made of the name as it is
    /// given: nothing in it is expanded, and it cannot leave the directory
    /// of the entries.
    fn secret_path(&self, account: &str) -> Result<PathBuf, Error> {
        let mut path = self.store.root.join(DEFAULT_DIR);
        let mut parts = 0;
        for part in Path::new(account).components() {
            let Component::Normal(part) = part else {
                return Err(Error::SecretPath);
            };
            path.push(part);
            parts += 1;
        }
        if parts == 0 {
            return Err(Error::SecretPath);
        }
        if path.extension() != Some(OsStr::new(SECRET_EXTENSION)) {
            path.as_mut_os_string().push(".");
            path.as_mut_os_string().push(SECRET_EXTENSION);
        }
        Ok(path)
    }

    /// Encrypt `value` and make it the account's entry: in place of the one
    /// that is there with `replace`, and only where there is none without.
    /// Says whether it did.
    ///
    /// The entry appears whole or not at all. It is written beside its place
    /// and then renamed onto it, or, when it must not replace anything,
    /// linked there, which fails where something already is.
    fn write(&self, account: &str, value: String, replace: bool) -> Result<bool, Error> {
        static WRITES: AtomicU64 = AtomicU64::new(0);

        let target = self.secret_path(account)?;
        let recipients = self.store.recipients().map_err(|_| Error::Encrypt)?;
        // prs panics when asked to encrypt for nobody.
        if recipients.keys().is_empty() {
            return Err(Error::Encrypt);
        }
        if let Some(directory) = target.parent() {
            std::fs::create_dir_all(directory).map_err(|_| Error::Store)?;
        }
        // A name of this write only, so that two writers do not share a file
        // and nothing left behind is written through.
        let mut temporary = target.clone().into_os_string();
        temporary.push(format!(
            ".libwallet-tmp-{}-{}",
            std::process::id(),
            WRITES.fetch_add(1, Ordering::Relaxed)
        ));
        let temporary = PathBuf::from(temporary);
        let _ = std::fs::remove_file(&temporary);

        let placed = crypto::context(&crypto::Config::from(Proto::Gpg))
            .map_err(|_| Error::Encrypt)
            .and_then(|mut context| {
                context
                    .encrypt_file(&recipients, Plaintext::from(value), &temporary)
                    .map_err(|_| Error::Encrypt)
            })
            .and_then(|()| {
                if replace {
                    return std::fs::rename(&temporary, &target).map(|()| true).map_err(|_| Error::Store);
                }
                match std::fs::hard_link(&temporary, &target) {
                    Ok(()) => Ok(true),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                    Err(_) => Err(Error::Store),
                }
            });
        // Gone already when it was renamed.
        let _ = std::fs::remove_file(&temporary);
        placed
    }

    /// Write a new phrase as the account's entry, unless there is one by
    /// now, which is then the account's: another vault made it meanwhile.
    #[cfg(all(feature = "rand", feature = "mnemonic"))]
    fn generate_phrase(&self, account: &str, lang: Language) -> Result<String, Error> {
        let phrase = crate::util::gen_phrase(&mut rand_core::OsRng, lang);
        if self.write(account, phrase.to_string(), false)? {
            Ok(phrase.phrase().to_string())
        } else {
            self.get_phrase(account)
        }
    }
}

/// Whether something is at `path`, be it a link to a file that is away. Only
/// an answer that nothing is there says so: a directory that cannot be read
/// is an error.
fn is_there(path: &Path) -> Result<bool, Error> {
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
    /// No longer returned: an entry is the file of its name.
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
        self.write(account, crate::chain::encode_raw_secret(secret), true)?;
        self.entropy = None;
        Ok(())
    }

    fn delete(&mut self) -> Result<(), Self::Error> {
        let account = self.account.as_deref().unwrap_or("default");
        let path = self.secret_path(account)?;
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
