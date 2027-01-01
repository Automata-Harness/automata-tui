//! Configurable terminal key bindings for the TUI.
use crossterm::event::{KeyCode, KeyModifiers};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

/// One key binding string such as `ctrl+p`, `enter`, `?` or `f1`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "String")]
pub struct KeyBinding {
    pub text: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

impl From<String> for KeyBinding {
    fn from(text: String) -> Self {
        let lower = text.to_lowercase();
        let (mut ctrl, mut alt, mut shift) = (false, false, false);
        let parts: Vec<&str> = lower.split('+').collect();
        let mut key = lower.clone();
        if parts.len() > 1 {
            let mut valid = true;
            for m in &parts[..parts.len() - 1] {
                match *m {
                    "ctrl" | "control" => ctrl = true,
                    "alt" | "meta" => alt = true,
                    "shift" => shift = true,
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid {
                parts[parts.len() - 1].clone_into(&mut key);
            }
        }
        Self {
            text,
            ctrl,
            alt,
            shift,
            key,
        }
    }
}

impl KeyBinding {
    #[must_use]
    pub fn matches(&self, code: KeyCode, modifiers: KeyModifiers) -> bool {
        let ctrl = modifiers.contains(KeyModifiers::CONTROL);
        let alt = modifiers.contains(KeyModifiers::ALT);
        let shift = modifiers.contains(KeyModifiers::SHIFT);
        if ctrl != self.ctrl || alt != self.alt {
            return false;
        }
        if self.key.len() > 1 && self.key != "tab" && shift != self.shift {
            return false;
        }
        match code {
            KeyCode::Enter => self.key == "enter",
            KeyCode::Esc => self.key == "esc" || self.key == "escape",
            KeyCode::Backspace => self.key == "backspace",
            KeyCode::Delete => self.key == "delete",
            KeyCode::Tab => self.key == "tab" && self.shift == shift,
            KeyCode::BackTab => self.key == "tab" && self.shift,
            KeyCode::Up => self.key == "up",
            KeyCode::Down => self.key == "down",
            KeyCode::Left => self.key == "left",
            KeyCode::Right => self.key == "right",
            KeyCode::PageUp => self.key == "pgup" || self.key == "pageup",
            KeyCode::PageDown => self.key == "pgdown" || self.key == "pagedown",
            KeyCode::Home => self.key == "home",
            KeyCode::End => self.key == "end",
            KeyCode::Char(c) => self.key == c.to_lowercase().to_string(),
            KeyCode::F(n) => self.key == format!("f{n}"),
            _ => false,
        }
    }
}

/// The TUI's rebindable action map.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keymap {
    pub palette: KeyBinding,
    pub help: KeyBinding,
    pub artifact: KeyBinding,
    pub quit: KeyBinding,
    pub cancel: KeyBinding,
    pub submit: KeyBinding,
    pub new_session: KeyBinding,
    pub toggle_sidebar: KeyBinding,
    pub expand_all: KeyBinding,
    pub style_cycle: KeyBinding,
    pub theme_picker: KeyBinding,
    pub effort_picker: KeyBinding,
    pub model_picker: KeyBinding,
    pub model_cycle: KeyBinding,
    pub agent_cycle: KeyBinding,
    pub permission: KeyBinding,
    pub approve: KeyBinding,
    pub deny: KeyBinding,
    pub next_session: KeyBinding,
    pub prev_session: KeyBinding,
    pub search: KeyBinding,
    pub jump_current: KeyBinding,
    pub send_now: KeyBinding,
    pub queue_toggle: KeyBinding,
    pub rewind_conversation: KeyBinding,
    pub undo_rewind: KeyBinding,
    pub copy_selection: KeyBinding,
    pub paste_clipboard: KeyBinding,
    pub paste_plain: KeyBinding,
    pub move_left: KeyBinding,
    pub move_right: KeyBinding,
    pub move_word_left: KeyBinding,
    pub move_word_right: KeyBinding,
    pub move_line_start: KeyBinding,
    pub move_line_end: KeyBinding,
    pub move_document_start: KeyBinding,
    pub move_document_end: KeyBinding,
    pub extend_char_left: KeyBinding,
    pub extend_char_right: KeyBinding,
    pub extend_word_left: KeyBinding,
    pub extend_word_right: KeyBinding,
    pub extend_line_start: KeyBinding,
    pub extend_line_end: KeyBinding,
    pub extend_document_start: KeyBinding,
    pub extend_document_end: KeyBinding,
    pub delete_back: KeyBinding,
    pub delete_forward: KeyBinding,
    pub delete_word_back: KeyBinding,
    pub delete_word_forward: KeyBinding,
    pub rename_session: KeyBinding,
    pub delete_session: KeyBinding,
    pub close_tab: KeyBinding,
    pub plugin_control: KeyBinding,
    pub tab_1: KeyBinding,
    pub tab_2: KeyBinding,
    pub tab_3: KeyBinding,
    pub tab_4: KeyBinding,
    pub tab_5: KeyBinding,
    pub tab_6: KeyBinding,
    pub tab_7: KeyBinding,
    pub tab_8: KeyBinding,
    pub tab_9: KeyBinding,
    pub next_tab: KeyBinding,
    pub prev_tab: KeyBinding,
    /// User bindings for plugin actions: action id -> key spec.
    #[serde(default)]
    pub plugin_bindings: BTreeMap<String, String>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self {
            palette: binding("ctrl+p"),
            help: binding("f1"),
            artifact: binding("ctrl+o"),
            quit: binding("ctrl+c"),
            cancel: binding("esc"),
            submit: binding("enter"),
            new_session: binding("ctrl+n"),
            toggle_sidebar: binding("ctrl+b"),
            expand_all: binding("alt+o"),
            style_cycle: binding("alt+s"),
            theme_picker: binding("alt+t"),
            effort_picker: binding("ctrl+t"),
            model_picker: binding("alt+m"),
            model_cycle: binding("f2"),
            agent_cycle: binding("shift+tab"),
            permission: binding("alt+p"),
            approve: binding("alt+a"),
            deny: binding("alt+d"),
            next_session: binding("alt+j"),
            prev_session: binding("alt+k"),
            search: binding("ctrl+f"),
            jump_current: binding("ctrl+end"),
            send_now: binding("ctrl+enter"),
            queue_toggle: binding("alt+q"),
            rewind_conversation: binding("alt+e"),
            undo_rewind: binding("alt+u"),
            copy_selection: binding("ctrl+shift+c"),
            paste_clipboard: binding("ctrl+v"),
            paste_plain: binding("ctrl+shift+v"),
            move_left: binding("left"),
            move_right: binding("right"),
            move_word_left: binding("ctrl+left"),
            move_word_right: binding("ctrl+right"),
            move_line_start: binding("home"),
            move_line_end: binding("end"),
            move_document_start: binding("ctrl+home"),
            move_document_end: binding("alt+end"),
            extend_char_left: binding("shift+left"),
            extend_char_right: binding("shift+right"),
            extend_word_left: binding("ctrl+shift+left"),
            extend_word_right: binding("ctrl+shift+right"),
            extend_line_start: binding("shift+home"),
            extend_line_end: binding("shift+end"),
            extend_document_start: binding("ctrl+shift+home"),
            extend_document_end: binding("alt+shift+end"),
            delete_back: binding("backspace"),
            delete_forward: binding("delete"),
            delete_word_back: binding("ctrl+w"),
            delete_word_forward: binding("alt+delete"),
            rename_session: binding("alt+r"),
            delete_session: binding("alt+x"),
            close_tab: binding("alt+w"),
            plugin_control: binding("alt+c"),
            tab_1: binding("alt+1"),
            tab_2: binding("alt+2"),
            tab_3: binding("alt+3"),
            tab_4: binding("alt+4"),
            tab_5: binding("alt+5"),
            tab_6: binding("alt+6"),
            tab_7: binding("alt+7"),
            tab_8: binding("alt+8"),
            tab_9: binding("alt+9"),
            next_tab: binding("ctrl+tab"),
            prev_tab: binding("ctrl+shift+tab"),
            plugin_bindings: BTreeMap::new(),
        }
    }
}

fn binding(text: &str) -> KeyBinding {
    KeyBinding::from(text.to_owned())
}

/// Normalize legacy plugin action ids to their canonical plugin namespace.
pub(crate) fn canonical_plugin_action_id(id: &str) -> String {
    for (legacy, canonical) in [
        ("ui-panels.", "replen-ui."),
        ("go-ui-panels.", "replen-ui."),
        ("goal.", "replen-goal."),
        ("todo.", "replen-todo."),
    ] {
        if let Some(rest) = id.strip_prefix(legacy) {
            return format!("{canonical}{rest}");
        }
    }
    id.to_owned()
}

impl Keymap {
    /// Whether any built-in binding matches this key (used to keep built-ins
    /// ahead of plugin defaults in the key dispatch order).
    #[must_use]
    pub fn builtin_matches(&self, code: KeyCode, modifiers: KeyModifiers) -> bool {
        [
            &self.palette,
            &self.help,
            &self.artifact,
            &self.quit,
            &self.cancel,
            &self.submit,
            &self.new_session,
            &self.toggle_sidebar,
            &self.expand_all,
            &self.style_cycle,
            &self.theme_picker,
            &self.effort_picker,
            &self.model_picker,
            &self.model_cycle,
            &self.agent_cycle,
            &self.permission,
            &self.approve,
            &self.deny,
            &self.next_session,
            &self.prev_session,
            &self.search,
            &self.jump_current,
            &self.send_now,
            &self.queue_toggle,
            &self.rewind_conversation,
            &self.undo_rewind,
            &self.copy_selection,
            &self.paste_clipboard,
            &self.paste_plain,
            &self.move_left,
            &self.move_right,
            &self.move_word_left,
            &self.move_word_right,
            &self.move_line_start,
            &self.move_line_end,
            &self.move_document_start,
            &self.move_document_end,
            &self.extend_char_left,
            &self.extend_char_right,
            &self.extend_word_left,
            &self.extend_word_right,
            &self.extend_line_start,
            &self.extend_line_end,
            &self.extend_document_start,
            &self.extend_document_end,
            &self.delete_back,
            &self.delete_forward,
            &self.delete_word_back,
            &self.delete_word_forward,
            &self.rename_session,
            &self.delete_session,
            &self.close_tab,
            &self.plugin_control,
            &self.tab_1,
            &self.tab_2,
            &self.tab_3,
            &self.tab_4,
            &self.tab_5,
            &self.tab_6,
            &self.tab_7,
            &self.tab_8,
            &self.tab_9,
            &self.next_tab,
            &self.prev_tab,
        ]
        .iter()
        .any(|binding| binding.matches(code, modifiers))
    }

