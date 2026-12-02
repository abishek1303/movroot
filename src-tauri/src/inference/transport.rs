use super::Failure;
#[cfg(dev)]
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, StatusCode, header};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;
#[cfg(dev)]
use std::{io::Cursor, sync::LazyLock};

const ENDPOINT: &str = "https://api.meta.ai/v1/responses";
#[cfg(dev)]
const MAX_REQUEST: usize = 128 * 1024;
pub const MAX_RESPONSE: usize = 256 * 1024;
#[cfg(dev)]
const MAX_IMAGE: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);

#[cfg(dev)]
static FIXTURES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../fixtures/inference-diagnostic.json"))
        .expect("bundled diagnostic fixture JSON")
});

pub fn client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .build()
}

#[cfg(dev)]
fn only(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.keys().all(|key| keys.contains(&key.as_str())))
}

#[cfg(dev)]
fn valid_image(url: &str) -> bool {
    let Some((prefix, encoded)) = url.split_once(',') else {
        return false;
    };
    let format = match prefix {
        "data:image/png;base64" => image::ImageFormat::Png,
        "data:image/jpeg;base64" => image::ImageFormat::Jpeg,
        _ => return false,
    };
    if encoded.len() > 4 * MAX_IMAGE.div_ceil(3) {
        return false;
    }
    let Ok(bytes) = STANDARD.decode(encoded) else {
        return false;
    };
    if bytes.len() > MAX_IMAGE || image::guess_format(&bytes).ok() != Some(format) {
        return false;
    }
    image::ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .is_ok_and(|(width, height)| (1..=512).contains(&width) && (1..=512).contains(&height))
}

#[cfg(dev)]
pub fn validate(body: &str) -> Result<String, Failure> {
    if body.len() > MAX_REQUEST {
        return Err(Failure::new("requestLimit"));
    }
    let body: Value = serde_json::from_str(body).map_err(|_| Failure::new("invalidRequest"))?;
    let valid = only(
        &body,
        &[
            "model",
            "instructions",
            "input",
            "reasoning",
            "max_output_tokens",
            "text",
            "store",
            "stream",
            "background",
        ],
    ) && body["model"].as_str() == Some("muse-ember-1.0")
        && body["instructions"] == FIXTURES["instructions"]
        && ["store", "stream", "background"]
            .iter()
            .all(|&key| body[key].as_bool() == Some(false))
        && body["max_output_tokens"]
            .as_u64()
            .is_some_and(|count| (16..=512).contains(&count))
        && only(&body["reasoning"], &["effort"])
        && body["reasoning"]["effort"].as_str() == Some("minimal")
        && only(&body["text"], &["format"]);
    let format = &body["text"]["format"];
    if !valid
        || !only(format, &["type", "name", "strict", "schema"])
        || format["type"].as_str() != Some("json_schema")
        || format["strict"].as_bool() != Some(true)
        || format["name"] != FIXTURES["schemaName"]
        || format["schema"] != FIXTURES["schema"]
    {
        return Err(Failure::new("invalidRequest"));
    }
    let Some([message]) = body["input"].as_array().map(Vec::as_slice) else {
        return Err(Failure::new("invalidRequest"));
    };
    if !only(message, &["type", "role", "content"])
        || message["type"].as_str() != Some("message")
        || message["role"].as_str() != Some("user")
    {
        return Err(Failure::new("invalidRequest"));
    }
    let Some([text, rest @ ..]) = message["content"].as_array().map(Vec::as_slice) else {
        return Err(Failure::new("invalidRequest"));
    };
    if !only(text, &["type", "text"])
        || text["type"].as_str() != Some("input_text")
        || !text["text"]
            .as_str()
            .is_some_and(|text| !text.is_empty() && text.len() <= 4096)
    {
        return Err(Failure::new("invalidRequest"));
    }
    match rest {
        [] if text["text"] == FIXTURES["text"] => {}
        [image]
            if text["text"] == FIXTURES["imagePrompt"]
                && only(image, &["type", "image_url"])
                && image["type"].as_str() == Some("input_image")
                && image["image_url"].as_str().is_some_and(|url| {
                    url.strip_prefix("data:image/png;base64,") == FIXTURES["png"].as_str()
                        && valid_image(url)
                }) => {}
        _ => return Err(Failure::new("invalidRequest")),
    }
    // Send the checked object, so duplicate JSON keys cannot be interpreted differently upstream.
    let canonical = body.to_string();
    if canonical.len() > MAX_REQUEST {
        return Err(Failure::new("requestLimit"));
    }
    Ok(canonical)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    pub(crate) http_status: u16,
    pub(crate) body: String,
    #[serde(skip)]
    pub(crate) cooldown: Option<u32>,
    #[serde(skip)]
    pub(crate) quota: super::governor::Quota,
}

