use alloc::collections::BTreeMap;

use super::register;
use crate::serializer::*;
use codec::{Decode, Encode};
use core::mem::size_of;
use scale_info::{PortableRegistry, TypeInfo};
use serde::Serialize;
use serde_json::to_value;

type Result<T> = core::result::Result<T, crate::Error>;

#[test]
fn primitive_u8() -> Result<()> {
    let mut out = [0u8];
    to_bytes(&mut out[..], &123u8)?;

    let expected = [123];

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn primitive_u16() -> Result<()> {
    const INPUT: u16 = 0xFF_EE;
    let mut out = [0u8; size_of::<u16>()];
    let expected = INPUT.encode();

    to_bytes(out.as_mut(), &INPUT)?;

    assert_eq!(out.as_ref(), expected);
    Ok(())
}

#[test]
fn primitive_u32() -> Result<()> {
    const INPUT: u32 = 0xFF_EE_DD_CC;
    let mut out = [0u8; size_of::<u32>()];
    let expected = INPUT.encode();

    to_bytes(out.as_mut(), &INPUT)?;

    assert_eq!(out.as_ref(), expected);
    Ok(())
}

#[test]
fn primitive_u64() -> Result<()> {
    const INPUT: u64 = 0xFFEE_DDCC_BBAA_9988;
    let mut out = [0u8; size_of::<u64>()];
    let expected = INPUT.encode();

    to_bytes(out.as_mut(), &INPUT)?;

    assert_eq!(out.as_mut(), expected);
    Ok(())
}

#[test]
fn primitive_u128() -> Result<()> {
    const INPUT: u128 = 0xFFEE_DDCC_BBAA_9988_7766_5544_3322_1100;
    let mut out = [0u8; size_of::<u128>()];
    let expected = INPUT.encode();

    to_bytes(out.as_mut(), &INPUT)?;

    assert_eq!(out.as_mut(), expected);
    Ok(())
}

#[test]
fn primitive_i16() -> Result<()> {
    const INPUT: i16 = i16::MIN;
    let mut out = [0u8; size_of::<i16>()];
    let expected = INPUT.encode();

    to_bytes(out.as_mut(), &INPUT)?;

    assert_eq!(out.as_mut(), expected);
    Ok(())
}

#[test]
fn primitive_i32() -> Result<()> {
    const INPUT: i32 = i32::MIN;
    let mut out = [0u8; size_of::<i32>()];
    let expected = INPUT.encode();

    to_bytes(out.as_mut(), &INPUT)?;

    assert_eq!(out.as_mut(), expected);
    Ok(())
}

#[test]
fn primitive_i64() -> Result<()> {
    const INPUT: i64 = i64::MIN;
    let mut out = [0u8; size_of::<i64>()];
    let expected = INPUT.encode();

    to_bytes(out.as_mut(), &INPUT)?;

    assert_eq!(out.as_mut(), expected);
    Ok(())
}

#[test]
fn primitive_bool() -> Result<()> {
    const INPUT: bool = true;
    let mut out = [0u8];
    let expected = INPUT.encode();

    to_bytes(out.as_mut(), &INPUT)?;

    assert_eq!(out.as_mut(), expected);
    Ok(())
}

#[test]
fn str() -> Result<()> {
    const INPUT: &str = "ac orci phasellus egestas tellus rutrum tellus pellentesque";
    let mut out = Vec::<u8>::new();
    let expected = INPUT.encode();

    to_bytes(&mut out, &INPUT)?;

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn bytes() -> Result<()> {
    const INPUT: &[u8] = b"dictumst quisque sagittis purus sit amet volutpat consequat";
    let mut out = Vec::<u8>::new();
    let expected = INPUT.encode();

    to_bytes(&mut out, &INPUT)?;

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn tuple_simple() -> Result<()> {
    const INPUT: (u8, bool, u64) = (0xD0, false, u64::MAX);
    let mut out = Vec::<u8>::new();
    let expected = INPUT.encode();

    to_bytes(&mut out, &INPUT)?;

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn enum_simple() -> Result<()> {
    #[derive(Serialize, Encode)]
    enum X {
        _A,
        B,
    }

    const INPUT: X = X::B;
    let mut out = Vec::<u8>::new();
    let expected = INPUT.encode();

    to_bytes(&mut out, &INPUT)?;

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn tuple_enum_mix() -> Result<()> {
    #[derive(Serialize, Encode)]
    enum X {
        A,
        B,
    }

    let input: (Option<()>, Option<String>, X, X) = (None, Some("hello".into()), X::A, X::B);
    let mut out = Vec::<u8>::new();
    let expected = input.encode();

    to_bytes(&mut out, &input)?;

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn struct_simple() -> Result<()> {
    #[derive(Serialize, Encode)]
    struct Foo {
        a: Bar,
        b: Option<Baz>,
    }
    #[derive(Serialize, Encode)]
    struct Bar(u8);
    #[derive(Serialize, Encode)]
    struct Baz(String, u16);

    let input = Foo {
        a: Bar(0xFF),
        b: Some(Baz("lol".into(), u16::MAX)),
    };
    let mut out = Vec::<u8>::new();
    let expected = input.encode();

    to_bytes(&mut out, &input)?;

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn vec_simple() -> Result<()> {
    let input: Vec<String> = vec!["hello".into(), "beautiful".into(), "people".into()];
    let mut out = Vec::<u8>::new();
    let expected = input.encode();

    to_bytes(&mut out, &input)?;

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn struct_mix() -> Result<()> {
    #[derive(Serialize, Encode)]
    struct Foo<'a> {
        a: Vec<String>,
        b: (Bar<'a>, Bar<'a>, Bar<'a>),
    }
    #[derive(Serialize, Encode)]
    enum Bar<'a> {
        A { thing: &'a str },
        B(Baz),
        C(BTreeMap<String, bool>, i64),
    }
    #[derive(Serialize, Encode)]
    struct Baz;

    let input = Foo {
        a: vec!["hello".into(), "beautiful".into(), "people".into()],
        b: (
            Bar::A { thing: "barbarbar" },
            Bar::B(Baz),
            Bar::C(
                {
                    let mut h = BTreeMap::new();
                    h.insert("key".into(), false);
                    h
                },
                i64::MIN,
            ),
        ),
    };
    let mut out = Vec::<u8>::new();
    let expected = input.encode();

    to_bytes(&mut out, &input)?;

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn str_as_u128() -> Result<()> {
    const INPUT: &str = "340282366920938463463374607431768211455";
    let mut out = [0u8; size_of::<u128>()];
    let expected = u128::MAX.encode();

    let (id, reg) = register(&0u128);

    to_bytes_with_info(out.as_mut(), &INPUT, Some((&reg, id)))?;

    assert_eq!(out.as_mut(), expected);
    Ok(())
}

#[test]
fn json_simple() -> Result<()> {
    #[derive(Debug, Serialize, Encode, TypeInfo)]
    struct Foo {
        a: Bar,
        b: Option<Baz>,
    }
    #[derive(Debug, Serialize, Encode, TypeInfo)]
    struct Bar(u8);
    #[derive(Debug, Serialize, Encode, TypeInfo)]
    struct Baz(String, i32);

    let input = Foo {
        a: Bar(0xFF),
        b: Some(Baz("lol".into(), i32::MIN)),
    };
    let mut out = Vec::<u8>::new();
    let expected = input.encode();
    let (id, reg) = register(&input);

    let json_input = to_value(&input).unwrap();
    to_bytes_with_info(&mut out, &json_input, Some((&reg, id)))?;

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn json_mix() -> Result<()> {
    #[derive(Debug, Serialize, Encode, TypeInfo)]
    struct Foo {
        a: Vec<String>,
        b: (Bar, Bar, Bar),
    }
    #[derive(Debug, Serialize, Encode, TypeInfo)]
    enum Bar {
        A { thing: &'static str },
        B(Baz),
        C(BTreeMap<String, bool>, i64),
    }
    #[derive(Debug, Serialize, Encode, TypeInfo)]
    struct Baz;

    let input = Foo {
        a: vec!["hello".into(), "beautiful".into(), "people".into()],
        b: (
            Bar::A { thing: "barbarbar" },
            Bar::B(Baz),
            Bar::C(
                {
                    let mut h = BTreeMap::new();
                    h.insert("key1".into(), false);
                    h.insert("key2".into(), true);
                    h
                },
                i64::MIN,
            ),
        ),
    };
    let mut out = Vec::<u8>::new();
    let expected = input.encode();
    let (id, reg) = register(&input);

    let json_input = to_value(&input).unwrap();
    to_bytes_with_info(&mut out, &json_input, Some((&reg, id)))?;

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn json_mix2() -> Result<()> {
    #[derive(Debug, Encode, Serialize, TypeInfo)]
    enum Bar {
        This,
        That(i16),
    }
    #[derive(Debug, Encode, Serialize, TypeInfo)]
    struct Baz(String);
    #[derive(Debug, Encode, Serialize, TypeInfo)]
    struct Foo {
        bar: Vec<Bar>,
        baz: Option<Baz>,
        lol: &'static [u8],
    }
    let input = Foo {
        bar: [Bar::That(i16::MAX), Bar::This].into(),
        baz: Some(Baz("lorem ipsum".into())),
        lol: b"\xFFsome stuff\x00",
    };
    let mut out = Vec::<u8>::new();
    let expected = input.encode();
    let (id, reg) = register(&input);

    let json_input = to_value(&input).unwrap();
    to_bytes_with_info(&mut out, &json_input, Some((&reg, id)))?;

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn test_unordered_iter() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    enum Bar {
        _This,
        That(i16),
    }
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        bar: Bar,
        baz: Option<u32>,
        bam: String,
    }
    let foo = Foo {
        bar: Bar::That(i16::MAX),
        baz: Some(123),
        bam: "lorem ipsum".into(),
    };
    let (ty, reg) = register(&foo);

    let input = vec![
        ("bam", crate::JsonValue::String("lol".into())),
        ("baz", 123.into()),
        ("bam", "lorem ipsum".into()),
        ("bar", serde_json::json!({ "That": i16::MAX })),
    ];

    let out = to_vec_from_iter(input, (&reg, ty))?;
    let expected = foo.encode();

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn test_bytes_as_hex_string() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        bar: Vec<u8>,
    }
    let foo = Foo {
        bar: b"\x00\x12\x34\x56".to_vec(),
    };
    let (ty, reg) = register(&foo);

    let hex_string = "0x00123456";

    let input = vec![("bar", crate::JsonValue::String(hex_string.into()))];

    let out = to_vec_from_iter(input, (&reg, ty))?;
    let expected = foo.encode();

    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn test_extrincic_call() -> Result<()> {
    let bytes = include_bytes!("../registry.bin");
    let portable = PortableRegistry::decode(&mut &bytes[..]).expect("hello");
    let registry = crate::frame::compress::compress(&portable).expect("compress");

    let transfer_call = serde_json::json!({
        "transfer_keep_alive": {
            "dest": {
                "Id": hex::decode("12840f0626ac847d41089c4e05cf0719c5698af1e3bb87b66542de70b2de4b2b").expect("expected valid address")
            },
            "value": 1_000_000_000_000u64
        }
    });

    let call_data =
        to_vec_with_info(&transfer_call, (&registry, 106u32).into()).expect("call data");

    let encooded = hex::encode(call_data);

    assert_eq!(
        "0x04030012840f0626ac847d41089c4e05cf0719c5698af1e3bb87b66542de70b2de4b2b070010a5d4e8",
        format!("0x04{}", encooded)
    );

    Ok(())
}

// --- Type coercion tests ---

#[test]
fn json_u64_coerced_to_u8() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        val: u8,
    }
    let foo = Foo { val: 42 };
    let (id, reg) = register(&foo);
    let json = serde_json::to_value(&foo).unwrap();

    let out = to_vec_with_info(&json, Some((&reg, id)))?;
    assert_eq!(out, foo.encode());
    Ok(())
}

#[test]
fn json_u64_coerced_to_u16() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        val: u16,
    }
    let foo = Foo { val: 1000 };
    let (id, reg) = register(&foo);
    let json = serde_json::to_value(&foo).unwrap();

    let out = to_vec_with_info(&json, Some((&reg, id)))?;
    assert_eq!(out, foo.encode());
    Ok(())
}

#[test]
fn json_u64_coerced_to_u32() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        val: u32,
    }
    let foo = Foo { val: 100_000 };
    let (id, reg) = register(&foo);
    let json = serde_json::to_value(&foo).unwrap();

    let out = to_vec_with_info(&json, Some((&reg, id)))?;
    assert_eq!(out, foo.encode());
    Ok(())
}

#[test]
fn json_u64_coerced_to_i32() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        val: i32,
    }
    let foo = Foo { val: -1 };
    let (id, reg) = register(&foo);
    let json = serde_json::to_value(&foo).unwrap();

    let out = to_vec_with_info(&json, Some((&reg, id)))?;
    assert_eq!(out, foo.encode());
    Ok(())
}

#[test]
fn json_string_coerced_to_u8() -> Result<()> {
    let (id, reg) = register(&0u8);
    let mut out = Vec::new();
    to_bytes_with_info(&mut out, &"255", Some((&reg, id)))?;
    assert_eq!(out, [255u8]);
    Ok(())
}

#[test]
fn json_string_coerced_to_i64() -> Result<()> {
    let (id, reg) = register(&0i64);
    let mut out = Vec::new();
    to_bytes_with_info(&mut out, &"-9223372036854775808", Some((&reg, id)))?;
    assert_eq!(out, i64::MIN.encode());
    Ok(())
}

#[test]
fn json_compact_u32() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        #[codec(compact)]
        val: u32,
    }
    let foo = Foo { val: 69 };
    let (id, reg) = register(&foo);
    let json = serde_json::to_value(&foo).unwrap();

    let out = to_vec_with_info(&json, Some((&reg, id)))?;
    assert_eq!(out, foo.encode());
    Ok(())
}

/// Every unsigned and signed Rust width, serialized with `ty`'s type.
fn each_width<T: TypeInfo + 'static>(ty: &T, value: i8) -> Vec<Result<Vec<u8>>> {
    let (id, reg) = register(ty);
    let info = Some((&reg, id));
    let mut out = vec![
        to_vec_with_info(&value, info),
        to_vec_with_info(&i16::from(value), info),
        to_vec_with_info(&i32::from(value), info),
        to_vec_with_info(&i64::from(value), info),
        to_vec_with_info(&i128::from(value), info),
    ];
    if let Ok(value) = u8::try_from(value) {
        out.extend([
            to_vec_with_info(&value, info),
            to_vec_with_info(&u16::from(value), info),
            to_vec_with_info(&u32::from(value), info),
            to_vec_with_info(&u64::from(value), info),
            to_vec_with_info(&u128::from(value), info),
        ]);
    }
    out
}

