use alloc::collections::BTreeMap;

use super::register;
use crate::registry::*;
use crate::value::{sequence_size, Value};
use anyhow::Error;
use codec::Encode;
use scale_info::TypeInfo;
use serde_json::to_value;

#[test]
fn test_compact_two_bytes() {
    let data: [u8; 2] = [0x99, 0x01];
    assert_eq!(sequence_size(&data).unwrap(), (102, 2));

    let data: [u8; 2] = [0x15, 0x01];
    assert_eq!(sequence_size(&data).unwrap(), (69, 2));

    let data: [u8; 4] = [0xfe, 0xff, 0x03, 0x00];
    assert_eq!(sequence_size(&data).unwrap(), (65535, 4));
}

#[cfg(feature = "json")]
#[test]
fn display_as_json() {
    #[derive(Encode, TypeInfo)]
    struct Foo {
        bar: String,
    }
    let in_value = Foo { bar: "BAZ".into() };

    let data = in_value.encode();
    let (id, reg) = register(&in_value);
    let out_value = Value::new(&data, id, &reg).to_string();

    #[cfg(feature = "text")]
    assert_eq!("(bar:'BAZ')", out_value);
    #[cfg(not(feature = "text"))]
    assert_eq!("{\"bar\":\"BAZ\"}", out_value);
}

