use super::model::{self, Stage};
use crate::{
    device::{CatalogResource, DeviceState, resources::background_read},
    inference::{State, file, transport},
    persistence::{Store, organization::Member, results::Lookup},
};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use uuid::Uuid;

pub struct Scope {
    pub session: Uuid,
    pub scope: Uuid,
    pub listing: Uuid,
    pub device: DeviceState,
    pub inference: State,
    pub cancelled: Arc<AtomicBool>,
    pub gate: Arc<super::verdict::Gate>,
}
impl Scope {
    pub fn live(&self) -> bool {
        !self.cancelled.load(Ordering::Acquire)
            && self.inference.matches_session(self.session)
            && self
                .device
                .with_listing(self.scope, self.listing, || ())
                .is_ok()
    }
}

pub struct Prepared {
    pub members: Vec<Member>,
    cards: Vec<Value>,
    sources: Vec<(CatalogResource, [u8; 32])>,
    current_parents: HashMap<String, Vec<String>>,
    preview_ids: HashMap<String, Uuid>,
    capture_stems: HashMap<String, String>,
    frozen: Vec<Value>,
    locked: Vec<Value>,
    inherited: Vec<Value>,
}

pub(crate) fn private(text: &str) -> bool {
    let s = text.to_ascii_lowercase();
    s.contains('@')
        || [
            "password",
            "secret key",
            "private key",
            "api key",
            "bearer ",
            "social security",
            "routing number",
            "credit card",
        ]
        .iter()
        .any(|word| s.contains(word))
        || s.split(|c: char| !c.is_ascii_digit()).any(|v| v.len() >= 7)
}

fn clip(text: &str, limit: usize) -> String {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn capture_stem(name: &str, suggested: &Value) -> Option<String> {
    let original = std::path::Path::new(name).file_stem()?.to_str()?;
    let lower = original.to_ascii_lowercase();
    let suffix = lower
        .strip_prefix("screenshot")
        .or_else(|| lower.strip_prefix("screen shot"))?
        .trim_start();
    let automatic = suffix.is_empty()
        || suffix
            .strip_prefix('(')
            .and_then(|number| number.strip_suffix(')'))
            .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        || suffix
            .as_bytes()
            .get(0..5)
            .is_some_and(|date| date[..4].iter().all(u8::is_ascii_digit) && date[4] == b'-');
    let stem = suggested.as_str()?;
    (automatic
        && stem.len() <= 80
        && !stem.starts_with('.')
        && !private(stem)
        && model::valid_component(stem)
        && model::name_key(stem) != model::name_key(original))
    .then(|| stem.to_owned())
}

fn reuse_capture_stems(
    choices: &mut [Value],
    members: &[Member],
    candidates: &HashMap<String, String>,
) {
    let mut used = members
        .iter()
        .filter_map(|member| std::path::Path::new(&member.name).file_stem()?.to_str())
        .chain(choices.iter().filter_map(|choice| choice["n"].as_str()))
        .map(model::name_key)
        .collect::<HashSet<_>>();
    let mut available =
        24usize.saturating_sub(choices.iter().filter(|c| c["n"].is_string()).count());
    for choice in choices {
        if available == 0 {
            break;
        }
        if matches!(choice["k"].as_str(), Some("folder" | "root"))
            && choice["n"].is_null()
            && let Some(stem) = choice["f"].as_str().and_then(|id| candidates.get(id))
            && used.insert(model::name_key(stem))
        {
            choice["n"] = json!(stem);
            available -= 1;
        }
    }
}

fn card(alias: &str, result: &Value, coverage: &Value, format: &str) -> Option<Value> {
    if file::validate_semantic(result).is_none()
        || !result["sensitivity"].as_array().is_some_and(Vec::is_empty)
    {
        return None;
    }
    const FIELDS: [(&str, usize); 6] = [
        ("semanticType", 40),
        ("summary", 135),
        ("topic", 60),
        ("likelyPurpose", 56),
        ("presentation", 16),
        ("uncertainty", 45),
    ];
    let mut out = json!({"ref":alias,"coverage":match coverage["kind"].as_str() {
        Some("text") if coverage["coveredBytes"]==coverage["sourceBytes"] => "fullText",
        Some("text")=>"textExcerpt",
        Some("image") if coverage["resized"]==true=>"scaledFrame",
        Some("image")=>"fullFrame",
        Some("videoFrame")=>"sampledVideoFrame",
        Some("original") if format=="pdf"=>"pdfUncertain",
        Some("original")=>"originalImage",
        _=>return None,
    }});
    let mut clipped = false;
    for (key, bound) in FIELDS {
        if let Some(text) = result[key]
            .as_str()
            .or_else(|| result[key].get(0).and_then(Value::as_str))
        {
            if private(text) {
                return None;
            }
            clipped |= text.len() > bound;
            out[key] = json!(clip(text, bound));
        }
    }
    for key in ["entities", "observations", "tags"] {
        if let Some(text) = result[key].get(0).and_then(Value::as_str) {
            if private(text) {
                return None;
            }
            clipped |= text.len() > 40 || result[key].as_array().is_some_and(|v| v.len() > 1);
            out[key] = json!(clip(text, 40));
        }
    }
    out["clipped"] = json!(clipped);
    while json!(out.to_string()).to_string().len() > 704 {
        let key = [
            "observations",
            "tags",
            "entities",
            "likelyPurpose",
            "summary",
        ]
        .into_iter()
        .find(|key| out.get(key).is_some())?;
        out.as_object_mut()?.remove(key);
        out["clipped"] = json!(true);
    }
    Some(out)
}

pub async fn prepare(
    store: &Store,
    scope: &Scope,
    mut sources: Vec<CatalogResource>,
    original: bool,
    excluded: &HashSet<Uuid>,
) -> Result<Prepared, &'static str> {
    sources.sort_by(|a, b| a.object.cmp(&b.object));
    let mut prepared = Prepared {
        members: Vec::new(),
        cards: Vec::new(),
        sources: Vec::new(),
        current_parents: HashMap::new(),
        preview_ids: HashMap::new(),
        capture_stems: HashMap::new(),
        frozen: Vec::new(),
        locked: Vec::new(),
        inherited: Vec::new(),
    };
    for (ordinal, source) in sources.into_iter().enumerate() {
        if !scope.live() {
            return Err("cancelled");
        }
        let (file_id, version) = store
            .organization_file(
                source.workspace.clone(),
                source.object.clone(),
                source.stamp.clone(),
            )
            .await
            .map_err(|_| "persistenceUnavailable")?
            .ok_or("resourceChanged")?;
        let alias = format!("f{}", ordinal + 1);
        let mut m = Member {
            alias: alias.clone(),
            file: file_id,
            version,
            name: source.name(),
            digest: None,
            projection: None,
            result: None,
            hold: Some("analysisUnavailable"),
            inherited: false,
        };
        if excluded.contains(&source.file_id()) {
            m.hold = Some("userExcluded");
            prepared.members.push(m);
            continue;
        }
        let lookup = Lookup {
            workspace: source.workspace.clone(),
            object: source.object.clone(),
            stamp: source.stamp.clone(),
            image_representation: if original {
                "originalImage"
            } else {
                "preparedImage"
            },
            provider: file::PROVIDER,
            model: &file::CONFIG.model,
            schema: &file::CONFIG.name,
            pipeline: file::CONFIG.pipeline_revision,
            receipt: None,
        };
        if let Some(a) = store
            .lookup(lookup)
            .await
            .map_err(|_| "persistenceUnavailable")?
            .filter(|a| a.published && a.version == m.version)
        {
            if let Some(mut card) = card(&alias, &a.result, &a.coverage, &a.format) {
                if verify(source.clone(), a.digest).await {
                    let parents = source.relative_parents().to_vec();
                    prepared.current_parents.insert(alias.clone(), parents);
                    if let Some(name) = source.exact_name()
                        && let Some(stem) = std::path::Path::new(&name)
                            .file_stem()
                            .and_then(|name| name.to_str())
                        && !private(stem)
                        && !private(&name)
                    {
                        card["nameCue"] = json!(clip(stem, 48));
                        if let Some(stem) = capture_stem(&name, &a.result["suggestedStem"]) {
                            prepared.capture_stems.insert(alias.clone(), stem);
                        }
                    }
                    m.result = Some(a.receipt);
                    m.digest = Some(a.digest);
                    m.projection = Some(Sha256::digest(card.to_string()).into());
                    m.hold = None;
                    prepared.cards.push(card);
                    prepared.preview_ids.insert(alias.clone(), source.file_id());
                    prepared.sources.push((source, a.digest));
                } else {
                    m.hold = Some("resourceChanged");
                }
            } else {
                m.hold = Some("privateOrInvalid");
            }
        }
        prepared.members.push(m);
    }
    if prepared.cards.is_empty() {
        return Err("analysisUnavailable");
    }
    Ok(prepared)
}

pub async fn verify(source: CatalogResource, hash: [u8; 32]) -> bool {
    let Ok(permit) = background_read().await else {
        return false;
    };
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        source.digest().ok() == Some(hash)
    })
    .await
    .unwrap_or(false)
}

fn compact(card: &Value) -> Value {
    let mut compact = json!({"ref":card["ref"],"coverage":card["coverage"]});
    for key in ["parentRef", "nameCue"] {
        if let Some(value) = card.get(key) {
            compact[key] = value.clone();
        }
    }
    for key in [
        "semanticType",
        "topic",
        "summary",
        "entities",
        "uncertainty",
    ] {
        if let Some(value) = card[key].as_str() {
            compact[key] = json!(clip(value, if key == "summary" { 64 } else { 32 }));
            if json!(compact.to_string()).to_string().len() > 256 {
                compact.as_object_mut().expect("card object").remove(key);
            }
        }
    }
    compact
}

