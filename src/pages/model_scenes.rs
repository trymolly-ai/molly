//! The model picker with as many models as a real setup has, for `--scene models-…`.

use crate::agent::models::{ModelOption, ServiceTier};
use crate::state::Molly;

/// Four agents, one of them with the same models from two sources and one with three sources.
fn stock(s: &mut Molly) {
    crate::scene_models(s);
    for id in ["opencode", "antigravity"] {
        if let Some(p) = s.providers.iter_mut().find(|p| p.id == id) {
            p.path.get_or_insert_with(|| std::path::PathBuf::from(format!("/usr/local/bin/{}", p.binary)));
            (p.installed, p.enabled) = (true, true);
        }
        s.agent_auth.entry(id).or_default().signed_in = Some(true);
    }
    s.models.retain(|m| m.auto);
    let levels = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    let claude = [
        ("claude-opus-5-5", "Opus 5.5", "Most capable for ambitious work", 1_000_000),
        ("claude-fable-5-2", "Fable 5.2", "Long projects that run on their own", 1_000_000),
        ("claude-sonnet-5-5", "Sonnet 5.5", "Everyday coding at a good pace", 1_000_000),
        ("claude-haiku-5-5", "Haiku 5.5", "Quick answers and small edits", 200_000),
        ("claude-opus-5", "Opus 5", "The previous Opus", 200_000),
        ("claude-sonnet-5", "Sonnet 5", "The previous Sonnet", 200_000),
    ];
    let mut out: Vec<ModelOption> = claude
        .iter()
        .enumerate()
        .map(|(i, (id, name, about, max))| ModelOption {
            id: (*id).into(),
            name: (*name).into(),
            about: (*about).into(),
            provider: "claude",
            provider_default: i == 0,
            efforts: if i == 3 { Vec::new() } else { levels(&["low", "medium", "high", "xhigh", "max"]) },
            default_effort: Some("high".into()),
            fast_tier: (i < 2).then(|| "fast".into()),
            thinking_off: i == 3,
            ultracode: i < 3,
            context_max: Some(*max),
            ..Default::default()
        })
        .collect();
    let codex = [
        ("gpt-6.2-astra", "6.2 Astra", "Frontier model for complex work across a codebase"),
        ("gpt-6.2-sol", "6.2 Sol", "Balances speed and depth for daily tasks"),
        ("gpt-6.2-mini", "6.2 Mini", "Small, fast and cheap for simple changes"),
        ("gpt-6-luna", "6 Luna", "The previous generation"),
    ];
    for source in ["main", "work"] {
        out.extend(codex.iter().enumerate().map(|(i, (id, name, about))| ModelOption {
            id: format!("{source}/{id}"),
            name: format!("{source} / {name}"),
            about: (*about).into(),
            provider: "codex",
            provider_default: i == 0 && source == "main",
            efforts: levels(if i == 0 {
                &["minimal", "low", "medium", "high", "xhigh", "max", "ultra"]
            } else {
                &["low", "medium", "high"]
            }),
            default_effort: Some("medium".into()),
            context_max: Some(872_000),
            fast_tier: Some("priority".into()),
            tiers: vec![ServiceTier {
                id: "priority".into(),
                name: "Fast".into(),
                description: "Quicker replies".into(),
            }],
            ..Default::default()
        }));
    }
    for (source, names) in [
        ("OpenCode", &["Muse Ember", "Grok Code", "Pickle"][..]),
        (
            "Nebius Token Factory",
            &[
                "Kimi K3",
                "GLM 5.1",
                "DeepSeek V4",
                "Qwen 4 Coder 480B Instruct Extended",
                "MiniMax M3",
                "Nemotron 4 Ultra",
                "Devstral 3",
            ][..],
        ),
        ("SubQ", &["SubQ Large", "SubQ Small"][..]),
    ] {
        out.extend(names.iter().map(|name| ModelOption {
            id: format!("opencode:{}/{}", source.to_lowercase(), name.to_lowercase()),
            name: format!("{source} / {name}"),
            provider: "opencode",
            efforts: if source == "SubQ" { Vec::new() } else { levels(&["low", "high"]) },
            ..Default::default()
        }));
    }
    out.extend(["Gemini 4 Pro", "Gemini 4 Flash"].map(|name| ModelOption {
        id: format!("antigravity:{}", name.to_lowercase()),
        name: name.into(),
        provider: "antigravity",
        efforts: levels(&["low", "medium", "high"]),
        ..Default::default()
    }));
    s.models.splice(0..0, out);
    for (n, provider, model) in [
        (1, "codex", "main/gpt-6.2-astra"),
        (2, "claude", "claude-sonnet-5-5"),
        (3, "opencode", "opencode:nebius token factory/kimi k3"),
    ] {
        let mut t = crate::thread::Thread::new(n, "Tidy the checkout page".into(), None);
        (t.provider, t.model, t.updated_at) =
            (provider.into(), Some(model.into()), crate::thread::now_secs().saturating_sub(n as u64 * 600));
        s.threads.push(t);
    }
    s.next_thread_id = 4;
    s.choose_model("claude-opus-5-5");
}

