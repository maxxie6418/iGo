use super::*;

// Cache only small lists of rank masks for unchanged segments. Never cache
// paths, permissions, file identities or the result of a filesystem check.
pub(super) struct Recent {
    text: Box<str>,
    scope: FileScope,
    masks: Vec<(u32, u64, u8)>,
}

#[derive(Default)]
struct Top<'a> {
    buckets: [Vec<(&'a Index, u32)>; 20],
    overflow: [bool; 20],
    count: usize,
    limit: usize,
}

impl<'a> Top<'a> {
    fn collect(&mut self, db: &'a Index, q: &Query, cancel: &impl Fn() -> bool) -> Option<()> {
        db.collect(q, cancel, |base, mask, rank| {
            self.record(db, base, mask, rank);
            Some(())
        })
    }
    fn collect_recent(
        &mut self,
        db: &'a Index,
        q: &Query,
        text: &str,
        cancel: &impl Fn() -> bool,
    ) -> Option<()> {
        if cancel() {
            return None;
        }
        if db.len() < 4096 || text.len() > 128 {
            return self.collect(db, q, cancel);
        }
        if let Some(hit) = db
            .recent
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.scope == q.scope && &*r.text == text)
        {
            for &(base, mask, rank) in &hit.masks {
                self.record(db, base as usize, mask, rank as usize);
            }
            return Some(());
        }
        let mut masks = Vec::new();
        db.collect(q, cancel, |base, mask, rank| {
            if mask != 0 && masks.len() <= 128 {
                masks.push((base as u32, mask, rank as u8));
            }
            self.record(db, base, mask, rank);
            Some(())
        })?;
        if masks.len() <= 128 {
            let mut recent = db.recent.lock().unwrap();
            if recent.len() >= 6 {
                recent.pop_front();
            }
            recent.push_back(Recent {
                text: text.into(),
                scope: q.scope,
                masks,
            });
        }
        Some(())
    }

    fn record(&mut self, db: &'a Index, base: usize, mut mask: u64, rank: usize) {
        self.count += mask.count_ones() as usize;
        let bucket = &mut self.buckets[rank];
        while mask != 0 && bucket.len() < self.limit {
            bucket.push((db, (base + mask.trailing_zeros() as usize) as u32));
            mask &= mask - 1;
        }
        self.overflow[rank] |= mask != 0;
    }
}

struct Query {
    path: String,
    leaf: String,
    words: Vec<String>,
    extension: Option<String>,
    suffix: Option<usize>,
    scope: FileScope,
    attached_extension: bool,
}

impl Query {
    fn new(text: &str, scope: impl Into<FileScope>) -> Self {
        let scope = scope.into();
        let mut path = String::new();
        let leaf = match text.trim().rsplit_once(['/', '\\', '／', '＼']) {
            Some((p, l)) => {
                fold(p, &mut path);
                l
            }
            None => text,
        };
        let mut leaf_folded = String::new();
        fold(leaf, &mut leaf_folded);
        let ext = leaf_folded.rsplit_once('.').map(|(_, e)| e).filter(|e| {
            scope != FileScope::Folders
                && (1..=16).contains(&e.len())
                && e.bytes().all(|b| b.is_ascii_alphanumeric())
        });
        let mut words = Vec::new();
        for part in leaf.split_whitespace() {
            let mut s = String::new();
            fold(part, &mut s);
            words.push(s);
        }
        let mut attached_extension = false;
        if let Some(e) = ext
            && let Some(last) = words.last_mut()
            && let Some((base, suffix)) = last.rsplit_once('.')
            && suffix == e
        {
            attached_extension = !base.is_empty();
            last.truncate(base.len());
        }
        words.retain(|w| !w.is_empty());
        let suffix = ext.and_then(|e| COMMON.iter().position(|&s| s == e));
        let extension = ext.map(str::to_owned);
        Self {
            path,
            leaf: leaf_folded,
            words,
            extension,
            suffix,
            scope,
            attached_extension,
        }
    }
}

fn exact(name: &str, term: &str, folder: bool) -> bool {
    name == term || !folder && stem(name, false) == term
}

fn alias_rank((full, initials): (&str, &str), word: &str) -> usize {
    if full == word || initials == word {
        8
    } else if full.starts_with(word) || initials.starts_with(word) {
        5
    } else if full.contains(word) || initials.contains(word) {
        4
    } else {
        0
    }
}

// Only the parent match changes between directory groups. Classify each
// normalized word once, including after stripping an attached extension.
struct Word<'a> {
    text: &'a str,
    mask: u64,
    phonetic: bool,
    inherited: bool,
}

