use crate::inference::file;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

#[derive(Clone, Copy)]
pub enum Stage {
    Direct,
    Evidence,
    Taxonomy,
    Assign,
}

#[derive(Deserialize)]
struct Config {
    model: String,
    stages: HashMap<String, Spec>,
}
#[derive(Deserialize)]
struct Spec {
    name: String,
    effort: String,
    instructions: String,
    schema: Value,
}
static CONFIG: LazyLock<Config> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../fixtures/organization-v2.json"))
        .expect("bundled organization configuration")
});

impl Stage {
    pub fn key(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Evidence => "evidence",
            Self::Taxonomy => "taxonomy",
            Self::Assign => "assign",
        }
    }

    pub fn request(self, input: &Value, count: usize) -> Option<(String, i64)> {
        self.request_attempt(input, count, None)
    }

    pub fn request_attempt(
        self,
        input: &Value,
        count: usize,
        corrective: Option<&str>,
    ) -> Option<(String, i64)> {
        let spec = &CONFIG.stages[self.key()];
        let correction = match corrective {
            Some("outputExhausted") => {
                " The previous reply ran out of output space. Return a compact choice for every file. Use at most eight new folders, short folder descriptions and only essential renames. Leave uncertain files in place for review."
            }
            Some(_) => {
                " The previous reply violated the folder evidence or description limits. Rebuild the proposal with one to three exact files[].ref values and keep rule and why very short for each folder. Omit any folder that cannot satisfy these limits."
            }
            None => "",
        };
        let stems = count.min(24);
        let available = input["folderSlots"].as_u64().unwrap_or(128).min(128) as usize;
        let folder_limit = count.min(32).min(available);
        let tokens = match self {
            Self::Direct => 1792 + 27 * count + 100 * folder_limit + 72 * stems,
            Self::Assign => 1792 + 27 * count + 72 * stems,
            Self::Taxonomy => 12000,
            Self::Evidence => 4096,
        };
        if tokens
            > if matches!(self, Self::Assign) {
                8192
            } else {
                12000
            }
        {
            return None;
        }
        let body = json!({
            "model": CONFIG.model, "instructions": format!("{} Return at most {stems} non-null stems and at most {} new folders.{correction}", spec.instructions, if matches!(self, Self::Direct) { folder_limit } else { available }),
            "input": [{"type":"message","role":"user","content":[{"type":"input_text","text":input.to_string()}]}],
            "reasoning":{"effort":spec.effort},"max_output_tokens":tokens,
            "text":{"format":{"type":"json_schema","name":spec.name,"strict":true,"schema":spec.schema}},
            "store":false,"stream":false,"background":false
        }).to_string();
        if body.len()
            > (if matches!(self, Self::Direct) {
                96
            } else {
                160
            }) * 1024
        {
            return None;
        }
        let reserve = 300 * (body.len() as i64 + 8192) + 1500 * tokens as i64;
        Some((body, reserve))
    }

    pub fn response(self, envelope: &Value) -> Result<Value, &'static str> {
        let text = crate::inference::responses::final_text(envelope, &file::CONFIG.model)?;
        let value = super::json::strict_value(&text).map_err(|_| "invalidJson")?;
        let spec = &CONFIG.stages[self.key()];
        if shape(&value, &spec.schema) {
            Ok(value)
        } else {
            Err("proposalWireShape")
        }
    }
}

fn shape(value: &Value, schema: &Value) -> bool {
    if let Some(values) = schema["enum"].as_array() {
        return values.contains(value);
    }
    if let Some(items) = schema["anyOf"].as_array() {
        return items.iter().any(|item| shape(value, item));
    }
    if let Some(types) = schema["type"].as_array() {
        return types.iter().any(|kind| shape(value, &json!({"type":kind})));
    }
    match schema["type"].as_str() {
        Some("object") => value.as_object().is_some_and(|obj| {
            let properties = schema["properties"]
                .as_object()
                .expect("compiled schema properties");
            obj.len() == properties.len()
                && properties
                    .iter()
                    .all(|(key, child)| obj.get(key).is_some_and(|value| shape(value, child)))
        }),
        Some("array") => value.as_array().is_some_and(|items| {
            items.len() <= 10000 && items.iter().all(|item| shape(item, &schema["items"]))
        }),
        Some("string") => value.as_str().is_some_and(|s| s.len() <= 2048),
        Some("null") => value.is_null(),
        _ => false,
    }
}