#[test]
fn an_integer_is_written_at_the_width_of_its_type() {
    #[derive(Encode, TypeInfo)]
    struct Balance(u128);

    fn all_are<T: TypeInfo + Encode + 'static>(ty: T, value: i8) {
        for written in each_width(&ty, value) {
            assert_eq!(written.unwrap(), ty.encode());
        }
    }
    all_are(7u8, 7);
    all_are(7u16, 7);
    all_are(7u32, 7);
    all_are(7u64, 7);
    all_are(7u128, 7);
    all_are(Balance(7), 7);
    all_are(Some(7u128), 7);
    all_are(codec::Compact(7u32), 7);
    all_are(codec::Compact(7u128), 7);
    for value in [7, -7] {
        all_are(value, value);
        all_are(i16::from(value), value);
        all_are(i32::from(value), value);
        all_are(i64::from(value), value);
        all_are(i128::from(value), value);
        all_are(Some(value), value);
    }
}

#[test]
fn an_integer_behind_a_newtype_is_written_at_its_width() {
    #[derive(Encode, TypeInfo)]
    struct Balance(u128);
    #[derive(Encode, TypeInfo)]
    struct Height(#[codec(compact)] u32);
    #[derive(Encode, TypeInfo)]
    enum Fee {
        #[allow(dead_code)]
        Free,
        Paid(Balance),
    }
    #[derive(Encode, TypeInfo)]
    struct Account {
        free: Balance,
        at: Height,
    }

    fn written<T: TypeInfo + 'static, V: Serialize>(ty: &T, value: &V) -> Vec<u8> {
        let (id, reg) = register(ty);
        to_vec_with_info(value, Some((&reg, id))).unwrap()
    }
    // A number of several bytes, given narrower than its type.
    const N: u32 = 0x0102_0304;
    let balance = || Balance(N.into());

    assert_eq!(written(&u64::from(N), &N), u64::from(N).encode());
    assert_eq!(written(&u128::from(N), &N), u128::from(N).encode());
    assert_eq!(written(&codec::Compact(N), &N), codec::Compact(N).encode());
    assert_eq!(written(&balance(), &N), balance().encode());
    assert_eq!(written(&Some(balance()), &N), Some(balance()).encode());
    assert_eq!(
        written(&vec![balance()], &vec![N]),
        vec![balance()].encode()
    );
    // A tuple and an array take a sequence, as JSON gives them.
    assert_eq!(
        written(&(balance(), 1u8), &serde_json::json!([N, 1])),
        (balance(), 1u8).encode()
    );
    assert_eq!(written(&[balance()], &vec![N]), [balance()].encode());
    // Bytes are a sequence of integers like any other.
    assert_eq!(written(&vec![0u8], &vec![1u16, 2]), vec![1u8, 2].encode());
    // A unit variant is given as its index, which an integer type takes
    // at its own width.
    #[derive(Serialize)]
    enum Unit {
        #[allow(dead_code)]
        A,
        B,
    }
    assert_eq!(written(&0u32, &Unit::B), 1u32.encode());
    assert_eq!(written(&codec::Compact(0u32), &Unit::B), [4]);
    assert_eq!(
        written(&Fee::Paid(balance()), &BTreeMap::from([("Paid", N)])),
        Fee::Paid(balance()).encode()
    );
    let account = Account {
        free: balance(),
        at: Height(N),
    };
    assert_eq!(
        written(&account, &BTreeMap::from([("free", N), ("at", N)])),
        account.encode()
    );
}

