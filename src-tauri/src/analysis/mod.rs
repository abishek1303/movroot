use crate::{
    device::{DeviceError, DeviceState, analysis::ImageMode},
    inference::{Failure, State, credentials, file, transport},
    persistence::{
        Store,
        runs::{Candidate, Reservation, Run, RunEnd, RunFile},
    },
};
use std::{future::Future, sync::LazyLock};
use uuid::Uuid;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Policy {
    pub reserve: i64,
    pub pdf_reserve: i64,
    pub default_budget: i64,
    pub budgets: Vec<i64>,
}

pub(crate) static POLICY: LazyLock<Policy> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../fixtures/file-analysis-policy.json"))
        .expect("bundled file-analysis policy")
});

pub(crate) async fn bind_run(
    device: &DeviceState,
    store: &Store,
    plan: Uuid,
    session: Uuid,
    budget: i64,
) -> Result<(), DeviceError> {
    let inputs = device.ledger_inputs(plan, session)?;
    let mut files = Vec::with_capacity(inputs.files.len());
    let mut listing = Vec::with_capacity(inputs.files.len());
    for (id, object, stamp, digest, representation) in inputs.files {
        let version = store
            .current_version(inputs.workspace.clone(), object, stamp)
            .await
            .map_err(|_| DeviceError::Unavailable)?
            .ok_or(DeviceError::ResourceChanged)?;
        listing.push(id);
        files.push(RunFile {
            version,
            representation,
            digest,
        });
    }
    let ids = store
        .begin_run(Run {
            id: plan,
            workspace: inputs.workspace,
            process: store.process,
            provider: file::PROVIDER,
            model: file::CONFIG.model.clone(),
            schema: file::CONFIG.name.clone(),
            pipeline: file::CONFIG.pipeline_revision,
            budget,
            image_mode: if inputs.image_mode == ImageMode::Original {
                "original"
            } else {
                "prepared"
            },
            files,
        })
        .await
        .map_err(|_| DeviceError::Unavailable)?;
    if !device.bind_ledger(plan, session, listing.into_iter().zip(ids).collect()) {
        store
            .close_run(plan, RunEnd::Interrupted)
            .await
            .map_err(|_| DeviceError::Unavailable)?;
        return Err(DeviceError::Cancelled);
    }
    Ok(())
}

pub(crate) struct Outcome {
    pub reply: transport::Reply,
    pub receipt: Option<Uuid>,
    pub candidate: Option<serde_json::Value>,
}

pub(crate) struct Request {
    pub session_id: Uuid,
    pub request_id: u32,
    pub plan_id: Uuid,
    pub file_id: Uuid,
}

pub(crate) struct Execution<'a> {
    pub device: &'a DeviceState,
    pub inference: &'a State,
    pub store: &'a Store,
    pub request: Request,
    pub resolve_key: fn() -> Result<String, Failure>,
}

pub(crate) async fn execute<F>(
    execution: Execution<'_>,
    dispatched: &mut bool,
    send: impl FnOnce(String, String) -> F,
) -> Result<Outcome, Failure>
where
    F: Future<Output = Result<transport::Reply, Failure>>,
{
    let Execution {
        device,
        inference: state,
        store,
        request,
        resolve_key,
    } = execution;
    let (lease, mut cancelled) = state.begin(request.session_id, request.request_id)?;
    let ledger = device
        .ledger_item(request.plan_id, request.session_id, request.file_id)
        .map_err(device_error)?;
    let item = device
        .claim_analysis(request.plan_id, request.session_id, request.file_id)
        .map_err(device_error)?;
    let revoke = item.cancel.clone();
    let format = item.prepared.format;
    let coverage = serde_json::to_string(&item.prepared.coverage)
        .map_err(|_| Failure::new("persistenceUnavailable"))?;
    let reserve = if item.prepared.format == "pdf" {
        POLICY.pdf_reserve
    } else {
        POLICY.reserve
    };
    let (key, body, claimed) = tauri::async_runtime::spawn_blocking(move || {
        let body = file::request(&item.prepared)?;
        let key = resolve_key()?;
        item.verify().map_err(device_error)?;
        Ok::<_, Failure>((key, body, item))
    })
    .await
    .map_err(|_| Failure::new("transportError"))??;
    let attempt = match store
        .reserve(ledger, reserve, &file::PRICING.checked_on)
        .await
        .map_err(|_| Failure::new("persistenceUnavailable"))?
    {
        Reservation::Reserved(id) => id,
        Reservation::BudgetExceeded => return Err(Failure::new("budgetExceeded")),
        Reservation::Unavailable => return Err(Failure::new("persistenceUnavailable")),
    };
    let verified = tauri::async_runtime::spawn_blocking(move || claimed.verify_identity())
        .await
        .map_err(|_| Failure::new("transportError"))
        .and_then(|result| result.map_err(device_error));
    if let Err(failure) = verified {
        store
            .settle(attempt, false, Some(failure.code), None, None)
            .await
            .map_err(|_| {
                store
                    .write_failed
                    .store(true, std::sync::atomic::Ordering::Release);
                Failure::new("persistenceUnavailable")
            })?;
        return Err(failure);
    }
    let result = tokio::select! {
        biased;
        _ = &mut cancelled => Err(Failure::new("cancelled")),
        _ = revoke.notified() => Err(Failure::new("cancelled")),
        result = async {
            device.admit_analysis(request.plan_id, request.session_id, || lease.dispatch()).map_err(device_error)??;
            *dispatched = true;
            let reply = send(key, body).await;
            if let Err(error) = &reply { state.observe_failure(error); }
            reply
        } => result,
    };
    let failure = result.as_ref().err().map(|failure| failure.code);
    let usage = result
        .as_ref()
        .ok()
        .and_then(|reply| file::decode_usage(&reply.body));
    let candidate = result
        .as_ref()
        .ok()
        .and_then(|reply| file::semantic_candidate(&reply.body))
        .map(|semantic| Candidate {
            format,
            coverage,
            semantic,
        });
    let semantic = candidate.as_ref().map(|value| value.semantic.clone());
    let receipt = store
        .settle(attempt, *dispatched, failure, usage, candidate)
        .await
        .map_err(|_| {
            store
                .write_failed
                .store(true, std::sync::atomic::Ordering::Release);
            Failure::new("persistenceUnavailable")
        })?;
    result.map(|reply| Outcome {
        reply,
        receipt,
        candidate: receipt.and(semantic),
    })
}