/// As it opens.
pub fn many(s: &mut Molly) {
    stock(s);
    s.toggle_model_menu(false);
}

/// With the current model's card out and most of it switched on.
pub fn card(s: &mut Molly) {
    stock(s);
    (s.fast, s.ultracode) = (true, true);
    s.set_context_limit(Some(400_000));
    s.toggle_model_menu(true);
}

/// Two models pinned, one of them the current one from its agent's second source.
pub fn pinned(s: &mut Molly) {
    stock(s);
    s.settings.pinned_models = vec!["codex:work/gpt-6.2-astra".into(), "opencode:opencode:opencode/muse ember".into()];
    s.choose_provider_model("codex", "work/gpt-6.2-astra");
    s.toggle_model_menu(true);
}

/// In a chat, where the picker opens upwards.
pub fn in_chat(s: &mut Molly) {
    stock(s);
    s.settings.backdrop.source = crate::backdrop::Source::Off;
    s.threads[1].push(crate::thread::Item::User {
        text: "The total jumps when a code is applied. Can you steady it?".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    s.threads[1].push(crate::thread::Item::Assistant { text: "The total is laid out after the discount row, so it moves when the row arrives. I'll give the row its height from the start.".into() });
    s.open_chat(2);
    s.toggle_model_menu(false);
}

/// Email addresses in everything a chat can say: its title, prompts, steps, replies, code and notices.
pub fn streamer_chat(s: &mut Molly) {
    use crate::thread::{Item, ToolState};
    stock(s);
    s.settings.backdrop.source = crate::backdrop::Source::Off;
    let t = &mut s.threads[1];
    t.title = "Invite ada@example.com to the beta".into();
    t.push(Item::User { text: "Send the invite to ada.lovelace@example.com and copy robin@example.org. The remote is git@github.com:example/site.".into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None });
    t.push(Item::Tool {
        id: "log".into(),
        name: "Bash".into(),
        summary: "git log -1 --author=ada.lovelace@example.com".into(),
        state: ToolState::Done,
        output:
            "commit 1f0c2ab\nAuthor: Ada Lovelace <ada.lovelace@example.com>\n\n    Bump react@19.2.0 and @types/node"
                .into(),
        diffs: Vec::new(),
        steps: Vec::new(),
    });
    t.push(Item::Assistant { text: "The invite for **ada.lovelace@example.com** is ready, with `robin@example.org` copied in. Replies go to <hello@studio.example.org>, and it still installs `react@19.2.0`.\n\n| Person | Address |\n| --- | --- |\n| Ada | ada.lovelace@example.com |\n| Robin | robin@example.org |\n\n```toml\n[invite]\nto = \"ada.lovelace@example.com\"\nremote = \"git@github.com:example/site\"\n```\n\nA long address wraps with the words around it, as this one does when it reaches the edge: ada.lovelace+analytical.engine@mathematics.example.com is still hidden.".into() });
    t.push(Item::Notice {
        text: "Couldn’t reach the mail server as hello@studio.example.org.".into(),
        error: true,
        action: None,
    });
    s.agent_accounts.insert("codex", "robin.fairweather@example.com".into());
    s.open_chat(2);
}

/// An address written every way a reply can write one.
pub fn streamer_shapes(s: &mut Molly) {
    use crate::thread::Item;
    streamer_chat(s);
    let t = &mut s.threads[1];
    t.items.clear();
    t.push(Item::User {
        text: "Where is each address used?".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.push(Item::Assistant { text: SHAPES.into() });
}

pub const SHAPES: &str = "### Mail for ada@example.com\n\n**ada**@example.com signs in with `ada@example.com`, and `git config user.email robin@example.org` sets the other one. \
Write to <hello@studio.example.org> or [ada@example.com](mailto:ada@example.com), or open https://studio.example.org/in?email=ada@example.com&tab=1.\n\n\
> robin\\_f@example.org was quoted.\n\n1. ada@**example**.com is a list's.\n\n\
```diff\n-to = \"ada@example.com\"\n+to = \"robin@example.org\"\n```\n\n\
```sh\nmail ada@example.com\n```\n\n\
```mermaid\nflowchart LR\n  A[ada@example.com] --> B[Server]\n  B --> C[robin@example.org]\n```\n";

/// The same chat as a screen reader is given it.
pub fn streamer_heard(s: &mut Molly) {
    streamer_shapes(s);
    s.streamer.heard = true;
}

/// Email addresses in the name of a branch and in changed lines.
pub fn streamer_changes(s: &mut Molly) {
    use rune_kit::diff::FileDiff;
    crate::scene_changes(s);
    let old = "[package]\nname = \"site\"\nauthors = [\"Ada <ada@example.com>\"]\n\n[dependencies]\nreact = \"react@19.2.0\"\n";
    let new = "[package]\nname = \"site\"\nauthors = [\"Ada <ada.lovelace@example.com>\"]\nsupport = \"robin@example.org\"\n\n[dependencies]\nreact = \"react@19.2.0\"\nremote = \"git@github.com:example/site\"\n";
    let files =
        vec![FileDiff::from_texts("site.toml", old, new), FileDiff::from_texts("src/main.rs", "one\n", "two\n")];
    let here = s.auto_refresh.root.clone().unwrap_or_default();
    s.land_changes(s.rail_req, &here, "ada@example.com/site".into(), files, 2, Vec::new());
}

/// Changed files whose own paths hold an address: edited, renamed, and named by Git over a part.
pub fn streamer_paths(s: &mut Molly) {
    use rune_kit::diff::{FileDiff, FileStatus};
    streamer_changes(s);
    let lines = |name: &str| {
        (1..=24).map(|n| format!("  \"field_{n}\": \"{}\",\n", if n == 20 { name } else { "same" })).collect::<String>()
    };
    let mut edited = FileDiff::from_texts("accounts/ada@example.com.json", &lines("old"), &lines("new"));
    edited.hunks[0].section = "\"owner\": \"robin@example.org\"".into();
    let mut moved = FileDiff::from_texts("accounts/robin@example.org.json", &lines("one"), &lines("two"));
    (moved.old_path, moved.status) = (Some("people/robin@example.org.json".into()), FileStatus::Renamed);
    let files = vec![edited, moved, FileDiff::from_texts("src/main.rs", "one\n", "two\n")];
    let here = s.auto_refresh.root.clone().unwrap_or_default();
    s.land_changes(s.rail_req, &here, "main".into(), files, 3, Vec::new());
}

/// The same files in the Files panel, with one of them open.
pub fn streamer_files(s: &mut Molly) {
    let root = std::env::temp_dir().join("molly-scene-addresses");
    let file = root.join("accounts/ada@example.com.json");
    let _ = std::fs::create_dir_all(file.parent().unwrap_or(&root));
    let _ = std::fs::write(&file, "{\n  \"name\": \"Ada\",\n  \"email\": \"ada@example.com\"\n}\n");
    let here = root.to_string_lossy().into_owned();
    s.projects.push(crate::state::Project { id: 901, name: "site".into(), path: here.clone() });
    s.select_project(Some(901));
    s.expanded_dirs.insert(format!("{here}/accounts"));
    s.rail.toggle();
    s.rail_tab = crate::state::RailTab::Files;
    s.rebuild_rail_tree();
    s.open_rail_file(&file.to_string_lossy());
}

/// Searching across every agent.
pub fn searching(s: &mut Molly) {
    stock(s);
    s.toggle_model_menu(false);
    s.model_search = rune::TextEdit::new("6.2");
    s.model_search.focused = true;
}

pub fn no_match(s: &mut Molly) {
    stock(s);
    s.toggle_model_menu(false);
    s.model_search = rune::TextEdit::new("llama");
    s.model_search.focused = true;
}

/// A hundred models, for frame times.
pub fn hundred(s: &mut Molly) {
    stock(s);
    s.models.splice(
        0..0,
        (1..=70).map(|n| ModelOption {
            id: format!("opencode:hub/model-{n}"),
            name: format!("Model Hub / Open model {n:02}"),
            provider: "opencode",
            ..Default::default()
        }),
    );
    s.toggle_model_menu(false);
}

/// Codex with four accounts, running as the third.
pub fn accounts(s: &mut Molly) {
    stock(s);
    let account = |n: usize, label: &str| crate::state::Account {
        id: format!("codex-{n}"),
        label: label.into(),
        dir: format!("/accounts/codex-{n}"),
    };
    s.settings.provider_accounts.insert(
        "codex".into(),
        vec![
            account(1, "work"),
            account(2, "robin.fairweather@example.com"),
            account(3, "Studio (hello@studio.example.org)"),
        ],
    );
    s.choose_account_model("codex", Some("codex-2".into()), "main/gpt-6.2-astra");
    s.toggle_model_menu(false);
}

/// Those accounts in Settings.
pub fn account_settings(s: &mut Molly) {
    accounts(s);
    for (id, name) in [("claude", "ada.lovelace@example.com"), ("codex", "robin.fairweather@example.com")] {
        s.agent_accounts.insert(id, name.into());
    }
    s.provider_focus = Some("codex");
    s.open_settings(crate::state::SettingsSection::Providers);
}

/// One agent, few models and two accounts: nothing to scroll.
pub fn few(s: &mut Molly) {
    accounts(s);
    s.models.retain(|m| m.provider == "codex" && (m.auto || m.id.starts_with("main/")));
    s.threads.clear();
    s.toggle_model_menu(false);
    s.toggle_model_menu(false);
}
