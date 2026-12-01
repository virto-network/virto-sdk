use core::marker::PhantomData;

use keyring;
use crate::{Language, Mnemonic};

const SERVICE: &str = "libwallet_account";

/// A key store backed by the OS secure store (keychain/credential manager).
/// Wrap with `Substrate<OSKeyring<..>>` to produce substrate-compatible signers.
pub struct OSKeyring<S> {
    /// `None` when the credential store failed to initialize, so that
    /// constructing a vault can't fail; use reports [`Error::Keyring`].
    entry: Option<keyring::Entry>,
    entropy: Option<zeroize::Zeroizing<Vec<u8>>>,
    auto_generate: Option<Language>,
    _phantom: PhantomData<S>,
}

impl<S> OSKeyring<S> {
    /// The entry of `uname`. With a language, unlocking when the store has
    /// no such entry writes one with a new phrase in that language; an entry
    /// that cannot be read is an error and is left as it is.
    pub fn new(uname: &str, lang: impl Into<Option<Language>>) -> Self {
        OSKeyring {
            entry: keyring::Entry::new(SERVICE, uname).ok(),
            entropy: None,
            auto_generate: lang.into(),
            _phantom: PhantomData,
        }
    }

    fn entry(&self) -> Result<&keyring::Entry, Error> {
        self.entry.as_ref().ok_or(Error::Keyring)
    }

    pub fn update(&self, phrase: &str) -> Result<(), Error> {
        self.entry()?.set_password(phrase).map_err(|_| Error::Keyring)
    }

    pub(crate) fn get(&self) -> Result<zeroize::Zeroizing<String>, Error> {
        self.entry()?
            .get_password()
            .map(zeroize::Zeroizing::new)
            .map_err(|error| match error {
                keyring::Error::NoEntry => Error::NotFound,
                _ => Error::Keyring,
            })
    }

    fn load_entropy(&mut self) -> Result<(), Error> {
        // Only an entry that is not there is made: one that cannot be read
        // still holds a secret, and `generate` would replace it.
        let stored = match (self.get(), self.auto_generate) {
            (Err(Error::NotFound), Some(language)) => self.generate(language)?,
            (stored, _) => stored?,
        };

        if let Some(raw) = crate::chain::decode_raw_secret(&stored) {
            self.entropy = Some(zeroize::Zeroizing::new(raw));
            return Ok(());
        }

        let mnemonic = stored.parse::<Mnemonic>().map_err(|_| Error::BadPhrase)?;

        self.entropy = Some(zeroize::Zeroizing::new(mnemonic.entropy().to_vec()));
        Ok(())
    }

    fn generate(&self, lang: Language) -> Result<zeroize::Zeroizing<String>, Error> {
        let phrase = crate::util::gen_phrase(&mut rand_core::OsRng, lang);
        self.entry()?
            .set_password(phrase.phrase())
            .map_err(|_| Error::Keyring)?;
        Ok(zeroize::Zeroizing::new(phrase.phrase().to_string()))
    }
}

#[derive(Debug)]
pub enum Error {
    Keyring,
    NotFound,
    BadPhrase,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            Error::Keyring => write!(f, "OS Key storage error"),
            Error::NotFound => write!(f, "Key not found"),
            Error::BadPhrase => write!(f, "Mnemonic is invalid"),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for Error {}

impl<S> crate::chain::KeyStore for OSKeyring<S> {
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

impl<S> crate::chain::MutableKeyStore for OSKeyring<S> {
    type Error = Error;

    fn upsert(&mut self, secret: &[u8]) -> Result<(), Self::Error> {
        let encoded = crate::chain::encode_raw_secret(secret);
        self.entry()?
            .set_password(&encoded)
            .map_err(|_| Error::Keyring)?;
        self.entropy = None;
        Ok(())
    }

    fn delete(&mut self) -> Result<(), Self::Error> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {}
            Err(_) => return Err(Error::Keyring),
        }
        self.entropy = None;
        Ok(())
    }
}
