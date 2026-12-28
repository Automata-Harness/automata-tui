// Recovered TUI client code predates strict clippy adoption; covered by TUI gate tests.
#![allow(
    clippy::assert_is_empty,
    clippy::assigning_clones,
    clippy::bool_assert_comparison,
    clippy::bool_to_int_with_if,
    clippy::branches_sharing_code,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::collapsible_if,
    clippy::collapsible_match,
    dead_code,
    clippy::derivable_impls,
    clippy::doc_link_with_quotes,
    clippy::doc_markdown,
    clippy::double_must_use,
    clippy::empty_line_after_doc_comments,
    clippy::expect_used,
    clippy::field_reassign_with_default,
    clippy::format_collect,
    clippy::format_push_string,
    clippy::future_not_send,
    clippy::if_not_else,
    clippy::if_same_then_else,
    clippy::items_after_statements,
    clippy::manual_assert_eq,
    clippy::manual_checked_ops,
    clippy::manual_clamp,
    clippy::manual_div_ceil,
    clippy::manual_is_multiple_of,
    clippy::manual_is_variant_and,
    clippy::map_unwrap_or,
    clippy::match_like_matches_macro,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::needless_borrow,
    clippy::needless_continue,
    clippy::needless_pass_by_ref_mut,
    clippy::needless_pass_by_value,
    clippy::nonminimal_bool,
    clippy::option_if_let_else,
    clippy::or_fun_call,
    clippy::redundant_clone,
    clippy::semicolon_if_nothing_returned,
    clippy::significant_drop_in_scrutinee,
    clippy::significant_drop_tightening,
    clippy::single_char_pattern,
    clippy::single_match_else,
    clippy::struct_excessive_bools,
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unnested_or_patterns,
    clippy::unnecessary_join,
    clippy::unreadable_literal,
    clippy::unused_async,
    clippy::unused_async_trait_impl,
    clippy::unwrap_used,
    clippy::useless_format,
    clippy::useless_let_if_seq
)]

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use automata_tui::custom::UiCatalogs;
use automata_tui::interactive::run_interactive;
use automata_tui::preferences::{Preferences, path_in_config_root};
use automata_tui::{Keymap, ViewState, render_snapshot_view, style_theme};
use automata_ui::server::{BackendOptions, ensure_backend};
use crossterm::terminal;
use serde_json::{Value, json};

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut backend: Option<String> = None;
    let mut width: Option<usize> = None;
    let mut height: Option<usize> = None;
    let mut once = false;
    let mut colour = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let mut force_color = false;
    let mut color_profile: Option<String> = None;
    let mut print_skin: Option<String> = None;
    let mut bridge = false;
    let mut keymap_path: Option<PathBuf> = None;
    let mut theme: Option<String> = None;
    let mut style = String::from("pulse");
    let mut style_explicit = false;
    let mut workspace: Option<PathBuf> = None;
    let mut port: Option<u16> = None;
    let mut state_dir: Option<PathBuf> = None;
    let mut no_start = false;
    let mut style_file: Option<PathBuf> = None;
    let mut repl_style: Option<automata_tui::style::ReplStyle> = None;
    let mut theme_file: Option<PathBuf> = None;
    let mut initial_view: Option<String> = None;
    let mut instance: Option<String> = None;
    let mut trace_open = false;
    let mut inspect_symbols = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--backend" => {
                index += 1;
                backend = args.get(index).cloned();
            }
            "--width" => {
                index += 1;
                width = args.get(index).and_then(|v| v.parse().ok());
            }
            "--height" => {
                index += 1;
                height = args.get(index).and_then(|v| v.parse().ok());
            }
            "--once" => once = true,
            "--color" => {
                colour = true;
                force_color = true;
            }
            "--color-profile" => {
                index += 1;
                color_profile = args.get(index).cloned();
            }
            "--view" => {
                index += 1;
                let Some(name) = args.get(index).cloned() else {
                    eprintln!("automata-tui: --view needs a view name");
                    return std::process::ExitCode::from(2);
                };
                initial_view = Some(name);
            }
            "--trace" => trace_open = true,
            "--inspect-symbols" => inspect_symbols = true,
            "--print-skin" => {
                index += 1;
                print_skin = args.get(index).cloned();
            }
            "--bridge" => bridge = true,
            "--keymap" => {
                index += 1;
                keymap_path = args.get(index).map(PathBuf::from);
            }
            "--style" => {
                index += 1;
                style = args
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| String::from("pulse"));
                style_explicit = true;
            }
            "--theme" => {
                index += 1;
                theme = args.get(index).cloned();
            }
            "--style-file" => {
                index += 1;
                style_file = args.get(index).map(PathBuf::from);
            }
            "--repl-style" => {
                index += 1;
                let Some(name) = args.get(index).map(String::as_str) else {
                    eprintln!("automata-tui: --repl-style needs notebook, ledger or instrument");
                    return std::process::ExitCode::from(2);
                };
                let Some(parsed) = automata_tui::style::ReplStyle::parse(name) else {
                    eprintln!("automata-tui: unknown repl style {name}");
                    return std::process::ExitCode::from(2);
                };
                repl_style = Some(parsed);
            }
            "--theme-file" => {
                index += 1;
                theme_file = args.get(index).map(PathBuf::from);
            }
            "--instance" => {
                index += 1;
                instance = args.get(index).cloned();
            }
            "--workspace" => {
                index += 1;
                workspace = args.get(index).map(PathBuf::from);
            }
            "--port" => {
                index += 1;
                port = args.get(index).and_then(|value| value.parse().ok());
            }
            "--state-dir" => {
                index += 1;
                state_dir = args.get(index).map(PathBuf::from);
            }
            "--no-start" => no_start = true,
            "--help" | "-h" => {
                println!(
                    "usage: automata-tui [--backend URL] [--workspace DIR] [--port N] [--state-dir DIR] [--instance NAME] [--no-start]\n       [--style NAME --style-file FILE --repl-style notebook|ledger|instrument]\n       [--theme NAME --theme-file FILE --keymap FILE]\n       [--width N --height N --once --color]\n       [--view conversation|terminals|system|symbols|subagents|plugins|mcp|todolist|<plugin-tab>] [--trace]"
                );
                return std::process::ExitCode::SUCCESS;
            }
            other => {
                eprintln!("automata-tui: unknown argument `{other}`");
                return std::process::ExitCode::from(2);
            }
        }
        index += 1;
    }
    if bridge {
        return match automata_tui::bridge::run() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("automata-tui bridge: {error}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    let style_file =
        style_file.or_else(|| std::env::var_os("AUTOMATA_TUI_STYLE_FILE").map(PathBuf::from));
    let theme_file =
        theme_file.or_else(|| std::env::var_os("AUTOMATA_TUI_THEME_FILE").map(PathBuf::from));
    let mut catalogs = match UiCatalogs::load_files(style_file.as_deref(), theme_file.as_deref()) {
        Ok(catalogs) => catalogs,
        Err(error) => {
            eprintln!("automata-tui: {error}");
            return std::process::ExitCode::from(2);
        }
    };
    // User skin discovery: XDG config dir, then the workspace's .automata/skins.
    let config_root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    let workspace_root = workspace
        .clone()
        .or_else(|| std::env::var_os("AUTOMATA_WORKSPACE").map(PathBuf::from))
        .or_else(|| std::env::current_dir().ok());
    let mut skin_dirs = Vec::new();
    if let Some(root) = config_root.as_ref() {
        skin_dirs.push(root.join("automata").join("skins"));
    }
    if let Some(root) = workspace_root.as_ref() {
        skin_dirs.push(root.join(".automata").join("skins"));
    }
    catalogs.set_sources(style_file.clone(), theme_file.clone(), skin_dirs.clone());
    let preferences_path = config_root.as_ref().map(|root| path_in_config_root(root));
    let mut preferences = Preferences::default();
    let mut preferences_warning = None;
    if let Some(path) = preferences_path.as_deref() {
        match Preferences::load(path) {
            Ok(Some(loaded)) => preferences = loaded,
            Ok(None) => {}
            Err(error) => {
                let warning = format!("preferences: {error}; using defaults");
                eprintln!("automata-tui: {warning}");
                preferences_warning = Some(warning);
            }
        }
    }
    catalogs.set_preferences_path(preferences_path);
    for dir in &skin_dirs {
        if let Err(error) = catalogs.load_skin_dir(dir) {
            eprintln!("automata-tui: {error}");
            return std::process::ExitCode::from(2);
        }
    }
    if let Some(name) = print_skin.as_deref() {
        match catalogs.export_skin(name) {
            Ok(text) => {
                print!("{text}");
                return std::process::ExitCode::SUCCESS;
            }
            Err(error) => {
                eprintln!("automata-tui: {error}");
                return std::process::ExitCode::from(2);
            }
        }
    }
    let theme_explicit = theme.is_some();
    if style_explicit && catalogs.styles.get(&style).is_none() {
        eprintln!("automata-tui: unknown style `{style}`");
        return std::process::ExitCode::from(2);
    }
    if let Some(explicit) = theme.as_deref()
        && catalogs.themes.get(explicit).is_err()
    {
        eprintln!("automata-tui: unknown theme `{explicit}`");
        return std::process::ExitCode::from(2);
    }
    let options = BackendOptions {
        backend,
        port,
        workspace,
        state_dir,
        no_start,
        daemon_binary: None,
    };
    let client = match ensure_backend(&options) {
        Ok(client) => {
            let focus = automata_ui::server::resolved_workspace(&options);
            client
                .with_surface("tui")
                .with_focus_workspace(&focus.display().to_string())
        }
        Err(error) => {
            eprintln!("automata-tui: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    // Daemon supervisor: like OpenCode's managed background service, a lost
    // or stopped daemon is restarted automatically with backoff while the TUI
    // stays attached to the same loopback endpoint. After a crash loop the TUI
    // surfaces Retry/Log/Quit and the supervisor waits for health or a manual R.
    let daemon_status: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let daemon_restart_options = options.clone();
    let daemon_restart: automata_tui::interactive::DaemonRestart =
        Arc::new(move || ensure_backend(&daemon_restart_options).map(|_| ()));
    let daemon_log = options
        .state_dir
        .clone()
        .unwrap_or_else(automata_ui::server::state_dir)
        .join("daemon.log");
    {
        let supervisor_client = client.clone();
        let supervisor_options = options.clone();
        let supervisor_status = Arc::clone(&daemon_status);
        let _ = std::thread::Builder::new()
            .name(String::from("automata-tui-daemon-supervisor"))
            .spawn(move || {
                let mut backoff = std::time::Duration::from_millis(250);
                let mut halted = false;
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(1000));
                    if supervisor_client.health().is_ok() {
                        if let Ok(mut slot) = supervisor_status.lock() {
                            *slot = None;
                        }
                        backoff = std::time::Duration::from_millis(250);
                        halted = false;
                        continue;
                    }
                    if halted {
                        continue;
                    }
                    if let Ok(mut slot) = supervisor_status.lock() {
                        *slot = Some(String::from("Daemon disconnected; restarting..."));
                    }
                    let mut recovered = false;
                    for attempt in 1..=5_u32 {
                        if ensure_backend(&supervisor_options).is_ok() {
                            recovered = true;
                            break;
                        }
                        if let Ok(mut slot) = supervisor_status.lock() {
                            *slot = Some(format!(
                                "Daemon disconnected; restarting (attempt {attempt}/5)..."
                            ));
                        }
                        std::thread::sleep(backoff);
                        backoff = (backoff * 2).min(std::time::Duration::from_secs(30));
                    }
                    if recovered {
                        backoff = std::time::Duration::from_millis(250);
                    } else {
                        halted = true;
                        if let Ok(mut slot) = supervisor_status.lock() {
                            *slot = Some(String::from(
                                "Daemon restart failed; press R to retry, L for log, Q to quit",
                            ));
                        }
                    }
                }
            });
    }
    if let Some(focus) = client.focus_workspace()
        && client
            .health()
            .ok()
            .and_then(|health| health.get("daemon").cloned())
            .and_then(|daemon| daemon.get("multi_workspace").and_then(Value::as_bool))
            == Some(true)
    {
        let _ = client.action(&json!({
            "type": "workspace_ensure",
            "workspace": focus,
        }));
    }
    let snapshot = match client.state_tui() {
        Ok(snapshot) => snapshot,
        Err(error) => {
            eprintln!("automata-tui: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    if let Some(control) = snapshot.get("plugin_control") {
        let _ = catalogs.apply_plugin_control(control);
    }
    let ignore_plugin_default = automata_tui::fault::active("ignore-plugin-default");
    let (resolved_style, resolved_theme, saved_style_applied, saved_theme_applied, warnings) =
        resolve_appearance(
            &style,
            style_explicit,
            theme.as_deref(),
            &catalogs,
            &preferences,
            ignore_plugin_default,
        );
    style = resolved_style;
    for warning in warnings {
        eprintln!("automata-tui: {warning}");
    }
    if catalogs.styles.get(&style).is_none() {
        eprintln!("automata-tui: unknown style `{style}`");
        return std::process::ExitCode::from(2);
    }
    if catalogs.themes.get(&resolved_theme).is_err() {
        eprintln!("automata-tui: unknown theme `{resolved_theme}`");
        return std::process::ExitCode::from(2);
    }
    let profile = if let Some(name) = color_profile.as_deref() {
        match automata_ui::ColourProfile::parse(name) {
            Some(profile) => profile,
            None => {
                eprintln!("automata-tui: unknown color profile `{name}`");
                return std::process::ExitCode::from(2);
            }
        }
    } else if std::env::var_os("NO_COLOR").is_some() {
        automata_ui::ColourProfile::Mono
    } else if force_color {
        automata_ui::ColourProfile::Truecolor
    } else if colour {
        automata_ui::ColourProfile::detect()
    } else {
        automata_ui::ColourProfile::Mono
    };
    if once {
        let width = width.unwrap_or(120);
        let height = height.unwrap_or(36);
        let mut view = ViewState::default();
        if let Some(name) = initial_view.as_deref() {
            match automata_tui::tabs::resolve_tab_target(&snapshot, name) {
                Some(automata_tui::tabs::TabTarget::Core(tab)) => view.tab = tab,
                Some(automata_tui::tabs::TabTarget::Plugin(id)) => view.switch_plugin_tab(&id),
                None => {
                    eprintln!("automata-tui: unknown view `{name}`");
                    return std::process::ExitCode::from(2);
                }
            }
        }
        view.subagent_trace = trace_open;
        if inspect_symbols {
            if let Some(symbols) = snapshot.get("symbols").and_then(Value::as_array) {
                for symbol in symbols {
                    let terminal = symbol
                        .get("terminal_id")
                        .and_then(Value::as_str)
                        .unwrap_or("main");
                    let name = symbol.get("name").and_then(Value::as_str).unwrap_or("");
                    if !name.is_empty() {
                        view.expanded_symbols.insert(format!("{terminal}:{name}"));
                    }
                }
            }
        }
        view.style_spec = catalogs.resolve_style(&style);
        view.repl_style_override = repl_style;
        view.theme_override = catalogs.themes.get(&resolved_theme).ok().cloned();
        view.plugin_hints = catalogs.plugin_hints.clone();
        view.plugin_label = catalogs.plugin_label.clone();
        view.control_styles = catalogs.control_styles.clone();
        view.control_themes = catalogs.control_themes.clone();
        view.session_tabs = catalogs.session_tabs.clone();
        view.region_overlay = catalogs.region_overlay.clone();
        view.transparent_background = preferences.transparent_background;
        view.copy_on_select = preferences.copy_on_select;
        view.currency = preferences.currency.clone();
        let buffer = render_snapshot_view(&snapshot, width, height, &style, &resolved_theme, &view);
        if profile != automata_ui::ColourProfile::Mono {
            let base_bg = if view.transparent_background {
                None
            } else {
                view.theme_override
                    .as_ref()
                    .map(|theme| automata_tui::buffer::Colour::hex(&theme.tokens.bg))
            };
            print!("{}", buffer.ansi_full_profile(profile, base_bg));
        } else {
            println!("{}", buffer.as_text());
        }
        return std::process::ExitCode::SUCCESS;
    }
    let stdout_is_tty = std::io::stdout().is_terminal();
    if !stdout_is_tty {
        eprintln!("automata-tui: interactive mode needs a terminal; pass --once for a frame");
        return std::process::ExitCode::from(2);
    }
    let keymap_path =
        keymap_path.or_else(|| std::env::var_os("AUTOMATA_TUI_KEYMAP").map(PathBuf::from));
    let keymap = match Keymap::load(keymap_path.as_deref()) {
        Ok(keymap) => keymap,
        Err(error) => {
            eprintln!("automata-tui: {error}");
            return std::process::ExitCode::from(2);
        }
    };
    let (mut cols, mut rows) = terminal::size().unwrap_or((120, 36));
    if let Err(error) = terminal::enable_raw_mode() {
        eprintln!("automata-tui: raw mode: {error}");
        return std::process::ExitCode::FAILURE;
    }
    if let Err(error) = crossterm::execute!(
        std::io::stdout(),
        terminal::EnterAlternateScreen,
        crossterm::event::EnableMouseCapture,
        crossterm::event::EnableBracketedPaste,
        crossterm::event::EnableFocusChange,
        crossterm::cursor::Hide
    ) {
        let _ = terminal::disable_raw_mode();
        eprintln!("automata-tui: terminal setup: {error}");
        return std::process::ExitCode::FAILURE;
    }
    let mut enhanced_keyboard = false;
    if terminal::supports_keyboard_enhancement().unwrap_or(false)
        && crossterm::execute!(
            std::io::stdout(),
            crossterm::event::PushKeyboardEnhancementFlags(
                crossterm::event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | crossterm::event::KeyboardEnhancementFlags::REPORT_EVENT_TYPES
            )
        )
        .is_ok()
    {
        enhanced_keyboard = true;
    }
    let mut active_style = style;
    let mut active_theme = resolved_theme;
    let apply_default_style = !style_explicit && !saved_style_applied;
    let apply_default_theme = !style_explicit && !theme_explicit && !saved_theme_applied;
    let instance = automata_tui::session_store::instance_key(instance.as_deref());
    let result = run_interactive(
        &client,
        &mut active_style,
        &mut cols,
        &mut rows,
        profile,
        &keymap,
        &mut active_theme,
        &mut catalogs,
        apply_default_style,
        apply_default_theme,
        preferences.transparent_background,
        preferences.copy_on_select,
        preferences.currency.clone(),
        preferences_warning,
        repl_style,
        &instance,
        Some(Arc::clone(&daemon_status)),
        Some(daemon_restart),
        Some(daemon_log),
    );
    cleanup_terminal(enhanced_keyboard);
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("automata-tui: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn is_retired_sidebar_style(name: &str) -> bool {
    matches!(
        name,
        "ayu-slate"
            | "loom"
            | "folio"
            | "signal"
            | "phosphor-lab"
            | "orchid-blueprint"
            | "nord-fjord"
            | "gruvbox-cabin"
            | "tokyo-signal"
            | "cobalt-ledger"
            | "rose-dusk"
            | "verdant-field"
            | "base16-tomorrow"
            | "atrium"
            | "foundry"
    )
}

fn resolve_appearance(
    initial_style: &str,
    style_explicit: bool,
    explicit_theme: Option<&str>,
    catalogs: &UiCatalogs,
    preferences: &Preferences,
    ignore_plugin_default: bool,
) -> (String, String, bool, bool, Vec<String>) {
    let mut warnings = Vec::new();
    let mut style = initial_style.to_owned();
    let mut saved_style_applied = false;
    if !style_explicit {
        if let Some(saved) = preferences.style.as_deref() {
            if catalogs.styles.get(saved).is_some() {
                style = saved.to_owned();
                saved_style_applied = true;
            } else if !is_retired_sidebar_style(saved) {
                warnings.push(format!(
                    "saved style `{saved}` is unavailable; falling back"
                ));
            }
        }
        if ignore_plugin_default && !saved_style_applied {
            // Fault-injection oracle: skipping the plugin default falls back
            // to an old built-in reading layout instead of Pulse.
            style = String::from("paper-editorial");
        } else if !saved_style_applied && let Some(default) = catalogs.default_style.clone() {
            style = default;
        }
    }
    let saved_style_retired = !style_explicit
        && preferences.style.as_deref().is_some_and(|saved| {
            catalogs.styles.get(saved).is_none() && is_retired_sidebar_style(saved)
        });
    let mut saved_theme_applied = false;
    let mut theme = if let Some(explicit) = explicit_theme {
        explicit.to_owned()
    } else if style_explicit {
        style_theme(&style).to_owned()
    } else {
        let mut chosen = None;
        if let Some(saved) = preferences.theme.as_deref() {
            if saved_style_retired {
                // A retired sidebar style's slot is replaced by Pulse's signal theme.
            } else if catalogs.themes.get(saved).is_ok() {
                chosen = Some(saved.to_owned());
                saved_theme_applied = true;
            } else {
                warnings.push(format!(
                    "saved theme `{saved}` is unavailable; falling back"
                ));
            }
        }
        chosen.unwrap_or_else(|| {
            if !ignore_plugin_default {
                catalogs
                    .default_theme
                    .clone()
                    .unwrap_or_else(|| style_theme(&style).to_owned())
            } else {
                style_theme(&style).to_owned()
            }
        })
    };
    if explicit_theme.is_none() && catalogs.themes.get(&theme).is_err() {
        if let Ok(fallback) = catalogs
            .themes
            .get("ayu-dark")
            .map(|_| String::from("ayu-dark"))
        {
            theme = fallback;
        }
    }
    (
        style,
        theme,
        saved_style_applied,
        saved_theme_applied,
        warnings,
    )
}

fn cleanup_terminal(enhanced_keyboard: bool) {
    if automata_tui::fault::active("no-cleanup") {
        return;
    }
    if enhanced_keyboard {
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::PopKeyboardEnhancementFlags
        );
    }
    let _ = std::io::Write::write_all(&mut std::io::stdout(), b"\x1b[?2026l");
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::cursor::Show,
        crossterm::event::DisableFocusChange,
        crossterm::event::DisableBracketedPaste,
        crossterm::event::DisableMouseCapture,
        terminal::LeaveAlternateScreen
    );
    let _ = terminal::disable_raw_mode();
    let _ = std::io::stdout().flush();
}

#[cfg(test)]
mod tests {
    use super::resolve_appearance;
    use automata_tui::custom::UiCatalogs;
    use automata_tui::preferences::Preferences;

    fn saved_preferences(theme: Option<&str>, style: Option<&str>) -> Preferences {
        Preferences {
            theme: theme.map(str::to_owned),
            style: style.map(str::to_owned),
            transparent_background: true,
            ..Preferences::default()
        }
    }

    #[test]
    fn saved_preferences_override_plugin_defaults() {
        let mut catalogs = UiCatalogs::bundled();
        let mut custom = automata_tui::style::StyleSpec::builtin("pulse").expect("pulse");
        custom.name = String::from("nocturne-custom");
        custom.label = String::from("Nocturne Custom");
        catalogs.styles.insert(custom).expect("custom style");
        let preferences = saved_preferences(Some("rose-pine"), Some("nocturne-custom"));
        let (style, theme, style_applied, theme_applied, warnings) =
            resolve_appearance("pulse", false, None, &catalogs, &preferences, false);
        assert_eq!(style, "nocturne-custom");
        assert_eq!(theme, "rose-pine");
        assert!(style_applied);
        assert!(theme_applied);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    }

    #[test]
    fn explicit_cli_flags_win_over_saved_preferences() {
        let catalogs = UiCatalogs::bundled();
        let preferences = saved_preferences(Some("rose-pine"), Some("nocturne"));
        let (style, theme, style_applied, theme_applied, warnings) = resolve_appearance(
            "pulse",
            true,
            Some("paper-editorial"),
            &catalogs,
            &preferences,
            false,
        );
        assert_eq!(style, "pulse");
        assert_eq!(theme, "paper-editorial");
        assert!(!style_applied);
        assert!(!theme_applied);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

        let (style, theme, _, _, _) =
            resolve_appearance("pulse", true, None, &catalogs, &preferences, false);
        assert_eq!(style, "pulse");
        assert_eq!(theme, "signal");
    }

    #[test]
    fn unavailable_saved_names_fall_back_with_warnings() {
        let catalogs = UiCatalogs::bundled();
        let preferences = saved_preferences(Some("missing-theme"), Some("missing-style"));
        let (style, theme, style_applied, theme_applied, warnings) =
            resolve_appearance("pulse", false, None, &catalogs, &preferences, false);
        assert_eq!(style, "pulse");
        assert_eq!(theme, "signal");
        assert!(!style_applied);
        assert!(!theme_applied);
        assert_eq!(warnings.len(), 2, "warnings: {warnings:?}");
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("missing-style"))
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("missing-theme"))
        );
    }

    #[test]
    fn plugin_defaults_apply_when_no_preference_is_saved() {
        let catalogs = UiCatalogs::bundled();
        let preferences = Preferences::default();
        let (style, theme, style_applied, theme_applied, warnings) =
            resolve_appearance("pulse", false, None, &catalogs, &preferences, false);
        assert_eq!(style, "pulse");
        assert_eq!(theme, "signal");
        assert!(!style_applied);
        assert!(!theme_applied);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    }

    #[test]
    fn ignore_plugin_default_keeps_initial_style_and_derives_theme() {
        let catalogs = UiCatalogs::bundled();
        let preferences = Preferences::default();
        let (style, theme, _, _, warnings) =
            resolve_appearance("pulse", false, None, &catalogs, &preferences, true);
        assert_eq!(style, "paper-editorial");
        assert_eq!(theme, "paper-editorial");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    }

    #[test]
    fn enhanced_keyboard_sequences_push_and_pop_cleanly() {
        use crossterm::event::{
            KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
        };
        let mut pushed = Vec::new();
        crossterm::queue!(
            pushed,
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
            )
        )
        .expect("queue push");
        assert_eq!(String::from_utf8(pushed).expect("utf8"), "\x1b[>3u");
        let mut popped = Vec::new();
        crossterm::queue!(popped, PopKeyboardEnhancementFlags).expect("queue pop");
        assert_eq!(String::from_utf8(popped).expect("utf8"), "\x1b[<1u");
    }
}
