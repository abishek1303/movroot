use super::{Error, Result, Store, attempts::settle_attempt, now, runs::Usage};
use crate::inference::file;
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

pub(crate) const CANDIDATE_LIMIT: usize = 48;
const COMPLETE_LIMIT: usize = 24;

// Select one compatible published representation for each current resource. The
// published refs view also resolves verified Apply and Undo relocations.
const CURRENT: &str = "
    FROM files f JOIN workspaces w ON w.id=f.workspace_id
    JOIN file_versions v ON v.file_id=f.id AND v.superseded_at IS NULL
    JOIN analysis_results a ON a.id=(
        SELECT ref.analysis_result_id FROM published_file_result_refs ref
        JOIN analysis_profiles p ON p.id=ref.profile_id
        JOIN analysis_results published ON published.id=ref.analysis_result_id
        WHERE ref.file_version_id=v.id AND p.provider_key=?1 AND p.model_key=?2
          AND p.semantic_schema=?3 AND p.pipeline_revision=?4
        ORDER BY published.published_at DESC, published.id DESC LIMIT 1
    )
    WHERE f.removed_at IS NULL AND v.source_sha256 IS NOT NULL";

const ELIGIBLE: &str = "
    AND json_type(a.semantic_json,'$.sensitivity')='array'
    AND json_array_length(a.semantic_json,'$.sensitivity')=0
    AND NOT EXISTS (
        SELECT 1 FROM organization_members member
        WHERE member.file_id=f.id AND member.disposition='held'
          AND (member.file_version_id=v.id OR member.source_sha256=v.source_sha256)
    )
    AND COALESCE((
        SELECT item.decision FROM organization_members member
        JOIN organization_items item ON item.run_id=member.run_id AND item.member_ordinal=member.ordinal
        JOIN organization_plans plan ON plan.id=item.plan_id
        WHERE member.file_id=f.id AND item.decision IN ('accepted','rejected')
          AND (member.file_version_id=v.id OR member.source_sha256=v.source_sha256)
        ORDER BY plan.created_at DESC, plan.id DESC LIMIT 1
    ), '') <> 'rejected'";

const FIELDS: &str = "f.id,w.id,w.label,f.display_name,f.extension,f.parent_path_json,
    f.parent_proofs_json,f.object_key,v.stat_stamp,v.id,v.source_sha256,a.id,a.semantic_json,a.coverage_json,w.root_key,f.name_key";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Workspace {
    pub(crate) id: Uuid,
    label: String,
}

#[derive(Clone)]
pub(crate) struct Evidence {
    pub id: Uuid,
    pub workspace: Uuid,
    pub label: String,
    pub name: String,
    pub extension: Option<String>,
    pub parents: Vec<String>,
    pub proofs: Vec<Vec<u8>>,
    pub object: Vec<u8>,
    pub stamp: Vec<u8>,
    pub version: Uuid,
    pub digest: [u8; 32],
    pub result: Uuid,
    pub semantic: Value,
    pub coverage: Value,
    pub root_key: Vec<u8>,
    pub name_key: Vec<u8>,
}

fn uuid(row: &Row<'_>, index: usize) -> rusqlite::Result<Uuid> {
    let value: String = row.get(index)?;
    Uuid::parse_str(&value).map_err(|_| rusqlite::Error::InvalidQuery)
}

fn json<T: serde::de::DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    let value: String = row.get(index)?;
    serde_json::from_str(&value).map_err(|_| rusqlite::Error::InvalidQuery)
}

fn evidence(row: &Row<'_>) -> rusqlite::Result<Evidence> {
    Ok(Evidence {
        id: uuid(row, 0)?,
        workspace: uuid(row, 1)?,
        label: row.get(2)?,
        name: row.get(3)?,
        extension: row.get(4)?,
        parents: json(row, 5)?,
        proofs: json(row, 6)?,
        object: row.get(7)?,
        stamp: row.get(8)?,
        version: uuid(row, 9)?,
        digest: row
            .get::<_, Vec<u8>>(10)?
            .try_into()
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        result: uuid(row, 11)?,
        semantic: json(row, 12)?,
        coverage: json(row, 13)?,
        root_key: row.get(14)?,
        name_key: row.get(15)?,
    })
}

