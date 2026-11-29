use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovedOrganizationPlanV1 {
    pub version: u8,
    pub workspace_id: Uuid,
    pub scan_id: i64,
    pub plan_id: Uuid,
    pub edit_revision: i64,
    pub validation_schema: u8,
    pub validation_id: Uuid,
    pub folders: Vec<ApprovedFolder>,
    pub operations: Vec<ApprovedOperation>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovedFolder {
    pub folder_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub segment: String,
    pub kind: FolderKind,
    pub expected_directory: DirectoryExpectation,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderKind {
    Create,
    Existing,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum DirectoryExpectation {
    Missing,
    Existing { identity: Vec<u8> },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovedOperation {
    pub file_id: Uuid,
    pub version_id: Uuid,
    pub source_sha256: String,
    pub destination_folder_id: Option<Uuid>,
    pub target_name: String,
    pub expect_target_missing: bool,
}
