use crate::document::Rect;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// Stable annotation identity and legacy synchronization timestamps.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AnnotationMeta {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub uuid: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub creation_time: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub modification_time: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdf_name: Option<String>,
    /// Logical annotation shared by page-local PDF fragments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub aliases: std::collections::BTreeSet<String>,
}
fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl AnnotationMeta {
    pub fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let seed = serde_json::json!([
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
                .to_string(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ]);
        let mut meta = Self::stable("new", &seed);
        meta.touch();
        meta
    }
    pub fn stable(namespace: &str, value: &serde_json::Value) -> Self {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(namespace.as_bytes());
        hash.update(serde_json::to_vec(value).expect("JSON annotation identity"));
        let mut bytes: [u8; 32] = hash.finalize().into();
        bytes[6] = (bytes[6] & 15) | 64;
        bytes[8] = (bytes[8] & 63) | 128;
        let hex = bytes[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Self {
            uuid: format!(
                "{}-{}-{}-{}-{}",
                &hex[..8],
                &hex[8..12],
                &hex[12..16],
                &hex[16..20],
                &hex[20..]
            ),
            ..Self::default()
        }
    }
    pub fn imported(namespace: &str, value: &serde_json::Value) -> Self {
        let field = |key: &str| {
            value
                .get(key)
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_owned()
        };
        let mut meta = Self {
            uuid: field("uuid"),
            group: value
                .get("group")
                .and_then(|v| v.as_str())
                .filter(|v| !v.is_empty())
                .map(str::to_owned),
            creation_time: field("creation_time"),
            modification_time: field("modification_time"),
            pdf_name: value
                .get("pdf_name")
                .and_then(|value| value.as_str())
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            aliases: value
                .get("aliases")
                .and_then(|value| value.as_array())
                .into_iter()
                .flatten()
                .filter_map(|value| value.as_str())
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect(),
            revision: value
                .get("revision")
                .and_then(|value| value.as_u64())
                .unwrap_or_default(),
        };
        if meta.uuid.is_empty() {
            meta.uuid = Self::stable(namespace, value).uuid;
        }
        meta
    }
    pub fn same_identity(&self, other: &Self) -> bool {
        !self.uuid.is_empty()
            && !other.uuid.is_empty()
            && (self.uuid == other.uuid
                || self.aliases.contains(&other.uuid)
                || other.aliases.contains(&self.uuid)
                || self.aliases.iter().any(|id| other.aliases.contains(id)))
    }
    pub fn absorb_identity(&mut self, other: &Self) {
        for id in std::iter::once(&other.uuid).chain(&other.aliases) {
            if !id.is_empty() && *id != self.uuid {
                self.aliases.insert(id.clone());
            }
        }
        if self.group.is_none() {
            self.group = other.group.clone();
        }
        if other.pdf_name.is_some() {
            self.pdf_name = other.pdf_name.clone();
        }
    }

    pub fn newer_than(&self, other: &Self) -> bool {
        if self.revision > 0 && other.revision > 0 {
            self.revision > other.revision
        } else {
            (self.modification_time.as_str(), self.revision)
                > (other.modification_time.as_str(), other.revision)
        }
    }

    pub fn touch(&mut self) {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        if self.creation_time.is_empty() {
            self.creation_time = now.clone();
        }
        self.modification_time = now;
        let micros = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros()
            .min(u64::MAX as u128) as u64;
        self.revision = micros.max(self.revision.saturating_add(1));
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Location {
    pub document: String,
    pub page: usize,
    pub zoom: f32,
    pub offset: [f32; 2],
    pub fit: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Bookmark {
    #[serde(default, flatten)]
    pub meta: AnnotationMeta,
    pub name: String,
    pub location: Location,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Highlight {
    #[serde(default, flatten)]
    pub meta: AnnotationMeta,
    pub page: usize,
    pub text: String,
    pub kind: char,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub rects: Vec<Rect>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Portal {
    #[serde(default, flatten)]
    pub meta: AnnotationMeta,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_offset: Option<[f32; 2]>,
    pub source_page: usize,
    pub destination: Location,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DocumentState {
    pub path: PathBuf,
    pub page: usize,
    pub zoom: f32,
    pub offset: [f32; 2],
    pub fit: bool,
    /// Fit mode crops the page's empty margins (`fit_to_page_width_smart`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smart_fit: bool,
    /// Last measured inked share of the page width, `[left, right]`, so a
    /// margin-cropped page opens at the right width before it is measured again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_span: Option<[f32; 2]>,
    pub marks: BTreeMap<char, Location>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mark_metadata: BTreeMap<char, AnnotationMeta>,
    pub highlights: Vec<Highlight>,
    pub portals: Vec<Portal>,
}

impl DocumentState {
    /// Ordered logical annotations, each containing page-local geometry in reading order.
    pub fn highlight_groups(&self) -> Vec<Vec<&Highlight>> {
        let mut indices = BTreeMap::new();
        let mut groups: Vec<Vec<&Highlight>> = Vec::new();
        for highlight in &self.highlights {
            let key = highlight
                .meta
                .group
                .as_deref()
                .unwrap_or(&highlight.meta.uuid);
            // Legacy annotations without identities are independent until normalized.
            if key.is_empty() {
                groups.push(vec![highlight]);
            } else {
                let index = *indices.entry(key).or_insert_with(|| {
                    groups.push(Vec::new());
                    groups.len() - 1
                });
                groups[index].push(highlight);
            }
        }
        for fragments in &mut groups {
            fragments.sort_by_key(|fragment| fragment.page);
        }
        groups
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Library {
    pub documents: BTreeMap<String, DocumentState>,
    pub recent: Vec<String>,
    pub bookmarks: Vec<Bookmark>,
    pub global_marks: BTreeMap<char, Location>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub global_mark_metadata: BTreeMap<char, AnnotationMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_imports: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Deletions::is_empty")]
    pub deleted_annotations: Deletions,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub source_archives: std::collections::BTreeSet<String>,
    #[serde(skip)]
    pub archive_directory: Option<PathBuf>,
}

fn normalize_annotations<T: Serialize>(
    items: &mut [T],
    namespace: &str,
    meta: impl Fn(&mut T) -> &mut AnnotationMeta,
) {
    if items.iter_mut().all(|item| !meta(item).uuid.is_empty()) {
        return;
    }
    let mut seen = items
        .iter_mut()
        .map(|item| meta(item).uuid.clone())
        .filter(|id| !id.is_empty())
        .collect::<std::collections::BTreeSet<_>>();
    for item in items {
        if !meta(item).uuid.is_empty() {
            continue;
        }
        let identity = AnnotationMeta::stable(
            namespace,
            &serde_json::to_value(&*item).expect("Serializable annotation identity"),
        );
        let mut id = identity.uuid.clone();
        let mut occurrence = 0;
        while !seen.insert(id.clone()) {
            occurrence += 1;
            id = AnnotationMeta::stable(&identity.uuid, &serde_json::json!(occurrence)).uuid;
        }
        meta(item).uuid = id;
    }
}

impl Library {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let mut library: Self = serde_json::from_slice(&bytes)
                    .with_context(|| format!("Invalid library: {}", path.display()))?;
                if let Err(error) = library.archive_sources(path) {
                    // A read-only library remains readable with the original data inline.
                    log::warn!("Cannot archive retained imports: {error:#}");
                }
                library.recent.truncate(256);
                library.normalize_ids();
                library.prune_deleted();
                Ok(library)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }
    pub fn annotation_metadata(&self) -> impl Iterator<Item = &AnnotationMeta> {
        self.bookmarks
            .iter()
            .map(|item| &item.meta)
            .chain(
                self.documents
                    .values()
                    .flat_map(|state| state.highlights.iter().map(|item| &item.meta)),
            )
            .chain(
                self.documents
                    .values()
                    .flat_map(|state| state.portals.iter().map(|item| &item.meta)),
            )
            .chain(
                self.documents
                    .values()
                    .flat_map(|state| state.mark_metadata.values()),
            )
            .chain(self.global_mark_metadata.values())
    }
    pub fn expand_deletions(&mut self) {
        self.deleted_annotations.rebuild();
    }

    pub fn is_deleted(&self, meta: &AnnotationMeta) -> bool {
        std::iter::once(&meta.uuid)
            .chain(&meta.aliases)
            .chain(meta.group.iter())
            .any(|id| {
                self.deleted_annotations
                    .get(id)
                    .is_some_and(|deleted| !meta.newer_than(deleted))
            })
    }

    pub fn prune_deleted(&mut self) {
        if self.deleted_annotations.is_empty() {
            return;
        }
        self.expand_deletions();
        let deleted = &self.deleted_annotations;
        let keep = |meta: &AnnotationMeta| {
            std::iter::once(&meta.uuid)
                .chain(&meta.aliases)
                .chain(meta.group.iter())
                .all(|id| {
                    deleted
                        .get(id)
                        .is_none_or(|deleted| meta.newer_than(deleted))
                })
        };
        self.bookmarks.retain(|item| keep(&item.meta));
        for state in self.documents.values_mut() {
            state.highlights.retain(|item| keep(&item.meta));
            state.portals.retain(|item| keep(&item.meta));
            let removed = state
                .mark_metadata
                .iter()
                .filter(|(_, meta)| !keep(meta))
                .map(|(symbol, _)| *symbol)
                .collect::<Vec<_>>();
            for symbol in removed {
                state.marks.remove(&symbol);
                state.mark_metadata.remove(&symbol);
            }
        }
        let removed = self
            .global_mark_metadata
            .iter()
            .filter(|(_, meta)| !keep(meta))
            .map(|(symbol, _)| *symbol)
            .collect::<Vec<_>>();
        for symbol in removed {
            self.global_marks.remove(&symbol);
            self.global_mark_metadata.remove(&symbol);
        }
    }

    /// Stable tombstones prevent stale readers/import snapshots from resurrecting deletions.
    pub fn delete_annotation(&mut self, uuid: &str) -> bool {
        self.normalize_ids();
        let meta = self
            .bookmarks
            .iter()
            .map(|item| &item.meta)
            .chain(
                self.documents
                    .values()
                    .flat_map(|state| state.highlights.iter().map(|item| &item.meta)),
            )
            .chain(
                self.documents
                    .values()
                    .flat_map(|state| state.portals.iter().map(|item| &item.meta)),
            )
            .chain(
                self.documents
                    .values()
                    .flat_map(|state| state.mark_metadata.values()),
            )
            .chain(self.global_mark_metadata.values())
            .find(|meta| meta.uuid == uuid)
            .cloned();
        if let Some(mut meta) = meta {
            meta.touch();
            if let Some(group) = &meta.group {
                let mut parent = meta.clone();
                parent.uuid = group.clone();
                parent.aliases.clear();
                self.deleted_annotations.insert(group.clone(), parent);
            }
            self.deleted_annotations.insert(uuid.to_owned(), meta);
            self.prune_deleted();
            true
        } else {
            false
        }
    }

    /// Edit a logical highlight once even when PDF geometry spans multiple pages.
    pub fn set_highlight_note(
        &mut self,
        document: &str,
        meta: &AnnotationMeta,
        note: &str,
    ) -> bool {
        self.edit_highlight(document, meta, |highlight| {
            highlight.note = (!note.is_empty()).then(|| note.to_owned());
        })
    }

    /// Recolour a logical highlight on every page it spans, keeping its note.
    pub fn set_highlight_kind(
        &mut self,
        document: &str,
        meta: &AnnotationMeta,
        kind: char,
    ) -> bool {
        self.edit_highlight(document, meta, |highlight| highlight.kind = kind)
    }

    fn edit_highlight(
        &mut self,
        document: &str,
        meta: &AnnotationMeta,
        edit: impl Fn(&mut Highlight),
    ) -> bool {
        let Some(state) = self.documents.get_mut(document) else {
            return false;
        };
        let mut edited = meta.clone();
        edited.touch();
        let mut found = false;
        for highlight in &mut state.highlights {
            if highlight.meta.same_identity(meta)
                || meta
                    .group
                    .as_ref()
                    .is_some_and(|group| highlight.meta.group.as_ref() == Some(group))
            {
                edit(highlight);
                highlight.meta.creation_time = edited.creation_time.clone();
                highlight.meta.modification_time = edited.modification_time.clone();
                highlight.meta.revision = edited.revision;
                found = true;
            }
        }
        found
    }

    pub fn normalize_ids(&mut self) {
        for (id, state) in &mut self.documents {
            normalize_annotations(&mut state.highlights, id, |highlight| &mut highlight.meta);
            normalize_annotations(&mut state.portals, id, |portal| &mut portal.meta);
            for (symbol, location) in &state.marks {
                state.mark_metadata.entry(*symbol).or_insert_with(|| {
                    AnnotationMeta::stable(id, &serde_json::json!([symbol, location]))
                });
            }
        }
        normalize_annotations(&mut self.bookmarks, "bookmark", |bookmark| {
            &mut bookmark.meta
        });
        for (symbol, location) in &self.global_marks {
            self.global_mark_metadata.entry(*symbol).or_insert_with(|| {
                AnnotationMeta::stable("global-mark", &serde_json::json!([symbol, location]))
            });
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if !self.source_imports.is_empty()
            || self
                .archive_directory
                .as_ref()
                .is_some_and(|directory| directory != &archive_path(path))
        {
            let mut archived = self.clone();
            archived.archive_sources(path)?;
            return archived.save(path);
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let temporary = tempfile::NamedTempFile::new_in(parent)?;
        {
            use std::io::Write;
            let mut writer = std::io::BufWriter::with_capacity(64 * 1024, temporary.as_file());
            serde_json::to_writer(&mut writer, self)?;
            writer.flush()?;
        }
        temporary.as_file().sync_all()?;
        temporary.persist(path)?;
        Ok(())
    }
    /// Keep a recoverable snapshot before explicit library import changes.
    pub fn backup(&self, path: &Path) -> Result<PathBuf> {
        if !self.source_archives.is_empty() {
            let mut full = self.clone();
            full.restore_sources()?;
            return full.backup(path);
        }
        let parent = path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let backup = tempfile::Builder::new()
            .prefix("thinread-library-backup-")
            .suffix(".json")
            .tempfile_in(parent)?;
        {
            use std::io::Write;
            let mut writer = std::io::BufWriter::with_capacity(64 * 1024, backup.as_file());
            serde_json::to_writer(&mut writer, self)?;
            writer.flush()?;
        }
        backup.as_file().sync_all()?;
        let (_, path) = backup.keep()?;
        Ok(path)
    }

    /// Carry annotations to a new revision of the same file. Keep the old
    /// state for any other copy whose content still matches the old id.
    pub fn migrate_revision(&mut self, old: &str, new: &str, page_count: usize) {
        let last = page_count.saturating_sub(1);
        let update = |location: &mut Location| {
            if location.document == old {
                location.document = new.to_owned();
                location.page = location.page.min(last);
            }
        };
        if let Some(mut state) = self.documents.get(old).cloned() {
            state.page = state.page.min(last);
            state.marks.values_mut().for_each(update);
            self.documents.insert(new.to_owned(), state);
        }
        self.global_marks.values_mut().for_each(update);
        for bookmark in &mut self.bookmarks {
            update(&mut bookmark.location);
        }
        // Include the copied state here so self-links and links from other
        // documents get the same page limit.
        for state in self.documents.values_mut() {
            for portal in &mut state.portals {
                update(&mut portal.destination);
            }
        }
        self.recent.retain(|id| id != old);
    }

    pub fn touch(&mut self, id: &str, path: &Path) {
        self.documents.entry(id.into()).or_default().path = path.into();
        if crate::live::hide_from_recent(path) {
            return;
        }
        self.recent.retain(|item| item != id);
        self.recent.insert(0, id.into());
        self.recent.truncate(256);
    }
}

pub fn nearest_portal_index(
    doc: &crate::document::Document,
    current: &Location,
    portals: &[Portal],
) -> Option<usize> {
    if doc.pages.is_empty() {
        return None;
    }
    let mut origins = Vec::with_capacity(doc.pages.len());
    let mut y = 0.;
    for page in &doc.pages {
        origins.push(y);
        y += page.height as f64;
    }
    let position = |page: usize, offset: [f32; 2]| {
        let page = page.min(doc.pages.len() - 1);
        [
            -(offset[0] as f64) * doc.pages[page].width as f64,
            origins[page] - (offset[1] as f64) * doc.pages[page].width as f64,
        ]
    };
    let at = position(current.page, current.offset);
    portals
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let distance = |portal: &Portal| {
                let point = position(portal.source_page, portal.source_offset.unwrap_or_default());
                (point[0] - at[0]).powi(2) + (point[1] - at[1]).powi(2)
            };
            distance(a).total_cmp(&distance(b))
        })
        .map(|(index, _)| index)
}

#[derive(Default, Debug)]
pub struct History {
    back: Vec<Location>,
    forward: Vec<Location>,
}
impl History {
    pub fn push(&mut self, location: Location) {
        if self.back.last() != Some(&location) {
            self.back.push(location);
            if self.back.len() > 512 {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }
    pub fn back(&mut self, current: Location) -> Option<Location> {
        let target = self.back.pop()?;
        self.forward.push(current);
        Some(target)
    }
    pub fn forward(&mut self, current: Location) -> Option<Location> {
        let target = self.forward.pop()?;
        self.back.push(current);
        Some(target)
    }
}

pub(crate) fn ids(meta: &AnnotationMeta) -> impl Iterator<Item = &str> {
    std::iter::once(&meta.uuid)
        .chain(&meta.aliases)
        .map(String::as_str)
        .filter(|s| !s.is_empty())
}

fn merge_map<K: Clone + Ord, V: Clone + PartialEq>(
    base: &BTreeMap<K, V>,
    edit: &BTreeMap<K, V>,
    latest: &mut BTreeMap<K, V>,
) {
    latest.retain(|k, _| !base.contains_key(k) || edit.contains_key(k));
    for (k, v) in edit {
        if base.get(k) != Some(v) {
            latest.insert(k.clone(), v.clone());
        }
    }
}

macro_rules! changed_fields {
    ($base:ident, $edit:ident, $latest:ident, $($field:ident),+) => {
        $(if $base.$field != $edit.$field {
            $latest.$field = $edit.$field.clone();
        })+
    }
}

fn merge_meta(base: &AnnotationMeta, edit: &AnnotationMeta, latest: &mut AnnotationMeta) {
    changed_fields!(
        base,
        edit,
        latest,
        uuid,
        creation_time,
        modification_time,
        revision,
        pdf_name,
        group
    );
    latest
        .aliases
        .extend(edit.aliases.difference(&base.aliases).cloned());
    latest.aliases.retain(|id| {
        id != &latest.uuid && (!base.aliases.contains(id) || edit.aliases.contains(id))
    });
}

fn merge_items<T: Clone + PartialEq>(
    base: &[T],
    edit: &[T],
    latest: &mut Vec<T>,
    meta: fn(&T) -> &AnnotationMeta,
    apply: fn(&T, &T, &mut T),
) {
    if base == edit {
        return;
    }
    let index = |items: &[T]| {
        let mut map = std::collections::HashMap::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            for id in ids(meta(item)) {
                map.entry(id.to_owned()).or_insert(i);
            }
        }
        map
    };
    let before = index(base);
    let after = index(edit);
    let lookup = |map: &std::collections::HashMap<String, usize>, item: &T| {
        ids(meta(item)).find_map(|id| map.get(id).copied())
    };
    latest.retain(|item| lookup(&before, item).is_none() || lookup(&after, item).is_some());
    let mut current = index(latest);
    for item in edit {
        let old = lookup(&before, item).map(|i| &base[i]);
        if old == Some(item) {
            continue;
        }
        if let Some(i) = lookup(&current, item) {
            if let Some(old) = old {
                apply(old, item, &mut latest[i]);
            }
        } else if old.is_none() {
            for id in ids(meta(item)) {
                current.insert(id.to_owned(), latest.len());
            }
            latest.push(item.clone());
        }
    }
}

/// Apply only fields changed by this reader. A concurrent deletion wins over a stale edit.
pub fn merge_library(base: &Library, edit: &Library, mut latest: Library) -> Library {
    if base == edit {
        return latest;
    }
    if base == &latest {
        return edit.clone();
    }
    if !edit.deleted_annotations.is_empty() {
        let mut identities = std::collections::HashMap::new();
        for meta in latest.annotation_metadata() {
            for id in ids(meta) {
                identities.insert(id, meta);
            }
        }
        let mut deletions = edit.deleted_annotations.records.clone();
        for meta in deletions.values_mut() {
            if let Some(other) = identities.get(meta.uuid.as_str()) {
                meta.absorb_identity(other);
            }
        }
        for (id, meta) in deletions {
            if latest
                .deleted_annotations
                .get(&id)
                .is_none_or(|old| meta.newer_than(old) || old.revision == meta.revision)
            {
                latest.deleted_annotations.insert(id, meta);
            }
        }
        latest.expand_deletions();
    }
    merge_map(
        &base.global_marks,
        &edit.global_marks,
        &mut latest.global_marks,
    );
    merge_map(
        &base.global_mark_metadata,
        &edit.global_mark_metadata,
        &mut latest.global_mark_metadata,
    );
    merge_items(
        &base.bookmarks,
        &edit.bookmarks,
        &mut latest.bookmarks,
        |i| &i.meta,
        |b, e, l| {
            changed_fields!(b, e, l, name, location);
            merge_meta(&b.meta, &e.meta, &mut l.meta);
        },
    );
    latest
        .documents
        .retain(|id, _| !base.documents.contains_key(id) || edit.documents.contains_key(id));
    let empty = DocumentState::default();
    for (id, e) in &edit.documents {
        if base.documents.get(id) == Some(e) {
            continue;
        }
        let b = base.documents.get(id).unwrap_or(&empty);
        let l = latest.documents.entry(id.clone()).or_default();
        changed_fields!(b, e, l, path, page, zoom, offset, fit, smart_fit, text_span);
        merge_map(&b.marks, &e.marks, &mut l.marks);
        merge_map(&b.mark_metadata, &e.mark_metadata, &mut l.mark_metadata);
        merge_items(
            &b.highlights,
            &e.highlights,
            &mut l.highlights,
            |i| &i.meta,
            |b, e, l| {
                changed_fields!(b, e, l, page, text, kind, note, rects);
                merge_meta(&b.meta, &e.meta, &mut l.meta);
            },
        );
        merge_items(
            &b.portals,
            &e.portals,
            &mut l.portals,
            |i| &i.meta,
            |b, e, l| {
                changed_fields!(b, e, l, source_offset, source_page, destination);
                merge_meta(&b.meta, &e.meta, &mut l.meta);
            },
        );
    }
    if base.recent != edit.recent {
        let known = base
            .recent
            .iter()
            .chain(&edit.recent)
            .collect::<std::collections::HashSet<_>>();
        latest.recent = edit
            .recent
            .iter()
            .chain(latest.recent.iter().filter(|id| !known.contains(id)))
            .take(256)
            .cloned()
            .collect();
    }
    for source in &edit.source_imports {
        if !latest.source_imports.contains(source) {
            latest.source_imports.push(source.clone());
        }
    }
    if latest.archive_directory.is_none() {
        latest.archive_directory = edit.archive_directory.clone();
    }
    latest
        .source_archives
        .extend(edit.source_archives.iter().cloned());
    latest.prune_deleted();
    latest
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct Deletions {
    records: BTreeMap<String, AnnotationMeta>,
    #[serde(skip)]
    aliases: BTreeMap<String, String>,
}
impl Deletions {
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
    pub fn get(&self, id: &str) -> Option<&AnnotationMeta> {
        self.records
            .get(self.aliases.get(id).map_or(id, String::as_str))
    }
    pub fn contains_key(&self, id: &str) -> bool {
        self.get(id).is_some()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &AnnotationMeta)> {
        self.records.iter()
    }
    pub fn insert(&mut self, id: String, meta: AnnotationMeta) {
        self.records.insert(id, meta);
    }
    fn rebuild(&mut self) {
        let mut canonical: BTreeMap<String, AnnotationMeta> = BTreeMap::new();
        self.aliases.clear();
        for (id, mut meta) in std::mem::take(&mut self.records) {
            let key = self
                .aliases
                .get(&id)
                .or_else(|| {
                    meta.aliases
                        .iter()
                        .find_map(|alias| self.aliases.get(alias))
                })
                .cloned()
                .unwrap_or_else(|| id.clone());
            if let Some(previous) = canonical.remove(&key) {
                if previous.newer_than(&meta) {
                    let mut newer = previous;
                    newer.absorb_identity(&meta);
                    meta = newer;
                } else {
                    meta.absorb_identity(&previous);
                }
            }
            if meta.uuid != key {
                meta.aliases.insert(meta.uuid);
                meta.uuid = key.clone();
                meta.aliases.remove(&key);
            }
            for alias in ids(&meta) {
                self.aliases.insert(alias.into(), key.clone());
            }
            canonical.insert(key, meta);
        }
        self.records = canonical;
    }
}

fn archive_path(path: &Path) -> PathBuf {
    let mut directory = path.as_os_str().to_owned();
    directory.push(".imports");
    directory.into()
}
impl Library {
    /// Publish immutable, content-addressed originals before writing any references.
    pub fn archive_sources(&mut self, path: &Path) -> Result<()> {
        use sha2::{Digest, Sha256};
        use std::io::Write;
        if self.source_imports.is_empty() && self.source_archives.is_empty() {
            self.archive_directory = None;
            return Ok(());
        }
        let directory = archive_path(path);
        if self
            .archive_directory
            .as_ref()
            .is_some_and(|old| old != &directory)
        {
            self.restore_sources()?;
        }
        if !self.source_imports.is_empty() {
            std::fs::create_dir_all(&directory)?;
            let mut published = Vec::new();
            for source in &self.source_imports {
                let bytes = serde_json::to_vec(source)?;
                let digest = format!("{:x}", Sha256::digest(&bytes));
                let file = directory.join(&digest);
                if !file.exists() || std::fs::read(&file)? != bytes {
                    let mut temp = tempfile::NamedTempFile::new_in(&directory)?;
                    temp.write_all(&bytes)?;
                    temp.as_file().sync_all()?;
                    temp.persist(file)?;
                }
                published.push(digest);
            }
            std::fs::File::open(&directory)?.sync_all()?;
            self.source_archives.extend(published);
            self.source_imports.clear();
        }
        self.archive_directory = Some(directory);
        Ok(())
    }
    pub fn retained_sources(&self) -> impl Iterator<Item = Result<serde_json::Value>> + '_ {
        use sha2::{Digest, Sha256};
        self.source_imports
            .iter()
            .cloned()
            .map(Ok)
            .chain(self.source_archives.iter().map(|digest| {
                anyhow::ensure!(
                    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Invalid source archive ID"
                );
                let path = self
                    .archive_directory
                    .as_ref()
                    .context("Missing source archive directory")?
                    .join(digest);
                let bytes = std::fs::read(&path)
                    .with_context(|| format!("Cannot read {}", path.display()))?;
                anyhow::ensure!(
                    format!("{:x}", Sha256::digest(&bytes)) == *digest,
                    "Damaged source archive"
                );
                Ok(serde_json::from_slice(&bytes)?)
            }))
    }
    pub fn restore_sources(&mut self) -> Result<()> {
        if !self.source_archives.is_empty() {
            self.source_imports = self.retained_sources().collect::<Result<_>>()?;
            self.source_archives.clear();
            self.archive_directory = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorter_revisions_clamp_marks_bookmarks_and_portal_destinations() {
        let mut library = Library::default();
        let target = Location {
            document: "old".into(),
            page: 9,
            offset: [0., -0.2],
            ..Default::default()
        };
        let portal = Portal {
            meta: Default::default(),
            source_page: 0,
            source_offset: None,
            destination: target.clone(),
        };
        for id in ["old", "other"] {
            library.touch(id, Path::new(id));
            library
                .documents
                .get_mut(id)
                .unwrap()
                .portals
                .push(portal.clone());
        }
        library
            .documents
            .get_mut("old")
            .unwrap()
            .marks
            .insert('a', target.clone());
        library.global_marks.insert('A', target.clone());
        library.bookmarks.push(Bookmark {
            meta: Default::default(),
            name: "end".into(),
            location: target.clone(),
        });
        library.migrate_revision("old", "new", 3);
        let expected = Location {
            document: "new".into(),
            page: 2,
            ..target.clone()
        };
        assert_eq!(library.documents["old"].marks[&'a'], target);
        assert_eq!(library.documents["new"].marks[&'a'], expected);
        assert_eq!(library.global_marks[&'A'], expected);
        assert_eq!(library.bookmarks[0].location, expected);
        assert_eq!(library.documents["new"].portals[0].destination, expected);
        assert_eq!(library.documents["other"].portals[0].destination, expected);
        assert_eq!(library.recent, ["other"]);
    }

    #[test]
    fn old_imports_move_to_verified_sidecars_and_backups_are_portable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.json");
        let source = serde_json::json!({"documents":[],"sqlite_sources":[{"original":"retained"}]});
        std::fs::write(
            &path,
            serde_json::json!({"source_imports":[source,source]}).to_string(),
        )
        .unwrap();
        let library = Library::load(&path).unwrap();
        assert!(library.source_imports.is_empty());
        assert_eq!(library.source_archives.len(), 1);
        library.save(&path).unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("sqlite_sources")
        );
        let backup = library.backup(&path).unwrap();
        let portable: Library = serde_json::from_slice(&std::fs::read(backup).unwrap()).unwrap();
        assert_eq!(portable.source_imports, vec![source]);
        assert!(portable.source_archives.is_empty());
        let digest = library.source_archives.first().unwrap();
        std::fs::write(
            library.archive_directory.as_ref().unwrap().join(digest),
            b"{}",
        )
        .unwrap();
        assert!(library.retained_sources().next().unwrap().is_err());
    }
    #[test]
    fn aliases_share_a_single_deletion_record() {
        let mut library = Library::default();
        let mut meta = AnnotationMeta::new();
        meta.aliases.extend((0..100).map(|i| format!("alias-{i}")));
        library.deleted_annotations.insert(meta.uuid.clone(), meta);
        library.expand_deletions();
        assert_eq!(library.deleted_annotations.iter().count(), 1);
        assert!(library.deleted_annotations.contains_key("alias-99"));
    }
}
