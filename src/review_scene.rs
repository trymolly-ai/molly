//! `--scene review`: a change across several files, as an agent leaves one. Fixture only.

use rune_kit::diff::{FileDiff, FileStatus, LineKind};

use crate::state::{Molly, Project, RailTab};

const CART_BEFORE: &str = r#"import { formatPrice } from "./money";

export type Item = {
  id: string;
  name: string;
  price: number;
  quantity: number;
};

export function total(items: Item[]) {
  let sum = 0;
  for (const item of items) {
    sum += item.price;
  }
  return sum;
}

export function remove(items: Item[], id: string) {
  return items.filter((item) => item.id !== id);
}

export function count(items: Item[]) {
  return items.length;
}

export function isEmpty(items: Item[]) {
  return items.length === 0;
}

export function summary(items: Item[]) {
  return `${count(items)} items, ${formatPrice(total(items))}`;
}
"#;

const CART_AFTER: &str = r#"import { formatPrice } from "./money";
import { discountFor } from "./discounts";

export type Item = {
  id: string;
  name: string;
  price: number;
  quantity: number;
};

export function total(items: Item[], code?: string) {
  let sum = 0;
  for (const item of items) {
    sum += item.price * item.quantity;
  }
  return sum - discountFor(sum, code);
}

export function remove(items: Item[], id: string) {
  return items.filter((item) => item.id !== id);
}

export function count(items: Item[]) {
  return items.length;
}

export function isEmpty(items: Item[]) {
  return items.length === 0;
}

export function summary(items: Item[], code?: string) {
  const n = count(items);
  return `${n} ${n === 1 ? "item" : "items"}, ${formatPrice(total(items, code))}`;
}
"#;

const DISCOUNTS: &str = r#"const CODES: Record<string, number> = {
  WELCOME10: 0.1,
  FRIENDS20: 0.2,
};

export function discountFor(sum: number, code?: string) {
  return Math.round(sum * (CODES[code?.toUpperCase() ?? ""] ?? 0));
}
"#;

/// What git's patch says of a changed file: only the lines around its changes, and the few
/// between two that are close.
fn patched(path: &str, before: &str, after: &str) -> FileDiff {
    let mut patch = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n");
    for hunk in &FileDiff::from_texts_with_context(path, before, after, 4).hunks {
        patch += &format!("{}\n", hunk.header());
        for line in &hunk.lines {
            let sign = match line.kind {
                LineKind::Added => '+',
                LineKind::Removed => '-',
                LineKind::Context => ' ',
            };
            patch += &format!("{sign}{}\n", line.text);
        }
    }
    rune_kit::diff::parse(&patch).remove(0)
}

/// A big change: 60 files, one of them a lock file with 4,000 lines.
pub fn large(s: &mut Molly) {
    scene(s);
    let lines =
        |n: usize, word: &str| (0..n).map(|i| format!("export const {word}{i} = read({i});\n")).collect::<String>();
    let areas = ["src/cart", "src/checkout", "src/orders", "src/shared/money", "tests/checkout", "docs"];
    let names = [
        "index.ts",
        "view.tsx",
        "store.ts",
        "totals.ts",
        "format.ts",
        "discounts.ts",
        "types.ts",
        "rules.ts",
        "copy.ts",
        "README.md",
    ];
    let mut files: Vec<FileDiff> = areas
        .iter()
        .enumerate()
        .flat_map(|(a, area)| names.iter().enumerate().map(move |(n, name)| (a, n, format!("{area}/{name}"))))
        .take(59)
        .map(|(a, n, path)| {
            let (before, size) = (lines(40, "part"), 1 + (a * 7 + n * 5) % 23);
            let after = before.lines().enumerate().fold(String::new(), |out, (i, line)| {
                if i < size { format!("{out}{line} // {a}\n") } else { format!("{out}{line}\n") }
            });
            patched(&path, &before, &after)
        })
        .collect();
    files.push(patched("package-lock.json", "{\n}\n", &format!("{{\n{}}}\n", lines(4_000, "pkg"))));
    files.sort_by(|a, b| a.path().cmp(b.path()));
    let (dir, n) = (s.workspace_root().unwrap_or_default(), files.len());
    s.rail_diffs.set_files(Vec::new());
    s.rail.set_width(440.0);
    s.land_changes(s.rail_req, &dir, "discount-codes".into(), files, n, Vec::new());
}

/// The cart alone, as pressing it in an answer opens it.
pub fn file(s: &mut Molly) {
    scene(s);
    crate::files::changed_scene(s, "src/cart.ts", CART_AFTER, vec![(2, 1), (11, 1), (14, 1), (16, 1), (31, 3)]);
}

/// Every unchanged line of the cart opened, read from the file as a press would.
pub(crate) fn around(s: &mut Molly) {
    scene(s);
    for gap in 0..=s.rail_diffs.files()[1].hunks.len() {
        s.rail_diffs.expand(1, gap, rune_kit::diff::Expand::All);
    }
    s.rail_diffs.set_text(1, Some(CART_AFTER));
}

/// Words found, gone to the second match.
pub(crate) fn find(s: &mut Molly) {
    scene(s);
    let tx = &mut rune::Tx::default();
    s.toggle_changes_find(tx);
    s.diff_find.edit = rune::TextEdit::new("code");
    s.find_in_changes();
    for _ in 0..2 {
        s.step_changes_find(true, tx);
    }
}

fn shop() -> Vec<FileDiff> {
    let whole = |path: &str, body: &str, status| {
        let added = status == FileStatus::Added;
        let mut f = if added { FileDiff::from_texts(path, "", body) } else { FileDiff::from_texts(path, body, "") };
        f.status = status;
        if added {
            f.old_path = None
        } else {
            f.new_path = None
        }
        f
    };
    vec![
        FileDiff::from_texts(
            "README.md",
            "# Corner shop\n\nA small shop.\n\nRun `npm start`.\n",
            "# Corner shop\n\nA small shop with discount codes.\n\nRun `npm start`.\n",
        ),
        patched("src/cart.ts", CART_BEFORE, CART_AFTER),
        whole("src/discounts.ts", DISCOUNTS, FileStatus::Added),
        whole("src/old-sale.ts", "export const SALE = false;\n", FileStatus::Deleted),
    ]
}

/// The first file read and ticked, with the list of files open.
pub(crate) fn files(s: &mut Molly) {
    scene(s);
    s.toggle_reviewed(0, &mut rune::Tx::default());
    s.open_changed_files();
}

pub(crate) fn scene(s: &mut Molly) {
    let here = std::env::temp_dir().join("corner-shop").to_string_lossy().into_owned();
    s.projects.push(Project { id: 900, name: "corner-shop".into(), path: here.clone() });
    s.active_project = Some(900);
    s.auto_refresh.root = Some(here.clone());
    crate::git_actions::scene_status(s);
    s.rail.toggle();
    s.rail.set_width(640.0);
    s.rail_tab = RailTab::Changes;
    let files = shop();
    let total = files.len();
    s.land_changes(s.rail_req, &here, "discount-codes".into(), files, total, Vec::new());
}
