use super::rrtl::rrtl_crc32;
use horizon_world::compression::Compression;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

pub const RRSN_MAGIC: [u8; 4] = *b"RRSN";
pub const RRUI_MAGIC: [u8; 4] = *b"RRUI";
pub const RRSN_VERSION: u16 = 1;
pub const RRUI_VERSION: u16 = 3;
pub const RRSN_HEADER_LEN: usize = 48;
pub const RRUI_HEADER_LEN: usize = 24;
const RRBIN_MAX_COLLECTION: usize = 16_777_216;
const RRBIN_MAX_BLOB: usize = 256 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct RrBinError(pub String);

impl std::fmt::Display for RrBinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RrBinError {}

impl serde::ser::Error for RrBinError {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

impl serde::de::Error for RrBinError {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

#[inline]
fn zigzag_i64(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

#[inline]
fn unzigzag_i64(v: u64) -> i64 {
    ((v >> 1) as i64) ^ ((v & 1) as i64).wrapping_neg()
}

#[inline]
fn write_var_u64(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(((v as u8) & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline]
fn read_var_u64(buf: &[u8], pos: &mut usize) -> Result<u64, RrBinError> {
    let mut out = 0u64;
    let mut shift = 0u32;
    for _ in 0..10 {
        let b = *buf
            .get(*pos)
            .ok_or_else(|| RrBinError("unexpected EOF in varint".to_owned()))?;
        *pos += 1;
        out |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok(out);
        }
        shift += 7;
    }
    Err(RrBinError("varint overflow".to_owned()))
}

struct RrBinSerializer {
    out: Vec<u8>,
}

impl RrBinSerializer {
    fn new() -> Self {
        Self {
            out: Vec::with_capacity(4096),
        }
    }
}

impl serde::Serializer for &mut RrBinSerializer {
    type Ok = ();
    type Error = RrBinError;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    fn is_human_readable(&self) -> bool {
        false
    }

    fn serialize_bool(self, v: bool) -> Result<(), RrBinError> {
        self.out.push(u8::from(v));
        Ok(())
    }

    fn serialize_i8(self, v: i8) -> Result<(), RrBinError> {
        self.out.push(v as u8);
        Ok(())
    }

    fn serialize_i16(self, v: i16) -> Result<(), RrBinError> {
        write_var_u64(&mut self.out, zigzag_i64(i64::from(v)));
        Ok(())
    }

    fn serialize_i32(self, v: i32) -> Result<(), RrBinError> {
        write_var_u64(&mut self.out, zigzag_i64(i64::from(v)));
        Ok(())
    }

    fn serialize_i64(self, v: i64) -> Result<(), RrBinError> {
        write_var_u64(&mut self.out, zigzag_i64(v));
        Ok(())
    }

    fn serialize_i128(self, v: i128) -> Result<(), RrBinError> {
        self.out.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_u8(self, v: u8) -> Result<(), RrBinError> {
        self.out.push(v);
        Ok(())
    }

    fn serialize_u16(self, v: u16) -> Result<(), RrBinError> {
        write_var_u64(&mut self.out, u64::from(v));
        Ok(())
    }

    fn serialize_u32(self, v: u32) -> Result<(), RrBinError> {
        write_var_u64(&mut self.out, u64::from(v));
        Ok(())
    }

    fn serialize_u64(self, v: u64) -> Result<(), RrBinError> {
        write_var_u64(&mut self.out, v);
        Ok(())
    }

    fn serialize_u128(self, v: u128) -> Result<(), RrBinError> {
        self.out.extend_from_slice(&v.to_be_bytes());
        Ok(())
    }

    fn serialize_f32(self, v: f32) -> Result<(), RrBinError> {
        self.out.extend_from_slice(&v.to_bits().to_le_bytes());
        Ok(())
    }

    fn serialize_f64(self, v: f64) -> Result<(), RrBinError> {
        self.out.extend_from_slice(&v.to_bits().to_le_bytes());
        Ok(())
    }

    fn serialize_char(self, v: char) -> Result<(), RrBinError> {
        write_var_u64(&mut self.out, u64::from(u32::from(v)));
        Ok(())
    }

    fn serialize_str(self, v: &str) -> Result<(), RrBinError> {
        write_var_u64(&mut self.out, v.len() as u64);
        self.out.extend_from_slice(v.as_bytes());
        Ok(())
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<(), RrBinError> {
        write_var_u64(&mut self.out, v.len() as u64);
        self.out.extend_from_slice(v);
        Ok(())
    }

    fn serialize_none(self) -> Result<(), RrBinError> {
        self.out.push(0);
        Ok(())
    }

    fn serialize_some<T: ?Sized + serde::Serialize>(self, value: &T) -> Result<(), RrBinError> {
        self.out.push(1);
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), RrBinError> {
        Ok(())
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<(), RrBinError> {
        Ok(())
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        variant_index: u32,
        _variant: &'static str,
    ) -> Result<(), RrBinError> {
        write_var_u64(&mut self.out, u64::from(variant_index));
        Ok(())
    }

    fn serialize_newtype_struct<T: ?Sized + serde::Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<(), RrBinError> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: ?Sized + serde::Serialize>(
        self,
        _name: &'static str,
        variant_index: u32,
        _variant: &'static str,
        value: &T,
    ) -> Result<(), RrBinError> {
        write_var_u64(&mut self.out, u64::from(variant_index));
        value.serialize(self)
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq, RrBinError> {
        let len = len.ok_or_else(|| RrBinError("sequence length required".to_owned()))?;
        write_var_u64(&mut self.out, len as u64);
        Ok(self)
    }

    fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, RrBinError> {
        Ok(self)
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleStruct, RrBinError> {
        Ok(self)
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        variant_index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant, RrBinError> {
        write_var_u64(&mut self.out, u64::from(variant_index));
        Ok(self)
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, RrBinError> {
        let len = len.ok_or_else(|| RrBinError("map length required".to_owned()))?;
        write_var_u64(&mut self.out, len as u64);
        Ok(self)
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStruct, RrBinError> {
        Ok(self)
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        variant_index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant, RrBinError> {
        write_var_u64(&mut self.out, u64::from(variant_index));
        Ok(self)
    }
}

impl serde::ser::SerializeSeq for &mut RrBinSerializer {
    type Ok = ();
    type Error = RrBinError;

    fn serialize_element<T: ?Sized + serde::Serialize>(&mut self, value: &T) -> Result<(), RrBinError> {
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), RrBinError> {
        Ok(())
    }
}

impl serde::ser::SerializeTuple for &mut RrBinSerializer {
    type Ok = ();
    type Error = RrBinError;

    fn serialize_element<T: ?Sized + serde::Serialize>(&mut self, value: &T) -> Result<(), RrBinError> {
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), RrBinError> {
        Ok(())
    }
}

impl serde::ser::SerializeTupleStruct for &mut RrBinSerializer {
    type Ok = ();
    type Error = RrBinError;

    fn serialize_field<T: ?Sized + serde::Serialize>(&mut self, value: &T) -> Result<(), RrBinError> {
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), RrBinError> {
        Ok(())
    }
}

impl serde::ser::SerializeTupleVariant for &mut RrBinSerializer {
    type Ok = ();
    type Error = RrBinError;

    fn serialize_field<T: ?Sized + serde::Serialize>(&mut self, value: &T) -> Result<(), RrBinError> {
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), RrBinError> {
        Ok(())
    }
}

impl serde::ser::SerializeMap for &mut RrBinSerializer {
    type Ok = ();
    type Error = RrBinError;

    fn serialize_key<T: ?Sized + serde::Serialize>(&mut self, key: &T) -> Result<(), RrBinError> {
        key.serialize(&mut **self)
    }

    fn serialize_value<T: ?Sized + serde::Serialize>(&mut self, value: &T) -> Result<(), RrBinError> {
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), RrBinError> {
        Ok(())
    }
}

impl serde::ser::SerializeStruct for &mut RrBinSerializer {
    type Ok = ();
    type Error = RrBinError;

    fn serialize_field<T: ?Sized + serde::Serialize>(
        &mut self,
        _key: &'static str,
        value: &T,
    ) -> Result<(), RrBinError> {
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), RrBinError> {
        Ok(())
    }
}

impl serde::ser::SerializeStructVariant for &mut RrBinSerializer {
    type Ok = ();
    type Error = RrBinError;

    fn serialize_field<T: ?Sized + serde::Serialize>(
        &mut self,
        _key: &'static str,
        value: &T,
    ) -> Result<(), RrBinError> {
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), RrBinError> {
        Ok(())
    }
}

struct RrBinDeserializer<'de> {
    buf: &'de [u8],
    pos: usize,
}

impl<'de> RrBinDeserializer<'de> {
    fn read_exact(&mut self, n: usize) -> Result<&'de [u8], RrBinError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| RrBinError("length overflow".to_owned()))?;
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or_else(|| RrBinError("unexpected EOF".to_owned()))?;
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, RrBinError> {
        let b = *self
            .buf
            .get(self.pos)
            .ok_or_else(|| RrBinError("unexpected EOF".to_owned()))?;
        self.pos += 1;
        Ok(b)
    }

    fn read_len(&mut self) -> Result<usize, RrBinError> {
        let len = read_var_u64(self.buf, &mut self.pos)? as usize;
        if len > RRBIN_MAX_COLLECTION {
            return Err(RrBinError("collection too large".to_owned()));
        }
        Ok(len)
    }
}

struct RrBinSeqAccess<'a, 'de> {
    de: &'a mut RrBinDeserializer<'de>,
    remaining: usize,
}

impl<'de> serde::de::SeqAccess<'de> for RrBinSeqAccess<'_, 'de> {
    type Error = RrBinError;

    fn next_element_seed<T: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, RrBinError> {
        if self.remaining == 0 {
            return Ok(None);
        }
        self.remaining -= 1;
        seed.deserialize(&mut *self.de).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.remaining.min(4096))
    }
}

struct RrBinMapAccess<'a, 'de> {
    de: &'a mut RrBinDeserializer<'de>,
    remaining: usize,
}

impl<'de> serde::de::MapAccess<'de> for RrBinMapAccess<'_, 'de> {
    type Error = RrBinError;

    fn next_key_seed<K: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, RrBinError> {
        if self.remaining == 0 {
            return Ok(None);
        }
        self.remaining -= 1;
        seed.deserialize(&mut *self.de).map(Some)
    }

    fn next_value_seed<V: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, RrBinError> {
        seed.deserialize(&mut *self.de)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.remaining.min(4096))
    }
}

struct RrBinEnumAccess<'a, 'de> {
    de: &'a mut RrBinDeserializer<'de>,
}

impl<'de> serde::de::EnumAccess<'de> for RrBinEnumAccess<'_, 'de> {
    type Error = RrBinError;
    type Variant = Self;

    fn variant_seed<V: serde::de::DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), RrBinError> {
        let idx = u32::try_from(read_var_u64(self.de.buf, &mut self.de.pos)?)
            .map_err(|_| RrBinError("variant index overflow".to_owned()))?;
        let val = seed.deserialize(serde::de::IntoDeserializer::<RrBinError>::into_deserializer(
            idx,
        ))?;
        Ok((val, self))
    }
}

impl<'de> serde::de::VariantAccess<'de> for RrBinEnumAccess<'_, 'de> {
    type Error = RrBinError;

    fn unit_variant(self) -> Result<(), RrBinError> {
        Ok(())
    }

    fn newtype_variant_seed<T: serde::de::DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> Result<T::Value, RrBinError> {
        seed.deserialize(self.de)
    }

    fn tuple_variant<V: serde::de::Visitor<'de>>(
        self,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        serde::Deserializer::deserialize_tuple(self.de, len, visitor)
    }

    fn struct_variant<V: serde::de::Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        serde::Deserializer::deserialize_tuple(self.de, fields.len(), visitor)
    }
}

impl<'de> serde::Deserializer<'de> for &mut RrBinDeserializer<'de> {
    type Error = RrBinError;

    fn is_human_readable(&self) -> bool {
        false
    }

    fn deserialize_any<V: serde::de::Visitor<'de>>(self, _visitor: V) -> Result<V::Value, RrBinError> {
        Err(RrBinError("deserialize_any unsupported".to_owned()))
    }

    fn deserialize_bool<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        match self.read_u8()? {
            0 => visitor.visit_bool(false),
            1 => visitor.visit_bool(true),
            _ => Err(RrBinError("invalid bool".to_owned())),
        }
    }

    fn deserialize_i8<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        visitor.visit_i8(self.read_u8()? as i8)
    }

    fn deserialize_i16<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let v = unzigzag_i64(read_var_u64(self.buf, &mut self.pos)?);
        let n = i16::try_from(v).map_err(|_| RrBinError("i16 overflow".to_owned()))?;
        visitor.visit_i16(n)
    }

    fn deserialize_i32<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let v = unzigzag_i64(read_var_u64(self.buf, &mut self.pos)?);
        let n = i32::try_from(v).map_err(|_| RrBinError("i32 overflow".to_owned()))?;
        visitor.visit_i32(n)
    }

