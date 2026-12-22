//! The pane driven the way a user does: keys, forms and dropped cards.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use okena_core::extension::ApiExtension;
use okena_ui::theme::{DARK_THEME, GlobalThemeProvider};
use okena_workspace::extensions_state::{
    ClientExtension, ExtensionsState, GlobalExtensions, extension_key,
};
use okena_workspace::request_broker::RequestBroker;
use serde_json::{Value, json};

use crate::pane::{ExtensionPane, Field};

fn view(draft: &str) -> Value {
    let row = |id: &str| {
        json!({
            "id": id,
            "cells": [{ "text": format!("Row {id}") }],
            "detail": [{ "label": "Notes", "value": "See https://example.com" }],
            "form": {
                "id": "draft",
                "inputs": [{ "key": "body", "label": "Body", "kind": "multiline", "default": draft }],
                "submit": ["send"],
            },
        })
    };
    json!({
        "root": 2,
        "nodes": [
            { "kind": "table", "table": {
                "id": "rows",
                "columns": [{ "key": "name", "label": "Name", "kind": "text" }],
                "rows": [row("a"), row("b"), row("c")],
                "row_actions": ["send", "drop"],
                "bulk_actions": ["drop"],
            }},
            { "kind": "board", "board": {
                "id": "board",
                "columns": [{ "id": "todo", "label": "To do" }, { "id": "done", "label": "Done" }],
                "cards": [{ "id": "x", "column": "todo", "title": "Card" }],
                "move_action": "move",
            }},
            { "kind": "stack", "children": [0, 1] },
        ],
    })
}

