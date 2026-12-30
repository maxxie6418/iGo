//! Enumerate independent subtrees ahead of the index builder, in bounded
//! batches. Drain in a stable order so scheduling cannot change tie-breaks.
use super::{Signal, files};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

struct Group {
    parent: PathBuf,
    items: Vec<(String, bool)>,
}

pub(super) fn walk(
    root: &Path,
    signal: &Signal,
    mut emit: impl FnMut(&Path, &str, bool),
) -> Result<usize, String> {
    // Producers can run ahead of the consumer. Stop directory reads even
    // when the consumer is paused between two batches.
    let cancelled = || {
        while signal.paused.load(Ordering::Acquire) && !signal.stopped() {
            thread::sleep(std::time::Duration::from_millis(60));
        }
        signal.stopped()
    };
    let single = [root.to_owned()];
    let mut dirs = Vec::new();
    let mut skipped = files::scan_filtered(
        &single,
        &signal.excluded,
        false,
        |parent, name, dir| {
            if dir {
                dirs.push(parent.join(name));
            }
            emit(parent, name, dir);
        },
        cancelled,
    )?;
    if dirs.is_empty() {
        return Ok(skipped);
    }
    dirs.sort_unstable();
    let readers = files::reader_count(root);
    if readers > 1 && dirs.len() <= 256 {
        // A single top-level folder (e.g. a checkout collection) can dominate
        // a volume. Split it once more without following a queued link.
        let mut children = Vec::new();
        for dir in dirs {
            if signal.stopped() {
                return Err("扫描已取消".into());
            }
            if !files::can_descend(root, &dir) {
                skipped += 1;
                continue;
            }
            skipped += files::scan_filtered(
                std::slice::from_ref(&dir),
                &signal.excluded,
                false,
                |p, name, folder| {
                    if folder {
                        children.push(p.join(name))
                    }
                    emit(p, name, folder)
                },
                cancelled,
            )
            .unwrap_or(1);
        }
        if children.is_empty() {
            return Ok(skipped);
        }
        children.sort_unstable();
        dirs = children;
    }
    let lanes = dirs.chunks(dirs.len().div_ceil(128)).collect::<Vec<_>>();
    let next = AtomicUsize::new(0);
    let count = readers.min(lanes.len());
    let (send, recv): (Vec<_>, Vec<_>) = lanes
        .iter()
        .map(|_| {
            let (tx, rx) = mpsc::sync_channel::<Vec<Group>>(2);
            (std::sync::Mutex::new(Some(tx)), rx)
        })
        .unzip();
    thread::scope(|scope| {
        let mut tasks = Vec::new();
        for _ in 0..count {
            tasks.push(scope.spawn(|| {
                crate::platform::index_budget::lower_priority();
                let mut missed = 0;
                while !signal.stopped() {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(lane) = lanes.get(i) else { break };
                    let tx = send[i].lock().unwrap().take().unwrap();
                    let mut groups = Vec::<Group>::new();
                    let mut rows = 0;
                    let mut push = |p: &Path, name: &str, is_dir| {
                        if groups.last().is_none_or(|g| g.parent != p) {
                            groups.push(Group {
                                parent: p.to_owned(),
                                items: Vec::new(),
                            });
                        }
                        groups.last_mut().unwrap().items.push((name.into(), is_dir));
                        rows += 1;
                        if rows == 1024 {
                            let _ = tx.send(std::mem::take(&mut groups));
                            rows = 0;
                        }
                    };
                    // A queued path may now be a link, a mount, or a package.
                    // Reopen from its root using the ordinary platform checks.
                    for dir in *lane {
                        if signal.stopped() {
                            break;
                        }
                        let check = files::can_descend(root, dir);
                        if check {
                            missed += files::scan_filtered(
                                std::slice::from_ref(dir),
                                &signal.excluded,
                                true,
                                &mut push,
                                cancelled,
                            )
                            .unwrap_or(1);
                        } else {
                            missed += 1
                        }
                    }
                    if !groups.is_empty() {
                        let _ = tx.send(groups);
                    }
                }
                missed
            }));
        }
        // Drain fixed-size batches in round-robin order. Waiting for an
        // entire large lane here would stall every other producer after 2 Ki rows.
        let mut pending = recv.into_iter();
        let mut active = pending
            .by_ref()
            .take(count)
            .collect::<std::collections::VecDeque<_>>();
        while !signal.stopped()
            && let Some(rx) = active.pop_front()
        {
            match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(batch) => {
                    for group in batch {
                        for (name, folder) in group.items {
                            emit(&group.parent, &name, folder)
                        }
                    }
                    active.push_back(rx);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => active.push_front(rx),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if let Some(other) = pending.next() {
                        active.push_back(other)
                    }
                }
            }
        }
        drop(active);
        drop(pending);
        for task in tasks {
            skipped += task.join().expect("directory worker failed");
        }
    });
    if signal.stopped() {
        Err("扫描已取消".into())
    } else {
        Ok(skipped)
    }
}