#[test]
fn serialize_u8() -> Result<(), Error> {
    let in_value = u8::MAX;
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_u16() -> Result<(), Error> {
    let in_value = u16::MAX;
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_u32() -> Result<(), Error> {
    let in_value = u32::MAX;
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_u64() -> Result<(), Error> {
    let in_value = u64::MAX;
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_bool() -> Result<(), Error> {
    let in_value = true;
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_i16() -> Result<(), Error> {
    let in_value = i16::MAX;
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_i32() -> Result<(), Error> {
    let in_value = i32::MAX;
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_i64() -> Result<(), Error> {
    let in_value = i64::MAX;
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_tuple() -> Result<(), Error> {
    let in_value = (u8::MAX, i8::MIN, true);
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_tuple_struct() -> Result<(), Error> {
    #[derive(Encode, TypeInfo, serde::Serialize)]
    struct Baz(String, u16);

    let in_value = Baz("lol".into(), u16::MAX);
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_u8array() -> Result<(), Error> {
    let in_value: Vec<u8> = vec![0, 1, 2, 3, 4, 5];
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(&out_value)?, to_value(in_value.as_slice())?);
    Ok(())
}

#[test]
fn serialize_u16array() -> Result<(), Error> {
    let in_value: Vec<u16> = vec![0, 1, 2, 3, 4, 5];
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_u32array() -> Result<(), Error> {
    let in_value: Vec<u32> = vec![0, 1, 2, 3, 4, 5];
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_simple_u8struct() -> Result<(), Error> {
    #[derive(Encode, TypeInfo, serde::Serialize)]
    struct Bar(u8);

    let in_value = Bar(0xFF);
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_simple_u32struct() -> Result<(), Error> {
    #[derive(Encode, TypeInfo, serde::Serialize)]
    struct Bar(u32);

    let in_value = Bar(0xFF_EE_DD_CC);
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_simple_u64struct() -> Result<(), Error> {
    #[derive(Encode, TypeInfo, serde::Serialize)]
    struct Bar(u64);

    let in_value = Bar(0xFFEE_DDCC_BBAA_9988);
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_complex_struct_with_enum() -> Result<(), Error> {
    #[derive(Encode, TypeInfo, serde::Serialize)]
    struct Foo {
        a: Bar,
        b: Option<Baz>,
    }
    #[derive(Encode, TypeInfo, serde::Serialize)]
    struct Bar(u8);
    #[derive(Encode, TypeInfo, serde::Serialize)]
    struct Baz(String, u16);

    let in_value = Foo {
        a: Bar(0xFF),
        b: Some(Baz("lol".into(), u16::MAX)),
    };
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn serialize_map() -> Result<(), Error> {
    let mut in_value = BTreeMap::<String, u32>::new();
    in_value.insert("key".into(), 1234);
    let data = in_value.encode();
    let (id, reg) = register(&in_value);

    let out_value = Value::new(&data, id, &reg);

    assert_eq!(to_value(out_value)?, to_value(in_value)?);
    Ok(())
}

#[test]
fn test_primitive_extraction() {
    let (id, reg) = register(&42u32);
    let data = 42u32.encode();
    let value = Value::new(&data, id, &reg);

    assert!(value.is_u32());
    assert_eq!(value.as_u32(), Some(42));
    assert_eq!(value.as_u64(), None);
}

#[test]
fn test_string_extraction() {
    let (id, reg) = register(&"hello");
    let data = "hello".encode();
    let value = Value::new(&data, id, &reg);

    assert!(value.is_string());
    assert_eq!(value.as_str(), Some("hello"));
}

#[test]
fn test_composite_field_access() {
    #[derive(Encode, TypeInfo)]
    struct Foo {
        bar: u32,
        baz: String,
    }

    let foo = Foo {
        bar: 42,
        baz: "hello".into(),
    };
    let data = foo.encode();
    let (id, reg) = register(&foo);
    let value = Value::new(&data, id, &reg);

    assert!(value.is_composite());
    assert_eq!(value.field_count(), Some(2));

    let bar = value.field("bar").unwrap();
    assert_eq!(bar.as_u32(), Some(42));

    let baz = value.field("baz").unwrap();
    assert_eq!(baz.as_str(), Some("hello"));

    let bar_by_index = value.field_at(0).unwrap();
    assert_eq!(bar_by_index.as_u32(), Some(42));
}

#[test]
fn test_sequence_operations() {
    let input: Vec<u32> = vec![1, 2, 3, 4, 5];
    let data = input.encode();
    let (id, reg) = register(&input);
    let value = Value::new(&data, id, &reg);

    assert!(value.is_sequence());
    assert_eq!(value.sequence_len(), Some(5));

    let first = value.sequence_get(0).unwrap();
    assert_eq!(first.as_u32(), Some(1));

    let third = value.sequence_get(2).unwrap();
    assert_eq!(third.as_u32(), Some(3));

    assert!(value.sequence_get(5).is_none());
}

#[test]
fn test_tuple_operations() {
    let input: (u32, bool, u8) = (42, true, 7);
    let data = input.encode();
    let (id, reg) = register(&input);
    let value = Value::new(&data, id, &reg);

    assert!(value.is_tuple());
    assert_eq!(value.tuple_len(), Some(3));

    let first = value.tuple_get(0).unwrap();
    assert_eq!(first.as_u32(), Some(42));

    let second = value.tuple_get(1).unwrap();
    assert_eq!(second.as_bool(), Some(true));

    let third = value.tuple_get(2).unwrap();
    assert_eq!(third.as_u8(), Some(7));

    assert!(value.tuple_get(3).is_none());
}

#[test]
fn test_variant_operations() {
    #[derive(Encode, TypeInfo)]
    enum MyEnum {
        UnitVariant,
        #[allow(dead_code)]
        DataVariant(u32),
    }

    let input = MyEnum::UnitVariant;
    let data = input.encode();
    let (id, reg) = register(&input);
    let value = Value::new(&data, id, &reg);

    assert!(value.is_variant());
    assert_eq!(value.variant_index(), Some(0));
    assert_eq!(value.variant_name(), Some("UnitVariant"));
    assert!(value.variant_data().is_none());

    let input = MyEnum::DataVariant(42);
    let data = input.encode();
    let value = Value::new(&data, id, &reg);

    assert_eq!(value.variant_index(), Some(1));
    assert_eq!(value.variant_name(), Some("DataVariant"));
    let inner = value.variant_data().unwrap();
    assert_eq!(inner.as_u32(), Some(42));
}

#[test]
fn test_all_unsigned_extraction() {
    let (id, reg) = register(&0u8);
    let data = 255u8.encode();
    let v = Value::new(&data, id, &reg);
    assert!(v.is_u8());
    assert_eq!(v.as_u8(), Some(255));

    let (id, reg) = register(&0u16);
    let data = 0xABCDu16.encode();
    let v = Value::new(&data, id, &reg);
    assert!(v.is_u16());
    assert_eq!(v.as_u16(), Some(0xABCD));

    let (id, reg) = register(&0u64);
    let data = u64::MAX.encode();
    let v = Value::new(&data, id, &reg);
    assert!(v.is_u64());
    assert_eq!(v.as_u64(), Some(u64::MAX));

    let (id, reg) = register(&0u128);
    let data = u128::MAX.encode();
    let v = Value::new(&data, id, &reg);
    assert!(v.is_u128());
    assert_eq!(v.as_u128(), Some(u128::MAX));
}

#[test]
fn test_all_signed_extraction() {
    let (id, reg) = register(&0i8);
    let data = (-42i8).encode();
    let v = Value::new(&data, id, &reg);
    assert!(v.is_i8());
    assert_eq!(v.as_i8(), Some(-42));

    let (id, reg) = register(&0i16);
    let data = i16::MIN.encode();
    let v = Value::new(&data, id, &reg);
    assert!(v.is_i16());
    assert_eq!(v.as_i16(), Some(i16::MIN));

    let (id, reg) = register(&0i32);
    let data = i32::MIN.encode();
    let v = Value::new(&data, id, &reg);
    assert!(v.is_i32());
    assert_eq!(v.as_i32(), Some(i32::MIN));

    let (id, reg) = register(&0i64);
    let data = i64::MIN.encode();
    let v = Value::new(&data, id, &reg);
    assert!(v.is_i64());
    assert_eq!(v.as_i64(), Some(i64::MIN));

    let (id, reg) = register(&0i128);
    let data = i128::MIN.encode();
    let v = Value::new(&data, id, &reg);
    assert!(v.is_i128());
    assert_eq!(v.as_i128(), Some(i128::MIN));
}

#[test]
fn test_bool_extraction() {
    let (id, reg) = register(&true);
    let data = true.encode();
    assert!(Value::new(&data, id, &reg).is_bool());
    assert_eq!(Value::new(&data, id, &reg).as_bool(), Some(true));
    let data = false.encode();
    assert_eq!(Value::new(&data, id, &reg).as_bool(), Some(false));
}

#[test]
fn test_type_mismatch_returns_none() {
    let (uid, reg) = register(&0u32);
    let data = 42u32.encode();
    let v = Value::new(&data, uid, &reg);

    assert_eq!(v.as_u8(), None);
    assert_eq!(v.as_u16(), None);
    assert_eq!(v.as_u64(), None);
    assert_eq!(v.as_i32(), None);
    assert_eq!(v.as_str(), None);
    assert_eq!(v.as_bool(), None);
    assert!(!v.is_string());
    assert!(!v.is_bool());
    assert!(!v.is_variant());
    assert!(!v.is_sequence());
    assert!(!v.is_tuple());
    assert!(!v.is_composite());
}

#[test]
fn test_truncated_data_returns_none() {
    let (id, reg) = register(&0u32);
    // only 2 bytes for a u32
    let v = Value::new(&[0u8, 0], id, &reg);
    assert_eq!(v.as_u32(), None);

    let (id, reg) = register(&0u128);
    let v = Value::new(&[0u8; 8], id, &reg);
    assert_eq!(v.as_u128(), None);

    // empty data
    let (id, reg) = register(&0u8);
    let v = Value::new(&[], id, &reg);
    assert_eq!(v.as_u8(), None);
}

#[test]
fn test_field_access_nonexistent() {
    #[derive(Encode, TypeInfo)]
    struct Foo {
        bar: u32,
    }
    let foo = Foo { bar: 1 };
    let (id, reg) = register(&foo);
    let data = foo.encode();
    let v = Value::new(&data, id, &reg);

    assert!(v.field("nonexistent").is_none());
    assert!(v.field_at(1).is_none());
    assert!(v.field_at(100).is_none());
}

#[test]
fn test_field_on_non_struct() {
    let (id, reg) = register(&42u32);
    let data = 42u32.encode();
    let v = Value::new(&data, id, &reg);

    assert!(v.field("x").is_none());
    assert!(v.field_at(0).is_none());
    assert_eq!(v.field_count(), None);
}

#[test]
fn test_sequence_on_non_sequence() {
    let (id, reg) = register(&42u32);
    let data = 42u32.encode();
    let v = Value::new(&data, id, &reg);

    assert_eq!(v.sequence_len(), None);
    assert!(v.sequence_get(0).is_none());
}

#[test]
fn test_tuple_on_non_tuple() {
    let (id, reg) = register(&42u32);
    let data = 42u32.encode();
    let v = Value::new(&data, id, &reg);

    assert_eq!(v.tuple_len(), None);
    assert!(v.tuple_get(0).is_none());
}

#[test]
fn test_variant_on_non_variant() {
    let (id, reg) = register(&42u32);
    let data = 42u32.encode();
    let v = Value::new(&data, id, &reg);

    assert_eq!(v.variant_index(), None);
    assert_eq!(v.variant_name(), None);
    assert!(v.variant_data().is_none());
}

#[test]
fn test_empty_sequence() {
    let input: Vec<u32> = vec![];
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data, id, &reg);

    assert_eq!(v.sequence_len(), Some(0));
    assert!(v.sequence_get(0).is_none());
}

#[test]
fn test_array_operations() {
    let input: [u16; 3] = [10, 20, 30];
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data, id, &reg);

    assert!(v.is_array());
    assert_eq!(v.array_len(), Some(3));
    assert_eq!(v.array_get(0).unwrap().as_u16(), Some(10));
    assert_eq!(v.array_get(2).unwrap().as_u16(), Some(30));
    assert!(v.array_get(3).is_none());
}

#[test]
fn test_compact_value() {
    use codec::Compact;
    let input = Compact(42u32);
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data, id, &reg);

    assert!(v.is_compact());
    // Verify serialization produces the decoded integer value
    assert_eq!(to_value(&v).unwrap(), serde_json::json!(42));
}

#[test]
fn test_compact_serialization_modes() {
    use codec::Compact;

    // Single-byte compact (value 0..63)
    let c1 = Compact(5u32);
    let data = c1.encode();
    let (id, reg) = register(&c1);
    let v = Value::new(&data, id, &reg);
    assert_eq!(to_value(&v).unwrap(), serde_json::json!(5));

    // Two-byte compact (value 64..16383)
    let c2 = Compact(1000u32);
    let data = c2.encode();
    let v = Value::new(&data, id, &reg);
    assert_eq!(to_value(&v).unwrap(), serde_json::json!(1000));

    // Four-byte compact
    let c3 = Compact(100_000u32);
    let data = c3.encode();
    let v = Value::new(&data, id, &reg);
    assert_eq!(to_value(&v).unwrap(), serde_json::json!(100_000));
}

#[test]
fn a_compact_integer_is_read_at_every_width() {
    use codec::Compact;

    let (id, reg) = register(&Compact(0u128));
    for value in [
        0,
        63,
        64,
        16_383,
        16_384,
        (1 << 30) - 1,
        1 << 30,
        u128::from(u32::MAX),
        u128::from(u64::MAX),
        18_446_744_073_709_551_615_007,
        u128::MAX,
    ] {
        let data = Compact(value).encode();
        let v = Value::new(&data, id, &reg);
        assert_eq!(v.as_compact(), Some(value));
        assert_eq!(crate::to_text(&v).unwrap(), value.to_string());
        assert_eq!(v.to_string(), value.to_string());
        assert_eq!(serde_json::to_string(&v).unwrap(), value.to_string());
        // A `serde_json::Value` holds no more than 64 bits.
        assert_eq!(to_value(&v).is_ok(), u64::try_from(value).is_ok());
    }

    // Not a compact type, a truncated one, and one wider than 128 bits.
    let (plain, plain_reg) = register(&7u32);
    assert_eq!(
        Value::new(&[7, 0, 0, 0], plain, &plain_reg).as_compact(),
        None
    );
    assert_eq!(Value::new(&[0b11, 1, 2], id, &reg).as_compact(), None);
    let mut too_wide = vec![(13 << 2) | 0b11];
    too_wide.extend([1; 17]);
    assert_eq!(Value::new(&too_wide, id, &reg).as_compact(), None);
}

#[test]
fn bytes_are_read_without_their_length() {
    #[derive(Encode, TypeInfo)]
    struct Returned {
        flags: u32,
        data: Vec<u8>,
        hash: [u8; 4],
        words: Vec<u16>,
    }
    let input = Returned {
        flags: 1,
        data: vec![9; 70],
        hash: [1, 2, 3, 4],
        words: vec![5, 6],
    };
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data, id, &reg);

    assert_eq!(v.field("data").unwrap().as_bytes(), Some(&[9u8; 70][..]));
    assert_eq!(
        v.field("hash").unwrap().as_bytes(),
        Some(&[1u8, 2, 3, 4][..])
    );
    assert_eq!(v.field("words").unwrap().as_bytes(), None);
    assert_eq!(v.field("flags").unwrap().as_bytes(), None);

    let empty: Vec<u8> = Vec::new();
    let (id, reg) = register(&empty);
    assert_eq!(Value::new(&[0], id, &reg).as_bytes(), Some(&[][..]));
    // A length the data does not have.
    assert_eq!(Value::new(&[3 << 2, 1], id, &reg).as_bytes(), None);
}

#[test]
fn a_newtype_gives_the_value_it_wraps() {
    #[derive(Encode, TypeInfo)]
    struct Id([u8; 4]);
    #[derive(Encode, TypeInfo)]
    struct Amount(u64);
    #[derive(Encode, TypeInfo)]
    struct Transfer {
        to: Id,
        amount: Amount,
    }
    let input = Transfer {
        to: Id([1, 2, 3, 4]),
        amount: Amount(7),
    };
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data, id, &reg);

    let to = v.field("to").unwrap();
    assert_eq!(to.as_bytes(), None);
    assert_eq!(to.inner().unwrap().as_bytes(), Some(&[1u8, 2, 3, 4][..]));
    assert_eq!(
        v.field("amount").unwrap().inner().unwrap().as_u64(),
        Some(7)
    );
    assert!(v.inner().is_none());
}

#[test]
fn test_option_none() -> Result<(), Error> {
    let input: Option<u32> = None;
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data, id, &reg);

    assert!(v.is_variant());
    assert_eq!(v.variant_name(), Some("None"));
    assert_eq!(to_value(v)?, serde_json::Value::Null);
    Ok(())
}

#[test]
fn test_option_some() -> Result<(), Error> {
    let input: Option<u32> = Some(42);
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data, id, &reg);

    assert!(v.is_variant());
    assert_eq!(v.variant_name(), Some("Some"));
    assert_eq!(to_value(v)?, to_value(42u32)?);
    Ok(())
}

#[test]
fn test_variant_with_tuple_fields() -> Result<(), Error> {
    #[derive(Encode, TypeInfo, serde::Serialize)]
    enum Msg {
        #[allow(dead_code)]
        A,
        B(u32, String),
    }
    let input = Msg::B(7, "hi".into());
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data, id, &reg);

    assert_eq!(v.variant_name(), Some("B"));
    // tuple variant data is not accessible via variant_data (only NewType)
    assert!(v.variant_data().is_none());
    assert_eq!(
        v.variant_field_at(0).and_then(|field| field.as_u32()),
        Some(7)
    );
    assert_eq!(
        v.variant_field_at(1).and_then(|field| field.as_str()),
        Some("hi")
    );
    // but full serialization should still work
    assert_eq!(to_value(v)?, to_value(&input)?);
    Ok(())
}

#[test]
fn test_variant_with_struct_fields() -> Result<(), Error> {
    #[derive(Encode, TypeInfo, serde::Serialize)]
    enum Msg {
        #[allow(dead_code)]
        A,
        B {
            x: u32,
            y: String,
        },
    }
    let input = Msg::B {
        x: 99,
        y: "hello".into(),
    };
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data, id, &reg);

    assert_eq!(v.variant_name(), Some("B"));
    assert_eq!(
        v.variant_field_at(0).and_then(|field| field.as_u32()),
        Some(99)
    );
    assert_eq!(
        v.variant_field_at(1).and_then(|field| field.as_str()),
        Some("hello")
    );
    assert_eq!(to_value(v)?, to_value(&input)?);
    Ok(())
}

#[test]
fn test_map_operations() -> Result<(), Error> {
    let mut input = BTreeMap::<String, u32>::new();
    input.insert("a".into(), 1);
    input.insert("b".into(), 2);
    input.insert("c".into(), 3);
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data, id, &reg);

    assert_eq!(to_value(v)?, to_value(&input)?);
    Ok(())
}

#[test]
fn test_empty_struct() {
    #[derive(Encode, TypeInfo)]
    struct Unit;
    let data = Unit.encode();
    let (id, reg) = register(&Unit);
    let v = Value::new(&data, id, &reg);

    // StructUnit is not composite (no fields)
    assert_eq!(v.field_count(), None);
}

#[test]
fn test_size_calculation() {
    // primitives
    let (id, reg) = register(&0u8);
    let data = 0u8.encode();
    assert_eq!(Value::new(&data, id, &reg).size().unwrap(), 1);

    let (id, reg) = register(&0u32);
    let data = 0u32.encode();
    assert_eq!(Value::new(&data, id, &reg).size().unwrap(), 4);

    let (id, reg) = register(&0u128);
    let data = 0u128.encode();
    assert_eq!(Value::new(&data, id, &reg).size().unwrap(), 16);

    // string
    let (id, reg) = register(&"hello");
    let data = "hello".encode();
    assert_eq!(Value::new(&data, id, &reg).size().unwrap(), 1 + 5); // compact(5) + 5 bytes

    // sequence
    let input: Vec<u32> = vec![1, 2, 3];
    let (id, reg) = register(&input);
    let data = input.encode();
    assert_eq!(Value::new(&data, id, &reg).size().unwrap(), 1 + 3 * 4); // compact(3) + 3*4
}

#[test]
fn test_registry_resolve_invalid_id() {
    let reg = Registry::new(vec![TypeDefOwned::U8]);
    assert!(reg.resolve(0).is_some());
    assert!(reg.resolve(1).is_none());
    assert!(reg.resolve(u32::MAX).is_none());
}

#[test]
fn an_array_is_as_long_as_its_elements() {
    use alloc::string::String;

    #[derive(Encode, TypeInfo)]
    struct Named {
        names: [String; 3],
        after: u16,
    }
    let input = Named {
        names: ["a".into(), String::new(), "bcd".into()],
        after: 0xBEEF,
    };
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data, id, &reg);
    assert_eq!(v.size().unwrap(), data.len());

    let names = v.field("names").unwrap();
    assert_eq!(names.size().unwrap(), data.len() - 2);
    assert_eq!(names.array_get(0).unwrap().as_str(), Some("a"));
    assert_eq!(names.array_get(1).unwrap().as_str(), Some(""));
    assert_eq!(names.array_get(2).unwrap().as_str(), Some("bcd"));
    assert!(names.array_get(3).is_none());
    assert_eq!(v.field("after").unwrap().as_u16(), Some(0xBEEF));

    // Elements of one size, and none at all.
    let ids = [[7u8; 32], [9u8; 32]];
    let data = ids.encode();
    let (id, reg) = register(&ids);
    let v = Value::new(&data, id, &reg);
    assert_eq!(v.size().unwrap(), 64);
    assert_eq!(v.array_get(1).unwrap().as_ref(), &[9u8; 32]);

    let none: [String; 0] = [];
    let (id, reg) = register(&none);
    let v = Value::new(&[], id, &reg);
    assert_eq!(v.size().unwrap(), 0);
    assert!(v.array_get(0).is_none());
}

#[test]
fn a_value_cut_short_has_no_size() {
    use alloc::string::String;

    let input: [String; 3] = ["a".into(), "b".into(), "cd".into()];
    let data = input.encode();
    let (id, reg) = register(&input);
    for cut in 1..=3 {
        let v = Value::new(&data[..data.len() - cut], id, &reg);
        assert!(v.size().is_err(), "{cut} bytes short");
        assert_eq!(v.array_get(1).unwrap().as_str(), Some("b"));
        assert!(v.array_get(2).is_none(), "{cut} bytes short");
    }

    fn cut_short<T: Encode + TypeInfo + 'static>(input: T) {
        let data = input.encode();
        let (id, reg) = register(&input);
        assert_eq!(Value::new(&data, id, &reg).size().unwrap(), data.len());
        for len in 0..data.len() {
            assert!(Value::new(&data[..len], id, &reg).size().is_err(), "{len}");
        }
    }
    cut_short((1u32, 2u32));
    cut_short([7u8; 32]);
    cut_short([1u32, 2, 3]);
    cut_short(String::from("abc"));
    cut_short(alloc::vec![1u16, 2, 3]);
    cut_short([[7u8; 32]; 2]);
    cut_short(Some(7u64));
}

#[test]
fn an_array_of_elements_of_one_size_is_not_walked() {
    // Four thousand million elements that take no bytes, and as many
    // structs of two integers: neither can be measured one by one.
    let reg = Registry::new(alloc::vec![
        TypeDefOwned::Tuple(alloc::vec![]),
        TypeDefOwned::Array(0, u32::MAX),
        TypeDefOwned::U8,
        TypeDefOwned::Tuple(alloc::vec![2, 2]),
        TypeDefOwned::Array(3, u32::MAX),
    ]);
    assert_eq!(Value::new(&[], 1, &reg).size().unwrap(), 0);
    assert!(Value::new(&[], 1, &reg).array_get(u32::MAX - 1).is_some());
    assert!(Value::new(&[1, 2, 3, 4], 4, &reg).size().is_err());
    let second = Value::new(&[1, 2, 3, 4], 4, &reg).array_get(1).unwrap();
    assert_eq!(second.as_ref(), &[3, 4]);
}

#[test]
fn a_length_beyond_the_address_space_is_refused() {
    // A string that says it is 2^64 - 1 bytes long.
    let mut data = alloc::vec![0b0001_0011u8];
    data.extend_from_slice(&[0xFF; 8]);
    let input = alloc::string::String::new();
    let (id, reg) = register(&input);
    assert!(Value::new(&data, id, &reg).size().is_err());

    // The same after another value: its end is beyond any position.
    let input = (1u8, alloc::string::String::new());
    let (id, reg) = register(&input);
    let mut data = alloc::vec![1u8, 0b0001_0011];
    data.extend_from_slice(&(u64::MAX - 9).to_le_bytes());
    let v = Value::new(&data, id, &reg);
    assert!(v.size().is_err());
    assert_eq!(v.tuple_get(0).unwrap().as_u8(), Some(1));
    assert!(v.tuple_get(1).is_none());
}

#[test]
fn a_cursor_stops_at_the_end_of_the_data() {
    use crate::value::Cursor;

    let input = (1u32, 2u32);
    let data = input.encode();
    let (id, reg) = register(&input);
    let ty = Value::new(&data, id, &reg).tuple_get(0).unwrap().ty_id;

    let mut cursor = Cursor::new(&data[..5], &reg);
    assert_eq!(cursor.next_value(ty).unwrap().as_u32(), Some(1));
    assert!(cursor.next_value(ty).is_err());
}

#[cfg(feature = "json")]
#[test]
fn a_value_cut_short_is_not_serialized() {
    let input = (1u32, 2u32);
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data[..5], id, &reg);
    assert!(serde_json::to_value(&v).is_err());
}

#[test]
fn a_field_cut_short_is_not_there() {
    #[derive(Encode, TypeInfo)]
    struct Named {
        id: u32,
        name: alloc::string::String,
    }
    #[derive(Encode, TypeInfo)]
    enum Choice {
        Two(u8, alloc::string::String),
    }

    let input = Named {
        id: 1,
        name: "name".into(),
    };
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data[..data.len() - 1], id, &reg);
    assert_eq!(v.field("id").unwrap().as_u32(), Some(1));
    assert!(v.field("name").is_none());
    assert!(v.field_at(1).is_none());

    let input = (1u32, alloc::string::String::from("name"));
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data[..data.len() - 1], id, &reg);
    assert_eq!(v.tuple_get(0).unwrap().as_u32(), Some(1));
    assert!(v.tuple_get(1).is_none());

    let input = Choice::Two(1, "name".into());
    let data = input.encode();
    let (id, reg) = register(&input);
    let v = Value::new(&data[..data.len() - 1], id, &reg);
    assert_eq!(v.variant_field_at(0).unwrap().as_u8(), Some(1));
    assert!(v.variant_field_at(1).is_none());
}