    fn deserialize_i64<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        visitor.visit_i64(unzigzag_i64(read_var_u64(self.buf, &mut self.pos)?))
    }

    fn deserialize_i128<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let bytes: [u8; 16] = self
            .read_exact(16)?
            .try_into()
            .map_err(|_| RrBinError("i128 eof".to_owned()))?;
        visitor.visit_i128(i128::from_le_bytes(bytes))
    }

    fn deserialize_u8<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        visitor.visit_u8(self.read_u8()?)
    }

    fn deserialize_u16<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let v = read_var_u64(self.buf, &mut self.pos)?;
        let n = u16::try_from(v).map_err(|_| RrBinError("u16 overflow".to_owned()))?;
        visitor.visit_u16(n)
    }

    fn deserialize_u32<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let v = read_var_u64(self.buf, &mut self.pos)?;
        let n = u32::try_from(v).map_err(|_| RrBinError("u32 overflow".to_owned()))?;
        visitor.visit_u32(n)
    }

    fn deserialize_u64<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        visitor.visit_u64(read_var_u64(self.buf, &mut self.pos)?)
    }

    fn deserialize_u128<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let bytes: [u8; 16] = self
            .read_exact(16)?
            .try_into()
            .map_err(|_| RrBinError("u128 eof".to_owned()))?;
        visitor.visit_u128(u128::from_be_bytes(bytes))
    }

    fn deserialize_f32<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let bytes: [u8; 4] = self
            .read_exact(4)?
            .try_into()
            .map_err(|_| RrBinError("f32 eof".to_owned()))?;
        visitor.visit_f32(f32::from_bits(u32::from_le_bytes(bytes)))
    }

    fn deserialize_f64<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let bytes: [u8; 8] = self
            .read_exact(8)?
            .try_into()
            .map_err(|_| RrBinError("f64 eof".to_owned()))?;
        visitor.visit_f64(f64::from_bits(u64::from_le_bytes(bytes)))
    }

    fn deserialize_char<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let code = u32::try_from(read_var_u64(self.buf, &mut self.pos)?)
            .map_err(|_| RrBinError("char overflow".to_owned()))?;
        let ch = char::from_u32(code).ok_or_else(|| RrBinError("invalid char".to_owned()))?;
        visitor.visit_char(ch)
    }

    fn deserialize_str<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let len = self.read_len()?;
        let bytes = self.read_exact(len)?;
        let s = std::str::from_utf8(bytes).map_err(|_| RrBinError("invalid utf8".to_owned()))?;
        visitor.visit_borrowed_str(s)
    }

    fn deserialize_string<V: serde::de::Visitor<'de>>(
        self,
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        self.deserialize_str(visitor)
    }

    fn deserialize_bytes<V: serde::de::Visitor<'de>>(
        self,
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        let len = self.read_len()?;
        let bytes = self.read_exact(len)?;
        visitor.visit_borrowed_bytes(bytes)
    }

    fn deserialize_byte_buf<V: serde::de::Visitor<'de>>(
        self,
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_option<V: serde::de::Visitor<'de>>(
        self,
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        match self.read_u8()? {
            0 => visitor.visit_none(),
            1 => visitor.visit_some(self),
            _ => Err(RrBinError("invalid option tag".to_owned())),
        }
    }

    fn deserialize_unit<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: serde::de::Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        visitor.visit_unit()
    }

    fn deserialize_newtype_struct<V: serde::de::Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let len = self.read_len()?;
        visitor.visit_seq(RrBinSeqAccess {
            de: self,
            remaining: len,
        })
    }

    fn deserialize_tuple<V: serde::de::Visitor<'de>>(
        self,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        visitor.visit_seq(RrBinSeqAccess {
            de: self,
            remaining: len,
        })
    }

    fn deserialize_tuple_struct<V: serde::de::Visitor<'de>>(
        self,
        _name: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        self.deserialize_tuple(len, visitor)
    }

    fn deserialize_map<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, RrBinError> {
        let len = self.read_len()?;
        visitor.visit_map(RrBinMapAccess {
            de: self,
            remaining: len,
        })
    }

    fn deserialize_struct<V: serde::de::Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        self.deserialize_tuple(fields.len(), visitor)
    }

    fn deserialize_enum<V: serde::de::Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, RrBinError> {
        visitor.visit_enum(RrBinEnumAccess { de: self })
    }

    fn deserialize_identifier<V: serde::de::Visitor<'de>>(
        self,
        _visitor: V,
    ) -> Result<V::Value, RrBinError> {
        Err(RrBinError("deserialize_identifier unsupported".to_owned()))
    }

    fn deserialize_ignored_any<V: serde::de::Visitor<'de>>(
        self,
        _visitor: V,
    ) -> Result<V::Value, RrBinError> {
        Err(RrBinError("deserialize_ignored_any unsupported".to_owned()))
    }
}

