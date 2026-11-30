use crate::error::Error;
#[cfg(feature = "json")]
use crate::prelude::ToString;
use crate::registry::*;
use bytes::Buf;
use core::str;
use serde::ser::{SerializeMap, SerializeSeq, SerializeTuple, SerializeTupleStruct};
use serde::Serialize;

/// Compute the byte size of a SCALE-encoded value given its type.
pub(crate) fn ty_size(registry: &Registry, data: &[u8], ty: TypeId) -> Result<usize, Error> {
    match registry.resolve(ty).ok_or(Error::TypeNotFound(ty))? {
        TypeDef::U8 | TypeDef::I8 | TypeDef::Bool => Ok(1),
        TypeDef::U16 | TypeDef::I16 => Ok(2),
        TypeDef::U32 | TypeDef::I32 | TypeDef::Char => Ok(4),
        TypeDef::U64 | TypeDef::I64 => Ok(8),
        TypeDef::U128 | TypeDef::I128 => Ok(16),
        TypeDef::Str | TypeDef::Bytes => {
            let (l, p) = sequence_size(data)?;
            l.checked_add(p).ok_or(Error::Eof)
        }
        TypeDef::StructUnit => Ok(0),
        TypeDef::StructNewType(inner) => ty_size(registry, data, inner),
        TypeDef::Struct(fields) => fields
            .iter()
            .try_fold(0, |at, f| end_of(registry, data, at, f.ty)),
        TypeDef::StructTuple(tys) | TypeDef::Tuple(tys) => tys
            .iter()
            .try_fold(0, |at, ty| end_of(registry, data, at, *ty)),
        TypeDef::Variant(vdef) => {
            let &idx = data.first().ok_or(Error::Eof)?;
            let var = vdef.variant(idx)?;
            match var.fields() {
                Fields::Unit => Ok(1),
                Fields::NewType(ty) => end_of(registry, data, 1, ty),
                Fields::Tuple(tys) => tys
                    .iter()
                    .try_fold(1, |at, ty| end_of(registry, data, at, *ty)),
                Fields::Struct(fields) => fields
                    .iter()
                    .try_fold(1, |at, f| end_of(registry, data, at, f.ty)),
            }
        }
        TypeDef::Sequence(ty_id) => {
            let (len, prefix_size) = sequence_size(data)?;
            (0..len).try_fold(prefix_size, |at, _| end_of(registry, data, at, ty_id))
        }
        TypeDef::Array(ty_id, len) => array_size(registry, data, ty_id, len),
        TypeDef::Map(ty_k, ty_v) => {
            let (len, prefix_size) = sequence_size(data)?;
            (0..len).try_fold(prefix_size, |at, _| {
                let value = end_of(registry, data, at, ty_k)?;
                end_of(registry, data, value, ty_v)
            })
        }
        TypeDef::Compact(_) => compact_size(data),
        TypeDef::BitSequence(_, _) => {
            let (bit_len, prefix_size) = sequence_size(data)?;
            Ok(prefix_size + bit_len.div_ceil(8))
        }
    }
}

/// Where the value of type `ty` that starts at `at` ends.
fn end_of(registry: &Registry, data: &[u8], at: usize, ty: TypeId) -> Result<usize, Error> {
    let size = ty_size(registry, data.get(at..).ok_or(Error::Eof)?, ty)?;
    at.checked_add(size).ok_or(Error::Eof)
}

/// The size of the first `len` elements of an array of `ty`. Each element is
/// measured, since two values of one type can differ in length, unless the
/// type alone decides it.
fn array_size(registry: &Registry, data: &[u8], ty: TypeId, len: u32) -> Result<usize, Error> {
    match fixed_size(registry, ty, &mut { TYPES_LOOKED_AT }) {
        Some(size) => size.checked_mul(len as usize).ok_or(Error::Eof),
        None => (0..len).try_fold(0, |at, _| end_of(registry, data, at, ty)),
    }
}

/// How many types [`fixed_size`] and [`least_size`] look at before giving up.
const TYPES_LOOKED_AT: u16 = 256;