pub enum Graph {
    Direct,
    Census(Vec<Value>),
    Shards(Vec<Vec<Value>>),
}
impl Graph {
    pub fn choose(p: &Prepared) -> Self {
        let locked = p.model_locked();
        let slots = 128usize.saturating_sub(p.frozen.len());
        if Stage::Direct
            .request(
                &json!({"files":p.cards,"locked":locked,"folderSlots":slots}),
                p.cards.len(),
            )
            .is_some()
        {
            return Self::Direct;
        }
        let mut compact = p.cards.iter().map(compact).collect::<Vec<_>>();
        if Stage::Taxonomy
            .request(
                &json!({"files":compact,"locked":locked,"folderSlots":slots}),
                compact.len(),
            )
            .is_some()
        {
            return Self::Census(compact);
        }
        let mut counts = HashMap::new();
        for c in &compact {
            if let Some(t) = c["topic"].as_str() {
                *counts.entry(t.to_lowercase()).or_insert(0usize) += 1;
            }
        }
        compact.sort_by_key(|c| {
            let key = c["topic"].as_str().unwrap_or_default().to_lowercase();
            (
                counts
                    .get(&key)
                    .copied()
                    .filter(|n| (2..=64).contains(n))
                    .unwrap_or(usize::MAX),
                key,
            )
        });
        Self::Shards(compact.chunks(400).map(<[Value]>::to_vec).collect())
    }
    fn stages(&self, count: usize) -> Value {
        match self {
            Self::Direct => json!({(Stage::Direct.key()):1}),
            Self::Census(_) => {
                json!({(Stage::Taxonomy.key()):1,(Stage::Assign.key()):count.div_ceil(150)})
            }
            Self::Shards(shards) => {
                json!({(Stage::Evidence.key()):shards.len(),(Stage::Taxonomy.key()):1,(Stage::Assign.key()):count.div_ceil(150)})
            }
        }
    }
    pub fn consent(&self, count: usize) -> (&'static str, i64, usize) {
        match self {
            Self::Direct => ("direct", 50_000_000, 2),
            Self::Census(_) => ("census", 250_000_000, 1 + count.div_ceil(150)),
            Self::Shards(shards) => (
                "sharded",
                1_000_000_000,
                shards.len() + 1 + count.div_ceil(150),
            ),
        }
    }
}

pub(crate) type TransportFuture<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<Output = Result<transport::Reply, crate::inference::Failure>>
            + Send
            + 'a,
    >,
>;
pub trait Provider: Send + Sync {
    fn send<'a>(&'a self, key: &'a str, body: String) -> TransportFuture<'a>;
}
impl Provider for reqwest::Client {
    fn send<'a>(&'a self, key: &'a str, body: String) -> TransportFuture<'a> {
        Box::pin(transport::send_organization(self, key, body))
    }
}

struct Execution<'a> {
    store: &'a Store,
    scope: &'a Scope,
    run: Uuid,
    provider: &'a dyn Provider,
    key: Option<&'a str>,
    parent: Option<Uuid>,
    lane: tokio::sync::Mutex<()>,
    settled: tokio::sync::Notify,
    stopped: AtomicBool,
}
impl Execution<'_> {
    async fn stage(
        &self,
        stage: Stage,
        index: usize,
        input: Value,
        members: &[Value],
        destinations: &[Value],
    ) -> Result<Value, &'static str> {
        let first = self
            .stage_attempt(stage, index, &input, members, destinations, None)
            .await;
        if matches!(stage, Stage::Direct)
            && let Err(
                code @ ("proposalFolderEvidence" | "proposalFolderDescription" | "outputExhausted"),
            ) = first
        {
            return self
                .stage_attempt(stage, index, &input, members, destinations, Some(code))
                .await;
        }
        first
    }

    async fn stage_attempt(
        &self,
        stage: Stage,
        index: usize,
        input: &Value,
        members: &[Value],
        destinations: &[Value],
        corrective: Option<&'static str>,
    ) -> Result<Value, &'static str> {
        let (body, reserve) = stage
            .request_attempt(input, members.len(), corrective)
            .ok_or("requestLimit")?;
        let hash = Sha256::digest(body.as_bytes()).into();
        if corrective.is_none()
            && let Some(parent) = self.parent
        {
            if let Some((receipt, output)) = self
                .store
                .reuse_organization_step(self.run, parent, stage, index as i64, hash)
                .await
                .map_err(|_| "persistenceUnavailable")?
            {
                self.validate(stage, &output, members, destinations)?;
                self.verdict(stage, receipt, output.clone()).await?;
                return Ok(output);
            }
        }
        if !self.scope.live() {
            return Err("cancelled");
        }
        let key = self.key.ok_or("consentRequired")?;
        let units = (body.len() * 2).div_ceil(1024 * 1024) as u32 + 1;
        let payload = tokio::select! {
            result = crate::device::resources::PAYLOAD.acquire_many(units) => result.map_err(|_| "unavailable")?,
            _ = async { while self.scope.live() { tokio::time::sleep(Duration::from_millis(125)).await; } } => return Err("cancelled"),
        };
        let (attempt, lane) = loop {
            let settled = self.settled.notified();
            tokio::pin!(settled);
            settled.as_mut().enable();
            let lane = self.lane.lock().await;
            if !self.scope.live() {
                return Err("cancelled");
            }
            if self.stopped.load(Ordering::Acquire) {
                return Err("admissionStopped");
            }
            let result = self
                .store
                .reserve_organization(self.run, stage, index as i64, reserve, hash, corrective)
                .await;
            let reservation = result.map_err(|_| {
                self.stopped.store(true, Ordering::Release);
                self.settled.notify_waiters();
                "persistenceUnavailable"
            })?;
            match reservation {
                crate::persistence::runs::Reservation::Reserved(attempt) => break (attempt, lane),
                crate::persistence::runs::Reservation::WaitForSettlement => {
                    drop(lane);
                    tokio::select! {_=settled=>{},_=tokio::time::sleep(Duration::from_millis(125))=>{}}
                }
                crate::persistence::runs::Reservation::Unavailable => {
                    return Err(corrective.unwrap_or("persistenceUnavailable"));
                }
                crate::persistence::runs::Reservation::BudgetExceeded => {
                    return Err("budgetExceeded");
                }
            }
        };
        let marked = self
            .store
            .mark_possible_send(attempt)
            .await
            .map_err(|_| "persistenceUnavailable")?;
        if !marked {
            return Err("persistenceUnavailable");
        }
        loop {
            if !self.scope.live() {
                self.store
                    .settle_organization(attempt, false, Some("cancelled"), None, None)
                    .await
                    .map_err(|_| "persistenceUnavailable")?;
                return Err("cancelled");
            }
            let claim =
                self.scope
                    .device
                    .with_listing(self.scope.scope, self.scope.listing, || {
                        self.scope
                            .inference
                            .claim_file_send(self.scope.session, body.len() + 8_192)
                    });
            if matches!(claim, Ok(Ok(()))) {
                break;
            }
            let delay = self.scope.inference.file_send_delay();
            if delay > Duration::from_secs(300) {
                self.store
                    .settle_organization(attempt, false, Some("rateLimited"), None, None)
                    .await
                    .map_err(|_| "persistenceUnavailable")?;
                return Err("rateLimited");
            }
            tokio::time::sleep(delay.clamp(Duration::from_millis(20), Duration::from_millis(250)))
                .await;
        }
        drop(lane);
        let dispatch_started = std::time::Instant::now();
        crate::inference::benchmark_event(
            "organization",
            attempt,
            "start",
            json!({ "run": self.run, "stage": stage.key() }),
        );
        let reply = tokio::select! {
            biased;
            result=self.provider.send(key,body)=>result,
            _=async {while self.scope.live(){tokio::time::sleep(Duration::from_millis(125)).await;}}=>Err(crate::inference::Failure::new("cancelled"))
        };
        drop(payload);
        let (status, hint, usage, output, quota) = match reply {
            Ok(reply) => {
                let envelope = super::json::strict_value(&reply.body).ok();
                let usage = envelope.as_ref().and_then(file::decode_usage);
                let output = if reply.http_status == 200 {
                    envelope
                        .ok_or("invalidResponse")
                        .and_then(|value| stage.response(&value))
                        .and_then(|output| {
                            match self.validate(stage, &output, members, destinations) {
                                Ok(()) => Ok(output),
                                Err(
                                    code @ ("proposalFolderEvidence" | "proposalFolderDescription"),
                                ) if matches!(stage, Stage::Direct) => {
                                    let aliases = members
                                        .iter()
                                        .filter_map(|card| card["ref"].as_str())
                                        .collect();
                                    let recovered =
                                        model::recover_direct(output, &aliases, destinations)
                                            .ok_or(code)?;
                                    self.validate(stage, &recovered, members, destinations)?;
                                    Ok(recovered)
                                }
                                Err(code) => Err(code),
                            }
                        })
                        .and_then(|mut output| {
                            if matches!(stage, Stage::Direct | Stage::Taxonomy) {
                                model::assign_folder_ids(&mut output, destinations)?;
                            }
                            Ok(output)
                        })
                } else {
                    Err(transport::http_failure(reply.http_status, reply.cooldown).code)
                };
                (
                    Some(reply.http_status),
                    reply.cooldown,
                    usage,
                    output,
                    reply.quota,
                )
            }
            Err(error) => (
                error.http_status,
                error.retry_after_seconds,
                None,
                Err(error.code),
                Default::default(),
            ),
        };
        crate::inference::benchmark_event(
            "organization",
            attempt,
            "end",
            json!({
                "elapsedMs": dispatch_started.elapsed().as_millis(), "status": status, "retryAfterSeconds": hint
            }),
        );
        let stop = self.scope.inference.finish_file_send(
            status,
            output.as_ref().err().copied(),
            hint,
            quota,
            dispatch_started.elapsed(),
        );
        if stop || matches!(output, Err("authentication" | "accessDenied")) {
            self.stopped.store(true, Ordering::Release);
        }
        let receipt = self
            .store
            .settle_organization(
                attempt,
                true,
                output.as_ref().err().copied(),
                usage,
                output.as_ref().ok().cloned(),
            )
            .await
            .map_err(|_| {
                self.stopped.store(true, Ordering::Release);
                self.settled.notify_waiters();
                "persistenceUnavailable"
            })?;
        self.settled.notify_waiters();
        if let (Some(receipt), Ok(candidate)) = (receipt, &output) {
            self.verdict(stage, receipt, candidate.clone()).await?;
        }
        output
    }

    async fn verdict(&self, stage: Stage, receipt: Uuid, value: Value) -> Result<(), &'static str> {
        let reply = self.scope.gate.offer(super::verdict::Candidate {
            receipt,
            schema: stage.key(),
            value,
        });
        let accepted = tokio::select! {
            verdict=reply=>verdict.map_err(|_|"cancelled"),
            _=tokio::time::sleep(Duration::from_secs(120))=>Err("validationTimeout"),
            _=async{while self.scope.live(){tokio::time::sleep(Duration::from_millis(125)).await;}}=>Err("cancelled"),
        };
        self.scope.gate.discard(receipt);
        let accepted = accepted?;
        if !self.scope.live() {
            return Err("cancelled");
        }
        if !self
            .store
            .organization_verdict(self.run, receipt, accepted)
            .await
            .map_err(|_| "persistenceUnavailable")?
        {
            return Err("persistenceUnavailable");
        }
        if !accepted {
            return Err("proposalVerdictRejected");
        }
        Ok(())
    }

    fn validate(
        &self,
        stage: Stage,
        output: &Value,
        members: &[Value],
        destinations: &[Value],
    ) -> Result<(), &'static str> {
        let aliases = members
            .iter()
            .filter_map(|c| c["ref"].as_str())
            .collect::<HashSet<_>>();
        let empty = Vec::new();
        let folders = output["folders"].as_array().unwrap_or(&empty);
        if folders
            .iter()
            .any(|f| private(&format!("{} {} {}", f["name"], f["rule"], f["why"])))
        {
            return Err("privateOutput");
        }
        if matches!(stage, Stage::Direct | Stage::Taxonomy) {
            model::validate_folders(folders, &aliases, destinations)?;
            if matches!(stage, Stage::Direct) && folders.len() > members.len().min(32) {
                return Err("proposalDirectFolderCount");
            }
        }
        if matches!(stage, Stage::Direct | Stage::Assign) {
            let targets = folders
                .iter()
                .chain(destinations)
                .filter_map(|v| v["id"].as_str())
                .collect();
            if !model::validate_choices(
                output["choices"].as_array().ok_or("schemaMismatch")?,
                &aliases,
                &targets,
            ) {
                return Err("invalidProposalChoices");
            }
        }
        if let Some(themes) = output["themes"].as_array() {
            if themes.len() > 16
                || themes.iter().any(|t| {
                    let evidence = t["evidence"].as_array();
                    !evidence.is_some_and(|items| {
                        (1..=3).contains(&items.len())
                            && items
                                .iter()
                                .all(|id| id.as_str().is_some_and(|id| aliases.contains(id)))
                    }) || json!(t.to_string()).to_string().len() > 280
                        || private(&format!("{} {}", t["label"], t["cue"]))
                })
            {
                return Err("schemaMismatch");
            }
        }
        Ok(())
    }
}

