//! What an agent asks, on the chat box (`--scene ask…`).

use crate::state::Molly;
use crate::thread::{
    ApprovalOption, ApprovalState, FieldKind, FieldOption, FormField, FormState, Item, OptionKind, Thread,
    ThreadStatus, ToolState,
};

const CHECKLIST: &str = "┌──────────────────────┐\n│  Get started         │\n│  [x] Add your data   │\n│  [ ] Invite a friend │\n│  [ ] Pick a color    │\n└──────────────────────┘";
const PICTURE: &str = "┌──────────────────────┐\n│       .-----.        │\n│       |  +  |        │\n│       '-----'        │\n│    Nothing yet       │\n│    [ Add data ]      │\n└──────────────────────┘";
const SAMPLE: &str = "┌──────────────────────┐\n│  Sales (sample)      │\n│        ▇             │\n│  ▃  ▅  ▇  ▂  ▆       │\n│  M  T  W  T  F       │\n└──────────────────────┘";

pub(crate) fn field(at: usize, title: &str, several: bool, options: &[(&str, &str, &str)]) -> FormField {
    let options = options
        .iter()
        .map(|(label, description, preview)| FieldOption {
            value: (*label).into(),
            label: (*label).into(),
            description: (*description).into(),
            preview: (*preview).into(),
        })
        .collect();
    FormField {
        key: at.to_string(),
        title: title.into(),
        description: String::new(),
        kind: if several { FieldKind::Multi { options, min: None, max: None } } else { FieldKind::Choice { options } },
        required: true,
        default: None,
        secret: false,
        open: true,
    }
}

pub(crate) fn queue(at: usize) -> FormField {
    field(
        at,
        "Which queue should the ingest service use?",
        false,
        &[
            ("Kafka (Recommended)", "A durable log, with a day of events to replay after a bad deploy", ""),
            ("SQS", "Managed, nothing to run, but no replay", ""),
            ("Postgres queue", "The database you already have, though bursts may outrun it", ""),
            ("NATS JetStream", "Light, with replay, and a smaller community", ""),
        ],
    )
}

fn sketches(at: usize) -> FormField {
    field(
        at,
        "What should the dashboard show before there is any data?",
        false,
        &[
            ("Checklist (Recommended)", "Says what to do first", CHECKLIST),
            ("Picture", "One thing to press", PICTURE),
            ("Sample data", "Shows what it will look like", SAMPLE),
        ],
    )
}

fn regions(at: usize) -> FormField {
    field(
        at,
        "Where should it run?",
        true,
        &[
            ("Europe", "Frankfurt and Dublin", ""),
            ("United States", "Virginia and Oregon", ""),
            ("Asia", "Tokyo and Singapore", ""),
        ],
    )
}

pub(crate) fn chat(s: &mut Molly, asked: Vec<Item>) {
    let mut t = Thread::new(1, "Build the ingest service".into(), None);
    t.provider = "claude".into();
    t.push(Item::User {
        text: "Build the ingest service, and a dashboard to watch it with.".into(),
        attachments: Vec::new(),
        context: Vec::new(),
        checkpoint: None,
    });
    t.push(Item::Assistant {
        text: "I'll read what's there first, then ask you about anything that's hard to change later.".into(),
    });
    for (id, summary) in [("a", "src/ingest.rs"), ("b", "src/events.rs")] {
        t.push(Item::Tool {
            id: id.into(),
            name: "Read".into(),
            summary: summary.into(),
            state: ToolState::Done,
            output: String::new(),
            diffs: Vec::new(),
            steps: Vec::new(),
        });
    }
    asked.into_iter().for_each(|item| t.push(item));
    t.status = ThreadStatus::Waiting;
    s.threads.push(t);
    s.next_thread_id = 2;
    s.active_thread = Some(1);
}

pub(crate) fn form(request: &str, fields: Vec<FormField>) -> Item {
    Item::Form {
        request_id: request.into(),
        source: "Claude Code".into(),
        message: String::new(),
        fields,
        url: None,
        state: FormState::Pending,
        answers: Vec::new(),
    }
}

fn permission(request: &str, tool: &str, summary: &str, detail: &str) -> Item {
    Item::Approval {
        request_id: request.into(),
        tool: tool.into(),
        summary: summary.into(),
        detail: detail.into(),
        state: ApprovalState::Pending,
        options: vec![
            ApprovalOption::new("allow", "", OptionKind::AllowOnce),
            ApprovalOption::new("deny", "", OptionKind::RejectOnce),
        ],
        diffs: Vec::new(),
        choice: None,
    }
}