/// The size every value of `ty` has, when the type alone decides it: an
/// integer, a `bool`, a `char`, a unit, or a newtype, array, tuple or struct
/// of such types. It gives up after `budget` types.
fn fixed_size(registry: &Registry, ty: TypeId, budget: &mut u16) -> Option<usize> {
    *budget = budget.checked_sub(1)?;
    match registry.resolve(ty)? {
        TypeDef::StructNewType(inner) => fixed_size(registry, inner, budget),
        TypeDef::Array(_, 0) => Some(0),
        TypeDef::Array(inner, len) => {
            fixed_size(registry, inner, budget)?.checked_mul(len as usize)
        }
        TypeDef::Tuple(tys) | TypeDef::StructTuple(tys) => {
            tys.iter().try_fold(0usize, |size, ty| {
                size.checked_add(fixed_size(registry, *ty, budget)?)
            })
        }
        TypeDef::Struct(fields) => fields.iter().try_fold(0usize, |size, f| {
            size.checked_add(fixed_size(registry, f.ty, budget)?)
        }),
        _ => leaf_size(registry, ty),
    }
}

/// The fewest bytes a value of `ty` takes, and zero when it cannot tell.
fn least_size(registry: &Registry, ty: TypeId, budget: &mut u16) -> usize {
    let Some(left) = budget.checked_sub(1) else {
        return 0;
    };
    *budget = left;
    match registry.resolve(ty) {
        None | Some(TypeDef::Array(_, 0)) => 0,
        Some(TypeDef::StructNewType(inner)) => least_size(registry, inner, budget),
        Some(TypeDef::Array(inner, len)) => {
            least_size(registry, inner, budget).saturating_mul(len as usize)
        }
        Some(TypeDef::Tuple(tys) | TypeDef::StructTuple(tys)) => {
            tys.iter().fold(0usize, |size, ty| {
                size.saturating_add(least_size(registry, *ty, budget))
            })
        }
        Some(TypeDef::Struct(fields)) => fields.iter().fold(0usize, |size, f| {
            size.saturating_add(least_size(registry, f.ty, budget))
        }),
        // A length, a variant's index or a compact integer: a byte or more.
        Some(_) => leaf_size(registry, ty).unwrap_or(1),
    }
}

/// The size of a type that holds no other and is always as long.
fn leaf_size(registry: &Registry, ty: TypeId) -> Option<usize> {
    use TypeDef::*;
    matches!(
        registry.resolve(ty)?,
        U8 | U16 | U32 | U64 | U128 | I8 | I16 | I32 | I64 | I128 | Bool | Char | StructUnit
    )
    .then(|| ty_size(registry, &[], ty).ok())?
}

/// Refuse a sequence of `len` elements of `ty` that `data` cannot hold, when
/// an element is known to take a byte or more. The length goes to a
/// serializer before the elements, and one may reserve memory for it.
fn fits(registry: &Registry, data: &[u8], ty: TypeId, len: usize) -> Result<(), Error> {
    match least_size(registry, ty, &mut { TYPES_LOOKED_AT }) {
        0 => Ok(()),
        least if len > data.len() / least => Err(Error::Eof),
        _ => Ok(()),
    }
}

/// A container for SCALE encoded data that can serialize types directly
/// with the help of a type registry and without using an intermediate representation.
pub struct Value<'a> {
    pub(crate) data: &'a [u8],
    pub(crate) ty_id: TypeId,
    pub(crate) registry: &'a Registry,
}

impl<'a> Value<'a> {
    /// Wrap raw SCALE-encoded `data` as a typed value.
    #[must_use]
    pub fn new(data: &'a [u8], ty_id: TypeId, registry: &'a Registry) -> Self {
        Value {
            data,
            ty_id,
            registry,
        }
    }

