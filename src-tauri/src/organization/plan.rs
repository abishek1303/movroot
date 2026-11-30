use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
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

impl ApprovedOrganizationPlanV1 {
    /// The V1 digest covers serde_json's value encoding, as published by M4.
    pub(crate) fn canonical(&self) -> serde_json::Result<(serde_json::Value, [u8; 32])> {
        let value = serde_json::to_value(self)?;
        let digest = Sha256::digest(value.to_string()).into();
        Ok((value, digest))
    }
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