fn match_expression(question: &str) -> String {
    const STOP: &[&str] = &[
        "about",
        "are",
        "can",
        "could",
        "did",
        "does",
        "find",
        "file",
        "files",
        "from",
        "have",
        "how",
        "my",
        "please",
        "show",
        "summarize",
        "tell",
        "that",
        "the",
        "this",
        "was",
        "were",
        "what",
        "where",
        "which",
        "with",
        "would",
        "you",
    ];
    let mut terms = Vec::new();
    for word in question.split(|ch: char| !ch.is_alphanumeric()) {
        let word = word.to_lowercase();
        if word.chars().count() < 2
            || word.len() > 96
            || STOP.contains(&word.as_str())
            || terms.contains(&word)
        {
            continue;
        }
        terms.push(word);
        if terms.len() == 18 {
            break;
        }
    }
    for group in [
        &["photo", "picture", "image", "photograph"][..],
        &["concert", "gig", "live music"],
        &["receipt", "invoice", "purchase"],
        &["car", "auto", "vehicle"],
        &["trip", "vacation", "travel"],
        &["notes", "minutes", "memo"],
    ] {
        if group.iter().any(|term| {
            terms
                .iter()
                .any(|word| word == term || word.strip_suffix('s') == Some(*term))
        }) {
            for term in group {
                if !terms.iter().any(|word| word == term) {
                    terms.push((*term).to_owned());
                }
            }
        }
    }
    terms
        .into_iter()
        .map(|term| format!("\"{term}\""))
        .collect::<Vec<_>>()
        .join(" OR ")
}

// Recognize concrete metadata in the question locally. Ordinary content
// phrases still use the lexical and semantic evidence ranking.
const CONTEXT_FILTER: &str = "AND (?5 IS NULL AND ?6 IS NULL AND ?7 IS NULL OR file_id IN (
    SELECT f.id FROM files f JOIN workspaces w ON w.id=f.workspace_id
    WHERE (?5 IS NULL OR lower(f.display_name)=?5)
      AND (?6 IS NULL OR lower(f.extension) IN (SELECT value FROM json_each(?6)))
      AND (?7 IS NULL OR lower(w.label)=?7 OR EXISTS (
        SELECT 1 FROM json_each(f.parent_path_json) p WHERE lower(p.value)=?7
      ))
))";

fn folder_context(words: &[&str]) -> Option<(String, bool)> {
    let marker = words
        .iter()
        .rposition(|word| matches!(*word, "in" | "inside" | "from" | "under"))?;
    let suffix = &words[marker + 1..];
    let end = suffix
        .iter()
        .rposition(|word| word.trim_matches(|ch: char| !ch.is_alphabetic()) == "folder");
    let names = &suffix[..end.unwrap_or(suffix.len())];
    let names = match names {
        ["my" | "the", rest @ ..] => rest,
        names => names,
    };
    let label = names.join(" ");
    let label = label.trim_matches(['"', '\'', '“', '”', '.', '?', '!', ',']);
    let explicit = end.is_some();
    (!label.is_empty()
        && label.len() <= 255
        && (explicit || (words[marker] != "from" && names.len() <= 4)))
        .then(|| (label.to_owned(), explicit))
}

struct QuestionContext {
    filename: Option<String>,
    types: Option<String>,
    folder: Option<(String, bool)>,
}

fn question_context(question: &str) -> QuestionContext {
    const TYPES: &[(&[&str], &[&str])] = &[
        (&["pdf", "pdfs"], &["pdf"]),
        (&["jpg", "jpeg", "jpegs"], &["jpg", "jpeg"]),
        (&["png", "pngs"], &["png"]),
        (&["csv", "csvs"], &["csv"]),
        (&["xls"], &["xls"]),
        (&["ods"], &["ods"]),
        (&["txt"], &["txt"]),
        (&["xlsx"], &["xlsx"]),
        (
            &["spreadsheet", "spreadsheets"],
            &["csv", "xls", "xlsx", "ods"],
        ),
        (&["docx"], &["docx"]),
        (&["pptx"], &["pptx"]),
        (&["markdown"], &["md", "markdown"]),
        (&["webp"], &["webp"]),
        (&["gif", "gifs"], &["gif"]),
        (&["mp4"], &["mp4"]),
        (&["mp3"], &["mp3"]),
    ];
    let question = question.to_lowercase();
    let words: Vec<&str> = question.split_whitespace().collect();
    let filename = question
        .split(['"', '“', '”'])
        .enumerate()
        .filter(|(index, _)| index % 2 == 1)
        .map(|(_, quote)| quote.trim())
        .chain(words.iter().map(|word| {
            word.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '.')
                .trim_end_matches('.')
        }))
        .find(|name| {
            name.rsplit_once('.').is_some_and(|(base, suffix)| {
                !base.is_empty()
                    && TYPES
                        .iter()
                        .any(|(_, extensions)| extensions.contains(&suffix))
            })
        });
    let types: Vec<&str> = question
        .split(|ch: char| !ch.is_alphanumeric())
        .flat_map(|word| {
            TYPES
                .iter()
                .filter(move |(aliases, _)| aliases.contains(&word))
        })
        .flat_map(|(_, extensions)| extensions.iter().copied())
        .collect();
    QuestionContext {
        filename: filename.map(str::to_owned),
        types: (!types.is_empty() && filename.is_none())
            .then(|| serde_json::json!(types).to_string()),
        folder: folder_context(&words),
    }
}

