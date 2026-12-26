use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DEFAULT_MAIN_BRANCH: &str = "main";
pub const AUTOSAVE_BRANCH: &str = "autosave";
pub const DEFAULT_AUTOSAVE_MAX_COMMITS: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HeadState {
    Branch { branch: String },
    Detached { commit: String },
    None,
}

impl Default for HeadState {
    fn default() -> Self {
        Self::Branch {
            branch: DEFAULT_MAIN_BRANCH.to_owned(),
        }
    }
}

impl HeadState {
    pub fn branch_name(&self) -> Option<&str> {
        match self {
            Self::Branch { branch } => Some(branch),
            Self::Detached { .. } | Self::None => None,
        }
    }

    pub fn detached_commit(&self) -> Option<&str> {
        match self {
            Self::Detached { commit } => Some(commit),
            Self::Branch { .. } | Self::None => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CommitKind {
    #[default]
    Manual,
    Hotkey,
    Autosave,
    Boss,
    Api,
}

impl CommitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Hotkey => "hotkey",
            Self::Autosave => "autosave",
            Self::Boss => "boss",
            Self::Api => "api",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRecord {
    pub id: String,
    pub parent: Option<String>,
    pub message: String,
    pub kind: CommitKind,
    pub game_time: i64,
    pub day_time: i64,
    pub saved_at_unix: u64,
    pub guests_count: u32,
    pub dim: String,
    #[serde(default)]
    pub blobs: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchRef {
    pub commit: Option<String>,
    pub updated_at_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchInfo {
    pub name: String,
    pub tip_commit: Option<String>,
    pub commit_count: usize,
    pub game_time: i64,
    pub saved_at_unix: u64,
    pub guests_count: u32,
    pub last_message: String,
    pub last_kind: Option<CommitKind>,
    pub is_active: bool,
    pub is_autosave: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitLogEntry {
    pub id: String,
    pub short_id: String,
    pub parent: Option<String>,
    pub message: String,
    pub kind: CommitKind,
    pub game_time: i64,
    pub saved_at_unix: u64,
    pub guests_count: u32,
    pub dim: String,
    pub is_head: bool,
    pub is_autosave: bool,
    pub has_thumb: bool,
    pub branches_here: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GcStats {
    pub alive_commits: usize,
    pub removed_commits: usize,
    pub alive_objects: usize,
    pub removed_objects: usize,
    pub reclaimed_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedRevision {
    Branch { name: String, commit: Option<String> },
    Commit { commit: String },
}
