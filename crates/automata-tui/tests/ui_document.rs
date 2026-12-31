// SPDX-License-Identifier: MIT OR Apache-2.0
use automata_tui::{resolve_ui_document, ui_document_capabilities};
use automata_ui::document::{ResolvedNode, UiSurface, fixtures};
use serde_json::{Value, json};

fn snapshot() -> Value {
    json!({
        "workspace": {"name": "automata", "path": "/workspace/automata"},
        "sessions": [
            {"id": "a", "title": "First", "active": false},
            {"id": "b", "title": "Review", "active": true}
        ],
        "open_sessions": [
            {"id": "a", "title": "First", "status": "complete", "active": false},
            {"id": "b", "title": "Review parser patch", "status": "permission", "active": true}
        ]
    })
}

#[test]
fn shared_ui_document_capabilities_and_fallback_for_tui() {
    let caps = ui_document_capabilities();
    assert_eq!(caps.surface, UiSurface::Tui);
    assert_eq!(caps.schema_versions, vec![1]);
    assert!(caps.supported.iter().any(|kind| kind == "tab-strip"));
    assert!(caps.unsupported.iter().any(|kind| kind == "scene-ref"));
    assert!(caps.fallback);

    let resolved = resolve_ui_document(fixtures::CROSS_SURFACE, &snapshot())
        .unwrap_or_else(|_| panic!("resolve"));
    assert_eq!(resolved.schema_version, 1);
    assert_eq!(resolved.surface, caps.surface);
    assert_eq!(resolved.fallback_count(), 1);
    assert!(resolved.has_fallback());
    assert_eq!(resolved.diagnostics[0].path, "root.children[3]");
    assert_eq!(resolved.diagnostics[0].id, "surface.scene");
    assert_eq!(resolved.diagnostics[0].text, "Embedded scene unavailable");
    match resolved.root {
        ResolvedNode::Rendered { children, .. } => {
            assert_eq!(children[0].id(), "surface.heading");
            assert!(children[3].is_fallback());
            assert_eq!(children[3].id(), "surface.scene");
        }
        ResolvedNode::Fallback { text, .. } => panic!("unexpected root fallback: {text}"),
    }

    let tabs =
        resolve_ui_document(fixtures::SESSION_TABS, &snapshot()).unwrap_or_else(|_| panic!("tabs"));
    assert!(!tabs.has_fallback());
    assert_eq!(tabs.root.id(), "workspace.tabs");
    assert_eq!(tabs.root.kind(), automata_ui::document::Intrinsic::TabStrip);

    let error = resolve_ui_document(fixtures::INVALID_UNKNOWN_FIELD, &snapshot())
        .err()
        .unwrap_or_else(|| panic!("negative fixture"));
    assert_eq!(error.code(), "document.unknown_field");
}
