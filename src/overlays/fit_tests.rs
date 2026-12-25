//! Dialogs with the largest text in the smallest window: nothing lies over anything else, and all of
//! it can be reached.
use rune::{Env, Runtime};

use crate::state::Molly;
use crate::tests::rect_of;

/// Molly in its smallest window, with text at `percent`.
fn smallest(percent: u16, change: impl FnOnce(&mut Molly)) -> Runtime<Molly> {
    let mut s = crate::tests::hermetic();
    crate::chat_org::sidebar_scene(&mut s);
    s.active_thread = Some(1);
    s.settings.interface_scale = Some(percent);
    change(&mut s);
    let mut rt = Runtime::new(s, crate::shell::view, (560.0, 480.0), Env::new(true, 1.0));
    rt.set_system_reduced_motion(true);
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(0.016);
    rt
}

fn within([x, y, w, h]: [f32; 4], card: [f32; 4]) -> bool {
    x >= card[0] && y >= card[1] && x + w <= card[0] + card[2] + 0.1 && y + h <= card[1] + card[3] + 0.1
}

#[test]
fn a_workflow_can_be_edited_with_large_text_in_a_small_window() {
    let mut rt = smallest(200, |s| {
        s.edit_workflow(1);
        s.workflow_editor.add();
        s.workflow_editor.add();
    });
    let card = rect_of(&rt, "workflow-editor");
    for key in ["workflow-step-0", "workflow-add", "wf-auto", "wf-once", "wf-day", "workflow-access"] {
        rt.update(|_, tx| tx.scroll_into_view(key));
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let all = rt.elements();
        let shown = all.iter().find(|e| e.key.as_deref() == Some(key)).unwrap();
        let cancel = rect_of(&rt, "workflow-cancel");
        assert!(within(shown.visible, card) && shown.visible[2] >= shown.rect[2] - 0.1, "{key} {:?}", shown.rect);
        assert!(shown.visible[3] > 20.0 && shown.visible[1] + shown.visible[3] <= cancel[1], "{key} is in sight");
        for answer in ["workflow-cancel", "workflow-save"] {
            assert!(within(rect_of(&rt, answer), card), "{answer} stays while the rest scrolls");
        }
    }
}

#[test]
fn why_a_workflow_wasnt_saved_is_in_sight() {
    for percent in [100, 125, 200] {
        let mut rt = smallest(percent, |s| s.edit_workflow(1));
        rt.update(|s, _| s.save_workflow(1));
        rt.settle_all();
        rt.frame(0.016);
        let all = rt.elements();
        let why = all.iter().find(|e| e.key.as_deref() == Some("workflow-error")).expect("an empty step isn't saved");
        assert_eq!(why.visible, why.rect, "{percent}%");
        assert!(why.rect[1] + why.rect[3] <= rect_of(&rt, "workflow-save")[1], "{percent}%");
    }
}

/// At the usual size the steps scroll by themselves, and what's chosen under them stays.
#[test]
fn a_long_workflow_keeps_its_choices_in_sight() {
    let rt = smallest(100, |s| {
        s.edit_workflow(1);
        for _ in 0..9 {
            s.workflow_editor.add();
        }
    });
    let save = rect_of(&rt, "workflow-save");
    for key in ["workflow-step-0", "workflow-add", "wf-auto", "wf-once", "workflow-access"] {
        let [_, y, _, h] = rect_of(&rt, key);
        assert!(y + h <= save[1], "{key}");
    }
}
