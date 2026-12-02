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
    pub rate_limit_rejected: bool,
    pub cooldown: Option<u32>,
    pub quota: crate::inference::governor::Quota,
}

pub(super) trait Provider: Send + Sync {
    fn encode(&self, file: &PreparedFile) -> Result<String, Failure>;
    fn send<'a>(
        &'a self,
        key: &'a str,
        body: String,
    ) -> Pin<Box<dyn Future<Output = Outcome> + Send + 'a>>;
}

pub(super) async fn send_bounded(
    provider: &dyn Provider,
    key: &str,
    body: String,
    timeout: std::time::Duration,
) -> Outcome {
    match tokio::time::timeout(timeout, provider.send(key, body)).await {
        Ok(outcome) => outcome,
        Err(_) => classify(Err(Failure::new("timeout"))),
    }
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
            let rate_limit_rejected = status == 429
                && parsed.as_ref().is_some_and(|body| {
                    body.get("error").is_some_and(Value::is_object)
                        && body.get("usage").is_none_or(Value::is_null)
                });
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
                rate_limit_rejected,
                cooldown: reply.cooldown,
                quota: reply.quota,
            }
        }
        Err(failure) => Outcome {
            status: failure.http_status,
            rate_limit_rejected: false,
            cooldown: failure.retry_after_seconds,
            quota: Default::default(),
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
    fn only_a_complete_rate_limit_rejection_without_usage_can_retry() {
        let classify_429 = |body: &str| {
            classify(Ok(transport::Reply {
                http_status: 429,
                body: body.into(),
                cooldown: Some(1),
                quota: Default::default(),
            }))
        };
        assert!(classify_429(r#"{"error":{"code":"rate_limit_exceeded"}}"#).rate_limit_rejected);
        assert!(!classify_429(r#"{"error":{"code":"rate_limit_exceeded"}"#).rate_limit_rejected);
        assert!(
            !classify_429(r#"{"error":{"code":"rate_limit_exceeded"},"usage":{}}"#)
                .rate_limit_rejected
        );
        let unreadable = classify(Err(transport::http_failure(429, Some(7))));
        assert!(!unreadable.rate_limit_rejected);
        assert_eq!(unreadable.status, Some(429));
        assert_eq!(unreadable.cooldown, Some(7));
    }

    #[test]
    fn a_hung_transport_releases_its_waiter_as_a_timeout() {
        struct Hung;
        impl Provider for Hung {
            fn encode(&self, _: &PreparedFile) -> Result<String, Failure> {
                unreachable!()
            }
            fn send<'a>(
                &'a self,
                _: &'a str,
                _: String,
            ) -> Pin<Box<dyn Future<Output = Outcome> + Send + 'a>> {
                Box::pin(std::future::pending())
            }
        }
        let outcome = tauri::async_runtime::block_on(send_bounded(
            &Hung,
            "fixture",
            String::new(),
            std::time::Duration::from_millis(10),
        ));
        assert_eq!(outcome.failure.unwrap().code, "timeout");
        assert!(outcome.usage.is_none());
    }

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
                quota: Default::default(),
            }));
            assert_eq!(reply.failure.unwrap().code, fixture["expected"]);
            assert_eq!(reply.usage.unwrap().cost, 40_000);
            assert!(reply.semantic.is_none());
        }
    }
}