    /// The underlying type definition.
    #[inline]
    pub fn ty(&self) -> Option<TypeDef<'a>> {
        self.registry.resolve(self.ty_id)
    }

    /// Byte length of this value's SCALE encoding. A value whose bytes end
    /// before its type does has none.
    pub fn size(&self) -> Result<usize, Error> {
        let size = ty_size(self.registry, self.data, self.ty_id)?;
        if size > self.data.len() {
            return Err(Error::Eof);
        }
        Ok(size)
    }

    fn cursor(&self) -> Cursor<'a> {
        Cursor::new(self.data, self.registry)
    }

    // primitive extraction

    fn read_le<const N: usize>(&self) -> Option<[u8; N]> {
        self.data.get(..N)?.try_into().ok()
    }

    pub fn as_u8(&self) -> Option<u8> {
        matches!(self.ty()?, TypeDef::U8).then(|| ())?;
        self.data.first().copied()
    }
    pub fn as_u16(&self) -> Option<u16> {
        matches!(self.ty()?, TypeDef::U16).then(|| ())?;
        Some(u16::from_le_bytes(self.read_le()?))
    }
    pub fn as_u32(&self) -> Option<u32> {
        matches!(self.ty()?, TypeDef::U32).then(|| ())?;
        Some(u32::from_le_bytes(self.read_le()?))
    }
    pub fn as_u64(&self) -> Option<u64> {
        matches!(self.ty()?, TypeDef::U64).then(|| ())?;
        Some(u64::from_le_bytes(self.read_le()?))
    }
    pub fn as_u128(&self) -> Option<u128> {
        matches!(self.ty()?, TypeDef::U128).then(|| ())?;
        Some(u128::from_le_bytes(self.read_le()?))
    }
    pub fn as_i8(&self) -> Option<i8> {
        matches!(self.ty()?, TypeDef::I8).then(|| ())?;
        self.data.first().map(|&b| b as i8)
    }
    pub fn as_i16(&self) -> Option<i16> {
        matches!(self.ty()?, TypeDef::I16).then(|| ())?;
        Some(i16::from_le_bytes(self.read_le()?))
    }
    pub fn as_i32(&self) -> Option<i32> {
        matches!(self.ty()?, TypeDef::I32).then(|| ())?;
        Some(i32::from_le_bytes(self.read_le()?))
    }
    pub fn as_i64(&self) -> Option<i64> {
        matches!(self.ty()?, TypeDef::I64).then(|| ())?;
        Some(i64::from_le_bytes(self.read_le()?))
    }
    pub fn as_i128(&self) -> Option<i128> {
        matches!(self.ty()?, TypeDef::I128).then(|| ())?;
        Some(i128::from_le_bytes(self.read_le()?))
    }
    pub fn as_bool(&self) -> Option<bool> {
        matches!(self.ty()?, TypeDef::Bool).then(|| ())?;
        self.data.first().map(|&b| b != 0)
    }

    pub fn as_char(&self) -> Option<char> {
        if !matches!(self.ty()?, TypeDef::Char) {
            return None;
        }
        char::from_u32(u32::from_le_bytes(self.read_le()?))
    }

    pub fn as_str(&self) -> Option<&'a str> {
        if !matches!(self.ty()?, TypeDef::Str) {
            return None;
        }
        let (len, prefix) = sequence_size(self.data).ok()?;
        str::from_utf8(self.data.get(prefix..prefix + len)?).ok()
    }

    /// The integer of a `Compact<_>` value, whatever its width.
    pub fn as_compact(&self) -> Option<u128> {
        matches!(self.ty()?, TypeDef::Compact(_)).then(|| ())?;
        compact_value(self.data).ok()
    }

    /// The bytes of a `Vec<u8>` or a `[u8; N]`, without a length prefix. A
    /// newtype around one, such as an account id, is read through
    /// [`inner`](Self::inner) first.
    pub fn as_bytes(&self) -> Option<&'a [u8]> {
        let is_u8 = |ty| matches!(self.registry.resolve(ty), Some(TypeDef::U8));
        match self.ty()? {
            TypeDef::Bytes => {}
            TypeDef::Sequence(ty) if is_u8(ty) => {}
            TypeDef::Array(ty, len) if is_u8(ty) => return self.data.get(..len as usize),
            _ => return None,
        }
        let (len, prefix) = sequence_size(self.data).ok()?;
        self.data.get(prefix..prefix.checked_add(len)?)
    }

    /// The value a newtype struct wraps: one layer of it.
    pub fn inner(&self) -> Option<Value<'a>> {
        let TypeDef::StructNewType(ty) = self.ty()? else {
            return None;
        };
        Some(Value::new(self.data, ty, self.registry))
    }

    // type predicates

    pub fn is_u8(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::U8))
    }
    pub fn is_u16(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::U16))
    }
    pub fn is_u32(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::U32))
    }
    pub fn is_u64(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::U64))
    }
    pub fn is_u128(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::U128))
    }
    pub fn is_i8(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::I8))
    }
    pub fn is_i16(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::I16))
    }
    pub fn is_i32(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::I32))
    }
    pub fn is_i64(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::I64))
    }
    pub fn is_i128(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::I128))
    }
    pub fn is_bool(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::Bool))
    }
    pub fn is_char(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::Char))
    }
    pub fn is_string(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::Str))
    }
    pub fn is_sequence(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::Sequence(_)))
    }
    pub fn is_array(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::Array(..)))
    }
    pub fn is_tuple(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::Tuple(_)))
    }
    pub fn is_compact(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::Compact(_)))
    }
    pub fn is_variant(&self) -> bool {
        matches!(self.ty(), Some(TypeDef::Variant(_)))
    }
    pub fn is_composite(&self) -> bool {
        matches!(
            self.ty(),
            Some(
                TypeDef::Struct(_)
                    | TypeDef::StructUnit
                    | TypeDef::StructNewType(_)
                    | TypeDef::StructTuple(_)
            )
        )
    }

    // sequence access

    pub fn sequence_len(&self) -> Option<usize> {
        matches!(self.ty()?, TypeDef::Sequence(_))
            .then(|| sequence_size(self.data).ok().map(|(len, _)| len))?
    }

    pub fn sequence_get(&self, index: usize) -> Option<Value<'a>> {
        let TypeDef::Sequence(inner_ty) = self.ty()? else {
            return None;
        };
        let (len, prefix_size) = sequence_size(self.data).ok()?;
        if index >= len {
            return None;
        }
        let ty_id = inner_ty;
        let mut cursor = Cursor::new(&self.data[prefix_size..], self.registry);
        for _ in 0..index {
            cursor.next_value(ty_id).ok()?;
        }
        cursor.next_value(ty_id).ok()
    }

    pub fn sequence_iter(&self) -> Option<SeqIter<'a>> {
        let TypeDef::Sequence(inner_ty) = self.ty()? else {
            return None;
        };
        let (len, prefix_size) = sequence_size(self.data).ok()?;
        Some(SeqIter {
            cursor: Cursor::new(&self.data[prefix_size..], self.registry),
            ty_id: inner_ty,
            remaining: len,
        })
    }

    // array access

    pub fn array_len(&self) -> Option<u32> {
        let TypeDef::Array(_, len) = self.ty()? else {
            return None;
        };
        Some(len)
    }

    pub fn array_get(&self, index: u32) -> Option<Value<'a>> {
        let TypeDef::Array(ty_id, len) = self.ty()? else {
            return None;
        };
        if index >= len {
            return None;
        }
        let start = array_size(self.registry, self.data, ty_id, index).ok()?;
        let mut rest = Cursor::new(self.data.get(start..)?, self.registry);
        rest.next_value(ty_id).ok()
    }

    // struct/composite access

    pub fn field_count(&self) -> Option<usize> {
        let TypeDef::Struct(fields) = self.ty()? else {
            return None;
        };
        Some(fields.len())
    }

    pub fn field_at(&self, index: usize) -> Option<Value<'a>> {
        let TypeDef::Struct(fields) = self.ty()? else {
            return None;
        };
        let field = fields.iter().nth(index)?;
        let mut cursor = self.cursor();
        for f in fields.iter().take(index) {
            cursor.next_value(f.ty).ok()?;
        }
        cursor.next_value(field.ty).ok()
    }

    pub fn field(&self, name: &str) -> Option<Value<'a>> {
        let TypeDef::Struct(fields) = self.ty()? else {
            return None;
        };
        let mut cursor = self.cursor();
        for f in fields {
            let value = cursor.next_value(f.ty).ok()?;
            if f.name == name {
                return Some(value);
            }
        }
        None
    }

    pub fn fields_iter(&self) -> Option<FieldIter<'a>> {
        let TypeDef::Struct(fields) = self.ty()? else {
            return None;
        };
        let field_vec: alloc::vec::Vec<Field<'a>> = fields.iter().collect();
        Some(FieldIter {
            cursor: self.cursor(),
            fields: field_vec,
            index: 0,
        })
    }

    // tuple access

    pub fn tuple_len(&self) -> Option<usize> {
        let TypeDef::Tuple(tys) = self.ty()? else {
            return None;
        };
        Some(tys.len())
    }

    pub fn tuple_get(&self, index: usize) -> Option<Value<'a>> {
        let TypeDef::Tuple(tys) = self.ty()? else {
            return None;
        };
        let ty_id = *tys.get(index)?;
        let mut cursor = self.cursor();
        for ty in tys.iter().take(index) {
            cursor.next_value(*ty).ok()?;
        }
        cursor.next_value(ty_id).ok()
    }

    pub fn tuple_iter(&self) -> Option<TupleIter<'a>> {
        let TypeDef::Tuple(tys) = self.ty()? else {
            return None;
        };
        Some(TupleIter {
            cursor: self.cursor(),
            types: tys,
            index: 0,
        })
    }

    // variant/enum access

    pub fn variant_index(&self) -> Option<u8> {
        let TypeDef::Variant(_) = self.ty()? else {
            return None;
        };
        self.data.first().copied()
    }

    pub fn variant_name(&self) -> Option<&str> {
        let TypeDef::Variant(vdef) = self.ty()? else {
            return None;
        };
        let idx = *self.data.first()?;
        vdef.variant(idx).ok().map(|v| v.name())
    }

    pub fn variant_data(&self) -> Option<Value<'a>> {
        let TypeDef::Variant(vdef) = self.ty()? else {
            return None;
        };
        let var = vdef.variant(*self.data.first()?).ok()?;
        let Fields::NewType(ty_id) = var.fields() else {
            return None;
        };
        Some(Value::new(&self.data[1..], ty_id, self.registry))
    }

    /// Return one field from the selected enum variant, regardless of whether
    /// its payload is represented as a newtype, tuple, or named struct.
    pub fn variant_field_at(&self, index: usize) -> Option<Value<'a>> {
        let TypeDef::Variant(vdef) = self.ty()? else {
            return None;
        };
        let variant = vdef.variant(*self.data.first()?).ok()?;
        let data = self.data.get(1..)?;
        let types: alloc::vec::Vec<TypeId> = match variant.fields() {
            Fields::Unit => return None,
            Fields::NewType(ty) => alloc::vec![ty],
            Fields::Tuple(types) => types.to_vec(),
            Fields::Struct(fields) => fields.iter().map(|field| field.ty).collect(),
        };
        let ty = *types.get(index)?;
        let mut cursor = Cursor::new(data, self.registry);
        for field_ty in types.iter().take(index) {
            cursor.next_value(*field_ty).ok()?;
        }
        cursor.next_value(ty).ok()
    }
}

