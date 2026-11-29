use super::Failure;
use crate::device::analysis::{
    AnalysisCoverage, Content, ORIGINAL_IMAGE_LIMIT, PDF_LIMIT, PreparedFile,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::LazyLock;

pub(crate) const PROVIDER: &str = "meta";
const MAX_REQUEST: usize = 3 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Configuration {
    pub name: String,
    pub pipeline_revision: i64,
    pub model: String,
    reasoning: String,
    max_output_tokens: u32,
    instructions: String,
    schema: Value,
}

pub static CONFIG: LazyLock<Configuration> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../fixtures/file-semantic-v1.json"))
        .expect("bundled semantic configuration")
});

#[derive(Serialize)]
struct Request<'a> {
    model: &'a str,
    instructions: &'a str,
    reasoning: Reasoning<'a>,
    max_output_tokens: u32,
    text: TextFormat<'a>,
    store: bool,
    stream: bool,
    background: bool,
    input: [Message<'a>; 1],
}

#[derive(Serialize)]
struct Message<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    role: &'static str,
    content: Vec<Part<'a>>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Part<'a> {
    InputText { text: &'a str },
    InputImage { image_url: String },
    InputFile { file_data: String },
}

#[derive(Serialize)]
struct Reasoning<'a> {
    effort: &'a str,
}
#[derive(Serialize)]
struct TextFormat<'a> {
    format: Format<'a>,
}
#[derive(Serialize)]
struct Format<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    name: &'a str,
    strict: bool,
    schema: &'a Value,
}

pub fn request(prepared: &PreparedFile) -> Result<String, Failure> {
    let hint = match prepared.coverage {
        AnalysisCoverage::Original { .. } => "Analyze the supplied content.",
        AnalysisCoverage::Text {
            source_bytes,
            covered_bytes,
            ..
        } if source_bytes != covered_bytes => "The following file content is a text excerpt.",
        AnalysisCoverage::Image { resized: true, .. } => {
            "The following file content is a resized image."
        }
        _ => "The following is the prepared file content.",
    };
    let part = match &prepared.content {
        Content::Text(text) if !text.is_empty() && text.len() <= 16 * 1024 => {
            Part::InputText { text }
        }
        Content::Image { mime, bytes }
            if matches!(*mime, "image/png" | "image/jpeg")
                && !bytes.is_empty()
                && bytes.len() <= 2 * 1024 * 1024 =>
        {
            Part::InputImage {
                image_url: format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
            }
        }
        Content::Original(bytes)
            if !bytes.is_empty()
                && bytes.len()
                    <= match prepared.format {
                        "pdf" => PDF_LIMIT,
                        "png" | "jpeg" => ORIGINAL_IMAGE_LIMIT,
                        _ => 0,
                    } =>
        {
            Part::InputFile {
                file_data: STANDARD.encode(bytes),
            }
        }
        _ => return Err(Failure::new("requestLimit")),
    };
    let config = &*CONFIG;
    let request = Request {
        model: &config.model,
        instructions: &config.instructions,
        input: [Message {
            kind: "message",
            role: "user",
            content: vec![Part::InputText { text: hint }, part],
        }],
        reasoning: Reasoning {
            effort: &config.reasoning,
        },
        max_output_tokens: config.max_output_tokens,
        text: TextFormat {
            format: Format {
                kind: "json_schema",
                name: &config.name,
                strict: true,
                schema: &config.schema,
            },
        },
        store: false,
        stream: false,
        background: false,
    };
    let body = serde_json::to_string(&request).map_err(|_| Failure::new("invalidRequest"))?;
    if body.len() > MAX_REQUEST {
        return Err(Failure::new("requestLimit"));
    }
    Ok(body)
}

use crate::persistence::runs::Usage;

#[derive(Deserialize)]
struct Rates {
    input: i64,
    cached: i64,
    output: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pricing {
    pub checked_on: String,
    long_context_above: i64,
    standard: Rates,
    long: Rates,
}

pub(crate) static PRICING: LazyLock<Pricing> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../fixtures/muse-ember-pricing.json"))
        .expect("bundled Ember pricing configuration")
});

pub(crate) fn decode_usage(body: &str) -> Option<Usage> {
    let root: serde_json::Value = serde_json::from_str(body).ok()?;
    if root.get("model")?.as_str()? != CONFIG.model {
        return None;
    }
    let usage = root.get("usage")?;
    let count = |value: &serde_json::Value| {
        value
            .as_i64()
            .filter(|value| (0..=1_048_576).contains(value))
    };
    let input = count(usage.get("input_tokens")?)?;
    let output = count(usage.get("output_tokens")?)?;
    let total = input + output;
    if total > 1_048_576
        || usage
            .get("total_tokens")
            .is_some_and(|value| count(value) != Some(total))
    {
        return None;
    }
    let detail = |group: &str, field: &str| -> Option<Option<i64>> {
        let Some(value) = usage.get(group).filter(|value| !value.is_null()) else {
            return Some(None);
        };
        if !value.is_object() {
            return None;
        }
        match value.get(field).filter(|value| !value.is_null()) {
            Some(value) => count(value).map(Some),
            None => Some(None),
        }
    };
    let cached = detail("input_tokens_details", "cached_tokens")?;
    let reasoning = detail("output_tokens_details", "reasoning_tokens")?;
    if cached.is_some_and(|value| value > input) || reasoning.is_some_and(|value| value > output) {
        return None;
    }
    let rates = if input > PRICING.long_context_above {
        &PRICING.long
    } else {
        &PRICING.standard
    };
    let cached_count = cached.unwrap_or_default();
    Some(Usage {
        input,
        output,
        cached,
        reasoning,
        cost: rates.input * (input - cached_count)
            + rates.cached * cached_count
            + rates.output * output,
        upper_estimate: cached.is_none() && input > 0,
    })
}

