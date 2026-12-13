/// Which RReturn execution paths a rule or interceptor applies to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TimelineMode {
    /// Applies only to checkpoints, slots, autosave, and death rollbacks.
    Checkpoint,
    /// Applies only to time scrubbing (`U`) preview and commit.
    Scrub,
    /// Applies to both regular rollbacks and scrub commits.
    #[default]
    Both,
}

impl TimelineMode {
    pub fn matches(self, is_scrub: bool) -> bool {
        match self {
            Self::Checkpoint => !is_scrub,
            Self::Scrub => is_scrub,
            Self::Both => true,
        }
    }
}

/// Lifetime scope of an API rule, interceptor, or state provider.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Persists across worlds for the lifetime of the game process.
    #[default]
    Process,
    /// Automatically pruned when the current world closes.
    CurrentWorld,
}

/// Matches namespaced identifiers such as `minecraft:chest` or `mymod:mana`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum IdMatcher {
    #[default]
    Any,
    Exact(String),
    Prefix(String),
    Namespace(String),
    OneOf(Vec<String>),
    Not(Box<IdMatcher>),
}

impl IdMatcher {
    /// Parses compact wildcard pattern syntax:
    /// `*` -> `Any`, `ns:*` -> `Namespace("ns")`, `pre*` -> `Prefix("pre")`, otherwise `Exact`.
    pub fn pattern(pat: &str) -> Self {
        let p = pat.trim();
        if p.is_empty() || p == "*" {
            return Self::Any;
        }
        if let Some(ns) = p.strip_suffix(":*") {
            return Self::Namespace(ns.to_owned());
        }
        if let Some(prefix) = p.strip_suffix('*') {
            return Self::Prefix(prefix.to_owned());
        }
        Self::Exact(p.to_owned())
    }

    pub fn matches(&self, candidate: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Exact(target) => candidate == target,
            Self::Prefix(prefix) => candidate.starts_with(prefix.as_str()),
            Self::Namespace(ns) => candidate
                .split_once(':')
                .is_some_and(|(cand_ns, _)| cand_ns == ns),
            Self::OneOf(list) => list.iter().any(|item| item == candidate),
            Self::Not(inner) => !inner.matches(candidate),
        }
    }
}

/// Filters dimensions by exact namespaced ID (e.g. `"minecraft:overworld"`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DimSelector {
    #[default]
    Any,
    Exact(String),
    OneOf(Vec<String>),
}

impl DimSelector {
    pub fn matches(&self, dim_id: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Exact(d) => d == dim_id,
            Self::OneOf(list) => list.iter().any(|d| d == dim_id),
        }
    }
}

/// Composable spatial selector covering dimensions, chunks, boxes, and spheres.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum RegionSelector {
    #[default]
    All,
    Dim(String),
    Chunk {
        dim: Option<String>,
        pos: [i32; 2],
    },
    ChunkRect {
        dim: Option<String>,
        min: [i32; 2],
        max: [i32; 2],
    },
    Box {
        dim: Option<String>,
        min: [i32; 3],
        max: [i32; 3],
    },
    Sphere {
        dim: Option<String>,
        center: [f64; 3],
        radius: f64,
    },
    And(Vec<RegionSelector>),
    Or(Vec<RegionSelector>),
    Not(Box<RegionSelector>),
}

