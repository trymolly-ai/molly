//! Saving and restoring a workspace through the store.

use super::*;
use crate::tests::hermetic;
use crate::thread::{Item, Thread};

// Captured from Molly 0.2.0 after recovering an interrupted local turn.
fn workspace_v1() -> PathBuf {
    let root = std::env::temp_dir().join(format!("molly-v1-{}", uuid::Uuid::now_v7()));
    write_atomic(&root.join(WORKSPACE_FILE), include_bytes!("../fixtures/workspace-v1/workspace.json")).unwrap();
    write_atomic(&timeline_path(&root, 7), include_bytes!("../fixtures/workspace-v1/threads/7.json")).unwrap();
    write_atomic(&timeline_path(&root, 8), include_bytes!("../fixtures/workspace-v1/threads/8.json")).unwrap();
    root
}

#[test]
fn workspace_v1_survives_edit_save_and_reopen() {
    let root = workspace_v1();
    for name in ["River", "Edited profile"] {
        let (mut store, loaded) = Store::open_at(root.clone());
        assert_eq!(store.alert(), None);
        let mut s = hermetic();
        s.apply_workspace(loaded);
        assert_eq!(s.profile_name.text, name);
        assert_eq!(s.host_id.id, "fixture-mac");
        assert_eq!(s.active_thread, Some(7));
        assert_eq!((s.next_project_id, s.next_thread_id), (3, 12));
        assert_eq!(s.removed_projects[0].name, "Field notes");
        assert!(s.threads[0].pinned && s.threads[1].archived);
        assert_eq!(s.threads[0].project, Some(2));
        assert_eq!(s.threads[1].items.len(), 1);
        assert!(matches!(&s.threads[0].items[..], [
            Item::User { text: prompt, .. },
            Item::Assistant { text: reply },
            Item::Notice { error: true, .. }
        ] if prompt == "Review the import." && reply == "The import preserves every project."));
        assert_eq!(s.composer.text, "Keep both lines.\nInclude café and 雪.");
        assert_eq!(s.saved_drafts()[0].text, "Plan the next release");
        assert_eq!(s.window_text["chat-7"].text, "Follow up in the detached window");
        assert_eq!(s.saved_tasks[0]["name"], "Weekly digest");
        assert!(s.settings.rich_text_composer);
        s.profile_name.text = "Edited profile".into();
        store.sync(&s);
        assert!(store.saved());
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn one_limit_for_an_agents_models_becomes_each_models_own() {
    let root = workspace_v1();
    let path = root.join(WORKSPACE_FILE);
    let mut ws: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let model = |id: &str, provider| {
        serde_json::to_value(crate::agent::models::ModelOption {
            id: id.into(),
            name: id.into(),
            provider,
            ..Default::default()
        })
        .unwrap()
    };
    ws["settings"]["codex_auto_compact"] = 300_000.into();
    ws["ui"]["auto_compact"] = 200_000.into();
    ws["ui"]["agent_models"] = vec![model("opus", "claude"), model("sol", "codex"), model("other", "cursor")].into();
    write_atomic(&path, &serde_json::to_vec(&ws).unwrap()).unwrap();
    // "Default model" is one of an agent's models too; the test looks at the named ones.
    let limits = |s: &Molly| {
        s.settings.context_limits.clone().into_iter().filter(|(key, _)| !key.ends_with(":default")).collect::<Vec<_>>()
    };
    let (mut store, loaded) = Store::open_at(root.clone());
    let mut s = hermetic();
    s.apply_workspace(loaded);
    assert_eq!(limits(&s), [("claude:opus".to_owned(), 200_000), ("codex:sol".to_owned(), 300_000)]);
    // Saved, it's gone from the old place, so a limit turned off later stays off.
    s.settings.context_limits.remove("claude:opus");
    store.sync(&s);
    assert!(store.saved());
    let mut s = hermetic();
    s.apply_workspace(Store::open_at(root.clone()).1);
    assert_eq!(limits(&s), [("codex:sol".to_owned(), 300_000)]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_tools_come_back_beside_the_chat_and_never_over_it() {
    let root = workspace_v1();
    let opened = |width: f32, tools: fn(&mut Molly)| {
        let (mut store, loaded) = Store::open_at(root.clone());
        let mut s = hermetic();
        s.apply_workspace(loaded);
        if !s.rail.is_open() {
            s.rail.toggle();
        }
        tools(&mut s);
        store.sync(&s);
        assert!(store.saved());
        let mut s = hermetic();
        s.apply_workspace(Store::open_at(root.clone()).1);
        let mut rt = rune::Runtime::new(s, crate::shell::view, (width, 700.0), rune::Env::new(false, 1.0));
        rt.poll = Some(crate::poll);
        rt.frame(0.0);
        let first = rt.find("back-right-page").is_some();
        rt.settle_all();
        rt.frame(0.1);
        assert_eq!(first, rt.find("back-right-page").is_some(), "it's where it stays from the first frame");
        rt
    };
    let files = |s: &mut Molly| {
        s.rail_tab = crate::state::RailTab::Files;
        s.open_project_folder(&std::env::temp_dir());
    };
    assert!(opened(1240.0, files).find("back-right-page").is_some());
    let mut narrow = opened(700.0, files);
    assert!(narrow.find("back-right-page").is_none() && !narrow.state.rail.is_open());
    narrow.update(|s, _| s.rail.toggle());
    narrow.frame(0.1);
    assert!(narrow.find("back-right-page").is_some(), "its key opens it as ever");
    let mut resized = opened(1240.0, files);
    for (width, beside) in [(700.0, false), (1240.0, true), (700.0, false)] {
        resized.set_viewport((width, 700.0), 1.0);
        resized.frame(0.1);
        assert_eq!(
            resized.find("back-right-page").is_some(),
            beside && resized.state.rail.is_open(),
            "never over the chat at {width}"
        );
        resized.settle_all();
        resized.frame(0.1);
        assert_eq!(resized.find("back-right-page").is_some(), beside, "at {width}");
    }
    let nowhere = opened(1240.0, |s| {
        s.rail_tab = crate::state::RailTab::Files;
        (s.active_thread, s.active_project) = (None, None);
    });
    assert!(nowhere.find("back-right-page").is_none(), "nothing to show");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn extreme_ids_and_unindexed_history_survive_new_projects_and_forks() {
    for hint in [1, 12, usize::MAX - 1, usize::MAX] {
        let root = workspace_v1();
        let mut ws = load(&root).workspace;
        ws.next_project_id = hint;
        ws.next_thread_id = hint;
        ws.removed_projects[0].id = usize::MAX;
        ws.threads[1].id = usize::MAX;
        std::fs::rename(timeline_path(&root, 8), timeline_path(&root, usize::MAX)).unwrap();
        write_atomic(&root.join(WORKSPACE_FILE), &serde_json::to_vec(&ws).unwrap()).unwrap();
        let unindexed = [1, 3, 9, 12, 14, usize::MAX - 1];
        for id in unindexed {
            write_atomic(&timeline_path(&root, id), b"unindexed history").unwrap();
        }
        let (store, loaded) = Store::open_at(root.clone());
        let mut s = hermetic();
        s.apply_workspace(loaded);
        s.store = Some(store);
        let mut used = HashSet::from([7, usize::MAX]);
        let mut projects = HashSet::from([2, usize::MAX]);
        for n in 0..4 {
            let path = root.join(format!("New project {n}"));
            std::fs::create_dir(&path).unwrap();
            s.open_project_folder(&path);
            assert!(projects.insert(s.active_project.unwrap()));
            let id = s.fork_thread(7, 0).unwrap();
            assert!(used.insert(id) && !unindexed.contains(&id), "reused {id} from {hint}");
        }
        let mut store = s.store.take().unwrap();
        store.sync(&s);
        assert!(store.saved());
        drop(store);
        let saved = load(&root);
        assert_eq!(saved.timelines[&usize::MAX].len(), 1);
        assert_eq!(saved.workspace.threads.len(), used.len());
        for id in unindexed {
            assert_eq!(std::fs::read(timeline_path(&root, id)).unwrap(), b"unindexed history");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn newer_and_ambiguous_workspaces_never_lose_their_original_bytes() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/workspace-v1/workspace.json")).unwrap();
    let mut newer = fixture.clone();
    newer["version"] = (VERSION + 1).into();
    newer["future_draft"] = "Only the newer app understands this".into();
    let mut incompatible = newer.clone();
    incompatible["settings"]["color_mode"] = "FutureMode".into();
    let mut chats = fixture.clone();
    chats["threads"][1]["id"] = 7.into();
    let mut projects = fixture.clone();
    projects["projects"] = projects["removed_projects"].clone();

    for value in [newer, incompatible, chats, projects] {
        let bytes = serde_json::to_vec(&value).unwrap();
        for file in [WORKSPACE_FILE, "pending-save/workspace.json", WORKSPACE_BACKUP] {
            let root = workspace_v1();
            if file == WORKSPACE_BACKUP {
                std::fs::remove_file(root.join(WORKSPACE_FILE)).unwrap();
            } else {
                write_atomic(&root.join(WORKSPACE_BACKUP), &serde_json::to_vec(&fixture).unwrap()).unwrap();
            }
            write_atomic(&root.join(file), &bytes).unwrap();
            let primary = read_optional(&root.join(WORKSPACE_FILE)).unwrap();
            let (mut store, loaded) = Store::open_at(root.clone());
            assert!(store.write_protected(), "{file} should open read-only");
            if serde_json::from_slice::<Workspace>(&bytes).is_ok() {
                assert_eq!(loaded.workspace.profile_name.as_deref(), Some("River"));
                assert_eq!(loaded.timelines[&7].len(), 3);
            }
            store.sync(&hermetic());
            assert!(!store.saved());
            drop(store);
            assert_eq!(std::fs::read(root.join(file)).unwrap(), bytes);
            assert_eq!(read_optional(&root.join(WORKSPACE_FILE)).unwrap(), primary);
            assert_eq!(
                std::fs::read(timeline_path(&root, 7)).unwrap(),
                include_bytes!("../fixtures/workspace-v1/threads/7.json")
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}

#[test]
fn a_rollback_keeps_a_newer_backup_even_with_a_readable_primary() {
    for pending in [false, true] {
        let root = workspace_v1();
        let backup = root.join(WORKSPACE_BACKUP);
        let newer = br#"{"version":2,"settings":{"color_mode":"FutureMode"},"future_draft":"Keep this"}"#;
        write_atomic(&backup, newer).unwrap();
        let primary = std::fs::read(root.join(WORKSPACE_FILE)).unwrap();
        let staged = root.join("pending-save").join(WORKSPACE_FILE);
        if pending {
            write_atomic(&staged, br#"{"profile_name":"Pending"}"#).unwrap();
        }
        let (mut store, loaded) = Store::open_at(root.clone());
        let mut s = hermetic();
        s.apply_workspace(loaded);
        s.profile_name = rune::TextEdit::new("Change after rollback");
        store.sync(&s);
        store.flush();
        assert_eq!(std::fs::read(&backup).unwrap(), newer);
        assert_eq!(std::fs::read(root.join(WORKSPACE_FILE)).unwrap(), primary);
        assert_eq!(staged.exists(), pending);
        assert!(store.write_protected());
        assert_eq!(s.active_thread, Some(7));
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn protected_composers_keep_new_and_detached_drafts_until_they_can_be_saved() {
    for whole_workspace in [true, false] {
        let root = workspace_v1();
        if whole_workspace {
            write_atomic(&root.join(WORKSPACE_BACKUP), br#"{"version":2}"#).unwrap();
        } else {
            std::fs::remove_file(timeline_path(&root, 7)).unwrap();
            std::fs::create_dir(timeline_path(&root, 7)).unwrap();
        }
        let (store, loaded) = Store::open_at(root.clone());
        let mut s = hermetic();
        s.apply_workspace(loaded);
        s.store = Some(store);
        let draft = "  Keep this draft.\nEven its spacing.  ";
        s.composer = rune::TextEdit::new(draft);
        s.submit_composer();
        assert_eq!(s.composer.text, draft);
        s.window_text.insert("chat-7".into(), rune::TextEdit::new(draft));
        s.send_draft_from("chat-7", 7);
        assert_eq!(s.window_text["chat-7"].text, draft);
        assert!(s.threads[0].queued.is_empty() && s.threads[0].held.is_empty());
        if whole_workspace {
            let items = s.threads[0].items.clone();
            s.send_again(7, 2);
            assert_eq!(s.threads[0].items, items);
            s.start_new_chat();
            s.sync_draft();
            s.composer = rune::TextEdit::new(draft);
            s.send_composer();
            assert_eq!(s.composer.text, draft);
            assert_eq!(s.active_thread, None);
            assert_eq!(s.threads.len(), 2);
        }
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn conflicts_identify_both_names_and_never_bind_the_same_chat_twice() {
    let root = workspace_v1();
    for (input, first, second) in [
        (r#"{"threads":[{"id":7,"title":"Paper"},{"id":7,"title":"Glass"}]}"#, "Paper", "Glass"),
        (r#"{"projects":[{"id":1,"name":"Lab","path":"/Lab"},{"id":1,"name":"Labs","path":"/Labs"}]}"#, "Lab", "Labs"),
    ] {
        let path = root.join(WORKSPACE_FILE);
        write_atomic(&path, input.as_bytes()).unwrap();
        let (store, loaded) = Store::open_at(root.clone());
        let mut s = hermetic();
        s.apply_workspace(loaded);
        let alert = store.alert().unwrap();
        assert!(alert.contains(first) && alert.contains(second), "{alert}");
        assert!(store.write_protected());
        assert_eq!(s.threads.len() + s.projects.len(), 1);
        if let Some(t) = s.threads.first() {
            assert_eq!(t.items.len(), 3);
        }
        assert_eq!(std::fs::read_to_string(path).unwrap(), input);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn chat_allocation_reserves_case_variants_on_case_insensitive_volumes() {
    let root = workspace_v1();
    let orphan = root.join("threads/12.JSON");
    write_atomic(&orphan, b"older chat").unwrap();
    let (store, loaded) = Store::open_at(root.clone());
    let mut s = hermetic();
    s.apply_workspace(loaded);
    s.store = Some(store);
    let fresh = s.allocate_chat_id();
    s.threads.push(Thread::new(fresh, "New chat".into(), None));
    s.persist_now();
    assert!(s.store.as_mut().unwrap().saved());
    assert_eq!(std::fs::read(orphan).unwrap(), b"older chat");
    assert_ne!(fresh, 12);
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_atomic_write_only_replaces_the_destination_after_staging_succeeds() {
    let root = std::env::temp_dir().join(format!("molly-atomic-{}", uuid::Uuid::now_v7()));
    let path = root.join(WORKSPACE_FILE);
    write_atomic(&path, b"previous").unwrap();
    let tmp = path.with_extension("json.tmp");
    assert!(!tmp.exists());
    std::fs::create_dir(&tmp).unwrap();
    assert!(write_atomic(&path, b"next").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"previous");
    std::fs::remove_dir(&tmp).unwrap();
    write_atomic(&path, b"next").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"next");
    assert!(!tmp.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn composer_preferences_round_trip_with_backward_compatible_defaults() {
    use crate::state::{FollowupBehavior, SendShortcut, SettingsState};
    let old: SettingsState = serde_json::from_str("{}").unwrap();
    assert_eq!(old.send_shortcut, SendShortcut::EnterSends);
    assert_eq!(old.followup_behavior, FollowupBehavior::Queue);
    assert!(old.resize_image_attachments);
    assert!(!old.rich_text_composer);
    let mut s = hermetic();
    s.settings.send_shortcut = SendShortcut::CmdEnterSends;
    s.settings.followup_behavior = FollowupBehavior::Steer;
    s.settings.resize_image_attachments = false;
    s.settings.rich_text_composer = true;
    let workspace: Workspace = serde_json::from_str(&workspace_json(&s)).unwrap();
    assert_eq!(workspace.settings.send_shortcut, SendShortcut::CmdEnterSends);
    assert_eq!(workspace.settings.followup_behavior, FollowupBehavior::Steer);
    assert!(!workspace.settings.resize_image_attachments);
    assert!(workspace.settings.rich_text_composer);
}

#[test]
fn appearance_preferences_round_trip_with_backward_compatible_defaults() {
    use crate::state::{Contrast, GlassOpacity, SettingsState};
    let old: SettingsState = serde_json::from_str("{}").unwrap();
    assert_eq!(old.contrast, Contrast::Standard);
    assert_eq!(old.glass_opacity, GlassOpacity::Standard);
    assert!(old.active_theme.is_none());
    let mut s = hermetic();
    s.settings.contrast = Contrast::High;
    s.settings.glass_opacity = GlassOpacity::Opaque;
    s.settings.themes[1] = Some("sample.colors/Sample".into());
    let workspace: Workspace = serde_json::from_str(&workspace_json(&s)).unwrap();
    assert_eq!(workspace.settings.contrast, Contrast::High);
    assert_eq!(workspace.settings.glass_opacity, GlassOpacity::Opaque);
    assert_eq!(workspace.settings.themes, [None, Some("sample.colors/Sample".into())]);
}

#[test]
fn reopening_a_removed_project_recovers_its_chats_after_reload() {
    let mut s = hermetic();
    let path = std::env::temp_dir();
    s.open_project_folder(&path);
    let id = s.active_project.unwrap();
    let mut local = Thread::new(1, "Local chat".into(), Some(id));
    local.cwd = Some(path.to_string_lossy().into_owned());
    let mut worktree = Thread::new(2, "Worktree chat".into(), Some(id));
    worktree.cwd = Some(path.join("separate-checkout").to_string_lossy().into_owned());
    worktree.worktree_branch = Some("molly/worktree".into());
    s.threads.extend([local, worktree]);
    s.remove_project(id);

    let workspace = serde_json::from_str(&workspace_json(&s)).unwrap();
    let mut restored = hermetic();
    restored.apply_workspace(Loaded {
        workspace,
        timelines: HashMap::new(),
        backfilled: false,
        recovery: Default::default(),
        themes: Ok(Vec::new()),
    });
    assert!(restored.projects.is_empty(), "removed projects stay hidden on reload");
    assert!(restored.sidebar_order().is_empty());

    restored.open_project_folder(&path);
    assert_eq!(restored.active_project, Some(id), "reopening restores the original project");
    assert!(restored.threads.iter().all(|t| t.project == restored.active_project));
    assert_eq!(restored.sidebar_order(), [2, 1]);
}

#[test]
fn a_project_that_left_with_its_folder_is_told_from_one_removed_by_hand_after_reload() {
    let mut s = hermetic();
    let project = |id, name: &str| Project { id, name: name.into(), path: format!("/nowhere/{name}") };
    s.projects = vec![project(41, "gone")];
    s.removed_projects = vec![project(42, "by-hand")];
    s.look_at_projects(crate::project_folders::Drives::here);
    // One on a drive in a place of its own is known for that after a restart without the drive.
    s.project_folders.drives.insert("/home/ada/nas/site".into(), "/home/ada/nas".into());
    let ws: Workspace = serde_json::from_str(&workspace_json(&s)).unwrap();
    assert_eq!(ws.project_drives, s.project_folders.drives);
    assert_eq!(ws.removed_projects.iter().map(|p| p.id).collect::<Vec<_>>(), [42, 41]);
    assert_eq!(ws.left_projects.into_iter().collect::<Vec<_>>(), [41]);
    // A file from before says nothing about it, so nothing in it comes back by itself.
    let older = workspace_json(&s).replace("left_projects", "unknown_projects");
    assert!(serde_json::from_str::<Workspace>(&older).unwrap().left_projects.is_empty());
}

#[test]
fn saved_catalog_preserves_provider_defaults_and_reads_older_models() {
    let mut s = hermetic();
    let mut ui: UiPrefs =
        serde_json::from_str(r#"{"agent_models":[{"provider":"codex","id":"a","name":"A"}]}"#).unwrap();
    let mut model = ui.agent_models.pop().unwrap();
    assert_eq!(model.default_effort, None);
    model.default_effort = Some("medium".into());
    s.set_agent_models("codex", vec![model.clone()]);
    let workspace = serde_json::from_str(&workspace_json(&s)).unwrap();
    let mut restored = hermetic();
    restored.apply_workspace(Loaded {
        workspace,
        timelines: HashMap::new(),
        backfilled: false,
        recovery: Default::default(),
        themes: Ok(Vec::new()),
    });
    assert_eq!(restored.find_model("a"), Some(&model));
}

#[test]
fn a_workspace_round_trips_through_disk() {
    let root = std::env::temp_dir().join(format!("molly-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    let mut s = hermetic();
    let (store, loaded) = Store::open_at(root.clone());
    assert!(loaded.workspace.threads.is_empty());
    assert_eq!(store.alert(), None, "a missing workspace is a normal first launch");
    s.store = Some(store);
    let mut t = Thread::new(7, "Port Molly".into(), None);
    t.session_id = Some("sess-9".into());
    t.held.push(crate::thread::Prompt::new("send me later", Vec::new()));
    t.queued.push(crate::thread::Prompt::new("queued later", Vec::new()));
    t.controls = vec![crate::thread::Control {
        id: "model".into(),
        name: "Model".into(),
        kind: crate::thread::ControlKind::Model,
        current: "gemini-4".into(),
        choices: vec![crate::thread::Choice {
            value: "gemini-4".into(),
            name: "Gemini 4".into(),
            description: String::new(),
        }],
        boolean: false,
    }];
    t.push(Item::User { text: "hello".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.push(Item::Assistant { text: "hi **there**".into() });
    s.threads.push(t);
    s.next_thread_id = 8;
    s.active_thread = Some(7);
    s.permission = crate::state::Permission::AcceptEdits;
    let host_id = s.host_id.clone();
    s.hosts.push(crate::hosts::PairedHost {
        id: "host-1".into(),
        name: "VPS".into(),
        address: "/tmp/host.sock".into(),
        access: crate::hosts::HostAccess::Approval,
        endpoint: None,
    });
    s.persist_now();
    s.store.take().unwrap().flush();
    assert_eq!(std::fs::read(root.join(WORKSPACE_FILE)).unwrap(), std::fs::read(root.join(WORKSPACE_BACKUP)).unwrap());

    let (_, loaded) = Store::open_at(root.clone());
    let ws = loaded.workspace;
    assert_eq!(ws.threads.len(), 1);
    assert_eq!(ws.threads[0].title, "Port Molly");
    assert_eq!(ws.threads[0].session_id.as_deref(), Some("sess-9"));
    assert_eq!(
        ws.threads[0].controls,
        vec![crate::thread::Control {
            id: "model".into(),
            name: "Model".into(),
            kind: crate::thread::ControlKind::Model,
            current: "gemini-4".into(),
            choices: vec![crate::thread::Choice {
                value: "gemini-4".into(),
                name: "Gemini 4".into(),
                description: String::new()
            }],
            boolean: false,
        }],
        "the agent's last model list comes back with the chat"
    );
    assert_eq!(ws.active_thread, Some(7));
    assert_eq!(ws.ui.permission, crate::state::Permission::AcceptEdits);
    assert_eq!(ws.host_id, Some(host_id), "this Mac keeps its identity");
    assert_eq!(ws.hosts.len(), 1, "a paired machine survives a restart");
    assert_eq!((ws.hosts[0].name.as_str(), ws.hosts[0].access), ("VPS", crate::hosts::HostAccess::Approval));
    assert_eq!(loaded.timelines[&7].len(), 2);
    assert_eq!(ws.threads[0].held.len(), 1, "a message waiting at quit is saved");
    assert_eq!(ws.threads[0].held[0].text, "send me later");
    assert_eq!(ws.threads[0].queued.len(), 1, "a message queued behind a busy agent is saved");
    assert_eq!(ws.threads[0].queued[0].text, "queued later");

    // Deleting a thread removes its timeline file.
    let mut s = hermetic();
    let (store, _) = Store::open_at(root.clone());
    s.store = Some(store);
    s.persist_now();
    s.store.take().unwrap().flush();
    assert!(!root.join("threads/7.json").exists());
    assert_eq!(std::fs::read(root.join(WORKSPACE_FILE)).unwrap(), std::fs::read(root.join(WORKSPACE_BACKUP)).unwrap());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_corrupt_workspace_recovers_its_backup_without_replacing_earlier_damage() {
    let root = std::env::temp_dir().join(format!("molly-backup-{}", uuid::Uuid::now_v7()));
    let mut s = hermetic();
    let mut chat = Thread::new(1, "Saved chat".into(), None);
    chat.push(Item::Assistant { text: "Saved reply".into() });
    s.threads.push(chat);
    let (mut store, _) = Store::open_at(root.clone());
    store.sync(&s);
    assert!(store.saved());
    drop(store);

    let primary = root.join(WORKSPACE_FILE);
    let first_bad = root.join("workspace.json.bad");
    std::fs::write(&primary, b"{corrupt").unwrap();
    std::fs::write(&first_bad, b"earlier damage").unwrap();
    let (mut store, loaded) = Store::open_at(root.clone());
    assert!(store.alert().unwrap().contains("opened a backup"));
    assert!(loaded.backfilled, "the restored workspace must be published on the next save");
    assert_eq!(loaded.workspace.threads[0].title, "Saved chat");
    assert!(matches!(&loaded.timelines[&1][..], [Item::Assistant { text }] if text == "Saved reply"));
    assert_eq!(std::fs::read(&first_bad).unwrap(), b"earlier damage");
    assert_eq!(std::fs::read(root.join("workspace.json.bad.1")).unwrap(), b"{corrupt");
    s.apply_workspace(loaded);
    store.mark_loaded(&s, true);
    store.sync(&s);
    assert!(store.saved());
    assert!(serde_json::from_slice::<Workspace>(&std::fs::read(&primary).unwrap()).is_ok());
    assert_eq!(std::fs::read(root.join("workspace.json.bad.1")).unwrap(), b"{corrupt");
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_workspace_damaged_past_its_backup_gets_back_every_chat_there_is() {
    let whole = std::fs::read(workspace_v1().join(WORKSPACE_FILE)).unwrap();
    // Cut short part way, wiped by a power cut, and gone.
    for (left, titles) in [
        (Some(whole[..whole.len() / 2].to_vec()), None),
        (Some(vec![0; 4096]), Some("Review the import.")),
        (None, Some("Review the import.")),
    ] {
        let root = workspace_v1();
        for file in [WORKSPACE_FILE, WORKSPACE_BACKUP] {
            match &left {
                Some(bytes) => write_atomic(&root.join(file), bytes).unwrap(),
                None => {
                    let _ = std::fs::remove_file(root.join(file));
                }
            }
        }
        let (mut store, loaded) = Store::open_at(root.clone());
        assert!(!store.write_protected() && !loaded.is_fresh());
        assert!(store.alert().unwrap().contains(if left.is_some() { "was damaged" } else { "was missing" }));
        let mut s = hermetic();
        s.apply_workspace(loaded);
        let chat = s.threads.iter().find(|t| t.id == 7).expect("the chat is back");
        assert_eq!(chat.title, titles.unwrap_or("Review the import"));
        assert!(chat.items.len() >= 2);
        store.sync(&s);
        assert!(store.saved());
        drop(store);
        if let Some(bytes) = &left {
            assert_eq!(&std::fs::read(root.join("workspace.json.bad")).unwrap(), bytes);
        }
        let (store, loaded) = Store::open_at(root.clone());
        assert!(store.alert().is_none(), "said once");
        assert!(loaded.workspace.threads.iter().any(|t| t.id == 7));
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_second_molly_reads_but_never_saves_over_the_first() {
    let root = workspace_v1();
    let before = std::fs::read(root.join(WORKSPACE_FILE)).unwrap();
    let Claim::Held(first) = claim(&root, Duration::ZERO) else { panic!("nobody else has it") };
    assert!(matches!(claim(&root, Duration::ZERO), Claim::Taken));
    write_atomic(&timeline_path(&root, 8), b"[").unwrap();
    let (mut store, loaded) = Store::start(root.clone(), load_shared(&root, true));
    assert_eq!(loaded.timelines[&7].len(), 3);
    assert!(store.alert().unwrap().starts_with("Another Molly is open"));
    let mut s = hermetic();
    s.apply_workspace(loaded);
    store.sync(&s);
    assert!(!store.saved());
    assert_eq!(std::fs::read(root.join(WORKSPACE_FILE)).unwrap(), before);
    assert!(!root.join("threads/8.json.bad").exists());
    drop(first);
    assert!(matches!(claim(&root, Duration::ZERO), Claim::Held(_)));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn quitting_on_a_full_disk_asks_and_stops_asking_once_it_saves() {
    use crate::state::Overlay;
    let root = std::env::temp_dir().join(format!("molly-quit-full-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&root).unwrap();
    let full = root.join("workspace.json.tmp");
    std::fs::create_dir(&full).unwrap();
    let mut s = hermetic();
    s.store = Some(Store::open_at(root.clone()).0);
    assert!(!s.may_quit());
    assert_eq!(s.overlay, Some(Overlay::ConfirmQuit));
    assert!(s.store.as_ref().unwrap().alert().unwrap().contains("aren’t saved"));
    std::fs::remove_dir(&full).unwrap();
    assert!(s.store.as_mut().unwrap().barrier().recv().unwrap());
    s.check_storage();
    assert_eq!(s.overlay, None);
    assert!(s.may_quit());
    assert!(root.join(WORKSPACE_FILE).exists());
    drop(s);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_damaged_backup_beside_a_good_workspace_never_stops_saving() {
    let root = workspace_v1();
    let backup = root.join(WORKSPACE_BACKUP);
    write_atomic(&backup, b"damaged backup").unwrap();
    let (mut store, loaded) = Store::open_at(root.clone());
    assert!(!store.write_protected() && store.alert().is_none());
    assert!(loaded.backfilled, "a good backup is written again without waiting for an edit");
    let mut s = hermetic();
    s.apply_workspace(loaded);
    s.profile_name = rune::TextEdit::new("Still saved");
    store.sync(&s);
    assert!(store.saved());
    for file in [WORKSPACE_FILE, WORKSPACE_BACKUP] {
        assert_eq!(
            Workspace::decode(&std::fs::read(root.join(file)).unwrap()).ok().unwrap().profile_name.as_deref(),
            Some("Still saved")
        );
    }
    assert_eq!(std::fs::read(root.join("workspace.json.bad")).unwrap(), b"damaged backup");
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_picture_a_damaged_chat_may_show_outlives_the_other_chats() {
    let root = workspace_v1();
    write_atomic(&timeline_path(&root, 7), b"[").unwrap();
    let dir = crate::agent::pasted_dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let picture = dir.join(format!("shared-{}.png", uuid::Uuid::now_v7()));
    std::fs::write(&picture, b"fixture").unwrap();
    let (store, loaded) = Store::open_at(root.clone());
    let mut s = hermetic();
    s.apply_workspace(loaded);
    s.store = Some(store);
    s.discard_unused_image(&picture.to_string_lossy());
    assert!(picture.exists());
    s.store = None;
    s.discard_unused_image(&picture.to_string_lossy());
    assert!(!picture.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn quitting_waits_for_a_slow_disk() {
    let root = std::env::temp_dir().join(format!("molly-slow-{}", uuid::Uuid::now_v7()));
    let (mut store, _) = Store::open_at(root.clone());
    let disk = store.pause_writer();
    store.sync(&hermetic());
    let slow = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(2500));
        drop(disk);
    });
    drop(store);
    assert!(root.join(WORKSPACE_FILE).exists());
    slow.join().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_workspace_io_error_remains_write_protected_even_with_a_backup() {
    let root = std::env::temp_dir().join(format!("molly-workspace-io-{}", uuid::Uuid::now_v7()));
    let primary = root.join(WORKSPACE_FILE);
    std::fs::create_dir_all(&primary).unwrap();
    for with_backup in [false, true] {
        if with_backup {
            write_atomic(&root.join(WORKSPACE_BACKUP), br#"{"profile_name":"Recovered"}"#).unwrap();
        }
        let (mut store, loaded) = Store::open_at(root.clone());
        assert_eq!(loaded.workspace.profile_name.as_deref(), with_backup.then_some("Recovered"));
        assert!(store.alert().unwrap().contains("stopped saving"));
        store.sync(&hermetic());
        assert!(!store.saved());
        assert!(primary.is_dir());
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_damaged_chat_goes_on_from_what_can_be_read_and_an_unreadable_one_is_left_alone() {
    let root = std::env::temp_dir().join(format!("molly-timeline-io-{}", uuid::Uuid::now_v7()));
    let mut s = hermetic();
    s.threads.extend((1..=2).map(|id| Thread::new(id, "Chat".into(), None)));
    write_atomic(&root.join(WORKSPACE_FILE), workspace_json(&s).as_bytes()).unwrap();
    let (damaged, unreadable) = (timeline_path(&root, 1), timeline_path(&root, 2));
    let cut = br#"[{"kind":"user","text":"Where is it?"},{"kind":"assistant","text":"In the ha"#;
    write_atomic(&damaged, cut).unwrap();
    std::fs::create_dir(&unreadable).unwrap();
    let (mut store, loaded) = Store::open_at(root.clone());
    assert!(!store.timeline_write_protected(1) && store.timeline_write_protected(2));
    assert!(store.alert().unwrap().contains("couldn’t read some chats"));
    s.apply_workspace(loaded);
    assert!(matches!(&s.threads[0].items[..], [Item::User { text, .. }, Item::Notice { text: said, error: true, .. }]
        if text == "Where is it?" && said.contains("threads/1.json.bad")));
    for thread in &mut s.threads {
        thread.push(Item::Assistant { text: "A new reply".into() });
    }
    store.sync(&s);
    assert!(store.saved());
    assert_eq!(load(&root).timelines[&1].len(), 3);
    assert_eq!(std::fs::read(root.join("threads/1.json.bad")).unwrap(), cut);
    s.threads.clear();
    store.sync(&s);
    assert!(store.saved());
    assert!(!damaged.exists() && unreadable.is_dir());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_invalid_published_workspace_does_not_promote_its_timelines() {
    let root = std::env::temp_dir().join(format!("molly-invalid-stage-{}", uuid::Uuid::now_v7()));
    let mut s = hermetic();
    s.threads.push(Thread::new(1, "Committed chat".into(), None));
    write_atomic(&root.join(WORKSPACE_FILE), workspace_json(&s).as_bytes()).unwrap();
    write_atomic(&timeline_path(&root, 1), br#"[{"kind":"assistant","text":"committed"}]"#).unwrap();
    let pending = root.join("pending-save");
    write_atomic(&pending.join(WORKSPACE_FILE), b"broken marker").unwrap();
    write_atomic(&timeline_path(&pending, 1), b"[]").unwrap();
    let (mut store, loaded) = Store::open_at(root.clone());
    assert!(matches!(&loaded.timelines[&1][..], [Item::Assistant { text }] if text == "committed"));
    store.sync(&s);
    assert!(!store.saved());
    assert_eq!(std::fs::read(pending.join(WORKSPACE_FILE)).unwrap(), b"broken marker");
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn drafts_round_trip_through_disk() {
    let root = std::env::temp_dir().join(format!("molly-drafts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let attachment = crate::thread::Attachment::from_path(&file).unwrap();

    let mut s = hermetic();
    let (store, _) = Store::open_at(root.clone());
    s.store = Some(store);
    s.threads.push(Thread::new(3, "Three".into(), None));
    s.threads.push(Thread::new(4, "Four".into(), None));
    s.composer.text = "a new chat".into();
    s.active_thread = Some(3);
    s.sync_draft();
    s.composer.text = "half a thought".into();
    s.composer_files = vec![attachment.clone()];
    s.active_thread = Some(4);
    s.sync_draft();
    s.composer.text = "still typing".into();
    s.dock_chats(&[3], crate::panes::Edge::Left);
    s.window_text.get_mut("pane-3").unwrap().replace_text("edited in the split");
    s.window_text.insert("chat-3".into(), rune::TextEdit::new("separate window"));
    s.persist_now();
    s.store.take().unwrap().flush();

    let (store, loaded) = Store::open_at(root.clone());
    let mut s = hermetic();
    s.apply_workspace(loaded);
    drop(store);
    assert_eq!(s.split_chats(), Some(vec![3, 4]));
    assert_eq!(s.active_thread, Some(4));
    assert_eq!(s.window_text["pane-3"].text, "edited in the split");
    assert_eq!(s.window_text["chat-3"].text, "separate window");
    assert_eq!(s.composer.text, "still typing", "the open chat's draft is in the composer");
    s.active_thread = Some(3);
    s.sync_draft();
    assert_eq!(s.composer.text, "edited in the split");
    assert_eq!(s.composer_files, vec![attachment]);
    s.start_new_chat();
    s.sync_draft();
    assert_eq!(s.composer.text, "a new chat");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn new_chat_can_resume_text_only_drafts_from_a_restored_grid() {
    let mut s = hermetic();
    crate::panes::scenes::grid(&mut s);
    s.sync_draft();
    s.composer.replace_text("focused draft");
    s.window_text.insert("pane-3".into(), rune::TextEdit::new("background draft"));
    s.window_text.insert("chat-2".into(), rune::TextEdit::new("independent window"));
    let layout = s.live_tree().unwrap();
    let workspace = serde_json::from_str(&workspace_json(&s)).unwrap();
    let mut restored = hermetic();
    restored.apply_workspace(Loaded {
        workspace,
        timelines: Default::default(),
        backfilled: false,
        recovery: Default::default(),
        themes: Ok(Vec::new()),
    });
    assert_eq!(restored.live_tree().as_ref(), Some(&layout));
    restored.start_new_chat();
    restored.sync_draft();
    assert_eq!(restored.chat_draft(1), Some("focused draft"));
    assert_eq!(restored.chat_draft(3), Some("background draft"));
    assert_eq!(restored.chat_draft(2), None);
    let mut rt = rune::Runtime::new(restored, crate::shell::view, (840.0, 600.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(0.016);
    assert!(rt.find("resume-1").is_some());
    let (x, y) = rt.find("resume-3").expect("the pane draft is visible on New chat");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(rt.state.active_thread, Some(3));
    assert_eq!(rt.state.composer.text, "background draft");
    assert_eq!(rt.state.live_tree().as_ref(), Some(&layout));
}

#[test]
fn a_workspace_without_drafts_still_loads() {
    let ws: Workspace = serde_json::from_str(r#"{"version":1,"threads":[]}"#).unwrap();
    assert!(ws.drafts.is_empty());
}

#[test]
fn scheduled_tasks_from_an_earlier_version_are_kept_as_saved() {
    let root = std::env::temp_dir().join(format!("molly-kept-tasks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let old = r#"{"version":1,"tasks":[{"id":1,"name":"Triage","prompt":"Sum up","cadence":"Daily","mode":"Chat","paused":false,"created_at":5}],"next_task_id":2}"#;
    std::fs::write(root.join(WORKSPACE_FILE), old).unwrap();

    let (mut store, loaded) = Store::open_at(root.clone());
    let mut s = hermetic();
    s.apply_workspace(loaded);
    s.profile_name.text = "Changed".into();
    store.mark_loaded(&s, true);
    store.sync(&s);
    store.flush();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(WORKSPACE_FILE)).unwrap()).unwrap();
    assert_eq!(saved["tasks"][0]["name"], "Triage", "the feature is out, the person's tasks aren't lost");
    assert_eq!(saved["tasks"][0]["created_at"], 5);
    assert_eq!(saved["next_task_id"], 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn settings_an_earlier_version_saved_still_load() {
    let root = std::env::temp_dir().join(format!("molly-old-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let old = r#"{"version":1,"settings":{"color_mode":"Dark","density":"Compact","env_open_by_default":true,"env_repository":false,
        "env_pull_request":false,"env_pinned_messages":false,"env_text_markers":true,"glass_backdrop":true,"sync_claude":false,
        "sync_codex":false,"sync_opencode":false,"confirm_archive":true,"use_24h_time":true,"diff_line_wrap":false}}"#;
    std::fs::write(root.join(WORKSPACE_FILE), old).unwrap();

    let (mut store, loaded) = Store::open_at(root.clone());
    assert!(!root.join("workspace.json.bad").exists(), "the file reads");
    let mut s = hermetic();
    s.apply_workspace(loaded);
    assert_eq!(s.settings.color_mode, crate::state::ColorMode::Dark);
    assert!(s.settings.confirm_archive && s.settings.use_24h_time && !s.settings.diff_line_wrap);
    store.mark_loaded(&s, true);
    store.sync(&s);
    store.flush();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(WORKSPACE_FILE)).unwrap()).unwrap();
    assert_eq!(saved["settings"]["confirm_archive"], true);
    assert!(saved["settings"].get("glass_backdrop").is_none(), "dropped settings aren't written back");
    let _ = std::fs::remove_dir_all(&root);
}

/// Antigravity replaced Gemini CLI: a Gemini chat comes back as an Antigravity chat in a new
/// conversation, its waiting sign-in dropped, and the move is written back once.
#[test]
fn gemini_chats_move_to_antigravity() {
    let root = std::env::temp_dir().join(format!("molly-store-gemini-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut s = hermetic();
    let (store, _) = Store::open_at(root.clone());
    s.store = Some(store);
    let mut t = Thread::new(3, "Fix the build".into(), None);
    t.provider = "gemini".into();
    t.session_id = Some("gemini-session".into());
    t.model = Some("gemini-2.5-pro".into());
    t.push(Item::User { text: "hello".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.push(Item::SignIn { provider: "gemini".into(), methods: Vec::new(), done: false });
    s.threads.push(t);
    s.persist_now();
    s.store.take().unwrap().flush();

    let (_, loaded) = Store::open_at(root.clone());
    assert!(loaded.backfilled, "the move is written back");
    let t = &loaded.workspace.threads[0];
    assert_eq!((t.provider.as_str(), t.session_id.as_deref(), t.model.as_deref()), ("antigravity", None, None));
    let items = &loaded.timelines[&3];
    assert_eq!(items.len(), 1, "Gemini's waiting sign-in is gone: {items:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn workflow_recovery_preserves_review_and_never_replays_an_interrupted_step() {
    use crate::workflow::Phase;
    let root = std::env::temp_dir().join(format!("molly-workflows-{}", std::process::id()));
    let (store, _) = Store::open_at(root.clone());
    let mut s = hermetic();
    s.store = Some(store);
    for (id, phase) in [(1, Phase::Review), (2, Phase::Running), (3, Phase::Scheduled(1234))] {
        s.threads.push(Thread::new(id, "Review".into(), None));
        s.edit_workflow(id);
        s.workflow_editor.steps = vec![rune::TextEdit::new("Review"), rune::TextEdit::new("Verify")];
        s.save_workflow(id);
        let t = s.threads.last_mut().unwrap();
        let w = t.workflow.as_mut().unwrap();
        w.phase = phase;
        if id == 1 {
            w.cursor = 1;
        }
        if id == 2 {
            let mut p = crate::thread::Prompt::new("Review", vec![]);
            p.workflow = true;
            t.held.push(p);
            t.held.push(crate::thread::Prompt::new("My own draft", vec![]));
        }
    }
    s.persist_now();
    s.store.take().unwrap().flush();
    let (_, loaded) = Store::open_at(root.clone());
    let mut restored = hermetic();
    restored.apply_workspace(loaded);
    let review = restored.threads[0].workflow.as_ref().unwrap();
    assert_eq!((review.phase, review.cursor), (Phase::Review, 1));
    assert_eq!(restored.threads[1].workflow.as_ref().unwrap().phase, Phase::Interrupted);
    assert_eq!(restored.threads[1].held.len(), 1);
    assert_eq!(restored.threads[1].held[0].text, "My own draft");
    assert_eq!(restored.next_workflow(0), Some(1234));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_interrupted_stream_and_two_window_drafts_recover_once() {
    let root = std::env::temp_dir().join(format!("molly-recovery-{}", std::process::id()));
    let mut s = hermetic();
    s.store = Some(Store::open_at(root.clone()).0);
    let mut t = Thread::new(7, "Stream".into(), None);
    t.push(Item::User { text: "go".into(), attachments: vec![], context: vec![], checkpoint: None });
    s.projects = vec![crate::state::Project { id: 1, name: "bakery".into(), path: "/work/clients/bakery".into() }];
    t.project = Some(1);
    s.threads.push(t);
    s.active_thread = Some(7);
    s.sync_draft();
    s.composer = rune::TextEdit::new("main");
    s.detached.insert("chat-7".into(), 7);
    s.agents.fake_busy(7, "claude");
    s.refresh_thread_status(7);
    s.window_text.insert("chat-7".into(), rune::TextEdit::new("next"));
    s.send_window_message("chat-7");
    assert_eq!(s.threads[0].followups[0].text, "next");
    assert_eq!(s.threads[0].items.len(), 1);
    s.window_text.insert("chat-7".into(), rune::TextEdit::new("other"));
    s.threads[0].streaming = "partial".into();
    for _ in 0..2 {
        s.persist_now();
        s.store.take().unwrap().flush();
        let (mut store, loaded) = Store::open_at(root.clone());
        let changed = loaded.backfilled;
        s = hermetic();
        s.apply_workspace(loaded);
        store.mark_loaded(&s, changed);
        s.store = Some(store);
        assert_eq!(s.window_text["chat-7"].text, "other");
        assert_eq!(s.composer.text, "main");
        let t = &s.threads[0];
        assert_eq!(t.items.len(), 3);
        assert!(matches!(&t.items[1], Item::Assistant { text } if text == "partial"));
        assert!(
            matches!(&t.items[2], Item::Notice { text, error: true, .. } if text.contains("look in bakery before")),
            "it names the project, not its path"
        );
        assert_eq!(t.followups.len(), 1);
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
#[ignore = "manual timing of the native save path with a large transcript"]
fn measure_transcript_save() {
    let root = std::env::temp_dir().join(format!("molly-save-bench-{}", uuid::Uuid::now_v7()));
    let (mut store, _) = Store::open_at(root.clone());
    let mut s = hermetic();
    let mut t = Thread::new(7, "Long chat".into(), None);
    for i in 0..6000 {
        t.push(Item::Assistant { text: format!("{i} {}", "Review the repository and its tests. ".repeat(24)) });
    }
    s.threads.push(t);
    let mut ui = Vec::new();
    let mut total = Vec::new();
    for n in 0..21 {
        s.threads[0].push(Item::Assistant { text: n.to_string() });
        let start = Instant::now();
        store.sync(&s);
        ui.push(start.elapsed().as_micros());
        assert!(store.barrier().recv_timeout(Duration::from_secs(10)).unwrap());
        total.push(start.elapsed().as_micros());
    }
    ui.sort_unstable();
    total.sort_unstable();
    eprintln!(
        "save microseconds UI median {} p95 {}, committed median {} p95 {}",
        ui[10], ui[19], total[10], total[19]
    );
    assert_eq!(load(&root).timelines[&7].len(), 6021);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn one_bad_staged_change_preserves_the_whole_last_save_on_launch_and_retry() {
    for (name, content) in [
        ("8.json", "["),
        ("8.json", "[{}]"),
        ("8.delete", ""),
        ("12.json", "[]"),
        ("9.delete", "not a deletion"),
        ("07.json", "[]"),
    ] {
        let root = workspace_v1();
        let pending = root.join("pending-save");
        let original = std::fs::read(root.join(WORKSPACE_FILE)).unwrap();
        write_atomic(&root.join(WORKSPACE_BACKUP), &original).unwrap();
        let mut next: serde_json::Value = serde_json::from_slice(&original).unwrap();
        next["profile_name"] = "Staged".into();
        let marker = serde_json::to_vec(&next).unwrap();
        write_atomic(&pending.join(WORKSPACE_FILE), &marker).unwrap();
        write_atomic(&timeline_path(&pending, 7), b"[]").unwrap();
        write_atomic(&pending.join("threads").join(name), content.as_bytes()).unwrap();
        for _ in 0..2 {
            let (store, loaded) = Store::open_at(root.clone());
            assert!(store.write_protected(), "promoted {name} with {content:?}");
            assert_eq!(loaded.workspace.profile_name.as_deref(), Some("River"));
            assert_eq!(loaded.timelines[&7].len(), 3);
            assert_eq!(loaded.timelines[&8].len(), 1);
            drop(store);
            assert!(Batch::default().save(&root).is_err());
            assert_eq!(std::fs::read(root.join(WORKSPACE_FILE)).unwrap(), original);
            assert_eq!(std::fs::read(root.join(WORKSPACE_BACKUP)).unwrap(), original);
            assert_eq!(std::fs::read(pending.join(WORKSPACE_FILE)).unwrap(), marker);
            assert_eq!(std::fs::read(timeline_path(&pending, 7)).unwrap(), b"[]");
            assert_eq!(
                std::fs::read(timeline_path(&root, 7)).unwrap(),
                include_bytes!("../fixtures/workspace-v1/threads/7.json")
            );
            assert_eq!(
                std::fs::read(timeline_path(&root, 8)).unwrap(),
                include_bytes!("../fixtures/workspace-v1/threads/8.json")
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn restart_reads_one_generation_before_during_and_after_promotion() {
    let root = std::env::temp_dir().join(format!("molly-promote-{}", uuid::Uuid::now_v7()));
    let mut s = hermetic();
    for id in 1..=3 {
        let mut t = Thread::new(id, "before".into(), None);
        t.push(Item::Assistant { text: "old".into() });
        s.threads.push(t);
    }
    let (mut store, _) = Store::open_at(root.clone());
    store.sync(&s);
    assert!(store.barrier().recv().unwrap());
    drop(store);
    let pending = root.join("pending-save");
    write_atomic(&timeline_path(&pending, 2), b"[]").unwrap();
    assert_eq!(load(&root).timelines[&2].len(), 1, "unpublished files are invisible");
    s.threads.pop();
    let mut batch = Batch::default();
    batch.changes.insert(3, None);
    for t in &mut s.threads {
        t.title = "after".into();
        t.push(Item::Assistant { text: "new".into() });
        batch.changes.insert(t.id, Some(copied(&t.items, Vec::new())));
    }
    batch.workspace = workspace_json(&s);
    batch.stage(&root).unwrap();
    std::fs::rename(timeline_path(&pending, 1), timeline_path(&root, 1)).unwrap();
    // Simulate a blocked rename after one timeline landed.
    std::fs::remove_file(timeline_path(&root, 2)).unwrap();
    std::fs::create_dir(timeline_path(&root, 2)).unwrap();
    for blocked in [true, false] {
        if !blocked {
            std::fs::remove_dir(timeline_path(&root, 2)).unwrap();
        }
        let loaded = load(&root);
        assert_eq!(loaded.workspace.threads.len(), 2);
        for t in loaded.workspace.threads {
            assert_eq!(t.title, "after");
            assert_eq!(loaded.timelines[&t.id].len(), 2);
        }
        assert_eq!(pending.join(WORKSPACE_FILE).exists(), blocked);
    }
    assert!(!timeline_path(&root, 3).exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_failed_save_is_retried_with_the_latest_edit() {
    let root = std::env::temp_dir().join(format!("molly-retry-{}", uuid::Uuid::now_v7()));
    let (mut store, _) = Store::open_at(root.clone());
    let mut s = hermetic();
    // At work, so the save after the failed one shares what didn't change with it.
    let mut t = Thread::new(1, "Draft".into(), None);
    t.status = ThreadStatus::Working;
    t.push(Item::Assistant { text: "earlier".into() });
    s.threads.push(t);
    std::fs::create_dir_all(&root).unwrap();
    let obstruction = root.join("pending-save");
    std::fs::write(&obstruction, b"blocked").unwrap();
    store.sync(&s);
    assert!(!store.barrier().recv().unwrap());
    assert!(store.check_health() && store.failed);
    assert!(!root.join(WORKSPACE_FILE).exists());
    std::fs::remove_file(obstruction).unwrap();
    s.threads[0].push(Item::Assistant { text: "latest".into() });
    store.sync(&s);
    assert!(store.barrier().recv().unwrap());
    assert!(store.check_health() && !store.failed);
    assert_eq!(load(&root).timelines[&1], s.threads[0].items);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn retrying_a_published_save_refreshes_the_backup_without_new_edits() {
    let root = std::env::temp_dir().join(format!("molly-retry-backup-{}", uuid::Uuid::now_v7()));
    let mut s = hermetic();
    let mut chat = Thread::new(1, "First version".into(), None);
    chat.push(Item::Assistant { text: "reply".into() });
    s.threads.push(chat);
    let mut batch = Batch::default();
    batch.changes.insert(1, Some(copied(&s.threads[0].items, Vec::new())));
    batch.workspace = workspace_json(&s);
    batch.save(&root).unwrap();
    s.threads[0].title = "Published version".into();
    batch.workspace = workspace_json(&s);
    batch.stage(&root).unwrap();
    std::fs::remove_file(timeline_path(&root, 1)).unwrap();
    std::fs::create_dir(timeline_path(&root, 1)).unwrap();
    let (mut store, loaded) = Store::open_at(root.clone());
    assert_eq!(loaded.workspace.threads[0].title, "Published version");
    std::fs::remove_dir(timeline_path(&root, 1)).unwrap();
    assert!(store.saved());
    assert_eq!(std::fs::read(root.join(WORKSPACE_BACKUP)).unwrap(), batch.workspace.as_bytes());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

/// What's shared between one save and the next is only ever what didn't change: the file always
/// says what the chat does, whatever happened to it and whenever it goes quiet.
#[test]
fn every_save_of_a_chat_at_work_holds_the_whole_chat() {
    let root = std::env::temp_dir().join(format!("molly-shared-{}", uuid::Uuid::now_v7()));
    let (mut store, _) = Store::open_at(root.clone());
    let mut s = hermetic();
    let say = |text: &str| Item::Assistant { text: text.into() };
    let mut t = Thread::new(1, "Long".into(), None);
    for n in 0..50 {
        t.push(say(&n.to_string()));
    }
    s.threads.push(t);
    let steps: [(ThreadStatus, &dyn Fn(&mut Vec<Item>)); 11] = [
        (ThreadStatus::Working, &|_| {}),
        (ThreadStatus::Working, &|items| items.push(say("new"))),
        (ThreadStatus::Working, &|items| items[3] = say("changed in the middle")),
        (ThreadStatus::Waiting, &|items| {
            items.remove(0);
        }),
        (ThreadStatus::Working, &|items| items.insert(20, say("put in"))),
        (ThreadStatus::Working, &|items| items.swap(5, 30)),
        (ThreadStatus::Working, &|items| items.truncate(7)),
        (ThreadStatus::Idle, &|items| items.push(say("the last word"))),
        (ThreadStatus::Idle, &|items| items[0] = say("edited later")),
        (ThreadStatus::Working, &|items| items.push(say("again"))),
        (ThreadStatus::Working, &|items| items.clear()),
    ];
    for (n, (status, change)) in steps.into_iter().enumerate() {
        let t = &mut s.threads[0];
        t.status = status;
        change(&mut t.items);
        t.touch();
        store.sync(&s);
        assert!(store.barrier().recv().unwrap());
        assert_eq!(
            std::fs::read(timeline_path(&root, 1)).unwrap(),
            serde_json::to_vec(&s.threads[0].items).unwrap(),
            "after step {n}"
        );
        assert_eq!(
            store.handed.contains_key(&1),
            status != ThreadStatus::Idle,
            "a copy is kept only for a chat at work"
        );
    }
    s.threads.clear();
    store.sync(&s);
    assert!(store.handed.is_empty());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

// 0dd12d7. Crash before publishing the workspace, or after any subset of
// timelines was promoted. Opening twice must return the same committed cut.
proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(32))]
    #[test]
    fn merged_saves_recover_one_generation(
        edits in proptest::collection::vec((1..7usize, proptest::bool::ANY), 1..60),
        published in proptest::bool::ANY, promoted in 0..64u8
    ) {
        let root = std::env::temp_dir().join(format!("molly-cut-{}", uuid::Uuid::now_v7()));
        let mut s = hermetic();
        let mut first = Batch::default();
        for id in 1..7 {
            let mut t = Thread::new(id, "before".into(), None);
            t.push(Item::Assistant { text: t.title.clone() });
            first.changes.insert(id, Some(copied(&t.items, Vec::new())));
            s.threads.push(t);
        }
        first.workspace = workspace_json(&s);
        first.save(&root).unwrap();
        let mut merged = Batch::default();
        for (i, (id, remove)) in edits.into_iter().enumerate() {
            let mut next = Batch::default();
            s.threads.retain(|t| t.id != id);
            let items = (!remove).then(|| {
                let mut t = Thread::new(id, i.to_string(), None);
                t.push(Item::Assistant { text: t.title.clone() });
                s.threads.push(t);
                copied(&s.threads.last().unwrap().items, Vec::new())
            });
            next.changes.insert(id, items);
            merged.merge(next);
        }
        merged.workspace = workspace_json(&s);
        merged.stage(&root).unwrap();
        let dir = root.join("pending-save");
        if published {
            for (&id, change) in &merged.changes {
                if promoted & (1 << (id - 1)) == 0 { continue; }
                let target = timeline_path(&root, id);
                if change.is_some() {
                    std::fs::rename(timeline_path(&dir, id), target).unwrap();
                } else {
                    std::fs::remove_file(target).unwrap();
                }
            }
        } else {
            std::fs::remove_file(dir.join(WORKSPACE_FILE)).unwrap();
        }
        for _ in 0..2 {
            let loaded = load(&root);
            assert_eq!(loaded.workspace.threads.len(), if published { s.threads.len() } else { 6 });
            for t in loaded.workspace.threads {
                let expected = if published {
                    &s.threads.iter().find(|x| x.id == t.id).unwrap().title[..]
                } else { "before" };
                assert_eq!(t.title, expected);
                assert!(matches!(&loaded.timelines[&t.id][..], [Item::Assistant { text }] if text == expected));
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// What saving costs the frames it runs in, for 300 chats: `cargo test --release measure_saving -- --ignored --nocapture`.
#[test]
#[ignore = "manual timing of what typing and an arriving answer cost with a store"]
fn measure_saving_while_words_arrive() {
    for answer in [false, true] {
        let root = std::env::temp_dir().join(format!("molly-words-bench-{}", uuid::Uuid::now_v7()));
        let (mut store, _) = Store::open_at(root.clone());
        let mut s = hermetic();
        for id in 1..=300 {
            let mut t = Thread::new(id, format!("Check issue #{id} in the search index"), Some(1 + id % 4));
            t.provider = "codex".into();
            for n in 0..if id == 1 { 3_000 } else { 4 } {
                t.items.push(Item::Assistant { text: format!("{n} {}", "The retry loop sits here. ".repeat(20)) });
            }
            s.threads.push(t);
        }
        s.active_thread = Some(1);
        s.sync_draft();
        if answer {
            s.threads[0].status = ThreadStatus::Working;
            s.agents.fake_busy(1, "codex");
        }
        store.sync(&s);
        store.flush();
        s.store = Some(store);
        let mut frames = Vec::new();
        for _ in 0..600 {
            if answer { &mut s.threads[0].streaming } else { &mut s.composer.text }.push_str("word ");
            let at = Instant::now();
            s.persist();
            frames.push(at.elapsed().as_secs_f64() * 1e3);
            std::thread::sleep(Duration::from_millis(8));
        }
        let all: f64 = frames.iter().sum();
        frames.sort_by(f64::total_cmp);
        eprintln!(
            "{}: {:.3} ms a frame on average, slowest twentieth {:.3}, slowest {:.3}",
            if answer { "answer arriving" } else { "typing" },
            all / 600.0,
            frames[570],
            frames[599]
        );
        let store = s.store.take().unwrap();
        let mut one = Vec::new();
        for _ in 0..50 {
            let at = Instant::now();
            std::hint::black_box(workspace_json(&s));
            one.push(at.elapsed().as_secs_f64() * 1e3);
        }
        one.sort_by(f64::total_cmp);
        eprintln!("  the whole workspace as JSON: {:.3} ms, {} bytes", one[25], workspace_json(&s).len());
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// Molly as another process, for `what_was_typed_outlives_a_kill`: it saves as the window has it do.
#[test]
#[ignore = "started by what_was_typed_outlives_a_kill"]
fn a_molly_to_kill() {
    let Some(root) = std::env::var_os("MOLLY_TEST_KILL") else { return };
    let (wake, woken) = mpsc::channel();
    let mut s = hermetic();
    let mut store = Store::open_at(root.into()).0;
    store.set_waker(Arc::new(move || {
        let _ = wake.send(());
    }));
    s.store = Some(store);
    s.composer = rune::TextEdit::new("The first words");
    s.persist();
    assert!(s.store.as_ref().unwrap().barrier().recv().unwrap());
    s.persist();
    // Straight after a save is when words wait longest for the next.
    s.composer = rune::TextEdit::new("The first words and the last ones");
    s.persist();
    println!("typed");
    while woken.recv_timeout(Duration::from_secs(20)).is_ok() {
        s.persist();
    }
}

/// Starts `a_molly_to_kill` on `root` and kills it `after` its last change.
fn kill_molly(root: &Path, after: Duration) {
    use std::io::{BufRead, BufReader};
    let mut molly = crate::desktop::command(std::env::current_exe().unwrap())
        .args(["--exact", "store::tests::a_molly_to_kill", "--ignored", "--nocapture"])
        .env("MOLLY_TEST_KILL", root)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(molly.stdout.take().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap().contains("typed")), "Molly never got to the change");
    std::thread::sleep(after);
    molly.kill().unwrap();
    molly.wait().unwrap();
}

#[test]
fn what_was_typed_outlives_a_kill() {
    let root = std::env::temp_dir().join(format!("molly-killed-{}", uuid::Uuid::now_v7()));
    kill_molly(&root, Duration::from_millis(400));
    let mut s = hermetic();
    s.apply_workspace(Store::open_at(root.clone()).1);
    assert_eq!(s.composer.text, "The first words and the last ones");
    std::fs::remove_dir_all(root).unwrap();
}
