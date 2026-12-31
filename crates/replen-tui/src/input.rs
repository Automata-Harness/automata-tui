//! Semantic input actions over crossterm's single terminal decoder.
//!
//! The interactive TUI and headless PTY tests both reach crossterm as the one
//! decoder for legacy and enhanced key sequences; this module maps the decoded
//! key event plus the mutable keymap into one semantic action vocabulary so
//! movement, editing, copy/paste and conversation controls cannot drift between
//! handlers or maintain a second raw-sequence parser.

use crossterm::event::{KeyCode, KeyModifiers};

use crate::Keymap;

/// One semantic action an input key can invoke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticAction {
    MoveCharLeft,
    MoveCharRight,
    MoveWordLeft,
    MoveWordRight,
    MoveLineStart,
    MoveLineEnd,
    MoveDocumentStart,
    MoveDocumentEnd,
    ExtendCharLeft,
    ExtendCharRight,
    ExtendWordLeft,
    ExtendWordRight,
    ExtendLineStart,
    ExtendLineEnd,
    ExtendDocumentStart,
    ExtendDocumentEnd,
    DeleteCharBack,
    DeleteCharForward,
    DeleteWordBack,
    DeleteWordForward,
    Copy,
    Paste,
    PasteText,
    Queue,
    SendNow,
    Rewind,
    UndoRewind,
    JumpCurrent,
}

fn matches(binding: &crate::KeyBinding, code: KeyCode, modifiers: KeyModifiers) -> bool {
    if !binding.matches(code, modifiers) {
        return false;
    }
    if binding.key.chars().count() == 1 && matches!(code, KeyCode::Char(_)) {
        binding.shift == modifiers.contains(KeyModifiers::SHIFT)
    } else {
        true
    }
}

/// Classify one decoded key event using the keymap's remappable defaults.
#[must_use]
pub fn classify(keymap: &Keymap, code: KeyCode, modifiers: KeyModifiers) -> Option<SemanticAction> {
    let bindings = [
        (&keymap.copy_selection, SemanticAction::Copy),
        (&keymap.paste_clipboard, SemanticAction::Paste),
        (&keymap.paste_plain, SemanticAction::PasteText),
        (&keymap.queue_toggle, SemanticAction::Queue),
        (&keymap.send_now, SemanticAction::SendNow),
        (&keymap.rewind_conversation, SemanticAction::Rewind),
        (&keymap.undo_rewind, SemanticAction::UndoRewind),
        (&keymap.jump_current, SemanticAction::JumpCurrent),
        (&keymap.move_left, SemanticAction::MoveCharLeft),
        (&keymap.move_right, SemanticAction::MoveCharRight),
        (&keymap.move_word_left, SemanticAction::MoveWordLeft),
        (&keymap.move_word_right, SemanticAction::MoveWordRight),
        (&keymap.move_line_start, SemanticAction::MoveLineStart),
        (&keymap.move_line_end, SemanticAction::MoveLineEnd),
        (
            &keymap.move_document_start,
            SemanticAction::MoveDocumentStart,
        ),
        (&keymap.move_document_end, SemanticAction::MoveDocumentEnd),
        (&keymap.extend_char_left, SemanticAction::ExtendCharLeft),
        (&keymap.extend_char_right, SemanticAction::ExtendCharRight),
        (&keymap.extend_word_left, SemanticAction::ExtendWordLeft),
        (&keymap.extend_word_right, SemanticAction::ExtendWordRight),
        (&keymap.extend_line_start, SemanticAction::ExtendLineStart),
        (&keymap.extend_line_end, SemanticAction::ExtendLineEnd),
        (
            &keymap.extend_document_start,
            SemanticAction::ExtendDocumentStart,
        ),
        (
            &keymap.extend_document_end,
            SemanticAction::ExtendDocumentEnd,
        ),
        (&keymap.delete_back, SemanticAction::DeleteCharBack),
        (&keymap.delete_forward, SemanticAction::DeleteCharForward),
        (&keymap.delete_word_back, SemanticAction::DeleteWordBack),
        (
            &keymap.delete_word_forward,
            SemanticAction::DeleteWordForward,
        ),
    ];
    for (binding, action) in bindings {
        if matches(binding, code, modifiers) {
            return Some(action);
        }
    }
    // Compatibility aliases kept beside the remappable defaults.
    if modifiers.contains(KeyModifiers::ALT) && !modifiers.contains(KeyModifiers::SHIFT) {
        match code {
            KeyCode::Left => return Some(SemanticAction::MoveWordLeft),
            KeyCode::Right => return Some(SemanticAction::MoveWordRight),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{SemanticAction, classify};
    use crate::Keymap;
    use crossterm::event::{KeyCode, KeyModifiers};

    #[test]
    fn default_semantic_actions_cover_movement_edit_and_conversation_keys() {
        let map = Keymap::default();
        assert_eq!(
            classify(&map, KeyCode::Left, KeyModifiers::NONE),
            Some(SemanticAction::MoveCharLeft)
        );
        assert_eq!(
            classify(&map, KeyCode::Left, KeyModifiers::CONTROL),
            Some(SemanticAction::MoveWordLeft)
        );
        assert_eq!(
            classify(&map, KeyCode::Right, KeyModifiers::ALT),
            Some(SemanticAction::MoveWordRight)
        );
        assert_eq!(
            classify(&map, KeyCode::Home, KeyModifiers::SHIFT),
            Some(SemanticAction::ExtendLineStart)
        );
        assert_eq!(
            classify(&map, KeyCode::Delete, KeyModifiers::ALT),
            Some(SemanticAction::DeleteWordForward)
        );
        assert_eq!(
            classify(&map, KeyCode::Char('w'), KeyModifiers::CONTROL),
            Some(SemanticAction::DeleteWordBack)
        );
        assert_eq!(
            classify(
                &map,
                KeyCode::Char('C'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT
            ),
            Some(SemanticAction::Copy)
        );
        assert_eq!(
            classify(&map, KeyCode::Char('v'), KeyModifiers::CONTROL),
            Some(SemanticAction::Paste)
        );
        assert_eq!(
            classify(
                &map,
                KeyCode::Char('v'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT
            ),
            Some(SemanticAction::PasteText)
        );
        assert_eq!(
            classify(&map, KeyCode::End, KeyModifiers::CONTROL),
            Some(SemanticAction::JumpCurrent)
        );
    }

    #[test]
    fn semantic_bindings_are_remappable_from_json() {
        let map: Keymap = serde_json::from_str(
            r#"{
                "move_word_left": "alt+h",
                "delete_word_back": "ctrl+alt+backspace",
                "send_now": "ctrl+s",
                "copy_selection": "ctrl+shift+y"
            }"#,
        )
        .unwrap_or_else(|_| panic!("keymap"));
        assert_eq!(
            classify(&map, KeyCode::Char('h'), KeyModifiers::ALT),
            Some(SemanticAction::MoveWordLeft)
        );
        assert_eq!(classify(&map, KeyCode::Left, KeyModifiers::CONTROL), None);
        assert_eq!(
            classify(
                &map,
                KeyCode::Backspace,
                KeyModifiers::CONTROL | KeyModifiers::ALT
            ),
            Some(SemanticAction::DeleteWordBack)
        );
        assert_eq!(
            classify(&map, KeyCode::Char('s'), KeyModifiers::CONTROL),
            Some(SemanticAction::SendNow)
        );
        assert_eq!(
            classify(
                &map,
                KeyCode::Char('y'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT
            ),
            Some(SemanticAction::Copy)
        );
    }
}
