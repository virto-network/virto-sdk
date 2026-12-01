//! The typed sr25519 pair, from outside the crate.

use libwallet::{sr25519, Pair, Signer};

#[test]
fn a_seed_gives_a_typed_pair_that_signs() {
    let pair = <sr25519::Pair as Pair>::from_bytes(&[7; 32]).expect("a 32-byte seed");
    let public: sr25519::Public = pair.public();
    // The account subkey derives from the seed 0x0707…07.
    assert_eq!(
        public,
        [
            124, 15, 70, 157, 59, 211, 64, 186, 231, 24, 32, 63, 163, 12, 160, 113, 165, 227, 124,
            117, 30, 137, 29, 189, 237, 131, 123, 33, 61, 69, 217, 29
        ]
    );
    smol::block_on(async {
        let signature: sr25519::Signature =
            Signer::sign_msg(&pair, b"a message").await.expect("signs");
        assert!(Signer::verify(&pair, b"a message", signature).await);
        assert!(!Signer::verify(&pair, b"another message", signature).await);
    });
    assert!(<sr25519::Pair as Pair>::from_bytes(&[7; 31]).is_none());
}

#[test]
fn a_pair_prints_its_public_key_and_nothing_else() {
    let pair = <sr25519::Pair as Pair>::from_bytes(&[7; 32]).expect("a 32-byte seed");
    assert_eq!(
        format!("{pair:?}"),
        "sr25519::Pair(0x7c0f469d3bd340bae718203fa30ca071a5e37c751e891dbded837b213d45d91d)"
    );
    let any = libwallet::any::Pair::from(pair);
    assert_eq!(format!("{any:?}"), "Sr25519(\"<redacted>\")");
}

#[test]
fn a_derived_pair_is_another_key() {
    use libwallet::Derive;
    let root = <sr25519::Pair as Pair>::from_bytes(&[7; 32]).expect("a 32-byte seed");
    let hard = root.derive("//session");
    let soft = root.derive("/session");
    assert_ne!(hard.public(), root.public());
    assert_ne!(soft.public(), root.public());
    assert_ne!(hard.public(), soft.public());
    assert_eq!(root.derive("//session").public(), hard.public());
    // A path without a junction is the same key.
    assert_eq!(root.derive("").public(), root.public());
}

#[test]
fn a_seed_is_its_first_32_bytes() {
    let pair = <sr25519::Pair as Pair>::from_bytes(&[7; 32]).expect("a 32-byte seed");
    let longer = <sr25519::Pair as Pair>::from_bytes(&[7; 64]).expect("a longer seed");
    assert_eq!(longer.public(), pair.public());
}

/// Keys of paths with long names, as sp-core 38.1.0 derives them from the
/// seed of sevens: `sp_core::sr25519::Pair::from_string("0x0707…07//xx…x")`.
/// A name of 32 bytes or more is hashed, so each of these is another key.
#[test]
fn a_long_name_derives_the_key_substrate_derives() {
    use libwallet::Derive;
    let root = <sr25519::Pair as Pair>::from_bytes(&[7; 32]).unwrap();
    let public = |path: String| -> String {
        root.derive(&path).public().iter().map(|byte| format!("{byte:02x}")).collect()
    };
    let x = |count: usize| "x".repeat(count);
    for (path, key) in [
        (format!("//{}", x(31)), "2ed6e9021d745a9de13ad93947813a6c0b84a3f4aef1a92bd9b99edde870aa4b"),
        (format!("//{}", x(32)), "207a603f4c49aa3f5ff20acb0fef7588150258fc8a8d23bd426f3b3d01e73b14"),
        (format!("/{}", x(32)), "aa8515eae6a05df040da893e7d5dcf3e029ad5e60bee305b4dbeec8baf9b4e6c"),
        (format!("//{}", x(64)), "a4508f388e3ed377b3887de64e81ed95d95dfef7e5f97a0319b2f575be9a3224"),
    ] {
        assert_eq!(public(path), key);
    }
    // Names that start alike are not the same key.
    assert_ne!(public(format!("//{}-one", x(31))), public(format!("//{}-two", x(31))));
}
