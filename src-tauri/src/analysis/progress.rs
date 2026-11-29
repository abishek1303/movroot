use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Binding {
    pub session_id: Uuid,
    pub scope_id: Uuid,
    pub listing_generation: Uuid,
    pub run_id: Uuid,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Change {
    sequence: u32,
    pub file_id: Uuid,
    pub state: &'static str,
    pub entry: Option<Value>,
    pub error: Option<&'static str>,
    pub receipt: Option<Uuid>,
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Value>,
}

#[derive(Default)]
pub(crate) struct Progress {
    sequence: u32,
    latest: HashMap<Uuid, u32>,
    changes: BTreeMap<u32, Change>,
    counts: BTreeMap<&'static str, usize>,
}

impl Change {
    pub fn new(file_id: Uuid, state: &'static str) -> Self {
        Self {
            sequence: 0,
            file_id,
            state,
            entry: None,
            error: None,
            receipt: None,
            result: None,
            metrics: None,
        }
    }
}

impl Progress {
    pub fn record(&mut self, mut row: Change) {
        self.sequence += 1;
        row.sequence = self.sequence;
        if let Some(old) = self.latest.insert(row.file_id, self.sequence) {
            let previous = self.changes.remove(&old).expect("latest indexed");
            *self
                .counts
                .get_mut(previous.state)
                .expect("counted prior state") -= 1;
            if row.entry.is_none() {
                row.entry = previous.entry;
            }
        }
        *self.counts.entry(row.state).or_default() += 1;
        self.changes.insert(self.sequence, row);
    }

    pub fn page(&self, after: u32, bytes_available: usize) -> (Vec<Change>, u32) {
        let mut bytes = 0;
        let mut rows = Vec::new();
        let mut cursor = after.min(self.sequence);
        for (&sequence, row) in self.changes.range((
            std::ops::Bound::Excluded(cursor),
            std::ops::Bound::Unbounded,
        )) {
            bytes += serde_json::to_vec(row).expect("serializable change").len() + 1;
            if rows.len() == 64 || bytes > bytes_available {
                return (rows, cursor);
            }
            rows.push(row.clone());
            cursor = sequence;
        }
        (rows, self.sequence)
    }

    pub fn counts(&self) -> BTreeMap<&'static str, usize> {
        self.counts.clone()
    }

    pub fn high_water(&self) -> u32 {
        self.sequence
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_and_superseding_rows_preserve_terminal_updates() {
        let mut progress = Progress::default();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        progress.record(Change::new(a, "ready"));
        let (_, cursor) = progress.page(0, 4096);
        progress.record(Change::new(b, "ready"));
        progress.record(Change::new(a, "succeeded"));
        let (rows, replay) = progress.page(cursor, 4096);
        assert_eq!(
            rows.iter().map(|row| row.file_id).collect::<Vec<_>>(),
            [b, a]
        );
        assert_eq!(progress.page(cursor, 4096).1, replay);
        assert_eq!(replay, progress.high_water());
    }
}

pub(crate) fn project(mut value: Value) -> Value {
    let object = value.as_object_mut().expect("validated semantic object");
    for key in ["observations", "tags", "entities", "sensitivity"] {
        object.insert(key.to_owned(), Value::Array(Vec::new()));
    }
    for key in ["topic", "likelyPurpose"] {
        object.insert(key.to_owned(), Value::Null);
    }
    if let Some(Value::Array(uncertainty)) = object.get_mut("uncertainty")
        && !uncertainty.is_empty()
    {
        *uncertainty = vec![Value::String("Uncertain classification".into())];
    }
    if let Some(Value::String(summary)) = object.get_mut("summary") {
        let normalized = summary
            .trim_matches(|ch: char| {
                matches!(
                    ch, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' |
                    '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' |
                    '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
                )
            })
            .to_owned();
        *summary = normalized;
        let mut units = 0;
        let end = summary
            .char_indices()
            .find_map(|(index, ch)| {
                units += ch.len_utf16();
                (units > 512).then_some(index)
            })
            .unwrap_or(summary.len());
        summary.truncate(end);
    }
    value
}