fn rebuild(db: &rusqlite::Connection) -> Result<()> {
    if !db.query_row("SELECT dirty FROM search_index_stamp", [], |row| {
        row.get::<_, bool>(0)
    })? {
        return Ok(());
    }
    db.execute("DELETE FROM search_catalog", [])?;
    db.execute(&format!("INSERT INTO search_catalog(file_id,workspace_id,name,location,evidence)
        SELECT f.id,w.id,f.display_name,concat_ws(' ',w.label,f.parent_path_json,f.extension),
          concat_ws(' ', json_extract(a.semantic_json,'$.semanticType'), json_extract(a.semantic_json,'$.summary'),
            json_extract(a.semantic_json,'$.topic'), json_extract(a.semantic_json,'$.likelyPurpose'),
            json_extract(a.semantic_json,'$.tags'), json_extract(a.semantic_json,'$.observations'),
            json_extract(a.semantic_json,'$.entities'))
        {CURRENT} {ELIGIBLE} AND {}", super::library::VISIBLE), profile())?;
    db.execute("UPDATE search_index_stamp SET dirty=0", [])?;
    Ok(())
}

pub(super) fn profile() -> [&'static dyn rusqlite::ToSql; 4] {
    [
        &file::PROVIDER,
        &file::CONFIG.model,
        &file::CONFIG.name,
        &file::CONFIG.pipeline_revision,
    ]
}

impl Store {
    pub(crate) async fn search_root(&self, id: Uuid) -> Result<Option<Vec<u8>>> {
        self.read(move |db| {
            Ok(db
                .query_row(
                    "SELECT root_key FROM workspaces WHERE id=?1",
                    [id.to_string()],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .await
    }

    pub(crate) async fn search_workspaces(&self) -> Result<Vec<Workspace>> {
        self.read(|db| {
            let mut query = db.prepare(&format!(
                "SELECT workspace.id,workspace.label FROM workspaces workspace
                WHERE EXISTS (SELECT 1 {CURRENT} {ELIGIBLE} AND w.id=workspace.id)
                ORDER BY workspace.last_opened_at DESC,workspace.id"
            ))?;
            Ok(query
                .query_map(profile(), |row| {
                    Ok(Workspace {
                        id: uuid(row, 0)?,
                        label: row.get(1)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    #[cfg(test)]
    pub(crate) async fn search_candidates(
        &self,
        workspace: Option<Uuid>,
        question: &str,
    ) -> Result<Vec<Evidence>> {
        self.scoped_search_candidates(workspace, question, None)
            .await
    }

    pub(crate) async fn scoped_search_candidates(
        &self,
        workspace: Option<Uuid>,
        question: &str,
        picked_objects: Option<Vec<String>>,
    ) -> Result<Vec<Evidence>> {
        let picked = picked_objects.map(|keys| serde_json::json!(keys).to_string());
        let expression = match_expression(question);
        let QuestionContext {
            filename,
            types,
            folder,
        } = question_context(question);
        let scope = workspace.map(|id| id.to_string());
        self.write(move |db| {
            rebuild(db)?;
            let folder = match folder {
                Some((label, false)) => {
                    let known: bool = db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM workspaces WHERE lower(label)=?1)
                             OR EXISTS(SELECT 1 FROM files f, json_each(f.parent_path_json) p
                                       WHERE f.removed_at IS NULL AND lower(p.value)=?1)",
                        [&label],
                        |row| row.get(0),
                    )?;
                    known.then_some(label)
                }
                other => other.map(|(label, _)| label),
            };
            let filter = format!("(?2 IS NULL OR workspace_id=?2)
                AND (?4 IS NULL OR file_id IN (
                    SELECT id FROM files WHERE workspace_id=?2 AND hex(object_key) IN (SELECT value FROM json_each(?4))
                )) {CONTEXT_FILTER}");
            let mut small = db.prepare(&format!(
                "SELECT file_id FROM search_catalog WHERE ?1 IS NOT NULL AND {filter} LIMIT ?3"
            ))?;
            let mut ids = small
                .query_map(params![expression, scope, (COMPLETE_LIMIT + 1) as i64, picked, filename, types, folder], |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if ids.len() > COMPLETE_LIMIT {
                if expression.is_empty() {
                    return Ok(Vec::new());
                }
                let mut ranked = db.prepare(&format!(
                    "SELECT file_id FROM search_catalog WHERE search_catalog MATCH ?1 AND {filter}
                    ORDER BY bm25(search_catalog,0,0,2,1,4),rowid LIMIT ?3",
                ))?;
                ids = ranked
                    .query_map(params![expression, scope, CANDIDATE_LIMIT as i64, picked, filename, types, folder], |row| {
                        row.get(0)
                    })?
                    .collect::<rusqlite::Result<_>>()?;
            }
            let mut detail =
                db.prepare(&format!("SELECT {FIELDS} {CURRENT} {ELIGIBLE} AND {visible} AND f.id=?5", visible=super::library::VISIBLE))?;
            let [provider, model, schema, pipeline] = profile();
            let mut items = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(item) = detail
                    .query_row([provider, model, schema, pipeline, &id], evidence)
                    .optional()?
                {
                    items.push(item);
                }
            }
            Ok(items)
        })
        .await
    }

    pub(crate) async fn search_file(
        &self,
        id: Uuid,
        version: Uuid,
        result: Uuid,
    ) -> Result<Option<Evidence>> {
        self.current_file(id, version, result, true).await
    }

    pub(crate) async fn current_file(
        &self,
        id: Uuid,
        version: Uuid,
        result: Uuid,
        eligible: bool,
    ) -> Result<Option<Evidence>> {
        self.read(move |db| {
            let [provider, model, schema, pipeline] = profile();
            let policy = if eligible { ELIGIBLE } else { "" };
            Ok(db
                .query_row(
                    &format!(
                        "SELECT {FIELDS} {CURRENT} {policy} AND {visible} AND f.id=?5 AND v.id=?6 AND a.id=?7", visible=super::library::VISIBLE
                    ),
                    [
                        provider,
                        model,
                        schema,
                        pipeline,
                        &id.to_string(),
                        &version.to_string(),
                        &result.to_string(),
                    ],
                    evidence,
                )
                .optional()?)
        })
        .await
    }

    pub(crate) async fn reserve_search(
        &self,
        reserve: i64,
        allowance: Option<i64>,
    ) -> Result<Option<Uuid>> {
        let process = self.process.to_string();
        let write_failed = self.write_failed.clone();
        self.write(move |db| {
            if write_failed.load(std::sync::atomic::Ordering::Acquire) { return Err(Error::Unavailable); }
            let release_limit: i64 = db.query_row(
                "SELECT spending_limit FROM release_preferences", [], |row| row.get(0))?;
            let limit = [allowance.unwrap_or(0), release_limit].into_iter()
                .filter(|value| *value > 0).min().unwrap_or(i64::MAX);
            let shared: i64 = db.query_row("SELECT coalesce((SELECT sum(amount) FROM admission_estimates WHERE ?2 OR process_id=?1),0)
                +(SELECT amount FROM admission_outstanding)", params![process,release_limit > 0], |row| row.get(0))?;
            if shared.checked_add(reserve).is_none_or(|amount| amount > limit) { return Ok(None); }
            let id = Uuid::new_v4();
            db.execute("INSERT INTO inference_attempts(id,search_process_id,attempt_no,transport_state,accounting_state,reserve_nanos,reserved_at,pricing_revision)
                VALUES (?1,?2,1,'reserved','outstanding',?3,?4,?5)",
                params![id.to_string(),process,reserve,now(),file::PRICING.checked_on])?;
            Ok(Some(id))
        }).await
    }

    pub(crate) async fn settle_search(
        &self,
        attempt: Uuid,
        sent: bool,
        failure: Option<&'static str>,
        usage: Option<Usage>,
    ) -> Result<()> {
        self.write(move |db| {
            if !settle_attempt(
                db,
                &attempt.to_string(),
                now(),
                sent,
                failure,
                usage.as_ref(),
            )? {
                return Err(Error::Unavailable);
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::persistence::{MIGRATIONS, migrate, tests::Directory};
    use serde_json::json;
    use std::path::Path;

    pub(crate) fn semantic(summary: &str, topic: &str) -> Value {
        json!({"presentation":"document","semanticType":"Project reference","summary":summary,
            "topic":topic,"likelyPurpose":null,"tags":[],"entities":[],"observations":[],
            "uncertainty":[],"suggestedStem":null,"sensitivity":[]})
    }

    pub(crate) fn seed(
        db: &rusqlite::Connection,
        workspace: &str,
        records: &[(String, [u8; 32], Value)],
    ) -> Result<()> {
        let run = Uuid::new_v4().to_string();
        db.execute(
            "INSERT OR IGNORE INTO analysis_profiles VALUES ('search-fixture',?1,?2,?3,?4)",
            profile(),
        )?;
        db.execute("INSERT INTO analysis_runs(id,workspace_id,profile_id,process_id,state,budget_nanos,requested_image_mode,started_at,finished_at)
            VALUES (?1,?2,'search-fixture','fixture-process','completed',10000000,'prepared',1,2)",params![run,workspace])?;
        let mut digest =
            db.prepare_cached("UPDATE file_versions SET source_sha256=?2 WHERE id=?1")?;
        let mut item = db.prepare_cached(
            "INSERT INTO analysis_run_items(id,run_id,file_version_id,ordinal,representation,state)
            VALUES (?1,?2,?3,?4,'standard','succeeded')",
        )?;
        let mut attempt = db.prepare_cached("INSERT INTO inference_attempts(id,run_item_id,attempt_no,transport_state,accounting_state,reserve_nanos,input_tokens,output_tokens,estimated_nanos,pricing_revision,reserved_at)
            VALUES (?1,?2,1,'reply','reconciled',1,0,0,0,'test',1)")?;
        let mut result = db.prepare_cached("INSERT INTO analysis_results VALUES (?1,?2,'search-fixture','standard',?3,'published','text',?4,?5,1,2)")?;
        for (i, (version, hash, semantic)) in records.iter().enumerate() {
            let item_id = Uuid::new_v4().to_string();
            let attempt_id = Uuid::new_v4().to_string();
            digest.execute(params![version, hash.as_slice()])?;
            item.execute(params![item_id, run, version, i as i64])?;
            attempt.execute(params![attempt_id, item_id])?;
            result.execute(params![
                Uuid::new_v4().to_string(),
                version,
                attempt_id,
                "{\"kind\":\"text\",\"sourceBytes\":20,\"coveredBytes\":20}",
                semantic.to_string()
            ])?;
        }
        Ok(())
    }

    pub(crate) fn populated_v10(directory: &Path, total: usize, data: Vec<Value>) -> (Uuid, Uuid) {
        std::fs::create_dir_all(directory).unwrap();
        let mut db = rusqlite::Connection::open(directory.join("movroot.sqlite3")).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        migrate(&mut db, &MIGRATIONS[..10]).unwrap();
        let db = db.transaction().unwrap();
        let workspaces = [Uuid::new_v4(), Uuid::new_v4()];
        for (index, workspace) in workspaces.iter().enumerate() {
            db.execute(
                "INSERT INTO workspaces(id,root_key,label,created_at,last_opened_at)
                        VALUES (?1,?2,?3,1,1)",
                params![
                    workspace.to_string(),
                    vec![index as u8],
                    format!("Workspace {index}")
                ],
            )
            .unwrap();
        }
        let mut records = [Vec::new(), Vec::new()];
        for (i, semantic) in data
            .into_iter()
            .chain(std::iter::repeat_with(|| {
                semantic("General engineering checklist", "project")
            }))
            .take(total)
            .enumerate()
        {
            let group = i % 2;
            let id = Uuid::new_v4().to_string();
            let version = Uuid::new_v4().to_string();
            let name = format!("record-{i:05}.txt");
            db.prepare_cached("INSERT INTO files(id,workspace_id,object_key,name_key,display_name,extension,parent_path_json,last_seen_at)
                VALUES (?1,?2,?3,?4,?5,'txt',?6,1)").unwrap().execute(params![id,workspaces[group].to_string(),
                i.to_le_bytes().as_slice(),name.as_bytes(),name,json!([format!("Folder {group}")]).to_string()]).unwrap();
            db.prepare_cached("INSERT INTO file_versions(id,file_id,revision,stat_stamp,preparation_suffix,observed_at)
                VALUES (?1,?2,1,X'01','txt',1)").unwrap().execute(params![version,id]).unwrap();
            records[group].push((version, [1; 32], semantic));
        }
        for (workspace, records) in workspaces.iter().zip(records) {
            seed(&db, &workspace.to_string(), &records).unwrap();
        }
        db.commit().unwrap();
        (workspaces[0], workspaces[1])
    }

    #[test]
    fn natural_context_narrows_even_a_small_catalog() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            populated_v10(&directory.0, 8, Vec::new());
            let store = Store::start(&directory.0).unwrap();
            store.write(|db| {
                db.execute("UPDATE files SET display_name='Quarterly report.pdf', extension='pdf' WHERE display_name='record-00001.txt'", [])?;
                Ok(())
            }).await.unwrap();

            for question in [
                "Summarize “Quarterly report.pdf”.",
                "Show the PDFs in my Folder 1 folder",
                "Show the PDF in Folder 1?",
            ] {
                let found = store.search_candidates(None, question).await.unwrap();
                assert_eq!(found.len(), 1, "{question}");
                assert_eq!(found[0].name, "Quarterly report.pdf");
            }
            let folder = store
                .search_candidates(None, "Find notes inside the Workspace 0 folder")
                .await
                .unwrap();
            assert_eq!(folder.len(), 4);
            assert!(folder.iter().all(|file| file.label == "Workspace 0"));
            assert!(
                store
                    .search_candidates(None, "Find PDFs in my Folder 0 folder")
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(
                store
                    .search_candidates(None, "Summarize project notes")
                    .await
                    .unwrap()
                    .len(),
                8
            );
        });
    }

    #[test]
    fn search_upgrades_populated_catalog_and_bounds_semantic_retrieval() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            let mut private = semantic("Red apple screenshot, sensitive corpus row", "photo");
            private["sensitivity"] = json!(["financial"]);
            let (first, second) = populated_v10(
                &directory.0,
                10_000,
                vec![
                    semantic("Photograph of a glossy red apple", "fruit"),
                    semantic("Auto insurance policy for a compact vehicle", "insurance"),
                    private,
                    semantic("Red apple orchard itinerary", "fruit"),
                ],
            );
            let store = Store::start(&directory.0).unwrap();
            assert_eq!(store.search_workspaces().await.unwrap().len(), 2);
            let start = std::time::Instant::now();
            let apples = store
                .search_candidates(None, "Find the picture of a red apple")
                .await
                .unwrap();
            eprintln!(
                "10,000-file Search index build and lookup: {:?}",
                start.elapsed()
            );
            let selected_object: String = apples[0]
                .object
                .iter()
                .map(|byte| format!("{byte:02X}"))
                .collect();
            let selected = store
                .scoped_search_candidates(
                    Some(first),
                    "project checklist",
                    Some(vec![selected_object]),
                )
                .await
                .unwrap();
            assert_eq!(selected.len(), 1);
            assert_eq!(selected[0].id, apples[0].id);
            assert_eq!(apples.len(), 2);
            assert_eq!(apples[0].name, "record-00000.txt");
            assert!(apples.iter().any(|row| row.workspace == first));
            assert!(apples.iter().any(|row| row.workspace == second));
            assert!(apples.iter().all(|row| !row.name.contains("apple")));
            assert_eq!(
                store
                    .search_candidates(Some(first), "red apple")
                    .await
                    .unwrap()
                    .len(),
                1
            );
            let cars = store
                .search_candidates(None, "Where is my car insurance?")
                .await
                .unwrap();
            assert_eq!(cars.len(), 1);
            assert_eq!(cars[0].name, "record-00001.txt");
            assert!(
                store
                    .search_candidates(None, "unicorn ultraviolet")
                    .await
                    .unwrap()
                    .is_empty()
            );
            let start = std::time::Instant::now();
            assert_eq!(
                store
                    .search_candidates(None, "project checklist")
                    .await
                    .unwrap()
                    .len(),
                CANDIDATE_LIMIT
            );
            eprintln!("10,000-file warm, high-match query: {:?}", start.elapsed());
            let version = apples[0].version.to_string();
            store
                .write(move |db| {
                    db.execute(
                        "UPDATE file_versions SET superseded_at=2 WHERE id=?1",
                        [version],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
            assert!(
                store
                    .search_candidates(Some(first), "red apple")
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert!(
                store
                    .search_file(apples[0].id, apples[0].version, apples[0].result)
                    .await
                    .unwrap()
                    .is_none()
            );
        });
    }
}