fn resolve_proposed_folders(
    mut folders: Vec<Value>,
    aliases: &mut HashMap<String, String>,
    slots: usize,
) -> Result<Vec<Value>, &'static str> {
    if folders.len() > slots {
        return Err("schemaMismatch");
    }
    for folder in &folders {
        aliases.insert(
            folder["id"].as_str().ok_or("schemaMismatch")?.to_owned(),
            Uuid::new_v4().to_string(),
        );
    }
    for folder in &mut folders {
        let id = aliases
            .get(folder["id"].as_str().ok_or("schemaMismatch")?)
            .ok_or("schemaMismatch")?;
        let parent = folder["parent"].as_str().and_then(|id| aliases.get(id));
        folder["id"] = json!(id);
        folder["parent"] = json!(parent);
    }
    Ok(folders)
}

pub async fn generate(
    store: &Store,
    scope: Arc<Scope>,
    run: Uuid,
    prepared: Prepared,
    graph: Graph,
    provider: &dyn Provider,
    key: Option<&str>,
    parent: Option<Uuid>,
) -> Result<Uuid, &'static str> {
    let locked = prepared.model_locked();
    let slots = 128usize.saturating_sub(prepared.frozen.len());
    let runner = Execution {
        store,
        scope: &scope,
        run,
        provider,
        key,
        parent,
        lane: Default::default(),
        settled: Default::default(),
        stopped: Default::default(),
    };
    use super::verdict::{Preview, PreviewAssignment, PreviewFolder};

    let mut aliases = prepared
        .locked
        .iter()
        .filter_map(|f| {
            Some((
                f["id"].as_str()?.to_owned(),
                f["durable"].as_str()?.to_owned(),
            ))
        })
        .collect::<HashMap<_, _>>();
    let (folders, choices, partial) = match graph {
        Graph::Direct => {
            let result = runner
                .stage(
                    Stage::Direct,
                    0,
                    json!({"files":prepared.cards,"locked":locked,"folderSlots":slots}),
                    &prepared.cards,
                    &prepared.locked,
                )
                .await?;
            (
                resolve_proposed_folders(
                    result["folders"].as_array().cloned().unwrap_or_default(),
                    &mut aliases,
                    slots,
                )?,
                result["choices"].as_array().cloned().unwrap_or_default(),
                false,
            )
        }
        large => {
            let result = match large {
                Graph::Census(cards) => {
                    runner
                        .stage(
                            Stage::Taxonomy,
                            0,
                            json!({"files":cards,"locked":locked,"folderSlots":slots}),
                            &cards,
                            &prepared.locked,
                        )
                        .await?
                }
                Graph::Shards(shards) => {
                    let mut themes = Vec::new();
                    let mut indexes = HashSet::new();
                    let mut results = stream::iter((0..shards.len()).map(|index: usize| {
                        let runner = &runner;
                        let cards = &shards[index];
                        let mut needed = cards
                            .iter()
                            .filter_map(|card| card["parentRef"].as_str())
                            .collect::<HashSet<_>>();
                        for folder in locked.iter().rev() {
                            if folder["id"].as_str().is_some_and(|id| needed.contains(id))
                                && let Some(parent) = folder["parent"].as_str()
                            {
                                needed.insert(parent);
                            }
                        }
                        let context = locked
                            .iter()
                            .filter(|row| row["id"].as_str().is_some_and(|id| needed.contains(id)))
                            .collect::<Vec<_>>();
                        let input = json!({"files":cards,"locked":context});
                        async move {
                            (
                                index,
                                runner
                                    .stage(Stage::Evidence, index, input, cards, &[])
                                    .await,
                            )
                        }
                    }))
                    .buffer_unordered(4)
                    .collect::<Vec<_>>()
                    .await;
                    results.sort_unstable_by_key(|(index, _)| *index);
                    for (_, result) in results {
                        let result = result?;
                        for theme in result["themes"].as_array().into_iter().flatten() {
                            for id in theme["evidence"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(Value::as_str)
                            {
                                indexes.insert(id.to_owned());
                            }
                            themes.push(theme.clone());
                        }
                    }
                    let bridges = cross_shard_examples(&shards);
                    for anchor in &bridges {
                        for card in anchor["examples"].as_array().into_iter().flatten() {
                            if let Some(reference) = card["ref"].as_str() {
                                indexes.insert(reference.to_owned());
                            }
                        }
                    }
                    let representatives = shards
                        .iter()
                        .flatten()
                        .filter(|c| c["ref"].as_str().is_some_and(|id| indexes.contains(id)))
                        .map(|c| json!({"ref":c["ref"]}))
                        .collect::<Vec<_>>();
                    if themes.is_empty() && bridges.is_empty() {
                        json!({"folders":[]})
                    } else {
                        runner
                            .stage(
                                Stage::Taxonomy,
                                0,
                                json!({"themes":themes,"crossShard":bridges,"locked":locked,"folderSlots":slots}),
                                &representatives,
                                &prepared.locked,
                            )
                            .await?
                    }
                }
                Graph::Direct => unreachable!(),
            };
            let folders = result["folders"].as_array().cloned().unwrap_or_default();
            let active_folders = folders
                .iter()
                .chain(&prepared.locked)
                .cloned()
                .collect::<Vec<_>>();
            let dictionary=active_folders.iter().map(|f|json!({"id":f["id"],"parent":f["parent"],"name":f["name"],"rule":f["rule"]})).collect::<Vec<_>>();
            if dictionary
                .iter()
                .any(|f| private(&format!("{} {}", f["name"], f["rule"])))
            {
                return Err("privateOutput");
            }
            let folders = resolve_proposed_folders(folders, &mut aliases, slots)?;
            let visible_folders = [(false, &prepared.frozen), (true, &folders)]
                .into_iter()
                .flat_map(|(proposed, folders)| {
                    folders.iter().filter_map(move |folder| {
                        Some(PreviewFolder {
                            id: folder["id"].as_str()?.to_owned(),
                            parent: folder["parent"].as_str().map(str::to_owned),
                            name: folder["name"].as_str()?.to_owned(),
                            proposed,
                        })
                    })
                })
                .collect::<Vec<_>>();
            if !visible_folders.is_empty() {
                scope.gate.show(Preview::Folders {
                    folders: visible_folders,
                });
            }
            let mut results_by_index = Vec::new();
            let mut outputs = Vec::new();
            let mut missed = false;
            let mut successful = 0;
            let cards = &prepared.cards;
            let mut results = stream::iter((0..cards.len().div_ceil(150)).map(|index: usize| {
                let runner = &runner;
                let cards = &cards[index * 150..((index + 1) * 150).min(cards.len())];
                let input = json!({"files":cards,"folders":dictionary});
                let active_folders = &active_folders;
                async move {
                    (
                        index,
                        runner
                            .stage(Stage::Assign, index, input, cards, active_folders)
                            .await,
                    )
                }
            }))
            .buffer_unordered(4);
            while let Some((index, result)) = results.next().await {
                if let Ok(output) = &result {
                    let assignments = output["choices"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|choice| {
                            let file_id = *prepared.preview_ids.get(choice["f"].as_str()?)?;
                            // A rename in place can require final native folder binding.
                            let folder = match choice["k"].as_str()? {
                                "root" => None,
                                "folder" => Some(aliases.get(choice["d"].as_str()?)?.clone()),
                                _ => return None,
                            };
                            Some(PreviewAssignment { file_id, folder })
                        })
                        .collect::<Vec<_>>();
                    if !assignments.is_empty() {
                        scope.gate.show(Preview::Assignments { assignments });
                    }
                }
                results_by_index.push((index, result));
            }
            results_by_index.sort_unstable_by_key(|(index, _)| *index);
            for (_, result) in results_by_index {
                match result {
                    Ok(result) => {
                        successful += 1;
                        outputs.extend(result["choices"].as_array().into_iter().flatten().cloned());
                    }
                    Err(error @ ("cancelled" | "persistenceUnavailable")) => return Err(error),
                    Err(_) => missed = true,
                }
            }
            if successful == 0 {
                return Err("assignmentFailed");
            }
            (folders, outputs, missed)
        }
    };
    let mut final_folders = prepared.frozen;
    final_folders.extend(folders);
    let mut final_choices = choices;
    reuse_capture_stems(
        &mut final_choices,
        &prepared.members,
        &prepared.capture_stems,
    );
    for choice in &mut final_choices {
        let intent = choice["k"].as_str().ok_or("schemaMismatch")?.to_owned();
        if intent == "current" {
            let path = choice["f"]
                .as_str()
                .and_then(|alias| prepared.current_parents.get(alias))
                .ok_or("schemaMismatch")?;
            if !path.is_empty() {
                let probe = &prepared.sources.first().ok_or("resourceChanged")?.0;
                let Some(id) = Prepared::bind_existing(&mut final_folders, probe, path) else {
                    choice["k"] = json!("review");
                    choice["r"] = json!("lowEvidence");
                    choice["n"] = Value::Null;
                    continue;
                };
                choice["d"] = json!(id);
            }
        } else if let Some(id) = choice["d"].as_str() {
            choice["d"] = json!(aliases.get(id).ok_or("schemaMismatch")?);
        }
        if matches!(intent.as_str(), "folder" | "root" | "current") {
            choice["k"] = json!("place");
            choice["explicit"] = json!(true);
        }
    }
    for (source, hash) in prepared.sources {
        if !scope.live() {
            return Err("cancelled");
        }
        if !verify(source, hash).await {
            return Err("resourceChanged");
        }
    }
    store
        .publish_organization(
            run,
            final_folders,
            final_choices,
            prepared.inherited,
            partial,
            move || scope.live(),
        )
        .await
        .map_err(|_| "publicationFailed")
}