#[test]
fn an_integer_that_does_not_fit_its_type_is_refused() {
    /// A compact integer described as a struct of one named field.
    #[derive(Encode, codec::CompactAs, TypeInfo)]
    struct Named {
        value: u32,
    }
    fn refused<T: TypeInfo + 'static, V: Serialize>(ty: T, value: V) -> bool {
        let (id, reg) = register(&ty);
        matches!(
            to_vec_with_info(&value, Some((&reg, id))),
            Err(crate::Error::BadInput(_))
        )
    }
    assert!(refused(0u8, 256u16));
    assert!(refused(0u16, 65_536u32));
    assert!(refused(0u32, u64::MAX));
    assert!(refused(0u64, u128::from(u64::MAX) + 1));
    assert!(refused(0i8, 128u8));
    assert!(refused(0i8, -129i16));
    assert!(refused(0i64, u64::MAX));
    assert!(refused(0i128, u128::MAX));
    assert!(refused(codec::Compact(0u32), u64::MAX));
    assert!(refused(codec::Compact(Named { value: 0 }), u64::MAX));
    assert!(!refused(codec::Compact(Named { value: 0 }), u32::MAX));
    // So is each element of a sequence, bytes included.
    assert!(refused(vec![0u8], vec![256u16]));
    assert!(refused(vec![0u8], vec![-1i8]));
    assert!(refused([0i8; 2], vec![0x80u8, 1]));
    // A negative number is no unsigned integer.
    assert!(refused(0u8, -1i8));
    assert!(refused(0u128, -1i64));
    assert!(refused(codec::Compact(0u128), -1i32));
    // The limits fit.
    assert!(!refused(0u8, 255u64));
    assert!(!refused(0i8, -128i64));
    assert!(!refused(0i64, i64::MAX as u64));
    assert!(!refused(0u128, u128::MAX));
    assert!(!refused(0i128, i128::MIN));
    assert!(!refused(codec::Compact(0u32), u32::MAX));
}

