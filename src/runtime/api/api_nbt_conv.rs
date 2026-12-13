use horizon_core::nbt::{Compound, JavaString, Tag};
use rreturn::api as rr_api;
use std::collections::BTreeMap;

pub fn horizon_tag_to_api(tag: &Tag) -> rr_api::ApiTag {
    match tag {
        Tag::End => rr_api::ApiTag::End,
        Tag::Byte(v) => rr_api::ApiTag::Byte(*v),
        Tag::Short(v) => rr_api::ApiTag::Short(*v),
        Tag::Int(v) => rr_api::ApiTag::Int(*v),
        Tag::Long(v) => rr_api::ApiTag::Long(*v),
        Tag::Float(bits) => rr_api::ApiTag::Float(f32::from_bits(*bits)),
        Tag::Double(bits) => rr_api::ApiTag::Double(f64::from_bits(*bits)),
        Tag::ByteArray(v) => rr_api::ApiTag::ByteArray(v.clone()),
        Tag::String(s) => rr_api::ApiTag::String(s.to_string_lossy()),
        Tag::List(items) => rr_api::ApiTag::List(items.iter().map(horizon_tag_to_api).collect()),
        Tag::Compound(map) => rr_api::ApiTag::Compound(horizon_compound_map_to_api(map)),
        Tag::IntArray(v) => rr_api::ApiTag::IntArray(v.clone()),
        Tag::LongArray(v) => rr_api::ApiTag::LongArray(v.clone()),
    }
}

pub fn horizon_compound_map_to_api(map: &Compound) -> BTreeMap<String, rr_api::ApiTag> {
    let mut out = BTreeMap::new();
    for (k, v) in map {
        out.insert(k.to_string_lossy(), horizon_tag_to_api(v));
    }
    out
}

pub fn horizon_compound_to_api(map: &Compound) -> rr_api::ApiTag {
    rr_api::ApiTag::Compound(horizon_compound_map_to_api(map))
}

pub fn api_tag_to_horizon(tag: &rr_api::ApiTag) -> Tag {
    match tag {
        rr_api::ApiTag::End => Tag::End,
        rr_api::ApiTag::Byte(v) => Tag::Byte(*v),
        rr_api::ApiTag::Short(v) => Tag::Short(*v),
        rr_api::ApiTag::Int(v) => Tag::Int(*v),
        rr_api::ApiTag::Long(v) => Tag::Long(*v),
        rr_api::ApiTag::Float(v) => Tag::Float(v.to_bits()),
        rr_api::ApiTag::Double(v) => Tag::Double(v.to_bits()),
        rr_api::ApiTag::ByteArray(v) => Tag::ByteArray(v.clone()),
        rr_api::ApiTag::String(s) => Tag::String(JavaString::from(s.as_str())),
        rr_api::ApiTag::List(items) => Tag::List(items.iter().map(api_tag_to_horizon).collect()),
        rr_api::ApiTag::Compound(map) => {
            let mut out = Compound::new();
            for (k, v) in map {
                out.insert(JavaString::from(k.as_str()), api_tag_to_horizon(v));
            }
            Tag::Compound(out)
        }
        rr_api::ApiTag::IntArray(v) => Tag::IntArray(v.clone()),
        rr_api::ApiTag::LongArray(v) => Tag::LongArray(v.clone()),
    }
}

pub fn api_tag_to_horizon_compound(tag: &rr_api::ApiTag) -> Option<Compound> {
    match api_tag_to_horizon(tag) {
        Tag::Compound(c) => Some(c),
        _ => None,
    }
}

pub fn api_copy_nbt_keys(
    dst: &mut rr_api::ApiTag,
    src: &rr_api::ApiTag,
    keys: &[String],
) {
    for path in keys {
        if let Some(val) = src.get_dotted(path) {
            let _ = dst.set_dotted(path, val.clone());
        } else {
            let _ = dst.remove_dotted(path);
        }
    }
}

pub fn uuid_i32x4_to_u128(parts: [i32; 4]) -> u128 {
    (u128::from(parts[0] as u32) << 96)
        | (u128::from(parts[1] as u32) << 64)
        | (u128::from(parts[2] as u32) << 32)
        | u128::from(parts[3] as u32)
}