#[cfg(feature = "json")]
#[test]
fn an_integer_cut_short_is_not_serialized() {
    let (id, reg) = register(&1u32);
    assert!(serde_json::to_value(Value::new(&[1, 0], id, &reg)).is_err());
    let (id, reg) = register(&true);
    assert!(serde_json::to_value(Value::new(&[], id, &reg)).is_err());
    let (id, reg) = register(&'a');
    assert!(serde_json::to_value(Value::new(&[0x61], id, &reg)).is_err());
    let input = Some(7u64);
    let (id, reg) = register(&input);
    assert!(serde_json::to_value(Value::new(&input.encode()[..5], id, &reg)).is_err());
}

#[cfg(feature = "json")]
#[test]
fn a_sequence_longer_than_its_data_is_not_serialized() {
    // A length is given to the serializer before any element, and
    // `serde_json::Value` reserves memory for it.
    const HUGE: u128 = (usize::MAX >> 2) as u128;
    let (id, reg) = register(&alloc::vec![1u32]);
    let mut data = alloc::vec![];
    crate::compact_encode(HUGE, &mut data);
    data.extend_from_slice(&[1, 0, 0, 0]);
    assert!(serde_json::to_value(Value::new(&data, id, &reg)).is_err());

    let reg = Registry::new(alloc::vec![TypeDefOwned::U8, TypeDefOwned::Map(0, 0)]);
    let mut data = alloc::vec![];
    crate::compact_encode(HUGE, &mut data);
    data.extend_from_slice(&[1, 2]);
    assert!(serde_json::to_value(Value::new(&data, 1, &reg)).is_err());

    // Elements that differ in length take a byte or more each.
    let (id, reg) = register(&alloc::vec![alloc::string::String::new()]);
    let mut data = alloc::vec![];
    crate::compact_encode(HUGE, &mut data);
    data.extend_from_slice(&[0, 0, 0]);
    assert!(serde_json::to_value(Value::new(&data, id, &reg)).is_err());

    // So do elements made of a few types.
    #[derive(Encode, TypeInfo)]
    struct Account([u8; 32]);
    let (id, reg) = register(&alloc::vec![(Account([0; 32]), 1u128)]);
    let mut data = alloc::vec![];
    crate::compact_encode(HUGE, &mut data);
    data.extend_from_slice(&[0; 48]);
    assert!(serde_json::to_value(Value::new(&data, id, &reg)).is_err());

    // Keys that take no bytes do not make room for the values.
    let mut data = alloc::vec![];
    crate::compact_encode(HUGE, &mut data);
    data.extend_from_slice(&[1, 2]);
    let reg = Registry::new(alloc::vec![
        TypeDefOwned::U8,
        TypeDefOwned::Tuple(alloc::vec![]),
        TypeDefOwned::Map(1, 0),
        TypeDefOwned::Map(0, 1),
    ]);
    assert!(serde_json::to_value(Value::new(&data, 2, &reg)).is_err());
    assert!(serde_json::to_value(Value::new(&data, 3, &reg)).is_err());
}