#[test]
fn without_a_type_an_integer_keeps_its_width() -> Result<()> {
    assert_eq!(to_vec(&7u8)?, 7u8.encode());
    assert_eq!(to_vec(&7u16)?, 7u16.encode());
    assert_eq!(to_vec(&7u32)?, 7u32.encode());
    assert_eq!(to_vec(&7u64)?, 7u64.encode());
    assert_eq!(to_vec(&u128::MAX)?, u128::MAX.encode());
    assert_eq!(to_vec(&-7i8)?, (-7i8).encode());
    assert_eq!(to_vec(&-7i16)?, (-7i16).encode());
    assert_eq!(to_vec(&-7i32)?, (-7i32).encode());
    assert_eq!(to_vec(&-7i64)?, (-7i64).encode());
    assert_eq!(to_vec(&i128::MIN)?, i128::MIN.encode());
    Ok(())
}

// --- Option handling ---

#[test]
fn json_option_some_nested() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        val: Option<u32>,
    }
    let foo = Foo { val: Some(42) };
    let (id, reg) = register(&foo);
    let json = serde_json::to_value(&foo).unwrap();

    let out = to_vec_with_info(&json, Some((&reg, id)))?;
    assert_eq!(out, foo.encode());
    Ok(())
}

// NOTE: json_option_none is not tested because serde_json serializes
// null via serialize_unit(), not serialize_none(), so the type-info
// path treats it as Some(unit). This is a known JSON→SCALE limitation.

