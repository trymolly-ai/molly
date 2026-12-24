//! Fixture chats for reading: one answer with everything Markdown has, and a chat of many turns
//! (`--scene answer-…`, `--scene chat-long…`); never default state.

use crate::state::Molly;
use crate::thread::{FileDiff, Item, Thread, ToolState};

/// Everything an answer to a real question tends to hold, one after another.
const ANSWER: &str = r#"The cache is why the second load is slow: every read takes the same lock, so eight requests wait in line behind one. Moving to a sharded map fixes it without changing anything the callers see.

## What's happening

`Cache::get` locks the **whole map** to update a timestamp. That's fine for one reader and terrible for eight, because a read that should take 40 ns waits for every other read to finish. See [the profile](https://example.com/profile) for the numbers.

1. A request comes in and calls `get`
2. `get` takes the write lock, even for a hit
3. Everyone else waits
   - including the background refresh
   - and the health check

### How the options compare

| Option | Hit time | Memory | Risk |
| :-- | --: | --: | :-- |
| Today, one lock | 310 ns | 48 MB | None, it's what we have |
| Sharded map | 42 ns | 51 MB | Low, same interface |
| Lock-free map | 38 ns | 66 MB | Needs a new dependency and a second look at eviction |

### The change

```rust
pub fn get(&self, key: &str) -> Option<Arc<Entry>> {
    // One shard, so other keys never wait for this one.
    let shard = &self.shards[hash(key) % SHARDS];
    let entry = shard.read().get(key)?.clone();
    entry.touched.store(now(), Ordering::Relaxed);
    Some(entry)
}
```

Eviction still walks every shard, which is slower than before, but it runs once a minute and nobody waits for it.

> The health check also reads this cache. If it ever needs to be exact, give it a lock of its own rather than going back to one for everyone.

#### Worth knowing

- **Order isn't kept.** Two entries touched in the same millisecond can be evicted either way round.
- **The size limit is per shard**, so one very busy shard can evict early while the others have room.
- Nothing on disk changes.

---

Run it with:

```sh
cargo bench --bench cache -- --save-baseline sharded
```

Want me to make the change, or measure the lock-free one first?"#;

fn user(text: &str) -> Item {
    Item::User { text: text.into(), attachments: Vec::new(), context: Vec::new(), checkpoint: None }
}

fn says(text: &str) -> Item {
    Item::Assistant { text: text.into() }
}

fn call(id: String, name: &str, summary: &str, state: ToolState) -> Item {
    Item::Tool {
        id,
        name: name.into(),
        summary: summary.into(),
        state,
        output: String::new(),
        diffs: Vec::new(),
        steps: Vec::new(),
    }
}

fn edit(id: String, path: &str) -> Item {
    Item::Tool {
        id,
        name: "Edit".into(),
        summary: path.into(),
        state: ToolState::Done,
        output: String::new(),
        diffs: vec![FileDiff {
            path: path.into(),
            patch: " impl Cache {\n-    lock: RwLock<Map>,\n+    shards: [RwLock<Map>; SHARDS],\n+    seed: u64,\n }"
                .into(),
        }],
        steps: Vec::new(),
    }
}

fn open(s: &mut Molly, title: &str, items: Vec<Item>) {
    let mut t = Thread::new(1, title.into(), None);
    t.provider = "claude".into();
    t.cwd = Some("/Projects/cache".into());
    for item in items {
        t.push(item);
    }
    s.next_thread_id = 2;
    s.active_thread = Some(1);
    s.threads.push(t);
}

/// One long answer: headings, both kinds of list, a table, code, a quote and a rule.
pub(crate) fn answer(s: &mut Molly) {
    open(
        s,
        "Why the second load is slow",
        vec![user("Why is the second load slower than the first? Compare the ways to fix it."), says(ANSWER)],
    );
}

/// A table with more columns than fit, and one whose words are long.
pub(crate) fn wide_tables(s: &mut Molly) {
    open(
        s,
        "Compare the plans",
        vec![
            user("Compare the plans"),
            says(
                "| Plan | Price | Seats | Storage | Support | Backups | Region | Uptime |\n| :-- | --: | --: | --: | :-- | :-- | :-- | --: |\n| Starter | $9 | 3 | 20 GB | Email | Weekly | Europe | 99.5% |\n| Team | $29 | 10 | 200 GB | Email and chat | Daily | Europe or US | 99.9% |\n| Business | $99 | Unlimited | 2 TB | A named person | Every hour | Anywhere | 99.99% |\n\nAnd what each file does:\n\n| File | What it does |\n| :-- | :-- |\n| `src/billing/subscriptions/renewal_reminders.rs` | Sends a reminder a week before a plan renews, and another the day before if the card on file has run out. |\n| `src/plans.rs` | Holds the prices. |",
            ),
        ],
    );
}

