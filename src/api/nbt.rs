use std::collections::BTreeMap;

/// Pure-Rust, dependency-free representation of an NBT tag tree for mod API boundaries.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum ApiTag {
    #[default]
    End,
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<u8>),
    String(String),
    List(Vec<ApiTag>),
    Compound(BTreeMap<String, ApiTag>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl ApiTag {
    /// Builds an `ApiTag::Compound` from key-value pairs.
    pub fn compound<K, I>(entries: I) -> Self
    where
        K: Into<String>,
        I: IntoIterator<Item = (K, ApiTag)>,
    {
        let mut map = BTreeMap::new();
        for (k, v) in entries {
            map.insert(k.into(), v);
        }
        Self::Compound(map)
    }

    pub fn is_compound(&self) -> bool {
        matches!(self, Self::Compound(_))
    }

    pub fn as_compound(&self) -> Option<&BTreeMap<String, ApiTag>> {
        match self {
            Self::Compound(m) => Some(m),
            _ => None,
        }
    }

    pub fn as_compound_mut(&mut self) -> Option<&mut BTreeMap<String, ApiTag>> {
        match self {
            Self::Compound(m) => Some(m),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[ApiTag]> {
        match self {
            Self::List(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_list_mut(&mut self) -> Option<&mut Vec<ApiTag>> {
        match self {
            Self::List(v) => Some(v),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&ApiTag> {
        self.as_compound()?.get(key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut ApiTag> {
        self.as_compound_mut()?.get_mut(key)
    }

    pub fn insert(&mut self, key: impl Into<String>, val: ApiTag) -> Option<ApiTag> {
        self.as_compound_mut()?.insert(key.into(), val)
    }

    pub fn remove(&mut self, key: &str) -> Option<ApiTag> {
        self.as_compound_mut()?.remove(key)
    }

    /// Reads a dotted path inside nested compounds (e.g. `"ForgeData.mymod.mana"`).
    pub fn get_dotted(&self, path: &str) -> Option<&ApiTag> {
        let mut cur = self;
        for part in path.split('.').filter(|s| !s.is_empty()) {
            cur = cur.get(part)?;
        }
        Some(cur)
    }

    /// Inserts or replaces a value at a dotted compound path, creating intermediate compounds.
    pub fn set_dotted(&mut self, path: &str, value: ApiTag) -> bool {
        let parts: Vec<&str> = path.split('.').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            *self = value;
            return true;
        }
        let mut cur = self;
        for &part in &parts[..parts.len() - 1] {
            let Some(map) = cur.as_compound_mut() else {
                return false;
            };
            cur = map
                .entry(part.to_owned())
                .or_insert_with(|| ApiTag::Compound(BTreeMap::new()));
            if !cur.is_compound() {
                return false;
            }
        }
        let Some(last_map) = cur.as_compound_mut() else {
            return false;
        };
        last_map.insert(parts[parts.len() - 1].to_owned(), value);
        true
    }

    /// Removes a key at a dotted compound path and returns the removed value if present.
    pub fn remove_dotted(&mut self, path: &str) -> Option<ApiTag> {
        let parts: Vec<&str> = path.split('.').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            return None;
        }
        let mut cur = self;
        for &part in &parts[..parts.len() - 1] {
            cur = cur.get_mut(part)?;
        }
        cur.remove(parts[parts.len() - 1])
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Byte(v) => Some(*v != 0),
            Self::Short(v) => Some(*v != 0),
            Self::Int(v) => Some(*v != 0),
            Self::Long(v) => Some(*v != 0),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Byte(v) => Some(i64::from(*v)),
            Self::Short(v) => Some(i64::from(*v)),
            Self::Int(v) => Some(i64::from(*v)),
            Self::Long(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        self.as_i64().and_then(|v| i32::try_from(v).ok())
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(v) => Some(f64::from(*v)),
            Self::Double(v) => Some(*v),
            _ => self.as_i64().map(|v| v as f64),
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        match self {
            Self::Float(v) => Some(*v),
            Self::Double(v) => Some(*v as f32),
            _ => self.as_i64().map(|v| v as f32),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

impl From<bool> for ApiTag {
    fn from(v: bool) -> Self {
        Self::Byte(i8::from(v))
    }
}
impl From<i8> for ApiTag {
    fn from(v: i8) -> Self {
        Self::Byte(v)
    }
}
impl From<i16> for ApiTag {
    fn from(v: i16) -> Self {
        Self::Short(v)
    }
}
impl From<i32> for ApiTag {
    fn from(v: i32) -> Self {
        Self::Int(v)
    }
}
impl From<i64> for ApiTag {
    fn from(v: i64) -> Self {
        Self::Long(v)
    }
}
impl From<f32> for ApiTag {
    fn from(v: f32) -> Self {
        Self::Float(v)
    }
}
impl From<f64> for ApiTag {
    fn from(v: f64) -> Self {
        Self::Double(v)
    }
}
impl From<&str> for ApiTag {
    fn from(v: &str) -> Self {
        Self::String(v.to_owned())
    }
}
impl From<String> for ApiTag {
    fn from(v: String) -> Self {
        Self::String(v)
    }
}
