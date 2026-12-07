use super::rrbin::*;

pub struct RrBinDeserializer<'de> {
    pub buf: &'de [u8],
    pub pos: usize,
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