/// A zero-copy cursor over SCALE-encoded bytes that yields [`Value`]s
/// while advancing through the data.
pub struct Cursor<'a> {
    pub(crate) data: &'a [u8],
    pub(crate) registry: &'a Registry,
}

impl<'a> Cursor<'a> {
    #[must_use]
    pub fn new(data: &'a [u8], registry: &'a Registry) -> Self {
        Cursor { data, registry }
    }

    /// Decode the next value of type `ty_id`, advancing past its bytes.
    pub fn next_value(&mut self, ty_id: TypeId) -> Result<Value<'a>, Error> {
        let size = ty_size(self.registry, self.data, ty_id)?;
        let (chunk, rest) = self.data.split_at_checked(size).ok_or(Error::Eof)?;
        self.data = rest;
        Ok(Value {
            data: chunk,
            ty_id,
            registry: self.registry,
        })
    }

    /// Bytes not yet consumed.
    #[must_use]
    pub fn remaining(&self) -> &'a [u8] {
        self.data
    }
}

/// Iterator over elements of a SCALE-encoded sequence.
pub struct SeqIter<'a> {
    cursor: Cursor<'a>,
    ty_id: TypeId,
    remaining: usize,
}

impl<'a> Iterator for SeqIter<'a> {
    type Item = Value<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        (self.remaining > 0).then(|| {
            self.remaining -= 1;
            self.cursor.next_value(self.ty_id).ok()
        })?
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for SeqIter<'_> {}

/// Iterator over named fields of a SCALE-encoded struct.
pub struct FieldIter<'a> {
    cursor: Cursor<'a>,
    fields: alloc::vec::Vec<Field<'a>>,
    index: usize,
}