pub(crate) fn device_error(error: DeviceError) -> Failure {
    Failure::new(match error {
        DeviceError::Cancelled => "cancelled",
        DeviceError::ScopeInactive => "staleSession",
        DeviceError::ResourceChanged => "resourceChanged",
        _ => "accessDenied",
    })
}

pub(crate) fn resolve_file_key() -> Result<String, Failure> {
    credentials::resolve()?
        .into_key()
        .filter(|key| credentials::valid_key(key))
        .ok_or_else(|| Failure::new("credentialMissing"))
}

#[cfg(all(test, any(target_os = "macos", windows)))]
mod tests {
    use super::*;
    use crate::persistence::results::Lookup;
    use serde_json::json;

    #[test]
    fn native_scoped_fake_transport_stages_provider_output_and_blocks_changed_source() {
        tauri::async_runtime::block_on(async {
            #[cfg(target_os = "macos")]
            let base = std::path::PathBuf::from("/private/tmp");
            #[cfg(windows)]
            let base = std::env::temp_dir();
            let base = base.join(format!("movroot-coordinator-{}", Uuid::new_v4()));
            let folder = base.join("docs");
            std::fs::create_dir_all(&folder).unwrap();
            let path = folder.join("sample.txt");
            std::fs::write(&path, "original bytes").unwrap();
            let storage = Ok(Store::start(&base.join("db")).unwrap());
            let device = DeviceState::default();
            device.page_ready();
            let selection = device
                .finish_picker(device.begin_picker().unwrap(), Some(folder))
                .unwrap();
            let payload = serde_json::to_value(selection).unwrap();
            let scope = payload["scope"]["scopeId"].as_str().unwrap();
            let work = device.start(scope, 1, None).unwrap().unwrap();
            let scan = tauri::async_runtime::spawn_blocking(move || {
                let scan = device.discover_and_reconcile(work, Some(&storage)).unwrap();
                (device, storage, scan)
            })
            .await
            .unwrap();
            let (device, storage, scan) = scan;
            let store = storage.as_ref().unwrap();
            let file_id = Uuid::parse_str(
                serde_json::to_value(scan).unwrap()["files"][0]["fileId"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            let inference = State::default();
            inference.page_ready();
            let session_id = inference.credential(None).unwrap().session_id();
            let manifest = device
                .prepare_analysis(scope, 2, session_id, vec![file_id], ImageMode::Prepared)
                .unwrap();
            device.open_review(manifest.plan_id, session_id).unwrap();
            assert!(
                device
                    .finish_review(manifest.plan_id, session_id, true)
                    .unwrap()
            );
            bind_run(&device, store, manifest.plan_id, session_id, 10_000_000)
                .await
                .unwrap();
            let semantic = json!({
                "presentation": "document", "semanticType": "fixture", "summary": "Synthetic reply",
                "observations": [], "topic": null, "likelyPurpose": null, "tags": [], "entities": [],
                "suggestedStem": null, "sensitivity": [], "uncertainty": []
            });
            let body = json!({
                "model": file::CONFIG.model, "status": "completed",
                "usage": {"input_tokens": 200, "output_tokens": 40},
                "output": [{"type":"message", "role":"assistant", "content":[
                    {"type":"output_text", "text":semantic.to_string()}
                ]}]
            })
            .to_string();
            let fixture_path = path.clone();
            let mut dispatched = false;
            let outcome = execute(
                Execution {
                    device: &device,
                    inference: &inference,
                    store,
                    request: Request {
                        session_id,
                        request_id: 1,
                        plan_id: manifest.plan_id,
                        file_id,
                    },
                    resolve_key: || Ok("synthetic test key".into()),
                },
                &mut dispatched,
                |_, prepared| async move {
                    assert!(prepared.contains("original bytes"));
                    std::fs::write(fixture_path, "modified bytes").unwrap();
                    Ok(transport::Reply {
                        http_status: 200,
                        body,
                    })
                },
            )
            .await
            .unwrap();
            assert!(dispatched);
            assert_eq!(outcome.candidate, Some(semantic));
            let resource = device.catalog_resource(scope, file_id).unwrap();
            let stored = store
                .lookup(Lookup {
                    workspace: resource.workspace.clone(),
                    object: resource.object.clone(),
                    stamp: resource.stamp.clone(),
                    image_representation: "preparedImage",
                    provider: file::PROVIDER,
                    model: &file::CONFIG.model,
                    schema: &file::CONFIG.name,
                    pipeline: file::CONFIG.pipeline_revision,
                    receipt: outcome.receipt,
                })
                .await
                .unwrap()
                .unwrap();
            assert!(!stored.published);
            assert!(matches!(
                resource.digest(),
                Err(DeviceError::ResourceChanged)
            ));
            let priced = store
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT estimated_nanos FROM inference_attempts",
                        [],
                        |row| row.get::<_, i64>(0),
                    )?)
                })
                .await
                .unwrap();
            assert_eq!(priced, 40_000);
            drop(storage);
            let _ = std::fs::remove_dir_all(base);
        });
    }
}
