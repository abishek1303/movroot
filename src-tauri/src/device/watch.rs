use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct LibraryWatch {
    watcher: Mutex<Option<Active>>,
    dirty: Arc<Mutex<Option<Instant>>>,
}

struct Active {
    locations: BTreeMap<PathBuf, bool>,
    _watcher: RecommendedWatcher,
}

impl LibraryWatch {
    pub(crate) fn refresh(&self, sources: Vec<crate::persistence::library::Reopen>) {
        let mut roots = BTreeMap::new();
        for source in sources {
            if let Ok((path, recursive)) = super::DeviceState::library_watch_path(&source) {
                roots
                    .entry(path)
                    .and_modify(|current| *current |= recursive)
                    .or_insert(recursive);
            }
        }
        let mut active = self.watcher.lock().unwrap();
        if active
            .as_ref()
            .is_some_and(|active| active.locations == roots)
        {
            return;
        }
        if roots.is_empty() {
            *active = None;
            return;
        }
        let dirty = self.dirty.clone();
        let Ok(mut watcher) =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if event.as_ref().is_err()
                    || event.is_ok_and(|event| {
                        event.need_rescan()
                            || matches!(
                                event.kind,
                                notify::EventKind::Create(_)
                                    | notify::EventKind::Modify(_)
                                    | notify::EventKind::Remove(_)
                                    | notify::EventKind::Any
                                    | notify::EventKind::Other
                            )
                    })
                {
                    dirty.lock().unwrap().get_or_insert_with(Instant::now);
                }
            })
        else {
            return;
        };
        roots.retain(|path, recursive| {
            watcher
                .watch(
                    path,
                    if *recursive {
                        RecursiveMode::Recursive
                    } else {
                        RecursiveMode::NonRecursive
                    },
                )
                .is_ok()
        });
        *active = Some(Active {
            locations: roots,
            _watcher: watcher,
        });
    }

    pub(crate) fn take_changes(&self) -> bool {
        let mut dirty = self.dirty.lock().unwrap();
        if dirty.is_some_and(|event| event.elapsed() >= Duration::from_secs(1)) {
            *dirty = None;
            true
        } else {
            false
        }
    }
}
