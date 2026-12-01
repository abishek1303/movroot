use crate::organization::{
    model::{name_key, valid_component},
    plan::{ApprovedFolder, ApprovedOrganizationPlanV1, DirectoryExpectation, FolderKind},
};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlanError {
    ApprovalChanged,
    InvalidPath,
    InvalidGraph,
    TargetCollision,
}

pub(crate) fn decode(
    serialized: &str,
    expected_digest: &[u8],
) -> Result<ApprovedOrganizationPlanV1, PlanError> {
    if serialized.len() > 8 * 1024 * 1024 {
        return Err(PlanError::ApprovalChanged);
    }
    let plan: ApprovedOrganizationPlanV1 =
        serde_json::from_str(serialized).map_err(|_| PlanError::ApprovalChanged)?;
    let (_, digest) = plan.canonical().map_err(|_| PlanError::ApprovalChanged)?;
    if digest != expected_digest {
        return Err(PlanError::ApprovalChanged);
    }
    validate(&plan)?;
    Ok(plan)
}

fn validate(plan: &ApprovedOrganizationPlanV1) -> Result<(), PlanError> {
    if !matches!(plan.version, 1 | 2)
        || plan.validation_schema != 1
        || plan.edit_revision < 0
        || plan.scan_id <= 0
        || plan.operations.len() > 10_000
        || plan.folders.len() > 128
    {
        return Err(PlanError::ApprovalChanged);
    }
    let mut folders = HashMap::with_capacity(plan.folders.len());
    let mut targets = HashSet::new();
    for folder in &plan.folders {
        if !crate::organization::model::destination_folder_name(&folder.segment) {
            return Err(PlanError::InvalidPath);
        }
        match (&folder.kind, &folder.expected_directory) {
            (FolderKind::Create, DirectoryExpectation::Missing) => {}
            (FolderKind::Existing, DirectoryExpectation::Existing { identity })
                if !identity.is_empty() && identity.len() <= 64 => {}
            _ => return Err(PlanError::InvalidGraph),
        }
        if folders.insert(folder.folder_id, folder).is_some() {
            return Err(PlanError::InvalidGraph);
        }
        if !targets.insert((folder.parent_id, name_key(&folder.segment))) {
            return Err(PlanError::TargetCollision);
        }
    }

    let mut used_folders = HashSet::new();
    let mut previous_file = None;
    for operation in &plan.operations {
        if previous_file.is_some_and(|previous| previous >= operation.file_id)
            || !operation.expect_target_missing
            || operation.source_sha256.len() != 64
            || !operation
                .source_sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(PlanError::ApprovalChanged);
        }
        previous_file = Some(operation.file_id);

        let target = &operation.target_name;
        if !valid_component(target) {
            return Err(PlanError::InvalidPath);
        }
        let mut bytes = target.len();
        let mut units = target.encode_utf16().count();
        let mut current = operation.destination_folder_id;
        let mut child: Option<&ApprovedFolder> = None;
        let mut depth = 0;
        let mut created = 0;
        while let Some(id) = current {
            depth += 1;
            let folder = folders.get(&id).copied().ok_or(PlanError::InvalidGraph)?;
            created += usize::from(matches!(folder.kind, FolderKind::Create));
            if depth > if plan.version == 1 { 3 } else { 16 }
                || created > 3
                || child.is_some_and(|child| {
                    matches!(child.kind, FolderKind::Existing)
                        && matches!(folder.kind, FolderKind::Create)
                })
            {
                return Err(PlanError::InvalidGraph);
            }
            used_folders.insert(id);
            bytes += folder.segment.len() + 1;
            units += folder.segment.encode_utf16().count() + 1;
            current = folder.parent_id;
            child = Some(folder);
        }
        if bytes > 240 || units > 240 {
            return Err(PlanError::InvalidPath);
        }
        if !targets.insert((operation.destination_folder_id, name_key(target))) {
            return Err(PlanError::TargetCollision);
        }
    }
    if used_folders.len() != folders.len() {
        return Err(PlanError::InvalidGraph);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;

    fn payload() -> serde_json::Value {
        json!({
            "version": 1, "workspaceId": Uuid::nil(), "scanId": 1, "planId": Uuid::nil(),
            "editRevision": 0, "validationSchema": 1, "validationId": Uuid::nil(),
            "folders": [],
            "operations": [{
                "fileId": Uuid::nil(), "versionId": Uuid::nil(), "sourceSha256": "a".repeat(64),
                "destinationFolderId": null, "targetName": "Example.txt", "expectTargetMissing": true
            }],
        })
    }

    fn decode_fixture(value: &serde_json::Value) -> Result<ApprovedOrganizationPlanV1, PlanError> {
        let typed: ApprovedOrganizationPlanV1 = serde_json::from_value(value.clone()).unwrap();
        let (_, digest) = typed.canonical().unwrap();
        decode(&value.to_string(), &digest)
    }

    #[test]
    fn rejects_mismatched_approval_digest_and_unsafe_names() {
        let mut value = payload();
        assert!(decode_fixture(&value).is_ok());
        assert_eq!(
            decode(&value.to_string(), &[0; 32]).unwrap_err(),
            PlanError::ApprovalChanged
        );
        value["operations"][0]["targetName"] = json!("CON.txt");
        assert_eq!(decode_fixture(&value).unwrap_err(), PlanError::InvalidPath);
    }

    #[test]
    fn version_two_keeps_legacy_depth_and_limits_new_suffixes() {
        let mut value = payload();
        let mut folders = Vec::new();
        let mut parent = None;
        for index in 0..6 {
            let id = Uuid::from_u128(index + 1);
            let existing = index < 4;
            folders.push(json!({"folderId":id,"parentId":parent,"segment":format!("folder{index}"),
              "kind":if existing {"existing"} else {"create"},
              "expectedDirectory":if existing {json!({"kind":"existing","identity":[1]})} else {json!({"kind":"missing"})}}));
            parent = Some(id);
        }
        value["folders"] = json!(folders);
        value["operations"][0]["destinationFolderId"] = json!(parent);
        assert_eq!(decode_fixture(&value).unwrap_err(), PlanError::InvalidGraph);
        value["version"] = json!(2);
        assert!(decode_fixture(&value).is_ok());
        for index in 2..4 {
            value["folders"][index]["kind"] = json!("create");
            value["folders"][index]["expectedDirectory"] = json!({"kind":"missing"});
        }
        assert_eq!(decode_fixture(&value).unwrap_err(), PlanError::InvalidGraph);
    }

    #[test]
    fn admits_exactly_ten_thousand_canonical_operations() {
        let mut value = payload();
        let operations = value["operations"].as_array_mut().unwrap();
        let operation = operations.pop().unwrap();
        for index in 0..10_000u128 {
            let mut item = operation.clone();
            item["fileId"] = json!(Uuid::from_u128(index));
            item["targetName"] = json!(format!("Example-{index}.txt"));
            operations.push(item);
        }
        assert_eq!(decode_fixture(&value).unwrap().operations.len(), 10_000);
        let operations = value["operations"].as_array_mut().unwrap();
        operations.push(operation);
        assert_eq!(
            decode_fixture(&value).unwrap_err(),
            PlanError::ApprovalChanged,
        );
    }

    #[test]
    fn rejects_colliding_siblings_and_folder_cycles() {
        let mut value = payload();
        let mut duplicate = value["operations"][0].clone();
        duplicate["fileId"] = json!(Uuid::from_u128(1));
        duplicate["targetName"] = json!("EXAMPLE.txt");
        value["operations"].as_array_mut().unwrap().push(duplicate);
        assert_eq!(
            decode_fixture(&value).unwrap_err(),
            PlanError::TargetCollision
        );

        let mut value = payload();
        let folder = Uuid::new_v4();
        value["operations"][0]["destinationFolderId"] = json!(folder);
        value["folders"] = json!([{
            "folderId": folder, "parentId": folder, "segment": "Examples",
            "kind": "create", "expectedDirectory": {"kind": "missing"}
        }]);
        assert_eq!(decode_fixture(&value).unwrap_err(), PlanError::InvalidGraph);
    }
}
