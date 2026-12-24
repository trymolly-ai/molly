//! One-time import from the Electron app. Only open private copies of the databases:
//! SQLite may create a shared-memory file and LevelDB rewrites its logs on open.
use super::{Batch, Loaded, VERSION, WORKSPACE_FILE, Workspace, available_ids, read_optional, timeline_ids};
use crate::board::model::{Author, GAP, MAX_H, MAX_TEXT, MIN_H, NOTE_W};
use crate::state::{ChatSort, ColorMode, EnvMode, FollowupBehavior, Project};
use crate::thread::{Attachment, Item, Thread};
use rusqlite::Connection;
use serde_json::Value;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(super) struct Source {
    data: PathBuf,
    storage: PathBuf,
}

impl Source {
    pub(super) fn discover(dirs: &rune::dirs::AppDirs) -> Option<Self> {
        // A rooted launch must never import the real user's profile into a test or preview.
        let base = if dirs.is_rooted() {
            PathBuf::from(std::env::var_os("RUNE_DIRS_ROOT")?).join(".molly")
        } else {
            std::env::var_os("MOLLY_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| dirs.home().map(|p| p.join(".molly")))?
        };
        let parent = dirs.data().parent()?;
        let profile = [parent.join("molly"), parent.join("Molly")]
            .into_iter()
            .find(|p| p.is_dir())
            .unwrap_or_else(|| parent.join("molly"));
        Some(Self {
            data: base.join("userdata"),
            storage: profile.join("Local Storage/leveldb"),
        })
    }
}

fn copy_file(from: &Path, to: &Path) -> Result<()> {
    if !from.symlink_metadata()?.is_file() {
        return Err("unexpected file type".into());
    }
    let mut file = super::private_write_options().create_new(true).open(to)?;
    io::copy(&mut fs::File::open(from)?, &mut file)?;
    file.sync_all()?;
    Ok(())
}

fn snapshot(source: &Source, backup: &Path, root: &Path) -> Result<()> {
    let db = source.data.join("state.sqlite");
    let lock = source.data.join("state.sqlite.lifecycle-lock");
    let stamp = || -> Result<_> {
        if lock.try_exists()? {
            return Err("earlier Molly is still running".into());
        }
        Ok([
            db.clone(),
            source.data.join("state.sqlite-wal"),
            source.data.join("settings.json"),
        ]
        .map(|p| {
            fs::metadata(p)
                .and_then(|m| Ok((m.len(), m.modified()?)))
                .ok()
        }))
    };
    let before = stamp()?;
    for name in [
        "state.sqlite",
        "state.sqlite-wal",
        "settings.json",
        "keybindings.json",
    ] {
        let from = source.data.join(name);
        if from.try_exists()? {
            copy_file(&from, &backup.join(name))?
        }
    }
    if before != stamp()? {
        return Err("earlier workspace changed during backup".into());
    }
    if source.storage.join("CURRENT").try_exists()? {
        let dest = backup.join("leveldb");
        fs::create_dir(&dest)?;
        for entry in fs::read_dir(&source.storage)? {
            let e = entry?;
            if e.file_type()?.is_file() && e.file_name() != "LOCK" {
                copy_file(&e.path(), &dest.join(e.file_name()))?;
            }
        }
    }
    if root.join(WORKSPACE_FILE).try_exists()? {
        copy_file(&root.join(WORKSPACE_FILE), &backup.join(WORKSPACE_FILE))?;
        let folder = root.join("threads");
        if folder.try_exists()? {
            fs::create_dir(backup.join("threads"))?;
            for entry in fs::read_dir(folder)? {
                let e = entry?;
                if e.path().extension().is_some_and(|s| s == "json") {
                    copy_file(&e.path(), &backup.join("threads").join(e.file_name()))?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn import(root: &Path, source: &Source, loaded: &Loaded) -> Result<bool> {
    if loaded.workspace.legacy_import.is_some() || !source.data.join("state.sqlite").try_exists()? {
        return Ok(false);
    }
    if loaded.recovery.read_only.is_some()
        || loaded.recovery.restored_backup
        || !loaded.recovery.unreadable_timelines.is_empty()
        || root
            .join("pending-save")
            .join(WORKSPACE_FILE)
            .try_exists()?
    {
        return Err("finish workspace recovery before importing".into());
    }
    // Read the original wire format, before load() moves pending deliveries into queues.
    let ws: Workspace = match read_optional(&root.join(WORKSPACE_FILE))? {
        Some(bytes) => Workspace::writable(&bytes)?,
        None => Workspace::default(),
    };
    let name = format!("before-import-{}", uuid::Uuid::now_v7());
    let backup = root.join(&name);
    fs::create_dir_all(root)?;
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&backup)?;
    let mut batch = match prepare(root, source, ws, &backup, name) {
        Ok(batch) => batch,
        Err(error) => {
            // Only discard our unpublished scratch copy. Never clean up after staging begins.
            let _ = fs::remove_dir_all(&backup);
            return Err(error);
        }
    };
    batch.save(root)?;
    Ok(true)
}

fn prepare(
    root: &Path,
    source: &Source,
    mut ws: Workspace,
    backup: &Path,
    name: String,
) -> Result<Batch> {
    snapshot(source, backup, root)?;
    let mut batch = Batch::default();
    let db = Connection::open_with_flags(
        backup.join("state.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    if db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? != "ok" {
        return Err("legacy database failed integrity check".into());
    }
    let mut projects = HashMap::new();
    let taken: Vec<_> = super::project_ids(&ws.projects, &ws.removed_projects, &ws.threads).collect();
    let mut project_ids = available_ids(ws.next_project_id, taken.iter().copied());
    let mut stmt = db.prepare("SELECT project_id,title,workspace_root FROM projection_projects WHERE deleted_at IS NULL AND kind='project' ORDER BY created_at,project_id")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let path: String = row.get(2)?;
        let id = if let Some(project) = ws.projects.iter().find(|p| p.path == path) {
            project.id
        } else if ws.removed_projects.iter().any(|p| p.path == path) {
            continue;
        } else {
            let id = project_ids.next().ok_or("no free project ID")?;
            ws.projects.push(Project {
                id,
                name: row.get(1)?,
                path,
            });
            id
        };
        projects.insert(row.get::<_, String>(0)?, id);
    }
    let mut ids = HashMap::new();
    ws.next_project_id = project_ids.next().ok_or("no free project ID")?;
    let mut taken = timeline_ids(root)?;
    taken.extend(super::chat_ids(&ws.threads));
    let mut chat_ids = available_ids(ws.next_thread_id, taken.iter().copied());
    let mut stmt = db.prepare("SELECT thread_id,title,project_id,is_pinned,archived_at IS NOT NULL,
        unixepoch(created_at),unixepoch(updated_at),model_selection_json,coalesce(worktree_path,working_directory)
        FROM projection_threads WHERE deleted_at IS NULL ORDER BY updated_at DESC,thread_id")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id = chat_ids.next().ok_or("no free chat ID")?;
        let mut t = Thread::new(
            id,
            row.get(1)?,
            projects.get(&row.get::<_, String>(2)?).copied(),
        );
        t.pinned = row.get(3)?;
        t.archived = row.get(4)?;
        t.created_at = row
            .get::<_, Option<i64>>(5)?
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0);
        t.updated_at = row
            .get::<_, Option<i64>>(6)?
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(t.created_at);
        if let Some(raw) = row.get::<_, Option<String>>(7)?
            && let Ok(selection) = serde_json::from_str::<Value>(&raw)
        {
            t.provider = provider(selection["provider"].as_str().unwrap_or_default()).into();
            t.model = selection["model"].as_str().map(str::to_owned);
        }
        t.cwd = row
            .get::<_, Option<String>>(8)?
            .filter(|s| Path::new(s).is_absolute());
        // A provider session id isn't portable. Continue with the saved transcript on first send.
        t.handoff_from = Some(t.provider.clone());
        ids.insert(row.get::<_, String>(0)?, id);
        batch.changes.insert(id, Some(Vec::new()));
        ws.threads.push(t);
    }
    ws.next_thread_id = chat_ids.next().ok_or("no free chat ID")?;
    let mut stmt = db.prepare("SELECT thread_id,role,text,attachments_json FROM projection_thread_messages ORDER BY thread_id,sequence,created_at,rowid")?;
    let mut rows = stmt.query([])?;
    let mut files = HashMap::new();
    while let Some(row) = rows.next()? {
        let Some(id) = ids.get(row.get::<_, String>(0)?.as_str()) else {
            continue;
        };
        let text: String = row.get(2)?;
        let items = batch.changes.get_mut(id).and_then(Option::as_mut).unwrap();
        items.push(Arc::new(match row.get::<_, String>(1)?.as_str() {
            "user" => Item::User {
                text,
                attachments: attachments(&source.data, backup, &mut files, row.get(3)?)?,
                context: vec![],
                checkpoint: None,
            },
            "assistant" => Item::Assistant { text },
            _ => Item::Notice {
                text,
                error: false,
                action: None,
            },
        }));
    }
    // What someone wrote beside a chat goes on the chat's board. The oldest databases have no notes.
    if let Ok(mut stmt) = db.prepare("SELECT thread_id,notes FROM projection_threads WHERE trim(notes) != ''") {
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id = ids.get(row.get::<_, String>(0)?.as_str());
            if let Some(t) = ws.threads.iter_mut().find(|t| Some(&t.id) == id) {
                let words: Vec<char> = row.get::<_, String>(1)?.chars().collect();
                let mut y = 0.0;
                // A note holds only so much, so longer words go on in the next one under it.
                for part in words.chunks(MAX_TEXT) {
                    let note = crate::board::model::Kind::note(part.iter().collect::<String>());
                    let h = crate::board::cards::natural_height(&note, NOTE_W).unwrap_or(MIN_H).min(MAX_H);
                    t.board.add(note, [0.0, y, NOTE_W, h], Author::You);
                    y += h + GAP;
                }
            }
        }
    }
    let local = local_settings(backup)?;
    let drafts = local["drafts"].get("state").unwrap_or(&local["drafts"]);
    if let Some(prompts) = drafts["draftsByThreadId"].as_object() {
        for (key, draft) in prompts {
            if let Some(&thread) = ids.get(key)
                && let Some(text) = draft["prompt"].as_str().filter(|t| !t.is_empty())
            {
                ws.drafts.push(crate::drafts::Draft {
                    thread: Some(thread),
                    text: text.into(),
                    ..Default::default()
                });
            }
        }
    }
    preferences(backup, &mut ws, &local)?;
    ws.version = VERSION;
    ws.legacy_import = Some(name);
    batch.workspace = serde_json::to_string(&ws)?;
    Ok(batch)
}

fn provider(id: &str) -> &str {
    match id {
        "claudeAgent" => "claude",
        "opencode2" => "opencode",
        other => other,
    }
}

fn attachments(
    data: &Path,
    backup: &Path,
    files: &mut HashMap<String, PathBuf>,
    raw: Option<String>,
) -> Result<Vec<Attachment>> {
    let Some(raw) = raw else { return Ok(vec![]) };
    let values: Value = serde_json::from_str(&raw)?;
    let mut out = vec![];
    for a in values.as_array().into_iter().flatten() {
        let Some(id) = a["id"].as_str() else { continue };
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            continue;
        }
        let base = data.join("attachments");
        let dir = if let Some(prefix) = id.strip_prefix("att_v2_").and_then(|s| s.get(..2)) {
            base.join("objects").join(prefix)
        } else {
            base.clone()
        };
        if !files.contains_key(id)
            && dir.is_dir()
            && dir.canonicalize()?.starts_with(data.canonicalize()?)
        {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                if entry.file_type()?.is_file()
                    && entry.path().file_stem().and_then(|s| s.to_str()) == Some(id)
                {
                    let dest = backup.join("attachments").join(entry.file_name());
                    fs::create_dir_all(backup.join("attachments"))?;
                    copy_file(&entry.path(), &dest)?;
                    files.insert(id.to_owned(), dest);
                    break;
                }
            }
        }
        let name = a["name"].as_str().unwrap_or(id).to_owned();
        if let Some(mut file) = files.get(id).and_then(|p| Attachment::from_path(p)) {
            file.name = name;
            out.push(file);
        } else {
            out.push(Attachment {
                path: base.join(id).to_string_lossy().into_owned(),
                name,
                image: None,
            });
        }
    }
    Ok(out)
}

fn local_settings(backup: &Path) -> Result<Value> {
    let path = backup.join("leveldb");
    if !path.exists() {
        return Ok(Value::Null);
    }
    use rusty_leveldb::{DB, LdbIterator, Options};
    let mut db = DB::open(
        path,
        Options {
            create_if_missing: false,
            ..Options::default()
        },
    )?;
    let mut iter = db.new_iter()?;
    let mut prefs = Value::Null;
    while let Some((key, value)) = iter.next() {
        let Some(key) = key.strip_prefix(b"_molly://app\0") else {
            continue;
        };
        let key = key.strip_prefix(&[1]).unwrap_or(key);
        if !matches!(
            key,
            b"molly:app-settings:v1" | b"molly:theme" | b"molly:composer-drafts:v1"
        ) {
            continue;
        }
        let text = match value.split_first() {
            Some((1, bytes)) => bytes.iter().map(|b| char::from(*b)).collect::<String>(),
            Some((0, bytes)) => String::from_utf16(
                &bytes
                    .as_chunks::<2>().0.iter()
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect::<Vec<_>>(),
            )?,
            _ => continue,
        };
        if let Ok(json) = serde_json::from_str::<Value>(&text) {
            prefs[match key {
                b"molly:theme" => "theme",
                b"molly:composer-drafts:v1" => "drafts",
                _ => "app",
            }] = json;
        }
    }
    Ok(prefs)
}

fn preferences(backup: &Path, ws: &mut Workspace, local: &Value) -> Result<()> {
    let raw = read_optional(&backup.join("settings.json"))?;
    let json = raw
        .as_deref()
        .map(serde_json::from_slice::<Value>)
        .transpose()?
        .unwrap_or_default();
    let server = json.get("settings").unwrap_or(&json);

    let app = &local["app"];
    let s = &mut ws.settings;
    let ui = &mut ws.ui;
    // 0.2.0 wrote defaults even on first launch. Keep newer non-default choices.
    if server["defaultThreadEnvMode"] == "worktree" && s.default_env == EnvMode::Local {
        s.default_env = EnvMode::Worktree;
        if ui.env_mode == EnvMode::Local {
            ui.env_mode = EnvMode::Worktree
        }
    }
    if s.clone_dir.is_empty()
        && let Some(dir) = server["addProjectBaseDirectory"].as_str()
    {
        s.clone_dir = dir.into()
    }
    if let Some(v) = server["enableAssistantStreaming"].as_bool() {
        s.assistant_streaming = v
    }
    if let Some(v) = server["enableProviderUpdateChecks"].as_bool() {
        s.provider_update_checks = v
    }
    if let Some(providers) = server["providers"].as_object() {
        for (id, config) in providers {
            let mapped = provider(id).to_string();
            if id != "opencode2"
                && config["enabled"] == false
                && !ui.disabled_providers.contains(&mapped)
            {
                ui.disabled_providers.push(mapped)
            }
        }
    }
    if s.color_mode == ColorMode::System {
        s.color_mode = match local["theme"]["mode"].as_str() {
            Some("dark") => ColorMode::Dark,
            Some("light") => ColorMode::Light,
            _ => ColorMode::System,
        }
    }
    if app["followUpBehavior"] == "steer" {
        s.followup_behavior = FollowupBehavior::Steer
    }
    if app["sidebarThreadSortOrder"] == "created_at" {
        ui.chat_sort = ChatSort::NewestFirst
    }
    s.use_24h_time |= app["timestampFormat"] == "24-hour";
    s.confirm_archive |= app["confirmThreadArchive"] == true;
    s.confirm_delete &= app["confirmThreadDelete"] != false;
    s.diff_line_wrap |= app["diffWordWrap"] == true;
    s.activity_toasts &= app["enableTaskCompletionToasts"] != false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{load, timeline_path, write_atomic};
    struct Fixture {
        root: PathBuf,
        source: Source,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.root.parent().unwrap());
        }
    }
    fn fixture() -> Fixture {
        let base = std::env::temp_dir().join(format!("molly-import-{}", uuid::Uuid::now_v7()));
        let data = base.join("old");
        fs::create_dir_all(data.join("attachments")).unwrap();
        fs::write(data.join("attachments/file1.png"), b"sample").unwrap();
        let db = Connection::open(data.join("state.sqlite")).unwrap();
        db.execute_batch(r#"CREATE TABLE projection_projects(project_id,title,workspace_root,kind,deleted_at,created_at);
        INSERT INTO projection_projects VALUES('a','Demo','/demo','project',NULL,NULL);
        CREATE TABLE projection_threads(thread_id,title,project_id,is_pinned,archived_at,created_at,updated_at,model_selection_json,worktree_path,working_directory,deleted_at);
        INSERT INTO projection_threads VALUES('one','One','a',1,NULL,'2026-01-01','2026-01-02','{"provider":"claudeAgent","model":"test"}',NULL,NULL,NULL),
        ('two','Archived','a',0,'2026-01-02','2026-01-01','2026-01-01',NULL,NULL,NULL,NULL),
        ('gone','Deleted','a',0,NULL,NULL,NULL,NULL,NULL,NULL,'2026-01-02');
        CREATE TABLE projection_thread_messages(thread_id,role,text,attachments_json,sequence,created_at);
        INSERT INTO projection_thread_messages VALUES('one','assistant','café ☕',NULL,2,NULL),('one','user','question','[{"id":"file1","name":"photo.png"}]',1,NULL),('gone','user','gone',NULL,3,NULL);"#).unwrap();
        fs::write(data.join("settings.json"),br#"{"settings":{"defaultThreadEnvMode":"worktree","enableAssistantStreaming":false,"enableProviderUpdateChecks":false,"providers":{"cursor":{"enabled":false}}}}"#).unwrap();
        Fixture {
            root: base.join("new"),
            source: Source {
                data,
                storage: base.join("leveldb"),
            },
        }
    }

    #[test]
    fn import_and_restart_preserve_history_and_preferences() -> Result<()> {
        let f = fixture();
        let path = f.source.data.join("state.sqlite");
        let original = fs::read(&path)?;
        let mut prefs = rusty_leveldb::DB::open(&f.source.storage, Default::default())?;
        prefs.put(
            b"_molly://app\0\x01molly:app-settings:v1",
            b"\x01{\"diffWordWrap\":true,\"confirmThreadArchive\":true}",
        )?;
        prefs.put(b"_molly://app\0\x01molly:theme", b"\x01{\"mode\":\"dark\"}")?;
        prefs.put(
            b"_molly://app\0\x01molly:composer-drafts:v1",
            b"\x01{\"state\":{\"draftsByThreadId\":{\"one\":{\"prompt\":\"unfinished\"}}}}",
        )?;
        prefs.close()?;
        assert!(import(&f.root, &f.source, &load(&f.root))?);
        let saved = load(&f.root);
        assert!(!import(&f.root, &f.source, &saved)?);
        let ws = &saved.workspace;
        assert_eq!(ws.threads.len(), 2);
        assert_eq!(ws.drafts[0].text, "unfinished");
        assert_eq!(ws.drafts[0].thread, Some(1));
        assert_eq!(ws.threads[0].project, Some(ws.projects[0].id));
        assert_eq!(ws.threads[0].provider, "claude");
        assert!(ws.threads[0].pinned && ws.threads[1].archived);
        assert_eq!(ws.ui.env_mode, EnvMode::Worktree);
        assert_eq!(ws.ui.disabled_providers, ["cursor"]);
        assert!(ws.settings.diff_line_wrap && ws.settings.confirm_archive);
        assert!(!ws.settings.assistant_streaming && !ws.settings.provider_update_checks);
        assert_eq!(ws.settings.color_mode, ColorMode::Dark);
        let items = &saved.timelines[&1];
        let Item::User { attachments, .. } = &items[0] else {
            panic!()
        };
        assert_eq!(fs::read(&attachments[0].path)?, b"sample");
        assert!(matches!(&items[1],Item::Assistant{text} if text=="café ☕"));
        assert_eq!(original, fs::read(path)?);
        Ok(())
    }

    #[test]
    fn what_was_written_beside_a_chat_is_on_its_board() -> Result<()> {
        let f = fixture();
        let db = Connection::open(f.source.data.join("state.sqlite"))?;
        db.execute_batch("ALTER TABLE projection_threads ADD COLUMN notes; UPDATE projection_threads SET notes='Ask Sam\nabout the tap' WHERE thread_id='one'; UPDATE projection_threads SET notes='  ' WHERE thread_id='two';")?;
        drop(db);
        assert!(import(&f.root, &f.source, &load(&f.root))?);
        let threads = load(&f.root).workspace.threads;
        assert_eq!(threads[0].board.cards.len(), 1);
        assert_eq!(threads[0].board.cards[0].kind, crate::board::model::Kind::note("Ask Sam\nabout the tap"));
        assert!(threads[1].board.is_blank());

        let f = fixture();
        let long = "ä".repeat(crate::board::model::MAX_TEXT + 10);
        let db = Connection::open(f.source.data.join("state.sqlite"))?;
        db.execute("ALTER TABLE projection_threads ADD COLUMN notes", [])?;
        db.execute("UPDATE projection_threads SET notes=?1 WHERE thread_id='one'", [&long])?;
        drop(db);
        assert!(import(&f.root, &f.source, &load(&f.root))?);
        let cards = &load(&f.root).workspace.threads[0].board.cards;
        let kept: String = cards.iter().map(|c| match &c.kind { crate::board::model::Kind::Note { text, .. } => text.as_str(), _ => "" }).collect();
        assert_eq!(kept, long);
        Ok(())
    }

    #[test]
    fn importing_at_the_id_limit_skips_unindexed_timelines() -> Result<()> {
        let f = fixture();
        let mut ws = Workspace::default();
        ws.projects.push(Project { id: usize::MAX, name: "Existing".into(), path: "/existing".into() });
        ws.threads.push(Thread::new(usize::MAX, "Old".into(), None));
        write_atomic(&f.root.join(WORKSPACE_FILE), &serde_json::to_vec(&ws)?)?;
        write_atomic(&timeline_path(&f.root, 1), b"unindexed")?;
        assert!(import(&f.root, &f.source, &load(&f.root))?);
        let saved = load(&f.root);
        assert!(saved.workspace.read_only().is_none());
        assert_eq!(saved.workspace.projects.len(), 2);
        assert_eq!(saved.workspace.threads.len(), 3);
        assert!(saved.workspace.threads.iter().all(|t| t.id != 1));
        assert_eq!(fs::read(timeline_path(&f.root, 1))?, b"unindexed");
        Ok(())
    }

    #[test]
    fn merge_preserves_newer_chat_and_existing_project() -> Result<()> {
        let f = fixture();
        let mut ws = Workspace::default();
        ws.threads.push(Thread::new(1, "One".into(), Some(42)));
        ws.projects.push(Project {
            id: 42,
            name: "New name".into(),
            path: "/demo".into(),
        });
        ws.ui.disabled_providers.push("pi".into());
        ws.settings.color_mode = ColorMode::Light;
        ws.active_thread = Some(1);
        write_atomic(&f.root.join(WORKSPACE_FILE), &serde_json::to_vec(&ws)?)?;
        let file = timeline_path(&f.root, 1);
        let bytes = br#"[{"kind":"assistant","text":"new"}]"#;
        write_atomic(&file, bytes)?;
        assert!(import(&f.root, &f.source, &load(&f.root))?);
        let saved = load(&f.root);
        let ws = saved.workspace;
        assert_eq!(ws.threads.len(), 3);
        assert_eq!(ws.projects.len(), 1);
        assert_eq!(ws.threads[1].project, Some(42));
        assert_eq!(ws.active_thread, Some(1));
        assert_eq!(ws.settings.color_mode, ColorMode::Light);
        assert_eq!(ws.ui.disabled_providers, ["pi", "cursor"]);
        assert_eq!(fs::read(file)?, bytes);
        assert_eq!(
            fs::read(timeline_path(&f.root.join(ws.legacy_import.unwrap()), 1))?,
            bytes
        );
        Ok(())
    }

    #[test]
    fn busy_and_corrupt_databases_do_not_publish_partial_imports() -> Result<()> {
        let f = fixture();
        let lock = f.source.data.join("state.sqlite.lifecycle-lock");
        fs::create_dir(&lock)?;
        assert!(import(&f.root, &f.source, &load(&f.root)).is_err());
        fs::remove_dir(lock)?;
        let db = f.source.data.join("state.sqlite");
        let bytes = fs::read(&db)?;
        fs::write(&db, b"bad")?;
        assert!(import(&f.root, &f.source, &load(&f.root)).is_err());
        assert!(!f.root.join(WORKSPACE_FILE).exists());
        assert_eq!(fs::read_dir(&f.root)?.count(), 0);
        fs::write(db, bytes)?;
        assert!(import(&f.root, &f.source, &load(&f.root))?);
        Ok(())
    }
}
