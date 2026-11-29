use crate::inference::{Failure, credentials};
use std::sync::LazyLock;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Policy {
    pub reserve: i64,
    pub pdf_reserve: i64,
    pub budgets: Vec<i64>,
}

pub(crate) static POLICY: LazyLock<Policy> = LazyLock::new(|| {
    let policy: Policy =
        serde_json::from_str(include_str!("../../../fixtures/file-analysis-policy.json"))
            .expect("bundled file-analysis policy");
    assert!(policy.reserve > 0 && policy.pdf_reserve >= policy.reserve);
    assert!(!policy.budgets.is_empty() && policy.budgets.iter().all(|budget| *budget > 0));
    policy
});

pub(crate) fn resolve_file_key() -> Result<String, Failure> {
    credentials::resolve()?
        .into_key()
        .filter(|key| credentials::valid_key(key))
        .ok_or_else(|| Failure::new("credentialMissing"))
}

mod policy;
pub(crate) mod progress;
mod provider;
pub(crate) mod run;