#[cfg(feature = "json")]
#[test]
fn elements_that_take_no_bytes_are_as_many_as_the_length_says() {
    #[derive(Encode, TypeInfo, Clone)]
    struct Unit;
    #[derive(Encode, TypeInfo, Clone)]
    struct Wrapped(Unit);
    #[derive(Encode, TypeInfo, Clone)]
    struct Empty {}
    #[derive(Encode, TypeInfo, Clone)]
    struct Both {
        wrapped: Wrapped,
        none: [alloc::string::String; 0],
    }

    fn three<T: Encode + TypeInfo + Clone + 'static>(element: T) {
        let input = alloc::vec![element; 3];
        let data = input.encode();
        assert_eq!(data, [3 << 2]);
        let (id, reg) = register(&input);
        let value = Value::new(&data, id, &reg);
        assert_eq!(value.size().unwrap(), 1);
        let json = serde_json::to_value(&value).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 3);
    }
    three(());
    three(Unit);
    three(Wrapped(Unit));
    three(Empty {});
    three([0u8; 0]);
    three([[0u32; 4]; 0]);
    three::<[alloc::string::String; 0]>([]);
    three(((), [(); 5], Wrapped(Unit)));
    three(Both {
        wrapped: Wrapped(Unit),
        none: [],
    });

    // However deep the type that takes none is.
    let mut types: alloc::vec::Vec<_> = (1..=40).map(TypeDefOwned::StructNewType).collect();
    types.push(TypeDefOwned::StructUnit);
    types.push(TypeDefOwned::Sequence(0));
    types.push(TypeDefOwned::U8);
    types.push(TypeDefOwned::Map(42, 0));
    let reg = Registry::new(types);
    let json = serde_json::to_value(Value::new(&[3 << 2], 41, &reg)).unwrap();
    assert_eq!(json.as_array().unwrap().len(), 3);
    let json = serde_json::to_value(Value::new(&[2 << 2, 1, 2], 43, &reg)).unwrap();
    assert_eq!(json.as_object().unwrap().len(), 2);

    // And however many types it is made of, more than are looked at.
    let reg = Registry::new(alloc::vec![
        TypeDefOwned::StructUnit,
        TypeDefOwned::Tuple(alloc::vec![0; 300]),
        TypeDefOwned::Sequence(1),
    ]);
    let json = serde_json::to_value(Value::new(&[3 << 2], 2, &reg)).unwrap();
    assert_eq!(json.as_array().unwrap().len(), 3);
}