impl<'a> Word<'a> {
    fn new(text: &'a str) -> Self {
        // Reading keys omit punctuation. A number such as 2026 must not
        // match 2022-026 in that key. Keep mixed initials like bg2026.
        let phonetic = text.len() >= 2
            && text.bytes().all(|b| b.is_ascii_alphanumeric())
            && text.bytes().any(|b| b.is_ascii_alphabetic());
        Self {
            text,
            mask: signature(text),
            phonetic,
            inherited: false,
        }
    }
}

impl Index {
    fn pair_at(&self, i: usize) -> Option<(&str, &str)> {
        let block = &self.blocks[i / 64];
        let mask = block.planes[PHONETIC];
        let bit = 1u64 << (i % 64);
        if mask & bit == 0 {
            return None;
        }
        let key = &self.keys[block.key_base as usize + (mask & (bit - 1)).count_ones() as usize];
        let begin = key.at as usize;
        let mid = begin + key.full as usize;
        Some((
            &self.readings[begin..mid],
            &self.readings[mid..mid + key.initials as usize],
        ))
    }

    fn collect(
        &self,
        q: &Query,
        cancel: &impl Fn() -> bool,
        mut record: impl FnMut(usize, u64, usize) -> Option<()>,
    ) -> Option<()> {
        let mut scratch = String::new();
        let mut parent = String::new();
        let mut pair = Pair::default();
        let mut start = 0;
        let mut words: Vec<_> = q.words.iter().map(|w| Word::new(w)).collect();
        let phonetic_query = words.iter().any(|w| w.phonetic);
        for group in &self.groups {
            if cancel() {
                return None;
            }
            let end = group.end as usize;
            let prefix = self
                .prefixes
                .get(group.prefix as usize)
                .map_or("", Box::as_ref);
            if !q.path.is_empty() {
                parent.clear();
                parent.push_str(prefix);
                parent.push_str(&group.folded);
                if !parent.contains(&q.path) {
                    start = end;
                    continue;
                }
            }
            let cold = group.cold && q.path.is_empty();
            let bucket = |score: usize| 2 * score + usize::from(!cold || score == 9);
            let mut needed = 0;
            for (j, w) in words.iter_mut().enumerate() {
                // "report.pdf" needs report in the name. "report .pdf"
                // deliberately allows report to be a directory token.
                w.inherited =
                    !(q.attached_extension && j + 1 == q.words.len() && q.path.is_empty())
                        && (group.folded.contains(w.text) || prefix.contains(w.text));
                if !w.inherited || (q.words.len() == 1 && q.extension.is_none()) {
                    needed |= w.mask;
                }
            }
            let all = words.len() == 1 && words[0].inherited && q.extension.is_none();
            while start < end {
                let base = start / 64 * 64;
                if base.is_multiple_of(1024) && cancel() {
                    return None;
                }
                let block = &self.blocks[base / 64];
                let n = (end - start).min(64 - start % 64);
                let mut mask = (u64::MAX >> (64 - n)) << (start % 64);
                start += n;
                let dirs = block.planes[DIRECTORY];
                // Narrow before ranking or truncating, including inherited
                // parent matches and bucket refill after a failed check.
                mask &= match q.scope {
                    FileScope::All => u64::MAX,
                    FileScope::Folders => dirs,
                    scope => block.planes[CATEGORY + scope as usize - FileScope::Pdf as usize],
                };
                if mask == 0 {
                    continue;
                }
                if let Some(ext) = q.suffix {
                    mask &= block.planes[SUFFIX + ext] | if words.is_empty() { 0 } else { dirs };
                }
                if words.is_empty() && (q.extension.is_none() || q.suffix.is_some()) {
                    record(base, mask, bucket(1))?;
                    continue;
                }
                // A path token can cover the entire parent run. Rank better
                // title matches first and count the remainder by whole words.
                let mut fallback = if all { mask } else { 0 };
                for plane in bits(needed) {
                    mask &= block.planes[plane];
                    if mask == 0 {
                        break;
                    }
                }
                for offset in bits(mask) {
                    let i = base + offset;
                    let bit = 1 << offset;
                    let dir = dirs & bit != 0;
                    let raw = self.name(i);
                    let name = if block.planes[FOLDED] & bit != 0 {
                        fold(raw, &mut scratch);
                        scratch.as_str()
                    } else {
                        raw
                    };
                    if let Some(ext) = &q.extension {
                        if dir {
                            if !words.is_empty() && name.contains(&q.leaf) {
                                record(base, bit, bucket(if name == q.leaf { 9 } else { 6 }))?;
                            }
                            continue;
                        }
                        if name.rsplit_once('.').map(|(_, e)| e) != Some(ext.as_str()) {
                            continue;
                        }
                    }
                    let mut rank = if words.is_empty() { 1 } else { 2 };
                    if words.len() > 1 && exact(name, &q.leaf, dir) {
                        rank = 9;
                    } else {
                        let mut cached = None;
                        if phonetic_query && !group.cold {
                            cached = self.pair_at(i);
                        } else if phonetic_query
                            && group.cold
                            && !name.is_ascii()
                            && pair.fill(stem(name, dir))
                        {
                            cached = Some(pair.get());
                        }
                        for w in &words {
                            let word = w.text;
                            let mut score = if name.starts_with(word) {
                                if exact(name, word, dir) { 9 } else { 7 }
                            } else if name.contains(word) {
                                6
                            } else if w.inherited {
                                2
                            } else {
                                0
                            };
                            if w.phonetic
                                && score < 9
                                && let Some(keys) = cached
                            {
                                score = score.max(alias_rank(keys, word));
                            }
                            if score == 0 {
                                rank = 0;
                                break;
                            }
                            if score > 2 {
                                rank = if rank == 2 { score } else { rank.min(score) };
                            }
                        }
                    }
                    if rank != 0 && !(rank == 2 && all) {
                        fallback &= !bit;
                        record(base, bit, bucket(rank))?;
                    }
                }
                if fallback != 0 {
                    record(base, fallback, bucket(2))?;
                }
            }
        }
        Some(())
    }

