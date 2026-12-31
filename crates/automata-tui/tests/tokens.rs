// SPDX-License-Identifier: MIT OR Apache-2.0
use automata_tui::buffer::Colour;
use automata_tui::custom::UiCatalogs;
use automata_tui::paint::{
    self, ansi_style, badge_style, button_style, colour, focus_style, semantic_cell_style,
    status_tone_style,
};
use automata_ui::ThemeCatalog;
use automata_ui::tokens::{
    AnsiColour, ButtonVariant, SemanticCellKind, StatusTone, TOKEN_ROLE_NAMES, snapshot,
};

#[test]
fn tui_painter_matches_shared_tokens_for_default_and_alternate_themes() {
    let catalog = ThemeCatalog::bundled();
    for name in ["ayu-dark", "ayu-light", "tokyo-night"] {
        let theme = catalog
            .get(name)
            .unwrap_or_else(|_| panic!("bundled theme"));
        let snap = snapshot(theme);
        for role in TOKEN_ROLE_NAMES {
            let expected = Colour::hex(theme.tokens.role(role).unwrap_or_else(|| panic!("role")));
            assert_eq!(colour(theme, role), expected, "{name} role {role}");
            assert_eq!(
                snap.roles.get(role).map(String::as_str),
                theme.tokens.role(role),
                "{name} snapshot role {role}"
            );
        }
        for tone in StatusTone::ALL {
            let style = status_tone_style(theme, tone);
            let expected = &snap.statuses[tone.as_str()];
            assert_eq!(
                style.fg,
                Some(Colour::hex(&expected.colour)),
                "{name} status {}",
                tone.as_str()
            );
            assert!(style.is_bold());
            let badge = badge_style(theme, tone);
            assert_eq!(badge.fg, Some(Colour::hex(&expected.colour)));
            assert_eq!(
                badge.bg,
                Some(Colour::hex(
                    theme
                        .tokens
                        .role("surface-raised")
                        .unwrap_or_else(|| panic!("raised"))
                ))
            );
        }
        for ansi in AnsiColour::ALL {
            let style = ansi_style(theme, ansi);
            let expected = &snap.ansi[ansi.as_str()];
            assert_eq!(style.fg, Some(Colour::hex(&expected.colour)));
            assert_eq!(style.is_bold(), expected.bold);
        }
        for kind in SemanticCellKind::ALL {
            let style = semantic_cell_style(theme, kind);
            let expected = &snap.cells[kind.as_str()];
            assert_eq!(style.fg, Some(Colour::hex(&expected.text_colour)));
            assert_eq!(style.bg, Some(Colour::hex(&expected.background_colour)));
        }
        for variant in ButtonVariant::ALL {
            let style = button_style(theme, variant);
            let expected = &snap.buttons[variant.as_str()];
            assert_eq!(style.fg, Some(Colour::hex(&expected.fg_colour)));
            assert_eq!(style.bg, Some(Colour::hex(&expected.bg_colour)));
        }
        let focus = focus_style(theme);
        assert_eq!(focus.fg, Some(Colour::hex(&snap.focus.colour)));
        assert!(focus.is_bold());
        assert_eq!(snap.focus.width_px, 2);
    }
}

#[test]
fn tui_bundled_catalog_preserves_shared_theme_roles() {
    let base = ThemeCatalog::bundled();
    let catalogs = UiCatalogs::bundled();
    for name in ["ayu-dark", "ayu-light", "ayu-slate", "paper-editorial"] {
        let expected = base.get(name).unwrap_or_else(|_| panic!("base theme"));
        let actual = catalogs
            .themes
            .get(name)
            .unwrap_or_else(|_| panic!("tui theme"));
        assert_eq!(actual.tokens, expected.tokens, "{name} token parity");
        assert_eq!(
            snapshot(actual).roles,
            snapshot(expected).roles,
            "{name} snapshot parity"
        );
    }
}

#[test]
fn tui_primitive_golden_frame_is_deterministic_and_uses_shared_styles() {
    let catalog = ThemeCatalog::bundled();
    let theme = catalog
        .get("ayu-dark")
        .unwrap_or_else(|_| panic!("ayu-dark"));
    let mut buffer = automata_tui::CellBuffer::new(96, 8);
    let mut x = 0;
    for tone in StatusTone::ALL {
        let label = format!("{} {}", tone.glyph(), tone.label());
        x += paint::write(
            &mut buffer,
            x,
            0,
            &label,
            96 - x,
            status_tone_style(theme, tone),
        ) + 1;
    }
    let mut x = 0;
    for ansi in AnsiColour::ALL {
        let label = format!("{}", ansi.code());
        x += paint::write(&mut buffer, x, 1, &label, 96 - x, ansi_style(theme, ansi)) + 1;
    }
    let mut x = 0;
    for kind in SemanticCellKind::ALL {
        let label = format!("[{}]", kind.prefix());
        x += paint::write(
            &mut buffer,
            x,
            2,
            &label,
            96 - x,
            semantic_cell_style(theme, kind),
        ) + 1;
    }
    let mut x = 0;
    for variant in ButtonVariant::ALL {
        let label = format!("({})", variant.as_str());
        x += paint::write(
            &mut buffer,
            x,
            3,
            &label,
            96 - x,
            button_style(theme, variant),
        ) + 1;
    }
    let _ = paint::write(&mut buffer, 0, 4, "focus:[input]", 96, focus_style(theme));
    let mut x = 0;
    for tone in StatusTone::ALL {
        let label = format!("<{}>", tone.as_str());
        x += paint::write(&mut buffer, x, 5, &label, 96 - x, badge_style(theme, tone)) + 1;
    }
    let text = buffer.as_text();
    for needle in [
        "> Running",
        "x Error",
        "[] Observer",
        "[diff]",
        "[table]",
        "(primary)",
        "focus:[input]",
        "<unread>",
    ] {
        assert!(text.contains(needle), "missing {needle} in:\n{text}");
    }
    let repeat = {
        let mut other = automata_tui::CellBuffer::new(96, 8);
        let mut x = 0;
        for tone in StatusTone::ALL {
            let label = format!("{} {}", tone.glyph(), tone.label());
            x += paint::write(
                &mut other,
                x,
                0,
                &label,
                96 - x,
                status_tone_style(theme, tone),
            ) + 1;
        }
        other.as_text()
    };
    assert_eq!(buffer.row_text(0), repeat.lines().next().unwrap_or(""));
    if let Ok(dir) = std::env::var("AUTOMATA_SNAPSHOT_DIR") {
        std::fs::create_dir_all(&dir).ok();
        std::fs::write(format!("{dir}/tui-primitives.txt"), &text).ok();
        std::fs::write(format!("{dir}/tui-primitives.ansi"), buffer.ansi_full()).ok();
    }
}