fn extension(draft: &str, refreshed: u64) -> ClientExtension {
    let ext: ApiExtension = serde_json::from_value(json!({
        "id": "probe",
        "name": "Probe",
        "version": "1.0.0",
        "description": "",
        "enabled": true,
        "source": { "kind": "local", "path": "/tmp/probe" },
        "permissions": {},
        "state": { "kind": "ready" },
        "refreshed_at_ms": refreshed,
        "view": view(draft),
        "actions": [
            { "id": "send", "label": "Send", "primary": true,
              "inputs": [
                  { "key": "body", "label": "Body", "kind": "multiline" },
                  { "key": "when", "label": "When", "kind": "text" },
              ]},
            { "id": "drop", "label": "Drop", "destructive": true },
            { "id": "move", "label": "Move", "destructive": true,
              "inputs": [{ "key": "column", "label": "Column", "kind": "text", "required": true }] },
        ],
    }))
    .expect("an extension");
    ClientExtension {
        connection_id: "local".into(),
        connection_name: "local".into(),
        local: true,
        ext,
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<ExtensionPane>, Entity<ExtensionsState>, &mut VisualTestContext) {
    let state = cx.update(|cx| {
        cx.set_global(GlobalThemeProvider(|_| DARK_THEME));
        gpui_component::init(cx);
        let state = cx.new(|_| ExtensionsState::default());
        cx.set_global(GlobalExtensions(state.clone()));
        state.update(cx, |s, cx| s.replace(vec![extension("Hello", 1)], cx));
        state
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let broker = cx.new(|_| RequestBroker::new());
        let badges = Arc::new(|_: &ClientExtension, _: &gpui::App| HashMap::new());
        ExtensionPane::new(extension_key("local", "probe"), broker, badges, cx)
    });
    pane.update_in(cx, |pane, window, cx| window.focus(&pane.focus, cx));
    cx.run_until_parked();
    (pane, state, cx)
}

fn opened(pane: &Entity<ExtensionPane>, cx: &mut VisualTestContext) -> Option<String> {
    pane.read_with(cx, |p, _| p.opened.as_ref().map(|o| o.item.clone()))
}

fn body(pane: &Entity<ExtensionPane>, key: &str, cx: &mut VisualTestContext) -> String {
    pane.read_with(cx, |p, cx| match &p.forms[key][0].1 {
        Field::Text(state) => state.read(cx).value().to_string(),
        _ => panic!("a text field"),
    })
}

#[gpui::test]
fn keys_walk_the_rows_and_the_panel_follows(cx: &mut TestAppContext) {
    let (pane, _, cx) = open(cx);
    cx.simulate_keystrokes("down enter");
    assert_eq!(opened(&pane, cx).as_deref(), Some("a"));
    cx.simulate_keystrokes("j j j");
    assert_eq!(opened(&pane, cx).as_deref(), Some("c"), "it stops at the last row");
    cx.simulate_keystrokes("x");
    pane.read_with(cx, |p, _| assert!(p.tables["rows"].selected.contains("c")));
    cx.simulate_keystrokes("escape");
    assert_eq!(opened(&pane, cx), None);
    pane.read_with(cx, |p, _| assert_eq!(p.tables["rows"].selected.len(), 1, "the panel closes first"));
    cx.simulate_keystrokes("escape");
    pane.read_with(cx, |p, _| assert!(p.tables["rows"].selected.is_empty()));
}

#[gpui::test]
fn typing_in_the_filter_is_not_a_shortcut(cx: &mut TestAppContext) {
    let (pane, _, cx) = open(cx);
    cx.simulate_keystrokes("/");
    cx.simulate_input("jx");
    pane.read_with(cx, |p, _| {
        assert_eq!(p.tables["rows"].filter, "jx");
        assert!(p.tables["rows"].selected.is_empty());
        assert_eq!(p.tables["rows"].focused, None);
    });
}

#[gpui::test]
fn a_forms_values_go_with_its_action_and_only_the_rest_is_asked(cx: &mut TestAppContext) {
    let (pane, _, cx) = open(cx);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    pane.update(cx, |p, cx| p.submit_form("rows/a/draft", "send", vec!["a".into()], cx));
    pane.read_with(cx, |p, _| {
        let pending = p.pending.as_ref().expect("it asks when");
        assert_eq!(pending.items, ["a"]);
        assert_eq!(pending.given, [("body".to_string(), "Hello".to_string())]);
        let asked: Vec<_> = pending.fields.iter().map(|(i, _)| i.key.as_str()).collect();
        assert_eq!(asked, ["when"]);
    });
}

#[gpui::test]
fn a_refresh_updates_untouched_forms_and_leaves_edited_ones(cx: &mut TestAppContext) {
    let (pane, state, cx) = open(cx);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("j");
    cx.run_until_parked();
    pane.update(cx, |p, cx| {
        let Field::Text(input) = &p.forms["rows/b/draft"][0].1 else { panic!("a text field") };
        input.clone().update(cx, |input, cx| input.set_value("Mine", cx));
    });
    state.update(cx, |s, cx| s.replace(vec![extension("Hello again", 2)], cx));
    cx.run_until_parked();
    assert_eq!(body(&pane, "rows/a/draft", cx), "Hello again");
    assert_eq!(body(&pane, "rows/b/draft", cx), "Mine");
}

#[gpui::test]
fn a_dropped_card_moves_at_once_and_back_when_declined(cx: &mut TestAppContext) {
    let (pane, _, cx) = open(cx);
    pane.update(cx, |p, cx| p.move_card("board", "x", "done", "move", cx));
    pane.read_with(cx, |p, _| {
        let pending = p.pending.as_ref().expect("a destructive move asks first");
        assert!(pending.confirming, "the column needs no asking");
        assert_eq!(pending.given, [("column".to_string(), "done".to_string())]);
        assert_eq!(p.moved.len(), 1);
    });
    pane.update(cx, |p, cx| p.cancel_pending(cx));
    pane.read_with(cx, |p, _| assert!(p.moved.is_empty()));
}

#[gpui::test]
fn a_question_about_a_row_names_it_by_its_title(cx: &mut TestAppContext) {
    let (pane, _, cx) = open(cx);
    let named = |pane: &Entity<ExtensionPane>, items: &[&str], cx: &mut VisualTestContext| {
        let items: Vec<String> = items.iter().map(|i| i.to_string()).collect();
        pane.read_with(cx, |p, cx| p.target_of(&p.extension(cx).expect("the probe").ext, &items))
    };
    assert_eq!(named(&pane, &["a"], cx), ": Row a");
    assert_eq!(named(&pane, &["x"], cx), ": Card");
    assert_eq!(named(&pane, &["gone"], cx), ": gone");
    assert_eq!(named(&pane, &["a", "b"], cx), " on 2 rows");
    assert_eq!(named(&pane, &[], cx), "");
}
