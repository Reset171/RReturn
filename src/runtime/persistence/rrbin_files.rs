use super::rrbin::*;
use super::rrbin_de::*;
use super::rrtl::rrtl_crc32;
use horizon_world::compression::Compression;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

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
    {
        let mut f = File::create(&tmp)?;
        f.write_all(&hdr)?;
        f.write_all(&stored)?;
    }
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
