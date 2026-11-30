use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Binding {
    pub scope_id: Uuid,
    pub listing_generation: Uuid,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Action {
    Apply { plan_id: Uuid, edit_revision: i64 },
    Undo { apply_run_id: Uuid },
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    pub binding: Binding,
    pub request_id: Uuid,
    pub action: Action,
}

#[derive(Clone, Serialize)]
pub(crate) struct Move {
    pub file: String,
    pub version: String,
    pub object: Vec<u8>,
    pub stamp: Vec<u8>,
    pub digest: [u8; 32],
    pub from: String,
    pub to: String,
    pub inverse: Option<i64>,
    pub from_parents: crate::device::mutation::Parents,
    pub to_parents: crate::device::mutation::Parents,
}

pub(crate) struct Batch {
    pub plan: String,
    pub validation: String,
    pub revision: i64,
    pub approval: Vec<u8>,
    pub apply: Option<String>,
    pub moves: Vec<Move>,
    pub folders: Vec<Folder>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Folder {
    pub id: Uuid,
    pub path: String,
    pub approval_identity: Option<Vec<u8>>,
}
