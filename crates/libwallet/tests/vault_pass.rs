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
        for action in [["--kill", "all"].as_slice(), &["--remove-socketdir"]] {
            let _ = Command::new("gpgconf").arg("--homedir").arg(&home).args(action).status();
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "needs gpg"]
fn only_an_entry_that_is_not_there_is_generated() {
    // A directory of this test's own: one that is there already is not used,
    // nor removed.
    let directory = std::env::temp_dir().join(format!("libwallet-pass-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let scratch = Scratch(directory);
    let directory = &scratch.0;
    let (home, store) = (directory.join("gnupg"), directory.join("store"));
    std::fs::create_dir(&store).unwrap();
    std::fs::create_dir(&home).unwrap();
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

    // An entry is the file of its name: the start of a name is another
    // entry, and a name does not reach outside the directory of the entries.
    assert!(matches!(unlock("ali", None), Err(Error::NotFound)));
    for name in ["../alice", "x/../alice", "..", ""] {
        assert!(matches!(unlock(name, Some(Language::English)), Err(Error::SecretPath)));
    }
    assert_eq!(unlock("./alice", Some(Language::English)).unwrap(), secret);
    assert_eq!(std::fs::read(&entry).unwrap(), written);

    // Vaults that unlock an account with no entry at once make one entry,
    // and all of them answer with what it holds.
    let made: Vec<_> = std::thread::scope(|scope| {
        let unlocks: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| unlock("team/bob", Some(Language::English)).unwrap()))
            .collect();
        unlocks.into_iter().map(|unlock| unlock.join().unwrap()).collect()
    });
    let stored = unlock("team/bob", None).unwrap();
    assert!(made.iter().all(|secret| *secret == stored));
    let files: Vec<_> = std::fs::read_dir(store.join("libwallet_accounts").join("team"))
        .unwrap()
        .map(|file| file.unwrap().file_name())
        .collect();
    assert_eq!(files, ["bob.gpg"]);

    // Without the secret key the entry cannot be read, though a new one could
    // be written, for that takes the public key only. It is left as it is.
    // The agent keeps secret keys as files in a directory of its home, which
    // is put aside here, and makes that directory again when it starts.
    let (keys, aside) = (home.join("private-keys-v1.d"), home.join("private-keys-aside"));
    let restart_agent = || {
        let _ = Command::new("gpgconf").arg("--homedir").arg(&home).args(["--kill", "gpg-agent"]).status();
    };
    std::fs::rename(&keys, &aside).unwrap();
    restart_agent();
    assert!(matches!(unlock("alice", Some(Language::English)), Err(Error::Decrypt)));
    assert_eq!(std::fs::read(&entry).unwrap(), written);

    // With the key back it holds the secret it held.
    restart_agent();
    let _ = std::fs::remove_dir(&keys);
    std::fs::rename(&aside, &keys).unwrap();
    assert_eq!(unlock("alice", None).unwrap(), secret);
}