// --- Error paths ---

#[test]
fn invalid_variant_name() {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    enum Bar {
        A,
        #[allow(dead_code)]
        B,
    }
    let (id, reg) = register(&Bar::A);
    let json = serde_json::json!("NonExistent");

    let result = to_vec_with_info(&json, Some((&reg, id)));
    assert!(result.is_err());
}

#[test]
fn invalid_numeric_string() {
    let (id, reg) = register(&0u32);
    let result = to_vec_with_info(&"not_a_number", Some((&reg, id)));
    assert!(result.is_err());
}

#[test]
fn invalid_hex_string() {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        bar: Vec<u8>,
    }
    let foo = Foo { bar: vec![] };
    let (ty, reg) = register(&foo);

    // Missing 0x prefix
    let input = vec![("bar", crate::JsonValue::String("00123456".into()))];
    let result = to_vec_from_iter(input, (&reg, ty));
    assert!(result.is_err());

    // Invalid hex chars
    let input = vec![("bar", crate::JsonValue::String("0xGGHH".into()))];
    let result = to_vec_from_iter(input, (&reg, ty));
    assert!(result.is_err());
}

#[test]
fn from_iter_missing_field() {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        bar: u32,
        baz: String,
    }
    let foo = Foo {
        bar: 1,
        baz: "x".into(),
    };
    let (ty, reg) = register(&foo);

    // Only provide one field
    let input = vec![("bar", crate::JsonValue::from(1))];
    let result = to_vec_from_iter(input, (&reg, ty));
    assert!(result.is_err());
}

