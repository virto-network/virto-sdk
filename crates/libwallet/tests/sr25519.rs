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