pub fn name_key(name: &str) -> String {
    let expanded = name
        .chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect::<String>();
    icu_normalizer::ComposingNormalizer::new_nfc()
        .normalize(&expanded)
        .into_owned()
}

pub fn valid_component(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    !name.is_empty() && name.len() <= 255 && name.trim() == name && !name.ends_with('.') && !reserved
        && !name.chars().any(|c| c.is_control() || matches!(c, '<'|'>'|':'|'"'|'/'|'\\'|'|'|'?'|'*'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

pub fn validate_folders(
    folders: &[Value],
    aliases: &HashSet<&str>,
    locked: &[Value],
) -> Result<(), &'static str> {
    for folder in folders {
        if !has_folder_evidence(folder, aliases) {
            return Err("proposalFolderEvidence");
        }
        if folder_description_len(folder) > 144 {
            return Err("proposalFolderDescription");
        }
    }
    validate_folder_graph(folders, locked)
}

fn has_folder_evidence(folder: &Value, aliases: &HashSet<&str>) -> bool {
    folder["evidence"].as_array().is_some_and(|evidence| {
        (1..=3).contains(&evidence.len())
            && evidence
                .iter()
                .all(|item| item.as_str().is_some_and(|id| aliases.contains(id)))
    })
}

fn folder_description_len(folder: &Value) -> usize {
    folder["why"].as_str().unwrap_or_default().len()
        + folder["rule"].as_str().unwrap_or_default().len()
}

fn validate_folder_graph(folders: &[Value], locked: &[Value]) -> Result<(), &'static str> {
    if folders.len() + locked.len() > 128 {
        return Err("proposalFolderCount");
    }
    let mut ids = HashMap::new();
    let mut keys = HashSet::new();
    for folder in locked {
        let (Some(id), Some(name)) = (folder["id"].as_str(), folder["name"].as_str()) else {
            return Err("proposalFolderShape");
        };
        let parent = folder["parent"].as_str();
        ids.insert(id, parent);
        keys.insert((parent, name_key(name)));
    }
    for folder in folders {
        let (Some(id), Some(name)) = (folder["id"].as_str(), folder["name"].as_str()) else {
            return Err("proposalFolderShape");
        };
        let parent = folder["parent"].as_str();
        if !valid_component(name) || name.len() > 96 {
            return Err("proposalFolderName");
        }
        if id.trim().is_empty() {
            return Err("proposalFolderId");
        }
        if ids.insert(id, parent).is_some() {
            return Err("proposalFolderDuplicateId");
        }
        if !keys.insert((parent, name_key(name))) {
            return Err("proposalFolderDuplicateName");
        }
    }
    // Walk in proposal order so the same response returns the same diagnosis.
    for folder in locked.iter().chain(folders) {
        let id = folder["id"].as_str().ok_or("proposalFolderShape")?;
        let mut next = *ids.get(id).ok_or("proposalFolderShape")?;
        let mut ancestors = HashSet::new();
        let mut new_depth = usize::from(!locked.iter().any(|node| node["id"] == id));
        while let Some(key) = next {
            if !ancestors.insert(key) {
                return Err("proposalFolderCycle");
            }
            new_depth += usize::from(!locked.iter().any(|node| node["id"] == key));
            next = *ids.get(key).ok_or("proposalFolderParent")?;
        }
        if ancestors.len() >= 16 || new_depth > 3 {
            return Err("proposalFolderDepth");
        }
    }
    Ok(())
}

/// Keep actionable choices with verified destinations. Leave files from
/// dropped folders in place for review, including any proposed rename.
pub fn recover_direct(
    mut output: Value,
    aliases: &HashSet<&str>,
    locked: &[Value],
) -> Option<Value> {
    let folders = output["folders"].as_array()?;
    validate_folder_graph(folders, locked).ok()?;
    if folders.len() > aliases.len().min(32) {
        return None;
    }
    let targets = folders
        .iter()
        .chain(locked)
        .filter_map(|folder| folder["id"].as_str())
        .collect();
    if !validate_choices(output["choices"].as_array()?, aliases, &targets) {
        return None;
    }
    let mut dropped = folders
        .iter()
        .filter(|folder| !has_folder_evidence(folder, aliases))
        .filter_map(|folder| folder["id"].as_str().map(str::to_owned))
        .collect::<HashSet<_>>();
    loop {
        let descendants = folders
            .iter()
            .filter(|folder| {
                folder["parent"]
                    .as_str()
                    .is_some_and(|id| dropped.contains(id))
            })
            .filter_map(|folder| folder["id"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let count = dropped.len();
        dropped.extend(descendants);
        if dropped.len() == count {
            break;
        }
    }
    let folders = output["folders"].as_array_mut()?;
    folders.retain(|folder| !folder["id"].as_str().is_some_and(|id| dropped.contains(id)));
    for folder in folders {
        if folder_description_len(folder) > 144 {
            for key in ["why", "rule"] {
                let text = folder[key].as_str()?;
                folder[key] = json!(text[..text.floor_char_boundary(72)].trim_end());
            }
        }
    }
    let choices = output["choices"].as_array_mut()?;
    for choice in choices.iter_mut() {
        if choice["d"].as_str().is_some_and(|id| dropped.contains(id)) {
            *choice = json!({"f":choice["f"],"k":"review","d":null,"n":null,"r":"lowEvidence"});
        }
    }
    choices
        .iter()
        .any(|choice| matches!(choice["k"].as_str(), Some("folder" | "current" | "root")))
        .then_some(output)
}

/// Replace response-local aliases with application-owned IDs after graph and choice validation.
pub fn assign_folder_ids(output: &mut Value, locked: &[Value]) -> Result<(), &'static str> {
    let reserved: HashSet<_> = locked
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect();
    let mut ids = (1..=128)
        .map(|index| format!("g{index}"))
        .filter(|id| !reserved.contains(id.as_str()));
    let folders = output["folders"]
        .as_array_mut()
        .ok_or("proposalFolderShape")?;
    let mut aliases = HashMap::new();
    for folder in folders.iter() {
        let alias = folder["id"].as_str().ok_or("proposalFolderShape")?;
        aliases.insert(alias.to_owned(), ids.next().ok_or("proposalFolderCount")?);
    }
    fn rewrite(reference: &mut Value, aliases: &HashMap<String, String>) {
        if let Some(id) = reference.as_str().and_then(|alias| aliases.get(alias)) {
            *reference = json!(id);
        }
    }
    for folder in folders {
        rewrite(&mut folder["id"], &aliases);
        rewrite(&mut folder["parent"], &aliases);
    }
    if let Some(choices) = output.get_mut("choices").and_then(Value::as_array_mut) {
        for row in choices {
            rewrite(&mut row["d"], &aliases);
        }
    }
    Ok(())
}

pub fn validate_choices(
    choices: &[Value],
    aliases: &HashSet<&str>,
    destinations: &HashSet<&str>,
) -> bool {
    let mut seen = HashSet::new();
    let mut stems = 0;
    choices.iter().all(|item| {
        let Some(id) = item["f"].as_str() else {
            return false;
        };
        let destination = item["d"].as_str();
        let stem = item["n"].as_str();
        if let Some(stem) = stem {
            stems += 1;
            if stem.len() > 80 || stems > 24 || !valid_component(stem) {
                return false;
            }
        }
        aliases.contains(id)
            && seen.insert(id)
            && match (item["k"].as_str(), item["r"].as_str()) {
                (Some("keep"), Some("unrelated" | "existingFit"))
                | (Some("review"), Some("novel" | "overlap" | "lowEvidence")) => {
                    destination.is_none() && stem.is_none()
                }
                (
                    Some("current" | "root" | "folder"),
                    Some("project" | "activity" | "record" | "existingFit" | "clearName"),
                ) => match item["k"].as_str() {
                    Some("current") => destination.is_none() && stem.is_some(),
                    Some("root") => destination.is_none(),
                    Some("folder") => destination.is_some_and(|id| destinations.contains(id)),
                    _ => false,
                },
                _ => false,
            }
    }) && seen.len() == aliases.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_recovery_keeps_grounded_changes_and_leaves_ungrounded_files_in_place() {
        let aliases = HashSet::from(["f1", "f2", "f3"]);
        let mut output = json!({
            "folders": [
                {"id":"good","parent":null,"name":"Reports","evidence":["f1"],"rule":"Reports","why":"é".repeat(80)},
                {"id":"bad","parent":null,"name":"Photos","evidence":["f999"],"rule":"Photos","why":"Group"},
                {"id":"child","parent":"bad","name":"Events","evidence":["f3"],"rule":"Events","why":"Group"}
            ],
            "choices": [
                {"f":"f1","k":"folder","d":"good","n":null,"r":"record"},
                {"f":"f2","k":"folder","d":"bad","n":null,"r":"record"},
                {"f":"f3","k":"folder","d":"child","n":"new-name","r":"record"}
            ]
        });
        assert!(validate_folders(output["folders"].as_array().unwrap(), &aliases, &[]).is_err());
        let recovered = recover_direct(output.clone(), &aliases, &[]).unwrap();
        let folders = recovered["folders"].as_array().unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(validate_folders(folders, &aliases, &[]), Ok(()));
        assert_eq!(recovered["choices"][0], output["choices"][0]);
        for (index, file) in [(1, "f2"), (2, "f3")] {
            assert_eq!(
                recovered["choices"][index],
                json!({"f":file,"k":"review","d":null,"n":null,"r":"lowEvidence"})
            );
        }
        output["choices"][1]["f"] = json!("f999");
        assert!(recover_direct(output, &aliases, &[]).is_none());
    }

    #[test]
    fn taxonomy_rewrites_folder_aliases_without_adding_choices() {
        let mut taxonomy = json!({
            "folders": [
                {"id":"archive","parent":null,"name":"Archive","rule":"Records","why":"Group records","evidence":["f1"]},
                {"id":"paid","parent":"archive","name":"Paid","rule":"Paid records","why":"Group paid records","evidence":["f1"]}
            ]
        });
        assign_folder_ids(&mut taxonomy, &[]).unwrap();
        assert_eq!(taxonomy["folders"][0]["id"], "g1");
        assert_eq!(taxonomy["folders"][1]["parent"], "g1");
        assert!(taxonomy.get("choices").is_none());
    }

    #[test]
    fn rewrites_aliases_and_leaves_locked_references_intact() {
        let locked = [json!({"id":"g1","parent":null,"name":"Existing"})];
        let aliases = HashSet::from(["f1", "f2", "f3"]);
        let mut output = json!({
            "folders": [
                {"id":"receipts-2026","parent":"g1","name":"Receipts","rule":"receipts","why":"project","evidence":["f1"]},
                {"id":"folder_02","parent":"receipts-2026","name":"Paid","rule":"paid receipts","why":"project","evidence":["f2"]}
            ],
            "choices": [
                {"f":"f1","d":"receipts-2026","k":"folder","n":null,"r":"record"},
                {"f":"f2","d":"folder_02","k":"folder","n":null,"r":"record"},
                {"f":"f3","d":"g1","k":"folder","n":null,"r":"existingFit"}
            ]
        });
        assert_eq!(
            validate_folders(output["folders"].as_array().unwrap(), &aliases, &locked),
            Ok(())
        );
        assign_folder_ids(&mut output, &locked).unwrap();
        assert_eq!(output["folders"][0]["id"], "g2");
        assert_eq!(output["folders"][0]["parent"], "g1");
        assert_eq!(output["folders"][1]["id"], "g3");
        assert_eq!(output["folders"][1]["parent"], "g2");
        assert_eq!(output["choices"][0]["d"], "g2");
        assert_eq!(output["choices"][1]["d"], "g3");
        assert_eq!(output["choices"][2]["d"], "g1");
    }

    #[test]
    fn diagnoses_invalid_folder_graphs_without_returning_provider_fields() {
        let aliases = HashSet::from(["f1"]);
        let folder = |id: &str, parent: Option<&str>, name: &str| json!({"id":id,"parent":parent,"name":name,"evidence":["f1"],"why":"file type","rule":"matching files"});
        let root = folder("g1", None, "Documents");
        let child = folder("g2", Some("g1"), "Reports");
        let leaf = folder("g3", Some("g2"), "Annual");
        assert_eq!(
            validate_folders(&[root.clone(), child.clone(), leaf.clone()], &aliases, &[]),
            Ok(())
        );
        assert_eq!(
            validate_folders(
                &[root.clone(), child, leaf, folder("g4", Some("g3"), "2026")],
                &aliases,
                &[]
            ),
            Err("proposalFolderDepth")
        );
        assert_eq!(
            validate_folders(
                &[root.clone(), folder("g2", None, "documents")],
                &aliases,
                &[]
            ),
            Err("proposalFolderDuplicateName")
        );
        assert_eq!(
            validate_folders(&[folder("g1", Some("g2"), "Documents")], &aliases, &[]),
            Err("proposalFolderParent")
        );
        assert_eq!(
            validate_folders(
                &[
                    folder("g1", Some("g2"), "Documents"),
                    folder("g2", Some("g1"), "Reports")
                ],
                &aliases,
                &[]
            ),
            Err("proposalFolderCycle")
        );
        assert_eq!(
            validate_folders(&[root], &HashSet::new(), &[]),
            Err("proposalFolderEvidence")
        );
    }

    #[test]
    fn direct_ember_envelope_preserves_noncontiguous_references_and_rejects_invalid_choices() {
        let answer = json!({"folders": [], "choices": [
            {"f":"f1","k":"keep","d":null,"n":null,"r":"unrelated"},
            {"f":"f3","k":"review","d":null,"n":null,"r":"lowEvidence"},
            {"f":"f4","k":"current","d":null,"n":"launch","r":"clearName"}
        ]});
        let text = answer.to_string();
        let envelope = json!({"model":file::CONFIG.model,"status":"completed",
            "usage":{"input_tokens":193,"output_tokens":180,"output_tokens_details":{"reasoning_tokens":90}},
            "output":[{"type":"reasoning"},
                {"type":"message","phase":"commentary","role":"assistant","content":[{"type":"output_text","text":"Not part of the result"}]},
                {"type":"message","phase":"final_answer","role":"assistant","status":"completed",
                  "content":[{"type":"output_text","text":format!("  {}", &text[..16])},{"type":"output_text","text": &text[16..]}]}]});
        let parsed = Stage::Direct.response(&envelope).unwrap();
        assert_eq!(parsed, answer);
        let aliases = HashSet::from(["f1", "f3", "f4"]);
        let destinations = HashSet::new();
        let choices = parsed["choices"].as_array().unwrap();
        assert!(validate_choices(choices, &aliases, &destinations));
        for (index, key, value) in [
            (1, "f", json!("f2")),
            (1, "f", json!("f1")),
            (0, "d", json!("g1")),
            (2, "d", json!("g1")),
            (2, "r", json!("unrelated")),
            (2, "n", json!("x".repeat(81))),
        ] {
            let mut changed = choices.clone();
            changed[index][key] = value;
            assert!(!validate_choices(&changed, &aliases, &destinations));
        }
        assert!(!validate_choices(&choices[..2], &aliases, &destinations));
        let mut invalid = envelope.clone();
        invalid["output"][2]["content"] =
            json!([{"type":"output_text","text":"{\"folders\":[],\"choices\":[],\"extra\":null}"}]);
        assert_eq!(Stage::Direct.response(&invalid), Err("proposalWireShape"));
        invalid["status"] = json!("incomplete");
        invalid["incomplete_details"] = json!({"reason":"max_output_tokens"});
        assert_eq!(Stage::Direct.response(&invalid), Err("outputExhausted"));
    }

    #[test]
    fn rejects_unknown_folders_and_incomplete_dispositions() {
        let aliases = HashSet::from(["f1", "f2"]);
        let destinations = HashSet::from(["g1"]);
        let choice = json!({"f":"f1","k":"folder","d":"g1","n":null,"r":"project"});
        assert!(!validate_choices(
            &[choice.clone()],
            &aliases,
            &destinations
        ));
        assert!(!validate_choices(
            &[choice.clone(), choice.clone()],
            &aliases,
            &destinations
        ));
        assert!(validate_choices(
            &[
                choice,
                json!({"f":"f2","k":"review","d":null,"n":null,"r":"novel"})
            ],
            &aliases,
            &destinations
        ));
    }

    #[test]
    fn names_compare_across_unicode_forms_and_reject_reserved_components() {
        assert_eq!(name_key("Cafe\u{0301}"), name_key("CAFÉ"));
        assert_eq!(name_key("Straße"), name_key("STRASSE"));
        for name in [
            "../file",
            "NUL.txt",
            "COM¹",
            "file.",
            "stream:payload",
            "absolute/root",
        ] {
            assert!(!valid_component(name), "{name}");
        }
    }
}

pub(crate) fn destination_folder_name(name: &str) -> bool {
    let key = name_key(name);
    valid_component(name)
        && name.len() <= 96
        && !key.starts_with('.')
        && ![".app", ".bundle", ".framework", ".pkg"]
            .iter()
            .any(|suffix| key.ends_with(suffix))
}