pub fn rrbin_encode<T: serde::Serialize>(val: &T) -> Result<Vec<u8>, RrBinError> {
    let mut ser = RrBinSerializer::new();
    val.serialize(&mut ser)?;
    Ok(ser.out)
}

pub fn rrbin_decode<'a, T: serde::Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, RrBinError> {
    let mut de = RrBinDeserializer { buf: bytes, pos: 0 };
    let val = T::deserialize(&mut de)?;
    if de.pos != bytes.len() {
        return Err(RrBinError("trailing bytes".to_owned()));
    }
    Ok(val)
}

#[derive(Clone, Copy, Debug)]
pub struct RrsnHeader {
    pub levels_codec: u16,
    pub game_time: i64,
    pub saved_at_unix: u64,
    pub guests_count: u32,
    pub core_len: u32,
    pub core_crc32: u32,
    pub levels_raw_len: u32,
    pub levels_stored_len: u32,
    pub levels_crc32: u32,
}

fn parse_rrsn_header(hdr: &[u8; RRSN_HEADER_LEN]) -> Option<RrsnHeader> {
    if hdr[0..4] != RRSN_MAGIC {
        return None;
    }
    let version = u16::from_le_bytes([hdr[4], hdr[5]]);
    if version != RRSN_VERSION {
        return None;
    }
    Some(RrsnHeader {
        levels_codec: u16::from_le_bytes([hdr[6], hdr[7]]),
        game_time: i64::from_le_bytes(hdr[8..16].try_into().ok()?),
        saved_at_unix: u64::from_le_bytes(hdr[16..24].try_into().ok()?),
        guests_count: u32::from_le_bytes(hdr[24..28].try_into().ok()?),
        core_len: u32::from_le_bytes(hdr[28..32].try_into().ok()?),
        core_crc32: u32::from_le_bytes(hdr[32..36].try_into().ok()?),
        levels_raw_len: u32::from_le_bytes(hdr[36..40].try_into().ok()?),
        levels_stored_len: u32::from_le_bytes(hdr[40..44].try_into().ok()?),
        levels_crc32: u32::from_le_bytes(hdr[44..48].try_into().ok()?),
    })
}