#[test]
fn a_type_that_holds_another_many_times_is_not_looked_at_in_full() {
    // Fifteen tuples, each of four of the next: a thousand million integers.
    let mut types: alloc::vec::Vec<_> = (1..=15)
        .map(|next| TypeDefOwned::Tuple(alloc::vec![next; 4]))
        .collect();
    types.push(TypeDefOwned::U8);
    types.push(TypeDefOwned::Array(0, 1));
    types.push(TypeDefOwned::Sequence(0));
    let reg = Registry::new(types);
    assert!(Value::new(&[], 16, &reg).size().is_err());
    assert!(Value::new(&[1, 2, 3], 16, &reg).array_get(0).is_none());
    #[cfg(feature = "json")]
    assert!(serde_json::to_value(Value::new(&[1 << 2, 1, 2, 3], 17, &reg)).is_err());
}

#[cfg(feature = "json")]
#[test]
fn text_and_bytes_are_as_long_as_they_say() {
    let text = alloc::string::String::from("abc");
    let (id, reg) = register(&text);
    let data = text.encode();
    assert!(serde_json::to_value(Value::new(&data[..2], id, &reg)).is_err());
    let mut more = data.clone();
    more.extend_from_slice(b"def");
    assert_eq!(
        serde_json::to_value(Value::new(&more, id, &reg)).unwrap(),
        "abc"
    );

    let bytes = alloc::vec![1u8, 2, 3];
    let (id, reg) = register(&bytes);
    let data = bytes.encode();
    assert!(serde_json::to_value(Value::new(&data[..2], id, &reg)).is_err());
    let mut more = data.clone();
    more.extend_from_slice(&[4, 5]);
    assert_eq!(
        serde_json::to_value(Value::new(&more, id, &reg)).unwrap(),
        serde_json::json!([1, 2, 3])
    );
}

#[cfg(feature = "json")]
#[test]
fn a_variant_with_named_fields_cut_short_is_not_serialized() {
    #[derive(Encode, TypeInfo)]
    enum Choice {
        Named {
            id: u32,
            name: alloc::string::String,
        },
    }
    let input = Choice::Named {
        id: 1,
        name: "name".into(),
    };
    let data = input.encode();
    let (id, reg) = register(&input);
    assert!(serde_json::to_string(&Value::new(&data, id, &reg)).is_ok());
    assert!(serde_json::to_string(&Value::new(&data[..data.len() - 1], id, &reg)).is_err());
    assert!(serde_json::to_string(&Value::new(&data[..3], id, &reg)).is_err());
}