    /// Load a JSON keymap from `path`, or the default bindings.
    /// # Errors
    /// Returns a message when the file is unreadable or invalid.
    pub fn load(path: Option<&Path>) -> Result<Self, String> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::Keymap;
    use crossterm::event::{KeyCode, KeyModifiers};

    #[test]
    fn default_keymap_matches_and_json_override_works() {
        let map = Keymap::default();
        assert!(
            map.palette
                .matches(KeyCode::Char('p'), KeyModifiers::CONTROL)
        );
        assert!(map.help.matches(KeyCode::F(1), KeyModifiers::NONE));
        assert!(
            map.artifact
                .matches(KeyCode::Char('o'), KeyModifiers::CONTROL)
        );
        assert!(map.submit.matches(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!map.quit.matches(KeyCode::Char('c'), KeyModifiers::NONE));
        assert!(
            map.search
                .matches(KeyCode::Char('f'), KeyModifiers::CONTROL)
        );
        assert!(map.approve.matches(KeyCode::Char('a'), KeyModifiers::ALT));
        assert!(
            map.effort_picker
                .matches(KeyCode::Char('t'), KeyModifiers::CONTROL)
        );
        assert!(
            map.agent_cycle
                .matches(KeyCode::BackTab, KeyModifiers::SHIFT)
        );
        assert!(!map.next_tab.matches(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert!(map.model_cycle.matches(KeyCode::F(2), KeyModifiers::NONE));
        let path = std::path::PathBuf::from("/tmp/opencode")
            .join(format!("replen-keymap-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"palette":"ctrl+k","help":"f2","artifact":"ctrl+o","quit":"ctrl+q","cancel":"esc","submit":"enter","new_session":"ctrl+n","toggle_sidebar":"ctrl+b","style_cycle":"ctrl+t"}"#).unwrap_or_else(|_| panic!("unexpected Err"));
        let custom = Keymap::load(Some(&path)).unwrap_or_else(|_| panic!("custom keymap"));
        assert!(
            custom
                .palette
                .matches(KeyCode::Char('k'), KeyModifiers::CONTROL)
        );
        assert!(custom.help.matches(KeyCode::F(2), KeyModifiers::NONE));
        assert_eq!(custom.search, map.search, "missing fields default");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn semantic_conversation_actions_have_remappable_defaults() {
        let map = Keymap::default();
        assert!(map.send_now.matches(KeyCode::Enter, KeyModifiers::CONTROL));
        assert!(
            map.queue_toggle
                .matches(KeyCode::Char('q'), KeyModifiers::ALT)
        );
        assert!(
            map.rewind_conversation
                .matches(KeyCode::Char('e'), KeyModifiers::ALT)
        );
        assert!(
            map.undo_rewind
                .matches(KeyCode::Char('u'), KeyModifiers::ALT)
        );
        let custom: Keymap =
            serde_json::from_str(r#"{"send_now":"ctrl+s"}"#).unwrap_or_else(|_| panic!("keymap"));
        assert!(
            custom
                .send_now
                .matches(KeyCode::Char('s'), KeyModifiers::CONTROL)
        );
        assert!(
            !custom
                .send_now
                .matches(KeyCode::Enter, KeyModifiers::CONTROL)
        );
        assert!(
            custom
                .queue_toggle
                .matches(KeyCode::Char('q'), KeyModifiers::ALT)
        );
    }
}