// --- Nested struct variants ---

#[test]
fn json_struct_variant() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    enum Msg {
        #[allow(dead_code)]
        Ping,
        Data {
            id: u32,
            payload: String,
        },
    }
    let input = Msg::Data {
        id: 42,
        payload: "hello".into(),
    };
    let (id, reg) = register(&input);
    let json = serde_json::to_value(&input).unwrap();

    let out = to_vec_with_info(&json, Some((&reg, id)))?;
    assert_eq!(out, input.encode());
    Ok(())
}

#[test]
fn json_tuple_variant() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    enum Msg {
        #[allow(dead_code)]
        Ping,
        Pair(u32, u32),
    }
    let input = Msg::Pair(1, 2);
    let (id, reg) = register(&input);
    let json = serde_json::to_value(&input).unwrap();

    let out = to_vec_with_info(&json, Some((&reg, id)))?;
    assert_eq!(out, input.encode());
    Ok(())
}

#[test]
fn json_array_type() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        data: [u8; 4],
    }
    let foo = Foo { data: [1, 2, 3, 4] };
    let (id, reg) = register(&foo);
    let json = serde_json::to_value(&foo).unwrap();

    let out = to_vec_with_info(&json, Some((&reg, id)))?;
    assert_eq!(out, foo.encode());
    Ok(())
}

#[test]
fn json_btreemap() -> Result<()> {
    // NOTE: Map values aren't type-coerced (TypedSerializer::Empty for Map),
    // so we use bool values which don't need coercion (same size in JSON and SCALE)
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Foo {
        map: BTreeMap<String, bool>,
    }
    let foo = Foo {
        map: {
            let mut m = BTreeMap::new();
            m.insert("a".into(), true);
            m.insert("b".into(), false);
            m
        },
    };
    let (id, reg) = register(&foo);
    let json = serde_json::to_value(&foo).unwrap();

    let out = to_vec_with_info(&json, Some((&reg, id)))?;
    assert_eq!(out, foo.encode());
    Ok(())
}

#[test]
fn json_nested_option_in_enum() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    enum Outer {
        #[allow(dead_code)]
        None,
        Some(Option<u32>),
    }
    let input = Outer::Some(Some(99));
    let (id, reg) = register(&input);
    let json = serde_json::to_value(&input).unwrap();

    let out = to_vec_with_info(&json, Some((&reg, id)))?;
    assert_eq!(out, input.encode());
    Ok(())
}

#[test]
fn json_sequence_of_tuples() -> Result<()> {
    let input: Vec<(u8, u8)> = vec![(10, 3), (5, 0), (7, 1)];
    let mut out = Vec::<u8>::new();
    let (id, reg) = register(&input);
    to_bytes_with_info(&mut out, &to_value(&input).unwrap(), Some((&reg, id)))?;
    assert_eq!(out, input.encode());
    Ok(())
}

#[test]
fn json_variant_with_newtype_sequence_of_tuples() -> Result<()> {
    // The shape of pallet-pass's `DeviceFilter::Calls(BoundedBTreeSet<(u8, u8)>)`.
    #[derive(Debug, Serialize, Encode, TypeInfo)]
    struct Set(Vec<(u8, u8)>);
    #[derive(Debug, Serialize, Encode, TypeInfo)]
    #[allow(dead_code)] // the other variants fix `Calls` at index 2, as on-chain
    enum Filter {
        Admin,
        Pallets(Vec<u8>),
        Calls(Set),
    }
    let input = Filter::Calls(Set(vec![(5, 0), (10, 3)]));
    let mut out = Vec::<u8>::new();
    let (id, reg) = register(&input);
    to_bytes_with_info(&mut out, &to_value(&input).unwrap(), Some((&reg, id)))?;
    assert_eq!(out, input.encode());
    Ok(())
}

