use serde_json::Value;

pub(crate) fn final_text(response: &Value, expected_model: &str) -> Result<String, &'static str> {
    if response["model"].as_str() != Some(expected_model) {
        return Err("invalidResponse");
    }
    match response["status"].as_str() {
        Some("failed") => return Err("providerFailed"),
        Some("cancelled") => return Err("cancelled"),
        Some("incomplete") if response["incomplete_details"]["reason"] == "max_output_tokens" => {
            return Err("outputExhausted");
        }
        Some("incomplete") => return Err("incomplete"),
        Some("completed") => {}
        _ => return Err("invalidResponse"),
    }
    let output = response["output"]
        .as_array()
        .filter(|items| items.len() <= 64)
        .ok_or("invalidResponse")?;
    let mut text = String::new();
    for item in output {
        match item["type"].as_str() {
            Some("reasoning") => continue,
            Some("message") => {}
            _ => return Err("unexpectedOutput"),
        }
        if item["role"] != "assistant" {
            return Err("unexpectedOutput");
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
            return Err("unexpectedOutput");
        }
        let content = item["content"]
            .as_array()
            .filter(|parts| parts.len() <= 32)
            .ok_or("unexpectedOutput")?;
        let commentary = phase.and_then(Value::as_str) == Some("commentary");
        for part in content {
            match part["type"].as_str() {
                Some("refusal") if part["refusal"].is_string() => return Err("refused"),
                Some("output_text") => {
                    let part = part["text"].as_str().ok_or("unexpectedOutput")?;
                    if !commentary {
                        text.push_str(part);
                    }
                }
                _ => return Err("unexpectedOutput"),
            }
        }
        if !commentary && status.is_some_and(|value| value != "completed") {
            return Err("incomplete");
        }
    }
    if text.trim().is_empty() {
        return Err("missingOutput");
    }
    Ok(text)
}