fn decompress_rrbin(codec: u16, stored: &[u8], raw_len: usize) -> Option<Vec<u8>> {
    if raw_len > RRBIN_MAX_BLOB {
        return None;
    }
    let limit = raw_len.saturating_add(64).min(RRBIN_MAX_BLOB);
    match codec {
        0 => Some(stored.to_vec()),
        1 => Compression::Lz4.decode(stored, limit).ok(),
        2 => Compression::Zlib.decode(stored, limit).ok(),
        _ => None,
    }
}

fn compress_rrbin(raw: &[u8]) -> (u16, Vec<u8>) {
    if let Ok(encoded) = Compression::Lz4.encode(raw)
        && encoded.len() < raw.len()
    {
        return (1, encoded);
    }
    (0, raw.to_vec())
}

pub fn write_rrsn_file<C: serde::Serialize, L: serde::Serialize>(
    path: &Path,
    game_time: i64,
    saved_at_unix: u64,
    guests_count: u32,
    core: &C,
    levels: &L,
) -> std::io::Result<()> {
    let core_bytes = rrbin_encode(core).map_err(|e| std::io::Error::other(e.0))?;
    let levels_raw = rrbin_encode(levels).map_err(|e| std::io::Error::other(e.0))?;
    let (levels_codec, levels_stored) = compress_rrbin(&levels_raw);

    let core_len = u32::try_from(core_bytes.len()).map_err(|_| std::io::Error::other("core too big"))?;
    let levels_raw_len =
        u32::try_from(levels_raw.len()).map_err(|_| std::io::Error::other("levels too big"))?;
    let levels_stored_len =
        u32::try_from(levels_stored.len()).map_err(|_| std::io::Error::other("levels stored too big"))?;
    let core_crc32 = rrtl_crc32(&core_bytes);
    let levels_crc32 = rrtl_crc32(&levels_stored);

    let mut hdr = [0u8; RRSN_HEADER_LEN];
    hdr[0..4].copy_from_slice(&RRSN_MAGIC);
    hdr[4..6].copy_from_slice(&RRSN_VERSION.to_le_bytes());
    hdr[6..8].copy_from_slice(&levels_codec.to_le_bytes());
    hdr[8..16].copy_from_slice(&game_time.to_le_bytes());
    hdr[16..24].copy_from_slice(&saved_at_unix.to_le_bytes());
    hdr[24..28].copy_from_slice(&guests_count.to_le_bytes());
    hdr[28..32].copy_from_slice(&core_len.to_le_bytes());
    hdr[32..36].copy_from_slice(&core_crc32.to_le_bytes());
    hdr[36..40].copy_from_slice(&levels_raw_len.to_le_bytes());
    hdr[40..44].copy_from_slice(&levels_stored_len.to_le_bytes());
    hdr[44..48].copy_from_slice(&levels_crc32.to_le_bytes());

    let mut f = File::create(path)?;
    f.write_all(&hdr)?;
    f.write_all(&core_bytes)?;
    f.write_all(&levels_stored)?;
    f.sync_all()?;
    Ok(())
}

