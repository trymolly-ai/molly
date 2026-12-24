//! Snapshot fixtures where an agent is installed or removed while a page that lists them is on
//! screen (`--scene …-arriving`). Each is a small script in a temporary folder, found by the same
//! look a real one is. Never default state.

use std::path::{Path, PathBuf};

use crate::onboarding::{self, Step};
use crate::state::{Molly, SettingsSection};

/// Where a scene's agents are, and which come and go when.
pub struct Scene {
    dir: PathBuf,
    /// When (frame clock), which agent, and whether it is there from then on.
    moves: Vec<(f64, &'static str, bool)>,
}

impl Scene {
    pub(super) fn folders(&self) -> Vec<PathBuf> {
        vec![self.dir.clone()]
    }

    /// Gives this scene's agents a folder of their own, the ones already found included.
    pub(super) fn new(s: &mut Molly, moves: &[(f64, &'static str, bool)]) -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("molly-agents-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        for p in s.providers.iter_mut().filter(|p| p.path.is_some()) {
            let out = s.agent_auth.get(p.id).is_some_and(|auth| auth.signed_in == Some(false));
            p.path = Some(write(&dir, p.id, if out { SIGNED_OUT } else { signed_in(p.id) }));
        }
        Scene { dir, moves: moves.to_vec() }
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn command(dir: &Path, id: &str) -> PathBuf {
    dir.join(crate::agent::PROVIDERS.iter().find(|p| p.id == id).map_or(id, |p| p.binary))
}

const SIGNED_OUT: &str = "#!/bin/sh\necho 'Not signed in'\nexit 1\n";

/// What an agent's own program answers, signed in as Ada.
fn signed_in(id: &str) -> &'static str {
    match id {
        "codex" => {
            r#"#!/bin/sh
case "$1 $2" in
  "login status") echo "Logged in as ada@example.com";;
  "app-server "*) read -r a; echo '{"id":1,"result":{}}'; read -r b; read -r c
    echo '{"id":2,"result":{"data":[{"id":"gpt-6.2-sol","displayName":"GPT-6.2 Sol","isDefault":true},{"id":"gpt-6.2-mini","displayName":"GPT-6.2 Mini"}]}}';;
esac
"#
        }
        "claude" => {
            "#!/bin/sh\n[ \"$1\" = auth ] && echo '{\"loggedIn\":true,\"email\":\"ada@example.com\"}'\nexit 0\n"
        }
        _ => "#!/bin/sh\nexit 0\n",
    }
}

/// Puts an agent there as its installer would.
#[cfg(all(test, unix))]
pub(super) fn install(dir: &Path, id: &str) -> PathBuf {
    write(dir, id, signed_in(id))
}

fn write(dir: &Path, id: &str, script: &str) -> PathBuf {
    let path = command(dir, id);
    let _ = std::fs::write(&path, script);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    path
}

pub(super) fn tick(s: &mut Molly, now: f64) {
    let Some(scene) = s.agent_watch.scene.as_mut() else { return };
    for (_, id, here) in scene.moves.extract_if(.., |(at, _, _)| now >= *at) {
        if here {
            write(&scene.dir, id, if id == "antigravity" { SIGNED_OUT } else { signed_in(id) });
        } else {
            let _ = std::fs::remove_file(command(&scene.dir, id));
        }
    }
}

fn without(s: &mut Molly, ids: &[&str]) {
    for p in s.providers.iter_mut().filter(|p| ids.contains(&p.id)) {
        (p.path, p.installed) = (None, false);
    }
    s.agent_auth.retain(|id, _| !ids.contains(id));
    s.agent_accounts.retain(|id, _| !ids.contains(id));
}

/// Setup's Agents step as Codex, then Antigravity, are installed, and Grok Build is removed.
pub fn setup(s: &mut Molly) {
    onboarding::scenes::at(s, Step::Agents);
    without(s, &["codex", "antigravity"]);
    let scene = Scene::new(s, &[(1.0, "codex", true), (3.0, "antigravity", true), (5.0, "cursor", false)]);
    s.agent_watch.scene = Some(scene);
}

/// The same with nothing there before the first one.
pub fn setup_first(s: &mut Molly) {
    onboarding::scenes::empty(s, Step::Agents);
    s.agent_auth.clear();
    s.agent_accounts.clear();
    s.agent_watch.scene = Some(Scene::new(s, &[(1.0, "codex", true)]));
}

/// Settings > Providers as Codex is installed.
pub fn providers(s: &mut Molly) {
    onboarding::scenes::first(s);
    s.settings.onboarding = None;
    s.onboarding = Default::default();
    without(s, &["codex"]);
    s.agent_watch.scene = Some(Scene::new(s, &[(1.0, "codex", true)]));
    s.open_settings(SettingsSection::Providers);
}

/// The model picker as Codex is installed.
pub fn picker(s: &mut Molly) {
    crate::pages::model_scenes::many(s);
    without(s, &["codex"]);
    s.models.retain(|m| m.provider != "codex" || m.auto);
    s.agent_watch.scene = Some(Scene::new(s, &[(1.0, "codex", true)]));
}

/// The sheet a chat box with nobody to send to opens, as Codex is installed.
pub fn sheet(s: &mut Molly) {
    onboarding::scenes::signed_out(s);
    onboarding::scenes::sheet(s);
    s.agent_watch.scene = Some(Scene::new(s, &[(1.0, "antigravity", false), (2.0, "codex", true)]));
}