impl<'a> Iterator for FieldIter<'a> {
    type Item = (&'a str, Value<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let field = self.fields.get(self.index)?;
        self.index += 1;
        let val = self.cursor.next_value(field.ty).ok()?;
        Some((field.name, val))
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = self.fields.len() - self.index;
        (rem, Some(rem))
    }
}

impl ExactSizeIterator for FieldIter<'_> {}

/// Iterator over elements of a SCALE-encoded tuple.
pub struct TupleIter<'a> {
    cursor: Cursor<'a>,
    types: &'a [TypeId],
    index: usize,
}

impl<'a> Iterator for TupleIter<'a> {
    type Item = Value<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let &ty_id = self.types.get(self.index)?;
        self.index += 1;
        self.cursor.next_value(ty_id).ok()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = self.types.len() - self.index;
        (rem, Some(rem))
    }
}

impl ExactSizeIterator for TupleIter<'_> {}

// Serialize impl

use serde::ser::Error as _;

impl Serialize for Value<'_> {
    fn serialize<S>(&self, ser: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut data: &[u8] = self.data;
        let ty = self
            .registry
            .resolve(self.ty_id)
            .ok_or_else(|| S::Error::custom(Error::TypeNotFound(self.ty_id)))?;
        // The integers below are read without looking at what is left.
        if leaf_size(self.registry, self.ty_id).is_some_and(|size| data.len() < size) {
            return Err(S::Error::custom(Error::Eof));
        }

        match ty {
            TypeDef::Bool => ser.serialize_bool(data.get_u8() != 0),
            TypeDef::U8 => ser.serialize_u8(data.get_u8()),
            TypeDef::U16 => ser.serialize_u16(data.get_u16_le()),
            TypeDef::U32 => ser.serialize_u32(data.get_u32_le()),
            TypeDef::U64 => ser.serialize_u64(data.get_u64_le()),
            TypeDef::U128 => ser.serialize_u128(data.get_u128_le()),
            TypeDef::I8 => ser.serialize_i8(data.get_i8()),
            TypeDef::I16 => ser.serialize_i16(data.get_i16_le()),
            TypeDef::I32 => ser.serialize_i32(data.get_i32_le()),
            TypeDef::I64 => ser.serialize_i64(data.get_i64_le()),
            TypeDef::I128 => ser.serialize_i128(data.get_i128_le()),
            TypeDef::Compact(_) => {
                ser.serialize_u128(compact_value(data).map_err(S::Error::custom)?)
            }
            TypeDef::Bytes => {
                let (len, s) = sequence_size(data).map_err(S::Error::custom)?;
                data.advance(s);
                let bytes = data
                    .get(..len)
                    .ok_or_else(|| S::Error::custom(Error::Eof))?;
                ser.serialize_bytes(bytes)
            }
            TypeDef::Char => {
                let code = data.get_u32_le();
                let c = char::from_u32(code)
                    .ok_or_else(|| S::Error::custom(Error::InvalidChar(code)))?;
                ser.serialize_char(c)
            }
            TypeDef::Str => {
                let (len, s) = sequence_size(data).map_err(S::Error::custom)?;
                data.advance(s);
                let text = data
                    .get(..len)
                    .ok_or_else(|| S::Error::custom(Error::Eof))?;
                let text =
                    str::from_utf8(text).map_err(|_| S::Error::custom(Error::InvalidUtf8))?;
                ser.serialize_str(text)
            }
            TypeDef::Sequence(ty_id) => {
                let (len, p_size) = sequence_size(data).map_err(S::Error::custom)?;
                data.advance(p_size);
                fits(self.registry, data, ty_id, len).map_err(S::Error::custom)?;
                let mut cursor = Cursor::new(data, self.registry);
                let mut seq = ser.serialize_seq(Some(len))?;
                for _ in 0..len {
                    seq.serialize_element(&cursor.next_value(ty_id).map_err(S::Error::custom)?)?;
                }
                seq.end()
            }
            TypeDef::Map(ty_k, ty_v) => {
                let (len, p_size) = sequence_size(data).map_err(S::Error::custom)?;
                data.advance(p_size);
                // An entry is as long as its key and its value together.
                fits(self.registry, data, ty_k, len).map_err(S::Error::custom)?;
                fits(self.registry, data, ty_v, len).map_err(S::Error::custom)?;
                let mut cursor = Cursor::new(data, self.registry);
                let mut state = ser.serialize_map(Some(len))?;
                for _ in 0..len {
                    let key = cursor.next_value(ty_k).map_err(S::Error::custom)?;
                    let val = cursor.next_value(ty_v).map_err(S::Error::custom)?;
                    state.serialize_entry(&key, &val)?;
                }
                state.end()
            }
            TypeDef::Array(ty_id, len) => {
                let mut cursor = Cursor::new(data, self.registry);
                let mut state = ser.serialize_tuple(len as usize)?;
                for _ in 0..len {
                    state
                        .serialize_element(&cursor.next_value(ty_id).map_err(S::Error::custom)?)?;
                }
                state.end()
            }
            TypeDef::Tuple(fields) => {
                let mut cursor = Cursor::new(data, self.registry);
                let mut state = ser.serialize_tuple(fields.len())?;
                for ty_id in fields {
                    state
                        .serialize_element(&cursor.next_value(*ty_id).map_err(S::Error::custom)?)?;
                }
                state.end()
            }
            TypeDef::Struct(fields) => {
                let mut cursor = Cursor::new(data, self.registry);
                let mut state = ser.serialize_map(Some(fields.len()))?;
                for f in fields {
                    state.serialize_key(&f.name)?;
                    state.serialize_value(&cursor.next_value(f.ty).map_err(S::Error::custom)?)?;
                }
                state.end()
            }
            TypeDef::StructUnit => ser.serialize_unit(),
            TypeDef::StructNewType(ty_id) => {
                let mut cursor = Cursor::new(data, self.registry);
                ser.serialize_newtype_struct(
                    "",
                    &cursor.next_value(ty_id).map_err(S::Error::custom)?,
                )
            }
            TypeDef::StructTuple(fields) => {
                let mut cursor = Cursor::new(data, self.registry);
                let mut state = ser.serialize_tuple_struct("", fields.len())?;
                for ty_id in fields {
                    state.serialize_field(&cursor.next_value(*ty_id).map_err(S::Error::custom)?)?;
                }
                state.end()
            }
            TypeDef::Variant(vdef) => {
                if data.is_empty() {
                    return Err(S::Error::custom(Error::Eof));
                }
                let idx = data.get_u8();
                let var = vdef.variant(idx).map_err(S::Error::custom)?;
                let is_option = vdef.name() == "Option";
                let var_name = var.name();
                let var_fields = var.fields();
                let mut cursor = Cursor::new(data, self.registry);

                match var_fields {
                    Fields::Unit => {
                        if is_option && var_name == "None" {
                            ser.serialize_none()
                        } else {
                            ser.serialize_str(var_name)
                        }
                    }
                    Fields::NewType(ty_id) => {
                        let v = cursor.next_value(ty_id).map_err(S::Error::custom)?;
                        if is_option && var_name == "Some" {
                            ser.serialize_some(&v)
                        } else {
                            let mut s = ser.serialize_map(Some(1))?;
                            s.serialize_key(var_name)?;
                            s.serialize_value(&v)?;
                            s.end()
                        }
                    }
                    Fields::Tuple(tys) => {
                        let mut s = ser.serialize_map(Some(1))?;
                        s.serialize_key(var_name)?;
                        let vals: Result<alloc::vec::Vec<_>, _> = tys
                            .iter()
                            .map(|ty| cursor.next_value(*ty).map_err(S::Error::custom))
                            .collect();
                        s.serialize_value(&vals?)?;
                        s.end()
                    }
                    Fields::Struct(fields) => {
                        let field_vec: alloc::vec::Vec<Field<'_>> = fields.iter().collect();
                        let mut s = ser.serialize_map(Some(1))?;
                        s.serialize_key(var_name)?;
                        s.serialize_value(&VariantStructFields(&mut cursor, &field_vec))?;
                        s.end()
                    }
                }
            }
            TypeDef::BitSequence(_, _) => {
                let (bit_len, prefix_size) = sequence_size(data).map_err(S::Error::custom)?;
                data.advance(prefix_size);
                let byte_len = bit_len.div_ceil(8);
                if data.len() < byte_len {
                    return Err(S::Error::custom(Error::Eof));
                }
                ser.serialize_bytes(&data[..byte_len])
            }
        }
    }
}