/// What someone asks over an afternoon, and how each is answered.
const TURNS: [(&str, &str); 6] = [
    ("Why is the second load slower than the first?", ANSWER),
    (
        "Make the change, and keep the old one behind a flag.",
        "Done. `Cache` now has 16 shards, and `CACHE_ONE_LOCK=1` brings the old behaviour back.\n\n- `src/cache.rs` holds the shards\n- `src/config.rs` reads the flag\n- The tests cover both",
    ),
    ("Does the health check still work?", "Yes. It reads through the same `get`, so it no longer waits either."),
    (
        "What about memory? We're close to the limit on the small machines, and I'd rather not find out in production.",
        "It goes from 48 MB to 51 MB with the cache full.\n\n## Where the 3 MB goes\n\nEach shard keeps room to grow, and 16 half-empty maps hold more spare room than one. You can get most of it back by calling `shrink_to_fit` after eviction, which costs about 2 ms a minute.\n\n## What I'd do\n\nLeave it. The small machines have 40 MB free with everything running, and the spare room is what keeps inserts fast.",
    ),
    (
        "Run the benchmark again and compare",
        "Hits are **7.4 times faster** with eight readers, and the same with one.\n\n| Readers | Before | After |\n| --: | --: | --: |\n| 1 | 41 ns | 42 ns |\n| 4 | 160 ns | 42 ns |\n| 8 | 310 ns | 42 ns |",
    ),
    (
        "Write the changelog entry",
        "Added under Unreleased:\n\n> Reading from the cache no longer waits for other readers. With eight at once it's about seven times faster.",
    ),
];

/// What they ask about the next two caches, each answered as the first was.
const AGAIN: [[&str; 6]; 2] = [
    [
        "The search page is slow the same way. Is it the same cause?",
        "Do the same there, behind the same flag.",
        "Does anything else read the search index?",
        "How much memory is that one going to take?",
        "Compare the search page before and after",
        "Add it to the changelog too",
    ],
    [
        "Is there anywhere else that waits on one lock?",
        "Fix those as well, one commit each.",
        "Is the flag still needed?",
        "What happens to memory if we go to 64 shards instead of 16?",
        "Run every benchmark one last time",
        "Sum it all up for the release notes",
    ],
];

/// The whole afternoon, with the work between.
pub(crate) fn long(s: &mut Molly) {
    let mut items = Vec::new();
    for round in 0..3 {
        for (n, (ask, answer)) in TURNS.iter().enumerate() {
            items.push(user(if round == 0 { ask } else { AGAIN[round - 1][n] }));
            let id = |part: &str| format!("{round}-{n}-{part}");
            if n != 2 {
                items.push(call(id("r"), "Read", "src/cache.rs", ToolState::Done));
                items.push(call(id("g"), "Grep", "Cache::get", ToolState::Done));
            }
            if n == 1 {
                items.push(edit(id("e"), "src/cache.rs"));
                items.push(edit(id("f"), "src/config.rs"));
                items.push(call(id("t"), "Bash", "cargo test", ToolState::Done));
            }
            if n == 4 {
                items.push(call(id("b"), "Bash", "cargo bench --bench cache", ToolState::Done));
            }
            items.push(says(answer));
        }
    }
    open(s, "Why the second load is slow", items);
}

/// One question and its answer in the chat that's open.
pub(crate) fn fixed(s: &mut Molly) {
    let id = s.active_thread;
    let Some(t) = s.threads.iter_mut().find(|t| Some(t.id) == id) else { return };
    t.items.clear();
    t.links.clear();
    t.push(user("People land on the home page after signing in, not the page they came from. Can you fix it?"));
    t.push(call("k1".into(), "Read", "src/redirect.rs", ToolState::Done));
    t.push(call("k2".into(), "Grep", "return_to", ToolState::Done));
    t.push(edit("k3".into(), "src/redirect.rs"));
    t.push(call("k4".into(), "Bash", "cargo test -p auth", ToolState::Done));
    t.push(says("Fixed. Signing in now takes people back to the page they came from, with their filters still set.\n\n### What was wrong\n\nThe address was saved **before** the query was added, so everything after the `?` was lost.\n\n```rust\nlet back = req.uri().path_and_query();\nsession.insert(\"return_to\", back.to_string());\n```\n\n- All 48 sign-in tests pass, with two new ones for this\n- Links to other sites are still refused\n\nWant me to open a pull request?"));
}