fn network_error(error: reqwest::Error) -> Failure {
    Failure::new(if error.is_timeout() {
        "timeout"
    } else {
        "network"
    })
}

fn retry_after(value: &str, now_seconds: u64) -> Option<u32> {
    let seconds = if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        value.parse::<u32>().unwrap_or(u32::MAX)
    } else {
        let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
        let now = i64::try_from(now_seconds).ok()?;
        u32::try_from(date.timestamp().saturating_sub(now).max(0)).unwrap_or(u32::MAX)
    };
    Some(seconds)
}

#[cfg(dev)]
pub async fn send(client: &Client, key: &str, body: String) -> Result<Reply, Failure> {
    send_inner(client, key, body, false, REQUEST_TIMEOUT).await
}

pub(crate) async fn send_file(client: &Client, key: &str, body: String) -> Result<Reply, Failure> {
    send_inner(client, key, body, true, REQUEST_TIMEOUT).await
}

pub(crate) async fn send_organization(
    client: &Client,
    key: &str,
    body: String,
) -> Result<Reply, Failure> {
    send_inner(client, key, body, true, Duration::from_secs(150)).await
}

pub(crate) fn http_failure(status: u16, hint: Option<u32>) -> Failure {
    let mut failure = Failure::new(match status {
        400 | 413 | 422 => "requestRejected",
        401 => "authentication",
        403 => "accessDenied",
        429 => "rateLimited",
        408 | 504 => "timeout",
        500..=599 => "providerUnavailable",
        _ => "httpFailure",
    });
    failure.http_status = Some(status);
    failure.retry_after_seconds = hint;
    failure
}

pub(crate) async fn validate_key(client: &Client, key: &str) -> Result<(), Failure> {
    let mut token = header::HeaderValue::from_str(&format!("Bearer {key}"))
        .map_err(|_| Failure::new("invalidCredential"))?;
    token.set_sensitive(true);
    let mut response = client
        .get("https://api.meta.ai/v1/models/muse-ember-1.0")
        .header(header::AUTHORIZATION, token)
        .header(header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(network_error)?;
    let status = response.status().as_u16();
    if status != 200 {
        let hint = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| {
                let now = std::time::UNIX_EPOCH.elapsed().ok()?.as_secs();
                retry_after(value, now)
            });
        return Err(if status == 404 {
            Failure::new("accessDenied")
        } else {
            http_failure(status, hint)
        });
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE {
            return Err(Failure::new("responseLimit"));
        }
        body.extend_from_slice(&chunk);
    }
    let model: Value = serde_json::from_slice(&body).map_err(|_| Failure::new("invalidJson"))?;
    if model.get("id").and_then(Value::as_str) != Some("muse-ember-1.0") {
        return Err(Failure::new("accessDenied"));
    }
    Ok(())
}