/// Helper to serialize variant struct fields as a map without intermediate allocation.
struct VariantStructFields<'a, 'b>(&'b mut Cursor<'a>, &'b [Field<'a>]);

impl Serialize for VariantStructFields<'_, '_> {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        let mut data = self.0.remaining();
        let mut state = ser.serialize_map(Some(self.1.len()))?;
        for f in self.1 {
            state.serialize_key(&f.name)?;
            let size = ty_size(self.0.registry, data, f.ty).map_err(S::Error::custom)?;
            let (chunk, rest) = data
                .split_at_checked(size)
                .ok_or_else(|| S::Error::custom(Error::Eof))?;
            data = rest;
            state.serialize_value(&Value::new(chunk, f.ty, self.0.registry))?;
        }
        state.end()
    }
}

#[inline]
fn compact_size(data: &[u8]) -> Result<usize, Error> {
    let &first = data.first().ok_or(Error::Eof)?;
    match first & 0b11 {
        0 => Ok(1),
        1 if data.len() >= 2 => Ok(2),
        2 if data.len() >= 4 => Ok(4),
        3 => {
            let total = 1 + (first >> 2) as usize + 4;
            (data.len() >= total).then_some(total).ok_or(Error::Eof)
        }
        _ => Err(Error::Eof),
    }
}