pub(crate) fn one(s: &mut Molly) {
    chat(s, vec![form("q1", vec![queue(0)])]);
}
pub(crate) fn first_of_three(s: &mut Molly) {
    chat(s, vec![form("q1", vec![queue(0), sketches(1), regions(2)])]);
}
pub(crate) fn pictures(s: &mut Molly) {
    chat(s, vec![form("q1", vec![sketches(0)])]);
}
pub(crate) fn several(s: &mut Molly) {
    chat(s, vec![form("q1", vec![regions(0)])]);
    s.toggle_form_option(1, "q1", "0", "Europe");
}
pub(crate) fn typed(s: &mut Molly) {
    one(s);
    s.composer = rune::TextEdit::new("2");
    // It's this chat's draft, so the first draft swap keeps it.
    s.draft_thread = s.active_thread;
}
pub(crate) fn command(s: &mut Molly) {
    chat(s, vec![permission("r1", "Bash", "cargo add rdkafka", "cargo add rdkafka --features tokio")]);
}
/// `wrote` lines added to each file, among some that stay.
fn change(request: &str, files: &[(&str, usize)], new: bool) -> Item {
    let mut item = permission(request, "Edit", files[0].0, "");
    if let Item::Approval { diffs, options, .. } = &mut item {
        *diffs = files
            .iter()
            .map(|&(path, wrote)| {
                let kept = if new { "" } else { " use crate::queue::Queue;\n \n-pub fn start() {}\n" };
                let lines = (1..=wrote)
                    .map(|n| format!("+pub fn step_{n}(queue: &Queue) -> usize {{ queue.len() + {n} }}\n"))
                    .collect::<String>();
                crate::thread::FileDiff { path: path.into(), patch: format!("{kept}{lines}") }
            })
            .collect();
        options.insert(1, ApprovalOption::always("always", "file edits, until this turn ends"));
    }
    item
}
pub(crate) fn long_change(s: &mut Molly) {
    chat(s, vec![change("r1", &[("src/ingest.rs", 120), ("src/queue/retry.rs", 60), ("tests/ingest.rs", 20)], false)]);
}
pub(crate) fn long_file(s: &mut Molly) {
    chat(s, vec![change("r1", &[("src/ingest.rs", 120)], false)]);
}
pub(crate) fn new_file(s: &mut Molly) {
    chat(s, vec![change("r1", &[("src/queue.rs", 4)], true)]);
}
/// In little room, beside the panel.
pub(crate) fn new_file_beside(s: &mut Molly) {
    new_file(s);
    s.rail.set_open(true);
}
pub(crate) fn long_command(s: &mut Molly) {
    chat(
        s,
        vec![permission(
            "r1",
            "Bash",
            "docker run",
            "docker run --rm --network host --volume \"$PWD\":/work --workdir /work --env DATABASE_URL=postgres://ingest@localhost:5432/events --env KAFKA_BROKERS=localhost:9092,localhost:9093 --env RUST_LOG=ingest=debug,sqlx=warn ghcr.io/example/ingest-tools:2026-12 bash -c \"cargo sqlx migrate run && cargo run --release --bin backfill -- --from 2026-01-01 --to 2026-12-01 --batch 5000 && rm -rf /work/.cache\"",
        )],
    );
}
pub(crate) fn command_elsewhere(s: &mut Molly) {
    chat(s, vec![permission("r1", crate::agent::acp::OUTSIDE_COMMAND, "/srv/garden-app", "npm install")]);
}
pub(crate) fn folder(s: &mut Molly) {
    chat(s, vec![permission("r1", "Folder", "~/Projects/garden-app", "shopping.md")]);
}
pub(crate) fn plan(s: &mut Molly) {
    chat(
        s,
        vec![permission(
            "r1",
            "ExitPlanMode",
            "",
            "## Ingest service\n\n1. Add a `Queue` trait with one Kafka implementation.\n2. Move the retry loop out of `ingest.rs`.\n3. Keep a day of events, so a bad deploy can be replayed.\n\nThe dashboard reads from the same queue, so nothing else changes.",
        )],
    );
}
pub(crate) fn answered(s: &mut Molly) {
    let mut item = form("q1", vec![queue(0), regions(1)]);
    if let Item::Form { state, answers, .. } = &mut item {
        *state = FormState::Sent;
        *answers = vec![
            ("Which queue should the ingest service use?".into(), "Kafka (Recommended)".into()),
            ("Where should it run?".into(), "Europe, United States".into()),
        ];
    }
    chat(
        s,
        vec![
            item,
            Item::Assistant { text: "Kafka it is, in Europe and the United States. I'll start with the queue.".into() },
        ],
    );
    s.threads[0].status = ThreadStatus::Idle;
}
/// Put off, by the same press a person makes.
pub(crate) fn later(s: &mut Molly) {
    first_of_three(s);
    s.put_off_first(1);
}
pub(crate) fn light(s: &mut Molly) {
    s.settings.color_mode = crate::state::ColorMode::Light;
}
