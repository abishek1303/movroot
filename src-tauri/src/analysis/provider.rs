use crate::device::analysis::PreparedFile;
use crate::inference::{Failure, file, transport};
use crate::persistence::runs::Usage;
use serde_json::Value;
use std::{future::Future, pin::Pin};

pub(super) struct Outcome {
    pub failure: Option<Failure>,
    pub usage: Option<Usage>,
    pub semantic: Option<Value>,
    pub status: Option<u16>,
    pub cooldown: Option<u32>,
}

pub(super) trait Provider: Send + Sync {
    fn encode(&self, file: &PreparedFile) -> Result<String, Failure>;
    fn send<'a>(
        &'a self,
        key: &'a str,
        body: String,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send + 'a>>;
}

pub(super) struct Meta(pub reqwest::Client);

impl Provider for Meta {
    fn encode(&self, prepared: &PreparedFile) -> Result<String, Failure> {
        file::request(prepared)
    }

    fn send<'a>(
        &'a self,
        key: &'a str,
        body: String,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send + 'a>> {
        Box::pin(async move { classify(transport::send_file(&self.0, key, body).await) })
    }
}

fn classify(reply: Result<transport::Reply, Failure>) -> Outcome {
    match reply {
        Ok(reply) => {
            let status = reply.http_status;
            let parsed = serde_json::from_str::<Value>(&reply.body).ok();
            let usage = parsed.as_ref().and_then(file::decode_usage);
            let (semantic, failure) = if status != 200 {
                (None, Some(transport::http_failure(status, reply.cooldown)))
            } else {
                match parsed
                    .as_ref()
                    .ok_or("invalidResponse")
                    .and_then(file::semantic_candidate)
                {
                    Ok(value) => (Some(value), None),
                    Err(code) => (None, Some(Failure::new(code))),
                }
            };
            Outcome {
                failure,
                usage,
                semantic,
                status: Some(status),
                cooldown: reply.cooldown,
            }
        }
        Err(failure) => Outcome {
            status: failure.http_status,
            cooldown: failure.retry_after_seconds,
            failure: Some(failure),
            usage: None,
            semantic: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_usage_for_shared_failure_fixtures() {
        let fixtures: Vec<Value> = serde_json::from_str(include_str!(
            "../../../fixtures/file-analysis-responses.json"
        ))
        .unwrap();
        for mut fixture in fixtures {
            fixture["model"] = Value::String(file::CONFIG.model.clone());
            fixture["usage"] = serde_json::json!({"input_tokens": 200, "output_tokens": 40});
            let reply = classify(Ok(transport::Reply {
                http_status: 200,
                body: fixture.to_string(),
                cooldown: None,
            }));
            assert_eq!(reply.failure.unwrap().code, fixture["expected"]);
            assert_eq!(reply.usage.unwrap().cost, 40_000);
            assert!(reply.semantic.is_none());
        }
    }
}
