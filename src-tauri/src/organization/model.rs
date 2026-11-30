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
    serde_json::from_str(include_str!("../../../fixtures/organization-v1.json"))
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
        let spec = &CONFIG.stages[self.key()];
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
            "model": CONFIG.model, "instructions": format!("{} Return at most {stems} non-null stems and at most {} new folders.", spec.instructions, if matches!(self, Self::Direct) { folder_limit } else { available }),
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

pub fn validate_folders(folders: &[Value], aliases: &HashSet<&str>, locked: &[Value]) -> bool {
    if folders.len() + locked.len() > 128 {
        return false;
    }
    let mut ids = HashMap::new();
    let mut keys = HashSet::new();
    for folder in locked {
        let (Some(id), Some(name)) = (folder["id"].as_str(), folder["name"].as_str()) else {
            return false;
        };
        let parent = folder["parent"].as_str();
        ids.insert(id, parent);
        keys.insert((parent, name_key(name)));
    }
    for folder in folders {
        let (Some(id), Some(name), Some(evidence)) = (
            folder["id"].as_str(),
            folder["name"].as_str(),
            folder["evidence"].as_array(),
        ) else {
            return false;
        };
        let parent = folder["parent"].as_str();
        if !valid_component(name)
            || name.len() > 96
            || id
                .strip_prefix('g')
                .and_then(|n| n.parse::<u16>().ok())
                .is_none_or(|n| !(1..=128).contains(&n) || format!("g{n}") != id)
            || ids.insert(id, parent).is_some()
            || !keys.insert((parent, name_key(name)))
            || !(1..=3).contains(&evidence.len())
            || evidence
                .iter()
                .any(|item| item.as_str().is_none_or(|id| !aliases.contains(id)))
            || folder["why"].as_str().unwrap_or_default().len()
                + folder["rule"].as_str().unwrap_or_default().len()
                > 144
        {
            return false;
        }
    }
    ids.values().all(|parent| {
        let mut next = *parent;
        for _ in 0..2 {
            let Some(key) = next else { return true };
            let Some(parent) = ids.get(key) else {
                return false;
            };
            next = *parent;
        }
        next.is_none()
    })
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
            if stem.len() > 80 || stems > 24 {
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
                    Some("place"),
                    Some("project" | "activity" | "record" | "existingFit" | "clearName"),
                ) => {
                    (destination.is_some() || stem.is_some())
                        && destination.is_none_or(|id| destinations.contains(id))
                }
                _ => false,
            }
    }) && seen.len() == aliases.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_ember_envelope_preserves_noncontiguous_references_and_rejects_invalid_choices() {
        let answer = json!({"folders": [], "choices": [
            {"f":"f1","k":"keep","d":null,"n":null,"r":"unrelated"},
            {"f":"f3","k":"review","d":null,"n":null,"r":"lowEvidence"},
            {"f":"f4","k":"place","d":null,"n":"launch","r":"clearName"}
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
        let choice = json!({"f":"f1","k":"place","d":"g1","n":null,"r":"project"});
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