pub fn read_rrsn_header(path: &Path) -> Option<RrsnHeader> {
    let mut f = File::open(path).ok()?;
    let mut hdr = [0u8; RRSN_HEADER_LEN];
    f.read_exact(&mut hdr).ok()?;
    parse_rrsn_header(&hdr)
}

pub fn read_rrsn_core<T: for<'a> serde::Deserialize<'a>>(path: &Path) -> Option<T> {
    let mut f = File::open(path).ok()?;
    let mut hdr_buf = [0u8; RRSN_HEADER_LEN];
    f.read_exact(&mut hdr_buf).ok()?;
    let hdr = parse_rrsn_header(&hdr_buf)?;
    let len = hdr.core_len as usize;
    if len > RRBIN_MAX_BLOB {
        return None;
    }
    let mut core = vec![0u8; len];
    f.read_exact(&mut core).ok()?;
    if rrtl_crc32(&core) != hdr.core_crc32 {
        return None;
    }
    rrbin_decode(&core).ok()
}

pub fn read_rrsn_levels<T: for<'a> serde::Deserialize<'a>>(path: &Path) -> Option<T> {
    let mut f = File::open(path).ok()?;
    let mut hdr_buf = [0u8; RRSN_HEADER_LEN];
    f.read_exact(&mut hdr_buf).ok()?;
    let hdr = parse_rrsn_header(&hdr_buf)?;
    let stored_len = hdr.levels_stored_len as usize;
    if stored_len > RRBIN_MAX_BLOB {
        return None;
    }
    let offset = (RRSN_HEADER_LEN as u64).checked_add(u64::from(hdr.core_len))?;
    f.seek(SeekFrom::Start(offset)).ok()?;
    let mut stored = vec![0u8; stored_len];
    f.read_exact(&mut stored).ok()?;
    if rrtl_crc32(&stored) != hdr.levels_crc32 {
        return None;
    }
    let raw = decompress_rrbin(hdr.levels_codec, &stored, hdr.levels_raw_len as usize)?;
    rrbin_decode(&raw).ok()
}

