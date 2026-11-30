# Changelog

## Unreleased

- scale-serialization is now GPL-3.0-or-later, like the rest of the Virto
  SDK. Releases up to 1.2.0 remain Apache-2.0.
- `decode_metadata` reads the runtime API section of metadata V15 into
  `RawMetadata::apis`: each API's methods, with the type ids of their inputs
  and of their answer. It is empty for V14 and after a filtered decode.
  Code that builds a `RawMetadata` literal must set the new field, and code
  that takes one apart must name it. Metadata V15 whose runtime API section
  is missing or cut short, which used to decode, is now an error.

### Fixed

- `Value::size` took an array to be as long as its first element times its
  length. That is wrong when the elements differ in length, as the junctions
  of an XCM location do, so a value holding such an array was split at the
  wrong byte: `to_text`, `Display` and serializing it gave another value or
  panicked, and `Value::array_get` gave the wrong bytes. Each element is now
  measured, unless the type alone decides its size.
- A value whose bytes end before its type does could panic in
  `Cursor::next_value`, `to_text`, `field`, `field_at`, `tuple_get` and when
  serialized. It is now an error, and `None` from the accessors.
  `Value::size` is an error for one too: it used to answer what the type
  needs, which could be more than the bytes there are.
- Serializing a `Value` of text or bytes took all the bytes after the
  length, fewer or more than it says. It takes as many as the length says.
- A sequence or a map whose length is more than its bytes can hold is
  refused before it is serialized. The length went to the serializer first,
  and `serde_json::Value` reserved memory for it: the process could stop.
  Elements that may take no bytes are not covered.
- `Value::size` is an error when a length and what comes before it overflow
  a `usize`. It used to panic, or wrap around in a release build.
- With type information, a sequence or a map with more values than a tuple,
  a tuple struct or a tuple variant has fields is refused. It used to panic,
  as bytes given for a tuple type did.
- `from_text` panicked when the text left after a value had a multi-byte
  character across its 40th byte.

### Added

- `Value::as_compact` reads the integer of a `Compact<_>`, `Value::as_bytes`
  the bytes of a `Vec<u8>` or `[u8; N]` without their length, and
  `Value::inner` the value a newtype struct wraps.

### Fixed

- A `Value` of a `Compact` type gave a serializer a truncated integer above
  64 bits, and above 32 bits on 32-bit targets: it was read as a length. A
  `Compact<u128>` balance came out wrong in text and JSON. Converting one
  above 64 bits to a `serde_json::Value`, which cannot hold it, is now an
  error instead of that wrong number.
- `to_text` and `Display` printed a `Compact` the same truncated way.

### Changed

- With type information, an integer that does not fit its type is refused.
  It used to be cut to the type's width, so `256` for a `u8` was written
  as `0`. A negative number for an unsigned type is refused too. This holds
  for each element of a sequence: `[256]` for a `Vec<u8>`, or a byte above
  127 for an `i8`, is refused.

### Fixed

- With type information, an integer narrower than its type was written at
  its own width: a `u32` for a `u128` field as four bytes, a `u64` as
  eight, and any of `u8`, `u16` or `u32` for a compact field as raw bytes.
  Every integer is now written at the width the type declares, or compact.
- `i128` is serialized instead of refused.

## 1.2.0

Serializing with type information is stricter and fixes several encodings,
so some input that used to be accepted is now refused. Such input used to
encode into wrong SCALE bytes, so it is released as a minor version.

### Changed

- Struct fields given as a map are matched by name instead of by position.
  Fields are written in declaration order, whatever the order of the input's
  keys (serde_json objects iterate sorted by key). An unknown, duplicate or
  missing field is an error; a missing `Option` field is `None`.
- An `Option` takes the bare value: `5`, not `{"Some": 5}`, which is now an
  error. A null is `None`.
- `RawPallet` has an `errors_ty` field, so filtered metadata keeps pallet
  error types. Code that builds a `RawPallet` literal must set it.

### Added

- `Value::variant_field_at` returns one field of the selected enum variant,
  whether its payload is a newtype, a tuple or a named struct.

### Fixed

- A newtype at the root (e.g. a transaction extension wrapping
  `Compact<Nonce>`) was serialized without its inner type, as raw bytes.
- Types wrapped in more than one newtype (e.g. a `BoundedBTreeSet` of tuples)
  got wrong length prefixes.
- A Rust `Option` serialized with type information got its `Some` tag twice:
  `Some(5u32)` became `01 01 05 00 00 00`.
- A null for an `Option` type was encoded as `Some` with no payload.
