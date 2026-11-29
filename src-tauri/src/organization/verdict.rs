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

#[derive(Default)]
pub struct Gate {
    pending: Mutex<BTreeMap<Uuid, (Candidate, oneshot::Sender<bool>)>>,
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