pub fn write_rrui_file<T: serde::Serialize>(path: &Path, val: &T) -> std::io::Result<()> {
    let raw = rrbin_encode(val).map_err(|e| std::io::Error::other(e.0))?;
    let (codec, stored) = compress_rrbin(&raw);
    let raw_len = u32::try_from(raw.len()).map_err(|_| std::io::Error::other("ui too big"))?;
    let stored_len =
        u32::try_from(stored.len()).map_err(|_| std::io::Error::other("ui stored too big"))?;
    let crc = rrtl_crc32(&stored);

    let mut hdr = [0u8; RRUI_HEADER_LEN];
    hdr[0..4].copy_from_slice(&RRUI_MAGIC);
    hdr[4..6].copy_from_slice(&RRUI_VERSION.to_le_bytes());
    hdr[6..8].copy_from_slice(&codec.to_le_bytes());
    hdr[8..12].copy_from_slice(&raw_len.to_le_bytes());
    hdr[12..16].copy_from_slice(&stored_len.to_le_bytes());
    hdr[16..20].copy_from_slice(&crc.to_le_bytes());

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("rrsn.tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(&hdr)?;
    f.write_all(&stored)?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn read_rrui_file<T: for<'a> serde::Deserialize<'a>>(path: &Path) -> Option<T> {
    let mut f = File::open(path).ok()?;
    let mut hdr = [0u8; RRUI_HEADER_LEN];
    f.read_exact(&mut hdr).ok()?;
    if hdr[0..4] != RRUI_MAGIC {
        return None;
    }
    let version = u16::from_le_bytes([hdr[4], hdr[5]]);
    if version != RRUI_VERSION {
        return None;
    }
    let codec = u16::from_le_bytes([hdr[6], hdr[7]]);
    let raw_len = u32::from_le_bytes(hdr[8..12].try_into().ok()?) as usize;
    let stored_len = u32::from_le_bytes(hdr[12..16].try_into().ok()?) as usize;
    let crc = u32::from_le_bytes(hdr[16..20].try_into().ok()?);
    if stored_len > RRBIN_MAX_BLOB {
        return None;
    }
    let mut stored = vec![0u8; stored_len];
    f.read_exact(&mut stored).ok()?;
    if rrtl_crc32(&stored) != crc {
        return None;
    }
    let raw = decompress_rrbin(codec, &stored, raw_len)?;
    rrbin_decode(&raw).ok()
}

pub mod rrbin_bytes {
    struct Slice<'a>(&'a [u8]);
    impl serde::Serialize for Slice<'_> {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_bytes(self.0)
        }
    }
    struct Vis;
    impl<'de> serde::de::Visitor<'de> for Vis {
        type Value = Vec<u8>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("bytes")
        }
        fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Vec<u8>, E> {
            Ok(v.to_vec())
        }
        fn visit_byte_buf<E: serde::de::Error>(self, v: Vec<u8>) -> Result<Vec<u8>, E> {
            Ok(v)
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
            let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0));
            while let Some(b) = seq.next_element::<u8>()? {
                out.push(b);
            }
            Ok(out)
        }
    }
    pub fn serialize<S: serde::Serializer>(b: &[u8], s: S) -> Result<S::Ok, S::Error> {
        serde::Serialize::serialize(&Slice(b), s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        d.deserialize_byte_buf(Vis)
    }
}