impl RegionSelector {
    pub fn box_region(dim: Option<String>, a: [i32; 3], b: [i32; 3]) -> Self {
        Self::Box {
            dim,
            min: [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])],
            max: [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])],
        }
    }

    pub fn chunk_rect(dim: Option<String>, a: [i32; 2], b: [i32; 2]) -> Self {
        Self::ChunkRect {
            dim,
            min: [a[0].min(b[0]), a[1].min(b[1])],
            max: [a[0].max(b[0]), a[1].max(b[1])],
        }
    }

    pub fn contains_block(&self, dim_id: &str, pos: [i32; 3]) -> bool {
        match self {
            Self::All => true,
            Self::Dim(d) => d == dim_id,
            Self::Chunk { dim, pos: cpos } => {
                dim.as_ref().is_none_or(|d| d == dim_id)
                    && (pos[0] >> 4) == cpos[0]
                    && (pos[2] >> 4) == cpos[1]
            }
            Self::ChunkRect { dim, min, max } => {
                let cx = pos[0] >> 4;
                let cz = pos[2] >> 4;
                dim.as_ref().is_none_or(|d| d == dim_id)
                    && cx >= min[0].min(max[0])
                    && cx <= min[0].max(max[0])
                    && cz >= min[1].min(max[1])
                    && cz <= min[1].max(max[1])
            }
            Self::Box { dim, min, max } => {
                dim.as_ref().is_none_or(|d| d == dim_id)
                    && pos[0] >= min[0].min(max[0])
                    && pos[0] <= min[0].max(max[0])
                    && pos[1] >= min[1].min(max[1])
                    && pos[1] <= min[1].max(max[1])
                    && pos[2] >= min[2].min(max[2])
                    && pos[2] <= min[2].max(max[2])
            }
            Self::Sphere {
                dim,
                center,
                radius,
            } => {
                if dim.as_ref().is_some_and(|d| d != dim_id) || *radius < 0.0 {
                    return false;
                }
                let dx = (pos[0] as f64 + 0.5) - center[0];
                let dy = (pos[1] as f64 + 0.5) - center[1];
                let dz = (pos[2] as f64 + 0.5) - center[2];
                dx * dx + dy * dy + dz * dz <= radius * radius
            }
            Self::And(items) => items.iter().all(|r| r.contains_block(dim_id, pos)),
            Self::Or(items) => items.iter().any(|r| r.contains_block(dim_id, pos)),
            Self::Not(inner) => !inner.contains_block(dim_id, pos),
        }
    }

    pub fn contains_point(&self, dim_id: &str, pos: [f64; 3]) -> bool {
        match self {
            Self::Sphere {
                dim,
                center,
                radius,
            } => {
                if dim.as_ref().is_some_and(|d| d != dim_id) || *radius < 0.0 {
                    return false;
                }
                let dx = pos[0] - center[0];
                let dy = pos[1] - center[1];
                let dz = pos[2] - center[2];
                dx * dx + dy * dy + dz * dz <= radius * radius
            }
            other => other.contains_block(
                dim_id,
                [
                    pos[0].floor() as i32,
                    pos[1].floor() as i32,
                    pos[2].floor() as i32,
                ],
            ),
        }
    }

    /// Conservative check whether chunk `(cx, cz)` could possibly contain any matching block.
    /// Used to keep chunks outside protected regions on the zero-copy CoW fast path.
    pub fn may_intersect_chunk(&self, dim_id: &str, cx: i32, cz: i32) -> bool {
        match self {
            Self::All => true,
            Self::Dim(d) => d == dim_id,
            Self::Chunk { dim, pos } => {
                dim.as_ref().is_none_or(|d| d == dim_id) && pos[0] == cx && pos[1] == cz
            }
            Self::ChunkRect { dim, min, max } => {
                dim.as_ref().is_none_or(|d| d == dim_id)
                    && cx >= min[0].min(max[0])
                    && cx <= min[0].max(max[0])
                    && cz >= min[1].min(max[1])
                    && cz <= min[1].max(max[1])
            }
            Self::Box { dim, min, max } => {
                if dim.as_ref().is_some_and(|d| d != dim_id) {
                    return false;
                }
                let cmin_x = min[0].min(max[0]) >> 4;
                let cmax_x = min[0].max(max[0]) >> 4;
                let cmin_z = min[2].min(max[2]) >> 4;
                let cmax_z = min[2].max(max[2]) >> 4;
                cx >= cmin_x && cx <= cmax_x && cz >= cmin_z && cz <= cmax_z
            }
            Self::Sphere {
                dim,
                center,
                radius,
            } => {
                if dim.as_ref().is_some_and(|d| d != dim_id) || *radius < 0.0 {
                    return false;
                }
                let min_x = (cx * 16) as f64;
                let max_x = min_x + 16.0;
                let min_z = (cz * 16) as f64;
                let max_z = min_z + 16.0;
                let nearest_x = center[0].clamp(min_x, max_x);
                let nearest_z = center[2].clamp(min_z, max_z);
                let dx = center[0] - nearest_x;
                let dz = center[2] - nearest_z;
                dx * dx + dz * dz <= radius * radius
            }
            Self::And(items) => items.iter().all(|r| r.may_intersect_chunk(dim_id, cx, cz)),
            Self::Or(items) => items.iter().any(|r| r.may_intersect_chunk(dim_id, cx, cz)),
            Self::Not(_) => true,
        }
    }
}

/// Entity container family in Horizon's server world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EntityFamily {
    #[default]
    All,
    Mob,
    DroppedItem,
    ExperienceOrb,
    Projectile,
    Boat,
    Minecart,
    PrimedTnt,
    FallingBlock,
    Painting,
    ItemFrame,
    ArmorStand,
    Cushion,
    Crystal,
    Dragon,
    Trident,
    Rocket,
    BreathCloud,
    OminousSpawner,
    Fangs,
    Other,
}

/// Fine-grained selector matching entities by identity, type, location, tags, or attachments.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntitySelector {
    pub dim: DimSelector,
    pub region: Option<RegionSelector>,
    pub uuid: Option<u128>,
    pub uuids: Vec<u128>,
    pub entity_type: IdMatcher,
    pub family: EntityFamily,
    pub scoreboard_tag: Option<String>,
    pub custom_name: Option<String>,
    pub item_id: IdMatcher,
    pub attachment: Option<(IdMatcher, IdMatcher)>,
}

/// Target selector for player rollback policies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlayerSelector {
    #[default]
    All,
    Uuid(u128),
    Uuids(Vec<u128>),
    Name(String),
    AnchorsOnly,
    NonAnchorsOnly,
}

impl PlayerSelector {
    pub fn matches(&self, uuid: u128, name: Option<&str>, is_anchor: bool) -> bool {
        match self {
            Self::All => true,
            Self::Uuid(target) => *target == uuid,
            Self::Uuids(list) => list.contains(&uuid),
            Self::Name(expected) => name.is_some_and(|n| n.eq_ignore_ascii_case(expected)),
            Self::AnchorsOnly => is_anchor,
            Self::NonAnchorsOnly => !is_anchor,
        }
    }
}

/// Holder families carrying Horizon `AttachmentType` storage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AttachmentHolderKind {
    #[default]
    Any,
    Level,
    Chunk,
    BlockEntity,
    Entity,
    Player,
    Guest,
}

/// Selector matching Horizon mod attachments `(namespace, name)` on specific holders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttachmentSelector {
    pub holder_kind: AttachmentHolderKind,
    pub dim: DimSelector,
    pub namespace: IdMatcher,
    pub name: IdMatcher,
    pub block_pos: Option<[i32; 3]>,
    pub chunk: Option<[i32; 2]>,
    pub entity_uuid: Option<u128>,
}
