use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, sync::Mutex};
use tokio::sync::oneshot;
use uuid::Uuid;

#[derive(Clone, Serialize)]
pub struct Candidate {
    pub receipt: Uuid,
    pub schema: &'static str,
    pub value: Value,
}

#[derive(Clone, Serialize)]
pub struct PreviewFolder {
    pub id: String,
    pub parent: Option<String>,
    pub name: String,
    pub proposed: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAssignment {
    pub file_id: Uuid,
    pub folder: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Preview {
    Folders { folders: Vec<PreviewFolder> },
    Assignments { assignments: Vec<PreviewAssignment> },
}

#[derive(Default, Serialize)]
pub struct Updates {
    pub candidate: Option<Candidate>,
    pub preview: Vec<Preview>,
}

#[derive(Default)]
pub struct Gate {
    pending: Mutex<BTreeMap<Uuid, (Candidate, oneshot::Sender<bool>)>>,
    preview: Mutex<Vec<Preview>>,
}

impl Gate {
    pub fn offer(&self, candidate: Candidate) -> oneshot::Receiver<bool> {
        let (reply, result) = oneshot::channel();
        self.pending
            .lock()
            .unwrap()
            .insert(candidate.receipt, (candidate, reply));
        result
    }

    pub fn candidate(&self) -> Option<Candidate> {
        self.pending
            .lock()
            .unwrap()
            .values()
            .next()
            .map(|(candidate, _)| candidate.clone())
    }

    pub fn show(&self, update: Preview) {
        self.preview.lock().unwrap().push(update);
    }

    pub fn updates(&self, cursor: usize) -> Updates {
        Updates {
            candidate: self.candidate(),
            preview: self
                .preview
                .lock()
                .unwrap()
                .iter()
                .skip(cursor)
                .take(8)
                .cloned()
                .collect(),
        }
    }

    pub fn verdict(&self, receipt: Uuid, accepted: bool) -> bool {
        self.pending
            .lock()
            .unwrap()
            .remove(&receipt)
            .is_some_and(|(_, result)| result.send(accepted).is_ok())
    }

    pub fn discard(&self, receipt: Uuid) {
        self.pending.lock().unwrap().remove(&receipt);
    }
}