pub(crate) fn semantic_candidate(body: &str) -> Option<Value> {
    let response: Value = serde_json::from_str(body).ok()?;
    if response.get("model")?.as_str()? != CONFIG.model
        || response.get("status")?.as_str()? != "completed"
    {
        return None;
    }
    let output = response.get("output")?.as_array()?;
    if output.len() > 64 {
        return None;
    }
    let mut text = String::new();
    for item in output {
        match item.get("type")?.as_str()? {
            "reasoning" => continue,
            "message" => {}
            _ => return None,
        }
        if item.get("role")?.as_str()? != "assistant" {
            return None;
        }
        let phase = item.get("phase").filter(|value| !value.is_null());
        let status = item.get("status");
        if phase.is_some_and(|value| !matches!(value.as_str(), Some("commentary" | "final_answer")))
            || status.is_some_and(|value| {
                !matches!(
                    value.as_str(),
                    Some("completed" | "incomplete" | "in_progress")
                )
            })
        {
            return None;
        }
        let content = item.get("content")?.as_array()?;
        if content.len() > 32 {
            return None;
        }
        let commentary = phase.and_then(Value::as_str) == Some("commentary");
        if !commentary && status.is_some_and(|value| value.as_str() != Some("completed")) {
            return None;
        }
        for part in content {
            if part.get("type")?.as_str()? != "output_text" {
                return None;
            }
            let part = part.get("text")?.as_str()?;
            if !commentary {
                text.push_str(part);
            }
        }
    }
    let value: Value = serde_json::from_str(&text).ok()?;
    validate_semantic(&value)?;
    Some(value)
}

pub(crate) fn validate_semantic(value: &Value) -> Option<()> {
    let object = value.as_object()?;
    let shape = CONFIG.schema.get("properties")?.as_object()?;
    if object.keys().any(|key| !shape.contains_key(key)) {
        return None;
    }
    for (key, schema) in shape {
        if key == "categoryIcon" {
            continue;
        }
        let field = object.get(key)?;
        let prose = |value: &Value| {
            value.as_str().is_some_and(|value| {
                value.encode_utf16().count() <= 2048
                    && value.chars().any(|ch| {
                        !matches!(
                            ch, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' |
                            '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' |
                            '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
                        )
                    })
            })
        };
        let valid = match key.as_str() {
            "presentation" => schema.get("enum")?.as_array()?.contains(field),
            "semanticType" | "summary" => prose(field),
            "topic" | "likelyPurpose" => field.is_null() || prose(field),
            "suggestedStem" => field.is_null() || field.is_string(),
            "sensitivity" => {
                let allowed = schema.get("items")?.get("enum")?.as_array()?;
                field.as_array().is_some_and(|items| {
                    items.len() <= 32 && items.iter().all(|item| allowed.contains(item))
                })
            }
            _ => field
                .as_array()
                .is_some_and(|items| items.len() <= 32 && items.iter().all(prose)),
        };
        if !valid {
            return None;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn provider_candidate_excludes_commentary_and_preserves_legacy_icon_contract() {
        let semantic = json!({
            "presentation": "document", "semanticType": "fixture", "summary": "Example",
            "observations": [], "topic": null, "likelyPurpose": null,
            "tags": [], "entities": [], "suggestedStem": null, "sensitivity": [], "uncertainty": []
        });
        let mut response = json!({
            "model": CONFIG.model, "status": "completed",
            "usage": { "input_tokens": 200, "output_tokens": 40 },
            "output": [
                { "type": "reasoning" },
                { "type": "message", "role": "assistant", "phase": "commentary",
                  "content": [{ "type": "output_text", "text": "ignore" }] },
                { "type": "message", "role": "assistant",
                  "content": [{ "type": "output_text", "text": semantic.to_string() }] }
            ]
        });
        assert_eq!(semantic_candidate(&response.to_string()), Some(semantic));
        assert_eq!(decode_usage(&response.to_string()).unwrap().cost, 40_000);
        response["output"][2]["content"][0]["type"] = json!("refusal");
        assert!(semantic_candidate(&response.to_string()).is_none());
        assert_eq!(decode_usage(&response.to_string()).unwrap().cost, 40_000);
        response["model"] = json!("different-model");
        assert!(decode_usage(&response.to_string()).is_none());
    }
}
