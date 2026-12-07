use super::rrtl::rrtl_crc32;

pub const RRSN_MAGIC: [u8; 4] = *b"RRSN";
pub const RRUI_MAGIC: [u8; 4] = *b"RRUI";
pub const RRSN_VERSION: u16 = 1;
pub const RRUI_VERSION: u16 = 3;
pub const RRSN_HEADER_LEN: usize = 48;
pub const RRUI_HEADER_LEN: usize = 24;
pub const RRBIN_MAX_COLLECTION: usize = 16_777_216;
pub const RRBIN_MAX_BLOB: usize = 256 * 1024 * 1024;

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
pub fn zigzag_i64(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

#[inline]
pub fn unzigzag_i64(v: u64) -> i64 {
    ((v >> 1) as i64) ^ ((v & 1) as i64).wrapping_neg()
}

#[inline]
pub fn write_var_u64(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(((v as u8) & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline]
pub fn read_var_u64(buf: &[u8], pos: &mut usize) -> Result<u64, RrBinError> {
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

pub struct RrBinSerializer {
    pub out: Vec<u8>,
}

impl RrBinSerializer {
    pub fn new() -> Self {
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