pub mod rrbin_opt_bytes {
    struct Slice<'a>(&'a [u8]);
    impl serde::Serialize for Slice<'_> {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_bytes(self.0)
        }
    }
    struct BytesVis;
    impl<'de> serde::de::Visitor<'de> for BytesVis {
        type Value = Vec<u8>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("bytes")
        }
        fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Vec<u8>, E> {
            Ok(v.to_vec())
        }
        fn visit_byte_buf<E: serde::de::Error>(self, v: Vec<u8>) -> Result<Vec<u8>, E> {
            Ok(v)
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
            let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0));
            while let Some(b) = seq.next_element::<u8>()? {
                out.push(b);
            }
            Ok(out)
        }
    }
    struct OptVis;
    impl<'de> serde::de::Visitor<'de> for OptVis {
        type Value = Option<Vec<u8>>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("opt bytes")
        }
        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_byte_buf(BytesVis).map(Some)
        }
    }
    pub fn serialize<S: serde::Serializer>(opt: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        match opt {
            Some(v) => s.serialize_some(&Slice(v)),
            None => s.serialize_none(),
        }
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        d.deserialize_option(OptVis)
    }
}

pub mod rrbin_vec_opt_bytes {
    use serde::ser::SerializeSeq;
    struct Raw<'a>(&'a [u8]);
    impl serde::Serialize for Raw<'_> {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_bytes(self.0)
        }
    }
    struct OptSlice<'a>(Option<&'a [u8]>);
    impl serde::Serialize for OptSlice<'_> {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            match self.0 {
                Some(v) => s.serialize_some(&Raw(v)),
                None => s.serialize_none(),
            }
        }
    }
    struct BytesVis;
    impl<'de> serde::de::Visitor<'de> for BytesVis {
        type Value = Vec<u8>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("bytes")
        }
        fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Vec<u8>, E> {
            Ok(v.to_vec())
        }
        fn visit_byte_buf<E: serde::de::Error>(self, v: Vec<u8>) -> Result<Vec<u8>, E> {
            Ok(v)
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
            let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0));
            while let Some(b) = seq.next_element::<u8>()? {
                out.push(b);
            }
            Ok(out)
        }
    }
    struct OptVis;
    impl<'de> serde::de::Visitor<'de> for OptVis {
        type Value = Option<Vec<u8>>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("opt bytes")
        }
        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_byte_buf(BytesVis).map(Some)
        }
    }
    struct Item(Option<Vec<u8>>);
    impl<'de> serde::Deserialize<'de> for Item {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            d.deserialize_option(OptVis).map(Item)
        }
    }
    pub fn serialize<S: serde::Serializer>(items: &[Option<Vec<u8>>], s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(items.len()))?;
        for item in items {
            seq.serialize_element(&OptSlice(item.as_deref()))?;
        }
        seq.end()
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Option<Vec<u8>>>, D::Error> {
        struct SeqVis;
        impl<'de> serde::de::Visitor<'de> for SeqVis {
            type Value = Vec<Option<Vec<u8>>>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("vec opt bytes")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                while let Some(Item(v)) = seq.next_element()? {
                    out.push(v);
                }
                Ok(out)
            }
        }
        d.deserialize_seq(SeqVis)
    }
}