/// The integer a compact encoding holds, up to 128 bits. A length goes
/// through [`sequence_size`], which has no use for more than a `usize`.
pub(crate) fn compact_value(data: &[u8]) -> Result<u128, Error> {
    let size = compact_size(data)?;
    let bytes = data.get(..size).ok_or(Error::Eof)?;
    let mut wide = [0u8; 16];
    if size > 4 {
        // The first byte holds only the count of the bytes that follow.
        let digits = &bytes[1..];
        wide.get_mut(..digits.len())
            .ok_or_else(|| Error::BadInput("compact integer wider than 128 bits".into()))?
            .copy_from_slice(digits);
        return Ok(u128::from_le_bytes(wide));
    }
    wide[..size].copy_from_slice(bytes);
    Ok(u128::from_le_bytes(wide) >> 2)
}

pub(crate) fn sequence_size(data: &[u8]) -> Result<(usize, usize), Error> {
    let prefix = compact_size(data)?;
    let len = match prefix {
        1 => (data[0] >> 2) as usize,
        2 => ((data[0] as u16 >> 2) | ((data[1] as u16) << 6)) as usize,
        4 => {
            (((data[0] as u32) >> 2)
                | ((data[1] as u32) << 6)
                | ((data[2] as u32) << 14)
                | ((data[3] as u32) << 22)) as usize
        }
        n => {
            let byte_count = n - 1;
            let mut value: u64 = 0;
            for i in 0..byte_count.min(8) {
                value |= (data[1 + i] as u64) << (i * 8);
            }
            value as usize
        }
    };
    Ok((len, prefix))
}

impl AsRef<[u8]> for Value<'_> {
    fn as_ref(&self) -> &[u8] {
        self.data
    }
}

impl core::fmt::Debug for Value<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        write!(
            f,
            "Value {{ data: {:?}, type({}): {:?} }}",
            self.data,
            self.ty_id,
            self.ty()
        )
    }
}

#[cfg(all(feature = "json", not(feature = "text")))]
impl core::fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        let json = serde_json::to_string(self).map_err(|_| core::fmt::Error)?;
        write!(f, "{}", json)
    }
}

#[cfg(feature = "json")]
impl<'reg> TryFrom<Value<'reg>> for serde_json::Value {
    type Error = Error;

    fn try_from(val: Value<'reg>) -> Result<Self, Self::Error> {
        serde_json::value::to_value(val).map_err(|e| Error::Ser(e.to_string()))
    }
}