/// A `(u8, u8)` pair serialized as a sequence of `u8`s, the way dynamic values
/// (e.g. sube's `DynValue::Seq`) present tuples.
struct SeqPair(u8, u8);
impl Serialize for SeqPair {
    fn serialize<S: serde::Serializer>(&self, s: S) -> core::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = s.serialize_seq(Some(2))?;
        seq.serialize_element(&self.0)?;
        seq.serialize_element(&self.1)?;
        seq.end()
    }
}

#[test]
fn dynamic_sequence_of_tuples() -> Result<()> {
    let typed: Vec<(u8, u8)> = vec![(10, 3), (5, 0), (7, 1)];
    let dynamic: Vec<SeqPair> = typed.iter().map(|(a, b)| SeqPair(*a, *b)).collect();
    let mut out = Vec::<u8>::new();
    let (id, reg) = register(&typed);
    to_bytes_with_info(&mut out, &dynamic, Some((&reg, id)))?;
    assert_eq!(out, typed.encode());
    Ok(())
}

#[test]
fn dynamic_variant_with_nested_newtype_sequence_of_tuples() -> Result<()> {
    // pallet-pass's `DeviceFilter::Calls(BoundedBTreeSet<(u8, u8), _>)`:
    // two newtypes around a sequence of tuples, given as a `{"Calls": [...]}` map.
    #[derive(Debug, Encode, TypeInfo)]
    struct Inner(Vec<(u8, u8)>);
    #[derive(Debug, Encode, TypeInfo)]
    struct Bounded(Inner);
    #[derive(Debug, Encode, TypeInfo)]
    #[allow(dead_code)] // the other variants fix `Calls` at index 2, as on-chain
    enum Filter {
        Admin,
        Pallets(Vec<u8>),
        Calls(Bounded),
    }
    let typed = Filter::Calls(Bounded(Inner(vec![(5, 0), (10, 3), (7, 1)])));
    let mut dynamic = BTreeMap::new();
    dynamic.insert("Calls", vec![SeqPair(5, 0), SeqPair(10, 3), SeqPair(7, 1)]);
    let mut out = Vec::<u8>::new();
    let (id, reg) = register(&typed);
    to_bytes_with_info(&mut out, &dynamic, Some((&reg, id)))?;
    assert_eq!(out, typed.encode());
    Ok(())
}

#[test]
fn dynamic_root_newtype_around_option() -> Result<()> {
    // The shape of pallet-pass's `PassAuthenticate(Option<AuthenticateParams>)`
    // transaction extension.
    #[derive(Debug, Serialize, Encode, TypeInfo)]
    struct Params {
        device_id: [u8; 2],
        n: u8,
    }
    #[derive(Debug, Encode, TypeInfo)]
    struct Extension(Option<Params>);
    let typed = Extension(Some(Params {
        device_id: [7, 8],
        n: 5,
    }));
    let (id, reg) = register(&typed);

    // `Option` takes a bare value; `{"Some": ..}` used to be silently
    // encoded by position and is now rejected.
    let mut wrapped = BTreeMap::new();
    wrapped.insert(
        "Some",
        Params {
            device_id: [7, 8],
            n: 5,
        },
    );
    let mut out = Vec::<u8>::new();
    assert!(to_bytes_with_info(&mut out, &wrapped, Some((&reg, id))).is_err());

    // A bare value for an `Option` is taken as `Some`.
    let mut out = Vec::<u8>::new();
    to_bytes_with_info(
        &mut out,
        &Params {
            device_id: [7, 8],
            n: 5,
        },
        Some((&reg, id)),
    )?;
    assert_eq!(out, typed.encode());
    Ok(())
}

