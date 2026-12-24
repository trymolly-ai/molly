//! A staged workspace is the commit point. Before it exists, every timeline in
//! staging is disposable. Afterwards, finish promotion before staging any new save.
//! The current file layout remains readable after a successful save.
use super::{Item, WORKSPACE_BACKUP, WORKSPACE_FILE, Workspace, read_optional, timeline_path, write_atomic};
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::Path,
    sync::Arc,
};

#[derive(Default)]
pub(super) struct Batch {
    pub workspace: String,
    /// Each changed chat's whole history, or `None` for one that's gone.
    pub changes: BTreeMap<usize, Option<Vec<Arc<Item>>>>,
}

impl Batch {
    pub fn merge(&mut self, newer: Self) {
        self.workspace = newer.workspace;
        self.changes.extend(newer.changes);
    }

    pub fn save(&mut self, root: &Path) -> io::Result<()> {
        let recovered = finish(root)?;
        if self.workspace.is_empty()
            && let Some(recovered) = recovered
        {
            self.workspace = recovered;
        }
        if self.workspace.is_empty() {
            return Ok(());
        }
        Workspace::writable(self.workspace.as_bytes())?;
        if self.changes.is_empty() {
            write_atomic(&root.join(WORKSPACE_FILE), self.workspace.as_bytes())?;
        } else {
            self.stage(root)?.promote(root)?;
        }
        backup(root, self.workspace.as_bytes())
    }

    pub(super) fn stage(&self, root: &Path) -> io::Result<Published> {
        let dir = root.join("pending-save");
        fs::create_dir_all(&dir)?;
        // An interrupted, unpublished save can contain a different set of chats.
        for change in entries(&dir)? {
            fs::remove_file(change.path(&dir))?;
        }
        let mut written = Vec::with_capacity(self.changes.len());
        for (&id, items) in &self.changes {
            let change = if items.is_some() { Change::Replace(id) } else { Change::Delete(id) };
            let items = items.as_ref().map(|items| items.iter().map(Arc::as_ref).collect::<Vec<_>>());
            let bytes = items.map(|items| serde_json::to_vec(&items)).transpose()?.unwrap_or_default();
            write_atomic(&change.path(&dir), &bytes)?;
            written.push(change);
        }
        write_atomic(&dir.join(WORKSPACE_FILE), self.workspace.as_bytes())?;
        Ok(Published(written))
    }
}

enum Change {
    Replace(usize),
    Delete(usize),
}

impl Change {
    fn path(&self, dir: &Path) -> std::path::PathBuf {
        match *self {
            Self::Replace(id) => timeline_path(dir, id),
            Self::Delete(id) => timeline_path(dir, id).with_extension("delete"),
        }
    }
}

fn invalid_change() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "inconsistent staged chat")
}

fn entries(dir: &Path) -> io::Result<Vec<Change>> {
    let mut entries = Vec::new();
    let folder = dir.join("threads");
    if !folder.try_exists()? {
        return Ok(entries);
    }
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let kind = match path.extension().and_then(|s| s.to_str()) {
            Some("delete") => Change::Delete,
            Some("json") => Change::Replace,
            _ => continue,
        };
        let id = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse().ok()).ok_or_else(invalid_change)?;
        let change = kind(id);
        if !entry.file_type()?.is_file() || path != change.path(dir) {
            return Err(invalid_change());
        }
        entries.push(change);
    }
    Ok(entries)
}

fn finish(root: &Path) -> io::Result<Option<String>> {
    let Some(bytes) = read_optional(&root.join("pending-save").join(WORKSPACE_FILE))? else {
        return Ok(None);
    };
    let workspace = String::from_utf8(bytes).map_err(io::Error::other)?;
    let (_, published) = Published::recover(root, workspace.as_bytes())?;
    published.promote(root)?;
    Ok(Some(workspace))
}

pub(super) struct Published(Vec<Change>);

impl Published {
    // A rename can already have landed. Verify every remaining change before moving any.
    pub(super) fn recover(root: &Path, bytes: &[u8]) -> io::Result<(Workspace, Self)> {
        let workspace = Workspace::writable(bytes)?;
        let ids: HashSet<_> = workspace.threads.iter().map(|t| t.id).collect();
        let dir = root.join("pending-save");
        let changes = entries(&dir)?;
        for change in &changes {
            let bytes = fs::read(change.path(&dir))?;
            match change {
                Change::Replace(id) if ids.contains(id) => {
                    serde_json::from_slice::<Vec<Item>>(&bytes)?;
                }
                Change::Delete(id) if !ids.contains(id) && bytes.is_empty() => {}
                _ => return Err(invalid_change()),
            }
        }
        Ok((workspace, Self(changes)))
    }

    pub(super) fn promote(self, root: &Path) -> io::Result<()> {
        let dir = root.join("pending-save");
        fs::create_dir_all(root.join("threads"))?;
        for change in self.0 {
            let path = change.path(&dir);
            match change {
                Change::Replace(id) => fs::rename(path, timeline_path(root, id))?,
                Change::Delete(id) => {
                    if let Err(e) = fs::remove_file(timeline_path(root, id))
                        && e.kind() != io::ErrorKind::NotFound
                    {
                        return Err(e);
                    }
                    fs::remove_file(path)?;
                }
            }
        }
        fs::rename(dir.join(WORKSPACE_FILE), root.join(WORKSPACE_FILE))
    }
}

pub(super) fn backup(root: &Path, workspace: &[u8]) -> io::Result<()> {
    write_atomic(&root.join(WORKSPACE_BACKUP), workspace)
}