    /// The caller strips mode prefixes. A cancelled query returns None even
    /// if some matches were already found. Count includes rows beyond limit.
    pub fn search(
        &self,
        query: &str,
        folders_only: bool,
        limit: usize,
        cancel: impl Fn() -> bool,
    ) -> Option<Matches> {
        Self::search_many([self], query, folders_only, limit, cancel)
    }

    /// Rank disjoint roots together. Root order, then input order, breaks ties.
    /// With an empty folders-only result, alternatives counts unrestricted rows.
    pub fn search_many<'a>(
        indexes: impl IntoIterator<Item = &'a Index>,
        query: &str,
        folders_only: bool,
        limit: usize,
        cancel: impl Fn() -> bool,
    ) -> Option<Matches> {
        if cancel() {
            return None;
        }
        let indexes: Vec<_> = indexes.into_iter().collect();
        let mut top = Top {
            limit,
            ..Top::default()
        };
        let q = Query::new(query, folders_only);
        for &index in &indexes {
            top.collect(index, &q, &cancel)?;
        }
        let mut result = Matches {
            count: top.count,
            ..Matches::default()
        };
        if folders_only && top.count == 0 {
            let q = Query::new(query, false);
            top.limit = 0;
            for &index in &indexes {
                top.collect(index, &q, &cancel)?;
            }
            result.alternatives = top.count;
        }
        for (db, i) in top.buckets.into_iter().rev().flatten().take(limit) {
            if cancel() {
                return None;
            }
            result.hits.push(db.hit(i as usize));
        }
        (!cancel()).then_some(result)
    }

    /// Verify only candidates needed to fill the visible list, in global rank order.
    /// No raw counts cross the verification boundary. A rejected candidate leaves
    /// room for the next match, including matches from another root.
    pub fn search_verified<'a>(
        indexes: impl IntoIterator<Item = &'a Index>,
        query: &str,
        scope: impl Into<FileScope>,
        limit: usize,
        cancel: impl Fn() -> bool,
        accept: impl FnMut(&Hit) -> bool,
    ) -> Option<Vec<Hit>> {
        if cancel() {
            return None;
        }
        if limit == 0 {
            return Some(vec![]);
        }
        let indexes: Vec<_> = indexes.into_iter().collect();
        let q = Query::new(query, scope);
        let mut top = Top {
            limit,
            ..Top::default()
        };
        for &index in &indexes {
            top.collect(index, &q, &cancel)?;
        }
        Self::verify(&indexes, &q, top, cancel, accept)
    }

    /// Rank large, already segmented indexes concurrently. Only the owning
    /// worker performs filesystem validation, in the same order as serial search.
    pub fn search_segments<'a>(
        indexes: impl IntoIterator<Item = &'a Index>,
        query: &str,
        scope: FileScope,
        limit: usize,
        cancel: impl Fn() -> bool + Sync,
        accept: impl FnMut(&Hit) -> bool,
    ) -> Option<Vec<Hit>> {
        let indexes: Vec<_> = indexes.into_iter().collect();
        if limit == 0
            || indexes.len() < 4
            || indexes.iter().map(|db| db.len()).sum::<usize>() < 250_000
        {
            return Self::search_verified(indexes, query, scope, limit, cancel, accept);
        }
        let q = Query::new(query, scope);
        if q.words.is_empty() && q.suffix.is_some() {
            // Pure bitmap suffix filters have only two possible ranks. Stream
            // them in global order and stop as soon as enough *verified*
            // candidates survive, without pre-ranking millions of names.
            let mut accept = accept;
            let mut hits = Vec::new();
            for rank in [3, 2] {
                for &db in &indexes {
                    if cancel() {
                        return None;
                    }
                    let done = db.collect(&q, &cancel, |base, mask, slot| {
                        if slot == rank {
                            for offset in bits(mask) {
                                if cancel() {
                                    return None;
                                }
                                let hit = db.hit(base + offset);
                                if accept(&hit) {
                                    hits.push(hit);
                                    if hits.len() == limit {
                                        return None;
                                    }
                                }
                            }
                        }
                        Some(())
                    });
                    if done.is_none() {
                        return (hits.len() == limit && !cancel()).then_some(hits);
                    }
                }
            }
            return (!cancel()).then_some(hits);
        }
        let workers = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(if indexes.len() >= 64 { 12 } else { 4 });
        let mut top = Top {
            limit,
            ..Default::default()
        };
        let rank = |batch: &[&'a Index]| {
            let mut partial = Top {
                limit,
                ..Default::default()
            };
            for &index in batch {
                partial.collect_recent(index, &q, query, &cancel)?;
            }
            Some(partial)
        };
        // Dense directory trees and phonetic keys have uneven ranking costs.
        // Bound temporary results, assign small batches on demand and merge
        // in index order so thread timing cannot reorder tied candidates.
        let width = indexes.len().div_ceil(workers * 8);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let run = || {
            let mut results = Vec::new();
            loop {
                let start = next.fetch_add(width, std::sync::atomic::Ordering::Relaxed);
                if start >= indexes.len() {
                    return Some(results);
                }
                results.push((
                    start,
                    rank(&indexes[start..(start + width).min(indexes.len())])?,
                ));
            }
        };
        std::thread::scope(|pool| {
            let mut jobs = Vec::new();
            for _ in 1..workers {
                if let Ok(job) = std::thread::Builder::new().spawn_scoped(pool, run) {
                    jobs.push(job);
                }
            }
            let mut results = run()?;
            for job in jobs {
                results.extend(job.join().expect("file search thread failed")?);
            }
            results.sort_unstable_by_key(|(start, _)| *start);
            for (_, partial) in results {
                for (i, bucket) in partial.buckets.into_iter().enumerate() {
                    let out = &mut top.buckets[i];
                    let available = limit - out.len();
                    top.overflow[i] |= partial.overflow[i] || bucket.len() > available;
                    out.extend(bucket.into_iter().take(available));
                }
            }
            Some(())
        })?;
        Self::verify(&indexes, &q, top, cancel, accept)
    }

    fn verify(
        indexes: &[&Index],
        q: &Query,
        top: Top<'_>,
        cancel: impl Fn() -> bool,
        mut accept: impl FnMut(&Hit) -> bool,
    ) -> Option<Vec<Hit>> {
        let mut hits = Vec::new();
        let limit = top.limit;
        let mut check = |hit: Hit| {
            if cancel() {
                return None;
            }
            if accept(&hit) {
                hits.push(hit);
            }
            (hits.len() < limit).then_some(())
        };
        let exhausted = top
            .buckets
            .into_iter()
            .enumerate()
            .rev()
            .try_for_each(|(rank, bucket)| {
                for (db, i) in bucket {
                    check(db.hit(i as usize))?;
                }
                if !top.overflow[rank] {
                    return Some(());
                }
                // Only a rejected row in a full bucket can reach this point. Stream
                // its tail once, without allocating all paths or rechecking its head.
                let mut skip = limit;
                for &db in indexes {
                    db.collect(q, &cancel, |base, mask, slot| {
                        if slot == rank {
                            for offset in bits(mask) {
                                if skip > 0 {
                                    skip -= 1;
                                } else {
                                    check(db.hit(base + offset))?;
                                }
                            }
                        }
                        Some(())
                    })?;
                }
                Some(())
            });
        (!cancel() && (exhausted.is_some() || hits.len() == limit)).then_some(hits)
    }
}