async fn send_inner(
    client: &Client,
    key: &str,
    body: String,
    include_http_errors: bool,
    timeout: Duration,
) -> Result<Reply, Failure> {
    let mut token = header::HeaderValue::from_str(&format!("Bearer {key}"))
        .map_err(|_| Failure::new("invalidCredential"))?;
    token.set_sensitive(true);
    let mut response = client
        .post(ENDPOINT)
        .timeout(timeout)
        .header(header::AUTHORIZATION, token)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .body(body)
        .send()
        .await
        .map_err(network_error)?;
    let status = response.status();
    let retry = if matches!(status.as_u16(), 429 | 503) {
        response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| {
                let now = std::time::UNIX_EPOCH
                    .elapsed()
                    .unwrap_or_default()
                    .as_secs();
                retry_after(value, now)
            })
    } else {
        None
    };
    let number = |name| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse().ok())
    };
    let quota = super::governor::Quota {
        requests: number("x-ratelimit-limit-requests"),
        tokens: number("x-ratelimit-limit-tokens"),
        remaining_requests: number("x-ratelimit-remaining-requests"),
        remaining_tokens: number("x-ratelimit-remaining-tokens"),
    };
    let cooldown = retry;
    if status != StatusCode::OK && !include_http_errors {
        return Err(http_failure(status.as_u16(), cooldown));
    }
    if response
        .content_length()
        .is_some_and(|count| count > MAX_RESPONSE as u64)
    {
        return Err(if status == StatusCode::OK {
            Failure::new("responseLimit")
        } else {
            http_failure(status.as_u16(), cooldown)
        });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        if status == StatusCode::OK {
            network_error(error)
        } else {
            http_failure(status.as_u16(), cooldown)
        }
    })? {
        if chunk.len() > MAX_RESPONSE - bytes.len() {
            return Err(if status == StatusCode::OK {
                Failure::new("responseLimit")
            } else {
                http_failure(status.as_u16(), cooldown)
            });
        }
        bytes.extend_from_slice(&chunk);
    }
    let body = String::from_utf8(bytes)
        .ok()
        .filter(|body| !body.contains(key))
        .ok_or_else(|| {
            if status == StatusCode::OK {
                Failure::new("invalidResponse")
            } else {
                http_failure(status.as_u16(), cooldown)
            }
        })?;
    Ok(Reply {
        http_status: status.as_u16(),
        body,
        cooldown,
        quota,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_bounded_retry_after_delays_and_dates() {
        assert_eq!(retry_after("120", 0), Some(120));
        assert_eq!(retry_after("3601", 0), Some(3601));
        assert_eq!(retry_after("+10", 0), None);
        assert_eq!(
            retry_after("Sun, 06 Nov 1994 08:49:37 GMT", 784_111_767),
            Some(10)
        );
    }

    #[test]
    fn accepts_stateless_text_but_rejects_egress_options() {
        let mut payload = serde_json::json!({
            "model":"muse-ember-1.0", "instructions":FIXTURES["instructions"], "reasoning":{"effort":"minimal"},
            "stream":false,"store":false,"background":false,"max_output_tokens":512,
            "input":[{"type":"message","role":"user","content":[{"type":"input_text","text":FIXTURES["text"]}]}],
            "text":{"format":{"type":"json_schema","name":FIXTURES["schemaName"],"strict":true,"schema":FIXTURES["schema"]}}
        });
        assert!(validate(&payload.to_string()).is_ok());
        let mut arbitrary = payload.clone();
        arbitrary["input"][0]["content"][0]["text"] = Value::String("arbitrary".to_owned());
        assert!(validate(&arbitrary.to_string()).is_err());

        let mut image = payload.clone();
        image["input"][0]["content"] = serde_json::json!([
            {"type": "input_text", "text": FIXTURES["imagePrompt"]},
            {"type": "input_image", "image_url": format!("data:image/png;base64,{}", FIXTURES["png"].as_str().unwrap())}
        ]);
        assert!(validate(&image.to_string()).is_ok());

        payload["input"][0]["content"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"type":"input_image","image_url":"https://example.invalid"}));
        assert!(validate(&payload.to_string()).is_err());
        assert!(validate(&"a".repeat(MAX_REQUEST + 1)).is_err());
    }
}
