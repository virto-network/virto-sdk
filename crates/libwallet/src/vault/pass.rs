use core::marker::PhantomData;
use std::ffi::OsStr;
use std::io::ErrorKind;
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
/// What follows the name of an entry in the name of a file that is being
/// written for it.
const TEMPORARY_MARK: &str = ".libwallet-tmp-";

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

    /// The entry to use, `default` when none is named. The first 32 bytes
    /// of `name` are a path under `libwallet_accounts` in the store, and the
    /// entry is the file of that path with the extension `gpg`: for
    /// `team/alice` it is `libwallet_accounts/team/alice.gpg`. A path with a
    /// `..` in it, or with no name at all, is [`Error::SecretPath`] when the
    /// vault is used.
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

    /// The file of an account's entry: the parts of the name under the
    /// directory of the entries, with the extension of a secret unless the
    /// name has it. Nothing in the name is expanded, and a name that steps
    /// up from a directory is refused.
    fn secret_path(&self, account: &str) -> Result<PathBuf, Error> {
        let mut path = self.store.root.join(DEFAULT_DIR);
        let mut parts = 0;
        for part in Path::new(account).components() {
            match part {
                Component::Normal(part) => {
                    path.push(part);
                    parts += 1;
                }
                // `/alice` and `./alice` are the entry of `alice`.
                Component::RootDir | Component::CurDir => {}
                Component::ParentDir | Component::Prefix(_) => return Err(Error::SecretPath),
            }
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
    /// The secret is written to a file of its own beside the entry, and
    /// then renamed onto it or, when it must not replace anything, linked
    /// there, which fails where something already is. Either way the entry
    /// appears whole. Where the file system has no links, the entry is
    /// created as a new file and written, which also fails where something
    /// is, but shows the entry while it is being written.
    fn write(&self, account: &str, value: String, replace: bool) -> Result<bool, Error> {
        use rand_core::RngCore;

        let target = self.secret_path(account)?;
        let recipients = self.store.recipients().map_err(|_| Error::Encrypt)?;
        // prs panics when asked to encrypt for nobody.
        if recipients.keys().is_empty() {
            return Err(Error::Encrypt);
        }
        if let Some(directory) = target.parent() {
            std::fs::create_dir_all(directory).map_err(|_| Error::Store)?;
        }
        // A name no other writer has, in this process or another.
        let mut temporary = target.clone().into_os_string();
        temporary.push(format!("{TEMPORARY_MARK}{:016x}", rand_core::OsRng.next_u64()));
        let temporary = PathBuf::from(temporary);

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
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
                    Err(_) => copy_to_new(&temporary, &target),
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

/// Copy `from` to `to`, which must not exist. Says whether it did: not when
/// something is at `to`.
fn copy_to_new(from: &Path, to: &Path) -> Result<bool, Error> {
    // Before anything is made: with nothing to copy, nothing is.
    let mut from = std::fs::File::open(from).map_err(|_| Error::Store)?;
    let mut new = match std::fs::OpenOptions::new().write(true).create_new(true).open(to) {
        Ok(new) => new,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(false),
        Err(_) => return Err(Error::Store),
    };
    if std::io::copy(&mut from, &mut new).is_err() {
        // A part of an entry is no entry. This is the file made above.
        drop(new);
        let _ = std::fs::remove_file(to);
        return Err(Error::Store);
    }
    Ok(true)
}

/// Remove the files of writes beside the entry at `path`: its name, the
/// mark, and the sixteen digits `write` ends such a name with. They are what
/// a write that was cut short left, or the file of one that is under way,
/// which then fails.
fn remove_leftovers(path: &Path) {
    let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let mut prefix = name.to_os_string();
    prefix.push(TEMPORARY_MARK);
    let Ok(files) = std::fs::read_dir(directory) else {
        return;
    };
    for file in files.flatten() {
        let name = file.file_name();
        let digits = name.as_encoded_bytes().strip_prefix(prefix.as_encoded_bytes());
        if digits.is_some_and(|digits| digits.len() == 16 && digits.iter().all(u8::is_ascii_hexdigit)) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Whether something is at `path`, be it a link to a file that is away. Only
/// an answer that nothing is there says so: a directory that cannot be read
/// is an error.
fn is_there(path: &Path) -> Result<bool, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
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
        // A write that was cut short may have left the secret in a file of
        // its own, which is forgotten with the entry.
        remove_leftovers(&path);
        match std::fs::remove_file(path) {
            Ok(()) => {
                self.entropy = None;
                Ok(())
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                self.entropy = None;
                Ok(())
            }
            Err(_) => Err(Error::Store),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of a test's own, removed with it.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("libwallet-{name}-{}", std::process::id()));
            std::fs::create_dir(&path).unwrap();
            Scratch(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Where the file system has no links, a new entry is a new file: one
    /// that is there is neither replaced nor written to.
    #[test]
    fn a_copy_is_made_only_where_nothing_is() {
        let scratch = Scratch::new("copy");
        let (from, to) = (scratch.0.join("from"), scratch.0.join("to"));
        std::fs::write(&from, b"a secret").unwrap();

        assert!(matches!(copy_to_new(&from, &to), Ok(true)));
        assert_eq!(std::fs::read(&to).unwrap(), b"a secret");

        std::fs::write(&from, b"another").unwrap();
        assert!(matches!(copy_to_new(&from, &to), Ok(false)));
        assert_eq!(std::fs::read(&to).unwrap(), b"a secret");

        // A copy that fails leaves nothing where it was going.
        let missing = scratch.0.join("missing");
        let new = scratch.0.join("new");
        assert!(matches!(copy_to_new(&missing, &new), Err(Error::Store)));
        assert!(!new.exists());
    }

    /// What a write left beside an entry goes with the entry. Other
    /// entries stay, also ones whose names start like such a file's.
    #[test]
    fn leftovers_of_an_entry_are_removed() {
        let scratch = Scratch::new("leftovers");
        let file = |name: &str| scratch.0.join(name);
        for name in [
            "alice.gpg",
            "alice.gpg.libwallet-tmp-0123456789abcdef",
            "alice.gpg.libwallet-tmp-0123456789abcdef.gpg",
            "alice.gpg.libwallet-tmp-x.gpg",
            "alice.gpg.other",
            "alicia.gpg.libwallet-tmp-0123456789abcdef",
        ] {
            std::fs::write(file(name), b"").unwrap();
        }
        remove_leftovers(&file("alice.gpg"));
        let mut left: Vec<_> = std::fs::read_dir(&scratch.0)
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "alice.gpg",
                "alice.gpg.libwallet-tmp-0123456789abcdef.gpg",
                "alice.gpg.libwallet-tmp-x.gpg",
                "alice.gpg.other",
                "alicia.gpg.libwallet-tmp-0123456789abcdef"
            ]
        );
    }
}