fn cross_shard_examples(shards: &[Vec<Value>]) -> Vec<Value> {
    let mut groups = std::collections::BTreeMap::<String, Vec<(usize, &Value)>>::new();
    for (shard, cards) in shards.iter().enumerate() {
        for card in cards {
            for key in ["topic", "entities"] {
                if let Some(anchor) = card[key].as_str() {
                    let group = groups.entry(anchor.to_lowercase()).or_default();
                    if !group
                        .last()
                        .is_some_and(|(_, prior)| prior["ref"] == card["ref"])
                    {
                        group.push((shard, card));
                    }
                }
            }
        }
    }
    let mut candidates = groups
        .into_iter()
        .filter(|(_, rows)| {
            (2..=64).contains(&rows.len())
                && rows.first().map(|(i, _)| i) != rows.last().map(|(i, _)| i)
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|(left, l), (right, r)| (l.len(), left).cmp(&(r.len(), right)));
    let mut samples = Vec::new();
    let mut bytes = 0;
    for (anchor, rows) in candidates {
        let mut seen = HashSet::new();
        let examples=rows.into_iter().filter(|(shard,_)|seen.insert(*shard)).take(3)
            .map(|(_,card)|json!({"ref":card["ref"],"summary":card["summary"],"coverage":card["coverage"]})).collect::<Vec<_>>();
        let item = json!({"anchor":anchor,"examples":examples});
        let addition = json!(item.to_string()).to_string().len() + 1;
        if bytes + addition > 8192 {
            continue;
        }
        bytes += addition;
        samples.push(item);
        if samples.len() == 24 {
            break;
        }
    }
    samples
}

impl Prepared {
    pub fn count(&self) -> usize {
        self.cards.len()
    }
}

impl Prepared {
    pub fn manifest(&self, graph: &Graph, strategy: &str, budget: i64, requests: usize) -> Value {
        let digest: [u8; 32] =
            Sha256::digest(serde_json::to_vec(&self.cards).expect("semantic data")).into();
        json!({"revision":2,"provider":"meta","model":file::CONFIG.model,"strategy":strategy,
            "budget":budget,"maxRequests":requests,"stages":graph.stages(self.cards.len()),"eligible":self.cards.len(),"projectionDigest":digest,"membersDigest":self.member_digest(),"locked":self.model_locked(),"directoryProofs":self.frozen.iter().filter(|folder|folder["kind"]=="existing").map(|folder|folder["identity"].clone()).collect::<Vec<_>>()})
    }
}

impl Prepared {
    fn member_digest(&self) -> [u8; 32] {
        let entries = self
            .members
            .iter()
            .map(|m| {
                json!([
                    m.alias,
                    m.file,
                    m.version,
                    m.digest,
                    m.projection,
                    m.result,
                    m.hold,
                    m.inherited
                ])
            })
            .collect::<Vec<_>>();
        Sha256::digest(serde_json::to_vec(&entries).expect("member data")).into()
    }
}

#[cfg(all(test, any(target_os = "macos", windows)))]
mod tests {
    use super::*;
    use crate::inference::transport::Reply;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum FixtureDecision {
        Place,
        Keep,
        RenameHere,
        MoveToRoot,
        Mixed,
        RepairFolderEvidence { unknown_ref: bool },
        RepairFolderDescription,
        RepairOutputLimit,
    }
    struct Fake {
        invalid: bool,
        decision: FixtureDecision,
    }
    impl Provider for Fake {
        fn send<'a>(&'a self, key: &'a str, body: String) -> TransportFuture<'a> {
            Box::pin(async move {
                assert_eq!(key, "fixture");
                let request: Value = serde_json::from_str(&body).unwrap();
                let stage = request["text"]["format"]["name"].as_str().unwrap();
                let input: Value = serde_json::from_str(
                    request["input"][0]["content"][0]["text"].as_str().unwrap(),
                )
                .unwrap();
                let refs = input["files"].as_array();
                assert!(!body.contains("private-name.txt"));
                let evidence = refs.map_or_else(
                    || input["themes"][0]["evidence"][0].clone(),
                    |cards| cards[0]["ref"].clone(),
                );
                let folder = json!({"id":"launch-records","parent":null,"name":"Launch","rule":"Launch records","why":"Product launch planning","evidence":[evidence]});
                let choices = || {
                    refs.unwrap().iter().map(|card| json!({"f":card["ref"],"k":"folder","d":"g1","n":null,"r":"project"})).collect::<Vec<_>>()
                };
                let mut value = match stage {
                    "org_direct_v2" => {
                        let mut placements = choices();
                        for choice in &mut placements {
                            if choice["d"] == "g1" {
                                choice["d"] = json!("launch-records");
                            }
                        }
                        json!({"folders":[folder],"choices":placements})
                    }
                    "org_evidence_v2" => {
                        assert!(refs.unwrap().len() <= 400);
                        json!({"themes":[{"label":"Launch", "cue":"Launch records", "evidence":[evidence], "signal":"theme"}]})
                    }
                    "org_taxonomy_v2" => json!({"folders":[folder]}),
                    "org_assign_v2" => {
                        assert!(refs.unwrap().len() <= 150);
                        assert_eq!(input["folders"][0]["id"], "g1");
                        json!({"choices":choices()})
                    }
                    _ => panic!("unexpected stage {stage}"),
                };
                if self.decision == FixtureDecision::Keep {
                    value = json!({"folders":[],"choices":refs.unwrap().iter().map(|card| json!({
                        "f":card["ref"],"k":"keep","d":null,"n":null,"r":"existingFit"
                    })).collect::<Vec<_>>()});
                }
                if matches!(
                    self.decision,
                    FixtureDecision::RenameHere | FixtureDecision::MoveToRoot
                ) {
                    assert!(
                        input["locked"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|folder| folder["name"] == "Launch notes")
                    );
                    let card = &refs.unwrap()[0];
                    let rename = self.decision == FixtureDecision::RenameHere;
                    if rename {
                        assert!(card.get("parentRef").is_none());
                        assert!(!body.contains("Client password"));
                    } else {
                        assert!(card["parentRef"].as_str().unwrap().starts_with("e"));
                    }
                    assert_eq!(card["nameCue"], "private-name");
                    value = json!({"folders":[],"choices":[{
                        "f":card["ref"],"k":if rename {"current"} else {"root"},
                        "d":null,"n":rename.then_some("quarterly-review"),"r":"clearName"
                    }]});
                }
                if self.decision == FixtureDecision::Mixed {
                    value["choices"][0]["n"] = json!("launch-review");
                    value["choices"][2] = json!({
                        "f": refs.unwrap()[2]["ref"],"k":"review","d":null,"n":null,"r":"lowEvidence"
                    });
                }
                if let FixtureDecision::RepairFolderEvidence { unknown_ref } = self.decision {
                    let instructions = request["instructions"].as_str().unwrap();
                    assert!(instructions.contains("one to three exact reference strings"));
                    if !instructions.contains(
                        "The previous reply violated the folder evidence or description limits.",
                    ) {
                        value["folders"][0]["evidence"] = if unknown_ref {
                            json!(["f999"])
                        } else {
                            json!([])
                        };
                    }
                    assert!(!body.contains("f999"));
                }
                if self.decision == FixtureDecision::RepairFolderDescription {
                    let instructions = request["instructions"].as_str().unwrap();
                    assert!(instructions.contains("144 UTF-8 bytes combined"));
                    if !instructions.contains(
                        "The previous reply violated the folder evidence or description limits.",
                    ) {
                        value["folders"][0]["why"] = json!("é".repeat(80));
                    }
                }
                if self.invalid {
                    let refs = refs
                        .unwrap()
                        .iter()
                        .map(|card| card["ref"].as_str().unwrap())
                        .collect::<Vec<_>>();
                    assert_eq!(refs, ["f1", "f3", "f4"]);
                    value["choices"][1]["f"] = json!("f2");
                }
                let mut envelope = json!({"model":file::CONFIG.model,"status":"completed","usage":{"input_tokens":200,"output_tokens":40},
                    "output":[{"type":"reasoning"},{"type":"message","role":"assistant","phase":"commentary","status":"completed","content":[{"type":"output_text","text":"Fixture commentary"}]},{"type":"message","role":"assistant","phase":"final_answer","status":"completed","content":[{"type":"output_text","text":value.to_string()}]}]});
                if self.decision == FixtureDecision::RepairOutputLimit
                    && !request["instructions"]
                        .as_str()
                        .unwrap()
                        .contains("ran out of output space")
                {
                    envelope["status"] = json!("incomplete");
                    envelope["incomplete_details"] = json!({"reason":"max_output_tokens"});
                }
                Ok(Reply {
                    http_status: 200,
                    body: envelope.to_string(),
                    cooldown: None,
                    quota: Default::default(),
                })
            })
        }
    }

    #[test]
    fn scalable_graph_preserves_every_eligible_reference_and_rare_bridge() {
        let mut prepared = Prepared {
            members: Vec::new(),
            cards: Vec::new(),
            sources: Vec::new(),
            current_parents: HashMap::new(),
            preview_ids: HashMap::new(),
            capture_stems: HashMap::new(),
            locked: Vec::new(),
            frozen: Vec::new(),
            inherited: Vec::new(),
        };
        for n in 1..=10_000 {
            prepared.cards.push(json!({"ref":format!("f{n}"),"coverage":"fullText",
                "semanticType":"Document","topic":format!("Document topic {n}"),"summary":"Collection evidence to categorize."}));
        }
        let Graph::Shards(shards) = Graph::choose(&prepared) else {
            panic!("expect sharded strategy")
        };
        assert_eq!(shards.len(), 25);
        let aliases = shards
            .iter()
            .flatten()
            .filter_map(|card| card["ref"].as_str())
            .collect::<HashSet<_>>();
        assert_eq!(aliases.len(), 10_000);
        assert!(shards.iter().all(|cards| {
            Stage::Evidence
                .request(&json!({"files":cards}), cards.len())
                .is_some()
        }));
        let shards = vec![
            vec![json!({"ref":"f1","topic":"Shared project","summary":"Contract"})],
            vec![json!({"ref":"f2","topic":"shared project","summary":"Review"})],
        ];
        let bridge = cross_shard_examples(&shards);
        assert_eq!(bridge.len(), 1);
        assert_eq!(bridge[0]["examples"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn fake_provider_publishes_only_after_bound_verdict() {
        check_publication(1, false, FixtureDecision::Place);
    }

    #[test]
    fn shared_taxonomy_publishes_three_assignment_batches() {
        check_publication(320, false, FixtureDecision::Place);
    }

    #[test]
    fn sharded_taxonomy_publishes_evidence_and_assignments() {
        check_publication(1600, false, FixtureDecision::Place);
    }

    #[test]
    fn rejected_direct_reply_keeps_usage_without_staging_or_publication() {
        check_publication(4, true, FixtureDecision::Place);
    }

    #[test]
    fn four_file_direct_proposal_accepts_response_local_folder_aliases() {
        check_publication(4, false, FixtureDecision::Place);
    }

    #[test]
    fn direct_proposal_repairs_missing_or_unknown_folder_evidence() {
        for unknown_ref in [false, true] {
            check_publication(
                4,
                false,
                FixtureDecision::RepairFolderEvidence { unknown_ref },
            );
        }
    }

    #[test]
    fn direct_proposal_repairs_overlong_folder_descriptions() {
        check_publication(4, false, FixtureDecision::RepairFolderDescription);
    }

    #[test]
    fn defaults_to_safe_unique_content_names_for_generic_screenshots_being_moved() {
        let stem = json!("movroot-analysis-results");
        assert_eq!(
            capture_stem("Screenshot 2026-11-30 at 1.52.10 PM.png", &stem).as_deref(),
            stem.as_str()
        );
        assert!(capture_stem("Screenshot (42).png", &stem).is_some());
        assert!(capture_stem("Screenshot from launch.png", &stem).is_none());
        assert!(capture_stem("Screenshot (42).png", &json!("CON")).is_none());
        assert!(capture_stem("Screenshot (42).png", &json!("path/traversal")).is_none());
        assert!(capture_stem("Screenshot (42).png", &json!("api key")).is_none());
        let mut choices = [
            json!({"f":"f1","k":"folder","n":null}),
            json!({"f":"f2","k":"root","n":null}),
            json!({"f":"f3","k":"keep","n":null}),
            json!({"f":"f4","k":"folder","n":"some-existing-stem"}),
        ];
        let candidates = HashMap::from([
            ("f1".to_owned(), "Analysis results".to_owned()),
            ("f2".to_owned(), "ANALYSIS RESULTS".to_owned()),
            ("f3".to_owned(), "Overview".to_owned()),
            ("f4".to_owned(), "Different".to_owned()),
        ]);
        reuse_capture_stems(&mut choices, &[], &candidates);
        assert_eq!(choices[0]["n"], "Analysis results");
        assert!(choices[1]["n"].is_null());
        assert!(choices[2]["n"].is_null());
        assert_eq!(choices[3]["n"], "some-existing-stem");
    }

    #[test]
    fn direct_proposal_recovers_from_output_limit_once() {
        check_publication(4, false, FixtureDecision::RepairOutputLimit);
    }

    #[test]
    fn matching_complete_keep_decision_reuses_without_a_second_send() {
        check_publication(4, false, FixtureDecision::Keep);
    }

    #[test]
    fn binds_an_existing_nested_parent_for_rename_only() {
        check_publication(1, false, FixtureDecision::RenameHere);
    }

    #[test]
    fn moves_explicitly_to_root_without_renaming() {
        check_publication(1, false, FixtureDecision::MoveToRoot);
    }

    #[test]
    fn bulk_acceptance_applies_only_included_changes() {
        check_publication(4, false, FixtureDecision::Mixed);
    }

    fn check_publication(count: usize, invalid: bool, decision: FixtureDecision) {
        let nested = matches!(
            decision,
            FixtureDecision::RenameHere | FixtureDecision::MoveToRoot
        );
        tauri::async_runtime::block_on(async {
            #[cfg(target_os = "macos")]
            let base = std::path::PathBuf::from("/private/tmp");
            #[cfg(windows)]
            let base = std::env::temp_dir();
            let base = base.join(format!("movroot-org-{}", Uuid::new_v4()));
            struct Cleanup(std::path::PathBuf);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    let _ = std::fs::remove_dir_all(&self.0);
                }
            }
            let _cleanup = Cleanup(base.clone());
            let directory = base.join("scope");
            std::fs::create_dir_all(&directory).unwrap();
            let source_directory = if nested {
                std::fs::create_dir(directory.join("Launch notes")).unwrap();
                let nested = if decision == FixtureDecision::RenameHere {
                    directory.join("Existing/Client password/Alpha/Notes")
                } else {
                    directory.join("Existing/Projects/Alpha/Notes")
                };
                std::fs::create_dir_all(&nested).unwrap();
                nested
            } else {
                directory.clone()
            };
            std::fs::write(source_directory.join("private-name.txt"), b"test bytes").unwrap();
            for index in 1..count {
                std::fs::write(
                    directory.join(format!("fixture-{index:03}.txt")),
                    b"test bytes",
                )
                .unwrap();
            }
            let device = DeviceState::default();
            device.page_ready();
            let chosen = device
                .finish_picker(device.begin_picker().unwrap(), Some(directory.clone()))
                .unwrap();
            let selected = serde_json::to_value(chosen).unwrap();
            let scope = Uuid::parse_str(selected["scope"]["scopeId"].as_str().unwrap()).unwrap();
            let database = base.join("db");
            let mut store = Store::start(&database).unwrap();
            let work = device.start(&scope.to_string(), 1, None).unwrap().unwrap();
            let listing = tauri::async_runtime::spawn_blocking({
                let device = device.clone();
                let store = store.clone();
                move || {
                    device
                        .discover_and_reconcile(work, Some(&Ok(store)))
                        .unwrap()
                }
            })
            .await
            .unwrap();
            let listing: Value = serde_json::to_value(listing).unwrap();
            let generation = Uuid::parse_str(listing["generation"].as_str().unwrap()).unwrap();
            let ids = device.listing_files(scope, generation).unwrap();
            assert_eq!(ids.len(), count, "discovery returned {listing}");
            let (_, mut sources) = device.scoped_selection(scope, generation, &ids).unwrap();
            sources.sort_by(|a, b| a.object.cmp(&b.object));
            let source = sources[0].clone();
            assert!(source.destination_absent("Launch").unwrap());
            assert_eq!(
                source.destination_absent("private-name.txt").unwrap(),
                nested
            );
            let workspace = source.workspace.clone();
            let mut versions = Vec::new();
            for source in &sources {
                let (_, version) = store
                    .organization_file(
                        workspace.clone(),
                        source.object.clone(),
                        source.stamp.clone(),
                    )
                    .await
                    .unwrap()
                    .unwrap();
                versions.push((version, source.digest().unwrap()));
            }
            let fixture_workspace = workspace.clone();
            store.write(move|db|{
                db.execute("INSERT INTO analysis_profiles VALUES ('fixture-profile',?1,?2,?3,?4)", rusqlite::params![file::PROVIDER,file::CONFIG.model,file::CONFIG.name,file::CONFIG.pipeline_revision])?;
                db.execute("INSERT INTO analysis_runs(id,workspace_id,profile_id,process_id,state,budget_nanos,requested_image_mode,started_at,finished_at)
                    VALUES ('fixture-run',?1,'fixture-profile','fixture-process','completed',10000000,'prepared',1,2)",[fixture_workspace])?;
                let semantic=json!({"presentation":"document","semanticType":"Notes","summary":"Launch notes",
                    "observations":[],"topic":"Launch","likelyPurpose":"Plan launch","tags":[],"entities":[],"suggestedStem":null,"sensitivity":[],"uncertainty":[]});
                for (ordinal, (version, hash)) in versions.into_iter().enumerate() {
                    let mut semantic = semantic.clone();
                    if count == 4 && ordinal == 1 {
                        semantic["sensitivity"] = json!(["financial"]);
                    }
                    let item = format!("item-{ordinal}");
                    let attempt = format!("attempt-{ordinal}");
                    db.execute("UPDATE file_versions SET source_sha256=?2 WHERE id=?1",rusqlite::params![version,hash.as_slice()])?;
                    db.execute("INSERT INTO analysis_run_items(id,run_id,file_version_id,ordinal,representation,state)
                        VALUES (?1,'fixture-run',?2,?3,'standard','succeeded')",rusqlite::params![item,version,ordinal as i64])?;
                    db.execute("INSERT INTO inference_attempts(id,run_item_id,attempt_no,transport_state,accounting_state,reserve_nanos,input_tokens,output_tokens,estimated_nanos,pricing_revision,reserved_at)
                        VALUES (?1,?2,1,'reply','reconciled',1,0,0,0,'test',1)",rusqlite::params![attempt,item])?;
                    db.execute("INSERT INTO analysis_results VALUES (?1,?2,'fixture-profile','standard',?3,'published','text',?4,?5,1,2)",
                        rusqlite::params![Uuid::new_v4().to_string(),version,attempt,json!({"kind":"text","sourceBytes":10,"coveredBytes":10}).to_string(),semantic.to_string()])?;
                }
                Ok(())
            }).await.unwrap();
            let inference = State::default();
            inference.page_ready();
            let session = inference.page_session().unwrap();
            let scope = Arc::new(Scope {
                session,
                scope,
                listing: generation,
                device: device.clone(),
                inference: inference.clone(),
                cancelled: Default::default(),
                gate: Default::default(),
            });
            let cohort = if decision == FixtureDecision::Keep {
                vec![sources[0].clone()]
            } else {
                sources.clone()
            };
            let mut prepared = prepare(&store, &scope, cohort.clone(), false, &HashSet::new())
                .await
                .unwrap();
            if nested {
                prepared.add_context(
                    device
                        .organization_directories(scope.scope, generation)
                        .unwrap(),
                );
            }
            let graph = Graph::choose(&prepared);
            let (strategy, budget, requests) = graph.consent(prepared.count());
            assert_eq!(
                (strategy, requests),
                match count {
                    1 | 4 => ("direct", 2),
                    320 => ("census", 4),
                    _ => ("sharded", count.div_ceil(400) + 1 + count.div_ceil(150)),
                }
            );
            let manifest = prepared.manifest(&graph, strategy, budget, requests);
            let id = Uuid::new_v4();
            let scan = device.organization_scan(scope.scope, generation).unwrap();
            store
                .begin_organization(
                    id,
                    workspace.clone(),
                    scan,
                    std::mem::take(&mut prepared.members),
                    manifest,
                    budget,
                    None,
                    None,
                )
                .await
                .unwrap();
            let _lease = inference.begin_file_run(session).unwrap();
            let task = tokio::spawn({
                let store = store.clone();
                let scope = scope.clone();
                async move {
                    generate(
                        &store,
                        scope,
                        id,
                        prepared,
                        graph,
                        &Fake { invalid, decision },
                        Some("fixture"),
                        None,
                    )
                    .await
                }
            });
            if invalid {
                assert_eq!(task.await.unwrap(), Err("invalidProposalChoices"));
                assert!(scope.gate.candidate().is_none());
                store
                    .finish_organization(id, "invalidProposalChoices")
                    .await
                    .unwrap();
                assert!(
                    store
                        .read_organization(workspace, None)
                        .await
                        .unwrap()
                        .is_none()
                );
                let settled = store.read(move |db| {
                    Ok(db.query_row("SELECT count(*) FROM organization_steps s
                        JOIN inference_attempts a ON a.organization_step_id=s.id
                        WHERE s.run_id=?1 AND s.receipt IS NULL AND s.failure_code='invalidProposalChoices'
                          AND a.accounting_state='reconciled' AND a.estimated_nanos>0",
                        [id.to_string()], |r| r.get::<_, i64>(0))?)
                }).await.unwrap();
                assert_eq!(settled, 1);
                return;
            }
            tokio::time::timeout(Duration::from_secs(25), async move {
                let verdicts = if strategy == "direct" { 1 } else { requests };
                for _ in 0..verdicts {
                    let candidate = loop {
                        if let Some(candidate) = scope.gate.candidate() {
                            break candidate;
                        }
                        assert!(!task.is_finished(), "run terminated before staging the expected verdict");
                        tokio::task::yield_now().await;
                    };
                    if candidate.schema == "assign" {
                        let updates = scope.gate.updates(0);
                        assert!(matches!(
                            updates.preview.first(),
                            Some(super::super::verdict::Preview::Folders { folders })
                                if folders.iter().any(|folder| folder.proposed && folder.name == "Launch")
                        ));
                    } else {
                        assert!(scope.gate.updates(0).preview.is_empty());
                    }
                    assert!(store.read_organization(workspace.clone(), None).await.unwrap().is_none());
                    assert!(!scope.gate.verdict(Uuid::new_v4(), true));
                    assert!(scope.gate.verdict(candidate.receipt, true));
                    assert!(!scope.gate.verdict(candidate.receipt, true));
                }
                let mut plan = task.await.unwrap().unwrap();
                let corrected = match decision {
                    FixtureDecision::RepairFolderEvidence { .. } => Some("proposalFolderEvidence"),
                    FixtureDecision::RepairOutputLimit => Some("outputExhausted"),
                    _ => None,
                };
                if let Some(code) = corrected {
                    let attempts = store.read(move |db| {
                        let mut stmt = db.prepare(
                            "SELECT a.attempt_no, a.failure_code FROM inference_attempts a
                             JOIN organization_steps s ON s.id=a.organization_step_id
                             WHERE s.run_id=?1 AND a.accounting_state='reconciled'
                             ORDER BY a.attempt_no",
                        )?;
                        Ok(stmt.query_map([id.to_string()], |row| {
                            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
                        })?.collect::<rusqlite::Result<Vec<_>>>()?)
                    }).await.unwrap();
                    assert_eq!(attempts, [(1, Some(code.into())), (2, None)]);
                } else if decision == FixtureDecision::RepairFolderDescription {
                    let attempts = store.read(move |db| {
                        Ok(db.query_row(
                            "SELECT count(*) FROM inference_attempts a JOIN organization_steps s ON s.id=a.organization_step_id
                             WHERE s.run_id=?1 AND a.accounting_state='reconciled' AND a.failure_code IS NULL",
                            [id.to_string()], |row| row.get::<_, i64>(0),
                        )?)
                    }).await.unwrap();
                    assert_eq!(attempts, 1);
                }
                let mut saved = store
                    .read_organization(workspace.clone(), Some(plan))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(saved["rows"].as_array().unwrap().len(), cohort.len());
                let mut preview = Vec::new();
                loop {
                    let updates = scope.gate.updates(preview.len());
                    if updates.preview.is_empty() { break; }
                    assert!(updates.preview.len() <= 8);
                    preview.extend(updates.preview);
                }
                if count > 4 {
                    use super::super::verdict::Preview;
                    let Some(Preview::Folders { folders }) = preview.first() else {
                        panic!("expected the validated taxonomy first");
                    };
                    let target = folders.iter().find(|folder| folder.proposed).unwrap();
                    assert!(saved["folders"].as_array().unwrap().iter().any(|folder| folder["id"] == target.id));
                    let assigned = preview.iter().skip(1).map(|batch| match batch {
                        Preview::Assignments { assignments } => {
                            assert!(assignments.len() <= 150);
                            assert!(assignments.iter().all(|row| row.folder.as_deref() == Some(&target.id)));
                            assignments.len()
                        }
                        _ => panic!("expected assignments"),
                    }).sum::<usize>();
                    assert_eq!(assigned, count);
                } else {
                    assert!(preview.is_empty());
                }
                if decision == FixtureDecision::Keep {
                    assert_eq!(saved["rows"][0]["kind"], "keep");
                    assert_eq!(saved["rows"][0]["included"], false);
                    let mut repeat = prepare(&store, &scope, cohort, false, &HashSet::new()).await.unwrap();
                    repeat.inherit(&store, &workspace, plan).await.unwrap();
                    assert_eq!(repeat.count(), 0);
                    assert_eq!(repeat.inherited.len(), 1);
                    let mut extended = prepare(&store, &scope, sources, false, &HashSet::new()).await.unwrap();
                    extended.inherit(&store, &workspace, plan).await.unwrap();
                    assert_eq!(extended.count(), 2);
                    assert_eq!(extended.inherited.len(), 1);
                    assert_eq!(extended.members.iter().filter(|member| member.hold.is_some()).count(), 1);
                    let sends = store.read(|db| Ok(db.query_row(
                        "SELECT count(*) FROM inference_attempts WHERE organization_step_id IS NOT NULL",
                        [], |row| row.get::<_,i64>(0)
                    )?)).await.unwrap();
                    assert_eq!(sends, 1);
                    return;
                }
                if nested {
                    let row = &saved["rows"][0];
                    assert_eq!(row["kind"], "place");
                    assert_eq!(row["included"], true);
                    let rename = decision == FixtureDecision::RenameHere;
                    assert_eq!(row["stem"], json!(rename.then_some("quarterly-review")));
                    assert_eq!(row["useStem"], rename);
                    let mut parent = row["folder"].as_str();
                    let mut segments = Vec::new();
                    let folders = saved["folders"].as_array().unwrap();
                    while let Some(id) = parent {
                        let folder = folders.iter().find(|folder| folder["id"] == id).unwrap();
                        assert_eq!(folder["kind"], "existing");
                        segments.push(folder["name"].as_str().unwrap());
                        parent = folder["parent"].as_str();
                    }
                    if rename {
                        assert_eq!(segments, ["Notes", "Alpha", "Client password", "Existing"]);
                    } else {
                        assert!(segments.is_empty());
                    }
                    #[cfg(target_os = "macos")]
                    {
                        use crate::execution::contracts::{Action, Binding, Request};
                        store.accept_organization_moves(workspace.clone(), plan, 0, || true)
                            .await.unwrap();
                        let binding = Binding {scope_id: scope.scope, listing_generation: generation};
                        let lease = Arc::new(device.mutation_lease(scope.scope, generation).unwrap());
                        let apply = Uuid::new_v4();
                        assert_eq!(crate::commands::execution::execute_fixture(&store, &lease, apply, Request {
                            binding, request_id: Uuid::new_v4(), action: Action::Apply {plan_id: plan, edit_revision: 1}
                        }).await.unwrap(), "completed");
                        let original = source_directory.join("private-name.txt");
                        let target = if rename { source_directory.join("quarterly-review.txt") }
                            else { directory.join("private-name.txt") };
                        assert!(!original.exists());
                        assert_eq!(std::fs::read(&target).unwrap(), b"test bytes");
                        assert!(!directory.join("quarterly-review.txt").exists());
                        drop(lease);
                        let workspace_id = Uuid::parse_str(&workspace).unwrap();
                        let after_apply = store.search_candidates(Some(workspace_id), "launch notes").await.unwrap();
                        assert_eq!(after_apply.len(), 1);
                        assert_eq!(after_apply[0].name, if rename { "quarterly-review.txt" } else { "private-name.txt" });
                        assert_eq!(device.search_access(&after_apply[0]), crate::device::search::Access::Verified);
                        let generation = tauri::async_runtime::spawn_blocking({
                            let device = device.clone();
                            let store = store.clone();
                            let scope = scope.scope;
                            move || {
                                let listing = device.discover_and_reconcile(
                                    device.start(&scope.to_string(), 2, None).unwrap().unwrap(), Some(&Ok(store))
                                ).unwrap();
                                let value = serde_json::to_value(listing).unwrap();
                                Uuid::parse_str(value["generation"].as_str().unwrap()).unwrap()
                            }
                        }).await.unwrap();
                        let lease = Arc::new(device.mutation_lease(scope.scope, generation).unwrap());
                        assert_eq!(crate::commands::execution::execute_fixture(&store, &lease, Uuid::new_v4(), Request {
                            binding: Binding {listing_generation: generation, ..binding},
                            request_id: Uuid::new_v4(), action: Action::Undo {apply_run_id: apply}
                        }).await.unwrap(), "completed");
                        assert_eq!(std::fs::read(original).unwrap(), b"test bytes");
                        assert!(!target.exists());
                        drop(lease);
                        let after_undo = store.search_candidates(Some(workspace_id), "launch notes").await.unwrap();
                        assert_eq!(after_undo.len(), 1);
                        assert_eq!(after_undo[0].id, after_apply[0].id);
                        assert_ne!(after_undo[0].version, after_apply[0].version);
                        assert_eq!(after_undo[0].result, after_apply[0].result);
                        assert_eq!(after_undo[0].name, "private-name.txt");
                        assert_eq!(device.search_access(&after_undo[0]), crate::device::search::Access::Verified);
                    }
                    return;
                }
                if decision == FixtureDecision::Mixed {
                    let rows = saved["rows"].as_array().unwrap();
                    assert_eq!(rows.iter().map(|row| row["included"].as_bool().unwrap()).collect::<Vec<_>>(), [true, false, true, false]);
                    assert_eq!(rows[1]["kind"], "held");
                    assert_eq!(rows[3]["kind"], "review");
                    let excluded = Uuid::parse_str(rows[2]["file"].as_str().unwrap()).unwrap();
                    store.repair_organization(workspace.clone(), plan, 0, vec![excluded], || true).await.unwrap();
                    assert!(store.accept_organization_moves(workspace.clone(), plan, 0, || true).await.is_err());
                    store.accept_organization_moves(workspace.clone(), plan, 1, || true).await.unwrap();
                    let accepted = store.read_organization(workspace.clone(), Some(plan)).await.unwrap().unwrap();
                    assert_eq!(accepted["revision"], 2);
                    let accepted = accepted["rows"].as_array().unwrap();
                    assert_eq!(accepted.iter().map(|row| row["decision"].as_str().unwrap()).collect::<Vec<_>>(), ["accepted", "pending", "rejected", "pending"]);
                    let searchable = store.search_candidates(Some(Uuid::parse_str(&workspace).unwrap()), "launch").await.unwrap();
                    assert_eq!(searchable.len(), 2);
                    let held = Uuid::parse_str(rows[1]["file"].as_str().unwrap()).unwrap();
                    assert!(!searchable.iter().any(|file| file.id == held || file.id == excluded));
                    #[cfg(target_os = "macos")]
                    {
                        use crate::execution::contracts::{Action, Binding, Request};
                        let lease = Arc::new(device.mutation_lease(scope.scope, generation).unwrap());
                        let apply = Uuid::new_v4();
                        assert_eq!(crate::commands::execution::execute_fixture(&store, &lease, apply, Request {
                            binding: Binding {scope_id: scope.scope, listing_generation: generation},
                            request_id: Uuid::new_v4(),
                            action: Action::Apply {plan_id: plan, edit_revision: 2},
                        }).await.unwrap(), "completed");
                        assert_eq!(std::fs::read(directory.join("Launch/launch-review.txt")).unwrap(), b"test bytes");
                        assert!(!directory.join(rows[0]["name"].as_str().unwrap()).exists());
                        for row in &rows[1..] {
                            assert_eq!(std::fs::read(directory.join(row["name"].as_str().unwrap())).unwrap(), b"test bytes");
                        }
                        assert_eq!(std::fs::read_dir(directory.join("Launch")).unwrap().count(), 1);
                    }
                    return;
                }
                let stages = store.read(move |db| {
                    Ok(db.query_row("SELECT count(*) FROM organization_steps s JOIN inference_attempts a ON a.organization_step_id=s.id WHERE s.run_id=?1 AND s.state='validated' AND a.accounting_state='reconciled' AND a.failure_code IS NULL
                        AND (s.kind NOT IN ('direct','taxonomy') OR json_extract(s.output_json,'$.folders[0].id')='g1')",
                        [id.to_string()], |r| r.get::<_, i64>(0))?)
                }).await.unwrap();
                assert_eq!(stages, verdicts as i64);
                if count == 320 {
                    // Model an interrupted final publication after all the checkpoints settled.
                    store.write(move |db| {
                        db.execute("UPDATE organization_runs SET state='running',finished_at=NULL WHERE id=?1",
                            [id.to_string()])?;
                        Ok(())
                    }).await.unwrap();
                    drop(store);
                    store = loop {
                        match Store::start(&database) {
                            Ok(reopened) => break reopened,
                            Err(crate::persistence::Error::Busy) => tokio::task::yield_now().await,
                            Err(error) => panic!("could not reopen organization store: {error:?}"),
                        }
                    };
                    let mut child = prepare(&store, &scope, sources, false, &HashSet::new()).await.unwrap();
                    let graph = Graph::choose(&child);
                    let manifest = child.manifest(&graph, strategy, budget, requests);
                    assert!(store.organization_parent(id, workspace.clone(), manifest.clone()).await.unwrap());
                    let child_id = Uuid::new_v4();
                    store.begin_organization(child_id, workspace.clone(), scan,
                        std::mem::take(&mut child.members), manifest, budget, Some(id), None).await.unwrap();
                    let continued = tokio::spawn({
                        let store = store.clone();
                        let scope = scope.clone();
                        async move { generate(&store, scope, child_id, child, graph, &Fake { invalid: false, decision: FixtureDecision::Place }, None, Some(id)).await }
                    });
                    for _ in 0..requests {
                        loop {
                            if let Some(candidate) = scope.gate.candidate() {
                                assert!(scope.gate.verdict(candidate.receipt, true));
                                break;
                            }
                            assert!(!continued.is_finished());
                            tokio::task::yield_now().await;
                        }
                    }
                    let child_plan = continued.await.unwrap().unwrap();
                    let result = store.read_organization(workspace.clone(), Some(child_plan)).await.unwrap().unwrap();
                    assert_eq!(result["rows"].as_array().unwrap().len(), count);
                    let reused = store.read(move |db| {
                        Ok(db.query_row("SELECT count(*) FROM organization_steps s WHERE s.run_id=?1 AND s.reused_step_id IS NOT NULL
                            AND NOT EXISTS (SELECT 1 FROM inference_attempts a WHERE a.organization_step_id=s.id)",
                            [child_id.to_string()], |r| r.get::<_, i64>(0))?)
                    }).await.unwrap();
                    assert_eq!(reused, requests as i64);
                    assert!(store.accept_organization_moves(workspace.clone(), plan, 0, || true).await.is_err());
                    plan = child_plan;
                    saved = result;
                }
                let row = &saved["rows"][0];
                assert_eq!(row["folder"], saved["folders"][0]["id"]);
                assert!(Uuid::parse_str(saved["folders"][0]["id"].as_str().unwrap()).is_ok());
                assert_eq!(row["decision"], "pending");
                let file = Uuid::parse_str(row["file"].as_str().unwrap()).unwrap();
                store
                    .edit_organization(
                        workspace.clone(),
                        plan,
                        0,
                        file,
                        row["folder"].as_str().map(str::to_owned),
                        None,
                        "accepted",
                        || true,
                    )
                    .await
                    .unwrap();
                let saved = store
                    .read_organization(workspace.clone(), Some(plan))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(saved["rows"][0]["decision"], "accepted");
                assert_eq!(saved["revision"], 1);
                let revision = if count == 320 {
                let second = &saved["rows"][1];
                let second_id = Uuid::parse_str(second["file"].as_str().unwrap()).unwrap();
                store.edit_organization(workspace.clone(), plan, 1, second_id,
                    second["folder"].as_str().map(str::to_owned), Some("user-choice".into()), "accepted", || true)
                    .await.unwrap();
                let before = store.read_organization(workspace.clone(), Some(plan)).await.unwrap().unwrap();
                assert!(store.repair_organization(workspace.clone(), plan, 2, vec![file, Uuid::new_v4()], || true).await.is_err());
                assert_eq!(store.read_organization(workspace.clone(), Some(plan)).await.unwrap().unwrap(), before);
                store.repair_organization(workspace.clone(), plan, 2, vec![file], || true).await.unwrap();
                let repaired = store.read_organization(workspace, Some(plan)).await.unwrap().unwrap();
                assert_eq!(repaired["revision"], 3);
                assert_eq!(repaired["rows"][0]["decision"], "rejected");
                assert_eq!(repaired["rows"][1], before["rows"][1]);
                3
                } else { 1 };
                let check = Uuid::new_v4();
                store
                    .save_organization_check(plan, revision, check, json!({"version":1}), [1; 32], || true)
                    .await
                    .unwrap();
                store
                    .approve_organization(plan, revision, check, json!({"version":1}), [1; 32], || true)
                    .await
                    .unwrap();
            })
            .await
            .unwrap();
        });
    }
}

impl Prepared {
    fn bind_existing(
        folders: &mut Vec<Value>,
        probe: &CatalogResource,
        parts: &[String],
    ) -> Option<String> {
        if parts.is_empty() || parts.len() > 16 {
            return None;
        }
        let mut added = Vec::new();
        let mut parent: Option<String> = None;
        for (index, name) in parts.iter().enumerate() {
            if !model::destination_folder_name(name) {
                return None;
            }
            let path = parts[..=index]
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            let crate::device::Destination::Directory(identity) =
                probe.probe_destination(&path).ok()?
            else {
                return None;
            };
            let sibling = folders.iter().chain(&added).find(|folder: &&Value| {
                folder["parent"].as_str() == parent.as_deref()
                    && folder["name"]
                        .as_str()
                        .is_some_and(|old| model::name_key(old) == model::name_key(name))
            });
            if let Some(existing) = sibling {
                if existing["kind"] != "existing"
                    || existing["name"] != *name
                    || existing["identity"] != json!(identity)
                {
                    return None;
                }
                parent = existing["id"].as_str().map(str::to_owned);
            } else {
                if folders.len() + added.len() >= 128 {
                    return None;
                }
                let id = Uuid::new_v4().to_string();
                added.push(json!({"id":id,"parent":parent,"name":name,"kind":"existing","origin":"base","identity":identity}));
                parent = Some(id);
            }
        }
        folders.extend(added);
        parent
    }

    pub fn add_context(
        &mut self,
        directories: Vec<(Vec<String>, crate::device::mutation::Parents)>,
    ) {
        let Some((probe, _)) = self.sources.first() else {
            return;
        };
        let mut paths = self
            .current_parents
            .values()
            .filter(|path| !path.is_empty())
            .cloned()
            .collect::<Vec<_>>();
        paths.sort();
        paths.dedup();
        let cues = self
            .cards
            .iter()
            .flat_map(|card| {
                ["topic", "semanticType", "nameCue"]
                    .into_iter()
                    .filter_map(|field| card[field].as_str().map(str::to_lowercase))
            })
            .collect::<HashSet<_>>();
        let mut other = directories;
        other.retain(|(path, _)| {
            path.last().is_some_and(|name| {
                let label = name.to_lowercase();
                !label.is_empty()
                    && cues
                        .iter()
                        .any(|cue| !cue.is_empty() && (cue.contains(&label) || label.contains(cue)))
            })
        });
        other.sort_by(|left, right| left.0.cmp(&right.0));
        let mut verified_candidates = paths
            .into_iter()
            .map(|path| (path, None))
            .collect::<Vec<_>>();
        verified_candidates.extend(other.into_iter().map(|(path, proofs)| (path, Some(proofs))));
        let mut model_by_path = HashMap::new();
        for (path, proofs) in verified_candidates {
            if self.locked.len() >= 64 {
                break;
            }
            if path.is_empty()
                || path.len() > 16
                || path.iter().any(|name| name.len() > 64 || private(name))
            {
                continue;
            }
            let missing = (1..=path.len())
                .filter(|&i| !model_by_path.contains_key(&path[..i]))
                .count();
            if self.locked.len() + missing > 64 {
                continue;
            }
            if let Some(proofs) = proofs {
                let names = path.iter().map(String::as_str).collect::<Vec<_>>();
                if probe.folder_proofs(&names).ok().as_ref() != Some(&proofs) {
                    continue;
                }
            }
            for index in 1..=path.len() {
                if model_by_path.contains_key(&path[..index]) {
                    continue;
                }
                let Some(id) = Self::bind_existing(&mut self.frozen, probe, &path[..index]) else {
                    break;
                };
                let alias =
                    if let Some(known) = self.locked.iter().find(|node| node["durable"] == id) {
                        known["id"].as_str().unwrap_or_default().to_owned()
                    } else {
                        let alias = format!("e{}", self.locked.len() + 1);
                        let parent = model_by_path.get(&path[..index - 1]);
                        self.locked
                            .push(json!({"id":alias,"name":path[index-1],"parent":parent,
                        "rule":"Existing folder","durable":id}));
                        alias
                    };
                model_by_path.insert(path[..index].to_vec(), alias);
            }
        }
        for card in &mut self.cards {
            if let Some(path) = card["ref"]
                .as_str()
                .and_then(|alias| self.current_parents.get(alias))
            {
                if path.is_empty() {
                    card["parentRef"] = json!("root");
                } else if let Some(id) = model_by_path.get(path) {
                    card["parentRef"] = json!(id);
                }
            }
        }
    }

    pub async fn inherit(
        &mut self,
        store: &Store,
        workspace: &str,
        base: Uuid,
    ) -> Result<(), &'static str> {
        let saved = store
            .read_organization(workspace.into(), Some(base))
            .await
            .map_err(|_| "persistenceUnavailable")?
            .filter(|v| {
                v["approved"] == true
                    || (v["partial"] == false
                        && v["rows"].as_array().is_some_and(|rows| {
                            rows.iter()
                                .any(|row| row["kind"] == "keep" || row["kind"] == "inherited")
                                && rows.iter().all(|row| {
                                    matches!(
                                        row["kind"].as_str(),
                                        Some("keep" | "held" | "inherited")
                                    )
                                })
                        }))
            })
            .ok_or("planUnknown")?;
        let prior = store
            .organization_base_provenance(base)
            .await
            .map_err(|_| "persistenceUnavailable")?;
        let settled = store
            .settled_organization_members(base)
            .await
            .map_err(|_| "persistenceUnavailable")?;
        let created = store
            .organization_created_folders(base)
            .await
            .map_err(|_| "persistenceUnavailable")?;
        let probe = self.sources.first().map(|(source, _)| source);
        let folder_rows = saved["folders"].as_array().ok_or("invalidPlan")?;
        let by_id = folder_rows
            .iter()
            .filter_map(|f| Some((f["id"].as_str()?, f)))
            .collect::<HashMap<_, _>>();
        let mut ordered = Vec::new();
        for folder in folder_rows {
            let mut parts = vec![folder["name"].as_str().ok_or("invalidPlan")?];
            let mut cursor = folder["parent"].as_str();
            while let Some(id) = cursor {
                if parts.len() == 16 {
                    return Err("invalidPlan");
                }
                let parent = by_id.get(id).ok_or("invalidPlan")?;
                parts.push(parent["name"].as_str().ok_or("invalidPlan")?);
                cursor = parent["parent"].as_str();
            }
            parts.reverse();
            ordered.push((parts, folder));
        }
        ordered.sort_by_key(|(parts, folder)| (parts.len(), folder["id"].as_str()));
        let mut retained = HashSet::new();
        let mut allowed = HashMap::new();
        for (parts, folder) in ordered {
            let id = folder["id"].as_str().ok_or("invalidPlan")?;
            let parent = folder["parent"].as_str();
            if parent.is_some_and(|id| !retained.contains(id)) {
                continue;
            }
            let name = folder["name"].as_str().ok_or("invalidPlan")?;
            let Some(probe) = probe else { continue };
            let Ok(observed) = probe.probe_destination(&parts) else {
                continue;
            };
            let mut copy = folder.clone();
            copy["origin"] = json!("base");
            match observed {
                crate::device::Destination::Directory(identity) => {
                    let matches = if folder["kind"] == "existing" {
                        store
                            .organization_folder_identity(base, id.into())
                            .await
                            .map_err(|_| "persistenceUnavailable")?
                            .is_some_and(|proof| proof == identity)
                    } else {
                        created.get(id).is_some_and(|proof| {
                            probe
                                .folder_proofs(&parts)
                                .ok()
                                .and_then(|mut v| v.pop())
                                .as_ref()
                                == Some(proof)
                        })
                    };
                    if !matches {
                        continue;
                    }
                    copy["kind"] = json!("existing");
                    copy["identity"] = json!(identity);
                }
                crate::device::Destination::Missing => continue,
                _ => continue,
            }
            retained.insert(id);
            self.frozen.push(copy);
            if private(name) || parent.is_some_and(|id| !allowed.contains_key(id)) {
                continue;
            }
            let alias = format!("d{}", allowed.len() + 1);
            self.locked.push(
                json!({"id":alias,"name":name,"parent":parent.and_then(|id|allowed.get(id)),
                "rule":"Previously approved folder","durable":id}),
            );
            allowed.insert(id, alias);
        }
        let mut members = self
            .members
            .iter_mut()
            .map(|member| (member.file.clone(), member))
            .collect::<HashMap<_, _>>();
        let mut protected = HashSet::new();
        for row in saved["rows"].as_array().into_iter().flatten() {
            let keep = saved["partial"] == false
                && matches!(row["kind"].as_str(), Some("keep" | "inherited"));
            if !keep && !matches!(row["decision"].as_str(), Some("accepted" | "rejected")) {
                continue;
            }
            let id = row["file"].as_str().ok_or("invalidPlan")?;
            let Some(member) = members.get_mut(id) else {
                continue;
            };
            let Some((receipt, path)) = prior.get(id) else {
                continue;
            };
            if !member
                .result
                .is_some_and(|result| *receipt == result.to_string())
            {
                continue;
            }
            let relocated =
                row["decision"] == "accepted" && settled.get(id) == Some(&member.version);
            if !relocated {
                if row["decision"] == "accepted" || row["version"] != member.version {
                    continue;
                }
                let observed = self.current_parents.get(&member.alias).map(|parents| {
                    parents
                        .iter()
                        .cloned()
                        .chain([member.name.clone()])
                        .collect::<Vec<_>>()
                });
                let saved_path = path
                    .as_deref()
                    .and_then(|path| serde_json::from_str::<Vec<String>>(path).ok());
                if observed.is_none() || observed != saved_path {
                    continue;
                }
            }
            if row["decision"] == "accepted"
                && row["folder"]
                    .as_str()
                    .is_some_and(|folder| !retained.contains(folder))
            {
                continue;
            }
            let mut inherited = row.clone();
            if relocated || keep {
                inherited["decision"] = json!("pending");
            }
            if relocated {
                inherited["stem"] = Value::Null;
                inherited["useStem"] = json!(false);
            }
            member.inherited = true;
            protected.insert(member.alias.clone());
            self.inherited.push(inherited);
        }
        self.cards.retain(|card| {
            card["ref"]
                .as_str()
                .is_none_or(|id| !protected.contains(id))
        });
        Ok(())
    }
}

impl Prepared {
    fn model_locked(&self) -> Vec<Value> {
        self.locked
            .iter()
            .map(|f| json!({"id":f["id"],"name":f["name"],"parent":f["parent"],"rule":f["rule"]}))
            .collect()
    }
}