#[test]
fn named_fields_are_encoded_by_name() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo)]
    struct Call {
        session: [u8; 2],
        duration: Option<u32>,
        filter: u8,
    }
    let (id, reg) = register(&Call {
        session: [1, 2],
        duration: Some(5),
        filter: 9,
    });
    let expected = Call {
        session: [1, 2],
        duration: Some(5),
        filter: 9,
    }
    .encode();

    // serde_json objects iterate in key order, not declaration order.
    let json = serde_json::json!({"session": [1, 2], "duration": 5, "filter": 9});
    let mut out = Vec::<u8>::new();
    to_bytes_with_info(&mut out, &json, Some((&reg, id)))?;
    assert_eq!(out, expected);

    // A missing `Option` field is `None`.
    let json = serde_json::json!({"session": [1, 2], "filter": 9});
    let mut out = Vec::<u8>::new();
    to_bytes_with_info(&mut out, &json, Some((&reg, id)))?;
    assert_eq!(
        out,
        Call {
            session: [1, 2],
            duration: None,
            filter: 9
        }
        .encode()
    );

    // Misnamed or missing required fields fail.
    for bad in [
        serde_json::json!({"session": [1, 2], "duration": 5, "filtr": 9}),
        serde_json::json!({"session": [1, 2], "duration": 5}),
    ] {
        let mut out = Vec::<u8>::new();
        assert!(
            to_bytes_with_info(&mut out, &bad, Some((&reg, id))).is_err(),
            "{bad}"
        );
    }
    Ok(())
}

#[test]
fn rust_options_get_one_tag() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo, Serialize)]
    struct Call {
        duration: Option<u32>,
        nested: Option<Option<u8>>,
        filter: u8,
    }
    for call in [
        Call {
            duration: Some(5),
            nested: Some(Some(7)),
            filter: 9,
        },
        Call {
            duration: None,
            nested: Some(None),
            filter: 9,
        },
    ] {
        let (id, reg) = register(&call);
        let mut out = Vec::<u8>::new();
        to_bytes_with_info(&mut out, &call, Some((&reg, id)))?;
        assert_eq!(out, call.encode(), "{call:?}");
    }

    // A root `Option` too.
    let (id, reg) = register(&Some(5u32));
    let mut out = Vec::<u8>::new();
    to_bytes_with_info(&mut out, &Some(5u32), Some((&reg, id)))?;
    assert_eq!(out, Some(5u32).encode());
    Ok(())
}

#[test]
fn null_options_are_none() -> Result<()> {
    #[derive(Debug, Encode, TypeInfo)]
    struct Call {
        duration: Option<u32>,
        filter: u8,
    }
    let call = Call {
        duration: None,
        filter: 9,
    };
    let (id, reg) = register(&call);
    let json = serde_json::json!({"duration": null, "filter": 9});
    let mut out = Vec::<u8>::new();
    to_bytes_with_info(&mut out, &json, Some((&reg, id)))?;
    assert_eq!(out, call.encode());
    Ok(())
}

#[test]
fn more_values_than_a_tuple_has_fields_are_refused() -> Result<()> {
    #[derive(TypeInfo)]
    #[allow(dead_code)]
    struct Pair(u16, u32);
    #[derive(TypeInfo)]
    #[allow(dead_code)]
    enum Choice {
        Two(u8, u8),
    }

    let refused = |result: Result<()>| {
        let error = result.unwrap_err();
        assert!(
            matches!(&error, crate::Error::BadInput(reason) if reason.contains("more values")),
            "{error}"
        );
    };

    let (id, reg) = register(&(1u16, 2u32));
    let mut out = alloc::vec![];
    // Bytes are a sequence of integers: one for each field, and four more.
    refused(to_bytes_with_info(
        &mut out,
        &alloc::vec![1u8, 0, 2, 0, 0, 0],
        Some((&reg, id)),
    ));
    refused(to_bytes_with_info(
        &mut out,
        &serde_json::json!([1, 2, 3]),
        Some((&reg, id)),
    ));
    // A map is taken as its values.
    refused(to_bytes_with_info(
        &mut out,
        &serde_json::json!({ "a": 1, "b": 2, "c": 3 }),
        Some((&reg, id)),
    ));
    out.clear();
    to_bytes_with_info(&mut out, &serde_json::json!([1, 2]), Some((&reg, id)))?;
    assert_eq!(out, (1u16, 2u32).encode());

    let (id, reg) = register(&Pair(1, 2));
    refused(to_bytes_with_info(
        &mut out,
        &alloc::vec![1u8, 0, 2, 0, 0, 0],
        Some((&reg, id)),
    ));

    let (id, reg) = register(&Choice::Two(1, 2));
    refused(to_bytes_with_info(
        &mut out,
        &serde_json::json!({ "Two": [1, 2, 3] }),
        Some((&reg, id)),
    ));
    Ok(())
}
