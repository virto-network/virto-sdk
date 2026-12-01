//! The `pass` store, against a GnuPG home and a store of its own in a
//! temporary directory. It needs `gpg`, so it is ignored unless asked for:
//! `cargo test --features std,vault_pass --test vault_pass -- --ignored`.

use libwallet::vault::{pass::Error, Pass};
use libwallet::{KeyStore, Language};
use std::path::Path;
use std::process::Command;

fn gpg(home: &Path, arguments: &[&str]) -> Vec<u8> {
    let output = Command::new("gpg")
        .arg("--homedir")
        .arg(home)
        .args(["--batch", "--yes", "--quiet", "--passphrase", ""])
        .args(arguments)
        .output()
        .expect("gpg runs");
    assert!(output.status.success(), "gpg {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
    output.stdout
}

/// The directory of a test, removed with the agent `gpg` started in it.
struct Scratch(std::path::PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let home = self.0.join("gnupg");
        let _ = Command::new("gpgconf").arg("--homedir").arg(home).args(["--kill", "all"]).status();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "needs gpg"]
fn only_an_entry_that_is_not_there_is_generated() {
    let scratch = Scratch(std::env::temp_dir().join(format!("libwallet-pass-{}", std::process::id())));
    let directory = &scratch.0;
    let (home, store) = (directory.join("gnupg"), directory.join("store"));
    std::fs::create_dir_all(&store).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    // prs runs `gpg`, which finds its keys through this variable.
    std::env::set_var("GNUPGHOME", &home);

    gpg(&home, &["--quick-gen-key", "libwallet test <test@example.invalid>", "default", "default", "never"]);
    let keys = String::from_utf8(gpg(&home, &["--list-keys", "--with-colons"])).unwrap();
    let key = keys
        .lines()
        .find_map(|line| line.strip_prefix("fpr:")?.split(':').find(|field| !field.is_empty()))
        .expect("the key that was made")
        .to_string();
    std::fs::write(store.join(".gpg-id"), &key).unwrap();

    let unlock = |account: &str, generate: Option<Language>| {
        let mut vault = Pass::<()>::new(store.to_str().unwrap(), generate).account(account);
        vault.unlock().map(<[u8]>::to_vec)
    };
    let entry = store.join("libwallet_accounts").join("alice.gpg");

    // Nothing is stored. A vault that does not generate says so.
    assert!(matches!(unlock("alice", None), Err(Error::NotFound)));
    assert!(!entry.exists());

    // One that generates writes the entry, and reads it from then on.
    let secret = unlock("alice", Some(Language::English)).unwrap();
    let written = std::fs::read(&entry).unwrap();
    assert_eq!(unlock("alice", Some(Language::English)).unwrap(), secret);
    assert_eq!(std::fs::read(&entry).unwrap(), written);

    // An entry is found by its whole name.
    assert!(matches!(unlock("ali", None), Err(Error::NotFound)));

    // Without the secret key the entry cannot be read, though a new one could
    // be written, for that takes the public key only. It is left as it is.
    let backup = gpg(&home, &["--export-secret-keys", &key]);
    gpg(&home, &["--delete-secret-keys", &key]);
    assert!(matches!(unlock("alice", Some(Language::English)), Err(Error::Decrypt)));
    assert_eq!(std::fs::read(&entry).unwrap(), written);

    // With the key back it holds the secret it held.
    let exported = directory.join("secret-key.gpg");
    std::fs::write(&exported, backup).unwrap();
    gpg(&home, &["--import", exported.to_str().unwrap()]);
    assert_eq!(unlock("alice", None).unwrap(), secret);
}
