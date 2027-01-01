//! Scene snapshot to cell-grid rendering.

use std::fmt::Write as _;

use replen_ui::document::{ResolvedNode, UiSurface};
use replen_ui::{Theme, ThemeCatalog};
use serde_json::Value;

use crate::buffer::{CellBuffer, Colour, Style};
use crate::custom::{HOVER_CARD_FIELDS, SessionTabOrder, SessionTabSelection, SessionTabsSpec};
use crate::highlighter::Language;
use crate::keymap::{KeyBinding, Keymap, canonical_plugin_action_id};
use crate::options::{CellDefault, CursorClamp, TabNumbering, Transparency};
use crate::paint::{
    Rect, clip, clip_ellipsis, fg, fill, highlighted_code_lines_for, highlighted_diff_lines,
    highlighted_fence_lines, rule, solid, thousands, widget_surface, width as text_width, wrap,
    write, write_ellipsis, write_right, write_spans, write_strip,
};
use crate::style::{
    BubbleStyle, CodeStyle, ComposerStyle, DividerStyle, FooterStyle, Glyphs, HeaderStyle,
    Navigation, SidebarStyle, StyleSpec, TabStyle,
};
use crate::tabs::Tab;
use crate::views::{
    cell_default_expanded, cell_key, cell_summary, live_output_tail, render_tab_view, run_key,
    tab_footer_hint,
};

const BUILTIN_PRESET_STYLES: [(&str, &str); 1] = [("pulse", "Pulse")];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabActive {
    Active,
    Inactive,
}

impl TabActive {
    const fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }
}

impl From<bool> for TabActive {
    fn from(active: bool) -> Self {
        if active { Self::Active } else { Self::Inactive }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabHovered {
    Hovered,
    Idle,
}

impl TabHovered {
    const fn is_hovered(self) -> bool {
        matches!(self, Self::Hovered)
    }
}

impl From<bool> for TabHovered {
    fn from(hovered: bool) -> Self {
        if hovered { Self::Hovered } else { Self::Idle }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShowWorkspace {
    Shown,
    Hidden,
}

impl ShowWorkspace {
    const fn is_shown(self) -> bool {
        matches!(self, Self::Shown)
    }
}

impl From<bool> for ShowWorkspace {
    fn from(shown: bool) -> Self {
        if shown { Self::Shown } else { Self::Hidden }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShowContext {
    Shown,
    Hidden,
}

impl ShowContext {
    const fn is_shown(self) -> bool {
        matches!(self, Self::Shown)
    }
}

impl From<bool> for ShowContext {
    fn from(shown: bool) -> Self {
        if shown { Self::Shown } else { Self::Hidden }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogStyle {
    Log,
    Plain,
}

impl LogStyle {
    const fn is_log(self) -> bool {
        matches!(self, Self::Log)
    }
}

impl From<bool> for LogStyle {
    fn from(log: bool) -> Self {
        if log { Self::Log } else { Self::Plain }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarCollapsed {
    Collapsed,
    Expanded,
}

impl SidebarCollapsed {
    const fn is_collapsed(self) -> bool {
        matches!(self, Self::Collapsed)
    }
}

impl From<bool> for SidebarCollapsed {
    fn from(collapsed: bool) -> Self {
        if collapsed {
            Self::Collapsed
        } else {
            Self::Expanded
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PluginPanels {
    Rendered,
    Absent,
}

impl PluginPanels {
    const fn is_rendered(self) -> bool {
        matches!(self, Self::Rendered)
    }
}

impl From<bool> for PluginPanels {
    fn from(rendered: bool) -> Self {
        if rendered {
            Self::Rendered
        } else {
            Self::Absent
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StripMarkers {
    Strip,
    Keep,
}

impl StripMarkers {
    const fn strips(self) -> bool {
        matches!(self, Self::Strip)
    }
}

impl From<bool> for StripMarkers {
    fn from(strip: bool) -> Self {
        if strip { Self::Strip } else { Self::Keep }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableAlign {
    Right,
    Left,
}

impl TableAlign {
    const fn is_right(self) -> bool {
        matches!(self, Self::Right)
    }
}

impl From<bool> for TableAlign {
    fn from(right: bool) -> Self {
        if right { Self::Right } else { Self::Left }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TreeLast {
    Last,
    NotLast,
}

impl TreeLast {
    const fn is_last(self) -> bool {
        matches!(self, Self::Last)
    }
}

impl From<bool> for TreeLast {
    fn from(last: bool) -> Self {
        if last { Self::Last } else { Self::NotLast }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Selected {
    Selected,
    Unselected,
}

impl Selected {
    pub(crate) const fn is_selected(self) -> bool {
        matches!(self, Self::Selected)
    }
}

impl From<bool> for Selected {
    fn from(selected: bool) -> Self {
        if selected {
            Self::Selected
        } else {
            Self::Unselected
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PixelProtocol {
    Pixel,
    Text,
}

impl PixelProtocol {
    const fn is_pixel(self) -> bool {
        matches!(self, Self::Pixel)
    }
}

impl From<bool> for PixelProtocol {
    fn from(pixel: bool) -> Self {
        if pixel { Self::Pixel } else { Self::Text }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuestionPending {
    Pending,
    Settled,
}

impl QuestionPending {
    const fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }
}

impl From<bool> for QuestionPending {
    fn from(pending: bool) -> Self {
        if pending {
            Self::Pending
        } else {
            Self::Settled
        }
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn colour(value: &str) -> Colour {
    Colour::hex(value)
}

fn style_for_theme(theme: &Theme, role: &str) -> Style {
    let colour_value = theme.tokens.role(role).unwrap_or(&theme.tokens.text);
    Style::default().fg(colour(colour_value))
}

/// Format context usage without inventing a number before measurement.
#[must_use]
pub fn context_percent_label(context: &Value) -> String {
    if let Some(percent) = context.get("percent").and_then(numeric_value) {
        return format!("{}%", percent.min(100));
    }
    if let (Some(used), Some(window)) = (
        context.get("used").and_then(numeric_value),
        context.get("window").and_then(numeric_value),
    ) && window > 0
    {
        let percent =
            ((u128::from(used) * 100 + u128::from(window) / 2) / u128::from(window)).min(100);
        return format!("{percent}%");
    }
    String::from("?")
}

const fn context_meter_role(percent: Option<u64>) -> &'static str {
    match percent {
        Some(percent) if percent >= 90 => "danger",
        Some(percent) if percent >= 70 => "warning",
        Some(_) => "accent",
        None => "faint",
    }
}

fn draw_context_meter(
    buffer: &mut CellBuffer,
    x: usize,
    y: usize,
    width: usize,
    theme: &Theme,
    snapshot: &Value,
    context: &Value,
) {
    if width == 0 {
        return;
    }
    let segments = width.div_ceil(2).max(1);
    let percent = context_percent_value(snapshot, context, None);
    let filled = match percent {
        Some(percent) if percent > 0 => {
            let scaled = (percent.min(100) as usize * segments + 50) / 100;
            scaled.clamp(1, segments)
        }
        _ => 0,
    };
    let filled_style = fg(theme, context_meter_role(percent));
    let empty_style = fg(theme, "border");
    for index in 0..segments {
        let col = x + index * 2;
        if col >= x + width || col >= buffer.width() {
            break;
        }
        if index < filled {
            buffer.set(col, y, '▰', filled_style);
        } else {
            buffer.set(col, y, '▱', empty_style);
        }
    }
}

fn compact_scaled(count: u64, unit: u64, suffix: char) -> String {
    let divisor = unit / 10;
    let tenths = count.saturating_add(divisor / 2) / divisor;
    format!("{}.{}{suffix}", tenths / 10, tenths % 10)
}

pub(crate) fn compact_tokens(count: u64) -> String {
    if count >= 1_000_000 {
        compact_scaled(count, 1_000_000, 'M')
    } else if count >= 1_000 {
        compact_scaled(count, 1_000, 'k')
    } else {
        count.to_string()
    }
}

fn format_money_micros_in(micros: u64, currency: &str) -> String {
    let dollars = micros / 1_000_000;
    let frac = (micros % 1_000_000) / 100;
    let amount = format!("{dollars}.{frac:04}");
    match currency.trim().to_ascii_uppercase().as_str() {
        "" | "USD" | "US$" => format!("${amount}"),
        "EUR" => format!("\u{20ac}{amount}"),
        "GBP" => format!("\u{00a3}{amount}"),
        "JPY" | "CNY" => format!("\u{00a5}{amount}"),
        "INR" => format!("\u{20b9}{amount}"),
        code => format!("{amount} {code}"),
    }
}

/// Token and money summary from the daemon budget report.
///
/// Money is shown only when the ledger priced every settled turn; an unpriced
/// turn makes the total unknown, never zero.
#[must_use]
pub fn budget_summary(snapshot: &Value) -> String {
    budget_summary_in(snapshot, None)
}

fn budget_entry_summary(item: &Value, label: &str, currency: &str) -> Option<String> {
    let turns = item
        .get("totals")
        .and_then(|totals| totals.get("turns"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if turns == 0 {
        return None;
    }
    let money = item.get("money");
    let shown = money
        .and_then(|money| money.get("micros"))
        .and_then(Value::as_u64)
        .map_or_else(
            || format!("{turns} call(s), cost unknown"),
            |micros| {
                let currency = money
                    .and_then(|money| money.get("currency"))
                    .and_then(Value::as_str)
                    .unwrap_or(currency);
                format!(
                    "{turns} call(s) {}",
                    format_money_micros_in(micros, currency)
                )
            },
        );
    Some(format!("{label} {shown}"))
}

fn budget_hidden_parts(budget: &Value, currency: &str) -> Vec<String> {
    budget
        .get("hidden")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let kind = item.get("kind").and_then(Value::as_str)?;
                    budget_entry_summary(item, kind, currency)
                })
                .collect()
        })
}

fn budget_child_parts(budget: &Value, currency: &str) -> Vec<String> {
    budget
        .get("children")
        .and_then(Value::as_array)
        .map_or_default(|children| {
            children
                .iter()
                .filter_map(|child| {
                    let role = child.get("role").and_then(Value::as_str).unwrap_or("agent");
                    budget_entry_summary(child, role, currency)
                })
                .collect()
        })
}

fn budget_pricing_parts(budget: &Value) -> Vec<String> {
    budget
        .get("pricing")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            let mut sources: Vec<String> = items
                .iter()
                .filter_map(|item| item.get("source").and_then(Value::as_str))
                .map(str::to_owned)
                .collect();
            sources.sort_unstable();
            sources.dedup();
            sources
        })
}

fn append_budget_section(summary: &mut String, label: &str, parts: &[String]) {
    if !parts.is_empty() {
        let _ = write!(summary, " \u{00b7} {label}: {}", parts.join(", "));
    }
}

/// Budget summary with an optional user-selected display currency.
#[must_use]
pub fn budget_summary_in(snapshot: &Value, preferred_currency: Option<&str>) -> String {
    let Some(budget) = snapshot.get("budget") else {
        return String::new();
    };
    let totals = budget.get("totals").unwrap_or(&Value::Null);
    let input = totals.get("input").and_then(Value::as_u64).unwrap_or(0);
    let output = totals.get("output").and_then(Value::as_u64).unwrap_or(0);
    let weighted = totals.get("weighted").and_then(Value::as_u64).unwrap_or(0);
    let pending = budget
        .get("pending")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if input == 0 && output == 0 && weighted == 0 {
        return if pending {
            String::from("usage pending")
        } else {
            String::new()
        };
    }
    let money = budget.get("money");
    let currency = preferred_currency
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            money
                .and_then(|money| money.get("currency"))
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("USD");
    let money = money
        .and_then(|money| money.get("micros"))
        .and_then(Value::as_u64)
        .map_or_else(
            || String::from("cost unknown"),
            |micros| format_money_micros_in(micros, currency),
        );
    let mut summary = format!(
        "{money} \u{00b7} in {} out {} \u{00b7} {} weighted",
        compact_tokens(input),
        compact_tokens(output),
        compact_tokens(weighted)
    );
    append_budget_section(
        &mut summary,
        "hidden",
        &budget_hidden_parts(budget, currency),
    );
    append_budget_section(
        &mut summary,
        "children",
        &budget_child_parts(budget, currency),
    );
    append_budget_section(&mut summary, "pricing", &budget_pricing_parts(budget));
    summary
}

fn saturating_f64_to_u64(value: f64) -> u64 {
    const LIMIT: f64 = 18_446_744_073_709_551_616.0;
    if value.is_nan() || value <= 0.0 {
        return 0;
    }
    if !value.is_finite() || value >= LIMIT {
        return u64::MAX;
    }
    value.trunc().to_string().parse::<u64>().unwrap_or(0)
}

fn numeric_value(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| {
            value
                .as_i64()
                .and_then(|number| (number >= 0).then_some(number.cast_unsigned()))
        })
        .or_else(|| {
            value.as_f64().and_then(|number| {
                (number.is_finite() && (0.0..18_446_744_073_709_551_616.0).contains(&number))
                    .then_some(saturating_f64_to_u64(number))
            })
        })
        .or_else(|| {
            value
                .as_str()
                .and_then(|text| text.trim().replace([',', '_'], "").parse::<u64>().ok())
        })
}

fn first_positive(item: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|key| {
        item.get(*key)
            .and_then(numeric_value)
            .filter(|number| *number > 0)
    })
}

fn text_field<'a>(item: &'a Value, key: &str) -> Option<&'a str> {
    item.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn collect_provider_models<'a>(value: &'a Value, out: &mut Vec<&'a Value>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_provider_models(item, out);
            }
        }
        Value::Object(map) => {
            let has_children = map.contains_key("models") || map.contains_key("providers");
            let has_model_window = map.contains_key("context")
                || map.contains_key("context_window")
                || map.contains_key("max_context")
                || map.contains_key("context_length")
                || map.contains_key("context_size");
            let looks_like_model = has_model_window
                || (!has_children
                    && (map.contains_key("id")
                        || map.contains_key("model")
                        || map.contains_key("label")));
            if looks_like_model {
                out.push(value);
                return;
            }
            for child in map.values() {
                if child.is_object() || child.is_array() {
                    collect_provider_models(child, out);
                }
            }
        }
        _ => {}
    }
}

fn provider_models(snapshot: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    for key in [
        "models",
        "provider",
        "provider_info",
        "providers",
        "available_models",
    ] {
        if let Some(value) = snapshot.get(key) {
            collect_provider_models(value, &mut out);
        }
    }
    for key in ["session", "run"] {
        if let Some(models) = snapshot.get(key).and_then(|item| item.get("models")) {
            collect_provider_models(models, &mut out);
        }
    }
    out
}

fn model_context_window(model: &Value) -> Option<u64> {
    if let Some(window) = first_positive(
        model,
        &[
            "context",
            "context_window",
            "max_context",
            "context_length",
            "max_context_tokens",
            "context_size",
            "window",
            "limit",
        ],
    ) {
        return Some(window);
    }
    for nested in [
        "context",
        "capabilities",
        "limits",
        "provider_info",
        "metadata",
    ] {
        if let Some(value) = model.get(nested)
            && let Some(window) = first_positive(
                value,
                &[
                    "context",
                    "context_window",
                    "max_context",
                    "context_length",
                    "max_context_tokens",
                    "context_size",
                    "window",
                    "limit",
                ],
            )
        {
            return Some(window);
        }
    }
    None
}

fn model_name_matches(model: &Value, name: &str) -> bool {
    let needle = name.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return false;
    }
    let bare_name = |value: &str| value.rsplit(['/', ':']).next().unwrap_or(value).to_owned();
    let bare = bare_name(&needle);
    let matches = |value: &str| {
        let value = value.trim().to_ascii_lowercase();
        let value_bare = bare_name(&value);
        value == needle || value == bare || value_bare == needle || value_bare == bare
    };
    let candidates = [
        "id",
        "model",
        "name",
        "label",
        "title",
        "display_name",
        "model_id",
    ];
    if candidates
        .iter()
        .any(|key| text_field(model, key).is_some_and(matches))
    {
        return true;
    }
    if let Some(aliases) = model.get("aliases").and_then(Value::as_array) {
        return aliases.iter().filter_map(Value::as_str).any(matches);
    }
    false
}

fn model_hint<'a>(
    snapshot: &'a Value,
    context: &'a Value,
    explicit: Option<&'a str>,
) -> Option<&'a str> {
    explicit
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            context
                .get("model")
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
        })
        .or_else(|| text_field(snapshot, "model"))
        .or_else(|| {
            snapshot
                .get("session")
                .and_then(|item| text_field(item, "model"))
        })
        .or_else(|| {
            snapshot
                .get("run")
                .and_then(|item| text_field(item, "model"))
        })
        .or_else(|| {
            snapshot.get("provider").and_then(|item| {
                text_field(item, "model").or_else(|| text_field(item, "default_model"))
            })
        })
        .or_else(|| {
            snapshot.get("provider_info").and_then(|item| {
                text_field(item, "model").or_else(|| text_field(item, "default_model"))
            })
        })
}

/// Resolve a model's available context window from measured state or provider metadata.
#[must_use]
pub fn context_window_for(
    snapshot: &Value,
    context: &Value,
    explicit_model: Option<&str>,
) -> Option<u64> {
    if let Some(window) = first_positive(
        context,
        &[
            "window",
            "context_window",
            "max_context",
            "context_length",
            "context_size",
            "limit",
        ],
    ) {
        return Some(window);
    }
    let models = provider_models(snapshot);
    let hint = model_hint(snapshot, context, explicit_model);
    if let Some(name) = hint
        && let Some(window) = models
            .iter()
            .find(|model| model_name_matches(model, name))
            .and_then(|model| model_context_window(model))
    {
        return Some(window);
    }
    if let Some(window) = models
        .iter()
        .find(|model| model.get("current").and_then(Value::as_bool) == Some(true))
        .and_then(|model| model_context_window(model))
    {
        return Some(window);
    }
    if models.len() == 1
        && let Some(window) = models.first().and_then(|model| model_context_window(model))
    {
        return Some(window);
    }
    for key in ["provider", "provider_info"] {
        if let Some(provider) = snapshot.get(key)
            && let Some(window) = first_positive(
                provider,
                &[
                    "context",
                    "context_window",
                    "max_context",
                    "context_length",
                    "window",
                ],
            )
        {
            return Some(window);
        }
    }
    None
}

fn context_window(snapshot: &Value, context: &Value) -> Option<u64> {
    context_window_for(snapshot, context, None)
}

pub fn context_percent_value(
    snapshot: &Value,
    context: &Value,
    explicit_model: Option<&str>,
) -> Option<u64> {
    if let Some(percent) = context.get("percent").and_then(numeric_value) {
        return Some(percent.min(100));
    }
    let used = context_used(context)?;
    let window =
        context_window_for(snapshot, context, explicit_model).filter(|window| *window > 0)?;
    let percent = (u128::from(used) * 100 + u128::from(window) / 2) / u128::from(window);
    Some(percent.min(100) as u64)
}

fn context_used(context: &Value) -> Option<u64> {
    context
        .get("used")
        .and_then(numeric_value)
        .or_else(|| context.get("used_tokens").and_then(numeric_value))
        .or_else(|| context.get("tokens").and_then(numeric_value))
}

/// Format a context usage summary with optional model fallback.
#[must_use]
pub fn context_usage_summary(
    snapshot: &Value,
    context: &Value,
    explicit_model: Option<&str>,
) -> Option<String> {
    let used = context_used(context);
    let window = context_window_for(snapshot, context, explicit_model);
    let percent = context_percent_value(snapshot, context, explicit_model);
    if used.is_none() && window.is_none() && percent.is_none() {
        return None;
    }
    let percent_text = percent.map_or_else(|| String::from("?"), |value| format!("{value}%"));
    Some(match (used, window) {
        (Some(used), Some(window)) => format!(
            "{}/{} ({percent_text})",
            compact_tokens(used),
            compact_tokens(window)
        ),
        (None, Some(window)) => format!("?/{} ({percent_text})", compact_tokens(window)),
        (Some(used), None) => format!("{} ({percent_text})", compact_tokens(used)),
        (None, None) => percent_text,
    })
}

/// Short context usage, including the provider-reported window when known.
#[must_use]
pub fn context_usage_label(snapshot: &Value) -> String {
    let context = snapshot.get("context").unwrap_or(&Value::Null);
    context_usage_summary(snapshot, context, None).unwrap_or_else(|| String::from("?"))
}

/// Money label for the session budget, respecting the selected display currency.
#[must_use]
pub fn budget_money_label_in(snapshot: &Value, preferred_currency: Option<&str>) -> Option<String> {
    let budget = snapshot.get("budget")?;
    let pending = budget
        .get("pending")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let Some(money) = budget.get("money") else {
        return pending.then(|| String::from("usage pending"));
    };
    let Some(micros) = money.get("micros").and_then(Value::as_u64) else {
        return pending.then(|| String::from("usage pending"));
    };
    let currency = preferred_currency
        .filter(|value| !value.trim().is_empty())
        .or_else(|| money.get("currency").and_then(Value::as_str))
        .unwrap_or("USD");
    let mut label = format_money_micros_in(micros, currency);
    if pending {
        label.push_str(" pending");
    }
    Some(label)
}

fn currency_symbol(currency: &str) -> Option<&'static str> {
    match currency.trim().to_ascii_uppercase().as_str() {
        "USD" | "US$" | "$" => Some("$"),
        "EUR" | "€" => Some("€"),
        "GBP" | "£" => Some("£"),
        "JPY" | "CNY" | "¥" => Some("¥"),
        "INR" | "₹" => Some("₹"),
        _ => None,
    }
}

fn format_amount_in_currency(amount: &str, currency: &str) -> String {
    let amount = amount.trim();
    let unsigned = amount.trim_start_matches('-');
    let sign = if amount.starts_with('-') { "-" } else { "" };
    currency_symbol(currency).map_or_else(
        || format!("{amount} {}", currency.trim().to_ascii_uppercase()),
        |symbol| format!("{sign}{symbol}{unsigned}"),
    )
}

fn reformat_money_text(value: &str, preferred_currency: Option<&str>) -> String {
    let raw = value.trim();
    let Some(currency) = preferred_currency.filter(|code| !code.trim().is_empty()) else {
        return raw.to_owned();
    };
    for symbol in ["US$", "EUR", "USD", "$", "€", "£", "¥", "₹"] {
        if let Some(rest) = raw.strip_prefix(symbol)
            && rest
                .trim_start()
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_digit() || ch == '.' || ch == '-')
        {
            return format_amount_in_currency(rest.trim_start(), currency);
        }
    }
    if let Some((amount, code)) = raw.rsplit_once(' ')
        && code.len() == 3
        && code.chars().all(|ch| ch.is_ascii_alphabetic())
        && amount
            .trim()
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_digit() || ch == '-')
    {
        return format_amount_in_currency(amount, currency);
    }
    raw.to_owned()
}

/// Money spent by one subagent, respecting the selected display currency.
#[must_use]
pub fn subagent_cost_label(agent: &Value, preferred_currency: Option<&str>) -> String {
    if let Some(money) = agent.get("money").filter(|value| value.is_object())
        && let Some(micros) = money.get("micros").and_then(Value::as_u64)
    {
        let currency = preferred_currency
            .filter(|value| !value.trim().is_empty())
            .or_else(|| money.get("currency").and_then(Value::as_str))
            .unwrap_or("USD");
        return format_money_micros_in(micros, currency);
    }
    if let Some(cost) = agent.get("cost") {
        if let Some(text_value) = cost
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return reformat_money_text(text_value, preferred_currency);
        }
        if cost.is_object() {
            if let Some(micros) = cost.get("micros").and_then(Value::as_u64) {
                let currency = preferred_currency
                    .filter(|value| !value.trim().is_empty())
                    .or_else(|| cost.get("currency").and_then(Value::as_str))
                    .unwrap_or("USD");
                return format_money_micros_in(micros, currency);
            }
            if let Some(amount) = cost.get("amount").and_then(numeric_value) {
                let currency = preferred_currency
                    .filter(|value| !value.trim().is_empty())
                    .or_else(|| cost.get("currency").and_then(Value::as_str))
                    .unwrap_or("USD");
                let amount_text = format!(
                    "{}.{:02}",
                    amount / 1_000_000,
                    (amount % 1_000_000) / 10_000
                );
                return format_amount_in_currency(&amount_text, currency);
            }
        }
        if let Some(value) = cost.as_f64().filter(|value| *value > 0.0) {
            let micros = saturating_f64_to_u64((value * 1_000_000.0).round());
            return format_money_micros_in(micros, preferred_currency.unwrap_or("USD"));
        }
    }
    for key in ["cost_micros", "micros"] {
        if let Some(micros) = agent.get(key).and_then(numeric_value) {
            return format_money_micros_in(micros, preferred_currency.unwrap_or("USD"));
        }
    }
    if let Some(micros) = agent
        .get("budget")
        .and_then(|budget| budget.get("money"))
        .and_then(|money| money.get("micros"))
        .and_then(Value::as_u64)
    {
        let currency = preferred_currency
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                agent
                    .get("budget")
                    .and_then(|budget| budget.get("money"))
                    .and_then(|money| money.get("currency"))
                    .and_then(Value::as_str)
            })
            .unwrap_or("USD");
        return format_money_micros_in(micros, currency);
    }
    String::from("unknown")
}

fn context_tokens_label(snapshot: &Value, context: &Value) -> String {
    context.get("used").and_then(Value::as_u64).map_or_else(
        || String::from("not measured yet"),
        |used| {
            format!(
                "{} / {} tokens",
                thousands(used),
                thousands(context_window(snapshot, context).unwrap_or(0))
            )
        },
    )
}

/// Paired palette theme for the reworked visual styles.
#[must_use]
pub fn paired_style_theme(style: &str) -> Option<&str> {
    match style {
        "atrium" => Some("catppuccin-latte"),
        "foundry" => Some("ember"),
        "nocturne" => Some("rose-pine"),
        "pulse" => Some("signal"),
        _ => None,
    }
}

/// Pulse derives a black chassis, cyan accent and magenta link/caret palette
/// from the paired signal theme so the theme catalog stays unchanged.
fn pulse_theme(theme: &Theme) -> Theme {
    if theme.name != "signal" && theme.name != "pulse" {
        return theme.clone();
    }
    let mut pulse = theme.clone();
    pulse.name = String::from("pulse");
    pulse.label = String::from("Pulse");
    pulse.description =
        String::from("Black chassis, cyan accent and magenta pulse on the signal base");
    pulse.dark = true;
    pulse.tokens.bg = String::from("#020203");
    pulse.tokens.surface = String::from("#09090b");
    pulse.tokens.surface_raised = String::from("#101013");
    pulse.tokens.text = String::from("#ededef");
    pulse.tokens.muted = String::from("#a0a0a8");
    pulse.tokens.faint = String::from("#6c6c74");
    pulse.tokens.accent = String::from("#5ad8e6");
    pulse.tokens.success = String::from("#3ecf8e");
    pulse.tokens.warning = String::from("#f5a524");
    pulse.tokens.danger = String::from("#ff6166");
    pulse.tokens.border = String::from("#1c1d23");
    pulse.tokens.diff_add = String::from("#3ecf8e");
    pulse.tokens.diff_remove = String::from("#ff6166");
    pulse.tokens.selection = String::from("#242031");
    pulse.tokens.focus = String::from("#5ad8e6");
    pulse.tokens.link = String::from("#f068c8");
    pulse.syntax = replen_ui::SyntaxTokens::from_tokens(&pulse.tokens);
    pulse.syntax_styles.clear();
    pulse
}

/// Resolve the style-specific palette derived from a bundled theme.
#[must_use]
pub fn resolved_style_theme(style: &str, theme: &Theme) -> Theme {
    if style == "pulse" {
        pulse_theme(theme)
    } else {
        theme.clone()
    }
}

#[must_use]
pub fn style_theme(style: &str) -> &str {
    if let Some(theme) = paired_style_theme(style) {
        return theme;
    }
    match style {
        "folio" => "paper",
        "signal" => "signal",
        "loom" => "ayu-dark",
        "ansi-dark" | "terminal-native" => "monochrome",
        other => other,
    }
}

/// One semantic interactive region produced by the renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub id: String,
    pub rect: Rect,
}

/// Renderer-produced map from cell coordinates to semantic region ids.
#[derive(Debug, Clone, Default)]
pub struct HitMap {
    regions: Vec<Region>,
}

impl HitMap {
    pub fn push(&mut self, id: impl Into<String>, rect: Rect) {
        self.regions.push(Region {
            id: id.into(),
            rect,
        });
    }

    #[must_use]
    pub fn hit(&self, x: usize, y: usize) -> Option<&str> {
        self.regions
            .iter()
            .rev()
            .find(|region| {
                x >= region.rect.x
                    && x < region.rect.x + region.rect.w
                    && y >= region.rect.y
                    && y < region.rect.y + region.rect.h
            })
            .map(|region| region.id.as_str())
    }

    #[must_use]
    pub fn regions(&self) -> &[Region] {
        &self.regions
    }
}

/// Saved conversation viewport state for one session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionViewport {
    /// Whether the viewport follows the live edge.
    pub follow_live: bool,
    /// Top line while detached.
    pub detached_top: Option<usize>,
    /// Total line count when the viewport detached.
    pub detached_baseline: usize,
    /// Generic scroll offset retained with the session.
    pub scroll: usize,
}

/// A composer draft kept with its session across session switches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionDraft {
    /// The prompt text.
    pub draft: String,
    /// The char cursor in `draft`.
    pub cursor: usize,
    /// Draft selection as (anchor, focus) char offsets.
    pub selection: Option<(usize, usize)>,
}

impl Default for SessionViewport {
    fn default() -> Self {
        Self {
            follow_live: true,
            detached_top: None,
            detached_baseline: 0,
            scroll: 0,
        }
    }
}

/// State of the in-TUI theme colour editor.
#[derive(Debug, Clone)]
pub struct ThemeEditorState {
    pub theme: Theme,
    pub original: String,
    pub role_index: usize,
    pub editing: bool,
    pub input: String,
    pub message: String,
}

/// Semantic token roles editable in the theme editor.
pub const SEMANTIC_ROLE_NAMES: [&str; 16] = [
    "bg",
    "surface",
    "text",
    "muted",
    "faint",
    "accent",
    "success",
    "warning",
    "danger",
    "border",
    "diff-add",
    "diff-remove",
    "selection",
    "surface-raised",
    "focus",
    "link",
];

impl ThemeEditorState {
    /// All editable role keys: semantic tokens then syntax roles.
    #[must_use]
    pub fn roles() -> Vec<String> {
        let mut roles: Vec<String> = SEMANTIC_ROLE_NAMES
            .iter()
            .map(|r| (*r).to_owned())
            .collect();
        roles.extend(
            replen_ui::SYNTAX_ROLE_NAMES
                .iter()
                .map(|r| format!("syntax.{r}")),
        );
        roles
    }

    #[must_use]
    pub fn selected_role(&self) -> String {
        let roles = Self::roles();
        roles
            .get(self.role_index.min(roles.len().saturating_sub(1)))
            .cloned()
            .unwrap_or_else(|| String::from("bg"))
    }

    #[must_use]
    pub fn current_value(&self) -> String {
        let role = self.selected_role();
        role.strip_prefix("syntax.").map_or_else(
            || {
                self.theme
                    .tokens
                    .role(&role)
                    .unwrap_or("#000000")
                    .to_owned()
            },
            |key| {
                let style = self.theme.syntax_style(key);
                let mut attrs = String::new();
                if style.bold {
                    attrs.push('B');
                }
                if style.italic {
                    attrs.push('I');
                }
                if style.underline {
                    attrs.push('U');
                }
                if style.dim {
                    attrs.push('D');
                }
                if style.reverse {
                    attrs.push('R');
                }
                match &style.bg {
                    Some(bg) => format!("{} [{}] {bg}", style.fg, attrs),
                    None => format!("{} [{}]", style.fg, attrs),
                }
            },
        )
    }

    /// Apply the current editor input to the draft theme.
    ///
    /// # Errors
    ///
    /// Returns an error when the colour, attribute flags, background or role
    /// are invalid.
    pub fn apply_input(&mut self) -> Result<(), String> {
        let role = self.selected_role();
        let trimmed = self.input.trim();
        if let Some(key) = role.strip_prefix("syntax.") {
            let mut parts = trimmed.split_whitespace();
            let colour = parts
                .next()
                .ok_or_else(|| String::from("expected hex colour"))?;
            replen_ui::colour::rgb_from_hex(colour)
                .map_err(|error| format!("invalid colour: {error}"))?;
            let flags = parts.next().unwrap_or("");
            if flags.chars().any(|ch| !"BIUDRbiudr".contains(ch)) {
                return Err(String::from("unknown attribute flag (use B I U D R)"));
            }
            let bg = parts.next().map(str::to_owned);
            if let Some(bg) = &bg {
                replen_ui::colour::rgb_from_hex(bg)
                    .map_err(|error| format!("invalid highlight background: {error}"))?;
            }
            if parts.next().is_some() {
                return Err(String::from("expected: #foreground [BIUDR] [#highlight]"));
            }
            let mut style = self.theme.syntax_style(key);
            colour.clone_into(&mut style.fg);
            style.bg = bg;
            style.bold = flags.contains('B') || flags.contains('b');
            style.italic = flags.contains('I') || flags.contains('i');
            style.underline = flags.contains('U') || flags.contains('u');
            style.dim = flags.contains('D') || flags.contains('d');
            style.reverse = flags.contains('R') || flags.contains('r');
            self.theme.syntax_styles.insert(key.to_owned(), style);
        } else {
            replen_ui::colour::rgb_from_hex(trimmed)
                .map_err(|error| format!("invalid colour: {error}"))?;
            let normal = role.replace('_', "-");
            let tokens = &mut self.theme.tokens;
            match normal.as_str() {
                "bg" => trimmed.clone_into(&mut tokens.bg),
                "surface" => trimmed.clone_into(&mut tokens.surface),
                "text" => trimmed.clone_into(&mut tokens.text),
                "muted" => trimmed.clone_into(&mut tokens.muted),
                "faint" => trimmed.clone_into(&mut tokens.faint),
                "accent" => trimmed.clone_into(&mut tokens.accent),
                "success" => trimmed.clone_into(&mut tokens.success),
                "warning" => trimmed.clone_into(&mut tokens.warning),
                "danger" => trimmed.clone_into(&mut tokens.danger),
                "border" => trimmed.clone_into(&mut tokens.border),
                "diff-add" => trimmed.clone_into(&mut tokens.diff_add),
                "diff-remove" => trimmed.clone_into(&mut tokens.diff_remove),
                "selection" => trimmed.clone_into(&mut tokens.selection),
                "surface-raised" => trimmed.clone_into(&mut tokens.surface_raised),
                "focus" => trimmed.clone_into(&mut tokens.focus),
                "link" => trimmed.clone_into(&mut tokens.link),
                other => return Err(format!("unknown role {other}")),
            }
            // Editing semantic colours derives fresh syntax defaults unless
            // the role was explicitly overridden in the draft.
        }
        Ok(())
    }
}

pub type AttachmentMetadataMap = std::collections::BTreeMap<String, Value>;
pub type SourceRowMap = std::cell::RefCell<Vec<(usize, Option<usize>, Option<(usize, usize)>)>>;

/// Byte-bounded cache of rendered Markdown flow lines.
///
/// The interactive loop renders one entry per distinct Markdown source; a
/// streaming block changes on every chunk, so entries accumulate quickly.
/// Keeping the cache under a fixed budget preserves reuse of completed blocks
/// without unbounded memory growth.
#[derive(Debug, Clone, Default)]
pub(crate) struct MarkdownCache {
    entries: std::collections::HashMap<u64, Vec<FlowLine>>,
    bytes: usize,
}

impl MarkdownCache {
    const MAX_BYTES: usize = 1024 * 1024;
    const MAX_ENTRIES: usize = 256;

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    fn get(&self, key: u64) -> Option<&Vec<FlowLine>> {
        self.entries.get(&key)
    }

    fn insert(&mut self, key: u64, rendered: Vec<FlowLine>) {
        let retained: usize = rendered.iter().map(flow_line_retained_bytes).sum();
        if retained > Self::MAX_BYTES {
            self.entries.clear();
            self.bytes = 0;
            return;
        }
        if self.entries.len() >= Self::MAX_ENTRIES
            || self.bytes.saturating_add(retained) > Self::MAX_BYTES
        {
            self.entries.clear();
            self.bytes = 0;
        }
        self.bytes = self.bytes.saturating_add(retained);
        self.entries.insert(key, rendered);
    }
}

/// Viewer toggles that change the rendered frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewDisplay {
    /// User sidebar toggle, combined with the layout rules.
    pub sidebar_visible: bool,
    /// Draw the theme canvas with the terminal's default background.
    pub transparent_background: bool,
    /// Suppress the session-tab hover card after a click or key press until
    /// the pointer moves again.
    pub hover_suppressed: bool,
}

/// Modal and session-flow state.
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewFlow {
    /// Sessions modal input mode: list navigation or filter editing.
    pub sessions_filter_mode: bool,
    /// The shared rewind modal is choosing a fork point rather than rewinding.
    pub rewind_fork: bool,
    /// The rewind confirmation also restores the workspace Git checkpoint.
    pub rewind_restore_workspace: bool,
}

/// Detail-view expansion state.
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewDetail {
    /// The REPL detail shows raw JSON.
    pub repl_raw: bool,
    /// The selected subagent trace is expanded.
    pub subagent_trace: bool,
}

/// Pending input steps.
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewInput {
    /// The slash menu was dismissed for the current draft.
    pub slash_dismissed: bool,
    /// The connect flow is waiting for a key.
    pub connect_key_step: bool,
    /// A completed mouse selection copies immediately.
    pub copy_on_select: bool,
}

/// Interaction state layered on top of a backend snapshot.
#[derive(Debug, Clone)]
pub struct ViewState {
    /// Open modal: help, palette, artifact, permission, search, rename,
    /// `confirm_delete`, `plugin_control`, or `panel:<id>` for a plugin panel
    /// inspector.
    pub modal: Option<String>,
    /// Selected item inside a `panel:<id>` inspector overlay.
    pub panel_selected: usize,
    /// Composer draft.
    pub draft: String,
    /// Cursor position in draft characters.
    pub cursor: usize,
    /// Selected row of the composer slash-command menu.
    pub slash_selected: usize,
    /// Palette fuzzy-filter query.
    pub palette_query: String,
    /// Selected palette item index.
    pub palette_selected: usize,
    /// Active key bindings used for palette hint labels. `None` uses the
    /// built-in defaults for standalone renders.
    pub keymap: Option<Keymap>,
    /// Transcript scrollback offset from the tail.
    pub scroll: usize,
    /// Whether the conversation viewport follows the live edge. Scrolling up
    /// detaches it; jumping to current or scrolling back to the tail reattaches.
    pub follow_live: bool,
    /// Top line index of the detached conversation viewport. Keeping the top
    /// line (rather than an offset from the tail) keeps the reader's place
    /// when new output arrives below.
    pub detached_top: Option<usize>,
    /// Total flow lines when the viewport was detached, used to show when new
    /// output has arrived since the reader left the live edge.
    pub detached_baseline: usize,
    /// Metrics written by the conversation renderer so input handling can
    /// translate scrolling into anchored top-line positions.
    pub(crate) conversation_metrics: std::cell::Cell<ConversationMetrics>,
    /// In-app text selection over the rendered read-only surface. Starts at a
    /// cell anchor and follows the pointer; copying is explicit or happens on
    /// mouse release when copy-on-select is enabled.
    pub selection: Option<TextSelection>,
    /// Optional display currency code for token spend and prices.
    pub currency: Option<String>,
    /// Delivery mode for prompts submitted while the session is busy.
    pub queue_next_round: bool,
    /// Prompt waiting for the cancelled run to settle before send-now dispatch.
    pub pending_send_now: Option<String>,
    /// Transient status such as a copy result, shown until the next action.
    pub notice: Option<String>,
    /// Selected entry in the rewind-conversation modal.
    pub rewind_selected: usize,
    /// Conversation revision captured when the rewind modal opened.
    pub rewind_revision: Option<String>,
    /// Selected draft attachment in the attachment preview modal.
    pub attachment_selected: usize,
    /// Metadata returned by the daemon for attachment mention details.
    pub attachment_metadata: AttachmentMetadataMap,
    /// Lines shown by the cell-safe attachment preview modal.
    pub attachment_preview: Vec<String>,
    /// Original bytes of the previewed image, for a pixel-capable terminal.
    pub attachment_preview_image: Option<(String, Vec<u8>)>,
    /// Visible image placements for the current frame's graphics overlay.
    pub graphics_slots: std::cell::RefCell<Vec<GraphicsSlot>>,
    /// Local file path draft for the attach-file modal.
    pub attach_path_draft: String,
    /// Latest rendered conversation row to Markdown source byte-range map.
    pub(crate) conversation_source_rows: SourceRowMap,
    /// Markdown source texts indexed by the id carried on rendered rows.
    pub(crate) conversation_sources: std::cell::RefCell<std::rc::Rc<Vec<String>>>,
    /// Active content rectangle for text selection (excludes chrome/borders).
    pub(crate) selection_clip: std::cell::Cell<Option<SelectionClip>>,
    /// REPL cell keys explicitly expanded by the operator.
    pub expanded_cells: std::collections::BTreeSet<String>,
    /// REPL cell keys explicitly collapsed by the operator. A key absent from
    /// both sets uses the cell state default (errors open, others folded).
    pub collapsed_cells: std::collections::BTreeSet<String>,
    /// Sidebar plugin panel ids collapsed by the operator.
    pub collapsed_panels: std::collections::BTreeSet<String>,
    /// Session id targeted by the rename modal; None means the active session.
    pub rename_target: Option<String>,
    /// Transcript index opened in the per-message action modal.
    pub message_actions_index: Option<usize>,
    /// Selected option in the per-message action modal.
    pub message_actions_selected: usize,
    /// Transcript cell key shown in the raw-cell overlay, when open.
    pub cell_overlay_key: Option<String>,
    /// Vertical scroll offset of the raw-cell overlay.
    pub cell_overlay_scroll: usize,
    /// Cache of rendered Markdown block flows keyed by content, width, theme
    /// and style. The total retained size is bounded so a long streaming block
    /// cannot grow memory without limit as each update produces a new entry.
    pub(crate) markdown_cache: std::cell::RefCell<MarkdownCache>,
    /// Session whose viewport is currently loaded in this `ViewState`.
    pub active_session: Option<String>,
    /// Saved viewport state per session id, across session switches.
    pub session_viewports: std::collections::BTreeMap<String, SessionViewport>,
    /// Saved composer draft per session id, across session switches.
    pub session_drafts: std::collections::BTreeMap<String, SessionDraft>,
    /// Mouse selection inside the composer as (anchor, focus) char offsets.
    pub draft_selection: Option<(usize, usize)>,
    /// Active transcript search term.
    pub search: Option<String>,
    /// Selected search match index.
    pub search_selected: usize,
    /// Search input while the search modal is open.
    pub search_query: String,
    /// Session search query while the session-search modal is open.
    pub session_search_query: String,
    /// Formatted session search hits from the last query.
    pub session_search_hits: Vec<String>,
    /// Rename input while the rename modal is open.
    pub rename_draft: String,
    /// Dismissible error banner.
    pub error: Option<String>,
    /// Kernel error/crash popup body and title.
    pub kernel_popup: Option<String>,
    pub kernel_popup_title: Option<String>,
    /// Sessions manager modal query and selection.
    pub sessions_query: String,
    pub sessions_selected: usize,
    /// Stable session id selected in the Sessions modal.
    pub sessions_selected_id: Option<String>,
    /// Session id armed by the first `d` in the Sessions modal.
    pub sessions_delete_armed: Option<String>,
    pub sessions_delete_armed_at: Option<std::time::Instant>,
    /// Recently closed session tabs (id, previous index), newest last.
    pub closed_session_tabs: Vec<(String, usize)>,
    /// Marquee offset for overflowing session tab titles.
    pub marquee_tick: usize,
    /// Providers modal state.
    pub provider_query: String,
    pub provider_selected: usize,
    pub provider_step: u8,
    pub provider_id: String,
    pub provider_base: String,
    pub provider_key: String,
    pub provider_models: Vec<String>,
    pub provider_models_selected: usize,
    /// New-session-elsewhere path draft.
    pub new_workspace_draft: String,
    /// TUI instance key used by the per-workspace session store.
    pub tui_instance: String,
    /// Path typed into the workspace picker.
    pub workspace_draft: String,
    /// Selected known workspace in the picker.
    pub workspace_selected: usize,
    /// State fetched after a workspace switch, consumed by the event loop.
    pub switched_state: Option<Value>,
    /// Active layout style definition.
    pub style_spec: StyleSpec,
    /// Explicit REPL cell style override (CLI/env), when set.
    pub repl_style_override: Option<crate::style::ReplStyle>,
    /// Resolved custom/plugin theme colours, when selected.
    pub theme_override: Option<Theme>,
    /// Plugin-provided key/control hints for help and ergonomic surfaces.
    pub plugin_hints: Vec<String>,
    /// Plugin label for status/help surfaces.
    pub plugin_label: Option<String>,
    /// Monotonic snapshot generation supplied by the interactive loop. When
    /// set, document renderers may cache work keyed by it; public/test callers
    /// leave it unset so every render is fresh.
    pub render_generation: Option<u64>,
    /// Active core main view.
    pub tab: Tab,
    /// Active plugin-contributed tab id; when set it overrides `tab`.
    pub plugin_tab: Option<String>,
    /// Selected item in a plugin-contributed panel tab.
    pub plugin_selected: usize,
    /// Saved scroll offset for each plugin tab id.
    pub plugin_scrolls: std::collections::BTreeMap<String, usize>,
    /// Selected REPL cell index.
    pub repl_selected: usize,
    /// Elapsed milliseconds since each newly settled tool card completed.
    /// Populated by the interactive loop; render-only callers may set it to
    /// exercise the completion reveal without touching the cached document.
    pub card_reveal_elapsed_ms: std::collections::BTreeMap<String, u64>,
    /// Selected context round index.
    pub context_selected: usize,
    /// Selected labelled context block inside the current round.
    pub context_block_selected: usize,
    /// Selected instruction fragment index (retained for compatibility).
    /// Selected symbol index.
    pub symbols_selected: usize,
    /// Expanded symbol inspection keys (terminal + name).
    pub expanded_symbols: std::collections::BTreeSet<String>,
    /// Selected terminal in the Symbols view.
    pub symbols_terminal_selected: usize,
    /// Selected subagent index.
    pub subagents_selected: usize,
    /// Show blocks whose injected context body is expanded. Empty means the
    /// default collapsed state; keys are transcript show block ids.
    pub expanded_shows: std::collections::BTreeSet<String>,
    /// Saved scroll offset for each tab index.
    pub tab_scroll: [usize; 7],
    /// Style names shown in the plugin controls modal/palette fallback.
    pub control_styles: Vec<String>,
    /// Theme names shown in the plugin controls modal/palette fallback.
    pub control_themes: Vec<String>,
    /// Open picker: model, effort, agent, theme, skin, `plugin_action`.
    pub picker: Option<String>,
    /// Picker title, items, query and selection.
    pub picker_title: String,
    pub picker_items: Vec<String>,
    pub picker_ids: Vec<String>,
    pub picker_selected: usize,
    pub picker_query: String,
    pub picker_hint: String,
    /// Theme active before opening a theme picker preview (for Esc).
    pub theme_before_picker: Option<String>,
    /// Open in-TUI theme editor.
    pub theme_editor: Option<ThemeEditorState>,
    /// Caret blink phase (false means hidden phase).
    pub caret_on: bool,
    /// Spinner animation frame; 0 renders the static first glyph.
    pub spinner_frame: usize,
    /// Seconds since the current streaming status began.
    pub stream_elapsed: u64,
    /// Hovered and pressed semantic region ids.
    pub hovered: Option<String>,
    pub pressed: Option<String>,
    /// Plugin-provided commands surfaced in palette/help.
    pub plugin_commands: Vec<(String, String)>,
    /// Connect-provider modal state: provider id, masked key draft, key step.
    pub connect_provider: String,
    pub connect_key: String,
    /// Free-text draft for an open operator question.
    pub ask_answer: String,
    /// Selected option index for a closed-set operator question.
    pub ask_selected: usize,
    /// Question id the question-overlay state currently belongs to.
    pub ask_question_id: Option<String>,
    /// Question id already auto-opened, so Esc does not reopen it every frame.
    pub ask_auto_open_id: Option<String>,
    /// Manual scroll offset for the question overlay.
    pub ask_scroll: usize,
    /// Plugin-controlled session-tab presentation policy.
    pub session_tabs: SessionTabsSpec,
    /// Plugin region overlay document, validated on load.
    pub region_overlay: Option<replen_ui::document::UiDocument>,
    /// First visible session-tab slot, retained across frames for minimal
    /// overflow scrolling.
    pub session_tab_start: std::cell::Cell<usize>,
    /// Viewer toggles that change the rendered frame.
    pub display: ViewDisplay,
    /// Modal and session-flow state.
    pub flow: ViewFlow,
    /// Detail-view expansion state.
    pub detail: ViewDetail,
    /// Pending input steps.
    pub input: ViewInput,
}

macro_rules! default_view_state {
    () => {
        ViewState {
            modal: None,
            panel_selected: 0,
            draft: String::new(),
            cursor: 0,
            slash_selected: 0,
            palette_query: String::new(),
            palette_selected: 0,
            keymap: None,
            scroll: 0,
            follow_live: true,
            detached_top: None,
            detached_baseline: 0,
            conversation_metrics: std::cell::Cell::new(ConversationMetrics::default()),
            selection: None,
            currency: None,
            queue_next_round: true,
            pending_send_now: None,
            notice: None,
            rewind_selected: 0,
            rewind_revision: None,
            attachment_selected: 0,
            attachment_metadata: std::collections::BTreeMap::new(),
            attachment_preview: Vec::new(),
            attachment_preview_image: None,
            graphics_slots: std::cell::RefCell::new(Vec::new()),
            attach_path_draft: String::new(),
            conversation_source_rows: std::cell::RefCell::new(Vec::new()),
            conversation_sources: std::cell::RefCell::new(std::rc::Rc::new(Vec::new())),
            selection_clip: std::cell::Cell::new(None),
            expanded_cells: std::collections::BTreeSet::new(),
            collapsed_cells: std::collections::BTreeSet::new(),
            collapsed_panels: std::collections::BTreeSet::new(),
            rename_target: None,
            message_actions_index: None,
            message_actions_selected: 0,
            cell_overlay_key: None,
            cell_overlay_scroll: 0,
            markdown_cache: std::cell::RefCell::new(MarkdownCache::default()),
            active_session: None,
            session_viewports: std::collections::BTreeMap::new(),
            session_drafts: std::collections::BTreeMap::new(),
            draft_selection: None,
            search: None,
            search_selected: 0,
            search_query: String::new(),
            session_search_query: String::new(),
            session_search_hits: Vec::new(),
            rename_draft: String::new(),
            error: None,
            kernel_popup: None,
            kernel_popup_title: None,
            sessions_query: String::new(),
            sessions_selected: 0,
            sessions_selected_id: None,
            sessions_delete_armed: None,
            sessions_delete_armed_at: None,
            closed_session_tabs: Vec::new(),
            marquee_tick: 0,
            provider_query: String::new(),
            provider_selected: 0,
            provider_step: 0,
            provider_id: String::new(),
            provider_base: String::new(),
            provider_key: String::new(),
            provider_models: Vec::new(),
            provider_models_selected: 0,
            new_workspace_draft: String::new(),
            tui_instance: String::new(),
            workspace_draft: String::new(),
            workspace_selected: 0,
            switched_state: None,
            style_spec: StyleSpec::builtin("pulse").unwrap_or_default(),
            repl_style_override: None,
            theme_override: None,
            plugin_hints: Vec::new(),
            plugin_label: None,
            render_generation: None,
            tab: Tab::Conversation,
            plugin_tab: None,
            plugin_selected: 0,
            plugin_scrolls: std::collections::BTreeMap::new(),
            repl_selected: 0,
            card_reveal_elapsed_ms: std::collections::BTreeMap::new(),
            context_selected: 0,
            context_block_selected: 0,
            symbols_selected: 0,
            expanded_symbols: std::collections::BTreeSet::new(),
            symbols_terminal_selected: 0,
            subagents_selected: 0,
            expanded_shows: std::collections::BTreeSet::new(),
            tab_scroll: [0; 7],
            control_styles: Vec::new(),
            control_themes: Vec::new(),
            picker: None,
            picker_title: String::new(),
            picker_items: Vec::new(),
            picker_ids: Vec::new(),
            picker_selected: 0,
            picker_query: String::new(),
            picker_hint: String::new(),
            theme_before_picker: None,
            theme_editor: None,
            caret_on: true,
            spinner_frame: 0,
            stream_elapsed: 0,
            hovered: None,
            pressed: None,
            plugin_commands: Vec::new(),
            connect_provider: String::new(),
            connect_key: String::new(),
            ask_answer: String::new(),
            ask_selected: 0,
            ask_question_id: None,
            ask_auto_open_id: None,
            ask_scroll: 0,
            session_tabs: SessionTabsSpec::default(),
            region_overlay: None,
            session_tab_start: std::cell::Cell::new(0),
            display: ViewDisplay {
                sidebar_visible: true,
                transparent_background: false,
                hover_suppressed: false,
            },
            flow: ViewFlow {
                sessions_filter_mode: false,
                rewind_fork: false,
                rewind_restore_workspace: false,
            },
            detail: ViewDetail {
                repl_raw: false,
                subagent_trace: false,
            },
            input: ViewInput {
                slash_dismissed: false,
                connect_key_step: false,
                copy_on_select: true,
            },
        }
    };
}
impl Default for ViewState {
    fn default() -> Self {
        default_view_state!()
    }
}
impl ViewState {
    /// The REPL cell recipe in force for this view.
    #[must_use]
    pub fn repl_style(&self) -> crate::style::ReplStyle {
        self.repl_style_override
            .unwrap_or(self.style_spec.repl_style)
    }

    /// Whether a cell is open, honoring explicit overrides before its default.
    #[must_use]
    pub fn cell_is_expanded(&self, key: &str, default: CellDefault) -> bool {
        if self.expanded_cells.contains(key) {
            true
        } else if self.collapsed_cells.contains(key) {
            false
        } else {
            default.is_open()
        }
    }

    /// Toggle one cell and record the explicit state.
    pub fn toggle_cell(&mut self, key: &str, default: CellDefault) {
        if self.cell_is_expanded(key, default) {
            self.expanded_cells.remove(key);
            self.collapsed_cells.insert(key.to_owned());
        } else {
            self.collapsed_cells.remove(key);
            self.expanded_cells.insert(key.to_owned());
        }
    }

    /// Clear all per-cell expansion state, such as on a session switch.
    pub fn clear_cell_state(&mut self) {
        self.expanded_cells.clear();
        self.collapsed_cells.clear();
    }

    /// Shared source-range selection model covering the rendered rows touched
    /// by a cell selection, independent of those rows' wrap geometry.
    #[must_use]
    pub fn source_selection_for_selection(
        &self,
        selection: TextSelection,
    ) -> Option<replen_ui::selection::SourceSelection> {
        let (start, end) = selection.normalized();
        let rows = self.conversation_source_rows.borrow();
        let mut result: Option<(usize, usize)> = None;
        for (row, _block, range) in rows.iter() {
            if *row < start.y || *row > end.y {
                continue;
            }
            if let Some((from, to)) = range {
                result = Some(match result {
                    Some((old_from, old_to)) => (old_from.min(*from), old_to.max(*to)),
                    None => (*from, *to),
                });
            }
        }
        result.map(|(from, to)| replen_ui::selection::SourceSelection::new(from, to))
    }

    /// Source byte range covering the rendered rows touched by a selection.
    #[must_use]
    pub fn source_range_for_selection(&self, selection: TextSelection) -> Option<(usize, usize)> {
        self.source_selection_for_selection(selection)
            .map(replen_ui::selection::SourceSelection::normalized)
    }

    /// Source byte range for one rendered cell, when the row came from a
    /// Markdown source range.
    #[must_use]
    pub fn source_range_at_cell(&self, point: TextPoint) -> Option<(usize, usize)> {
        self.conversation_source_rows
            .borrow()
            .iter()
            .find(|(row, _, _)| *row == point.y)
            .and_then(|(_, _, range)| *range)
    }

    /// Markdown source covering the rendered rows touched by a selection.
    ///
    /// Rows from one Markdown block are merged into a single slice so a
    /// selection across wrapped lines does not repeat the block; separate
    /// blocks are joined with a blank line, which is valid Markdown and keeps
    /// the copy pasteable into the composer or another session.
    #[must_use]
    pub fn selected_markdown(&self, selection: TextSelection) -> Option<String> {
        let (start, end) = selection.normalized();
        let rows = self.conversation_source_rows.borrow();
        let sources = self.conversation_sources.borrow();
        let mut chunks: Vec<String> = Vec::new();
        let mut current: Option<(usize, (usize, usize))> = None;
        for (row, block, range) in rows.iter() {
            if *row < start.y || *row > end.y {
                continue;
            }
            let (Some(block), Some((from, to))) = (block, range) else {
                continue;
            };
            if let Some((active, (old_from, old_to))) = current.as_mut()
                && *active == *block
            {
                *old_from = (*old_from).min(*from);
                *old_to = (*old_to).max(*to);
                continue;
            }
            if let Some((active, (from, to))) = current.take()
                && let Some(source) = sources.get(active)
                && let Some(slice) = source.get(from..to)
            {
                chunks.push(slice.trim().to_owned());
            }
            current = Some((*block, (*from, *to)));
        }
        if let Some((active, (from, to))) = current
            && let Some(source) = sources.get(active)
            && let Some(slice) = source.get(from..to)
        {
            chunks.push(slice.trim().to_owned());
        }
        if chunks.is_empty() {
            None
        } else {
            Some(chunks.join(
                "

",
            ))
        }
    }

    /// Selected slice in a source document through the shared source-range model.
    #[must_use]
    pub fn selected_source_text<'a>(
        &self,
        selection: TextSelection,
        source: &'a str,
    ) -> Option<&'a str> {
        self.source_selection_for_selection(selection)?
            .selected(source)
    }

    /// Save the active session viewport and load the next session's saved
    /// viewport (or a fresh live-edge viewport for a new session). Returns
    /// whether the active session changed.
    pub fn sync_active_session(&mut self, session: Option<&str>) -> bool {
        if self.active_session.as_deref() == session {
            return false;
        }
        if let Some(previous) = self.active_session.take() {
            self.session_viewports.insert(
                previous.clone(),
                SessionViewport {
                    follow_live: self.follow_live,
                    detached_top: self.detached_top,
                    detached_baseline: self.detached_baseline,
                    scroll: self.scroll,
                },
            );
            if self.draft.is_empty() {
                self.session_drafts.remove(&previous);
            } else {
                self.session_drafts.insert(
                    previous,
                    SessionDraft {
                        draft: self.draft.clone(),
                        cursor: self.cursor,
                        selection: self.draft_selection,
                    },
                );
            }
        }
        self.active_session = session.map(str::to_owned);
        self.clear_cell_state();
        if let Some(saved) = session.and_then(|id| self.session_drafts.get(id)) {
            self.draft.clone_from(&saved.draft);
            self.cursor = saved.cursor.min(self.draft.chars().count());
            self.draft_selection = saved.selection;
        } else {
            self.draft.clear();
            self.cursor = 0;
            self.draft_selection = None;
        }
        if let Some(saved) = session.and_then(|id| self.session_viewports.get(id)) {
            self.follow_live = saved.follow_live;
            self.detached_top = saved.detached_top;
            self.detached_baseline = saved.detached_baseline;
            self.scroll = saved.scroll;
        } else {
            self.follow_live = true;
            self.detached_top = None;
            self.detached_baseline = 0;
            self.scroll = 0;
        }
        true
    }

    /// Return the conversation viewport to the live edge and resume following.
    pub const fn jump_to_current(&mut self) {
        self.scroll = 0;
        self.follow_live = true;
        self.detached_top = None;
        self.detached_baseline = 0;
    }

    /// Whether the conversation is detached from the live edge.
    #[must_use]
    pub const fn conversation_detached(&self) -> bool {
        !self.follow_live
    }

    /// Freeze the viewport at its current top line while a text selection is
    /// active, so streaming output cannot slide the selected text out from
    /// under the pointer or keyboard caret.
    pub const fn suspend_auto_follow_for_selection(&mut self) {
        if !self.follow_live {
            return;
        }
        let metrics = self.conversation_metrics.get();
        if metrics.content_height == 0 || metrics.search_active {
            return;
        }
        let max_top = metrics.total_lines.saturating_sub(metrics.content_height);
        self.follow_live = false;
        self.detached_top = Some(max_top);
        self.detached_baseline = metrics.total_lines;
        self.scroll = 0;
    }

    /// Shift the conversation viewport by rendered lines. Positive values move
    /// towards newer content, negative values move towards older content.
    pub fn scroll_conversation(&mut self, delta: isize) {
        let metrics = self.conversation_metrics.get();
        if metrics.search_active || metrics.content_height == 0 {
            if delta >= 0 {
                self.scroll = self.scroll.saturating_sub(delta.unsigned_abs());
            } else {
                self.scroll = self.scroll.saturating_add(delta.unsigned_abs());
            }
            self.follow_live = self.scroll == 0;
            self.detached_top = None;
            self.detached_baseline = 0;
            return;
        }
        let max_top = metrics.total_lines.saturating_sub(metrics.content_height);
        let was_following = self.follow_live;
        let mut top = if was_following {
            max_top
        } else {
            self.detached_top.unwrap_or(max_top).min(max_top)
        };
        if delta >= 0 {
            top = top.saturating_add(delta.unsigned_abs()).min(max_top);
        } else {
            top = top.saturating_sub(delta.unsigned_abs());
        }
        if top >= max_top {
            self.jump_to_current();
            return;
        }
        if was_following {
            self.detached_baseline = metrics.total_lines;
        }
        self.follow_live = false;
        self.detached_top = Some(top);
        self.scroll = max_top.saturating_sub(top);
    }

    /// Whether the conversation composer owns input in the active view.
    #[must_use]
    pub fn is_conversation(&self) -> bool {
        self.plugin_tab.is_none() && self.tab == Tab::Conversation
    }

    /// The active core or plugin-contributed tab target.
    #[must_use]
    pub fn active_target(&self) -> crate::tabs::TabTarget {
        self.plugin_tab
            .as_ref()
            .map_or(crate::tabs::TabTarget::Core(self.tab), |id| {
                crate::tabs::TabTarget::Plugin(id.clone())
            })
    }

    /// Switch the active core view while preserving per-tab scroll offsets.
    pub fn switch_tab(&mut self, tab: Tab) {
        if self.tab == tab && self.plugin_tab.is_none() {
            return;
        }
        if let Some(current_plugin) = self.plugin_tab.take() {
            self.plugin_scrolls.insert(current_plugin, self.scroll);
        } else {
            self.tab_scroll[self.tab.index()] = self.scroll;
        }
        self.tab = tab;
        self.scroll = self.tab_scroll[tab.index()];
        self.detail.repl_raw = false;
        self.detail.subagent_trace = false;
        self.search = None;
        self.search_selected = 0;
    }

    /// Switch to a plugin-contributed tab while preserving scroll offsets.
    pub fn switch_plugin_tab(&mut self, id: &str) {
        if self.plugin_tab.as_deref() == Some(id) {
            return;
        }
        if let Some(current_plugin) = self.plugin_tab.take() {
            self.plugin_scrolls.insert(current_plugin, self.scroll);
        } else {
            self.tab_scroll[self.tab.index()] = self.scroll;
        }
        self.plugin_tab = Some(id.to_owned());
        self.plugin_selected = 0;
        self.scroll = *self.plugin_scrolls.get(id).unwrap_or(&0);
        self.detail.repl_raw = false;
        self.detail.subagent_trace = false;
        self.search = None;
        self.search_selected = 0;
    }

    /// Switch to a resolved core or plugin tab target.
    pub fn switch_target(&mut self, target: &crate::tabs::TabTarget) {
        match target {
            crate::tabs::TabTarget::Core(tab) => self.switch_tab(*tab),
            crate::tabs::TabTarget::Plugin(id) => self.switch_plugin_tab(id),
        }
    }

    /// Build a view state carrying only a modal name.
    #[must_use]
    pub fn with_modal(modal: Option<&str>) -> Self {
        Self {
            modal: modal.map(str::to_owned),
            ..Self::default()
        }
    }
}

/// One command palette entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub id: String,
    pub label: String,
}

/// Logical group a command palette entry belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteSection {
    Sessions,
    Conversation,
    Appearance,
    WorkspaceTools,
    Attachments,
    System,
}

impl PaletteSection {
    /// Stable display order of the groups.
    pub const ALL: [Self; 6] = [
        Self::Sessions,
        Self::Conversation,
        Self::Appearance,
        Self::WorkspaceTools,
        Self::Attachments,
        Self::System,
    ];

    /// Group heading shown in the palette.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sessions => "Sessions",
            Self::Conversation => "Conversation",
            Self::Appearance => "Appearance",
            Self::WorkspaceTools => "Workspace & Tools",
            Self::Attachments => "Attachments",
            Self::System => "System",
        }
    }

    /// Sort key for grouping while preserving insertion order inside a group.
    #[must_use]
    pub const fn order(self) -> usize {
        match self {
            Self::Sessions => 0,
            Self::Conversation => 1,
            Self::Appearance => 2,
            Self::WorkspaceTools => 3,
            Self::Attachments => 4,
            Self::System => 5,
        }
    }
}

impl PaletteItem {
    /// Section this entry is rendered under.
    #[must_use]
    pub fn section(&self) -> PaletteSection {
        palette_section(&self.id)
    }

    /// Sort key used to keep sections contiguous without reordering entries
    /// inside a section.
    #[must_use]
    pub fn section_order(&self) -> usize {
        self.section().order()
    }
}

fn palette_section(id: &str) -> PaletteSection {
    if id.starts_with("session:") {
        return PaletteSection::Sessions;
    }
    match id {
        "new_session"
        | "next_session"
        | "prev_session"
        | "sessions_menu"
        | "new_session_path"
        | "fork_conversation"
        | "rename_session"
        | "delete_session"
        | "close_session_tab"
        | "reopen_session_tab"
        | "session_search_open"
        | "session_search_rebuild" => PaletteSection::Sessions,
        "stop"
        | "send_now"
        | "search"
        | "jump_current"
        | "queue_toggle_mode"
        | "queue_take_next"
        | "queue_resume"
        | "queue_clear"
        | "toggle_copy_on_select"
        | "clear_selection"
        | "select_all_visible"
        | "rewind_conversation"
        | "rewind_conversation_workspace"
        | "undo_rewind"
        | "copy_last_source"
        | "copy_last_code_block"
        | "cell:toggle_all" => PaletteSection::Conversation,
        "toggle_sidebar"
        | "style_cycle"
        | "theme_menu"
        | "style_menu"
        | "theme_picker"
        | "skin_picker"
        | "effort_picker"
        | "model_picker"
        | "agent_cycle"
        | "edit_theme"
        | "toggle_transparent_background" => PaletteSection::Appearance,
        "providers_menu" | "connect_provider" | "workspace_picker" | "plugin_control" => {
            PaletteSection::WorkspaceTools
        }
        "help" | "tab_next" | "tab_prev" | "permission_modal" | "approve_permission"
        | "deny_permission" => PaletteSection::System,
        _ if id.starts_with("attachments_") => PaletteSection::Attachments,
        _ if id.starts_with("plugin_style:") || id.starts_with("plugin_theme:") => {
            PaletteSection::Appearance
        }
        _ if id.starts_with("tab:") => PaletteSection::System,
        _ if id.starts_with("terminal:")
            || id.starts_with("plugin_")
            || id.starts_with("automation_")
            || id.starts_with("memory_")
            || id.starts_with("notification_") =>
        {
            PaletteSection::WorkspaceTools
        }
        _ => PaletteSection::System,
    }
}

fn permission_provenance_lines(block: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    for (label, key) in [
        ("requesting", "requesting"),
        ("need", "need"),
        ("pattern", "pattern"),
        ("consequence", "consequence"),
        ("winning rule", "winning_rule"),
        ("default", "default"),
    ] {
        let value = text(block, key);
        if !value.is_empty() {
            lines.push(format!("{label}: {value}"));
        }
    }
    if let Some(layers) = block.get("source_layers").and_then(Value::as_array) {
        let joined = layers
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if !joined.is_empty() {
            lines.push(format!("source: {joined}"));
        }
    }
    if let Some(rules) = block.get("considered_rules").and_then(Value::as_array) {
        let joined = rules
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if !joined.is_empty() {
            lines.push(format!("considered: {joined}"));
        }
    }
    lines
}

fn pending_permission(snapshot: &Value) -> bool {
    snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .is_some_and(|blocks| {
            blocks.iter().any(|block| {
                text(block, "type") == "permission" && text(block, "state") == "pending"
            })
        })
}

/// The newest pending operator question, if the transcript holds one.
pub(crate) fn pending_operator_ask(snapshot: &Value) -> Option<&Value> {
    snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .and_then(|blocks| {
            blocks.iter().rev().find(|block| {
                text(block, "type") == "permission"
                    && text(block, "action") == "operator.ask"
                    && text(block, "state") == "pending"
            })
        })
}

/// The newest operator question in any state, pending or finished.
fn latest_operator_ask(snapshot: &Value) -> Option<&Value> {
    snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .and_then(|blocks| {
            blocks.iter().rev().find(|block| {
                text(block, "type") == "permission" && text(block, "action") == "operator.ask"
            })
        })
}

/// The question the overlay should show: a pending question wins, a pending
/// legacy permission request beats a stale answered question, and a finished
/// question remains readable when nothing else is pending.
fn selected_question_block(snapshot: &Value) -> Option<&Value> {
    if let Some(block) = pending_operator_ask(snapshot) {
        return Some(block);
    }
    if pending_permission(snapshot) {
        return None;
    }
    latest_operator_ask(snapshot)
}

/// Format milliseconds as a compact seconds string without float precision loss.
#[must_use]
pub fn format_duration_ms(duration: u64) -> String {
    format!("{}.{}s", duration / 1000, (duration % 1000) / 100)
}

/// Attachment mention spans in a draft as (char start, char end, display name).
fn attachment_chip_spans(draft: &str) -> Vec<(usize, usize, String)> {
    let chars: Vec<char> = draft.chars().collect();
    let marker: Vec<char> = "@attachment:".chars().collect();
    let mut spans = Vec::new();
    let mut index = 0usize;
    while index + marker.len() <= chars.len() {
        if chars[index..index + marker.len()] == marker[..] {
            let id_start = index + marker.len();
            let id_end = id_start + 64;
            if id_end <= chars.len() && chars[id_start..id_end].iter().all(char::is_ascii_hexdigit)
            {
                let mut end = id_end;
                let mut name = chars[id_start..id_start + 8].iter().collect::<String>();
                if end + 2 <= chars.len()
                    && chars[end] == ' '
                    && chars[end + 1] == '('
                    && let Some(close) = chars[end + 2..].iter().position(|ch| *ch == ')')
                {
                    name = chars[end + 2..end + 2 + close].iter().collect();
                    end = end + 2 + close + 1;
                }
                if end < chars.len() && chars[end] == ' ' {
                    end += 1;
                }
                spans.push((index, end, name));
                index = end;
                continue;
            }
        }
        index += 1;
    }
    spans
}

/// Attachment mentions present in the composer draft as (id, display name).
#[must_use]
pub fn draft_attachments(draft: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = draft;
    while let Some(start) = rest.find("@attachment:") {
        let after = &rest[start + "@attachment:".len()..];
        let id_len: usize = after
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .map(char::len_utf8)
            .sum();
        if id_len != 64 {
            rest = after;
            continue;
        }
        let id = &after[..id_len];
        let tail = &after[id_len..];
        let name = tail
            .strip_prefix(" (")
            .and_then(|tail| tail.find(')').map(|close| tail[..close].to_owned()))
            .unwrap_or_else(|| id[..8].to_owned());
        out.push((id.to_owned(), name));
        rest = &after[id_len..];
    }
    out
}

/// Messages that can be the target of a conversation rewind. Only complete
/// message boundaries are listed; tool cells and permission blocks stay out.
#[must_use]
pub fn rewind_targets(snapshot: &Value) -> Vec<(usize, String)> {
    replen_ui::projection::rewind_targets(snapshot)
}

const PALETTE_STATIC_ITEMS: [(&str, &str); 50] = [
    ("new_session", "New session"),
    ("toggle_sidebar", "Toggle sidebar"),
    ("next_session", "Next session"),
    ("prev_session", "Previous session"),
    ("style_cycle", "Skin: cycle layout"),
    (
        "sessions_menu",
        "Sessions: manage sessions (find, new, delete)",
    ),
    ("theme_menu", "Theme: choose theme (grouped)"),
    ("style_menu", "Style: choose style (grouped)"),
    ("providers_menu", "Providers: connect or add provider"),
    ("new_session_path", "New session in another workspace…"),
    ("workspace_picker", "Switch workspace (cd)…"),
    ("theme_picker", "Theme: open picker"),
    ("skin_picker", "Skin: open picker"),
    ("effort_picker", "Effort: choose level"),
    ("model_picker", "Model: choose configured model"),
    ("agent_cycle", "Agent: cycle Plan/Build"),
    ("edit_theme", "Theme: edit colours"),
    ("connect_provider", "Provider: connect credential"),
    ("stop", "Stop current run"),
    ("send_now", "Submit: stop active run and send draft now"),
    ("search", "Search transcript"),
    ("jump_current", "Jump to current message"),
    (
        "queue_toggle_mode",
        "Queue: toggle delivery mode (next turn / next model round)",
    ),
    ("queue_take_next", "Queue: take next queued prompt back"),
    ("queue_resume", "Queue: resume paused queue"),
    ("queue_clear", "Queue: clear queued prompts"),
    ("toggle_copy_on_select", "Selection: toggle copy on select"),
    ("clear_selection", "Selection: clear"),
    ("select_all_visible", "Selection: select all visible text"),
    ("rewind_conversation", "Rewind conversation to a message…"),
    (
        "rewind_conversation_workspace",
        "Rewind conversation and restore workspace…",
    ),
    ("undo_rewind", "Rewind: undo last rewind"),
    ("fork_conversation", "Session: fork from a message…"),
    (
        "attachments_remove_last",
        "Attachments: remove last mention",
    ),
    ("attachments_clear", "Attachments: clear mentions"),
    ("attachments_list", "Attachments: list session uploads"),
    (
        "attachments_details",
        "Attachments: show last mention details",
    ),
    (
        "attachments_manage",
        "Attachments: preview or remove draft attachments",
    ),
    (
        "attachments_attach_path",
        "Attachments: attach local file path…",
    ),
    (
        "attachments_attach_clipboard",
        "Attachments: attach clipboard media or files",
    ),
    ("copy_last_source", "Copy: last assistant Markdown source"),
    (
        "copy_last_code_block",
        "Copy: last fenced code block source",
    ),
    ("help", "Keyboard shortcuts"),
    ("rename_session", "Rename session"),
    ("delete_session", "Delete session"),
    ("close_session_tab", "Close session tab"),
    ("reopen_session_tab", "Reopen closed session tab"),
    ("plugin_control", "Plugin controls"),
    ("tab_next", "Next tab"),
    ("tab_prev", "Previous tab"),
];

fn palette_static_items(transparent_background: Transparency) -> Vec<PaletteItem> {
    let mut items: Vec<PaletteItem> = PALETTE_STATIC_ITEMS
        .iter()
        .map(|(id, label)| PaletteItem {
            id: (*id).to_owned(),
            label: (*label).to_owned(),
        })
        .collect();
    items.insert(
        2,
        PaletteItem {
            id: String::from("toggle_transparent_background"),
            label: format!(
                "Background: transparent background ({})",
                if transparent_background.is_transparent() {
                    "on"
                } else {
                    "off"
                }
            ),
        },
    );
    items
}

fn append_palette_tabs_and_terminals(items: &mut Vec<PaletteItem>, snapshot: &Value) {
    for tab in crate::tabs::strip_tabs(snapshot) {
        items.push(PaletteItem {
            id: format!("tab:{}", tab.label.to_lowercase().replace(' ', "_")),
            label: format!("Go to tab: {}", tab.label),
        });
    }
    if let Some(terminals) = snapshot.get("terminals").and_then(Value::as_array) {
        for (index, terminal) in terminals.iter().enumerate() {
            let id = terminal.get("id").and_then(Value::as_str).unwrap_or("main");
            let state = terminal
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("idle");
            let purpose = terminal
                .get("purpose")
                .and_then(Value::as_str)
                .unwrap_or("python terminal");
            items.push(PaletteItem {
                id: format!("terminal:{index}"),
                label: format!("Terminal: {id} \u{00b7} {state} \u{00b7} {purpose}"),
            });
        }
    }
}

fn append_palette_permission(items: &mut Vec<PaletteItem>, snapshot: &Value) {
    if pending_permission(snapshot) {
        items.insert(
            8,
            PaletteItem {
                id: String::from("permission_modal"),
                label: String::from("Permission requests"),
            },
        );
        items.insert(
            9,
            PaletteItem {
                id: String::from("approve_permission"),
                label: String::from("Approve pending permission"),
            },
        );
        items.insert(
            10,
            PaletteItem {
                id: String::from("deny_permission"),
                label: String::from("Deny pending permission"),
            },
        );
    }
    if snapshot_has_cells(snapshot) {
        items.push(PaletteItem {
            id: String::from("cell:toggle_all"),
            label: String::from("Toggle all REPL cells"),
        });
    }
}

fn append_palette_plugin_control(
    items: &mut Vec<PaletteItem>,
    snapshot: &Value,
    style_names: &mut std::collections::BTreeSet<String>,
    theme_names: &mut std::collections::BTreeSet<String>,
) {
    if let Some(control) = snapshot.get("plugin_control") {
        if let Some(styles) = control.get("styles").and_then(Value::as_array) {
            for style in styles {
                if let Some(name) = style.get("name").and_then(Value::as_str) {
                    let label = style.get("label").and_then(Value::as_str).unwrap_or(name);
                    style_names.insert(name.to_owned());
                    items.push(PaletteItem {
                        id: format!("plugin_style:{name}"),
                        label: format!("Plugin style: {label}"),
                    });
                }
            }
        }
        if let Some(themes) = control.get("themes").and_then(Value::as_array) {
            for theme in themes {
                if let Some(name) = theme.get("name").and_then(Value::as_str) {
                    let label = theme.get("label").and_then(Value::as_str).unwrap_or(name);
                    theme_names.insert(name.to_owned());
                    items.push(PaletteItem {
                        id: format!("plugin_theme:{name}"),
                        label: format!("Plugin theme: {label}"),
                    });
                }
            }
        }
        if let Some(bindings) = control.get("keybindings").and_then(Value::as_array) {
            for binding in bindings {
                let Some(id) = binding.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let label = binding.get("label").and_then(Value::as_str).unwrap_or(id);
                items.push(PaletteItem {
                    id: format!("plugin_action:{id}"),
                    label: format!("Plugin: {label}"),
                });
            }
        }
    }
}

fn append_palette_plugin_commands(items: &mut Vec<PaletteItem>, snapshot: &Value) {
    if let Some(commands) = snapshot.get("plugin_commands").and_then(Value::as_array) {
        for command in commands {
            if command.get("palette").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            let palette_context = command
                .get("contexts")
                .and_then(Value::as_array)
                .is_none_or(|contexts| {
                    contexts
                        .iter()
                        .any(|context| context.as_str() == Some("palette"))
                });
            if !palette_context {
                continue;
            }
            let Some(id) = command.get("id").and_then(Value::as_str) else {
                continue;
            };
            let title = command.get("title").and_then(Value::as_str).unwrap_or(id);
            let slash = command
                .get("slash")
                .and_then(Value::as_str)
                .filter(|slash| !slash.is_empty())
                .map_or_default(|slash| format!(" ({slash})"));
            items.push(PaletteItem {
                id: format!("plugin_command:{id}"),
                label: format!("Plugin command: {title}{slash}"),
            });
        }
    }
}

fn append_palette_automations(items: &mut Vec<PaletteItem>, snapshot: &Value) {
    if let Some(automations) = snapshot
        .get("automations")
        .and_then(|data| data.get("automations"))
        .and_then(Value::as_array)
    {
        for item in automations {
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let name = item.get("name").and_then(Value::as_str).unwrap_or(id);
            let enabled = item
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let last = item
                .get("last_run")
                .and_then(|run| run.get("status"))
                .and_then(Value::as_str)
                .unwrap_or("-");
            items.push(PaletteItem {
                id: format!("automation_run:{id}"),
                label: format!(
                    "Automation: run {name} [{} last={last}]",
                    if enabled { "enabled" } else { "disabled" }
                ),
            });
            items.push(PaletteItem {
                id: format!("automation_toggle:{id}"),
                label: format!(
                    "Automation: {} {name}",
                    if enabled { "disable" } else { "enable" }
                ),
            });
        }
    }
    if let Some(data) = snapshot.get("automations") {
        let paused = data.get("paused").and_then(Value::as_bool).unwrap_or(false);
        items.push(PaletteItem {
            id: String::from(if paused {
                "automation_resume"
            } else {
                "automation_pause"
            }),
            label: String::from(if paused {
                "Automation: resume scheduler"
            } else {
                "Automation: pause scheduler"
            }),
        });
        if let Some(approvals) = data.get("pending_approvals").and_then(Value::as_array) {
            for approval in approvals {
                let occurrence = approval.get("id").and_then(Value::as_str).unwrap_or("");
                if occurrence.is_empty() {
                    continue;
                }
                items.push(PaletteItem {
                    id: format!("automation_approve:{occurrence}"),
                    label: format!("Automation: approve {occurrence}"),
                });
                items.push(PaletteItem {
                    id: format!("automation_deny:{occurrence}"),
                    label: format!("Automation: deny {occurrence}"),
                });
            }
        }
    }
}

fn append_palette_registry(items: &mut Vec<PaletteItem>, snapshot: &Value) {
    if let Some(registry) = snapshot.get("plugin_registry") {
        let installed = registry
            .get("state")
            .and_then(|state| state.get("packages"))
            .and_then(Value::as_object);
        if let Some(packages) = registry.get("packages").and_then(Value::as_array) {
            for package in packages {
                let Some(name) = package.get("name").and_then(Value::as_str) else {
                    continue;
                };
                items.push(PaletteItem {
                    id: format!("plugin_registry_preview:{name}"),
                    label: format!("Registry: preview {name}"),
                });
                items.push(PaletteItem {
                    id: format!("plugin_registry_install:{name}"),
                    label: format!("Registry: install {name}"),
                });
            }
        }
        if let Some(packages) = installed {
            for (name, package) in packages {
                let version = package
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let disabled = package
                    .get("disabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                items.push(PaletteItem {
                    id: format!(
                        "plugin_registry_{}:{name}",
                        if disabled { "enable" } else { "disable" }
                    ),
                    label: format!(
                        "Registry: {} {name} {version}",
                        if disabled { "enable" } else { "disable" }
                    ),
                });
                if !disabled {
                    items.push(PaletteItem {
                        id: format!("plugin_registry_update:{name}"),
                        label: format!("Registry: update {name} (installed {version})"),
                    });
                    if package
                        .get("history")
                        .and_then(Value::as_array)
                        .is_some_and(|history| !history.is_empty())
                    {
                        items.push(PaletteItem {
                            id: format!("plugin_registry_rollback:{name}"),
                            label: format!("Registry: rollback {name} from {version}"),
                        });
                    }
                }
            }
        }
    }
}

fn append_palette_memory(items: &mut Vec<PaletteItem>, snapshot: &Value) {
    if let Some(memory) = snapshot.get("memory") {
        let enabled = memory
            .get("policy")
            .and_then(|policy| policy.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        items.push(PaletteItem {
            id: String::from("memory_toggle"),
            label: String::from(if enabled {
                "Memory: disable persistent memory"
            } else {
                "Memory: enable persistent memory"
            }),
        });
        items.push(PaletteItem {
            id: String::from("memory_clear"),
            label: String::from("Memory: clear workspace memories"),
        });
    }
}

fn append_palette_search(items: &mut Vec<PaletteItem>, snapshot: &Value) {
    if let Some(search) = snapshot.get("session_search") {
        let documents = search.get("documents").and_then(Value::as_u64).unwrap_or(0);
        items.push(PaletteItem {
            id: String::from("session_search_open"),
            label: String::from("Search: search past session history"),
        });
        items.push(PaletteItem {
            id: String::from("session_search_rebuild"),
            label: format!("Search: rebuild session index ({documents} documents)"),
        });
    }
}

fn append_palette_notifications(items: &mut Vec<PaletteItem>, snapshot: &Value) {
    if let Some(data) = snapshot.get("notifications") {
        let enabled = data
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        items.push(PaletteItem {
            id: String::from("notification_toggle"),
            label: String::from(if enabled {
                "Notifications: disable"
            } else {
                "Notifications: enable"
            }),
        });
        items.push(PaletteItem {
            id: String::from("notification_test"),
            label: String::from("Notifications: send test"),
        });
        if data
            .get("quiet_hours")
            .is_some_and(|value| !value.is_null())
        {
            items.push(PaletteItem {
                id: String::from("notification_clear_quiet"),
                label: String::from("Notifications: clear quiet hours"),
            });
        }
    }
}

fn append_palette_builtin_styles(
    items: &mut Vec<PaletteItem>,
    style_names: &std::collections::BTreeSet<String>,
    theme_names: &std::collections::BTreeSet<String>,
) {
    // Built-in presets stay selectable even without a plugin control document
    // or when a plugin only contributes extra definitions.
    for (name, label) in BUILTIN_PRESET_STYLES {
        if !style_names.contains(name) {
            items.push(PaletteItem {
                id: format!("plugin_style:{name}"),
                label: format!("Plugin style: {label}"),
            });
        }
    }
    for theme in replen_ui::ThemeCatalog::bundled().themes() {
        if !theme_names.contains(&theme.name) {
            items.push(PaletteItem {
                id: format!("plugin_theme:{}", theme.name),
                label: format!("Plugin theme: {}", theme.label),
            });
        }
    }
}

fn append_palette_sessions(items: &mut Vec<PaletteItem>, snapshot: &Value) {
    let Some(sessions) = snapshot.get("sessions").and_then(Value::as_array) else {
        return;
    };
    let mut session_items = Vec::with_capacity(sessions.len());
    for session in sessions {
        let Some(id) = session.get("id").and_then(Value::as_str) else {
            continue;
        };
        let title = session
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Session");
        let status = session
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("idle");
        let branch = session.get("branch").and_then(Value::as_str).unwrap_or("");
        let active = session
            .get("active")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut label = String::new();
        if active {
            label.push_str("active  ");
        }
        label.push_str(title);
        label.push_str("  \u{00b7} ");
        label.push_str(status);
        if !branch.is_empty() {
            label.push_str("  \u{00b7} ");
            label.push_str(branch);
        }
        session_items.push(PaletteItem {
            id: format!("session:{id}"),
            label,
        });
    }
    items.splice(0..0, session_items);
}

fn palette_items_with_transparency(
    snapshot: &Value,
    transparent_background: Transparency,
) -> Vec<PaletteItem> {
    let mut items = palette_static_items(transparent_background);
    append_palette_sessions(&mut items, snapshot);
    append_palette_tabs_and_terminals(&mut items, snapshot);
    append_palette_permission(&mut items, snapshot);
    let mut style_names = std::collections::BTreeSet::new();
    let mut theme_names = std::collections::BTreeSet::new();
    append_palette_plugin_control(&mut items, snapshot, &mut style_names, &mut theme_names);
    append_palette_plugin_commands(&mut items, snapshot);
    append_palette_automations(&mut items, snapshot);
    append_palette_registry(&mut items, snapshot);
    append_palette_memory(&mut items, snapshot);
    append_palette_search(&mut items, snapshot);
    append_palette_notifications(&mut items, snapshot);
    append_palette_builtin_styles(&mut items, &style_names, &theme_names);
    items.sort_by_key(PaletteItem::section_order);
    items
}

fn fuzzy_match_end(haystack: &str, needle: &str) -> Option<usize> {
    let mut wanted = needle.chars().flat_map(char::to_lowercase);
    let Some(mut current) = wanted.next() else {
        return Some(0);
    };
    for (index, ch) in haystack.chars().flat_map(char::to_lowercase).enumerate() {
        if ch == current {
            let Some(next) = wanted.next() else {
                return Some(index);
            };
            current = next;
        }
    }
    None
}

fn fuzzy_match(haystack: &str, needle: &str) -> bool {
    fuzzy_match_end(haystack, needle).is_some()
}

/// Commands offered by the palette for a snapshot.
#[must_use]
pub fn palette_items(snapshot: &Value) -> Vec<PaletteItem> {
    palette_items_with_transparency(snapshot, Transparency::Opaque)
}

/// Commands offered by the palette, reflecting view state such as transparency.
#[must_use]
pub fn palette_items_for_view(snapshot: &Value, view: &ViewState) -> Vec<PaletteItem> {
    palette_items_with_transparency(
        snapshot,
        Transparency::from(view.display.transparent_background),
    )
}

fn palette_match_score(item: &PaletteItem, needle: &str, query: &str) -> Option<u32> {
    let label = item.label.to_lowercase();
    let id = item.id.to_lowercase();
    if label.contains(needle) || id.contains(needle) {
        return Some(0);
    }
    if let Some(end) = fuzzy_match_end(&label, query).or_else(|| fuzzy_match_end(&id, query)) {
        return Some(10 + u32::try_from(end).unwrap_or(u32::MAX - 10));
    }
    fuzzy_match(item.section().label(), query).then_some(100_000)
}

fn filter_palette(items: Vec<PaletteItem>, query: &str) -> Vec<PaletteItem> {
    let needle = query.to_lowercase();
    let mut scored: Vec<(PaletteItem, u32)> = items
        .into_iter()
        .filter_map(|item| palette_match_score(&item, &needle, query).map(|score| (item, score)))
        .collect();
    // Keep sections contiguous, but order sections by their best match so a
    // strong command match is not buried under a weaker session or section
    // name match. Within a section, direct label/id matches rank first.
    let mut section_best = [u32::MAX; PaletteSection::ALL.len()];
    for (item, score) in &scored {
        let order = item.section().order();
        if let Some(best) = section_best.get_mut(order) {
            *best = (*best).min(*score);
        }
    }
    scored.sort_by_key(|(item, score)| {
        let section = item.section();
        (
            section_best
                .get(section.order())
                .copied()
                .unwrap_or(u32::MAX),
            section.order(),
            *score,
        )
    });
    scored.into_iter().map(|(item, _)| item).collect()
}

/// One row rendered by the grouped palette modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaletteRow {
    Header(PaletteSection),
    Item(usize),
    OverflowAbove(usize),
    OverflowBelow(usize),
}

/// Group rows around the selected item in at most `max_rows` lines.
pub(crate) fn palette_rows(
    items: &[PaletteItem],
    selected: usize,
    max_rows: usize,
) -> Vec<PaletteRow> {
    if items.is_empty() {
        return Vec::new();
    }
    let mut full = Vec::with_capacity(items.len() + PaletteSection::ALL.len());
    let mut current = None;
    let mut selected_row = 0usize;
    for (index, item) in items.iter().enumerate() {
        let section = item.section();
        if current != Some(section) {
            full.push(PaletteRow::Header(section));
            current = Some(section);
        }
        if index == selected {
            selected_row = full.len();
        }
        full.push(PaletteRow::Item(index));
    }
    let max_rows = max_rows.max(1);
    if full.len() <= max_rows {
        return full;
    }
    let reserve = 2usize.min(max_rows.saturating_sub(1));
    let capacity = max_rows.saturating_sub(reserve).max(1);
    let start = if selected_row >= capacity {
        selected_row + 1 - capacity
    } else {
        0
    };
    let start = start.min(full.len().saturating_sub(capacity));
    let end = (start + capacity).min(full.len());
    let mut out = Vec::with_capacity(max_rows);
    if start > 0 {
        out.push(PaletteRow::OverflowAbove(start));
    }
    out.extend_from_slice(&full[start..end]);
    if end < full.len() {
        out.push(PaletteRow::OverflowBelow(full.len() - end));
    }
    out
}

/// Palette commands matching a fuzzy query, in display order.
#[must_use]
pub fn filtered_palette(snapshot: &Value, query: &str) -> Vec<PaletteItem> {
    filter_palette(palette_items(snapshot), query)
}

/// Palette commands matching a fuzzy query with view state reflected.
#[must_use]
pub fn filtered_palette_for_view(
    snapshot: &Value,
    query: &str,
    view: &ViewState,
) -> Vec<PaletteItem> {
    filter_palette(palette_items_for_view(snapshot, view), query)
}

/// Find ASCII tokens in a rendered buffer (for mouse hit testing).
#[must_use]
pub fn buffer_token_positions(buffer: &CellBuffer, token: &str) -> Vec<(usize, usize)> {
    let mut positions = Vec::new();
    for y in 0..buffer.height() {
        let row = buffer.row_text(y);
        if let Some(byte_index) = row.find(token) {
            let col = row[..byte_index].chars().count();
            positions.push((col, y));
        }
    }
    positions
}

/// Render a snapshot value into a plain cell buffer using the selected style.
#[must_use]
pub fn render_snapshot(snapshot: &Value, width: usize, height: usize, style: &str) -> CellBuffer {
    render_snapshot_themed(snapshot, width, height, style, style_theme(style), None)
}

/// Render a snapshot with an explicit theme and optional modal overlay.
#[must_use]
fn bundled_style_catalog() -> &'static crate::style::StyleCatalog {
    static CATALOG: std::sync::OnceLock<crate::style::StyleCatalog> = std::sync::OnceLock::new();
    CATALOG.get_or_init(crate::style::StyleCatalog::bundled)
}

fn bundled_theme_catalog() -> &'static ThemeCatalog {
    static CATALOG: std::sync::OnceLock<ThemeCatalog> = std::sync::OnceLock::new();
    CATALOG.get_or_init(ThemeCatalog::bundled)
}

#[must_use]
pub fn render_snapshot_themed(
    snapshot: &Value,
    width: usize,
    height: usize,
    style: &str,
    theme: &str,
    modal: Option<&str>,
) -> CellBuffer {
    let mut view = ViewState::with_modal(modal);
    view.style_spec = bundled_style_catalog()
        .get(style)
        .cloned()
        .unwrap_or_default();
    render_snapshot_view(snapshot, width, height, style, theme, &view)
}

/// Render a snapshot plus full interactive view state.
#[must_use]
fn resolve_snapshot_theme<'a>(theme: &str, view: &'a ViewState) -> Option<&'a Theme> {
    if let Some(theme) = view.theme_override.as_ref() {
        return Some(theme);
    }
    let catalog = bundled_theme_catalog();
    if let Ok(found) = catalog.get(theme) {
        return Some(found);
    }
    if let Ok(found) = catalog.get("ayu-dark") {
        return Some(found);
    }
    catalog.themes().first()
}

pub fn render_snapshot_view(
    snapshot: &Value,
    width: usize,
    height: usize,
    style: &str,
    theme: &str,
    view: &ViewState,
) -> CellBuffer {
    let Some(resolved) = resolve_snapshot_theme(theme, view) else {
        return CellBuffer::new(width, height);
    };
    let styled = (style == "pulse").then(|| resolved_style_theme(style, resolved));
    let resolved = styled.as_ref().unwrap_or(resolved);
    let mut regions = HitMap::default();
    let mut buffer =
        render_snapshot_base(snapshot, width, height, style, resolved, view, &mut regions);
    let env = RenderEnv {
        snapshot,
        theme: resolved,
        view,
        spec: &view.style_spec,
    };
    render_session_tab_hover_card(&mut buffer, &env, width, height);
    draw_modal(
        &mut buffer,
        snapshot,
        width,
        height,
        resolved,
        view,
        &mut regions,
    );
    draw_region_overlays(&mut buffer, snapshot, resolved, view);
    buffer
}

/// Render a snapshot and view state, returning the cell buffer and the
/// renderer's semantic hit map for pointer input.
#[must_use]
pub fn render_snapshot_view_frame(
    snapshot: &Value,
    width: usize,
    height: usize,
    style: &str,
    theme: &str,
    view: &ViewState,
) -> (CellBuffer, HitMap) {
    let Some(resolved) = resolve_snapshot_theme(theme, view) else {
        return (CellBuffer::new(width, height), HitMap::default());
    };
    let styled = (style == "pulse").then(|| resolved_style_theme(style, resolved));
    let resolved = styled.as_ref().unwrap_or(resolved);
    let mut regions = HitMap::default();
    let mut buffer =
        render_snapshot_base(snapshot, width, height, style, resolved, view, &mut regions);
    let env = RenderEnv {
        snapshot,
        theme: resolved,
        view,
        spec: &view.style_spec,
    };
    render_session_tab_hover_card(&mut buffer, &env, width, height);
    draw_modal(
        &mut buffer,
        snapshot,
        width,
        height,
        resolved,
        view,
        &mut regions,
    );
    draw_region_overlays(&mut buffer, snapshot, resolved, view);
    if let Some(selection) = view.selection {
        apply_selection_highlight(&mut buffer, selection, resolved, view.selection_clip.get());
    }
    (buffer, regions)
}

#[derive(Debug, Clone)]
struct Meta {
    title: String,
    model: String,
    effort: String,
    agent: String,
    branch: String,
    workspace: String,
    session_id: String,
    status_label: String,
    status_role: &'static str,
}

fn snapshot_meta(snapshot: &Value) -> Meta {
    let session = snapshot.get("session").unwrap_or(&Value::Null);
    let raw_status = text(snapshot, "status");
    let phase = snapshot
        .get("run_state")
        .and_then(|run| run.get("phase"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let status = match (raw_status, phase) {
        ("streaming", "waiting_model") => "waiting",
        ("streaming", "tool") => "tool",
        (other, _) => other,
    };
    let paused = snapshot
        .get("paused")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let status_label = if paused {
        "Paused"
    } else {
        match status {
            "streaming" => "Streaming",
            "waiting" => "Waiting",
            "tool" => "Tool",
            "permission" => "Permission",
            "interrupted" => "Interrupted",
            "idle" => "Idle",
            "stopped" => "Stopped",
            "error" => "Fail",
            _ => "Complete",
        }
    };
    let status_role = if paused {
        "warning"
    } else {
        match status {
            "streaming" | "tool" => "accent",
            "waiting" | "permission" => "warning",
            "error" | "stopped" | "interrupted" => "danger",
            "idle" => "muted",
            _ => "success",
        }
    };
    let title = text(session, "title");
    let model = text(session, "model");
    let agent_raw = text(session, "agent");
    let agent = match agent_raw {
        "implementer" | "" => "build",
        other => other,
    };
    let effort = snapshot
        .get("effort")
        .and_then(|effort| effort.get("level"))
        .and_then(Value::as_str)
        .filter(|level| !level.is_empty() && *level != "default")
        .or_else(|| session.get("effort").and_then(Value::as_str))
        .unwrap_or("default");
    Meta {
        title: if title.is_empty() {
            String::from("New session")
        } else {
            title.to_owned()
        },
        model: if model.is_empty() {
            String::from("default")
        } else {
            model.to_owned()
        },
        effort: effort.to_owned(),
        agent: agent.to_owned(),
        branch: text(session, "branch").to_owned(),
        workspace: snapshot
            .get("workspace")
            .and_then(|workspace| workspace.get("name").or(Some(workspace)))
            .and_then(Value::as_str)
            .unwrap_or("replen-workspace")
            .to_owned(),
        session_id: text(session, "id").to_owned(),
        status_label: status_label.to_owned(),
        status_role,
    }
}

struct Layout {
    content_y: usize,
    rail: bool,
    rail_w: usize,
    sidebar: bool,
    sidebar_w: usize,
    inspector: bool,
    inspector_x: usize,
    inspector_w: usize,
    col_x: usize,
    col_w: usize,
}

fn compute_layout(spec: &StyleSpec, view: &ViewState, width: usize) -> Layout {
    let rail = spec.navigation == Navigation::LeftRail
        && spec.sidebar.is_on()
        && spec.sidebar_style == SidebarStyle::Rail
        && view.display.sidebar_visible
        && width >= spec.sidebar_min_width;
    let narrow_rail = spec.navigation == Navigation::LeftRail && !rail;
    // One row below the header holds this workspace's open session tabs.
    let content_y = (if narrow_rail { 3 } else { spec.header_height() }) + 1;
    let inspector = rail && spec.inspector.is_on() && width >= 118;
    let inspector_w = if inspector {
        spec.inspector_width
            .min(width.saturating_sub(spec.sidebar_width + 40))
    } else {
        0
    };
    let inspector = inspector && inspector_w >= 20;
    let inspector_x = width.saturating_sub(inspector_w);
    let rail_w = if rail { spec.sidebar_width } else { 0 };
    let sidebar = !rail
        && spec.sidebar.is_on()
        && spec.sidebar_style != SidebarStyle::None
        && view.display.sidebar_visible
        && width >= spec.sidebar_min_width;
    let sidebar_w = if sidebar { spec.sidebar_width } else { 0 };
    let (center_x, center_w) = if rail {
        (
            rail_w,
            width
                .saturating_sub(rail_w)
                .saturating_sub(if inspector { inspector_w } else { 0 }),
        )
    } else if sidebar {
        (sidebar_w + 1, width.saturating_sub(sidebar_w + 1))
    } else {
        (0, width)
    };
    let (col_x, col_w) = if spec.content_width > 0 {
        let max_col = center_w.saturating_sub(2);
        let col_w = spec.content_width.min(max_col).max(30.min(center_w));
        (center_x + center_w.saturating_sub(col_w) / 2, col_w)
    } else {
        (center_x + 1, center_w.saturating_sub(2).max(1))
    };
    Layout {
        content_y,
        rail,
        rail_w,
        sidebar,
        sidebar_w,
        inspector,
        inspector_x,
        inspector_w,
        col_x,
        col_w,
    }
}

/// Main content rectangle for a non-conversation view, mirroring the frame layout.
#[must_use]
pub fn content_area(spec: &StyleSpec, view: &ViewState, width: usize, height: usize) -> Rect {
    let layout = compute_layout(spec, view, width);
    let content_h = height.saturating_sub(layout.content_y).saturating_sub(1);
    Rect::new(layout.col_x, layout.content_y, layout.col_w, content_h)
}

fn style_theme_role(theme: &Theme, role: &str) -> Style {
    fg(theme, role)
}

fn status_style(theme: &Theme, meta: &Meta) -> Style {
    style_theme_role(theme, meta.status_role).bold()
}

const fn tab_hint(spec: &StyleSpec) -> &'static str {
    match spec.tabs {
        TabStyle::Numbered => "Alt-1..9 view  Ctrl-Tab next  Ctrl-P cmd",
        TabStyle::Underline => "Alt-1..9 view  Ctrl-Tab next  Ctrl-P cmds",
        _ => "Alt-1..9 view  Ctrl-Tab next  Ctrl-P commands",
    }
}

struct RenderEnv<'a> {
    snapshot: &'a Value,
    theme: &'a Theme,
    view: &'a ViewState,
    spec: &'a StyleSpec,
}

struct TopTabCell<'a> {
    buffer: &'a mut CellBuffer,
    theme: &'a Theme,
    style: TabStyle,
    x: usize,
    y: usize,
    available: usize,
}

fn top_tab_label(style: TabStyle, index: usize, tab: &crate::tabs::StripTab) -> String {
    match style {
        TabStyle::Numbered => tab.count.map_or_else(
            || format!(" {} {} ", index + 1, tab.upper),
            |count| format!(" {} {} {} ", index + 1, tab.upper, count),
        ),
        TabStyle::Pills => tab.count.map_or_else(
            || format!(" {} ", tab.label),
            |count| format!(" {} {} ", tab.label, count),
        ),
        _ => tab.count.map_or_else(
            || tab.label.clone(),
            |count| format!("{} {count}", tab.label),
        ),
    }
}

fn draw_numbered_top_tab(
    cell: &mut TopTabCell<'_>,
    index: usize,
    tab: &crate::tabs::StripTab,
    active: TabActive,
    label: &str,
) {
    let theme = cell.theme;
    let buffer = &mut *cell.buffer;
    let (x, y, available) = (cell.x, cell.y, cell.available);
    let (style, count_style) = if active.is_active() {
        (
            solid(theme, "accent", "bg").bold(),
            solid(theme, "accent", "bg").bold(),
        )
    } else {
        (fg(theme, "muted"), fg(theme, "warning").bold())
    };
    if let Some(count) = tab.count {
        let base = format!(" {} {}", (index + 1), tab.upper);
        write(buffer, x, y, &base, available - x, style);
        let off = text_width(&base);
        write(
            buffer,
            x + off,
            y,
            &format!(" {count} "),
            available.saturating_sub(x + off),
            count_style,
        );
    } else {
        write(buffer, x, y, label, available - x, style);
    }
}

fn draw_pills_top_tab(
    cell: &mut TopTabCell<'_>,
    tab: &crate::tabs::StripTab,
    active: TabActive,
    label: &str,
    total: usize,
) {
    let theme = cell.theme;
    let buffer = &mut *cell.buffer;
    let (x, y, available) = (cell.x, cell.y, cell.available);
    let bg = if active.is_active() {
        "accent"
    } else {
        "surface-raised"
    };
    let fg_role = if active.is_active() { "bg" } else { "text" };
    fill(
        buffer,
        Rect::new(x, y, total, 1),
        solid(
            theme,
            if active.is_active() {
                "accent"
            } else {
                "surface-raised"
            },
            if active.is_active() { "bg" } else { "text" },
        ),
    );
    if let Some(count) = tab.count {
        let base = format!(" {} ", tab.label);
        write(
            buffer,
            x,
            y,
            &base,
            available - x,
            solid(theme, bg, fg_role).bold(),
        );
        let off = text_width(&base);
        let count_role = if active.is_active() { "bg" } else { "accent" };
        write(
            buffer,
            x + off,
            y,
            &format!("{count} "),
            available.saturating_sub(x + off),
            solid(theme, bg, count_role).bold(),
        );
    } else {
        write(
            buffer,
            x,
            y,
            label,
            available - x,
            solid(theme, bg, fg_role).bold(),
        );
    }
}

fn draw_counted_top_tab(
    cell: &mut TopTabCell<'_>,
    tab: &crate::tabs::StripTab,
    style: Style,
    count_style: Style,
    label: &str,
) {
    let buffer = &mut *cell.buffer;
    let (x, y, available) = (cell.x, cell.y, cell.available);
    if let Some(count) = tab.count {
        write(buffer, x, y, &tab.label, available - x, style);
        write(
            buffer,
            x + text_width(&tab.label) + 1,
            y,
            &count.to_string(),
            available.saturating_sub(x + text_width(&tab.label) + 1),
            count_style,
        );
    } else {
        write(buffer, x, y, label, available - x, style);
    }
}

fn draw_underline_top_tab(
    cell: &mut TopTabCell<'_>,
    tab: &crate::tabs::StripTab,
    active: TabActive,
    label: &str,
) {
    let theme = cell.theme;
    let (style, count_style) = if active.is_active() {
        (fg(theme, "accent").bold(), fg(theme, "accent").bold())
    } else {
        (fg(theme, "muted"), fg(theme, "faint"))
    };
    draw_counted_top_tab(cell, tab, style, count_style, label);
}

fn draw_inline_top_tab(
    cell: &mut TopTabCell<'_>,
    tab: &crate::tabs::StripTab,
    active: TabActive,
    label: &str,
    total: usize,
) {
    let theme = cell.theme;
    let buffer = &mut *cell.buffer;
    let (x, y) = (cell.x, cell.y);
    if active.is_active() {
        fill(
            buffer,
            Rect::new(x, y, total, 1),
            solid(theme, "surface-raised", "text"),
        );
    }
    let (style, count_style) = if active.is_active() {
        (
            solid(theme, "surface-raised", "text").bold(),
            solid(theme, "surface-raised", "accent").bold(),
        )
    } else {
        (fg(theme, "muted"), fg(theme, "faint"))
    };
    draw_counted_top_tab(cell, tab, style, count_style, label);
}

fn draw_top_tab(
    cell: &mut TopTabCell<'_>,
    index: usize,
    tab: &crate::tabs::StripTab,
    active: TabActive,
    label: &str,
    total: usize,
) {
    match cell.style {
        TabStyle::Numbered => draw_numbered_top_tab(cell, index, tab, active, label),
        TabStyle::Pills => draw_pills_top_tab(cell, tab, active, label, total),
        TabStyle::Underline => draw_underline_top_tab(cell, tab, active, label),
        _ => draw_inline_top_tab(cell, tab, active, label, total),
    }
}

fn render_top_tabs(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    y: usize,
    width: usize,
    regions: &mut HitMap,
) -> (usize, usize) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    if spec.tabs == TabStyle::Rail {
        return (0, 0);
    }
    let row_style = match spec.tabs {
        TabStyle::Numbered => widget_surface(
            theme,
            Transparency::from(view.display.transparent_background),
            "surface",
            "muted",
        ),
        _ => widget_surface(
            theme,
            Transparency::from(view.display.transparent_background),
            "bg",
            "muted",
        ),
    };
    fill(buffer, Rect::new(0, y, width, 1), row_style);
    let hint = tab_hint(spec);
    let hint_w = text_width(hint);
    let gap = match spec.tabs {
        TabStyle::Numbered => 0usize,
        TabStyle::Underline => 2usize,
        _ => 1usize,
    };
    let tabs = crate::tabs::strip_tabs(snapshot);
    let active_target = view.active_target();
    let mut tabs_total = usize::from(spec.tabs != TabStyle::Numbered);
    for (index, tab) in tabs.iter().enumerate() {
        tabs_total += text_width(&top_tab_label(spec.tabs, index, tab)) + gap;
    }
    let hint_start = if width > tabs_total + hint_w + 4 {
        width.saturating_sub(hint_w + 2)
    } else {
        width
    };
    if hint_start < width {
        write_ellipsis(
            buffer,
            hint_start,
            y,
            hint,
            width - hint_start,
            fg(theme, "faint"),
        );
    }
    let mut x = usize::from(spec.tabs != TabStyle::Numbered);
    let available = hint_start.saturating_sub(1);
    let mut active_span = (0usize, 0usize);
    for (index, tab) in tabs.iter().enumerate() {
        let active = TabActive::from(tab.target == active_target);
        let label = top_tab_label(spec.tabs, index, tab);
        let needed = text_width(&label) + gap;
        if x + needed > available {
            if x < available {
                write(buffer, x, y, "…", available - x, fg(theme, "faint"));
            }
            break;
        }
        let start = x;
        let total = text_width(&label);
        let mut cell = TopTabCell {
            buffer,
            theme,
            style: spec.tabs,
            x,
            y,
            available,
        };
        draw_top_tab(&mut cell, index, tab, active, &label, total);
        if active.is_active() {
            active_span = (start, start + total);
        }
        regions.push(
            format!("tab:{index}"),
            Rect::new(
                start.min(width),
                y,
                total.min(width.saturating_sub(start)),
                1,
            ),
        );
        x += total + gap;
    }
    active_span.1 = active_span.1.min(width);
    active_span
}

fn workspace_path(snapshot: &Value) -> String {
    snapshot
        .get("workspace")
        .and_then(|workspace| workspace.get("path").or(Some(workspace)))
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .unwrap_or("replen-workspace")
        .to_owned()
}

fn open_session_items(snapshot: &Value) -> &[Value] {
    snapshot
        .get("open_sessions")
        .and_then(Value::as_array)
        .or_else(|| snapshot.get("sessions").and_then(Value::as_array))
        .map_or(&[][..], Vec::as_slice)
}

fn marquee_text(title: &str, max_width: usize, offset: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if width_of_text(title) <= max_width || offset == 0 {
        return clip_ellipsis(title, max_width);
    }
    let looped = format!("{title} · ");
    let total = width_of_text(&looped).max(1);
    let cursor = offset % total;
    let mut consumed = 0usize;
    let mut iter = looped.chars().peekable();
    while let Some(ch) = iter.peek().copied() {
        let cw = unicode_width::UnicodeWidthChar::width(ch)
            .unwrap_or(1)
            .max(1);
        if consumed + cw > cursor {
            break;
        }
        consumed += cw;
        iter.next();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in iter {
        let cw = unicode_width::UnicodeWidthChar::width(ch)
            .unwrap_or(1)
            .max(1);
        if used + cw > max_width {
            break;
        }
        out.push(ch);
        used += cw;
    }
    if width_of_text(&out) < max_width {
        let mut extra = looped.chars();
        while used < max_width {
            let Some(ch) = extra.next() else { break };
            let cw = unicode_width::UnicodeWidthChar::width(ch)
                .unwrap_or(1)
                .max(1);
            if used + cw > max_width {
                break;
            }
            out.push(ch);
            used += cw;
        }
    }
    out
}

fn hovered_session_id(view: &ViewState) -> Option<&str> {
    let hovered = view.hovered.as_deref()?;
    hovered
        .strip_prefix("session-close:")
        .or_else(|| hovered.strip_prefix("session:"))
        .filter(|id| *id != "new")
}

fn status_priority(status: &str) -> u8 {
    match status {
        "error" | "stopped" | "interrupted" => 0,
        "permission" => 1,
        "streaming" | "tool" => 2,
        "waiting" => 3,
        "idle" => 4,
        _ => 5,
    }
}

fn session_status_glyph(status: &str) -> &'static str {
    match status {
        "error" | "stopped" | "interrupted" => "!",
        "permission" => "?",
        "streaming" | "tool" => ">",
        "waiting" => "~",
        "idle" => ".",
        _ => "+",
    }
}

fn presentation_order(items: &[Value], order: SessionTabOrder) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..items.len()).collect();
    match order {
        SessionTabOrder::Canonical => {}
        SessionTabOrder::Reverse => indices.reverse(),
        SessionTabOrder::StatusFirst => {
            indices.sort_by_key(|&index| (status_priority(text(&items[index], "status")), index));
        }
    }
    indices
}

fn placeholder(name: &str) -> String {
    format!("{{{name}}}")
}

fn session_tab_label(item: &Value, one_based_index: usize, spec: &SessionTabsSpec) -> String {
    let title = item
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Session");
    let status = text(item, "status");
    let index_token = placeholder("index");
    let status_token = placeholder("status");
    let title_token = placeholder("title");
    let mut label = spec
        .title_template
        .replace(&index_token, &one_based_index.to_string())
        .replace(&status_token, session_status_glyph(status))
        .replace(&title_token, title);
    if spec.show_index && !spec.title_template.contains(&index_token) {
        label = format!("{one_based_index} {label}");
    }
    if spec.show_status && !spec.title_template.contains(&status_token) {
        label = format!("{} {label}", session_status_glyph(status));
    }
    label
}

fn session_tab_layout(
    items: &[Value],
    active: Option<usize>,
    width: usize,
    spec: &SessionTabsSpec,
    window_start: usize,
) -> (usize, usize, usize, Vec<(usize, usize)>) {
    let cell_w = spec.width.clamp(12, 32);
    let gap = spec.gap.min(2);
    let usable = width.saturating_sub(7);
    let count = items.len();
    if count == 0 || usable < cell_w + 6 {
        return (0, count, 0, Vec::new());
    }
    let order = presentation_order(items, spec.order);
    let active_position = active
        .and_then(|index| order.iter().position(|&item| item == index))
        .unwrap_or(0);
    let mut capacity = ((usable + gap) / (cell_w + gap)).max(1).min(count);
    let mut start = window_start.min(count.saturating_sub(capacity));
    for _ in 0..4 {
        let after = count.saturating_sub(start + capacity.min(count - start));
        let marker_w = if start > 0 {
            width_of_text(&format!("\u{2039}{start}")) + 1
        } else {
            0
        } + if after > 0 {
            width_of_text(&format!(" {after}\u{203a}")) + 1
        } else {
            0
        };
        let budget = usable.saturating_sub(marker_w);
        let next_capacity = ((budget + gap) / (cell_w + gap)).max(1).min(count);
        if next_capacity >= capacity {
            capacity = next_capacity;
            break;
        }
        capacity = next_capacity;
        if active_position < start {
            start = active_position;
        } else if active_position >= start + capacity {
            start = active_position + 1 - capacity;
        }
        start = start.min(count.saturating_sub(capacity));
    }
    if active_position < start {
        start = active_position;
    } else if active_position >= start + capacity {
        start = active_position + 1 - capacity;
    }
    start = start.min(count.saturating_sub(capacity));
    if spec.selection == SessionTabSelection::Center {
        start = active_position
            .saturating_sub(capacity / 2)
            .min(count.saturating_sub(capacity));
    }
    let visible = capacity.min(count - start).max(1);
    let before = start;
    let after = count.saturating_sub(start + visible);
    let slots = order
        .into_iter()
        .skip(start)
        .take(visible)
        .map(|index| (index, cell_w))
        .collect();
    (before, after, start, slots)
}

fn session_tab_slot_x(
    items: &[Value],
    active: Option<usize>,
    width: usize,
    spec: &SessionTabsSpec,
    start: usize,
    target_id: &str,
) -> Option<(usize, usize)> {
    let (before, _, _, slots) = session_tab_layout(items, active, width, spec, start);
    let mut x = 1usize;
    if before > 0 {
        x += width_of_text(&format!("\u{2039}{before}")) + 1;
    }
    for (index, slot_w) in slots {
        let item = items.get(index)?;
        if item.get("id").and_then(Value::as_str) == Some(target_id) {
            return Some((x, slot_w));
        }
        x += slot_w + spec.gap.min(2);
    }
    None
}

/// Cycle width for the active overflowing session tab title, if any.
///
/// Hovering no longer drives a marquee: a hovered tab opens the rich card.
#[must_use]
pub fn session_tab_marquee_target(
    snapshot: &Value,
    view: &ViewState,
    width: usize,
) -> Option<(String, usize)> {
    let items = open_session_items(snapshot);
    if items.is_empty() {
        return None;
    }
    let active = items
        .iter()
        .position(|item| item.get("active").and_then(Value::as_bool) == Some(true))?;
    let target_id = items
        .get(active)
        .and_then(|item| item.get("id").and_then(Value::as_str))?;
    let (_, _, start, slots) = session_tab_layout(
        items,
        Some(active),
        width,
        &view.session_tabs,
        view.session_tab_start.get(),
    );
    for (index, slot) in slots {
        if index != active {
            continue;
        }
        let item = &items[index];
        let label = session_tab_label(item, index + 1, &view.session_tabs);
        let available = slot.saturating_sub(2);
        if width_of_text(&label) > available {
            return Some((target_id.to_owned(), width_of_text(&label) + 3));
        }
    }
    let _ = start;
    None
}

/// Cycle width for the active overflowing session tab title, if any.
#[must_use]
pub fn session_tab_marquee_cycle(
    snapshot: &Value,
    view: &ViewState,
    width: usize,
) -> Option<usize> {
    session_tab_marquee_target(snapshot, view, width).map(|(_, cycle)| cycle)
}

fn width_of_text(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

fn session_tab_style(
    theme: &Theme,
    spec: &StyleSpec,
    active: TabActive,
    hovered: TabHovered,
) -> Style {
    let pulse = spec.name == "pulse";
    if active.is_active() {
        if pulse {
            solid(theme, "surface-raised", "accent").bold()
        } else {
            solid(theme, "accent", "bg").bold()
        }
    } else if hovered.is_hovered() {
        solid(theme, "selection", "text")
    } else if pulse {
        solid(theme, "surface", "muted")
    } else {
        solid(theme, "bg", "text")
    }
}

fn session_tab_text(label: &str, title_w: usize, active: TabActive, marquee_tick: usize) -> String {
    if width_of_text(label) > title_w && active.is_active() && marquee_tick > 0 {
        marquee_text(label, title_w, marquee_tick)
    } else {
        clip_ellipsis(label, title_w)
    }
}

fn render_workspace_session_tabs(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    y: usize,
    width: usize,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    if y >= buffer.height() {
        return;
    }
    let row_style = solid(theme, "surface", "muted");
    fill(buffer, Rect::new(0, y, width, 1), row_style);
    let items = open_session_items(snapshot);
    let active = items
        .iter()
        .position(|item| item.get("active").and_then(Value::as_bool) == Some(true));
    let hovered_id = hovered_session_id(view).map(str::to_owned);
    let tab_spec = &view.session_tabs;
    let (before, after, start, slots) =
        session_tab_layout(items, active, width, tab_spec, view.session_tab_start.get());
    view.session_tab_start.set(start);
    let mut x = 1usize;
    if before > 0 {
        let marker = format!("\u{2039}{before}");
        let marker_w = text_width(&marker);
        if x + marker_w < width {
            write_strip(
                buffer,
                x,
                y,
                &marker,
                marker_w,
                solid(theme, "surface", "muted"),
            );
            regions.push("session:tab_prev", Rect::new(x, y, marker_w, 1));
            x += marker_w + 1;
        }
    }
    for (index, slot_w) in slots {
        let Some(item) = items.get(index) else {
            continue;
        };
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        if x + slot_w > width.saturating_sub(1) {
            break;
        }
        let is_active = TabActive::from(active == Some(index));
        let hovered = TabHovered::from(hovered_id.as_deref() == Some(id));
        let style = session_tab_style(theme, spec, is_active, hovered);
        fill(buffer, Rect::new(x, y, slot_w, 1), style);
        let title_w = slot_w
            .saturating_sub(if hovered.is_hovered() { 3 } else { 2 })
            .max(1);
        let label = session_tab_label(item, index + 1, tab_spec);
        let rendered = session_tab_text(&label, title_w, is_active, view.marquee_tick);
        write(buffer, x + 1, y, &rendered, title_w, style);
        regions.push(format!("session:{id}"), Rect::new(x, y, slot_w, 1));
        if hovered.is_hovered() && slot_w >= 3 {
            let close_x = x + slot_w.saturating_sub(2);
            write(buffer, close_x, y, "\u{2715}", 1, fg(theme, "text").bold());
            regions.push(format!("session-close:{id}"), Rect::new(close_x, y, 1, 1));
        }
        x += slot_w + tab_spec.gap.min(2);
    }
    if after > 0 {
        let marker = format!(" {after}\u{203a}");
        let marker_w = text_width(&marker);
        if x + marker_w + 6 < width {
            write_strip(
                buffer,
                x,
                y,
                &marker,
                marker_w,
                solid(theme, "surface", "muted"),
            );
            regions.push("session:tab_next", Rect::new(x, y, marker_w, 1));
            x += marker_w + 1;
        }
    }
    if x + 6 < width {
        let label = " + new ";
        let label_w = text_width(label);
        write_strip(
            buffer,
            x,
            y,
            label,
            label_w,
            solid(theme, "selection", "text"),
        );
        regions.push("session:new", Rect::new(x, y, label_w, 1));
    }
}

fn session_tab_row(spec: &StyleSpec) -> usize {
    if spec.navigation == Navigation::LeftRail && spec.header == HeaderStyle::Fields {
        3
    } else {
        spec.header_height()
    }
}

fn hover_card_value(snapshot: &Value, item: &Value, field: &str, workspace: &str) -> String {
    match field {
        "id" => text(item, "id").to_owned(),
        "status" => {
            let status = text(item, "status");
            if status.is_empty() {
                String::from("unknown")
            } else {
                status.to_owned()
            }
        }
        "workspace" => item
            .get("workspace")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .unwrap_or(workspace)
            .to_owned(),
        "branch" => text(item, "branch").to_owned(),
        "model" => text(item, "model").to_owned(),
        "agent" => text(item, "agent").to_owned(),
        "cells" => item
            .get("cells")
            .and_then(Value::as_u64)
            .map_or_else(String::new, |cells| cells.to_string()),
        "context" => {
            let context = item.get("context").unwrap_or(&Value::Null);
            let hint = text(item, "model");
            let used = context.get("used").and_then(numeric_value);
            let window = context_window_for(snapshot, context, (!hint.is_empty()).then_some(hint));
            let percent =
                context_percent_value(snapshot, context, (!hint.is_empty()).then_some(hint));
            match (used, window) {
                (Some(used), Some(window)) if window > 0 => percent.map_or_else(
                    || format!("{used} / {window} tokens"),
                    |percent| format!("{used} / {window} tokens ({percent}%)"),
                ),
                (None, Some(window)) if window > 0 => percent.map_or_else(
                    || format!("? / {window} tokens"),
                    |percent| format!("? / {window} tokens ({percent}%)"),
                ),
                (Some(used), _) => format!("{used} tokens"),
                _ => String::from("not measured"),
            }
        }
        _ => String::new(),
    }
}

fn hover_card_field_rows(
    snapshot: &Value,
    item: &Value,
    fields: &[String],
    workspace: &str,
    inner_w: usize,
) -> Vec<String> {
    let mut field_rows: Vec<String> = Vec::new();
    for field in fields {
        if !HOVER_CARD_FIELDS.contains(&field.as_str()) {
            continue;
        }
        let value = hover_card_value(snapshot, item, field, workspace);
        if value.is_empty() {
            continue;
        }
        let label = if field == "id" {
            String::from("id")
        } else {
            field.clone()
        };
        let prefix = format!("{label}: ");
        let avail = inner_w.saturating_sub(text_width(&prefix));
        let mut lines = wrap(&value, avail.max(1)).into_iter();
        if let Some(first) = lines.next() {
            field_rows.push(format!("{prefix}{first}"));
            for continuation in lines {
                field_rows.push(format!("{}{continuation}", " ".repeat(text_width(&prefix))));
            }
        }
    }
    field_rows
}

fn draw_hover_card(
    buffer: &mut CellBuffer,
    theme: &Theme,
    card_x: usize,
    y: usize,
    card_w: usize,
    inner_w: usize,
    rows: &[(String, Style)],
) {
    let card_h = rows.len() + 2;
    let border = solid(theme, "surface-raised", "border");
    let surface = solid(theme, "surface-raised", "text");
    fill(
        buffer,
        Rect::new(card_x, y, card_w, card_h),
        solid(theme, "surface-raised", "text"),
    );
    let horizontal = "-".repeat(card_w.saturating_sub(2));
    write(
        buffer,
        card_x,
        y,
        &format!("+{horizontal}+"),
        card_w,
        border,
    );
    for (offset, (line, style)) in rows.iter().enumerate() {
        let row = y + 1 + offset;
        write(buffer, card_x, row, "|", 1, border);
        write(buffer, card_x + 1, row, " ", 1, surface);
        write(buffer, card_x + 2, row, line, inner_w, *style);
        let used = text_width(line).min(inner_w);
        let pad = inner_w.saturating_sub(used) + 1;
        fill(
            buffer,
            Rect::new(card_x + 2 + used, row, pad, 1),
            solid(theme, "surface-raised", "muted"),
        );
        write(
            buffer,
            card_x + card_w.saturating_sub(1),
            row,
            "|",
            1,
            border,
        );
    }
    let bottom = y + card_h.saturating_sub(1);
    write(
        buffer,
        card_x,
        bottom,
        &format!("+{horizontal}+"),
        card_w,
        border,
    );
}

/// Draw the rich full-title hover card beneath a hovered session tab.
///
/// The card is an overlay with no hit region, so it can never steal clicks
/// from tabs, the close button or content underneath.
fn hover_card_rows(
    snapshot: &Value,
    item: &Value,
    fields: &[String],
    workspace: &str,
    inner_w: usize,
    available_rows: usize,
    theme: &Theme,
) -> Vec<(String, Style)> {
    let title = item
        .get("title")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("Session");
    let title_lines: Vec<String> = wrap(title, inner_w)
        .into_iter()
        .map(|line| line.trim_end().to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    let field_rows = hover_card_field_rows(snapshot, item, fields, workspace, inner_w);
    let title_style = solid(theme, "surface-raised", "text").bold();
    let field_style = solid(theme, "surface-raised", "muted");
    let mut rows: Vec<(String, Style)> = Vec::new();
    for line in title_lines.into_iter().take(available_rows) {
        rows.push((line, title_style));
    }
    for line in field_rows {
        if rows.len() >= available_rows {
            break;
        }
        rows.push((line, field_style));
    }
    rows
}

fn render_session_tab_hover_card(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    width: usize,
    height: usize,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    if view.display.hover_suppressed
        || view.modal.is_some()
        || view.kernel_popup.is_some()
        || view.picker.is_some()
        || view.theme_editor.is_some()
    {
        return;
    }
    let hover_spec = &view.session_tabs.hover_card;
    if !hover_spec.enabled {
        return;
    }
    let Some(hovered_id) = hovered_session_id(view) else {
        return;
    };
    let items = open_session_items(snapshot);
    let Some(item) = items
        .iter()
        .find(|item| item.get("id").and_then(Value::as_str) == Some(hovered_id))
    else {
        return;
    };
    let active = items
        .iter()
        .position(|entry| entry.get("active").and_then(Value::as_bool) == Some(true));
    let tab_spec = &view.session_tabs;
    let Some((slot_x, _slot_w)) = session_tab_slot_x(
        items,
        active,
        width,
        tab_spec,
        view.session_tab_start.get(),
        hovered_id,
    ) else {
        return;
    };
    let y = session_tab_row(spec).saturating_add(1);
    if y + 3 >= height || width < 24 {
        return;
    }
    let card_w = hover_spec
        .max_width
        .clamp(24, 80)
        .min(width.saturating_sub(2))
        .max(24);
    if card_w > width {
        return;
    }
    let inner_w = card_w.saturating_sub(4).max(8);
    let card_x = slot_x.min(width.saturating_sub(card_w));
    let workspace = snapshot
        .get("workspace")
        .and_then(|value| value.get("path").or(Some(value)))
        .and_then(Value::as_str)
        .unwrap_or("");
    let available_rows = height.saturating_sub(y + 2);
    let rows = hover_card_rows(
        snapshot,
        item,
        &hover_spec.fields,
        workspace,
        inner_w,
        available_rows,
        theme,
    );
    if rows.is_empty() {
        return;
    }
    draw_hover_card(buffer, theme, card_x, y, card_w, inner_w, &rows);
}

fn render_pulse_header(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    width: usize,
    regions: &mut HitMap,
    show_workspace: ShowWorkspace,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec: _,
    } = env;
    let meta = snapshot_meta(snapshot);
    let bar = widget_surface(
        theme,
        Transparency::from(view.display.transparent_background),
        "bg",
        "muted",
    );
    fill(buffer, Rect::new(0, 1, width, 1), bar);
    let mark = "\u{03bb}";
    write(buffer, 1, 0, mark, 1, fg(theme, "accent").bold());
    write(buffer, 3, 0, "replen", 6, fg(theme, "text").bold());
    write(buffer, 9, 0, " ", 1, fg(theme, "faint"));
    write(buffer, 10, 0, "/", 1, fg(theme, "faint"));
    let status = format!("\u{25cf} {}", meta.status_label);
    let status_w = text_width(&status);
    let status_x = width.saturating_sub(status_w + 2);
    write(
        buffer,
        status_x,
        0,
        &status,
        status_w,
        status_style(theme, &meta),
    );
    let ctx_label = context_usage_label(snapshot);
    let mut right = format!("{}  ctx {}", meta.model, ctx_label);
    if let Some(money) = budget_money_label_in(snapshot, view.currency.as_deref()) {
        let _ = write!(right, " · {money}");
    }
    if let Some(subagents) = snapshot.get("subagents").and_then(Value::as_array)
        && !subagents.is_empty()
    {
        let _ = write!(right, "  {} agents", subagents.len());
    }
    let right_limit = status_x.saturating_sub(2);
    let left_end = 12usize;
    let mut left = String::new();
    if show_workspace.is_shown() {
        left.push(' ');
        left.push_str(&meta.workspace);
        if !meta.branch.is_empty() {
            left.push_str(" git:");
            left.push_str(&meta.branch);
        }
    } else {
        left.push_str(" harness");
    }
    let right_room = right_limit.saturating_sub(left_end + 24);
    let right_shown = clip_ellipsis(&right, right_room);
    let right_w = text_width(&right_shown);
    let left_room = right_limit
        .saturating_sub(left_end + right_w + if right_w > 0 { 3 } else { 0 })
        .max(8);
    let left_text = clip_ellipsis(&left, left_room);
    write(
        buffer,
        left_end,
        0,
        &left_text,
        right_limit.saturating_sub(left_end),
        fg(theme, "muted"),
    );
    if right_w > 0 {
        let right_x = right_limit.saturating_sub(right_w);
        if right_x > left_end + text_width(&left_text) + 1 {
            write(
                buffer,
                right_x,
                0,
                &right_shown,
                right_w,
                fg(theme, "faint"),
            );
        }
    }
    let _ = render_top_tabs(buffer, env, 1, width, regions);
    rule(buffer, 0, 2, width, '\u{2500}', fg(theme, "border"));
}

fn render_ayu_header(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    width: usize,
    regions: &mut HitMap,
    show_workspace: ShowWorkspace,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    let meta = snapshot_meta(snapshot);
    let glyphs = spec.glyphs();
    let bar = widget_surface(
        theme,
        Transparency::from(view.display.transparent_background),
        "surface",
        "text",
    );
    fill(buffer, Rect::new(0, 0, width, 1), bar);
    let status = format!("● {}", meta.status_label);
    let status_w = text_width(&status);
    let left_budget = width.saturating_sub(status_w + 3);
    let brand_owned = format!("{} replen / harness", glyphs.brand);
    let brand = brand_owned.as_str();
    let full = format!("{brand}  {}  ⑂ {}", meta.workspace, meta.branch);
    let mid = format!("{brand}  ⑂ {}", meta.branch);
    let compact = brand.to_owned();
    let left = if !show_workspace.is_shown() {
        compact
    } else if text_width(&full) <= left_budget {
        full
    } else if text_width(&mid) <= left_budget {
        mid
    } else {
        compact
    };
    let brand_end = brand.len().min(left.len());
    write(
        buffer,
        1,
        0,
        &left[..brand_end],
        left_budget,
        fg(theme, "accent").bold(),
    );
    if left.len() > brand_end {
        write(
            buffer,
            1 + brand_end,
            0,
            &left[brand_end..],
            left_budget.saturating_sub(brand_end),
            fg(theme, "text").bold(),
        );
    }
    let status_x = width.saturating_sub(status_w + 2);
    write(
        buffer,
        status_x,
        0,
        &status,
        status_w,
        status_style(theme, &meta),
    );
    let (active_start, active_end) = render_top_tabs(buffer, env, 1, width, regions);
    if let Some(ch) = spec.divider_char() {
        rule(buffer, 0, 2, width, ch, fg(theme, "border"));
        if active_end > active_start && spec.tabs == TabStyle::Underline {
            rule(
                buffer,
                active_start,
                2,
                active_end - active_start,
                ch,
                fg(theme, "accent"),
            );
        }
    }
}

fn render_paper_header(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    width: usize,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    let meta = snapshot_meta(snapshot);
    let bg = widget_surface(
        theme,
        Transparency::from(view.display.transparent_background),
        "bg",
        "text",
    );
    fill(buffer, Rect::new(0, 0, width, 5), bg);
    let actions = "Rename  Clear  Delete";
    let actions_w = text_width(actions);
    let compact = String::from("replen / harness");
    let full = format!(
        "replen / harness  /  {}  /  ⑂ {}",
        meta.workspace, meta.branch
    );
    let left = if text_width(&full) + actions_w + 4 <= width {
        full
    } else {
        compact
    };
    write(
        buffer,
        2,
        0,
        &left,
        width.saturating_sub(actions_w + 6),
        fg(theme, "muted"),
    );
    if width > actions_w + 4 {
        write_right(buffer, 1, 0, width - 2, actions, fg(theme, "faint"));
    }
    write(
        buffer,
        2,
        1,
        &meta.title,
        width.saturating_sub(18),
        fg(theme, "text").bold(),
    );
    let title_w = text_width(&meta.title);
    if width > title_w + 14 {
        write(
            buffer,
            2 + title_w + 2,
            1,
            " replen ",
            10,
            solid(theme, "selection", "accent").bold(),
        );
    }
    let status = format!("● {}", meta.status_label);
    let _ = write(
        buffer,
        2,
        2,
        &status,
        width.saturating_sub(2),
        fg(theme, "success").bold(),
    );
    let (active_start, active_end) = render_top_tabs(buffer, env, 3, width, regions);
    if let Some(ch) = spec.divider_char() {
        rule(buffer, 0, 4, width, ch, fg(theme, "border"));
        if active_end > active_start {
            rule(
                buffer,
                active_start,
                4,
                active_end - active_start,
                ch,
                fg(theme, "accent"),
            );
        }
    }
}

fn render_phosphor_header(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    width: usize,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    let meta = snapshot_meta(snapshot);
    fill(
        buffer,
        Rect::new(0, 0, width, 1),
        widget_surface(
            theme,
            Transparency::from(view.display.transparent_background),
            "surface",
            "text",
        ),
    );
    let status = format!(" ● {} ", meta.status_label.to_uppercase());
    let status_w = text_width(&status);
    let status_bg = match meta.status_role {
        "warning" => "warning",
        "danger" => "danger",
        "muted" => "muted",
        _ => "accent",
    };
    let left_budget = width.saturating_sub(status_w + 2);
    let mut x = 1usize;
    x += write(
        buffer,
        x,
        0,
        " REPLEN ",
        left_budget.saturating_sub(x),
        solid(theme, "accent", "bg").bold(),
    );
    let brand2 = " // HARNESS ";
    if x + text_width(brand2) < left_budget {
        x += write(
            buffer,
            x,
            0,
            brand2,
            left_budget - x,
            fg(theme, "accent").bold(),
        );
    }
    if x + 1 < left_budget {
        write(buffer, x, 0, "│", 1, fg(theme, "border"));
        x += 2;
    }
    let title_budget = left_budget.saturating_sub(x);
    if title_budget > 4 {
        write(
            buffer,
            x,
            0,
            &meta.session_id,
            title_budget,
            fg(theme, "text").bold(),
        );
    }
    let status_x = width.saturating_sub(status_w + 1);
    write(
        buffer,
        status_x,
        0,
        &status,
        status_w,
        solid(theme, status_bg, "bg").bold(),
    );
    let _ = render_top_tabs(buffer, env, 1, width, regions);
    if let Some(ch) = spec.divider_char() {
        rule(buffer, 0, 2, width, ch, fg(theme, "border"));
    }
}

fn render_orchid_header(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    width: usize,
    regions: &mut HitMap,
    show_workspace: ShowWorkspace,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    let meta = snapshot_meta(snapshot);
    fill(
        buffer,
        Rect::new(0, 0, width, 1),
        widget_surface(
            theme,
            Transparency::from(view.display.transparent_background),
            "surface",
            "text",
        ),
    );
    let status = format!("● {}", meta.status_label);
    let status_w = text_width(&status);
    let left_budget = width.saturating_sub(status_w + 3);
    let full = format!(
        "  replen / harness  /  {}  /  {}",
        meta.workspace, meta.branch
    );
    let mid = format!("  replen / harness  /  {}", meta.workspace);
    let compact = String::from("  replen / harness");
    let left = if !show_workspace.is_shown() {
        compact
    } else if text_width(&full) + 3 <= left_budget {
        full
    } else if text_width(&mid) + 3 <= left_budget {
        mid
    } else {
        compact
    };
    write(buffer, 1, 0, " A ", 3, solid(theme, "accent", "bg").bold());
    write(
        buffer,
        4,
        0,
        &left,
        left_budget.saturating_sub(4),
        fg(theme, "text").bold(),
    );
    let status_x = width.saturating_sub(status_w + 2);
    write(
        buffer,
        status_x,
        0,
        &status,
        status_w,
        fg(theme, "success").bold(),
    );
    let rule_y = if spec.tabs == TabStyle::Rail {
        if let Some(ch) = spec.divider_char() {
            rule(buffer, 0, 1, width, ch, fg(theme, "border"));
        }
        2
    } else {
        let _ = render_top_tabs(buffer, env, 1, width, regions);
        if let Some(ch) = spec.divider_char() {
            rule(buffer, 0, 2, width, ch, fg(theme, "border"));
        }
        3
    };
    let _ = rule_y;
}

fn plugin_security_labels(snapshot: &Value) -> Vec<String> {
    let Some(plugins) = snapshot
        .get("plugin_projections")
        .and_then(|projections| projections.get("plugins"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for plugin in plugins {
        let name = plugin.get("name").and_then(Value::as_str).unwrap_or("");
        let trust = plugin
            .get("trust_label")
            .and_then(Value::as_str)
            .unwrap_or("unsigned");
        let signature = plugin
            .get("signature")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let isolation = plugin
            .get("isolation")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let capabilities = plugin
            .get("declared_capabilities")
            .and_then(Value::as_array)
            .map_or_default(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            });
        let mut line = format!("plugin {name}: trust {trust} ({signature}) isolation {isolation}");
        if !capabilities.is_empty() {
            let _ = write!(line, " capabilities {capabilities}");
        }
        if let Some(warning) = plugin
            .get("isolation_warning")
            .and_then(Value::as_str)
            .or_else(|| plugin.get("trust_warning").and_then(Value::as_str))
        {
            let _ = write!(line, " | {warning}");
        }
        lines.push(line);
    }
    lines
}

fn plugin_security_summary(snapshot: &Value) -> Option<String> {
    let first = plugin_security_labels(snapshot).into_iter().next()?;
    Some(
        first
            .split_once(": ")
            .map_or_else(|| first.clone(), |(_, rest)| rest.to_owned()),
    )
}

fn plugin_footer_label(snapshot: &Value, name: &str) -> String {
    plugin_security_summary(snapshot).map_or_else(
        || format!("plugin {name}"),
        |summary| format!("plugin {name} [{summary}]"),
    )
}

fn plugin_display_name(snapshot: &Value) -> Option<String> {
    snapshot
        .get("plugin_pane")
        .and_then(|pane| pane.get("scene"))
        .and_then(|scene| scene.get("nodes"))
        .and_then(Value::as_array)
        .and_then(|nodes| nodes.first())
        .and_then(|node| node.get("name"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            snapshot
                .get("plugin_control")
                .and_then(|control| control.get("label"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
}

pub(crate) fn sidebar_state_glyph(state: &str) -> &'static str {
    match state {
        "active" | "running" => "●",
        "complete" | "done" | "ok" | "success" => "✓",
        "open" | "pending" => "○",
        "blocked" => "⊘",
        "cancelled" | "canceled" => "×",
        "paused" => "◌",
        _ => "·",
    }
}

fn paint_scene_text(grid: &mut [Vec<char>], tx: usize, ty: usize, text: &str) {
    let height = grid.len();
    let width = grid.first().map_or(0, Vec::len);
    if ty >= height {
        return;
    }
    for (tx, ch) in (tx..).zip(text.chars()) {
        if tx >= width {
            break;
        }
        grid[ty][tx] = ch;
    }
}

fn paint_scene_rect(grid: &mut [Vec<char>], rx: usize, ry: usize, rw: usize, rh: usize) {
    let height = grid.len();
    let width = grid.first().map_or(0, Vec::len);
    let row_end = ry.saturating_add(rh).min(height);
    let col_end = rx.saturating_add(rw).min(width);
    for (row_index, grid_row) in grid.iter_mut().enumerate().take(row_end).skip(ry) {
        for (col_index, cell) in grid_row.iter_mut().enumerate().take(col_end).skip(rx) {
            let edge_x = col_index == rx || col_index + 1 == rx + rw;
            let edge_y = row_index == ry || row_index + 1 == ry + rh;
            *cell = if edge_x && edge_y {
                '+'
            } else if edge_y {
                '-'
            } else if edge_x {
                '|'
            } else {
                '#'
            };
        }
    }
}

fn paint_scene_line(grid: &mut [Vec<char>], x1: usize, y1: usize, x2: usize, y2: usize) {
    let height = grid.len();
    let width = grid.first().map_or(0, Vec::len);
    if y1 == y2 && y1 < height {
        let start_col = x1.min(x2);
        let end_col = x1.max(x2).min(width.saturating_sub(1));
        let count = if end_col >= start_col {
            end_col - start_col + 1
        } else {
            0
        };
        if let Some(grid_row) = grid.get_mut(y1) {
            for cell in grid_row.iter_mut().skip(start_col).take(count) {
                *cell = '-';
            }
        }
    } else if x1 == x2 && x1 < width {
        let start_row = y1.min(y2);
        let end_row = y1.max(y2).min(height.saturating_sub(1));
        let count = if end_row >= start_row {
            end_row - start_row + 1
        } else {
            0
        };
        for grid_row in grid.iter_mut().skip(start_row).take(count) {
            if let Some(cell) = grid_row.get_mut(x1) {
                *cell = '|';
            }
        }
    }
}

fn draw_custom_pane_scene(
    buffer: &mut CellBuffer,
    theme: &Theme,
    spec: &replen_ui::custom_pane::CustomPaneSpec,
    scene: &replen_ui::custom_pane::SceneRender,
    area: Rect,
) -> usize {
    let x = area.x;
    let mut y = area.y;
    let bottom = area.y.saturating_add(area.h);
    let width = usize::from(spec.max_width).min(area.w).max(1);
    let height = usize::from(spec.max_height).min(area.h).max(1);
    let mut grid = vec![vec![' '; width]; height];
    for primitive in &scene.primitives {
        match primitive {
            replen_ui::custom_pane::PanePrimitive::Text { x: tx, y: ty, text } => {
                paint_scene_text(&mut grid, usize::from(*tx), usize::from(*ty), text);
            }
            replen_ui::custom_pane::PanePrimitive::Rect {
                x: rx,
                y: ry,
                width: rw,
                height: rh,
            } => {
                paint_scene_rect(
                    &mut grid,
                    usize::from(*rx),
                    usize::from(*ry),
                    usize::from(*rw),
                    usize::from(*rh),
                );
            }
            replen_ui::custom_pane::PanePrimitive::Line { x1, y1, x2, y2 } => {
                paint_scene_line(
                    &mut grid,
                    usize::from(*x1),
                    usize::from(*y1),
                    usize::from(*x2),
                    usize::from(*y2),
                );
            }
        }
    }
    for row in grid {
        if y >= bottom {
            break;
        }
        let line: String = row.into_iter().collect();
        write(buffer, x, y, line.trim_end(), area.w, fg(theme, "text"));
        y = y.saturating_add(1);
    }
    y
}

fn render_custom_pane_sidebar(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    x: usize,
    mut y: usize,
    inner_w: usize,
    bottom: usize,
) -> usize {
    let Some(raw) = snapshot
        .get("plugin_pane")
        .and_then(|pane| pane.get("custom_pane"))
    else {
        return y;
    };
    if inner_w == 0 || y >= bottom {
        return y;
    }
    let Ok(spec) = replen_ui::custom_pane::parse_custom_pane(raw) else {
        write(
            buffer,
            x,
            y,
            "Custom pane unavailable",
            inner_w,
            fg(theme, "muted"),
        );
        return y.saturating_add(1);
    };
    let title = spec.title.as_str();
    write(
        buffer,
        x,
        y,
        &clip_ellipsis(title, inner_w),
        inner_w,
        fg(theme, "accent").bold(),
    );
    y = y.saturating_add(1);
    if !spec.supports(UiSurface::Tui) {
        if y < bottom {
            write(
                buffer,
                x,
                y,
                &clip_ellipsis(spec.fallback_text(), inner_w),
                inner_w,
                fg(theme, "muted"),
            );
            y = y.saturating_add(1);
        }
        return y;
    }
    match &spec.render {
        replen_ui::custom_pane::PaneRender::Canvas(canvas) => {
            for row in &canvas.rows {
                if y >= bottom {
                    break;
                }
                write(
                    buffer,
                    x,
                    y,
                    &clip_ellipsis(row, inner_w),
                    inner_w,
                    fg(theme, "text"),
                );
                y = y.saturating_add(1);
            }
        }
        replen_ui::custom_pane::PaneRender::Scene(scene) => {
            let area = Rect::new(x, y, inner_w, bottom.saturating_sub(y));
            y = draw_custom_pane_scene(buffer, theme, &spec, scene, area);
        }
        replen_ui::custom_pane::PaneRender::Html(_) => {
            if y < bottom {
                write(
                    buffer,
                    x,
                    y,
                    &clip_ellipsis(spec.fallback_text(), inner_w),
                    inner_w,
                    fg(theme, "muted"),
                );
                y = y.saturating_add(1);
            }
        }
    }
    y.saturating_add(1)
}

fn sidebar_terminals_header(
    terminals: &[Value],
    collapsed: SidebarCollapsed,
    log: LogStyle,
) -> String {
    let title = if log.is_log() {
        "// Terminals"
    } else {
        "Terminals"
    };
    let running = terminals
        .iter()
        .filter(|terminal| terminal.get("state").and_then(Value::as_str) == Some("running"))
        .count();
    let unread: u64 = terminals
        .iter()
        .filter_map(|terminal| terminal.get("unread").and_then(Value::as_u64))
        .sum();
    let mut header = format!(
        "{} {title} ({})",
        if collapsed.is_collapsed() {
            "▸"
        } else {
            "▾"
        },
        terminals.len()
    );
    if collapsed.is_collapsed() && running > 0 {
        let _ = write!(header, " · {running} running");
    }
    if collapsed.is_collapsed() && unread > 0 {
        let _ = write!(header, " · {unread} unread");
    }
    header
}

fn render_sidebar_terminals(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    x: usize,
    mut y: usize,
    inner_w: usize,
    bottom: usize,
    regions: &mut HitMap,
) -> usize {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    let Some(terminals) = snapshot.get("terminals").and_then(Value::as_array) else {
        return y;
    };
    if terminals.is_empty() || inner_w < 8 || y + 2 >= bottom {
        return y;
    }
    let collapsed = SidebarCollapsed::from(view.collapsed_panels.contains("terminals"));
    let header = sidebar_terminals_header(
        terminals,
        collapsed,
        LogStyle::from(spec.sidebar_style == SidebarStyle::Log),
    );
    write(
        buffer,
        x,
        y,
        &clip_ellipsis(&header, inner_w),
        inner_w,
        fg(theme, "faint"),
    );
    regions.push(
        "panel:toggle:terminals".to_owned(),
        Rect::new(x, y, inner_w, 1),
    );
    y += 1;
    if collapsed.is_collapsed() {
        return y.saturating_add(1);
    }
    let selected = view.repl_selected.min(terminals.len().saturating_sub(1));
    let visible = terminals.len().min(bottom.saturating_sub(y).min(6));
    for (index, terminal) in terminals.iter().take(visible).enumerate() {
        let id = terminal.get("id").and_then(Value::as_str).unwrap_or("main");
        let state = terminal
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("idle");
        let unread = terminal.get("unread").and_then(Value::as_u64).unwrap_or(0);
        let active = view.tab == Tab::Repl && index == selected;
        if active {
            fill(
                buffer,
                Rect::new(x.saturating_sub(1), y, inner_w.saturating_add(2), 1),
                solid(theme, "selection", "text"),
            );
        }
        let marker = if active { "\u{25b8}" } else { " " };
        let mut label = format!("{marker} {id}  {state}");
        if unread > 0 {
            let _ = write!(label, "  {unread} unread");
        }
        let style = if active {
            fg(theme, "text").bold()
        } else if state == "running" {
            fg(theme, "warning")
        } else {
            fg(theme, "muted")
        };
        write(
            buffer,
            x,
            y,
            &clip_ellipsis(&label, inner_w),
            inner_w,
            style,
        );
        regions.push(
            format!("repl:terminal:{index}"),
            Rect::new(x.saturating_sub(1), y, inner_w.saturating_add(2), 1),
        );
        y += 1;
    }
    if terminals.len() > visible && y < bottom {
        write(
            buffer,
            x,
            y,
            &format!("+{} more", terminals.len() - visible),
            inner_w,
            fg(theme, "faint"),
        );
        y += 1;
    }
    y.saturating_add(1)
}

struct SidebarRender<'a> {
    buffer: &'a mut CellBuffer,
    snapshot: &'a Value,
    theme: &'a Theme,
    view: &'a ViewState,
    regions: &'a mut HitMap,
    x: usize,
    inner_w: usize,
}

fn render_sidebar_subagents(
    sidebar: &mut SidebarRender<'_>,
    mut y: usize,
    bottom_reserved: usize,
    log: LogStyle,
) -> usize {
    let buffer = &mut *sidebar.buffer;
    let snapshot = sidebar.snapshot;
    let theme = sidebar.theme;
    let view = sidebar.view;
    let regions = &mut *sidebar.regions;
    let x = sidebar.x;
    let inner_w = sidebar.inner_w;
    let faint = fg(theme, "faint");
    let muted = fg(theme, "muted");
    // Subagents and plugin-contributed sidebar panels, space permitting.
    if y + 2 < bottom_reserved {
        let subagents = snapshot
            .get("subagents")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let heading = if log.is_log() {
            "// Subagents"
        } else {
            "Subagents"
        };
        let collapsed = view.collapsed_panels.contains("subagents");
        let running = subagents
            .iter()
            .filter(|agent| text(agent, "status") == "running")
            .count();
        let mut count = format!(
            "{} {heading} ({})",
            if collapsed { "▸" } else { "▾" },
            subagents.len()
        );
        if collapsed && running > 0 {
            let _ = write!(count, " · {running} running");
        }
        write(
            buffer,
            x,
            y,
            &clip_ellipsis(&count, inner_w),
            inner_w,
            faint,
        );
        regions.push(
            "panel:toggle:subagents".to_owned(),
            Rect::new(x, y, inner_w, 1),
        );
        y += 1;
        if collapsed {
            y += 1;
        } else if subagents.is_empty() {
            write(
                buffer,
                x + 1,
                y,
                "none running",
                inner_w.saturating_sub(1),
                muted,
            );
            y += 1;
        } else {
            for agent in subagents.iter().take(2) {
                if y >= bottom_reserved {
                    break;
                }
                let name = text(agent, "name");
                let status = text(agent, "status");
                let model = text(agent, "model");
                let line = format!("{name} · {status} · {model}");
                write(
                    buffer,
                    x + 1,
                    y,
                    &clip_ellipsis(&line, inner_w.saturating_sub(1)),
                    inner_w.saturating_sub(1),
                    if status == "running" {
                        fg(theme, "warning")
                    } else {
                        muted
                    },
                );
                y += 1;
            }
        }
        y += 1;
    }
    y
}

fn sidebar_panel_item_line(item: &Value, theme: &Theme, inner_w: usize) -> Option<(String, Style)> {
    let (label, state) = item.as_str().map_or_else(
        || {
            (
                item.get("label").and_then(Value::as_str).unwrap_or(""),
                item.get("state").and_then(Value::as_str).unwrap_or(""),
            )
        },
        |label| (label, ""),
    );
    if label.is_empty() {
        return None;
    }
    let style = match state {
        "active" | "running" => fg(theme, "warning").bold(),
        "complete" | "done" | "ok" | "success" => fg(theme, "success"),
        "blocked" => fg(theme, "danger").bold(),
        "cancelled" | "canceled" | "paused" | "pending" => fg(theme, "muted").italic(),
        _ => fg(theme, "text"),
    };
    let line = if state.is_empty() {
        label.to_owned()
    } else {
        format!("{} {label}", sidebar_state_glyph(state))
    };
    Some((clip_ellipsis(&line, inner_w.saturating_sub(1)), style))
}

fn render_sidebar_plugin_panels(
    sidebar: &mut SidebarRender<'_>,
    mut y: usize,
    bottom_reserved: usize,
) -> (usize, bool) {
    let buffer = &mut *sidebar.buffer;
    let snapshot = sidebar.snapshot;
    let theme = sidebar.theme;
    let view = sidebar.view;
    let regions = &mut *sidebar.regions;
    let x = sidebar.x;
    let inner_w = sidebar.inner_w;
    let faint = fg(theme, "faint");
    let mut rendered_panels = false;
    if let Some(panels) = snapshot
        .get("plugin_control")
        .and_then(|control| control.get("sidebar"))
        .and_then(Value::as_array)
    {
        // Session-provided panels (the todolist, for example) come before the
        // static plugin activity panel, which is informational only.
        let mut ordered: Vec<&Value> = panels.iter().collect();
        ordered.sort_by_key(|panel| text(panel, "id") == "plugin.activity");
        for panel in ordered {
            if y + 2 >= bottom_reserved {
                break;
            }
            let id = text(panel, "id");
            if id == "subagents" {
                continue;
            }
            let title = text(panel, "title");
            if title.is_empty() {
                continue;
            }
            rendered_panels = true;
            let collapsed = view.collapsed_panels.contains(id);
            let items = panel
                .get("items")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            let marker = if collapsed { "▸" } else { "▾" };
            let header = if items.is_empty() {
                format!("{marker} {title}")
            } else {
                format!("{marker} {title} ({})", items.len())
            };
            write(
                buffer,
                x,
                y,
                &clip_ellipsis(&header, inner_w),
                inner_w,
                fg(theme, "accent").bold(),
            );
            regions.push(format!("panel:toggle:{id}"), Rect::new(x, y, inner_w, 1));
            y += 1;
            if !collapsed {
                let mut shown = 0usize;
                for item in items {
                    if y >= bottom_reserved {
                        break;
                    }
                    let Some((line, style)) = sidebar_panel_item_line(item, theme, inner_w) else {
                        continue;
                    };
                    write(buffer, x + 1, y, &line, inner_w.saturating_sub(1), style);
                    y += 1;
                    shown += 1;
                }
                if shown < items.len() && y < bottom_reserved {
                    write(
                        buffer,
                        x + 1,
                        y,
                        &format!("… {} more", items.len() - shown),
                        inner_w.saturating_sub(1),
                        faint,
                    );
                    y += 1;
                }
            }
            y += 1;
        }
    }
    (y, rendered_panels)
}

fn sidebar_integration_item_line(
    item: &Value,
    label_key: &str,
    state_key: &str,
    inner_w: usize,
) -> Option<String> {
    let label = item.get(label_key).and_then(Value::as_str).unwrap_or("");
    if label.is_empty() {
        return None;
    }
    let state = item.get(state_key).and_then(Value::as_str).unwrap_or("");
    let line = if state.is_empty() {
        label.to_owned()
    } else {
        format!("{label} · {state}")
    };
    Some(clip_ellipsis(&line, inner_w.saturating_sub(1)))
}

fn render_sidebar_integrations(
    sidebar: &mut SidebarRender<'_>,
    mut y: usize,
    bottom_reserved: usize,
) -> usize {
    let buffer = &mut *sidebar.buffer;
    let snapshot = sidebar.snapshot;
    let theme = sidebar.theme;
    let view = sidebar.view;
    let regions = &mut *sidebar.regions;
    let x = sidebar.x;
    let inner_w = sidebar.inner_w;
    let faint = fg(theme, "faint");
    let muted = fg(theme, "muted");
    if let Some(integrations) = snapshot.get("integrations") {
        let sections = [
            ("repl_tools", "REPL-Tools", "repl_tools", "name", "state"),
            ("mcp", "MCP", "mcp", "name", "transport"),
            ("plugins", "Plugins", "plugins", "name", "state"),
            ("addons", "Addons", "addons", "name", "state"),
        ];
        for (id, title, key, label_key, state_key) in sections {
            if y + 2 >= bottom_reserved {
                break;
            }
            let items = integrations
                .get(key)
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            let collapsed = view.collapsed_panels.contains(id);
            let marker = if collapsed { "▸" } else { "▾" };
            let header = if collapsed {
                format!("{marker} {title} ({})", items.len())
            } else {
                format!("{marker} {title}")
            };
            write(
                buffer,
                x,
                y,
                &clip_ellipsis(&header, inner_w),
                inner_w,
                fg(theme, "accent").bold(),
            );
            regions.push(format!("panel:toggle:{id}"), Rect::new(x, y, inner_w, 1));
            y += 1;
            if !collapsed {
                if items.is_empty() {
                    write(
                        buffer,
                        x + 1,
                        y,
                        "none configured",
                        inner_w.saturating_sub(1),
                        faint,
                    );
                    y += 1;
                } else {
                    let mut shown = 0usize;
                    for item in items {
                        if y >= bottom_reserved {
                            break;
                        }
                        let Some(line) =
                            sidebar_integration_item_line(item, label_key, state_key, inner_w)
                        else {
                            continue;
                        };
                        write(buffer, x + 1, y, &line, inner_w.saturating_sub(1), muted);
                        y += 1;
                        shown += 1;
                    }
                    if shown < items.len() && y < bottom_reserved {
                        write(
                            buffer,
                            x + 1,
                            y,
                            &format!("… {} more", items.len() - shown),
                            inner_w.saturating_sub(1),
                            faint,
                        );
                        y += 1;
                    }
                }
            }
            y += 1;
        }
    }
    y
}

fn render_sidebar_context(
    sidebar: &mut SidebarRender<'_>,
    y: usize,
    log: LogStyle,
    height: usize,
    rendered_panels: PluginPanels,
) {
    let buffer = &mut *sidebar.buffer;
    let snapshot = sidebar.snapshot;
    let theme = sidebar.theme;
    let x = sidebar.x;
    let inner_w = sidebar.inner_w;
    let muted = fg(theme, "muted");
    // Context pinned to the bottom. The backend/plugin fallback occupies the
    // rows below it only when no contributed plugin panel was rendered.
    let ctx = snapshot.get("context").unwrap_or(&Value::Null);
    let percent = context_percent_value(snapshot, ctx, None);
    let percent_label =
        percent.map_or_else(|| context_percent_label(ctx), |value| format!("{value}%"));
    let bottom = height.saturating_sub(if rendered_panels.is_rendered() { 4 } else { 6 });
    if bottom > y {
        let role = context_meter_role(percent);
        let section = if log.is_log() {
            "// Context"
        } else {
            "Context"
        };
        write(buffer, x, bottom, section, inner_w, muted);
        write_right(
            buffer,
            x,
            bottom,
            inner_w,
            &percent_label,
            fg(theme, role).bold(),
        );
        draw_context_meter(buffer, x, bottom + 1, inner_w, theme, snapshot, ctx);
        write(
            buffer,
            x,
            bottom + 2,
            &context_tokens_label(snapshot, ctx),
            inner_w,
            muted,
        );
        if !rendered_panels.is_rendered() {
            write(buffer, x, bottom + 3, "Rust web backend", inner_w, muted);
            if let Some(name) = plugin_display_name(snapshot) {
                write(
                    buffer,
                    x,
                    bottom + 4,
                    &plugin_footer_label(snapshot, &name),
                    inner_w,
                    fg(theme, "warning"),
                );
            }
        }
    }
}

fn draw_sidebar_divider(
    buffer: &mut CellBuffer,
    theme: &Theme,
    spec: &StyleSpec,
    sidebar_w: usize,
    content_y: usize,
    height: usize,
) {
    if spec.divider != DividerStyle::None {
        for row in content_y..height {
            buffer.set(sidebar_w, row, '│', fg(theme, "border"));
        }
    }
}

fn render_sidebar_heading(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    spec: &StyleSpec,
    x: usize,
    mut y: usize,
    inner_w: usize,
) -> usize {
    let glyphs = spec.glyphs();
    let log = spec.sidebar_style == SidebarStyle::Log;
    let faint = fg(theme, "faint");
    let muted = fg(theme, "muted");
    let text_style = fg(theme, "text");
    if log {
        write(buffer, x, y, "// WORKSPACE", inner_w, faint);
        y += 2;
    }
    let session = snapshot.get("session").unwrap_or(&Value::Null);
    let workspace_name = snapshot
        .get("workspace")
        .and_then(|workspace| workspace.get("name").or(Some(workspace)))
        .and_then(Value::as_str)
        .unwrap_or("replen-workspace")
        .to_owned();
    write(buffer, x, y, &workspace_name, inner_w, text_style.bold());
    y += 1;
    let branch = format!(
        "{} {}",
        if log {
            String::from("branch:")
        } else {
            glyphs.branch.to_owned()
        },
        text(session, "branch")
    );
    write(buffer, x, y, &branch, inner_w, muted);
    y + 2
}

fn render_sidebar(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    sidebar_w: usize,
    content_y: usize,
    height: usize,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    if sidebar_w == 0 || height <= content_y {
        return;
    }
    let log = LogStyle::from(spec.sidebar_style == SidebarStyle::Log);
    let bg_role = if spec.sidebar_style == SidebarStyle::Plain || log.is_log() {
        "bg"
    } else {
        "surface"
    };
    let bg = widget_surface(
        theme,
        Transparency::from(view.display.transparent_background),
        bg_role,
        "text",
    );
    fill(
        buffer,
        Rect::new(0, content_y, sidebar_w, height - content_y),
        bg,
    );
    let inner_w = sidebar_w.saturating_sub(2);
    let x = 1usize;
    let mut y = render_sidebar_heading(buffer, snapshot, theme, spec, x, content_y + 1, inner_w);
    if y + 2 < height.saturating_sub(6) {
        y = render_sidebar_terminals(
            buffer,
            env,
            x,
            y,
            inner_w,
            height.saturating_sub(6),
            regions,
        );
    }
    y = render_custom_pane_sidebar(
        buffer,
        snapshot,
        theme,
        x,
        y,
        inner_w,
        height.saturating_sub(6),
    );
    let bottom_reserved = height.saturating_sub(8);
    {
        let mut sidebar = SidebarRender {
            buffer: &mut *buffer,
            snapshot,
            theme,
            view,
            regions: &mut *regions,
            x,
            inner_w,
        };
        y = render_sidebar_subagents(&mut sidebar, y, bottom_reserved, log);
        let (next_y, rendered_panels) =
            render_sidebar_plugin_panels(&mut sidebar, y, bottom_reserved);
        y = next_y;
        y = render_sidebar_integrations(&mut sidebar, y, bottom_reserved);
        render_sidebar_context(
            &mut sidebar,
            y,
            log,
            height,
            PluginPanels::from(rendered_panels),
        );
    }
    draw_sidebar_divider(buffer, theme, spec, sidebar_w, content_y, height);
}

#[derive(Clone, Copy)]
struct RailGeometry {
    rail_w: usize,
    inner_x: usize,
    inner_w: usize,
    height: usize,
}

impl RailGeometry {
    const fn new(rail_w: usize, inner_x: usize, inner_w: usize, height: usize) -> Self {
        Self {
            rail_w,
            inner_x,
            inner_w,
            height,
        }
    }
}

fn render_rail_context(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    geometry: RailGeometry,
    y: usize,
    show_context: ShowContext,
) {
    let RailGeometry {
        rail_w,
        inner_x,
        inner_w,
        height,
    } = geometry;
    // The inspector owns the context block when it is visible; the rail only
    // shows it in layouts without the inspector so the usage appears once.
    let ctx = snapshot.get("context").unwrap_or(&Value::Null);
    let percent = context_percent_value(snapshot, ctx, None);
    let percent_label =
        percent.map_or_else(|| context_percent_label(ctx), |value| format!("{value}%"));
    let role = context_meter_role(percent);
    let box_bottom = height.saturating_sub(2);
    let box_top = box_bottom.saturating_sub(4);
    if show_context.is_shown() && box_top > y + 2 {
        fill(
            buffer,
            Rect::new(0, box_top, rail_w - 1, box_bottom - box_top),
            widget_surface(
                theme,
                Transparency::from(view.display.transparent_background),
                "surface-raised",
                "text",
            ),
        );
        rule(buffer, 0, box_top, rail_w - 1, '─', fg(theme, "border"));
        write(
            buffer,
            inner_x,
            box_top + 1,
            "Context",
            inner_w,
            fg(theme, "muted"),
        );
        write_right(
            buffer,
            inner_x,
            box_top + 1,
            inner_w,
            &percent_label,
            fg(theme, role).bold(),
        );
        draw_context_meter(buffer, inner_x, box_top + 2, inner_w, theme, snapshot, ctx);
        write(
            buffer,
            inner_x,
            box_top + 3,
            &context_tokens_label(snapshot, ctx),
            inner_w,
            fg(theme, "muted"),
        );
        if show_context.is_shown()
            && let Some(name) = plugin_display_name(snapshot)
        {
            write(
                buffer,
                inner_x,
                box_bottom + 1,
                &plugin_footer_label(snapshot, &name),
                inner_w,
                fg(theme, "warning"),
            );
        }
    }
}

fn render_orchid_rail(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    rail_w: usize,
    content_y: usize,
    height: usize,
    show_context: ShowContext,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    let glyphs = spec.glyphs();
    if rail_w == 0 || height <= content_y {
        return;
    }
    fill(
        buffer,
        Rect::new(0, content_y, rail_w, height - content_y),
        widget_surface(
            theme,
            Transparency::from(view.display.transparent_background),
            "surface",
            "text",
        ),
    );
    let inner_x = 1usize;
    let inner_w = rail_w.saturating_sub(3);
    let border_x = rail_w.saturating_sub(1);
    let mut y = content_y + 1;
    write(buffer, inner_x, y, "VIEWS", inner_w, fg(theme, "faint"));
    y += 2;
    for tab in Tab::ALL {
        if y >= height.saturating_sub(10) {
            break;
        }
        let active = view.tab == tab;
        let row_style = if active {
            solid(theme, "selection", "text")
        } else {
            widget_surface(
                theme,
                Transparency::from(view.display.transparent_background),
                "surface",
                "text",
            )
        };
        fill(buffer, Rect::new(0, y, rail_w - 1, 1), row_style);
        if active {
            buffer.set(
                0,
                y,
                glyphs.rail_active.chars().next().unwrap_or('|'),
                fg(theme, "accent"),
            );
        }
        let icon = glyphs.tab_icons[tab.index()];
        write(
            buffer,
            inner_x,
            y,
            &format!("{icon} {}", tab.label()),
            inner_w.saturating_sub(4),
            if active {
                fg(theme, "text").bold()
            } else {
                fg(theme, "muted")
            },
        );
        if let Some(count) = tab.count(snapshot) {
            write_right(
                buffer,
                inner_x,
                y,
                inner_w,
                &format!("{count} "),
                if active {
                    fg(theme, "accent").bold()
                } else {
                    fg(theme, "faint")
                },
            );
        }
        y += 1;
    }
    y += 1;
    rule(buffer, inner_x, y, inner_w, '─', fg(theme, "border"));
    y += 1;
    y = render_sidebar_terminals(
        buffer,
        env,
        inner_x,
        y,
        inner_w,
        height.saturating_sub(10),
        regions,
    );

    let geometry = RailGeometry::new(rail_w, inner_x, inner_w, height);
    render_rail_context(buffer, snapshot, theme, view, geometry, y, show_context);
    for row in content_y..height {
        buffer.set(border_x, row, '│', fg(theme, "border"));
    }
}

#[derive(Clone, Copy)]
struct InspectorArea {
    x: usize,
    inner_w: usize,
    bottom: usize,
}

fn render_inspector_context(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: InspectorArea,
    mut y: usize,
) -> usize {
    let InspectorArea { x, inner_w, bottom } = area;
    if y + 3 < bottom {
        write(buffer, x, y, "CONTEXT WINDOW", inner_w, fg(theme, "faint"));
        y += 1;
        let ctx = snapshot.get("context").unwrap_or(&Value::Null);
        let percent = context_percent_value(snapshot, ctx, None);
        let percent_label =
            percent.map_or_else(|| context_percent_label(ctx), |value| format!("{value}%"));
        let used = ctx.get("used").and_then(numeric_value);
        let window = context_window_for(snapshot, ctx, None).unwrap_or(0);
        write(buffer, x, y, "usage", 6, fg(theme, "muted"));
        write_right(
            buffer,
            x,
            y,
            inner_w,
            &match used {
                Some(used) => format!("{percent_label} · {}", thousands(used)),
                None => percent_label,
            },
            fg(theme, context_meter_role(percent)).bold(),
        );
        y += 1;
        draw_context_meter(buffer, x, y, inner_w, theme, snapshot, ctx);
        y += 1;
        write(
            buffer,
            x,
            y,
            &if used.is_some() {
                let mut line = format!("of {} tokens", thousands(window));
                if let Some(money) = budget_money_label_in(snapshot, view.currency.as_deref()) {
                    let _ = write!(line, " · {money} spent");
                }
                line
            } else {
                String::from("not measured yet")
            },
            inner_w,
            fg(theme, "muted"),
        );
        y += 2;
    }
    y
}

fn render_inspector_changed_files(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    area: InspectorArea,
    mut y: usize,
) -> usize {
    let InspectorArea { x, inner_w, bottom } = area;
    if let Some(files) = snapshot.get("changed_files").and_then(Value::as_array)
        && y + files.len() + 2 < bottom
    {
        write(
            buffer,
            x,
            y,
            &format!("CHANGED FILES · {}", files.len()),
            inner_w,
            fg(theme, "faint"),
        );
        y += 1;
        for file in files {
            if y >= bottom {
                break;
            }
            let marker = text(file, "status");
            let full_path = text(file, "path");
            let path = full_path
                .rsplit_once('/')
                .map_or(full_path, |(_, name)| name);
            let add = file.get("add").and_then(Value::as_i64).unwrap_or(0);
            let del = file.get("del").and_then(Value::as_i64).unwrap_or(0);
            let marker_style = if marker == "A" {
                fg(theme, "success").bold()
            } else {
                fg(theme, "warning").bold()
            };
            write(buffer, x, y, marker, 2, marker_style);
            write(
                buffer,
                x + 2,
                y,
                &clip(path, inner_w.saturating_sub(12)),
                inner_w.saturating_sub(12),
                fg(theme, "text"),
            );
            let stats = format!("+{add} −{del}");
            write_right(buffer, x, y, inner_w, &stats, fg(theme, "muted"));
            y += 1;
        }
        y += 1;
    }
    y
}

fn render_inspector_recent(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    area: InspectorArea,
    mut y: usize,
) -> usize {
    let InspectorArea { x, inner_w, bottom } = area;
    if let Some(recent) = snapshot.get("recent").and_then(Value::as_array)
        && y + recent.len() + 2 < bottom
    {
        write(buffer, x, y, "RECENT", inner_w, fg(theme, "faint"));
        y += 1;
        for item in recent {
            if y >= bottom {
                break;
            }
            let when = text(item, "time");
            let what = text(item, "text");
            let line = format!("{when} {what}");
            write(
                buffer,
                x,
                y,
                &clip(&line, inner_w),
                inner_w,
                fg(theme, "muted"),
            );
            y += 1;
        }
    }
    y
}

fn render_inspector(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    layout: &Layout,
    height: usize,
) {
    if !layout.inspector || layout.inspector_w == 0 {
        return;
    }
    let x0 = layout.inspector_x;
    let w = layout.inspector_w;
    fill(
        buffer,
        Rect::new(x0, layout.content_y, w, height - layout.content_y),
        widget_surface(
            theme,
            Transparency::from(view.display.transparent_background),
            "surface",
            "text",
        ),
    );
    for row in layout.content_y..height {
        buffer.set(x0, row, '│', fg(theme, "border"));
    }
    let x = x0 + 2;
    let inner_w = w.saturating_sub(3);
    let mut y = layout.content_y + 1;
    let bottom = height.saturating_sub(1);
    let label = |buffer: &mut CellBuffer, y: usize, text: &str| {
        if y < bottom {
            write(buffer, x, y, text, inner_w, fg(theme, "faint"));
        }
    };
    label(buffer, y, "INSPECTOR");
    y += 1;
    if y + 2 < bottom {
        let tab = view.tab;
        let summary = match tab {
            Tab::Conversation => "Live transcript · 1 turn · 6 cells · 1 subagent",
            Tab::Repl => "Terminals / REPL cells · stdout, results and traceback",
            Tab::System => "System prompts only; user context and prompt answers are excluded",
            Tab::Symbols => "Inspect symbols and the value held by each definition",
            Tab::Subagents => "Delegated runs, token usage and traces",
        };
        write(
            buffer,
            x,
            y,
            &format!("{} {}", view.style_spec.glyphs().trace, tab.label()),
            inner_w,
            fg(theme, "success").bold(),
        );
        y += 1;
        for line in wrap(summary, inner_w).into_iter().take(2) {
            write(buffer, x, y, &line, inner_w, fg(theme, "muted"));
            y += 1;
        }
    }
    y += 1;
    let area = InspectorArea { x, inner_w, bottom };
    let y = render_inspector_context(buffer, snapshot, theme, view, area, y);
    let y = render_inspector_changed_files(buffer, snapshot, theme, area, y);
    let _ = render_inspector_recent(buffer, snapshot, theme, area, y);
    if let Some(name) = plugin_display_name(snapshot)
        && bottom >= 3
    {
        let py = bottom.saturating_sub(2);
        write(
            buffer,
            x,
            py,
            &plugin_footer_label(snapshot, &name),
            inner_w,
            fg(theme, "warning").bold(),
        );
        write(
            buffer,
            x,
            py + 1,
            "Alt-C plugin controls",
            inner_w,
            fg(theme, "muted"),
        );
    }
}

/// One endpoint of an in-app text selection in rendered cell coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextPoint {
    pub x: usize,
    pub y: usize,
}

/// A rendered-text selection between two cell positions. The order of the
/// points does not matter; rendering and copying normalise it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSelection {
    pub anchor: TextPoint,
    pub focus: TextPoint,
}

impl TextSelection {
    /// Normalised start and end positions in reading order.
    #[must_use]
    pub fn normalized(self) -> (TextPoint, TextPoint) {
        if (self.anchor.y, self.anchor.x) <= (self.focus.y, self.focus.x) {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }
}

/// Text covered by a selection, in reading order. Wrapped rows are joined
/// with newlines (the display wraps them itself); trailing cell padding is
/// removed so copied text does not carry the frame width.
#[must_use]
pub fn selected_text(buffer: &CellBuffer, selection: TextSelection) -> String {
    let (start, end) = selection.normalized();
    if start.y >= buffer.height() || end.y >= buffer.height() {
        return String::new();
    }
    let mut lines = Vec::new();
    for y in start.y..=end.y.min(buffer.height().saturating_sub(1)) {
        let text = buffer.row_text(y);
        let chars: Vec<char> = text.chars().collect();
        let from = if y == start.y {
            start.x.min(chars.len())
        } else {
            0
        };
        let to = if y == end.y {
            (end.x + 1).min(chars.len())
        } else {
            chars.len()
        };
        let taken: String = chars[from..to.max(from)].iter().collect();
        lines.push(taken.trim_end().to_owned());
    }
    lines.join("\n")
}

/// Text covered by a selection inside the active content rectangle.
///
/// Chrome, sidebars, gutters and borders outside `clip` are excluded, and
/// intermediate rows start at the clip's left edge rather than column zero.
#[must_use]
pub fn selected_text_clipped(
    buffer: &CellBuffer,
    selection: TextSelection,
    clip: Option<SelectionClip>,
) -> String {
    let Some(clip) = clip else {
        return selected_text(buffer, selection);
    };
    if clip.w == 0 || clip.h == 0 {
        return String::new();
    }
    let (start, end) = selection.normalized();
    let start = clip.clamp(start);
    let end = clip.clamp(end);
    let (start, end) = if (start.y, start.x) <= (end.y, end.x) {
        (start, end)
    } else {
        (end, start)
    };
    let mut lines = Vec::new();
    let left = clip.x;
    let right = clip.x.saturating_add(clip.w).saturating_sub(1);
    for y in start.y..=end.y.min(buffer.height().saturating_sub(1)) {
        if y < clip.y || y >= clip.y.saturating_add(clip.h) {
            continue;
        }
        let text = buffer.row_text(y);
        let chars: Vec<char> = text.chars().collect();
        let from = if y == start.y { start.x } else { left }.min(chars.len());
        let to = if y == end.y { end.x + 1 } else { right + 1 }.min(chars.len());
        let taken: String = chars[from..to.max(from)].iter().collect();
        lines.push(taken.trim_end().to_owned());
    }
    lines.join("\n")
}

/// Paint a visible selection with the theme's selection colours.
pub fn apply_selection_highlight(
    buffer: &mut CellBuffer,
    selection: TextSelection,
    theme: &Theme,
    clip: Option<SelectionClip>,
) {
    let (start, end) = selection.normalized();
    let highlight = solid(theme, "selection", "text");
    let left = clip.map_or(0, |clip| clip.x);
    let right = clip.map_or_else(
        || buffer.width().saturating_sub(1),
        |clip| {
            clip.x
                .saturating_add(clip.w)
                .saturating_sub(1)
                .min(buffer.width().saturating_sub(1))
        },
    );
    let last_y = end.y.min(buffer.height().saturating_sub(1));
    let first_y = start.y.max(clip.map_or(0, |clip| clip.y));
    for y in first_y..=last_y {
        if let Some(clip) = clip
            && y >= clip.y.saturating_add(clip.h)
        {
            break;
        }
        let from = if y == start.y {
            start.x.max(left)
        } else {
            left
        };
        let to = if y == end.y { end.x.min(right) } else { right };
        if from > to {
            continue;
        }
        for x in from..=to {
            let Some(cell) = buffer.cell(x, y) else {
                continue;
            };
            if cell.ch == ' ' && from == to {
                continue;
            }
            let mut style = cell.style;
            style.fg = highlight.fg;
            style.bg = highlight.bg;
            buffer.set_style(x, y, style);
        }
    }
}

/// The content rectangle text selection may touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionClip {
    /// Left column of the selectable content.
    pub x: usize,
    /// Top row of the selectable content.
    pub y: usize,
    /// Width in columns.
    pub w: usize,
    /// Height in rows.
    pub h: usize,
}

impl SelectionClip {
    /// Build a clip rectangle.
    #[must_use]
    pub const fn new(x: usize, y: usize, w: usize, h: usize) -> Self {
        Self { x, y, w, h }
    }

    /// Whether a point lies inside the clip.
    #[must_use]
    pub const fn contains(self, point: TextPoint) -> bool {
        point.x >= self.x
            && point.x < self.x.saturating_add(self.w)
            && point.y >= self.y
            && point.y < self.y.saturating_add(self.h)
    }

    /// Clamp a point into the clip rectangle.
    #[must_use]
    pub fn clamp(self, point: TextPoint) -> TextPoint {
        let max_x = self.x.saturating_add(self.w).saturating_sub(1);
        let max_y = self.y.saturating_add(self.h).saturating_sub(1);
        TextPoint {
            x: point.x.clamp(self.x, max_x.max(self.x)),
            y: point.y.clamp(self.y, max_y.max(self.y)),
        }
    }
}

/// Conversation viewport measurements from the most recent render.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ConversationMetrics {
    pub total_lines: usize,
    pub content_height: usize,
    pub search_active: bool,
    pub viewport_x: usize,
    pub viewport_y: usize,
    pub viewport_w: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct FlowLine {
    text: String,
    style: Style,
    spans: Option<Vec<(String, Style)>>,
    bg: Option<Style>,
    align: FlowAlign,
    /// Byte range in the source Markdown that produced this rendered line.
    source_range: Option<(usize, usize)>,
    /// Index into the conversation's markdown source table, when this line
    /// came from Markdown.
    source_block: Option<usize>,
    /// An inline image this line reserves for a terminal graphics overlay.
    image: Option<ImageSlot>,
    /// Completion-reveal metadata for lines inside a settled tool card.
    card_reveal: Option<CardRevealRef>,
}

#[derive(Debug, Clone)]
struct CardRevealRef {
    key: String,
    display: u16,
    total: u16,
}

#[derive(Debug, Clone)]
pub(crate) struct ImageSlot {
    pub source: replen_ui::show_media::MediaSource,
    pub label: String,
    pub rows: usize,
}

fn flow_line_retained_bytes(line: &FlowLine) -> usize {
    let mut bytes = std::mem::size_of::<FlowLine>() + line.text.capacity();
    if let Some(spans) = &line.spans {
        bytes += spans.capacity() * std::mem::size_of::<(String, Style)>();
        bytes += spans.iter().map(|(text, _)| text.capacity()).sum::<usize>();
    }
    if let Some(image) = &line.image {
        bytes += image.label.capacity();
    }
    bytes
}

/// One visible image placement for the interactive graphics overlay.
#[derive(Debug, Clone)]
pub struct GraphicsSlot {
    pub source: replen_ui::show_media::MediaSource,
    pub label: String,
    pub x: usize,
    pub y: usize,
    pub cols: usize,
    pub rows: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FlowAlign {
    Left,
}

impl FlowLine {
    fn plain(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: text.into(),
            style,
            spans: None,
            bg: None,
            align: FlowAlign::Left,
            source_range: None,
            source_block: None,
            image: None,
            card_reveal: None,
        }
    }

    fn styled(text: impl Into<String>, style: Style, bg: Option<Style>, align: FlowAlign) -> Self {
        Self {
            text: text.into(),
            style,
            spans: None,
            bg,
            align,
            source_range: None,
            source_block: None,
            image: None,
            card_reveal: None,
        }
    }
}

fn push_highlighted_block(
    flow: &mut Vec<FlowLine>,
    lines: Vec<Vec<(String, Style)>>,
    base: Style,
    bg: Option<Style>,
    align: FlowAlign,
) {
    for spans in lines {
        let plain: String = spans.iter().map(|(chunk, _)| chunk.as_str()).collect();
        flow.push(FlowLine {
            text: plain,
            style: base,
            spans: Some(spans),
            bg,
            align,
            source_range: None,
            source_block: None,
            image: None,
            card_reveal: None,
        });
    }
}

#[cfg(test)]
fn ordered_item(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let (number, rest) = trimmed.split_once('.')?;
    if number.is_empty() || !number.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    rest.strip_prefix(' ').map(str::trim_start)
}

#[cfg(test)]
fn task_item(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))?;
    rest.strip_prefix("[ ] ")
        .or_else(|| rest.strip_prefix("[x] "))
        .or_else(|| rest.strip_prefix("[X] "))
}

/// Inline spans for emphasis, code and links. The label is shown for a link
/// and the destination stays visible as text. ESC controls are replaced with
/// a visible middle dot before reaching the cell buffer.
#[cfg(test)]
fn inline_spans(line: &str, theme: &Theme, base: Style) -> Vec<(String, Style)> {
    const BACKTICK: char = '\u{0060}';
    let mut spans: Vec<(String, Style)> = Vec::new();
    let mut current = String::new();
    let mut in_code = false;
    let mut in_bold = false;
    let mut in_italic = false;
    let style = |code: bool, bold: bool, italic: bool| {
        if code {
            return fg(theme, "accent");
        }
        let mut style = base;
        if bold {
            style = style.bold();
        }
        if italic {
            style = style.italic();
        }
        style
    };
    let chars: Vec<char> = line.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\u{001b}' {
            current.push('·');
            index += 1;
            continue;
        }
        if ch == BACKTICK {
            if !current.is_empty() {
                spans.push((
                    std::mem::take(&mut current),
                    style(in_code, in_bold, in_italic),
                ));
            }
            in_code = !in_code;
            index += 1;
            continue;
        }
        if !in_code && ch == '*' && chars.get(index + 1) == Some(&'*') {
            if !current.is_empty() {
                spans.push((
                    std::mem::take(&mut current),
                    style(in_code, in_bold, in_italic),
                ));
            }
            in_bold = !in_bold;
            index += 2;
            continue;
        }
        if !in_code && ch == '*' {
            if !current.is_empty() {
                spans.push((
                    std::mem::take(&mut current),
                    style(in_code, in_bold, in_italic),
                ));
            }
            in_italic = !in_italic;
            index += 1;
            continue;
        }
        if !in_code
            && ch == '['
            && let Some(close) = chars[index + 1..].iter().position(|c| *c == ']')
        {
            let label_end = index + 1 + close;
            if chars.get(label_end + 1) == Some(&'(')
                && let Some(paren) = chars[label_end + 2..].iter().position(|c| *c == ')')
            {
                let label: String = chars[index + 1..label_end].iter().collect();
                let destination: String =
                    chars[label_end + 2..label_end + 2 + paren].iter().collect();
                if !current.is_empty() {
                    spans.push((
                        std::mem::take(&mut current),
                        style(in_code, in_bold, in_italic),
                    ));
                }
                spans.push((label, style(false, in_bold, in_italic)));
                spans.push((format!(" ({destination})"), fg(theme, "muted")));
                index = label_end + 2 + paren + 1;
                continue;
            }
        }
        current.push(ch);
        index += 1;
    }
    if !current.is_empty() {
        spans.push((current, style(in_code, in_bold, in_italic)));
    }
    if spans.is_empty() {
        spans.push((String::new(), base));
    }
    spans
}

#[cfg(test)]
fn table_cells(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let inner = trimmed.trim_matches('|');
    let cells: Vec<String> = inner
        .split('|')
        .map(|cell| cell.trim().to_owned())
        .collect();
    if cells.len() < 2 {
        return None;
    }
    Some(cells)
}

#[cfg(test)]
fn is_table_separator(cells: &[String]) -> bool {
    cells.iter().all(|cell| {
        let trimmed = cell.trim_matches(':');
        trimmed.len() >= 3 && trimmed.chars().all(|ch| ch == '-')
    })
}

/// Render a table row when it fits; fall back to stacked "header: value" rows
/// on narrow terminals instead of clipping cells.
fn render_table(
    flow: &mut Vec<FlowLine>,
    header: &[String],
    rows: &[Vec<String>],
    theme: &Theme,
    wrap_w: usize,
    base: Style,
    header_style: Style,
) {
    let _ = theme;
    let joined = |cells: &[String]| format!("  {}", cells.join(" │ "));
    let widest = rows
        .iter()
        .map(|row| joined(row).chars().count())
        .chain(std::iter::once(joined(header).chars().count()))
        .max()
        .unwrap_or(0);
    if widest <= wrap_w {
        for (index, row) in std::iter::once(header)
            .chain(rows.iter().map(Vec::as_slice))
            .enumerate()
        {
            let style = if index == 0 { header_style } else { base };
            flow.push(FlowLine::plain(joined(row), style));
        }
        return;
    }
    for row in rows {
        for (column, value) in row.iter().enumerate() {
            let label = header.get(column).map_or("", String::as_str);
            let label = label.trim_matches('*').trim();
            let line = if label.is_empty() {
                format!("  {value}")
            } else {
                format!("  {label}: {value}")
            };
            for wrapped in wrap(&line, wrap_w) {
                flow.push(FlowLine::plain(wrapped, base));
            }
        }
        flow.push(FlowLine::plain("", base));
    }
    if rows.is_empty() {
        flow.push(FlowLine::plain(joined(header), header_style));
    }
}

#[derive(Clone, Copy)]
struct FlowStyle {
    base: Style,
    bg: Option<Style>,
    align: FlowAlign,
}

#[derive(Clone, Copy)]
struct MarkdownListContext {
    ordered_start: Option<u64>,
    range: Option<(usize, usize)>,
}

fn push_markdown_cached(
    flow: &mut Vec<FlowLine>,
    view: &ViewState,
    source: &str,
    theme: &Theme,
    wrap_w: usize,
    style: FlowStyle,
    strip_markers: StripMarkers,
) {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    wrap_w.hash(&mut hasher);
    strip_markers.strips().hash(&mut hasher);
    style.base.hash(&mut hasher);
    style.bg.hash(&mut hasher);
    style.align.hash(&mut hasher);
    theme.name.hash(&mut hasher);
    let key = hasher.finish();
    if let Some(cached) = view.markdown_cache.borrow().get(key) {
        flow.extend(cached.iter().cloned());
        return;
    }
    let before = flow.len();
    push_markdown_with_fences(flow, source, theme, wrap_w, style, strip_markers);
    let rendered = flow[before..].to_vec();
    view.markdown_cache.borrow_mut().insert(key, rendered);
}

fn inline_style(kind: &replen_ui::markdown::InlineKind, theme: &Theme, base: Style) -> Style {
    use replen_ui::markdown::InlineKind;
    match kind {
        InlineKind::Code => fg(theme, "accent"),
        InlineKind::Math => fg(theme, "accent").italic(),
        InlineKind::Strong => base.bold(),
        InlineKind::Emphasis => base.italic(),
        InlineKind::Strikethrough => base.dim(),
        InlineKind::Muted => fg(theme, "muted"),
        InlineKind::Text | InlineKind::Link { .. } => base,
    }
}

fn char_display_width(ch: char) -> usize {
    unicode_width::UnicodeWidthChar::width(ch)
        .unwrap_or(1)
        .max(1)
}

fn split_hard_lines(
    spans: &[replen_ui::markdown::InlineSpan],
    theme: &Theme,
    base: Style,
    override_style: Option<Style>,
) -> Vec<Vec<Vec<(char, Style)>>> {
    let mut hard_lines: Vec<Vec<Vec<(char, Style)>>> = vec![Vec::new()];
    let mut word: Vec<(char, Style)> = Vec::new();
    for span in spans {
        let style = override_style.unwrap_or_else(|| inline_style(&span.kind, theme, base));
        for ch in span.text.chars() {
            if ch == '\n' {
                if !word.is_empty()
                    && let Some(line) = hard_lines.last_mut()
                {
                    line.push(std::mem::take(&mut word));
                }
                hard_lines.push(Vec::new());
            } else if ch.is_whitespace() {
                if !word.is_empty()
                    && let Some(line) = hard_lines.last_mut()
                {
                    line.push(std::mem::take(&mut word));
                }
            } else {
                word.push((ch, style));
            }
        }
    }
    if !word.is_empty()
        && let Some(line) = hard_lines.last_mut()
    {
        line.push(word);
    }
    hard_lines
}

fn wrap_hard_line(
    words: Vec<Vec<(char, Style)>>,
    max_width: usize,
    base: Style,
    out: &mut Vec<Vec<(String, Style)>>,
) {
    let mut line: Vec<(char, Style)> = Vec::new();
    let mut line_width = 0usize;
    for word in words {
        let word_width: usize = word.iter().map(|(ch, _)| char_display_width(*ch)).sum();
        if line_width > 0 && line_width + 1 + word_width > max_width {
            out.push(chars_to_spans(std::mem::take(&mut line), base));
            line_width = 0;
        } else if line_width > 0 {
            line.push((' ', base));
            line_width += 1;
        }
        if word_width <= max_width {
            for (ch, style) in word {
                line.push((ch, style));
                line_width += char_display_width(ch);
            }
            continue;
        }
        if !line.is_empty() {
            out.push(chars_to_spans(std::mem::take(&mut line), base));
            line_width = 0;
        }
        let mut pieces: Vec<Vec<(char, Style)>> = Vec::new();
        let mut piece: Vec<(char, Style)> = Vec::new();
        for (ch, style) in word {
            piece.push((ch, style));
            if crate::paint::is_soft_wrap_break(ch) {
                pieces.push(std::mem::take(&mut piece));
            }
        }
        if !piece.is_empty() {
            pieces.push(piece);
        }
        for piece in pieces {
            let piece_width: usize = piece.iter().map(|(ch, _)| char_display_width(*ch)).sum();
            if piece_width > max_width {
                for (ch, style) in piece {
                    let cw = char_display_width(ch);
                    if line_width + cw > max_width && line_width > 0 {
                        out.push(chars_to_spans(std::mem::take(&mut line), base));
                        line_width = 0;
                    }
                    line.push((ch, style));
                    line_width += cw;
                }
                continue;
            }
            if line_width > 0 && line_width + piece_width > max_width {
                out.push(chars_to_spans(std::mem::take(&mut line), base));
                line_width = 0;
            }
            for (ch, style) in piece {
                line_width += char_display_width(ch);
                line.push((ch, style));
            }
        }
    }
    out.push(chars_to_spans(line, base));
}

fn wrapped_inline_lines(
    spans: &[replen_ui::markdown::InlineSpan],
    theme: &Theme,
    width: usize,
    base: Style,
    override_style: Option<Style>,
) -> Vec<Vec<(String, Style)>> {
    let hard_lines = split_hard_lines(spans, theme, base, override_style);
    let max_width = width.max(1);
    let mut out = Vec::new();
    for words in hard_lines {
        wrap_hard_line(words, max_width, base, &mut out);
    }
    if out.is_empty() {
        out.push(vec![(String::new(), base)]);
    }
    out
}

fn chars_to_spans(chars: Vec<(char, Style)>, base: Style) -> Vec<(String, Style)> {
    let mut spans: Vec<(String, Style)> = Vec::new();
    for (ch, style) in chars {
        if let Some((text, last_style)) = spans.last_mut()
            && *last_style == style
        {
            text.push(ch);
        } else {
            spans.push((ch.to_string(), style));
        }
    }
    if spans.is_empty() {
        spans.push((String::new(), base));
    }
    spans
}

fn push_inline_lines(
    flow: &mut Vec<FlowLine>,
    spans: &[replen_ui::markdown::InlineSpan],
    theme: &Theme,
    wrap_w: usize,
    style: FlowStyle,
    override_style: Option<Style>,
    source_range: Option<(usize, usize)>,
) {
    for chunks in wrapped_inline_lines(spans, theme, wrap_w, style.base, override_style) {
        let plain: String = chunks.iter().map(|(chunk, _)| chunk.as_str()).collect();
        flow.push(FlowLine {
            text: plain,
            style: style.base,
            spans: Some(chunks),
            bg: style.bg,
            align: style.align,
            source_range,
            source_block: None,
            image: None,
            card_reveal: None,
        });
    }
}

fn push_prefixed_inline(
    flow: &mut Vec<FlowLine>,
    prefix: &str,
    spans: &[replen_ui::markdown::InlineSpan],
    theme: &Theme,
    wrap_w: usize,
    style: FlowStyle,
    source_range: Option<(usize, usize)>,
) {
    let prefix_width = text_width(prefix);
    let lines = wrapped_inline_lines(
        spans,
        theme,
        wrap_w.saturating_sub(prefix_width).max(1),
        style.base,
        None,
    );
    let continuation = " ".repeat(prefix_width);
    for (index, chunks) in lines.into_iter().enumerate() {
        let lead = if index == 0 {
            prefix
        } else {
            continuation.as_str()
        };
        let lead_style = if index == 0 && !prefix.trim().is_empty() && !prefix.starts_with("http") {
            fg(theme, "accent").bold()
        } else {
            style.base
        };
        let mut all = vec![(lead.to_owned(), lead_style)];
        all.extend(chunks);
        let plain: String = all.iter().map(|(chunk, _)| chunk.as_str()).collect();
        flow.push(FlowLine {
            text: plain,
            style: style.base,
            spans: Some(all),
            bg: style.bg,
            align: style.align,
            source_range,
            source_block: None,
            image: None,
            card_reveal: None,
        });
    }
}

fn render_markdown_code_block(
    flow: &mut Vec<FlowLine>,
    language: Option<&str>,
    text: &str,
    theme: &Theme,
    wrap_w: usize,
    style: FlowStyle,
    range: Option<(usize, usize)>,
) {
    if let Some(lang) = language.filter(|lang| !lang.trim().is_empty()) {
        let mut label = FlowLine::plain(format!("  {}", lang.trim()), fg(theme, "muted"));
        label.source_range = range;
        flow.push(label);
    }
    let lines = highlighted_fence_lines(
        text,
        language.unwrap_or(""),
        theme,
        wrap_w.saturating_sub(2),
    );
    let before = flow.len();
    push_highlighted_block(
        flow,
        lines,
        style.base,
        Some(solid(theme, "surface", "text")),
        style.align,
    );
    for line in &mut flow[before..] {
        line.source_range = range;
    }
}

fn render_markdown_blocks(
    flow: &mut Vec<FlowLine>,
    blocks: &[replen_ui::markdown::MarkdownBlock],
    theme: &Theme,
    wrap_w: usize,
    style: FlowStyle,
    depth: usize,
) {
    use replen_ui::markdown::MarkdownBlockKind;
    for block in blocks {
        let range = Some((block.range.start, block.range.end));
        match &block.kind {
            MarkdownBlockKind::Paragraph(spans) => {
                push_inline_lines(flow, spans, theme, wrap_w, style, None, range);
            }
            MarkdownBlockKind::Heading { spans, .. } => {
                push_inline_lines(
                    flow,
                    spans,
                    theme,
                    wrap_w,
                    style,
                    Some(fg(theme, "accent").bold()),
                    range,
                );
            }
            MarkdownBlockKind::CodeBlock { language, text } => {
                render_markdown_code_block(
                    flow,
                    language.as_deref(),
                    text,
                    theme,
                    wrap_w,
                    style,
                    range,
                );
            }
            MarkdownBlockKind::Rule => {
                flow.push(FlowLine::plain(
                    "─".repeat(wrap_w.max(3)),
                    fg(theme, "border"),
                ));
                if let Some(line) = flow.last_mut() {
                    line.source_range = range;
                }
            }
            MarkdownBlockKind::BlockQuote(inner) => {
                let mut quoted = Vec::new();
                render_markdown_blocks(
                    &mut quoted,
                    inner,
                    theme,
                    wrap_w.saturating_sub(4),
                    style,
                    depth,
                );
                for mut line in quoted {
                    line.text = format!("  │ {}", line.text);
                    line.spans = None;
                    line.style = fg(theme, "muted");
                    line.source_range = range;
                    flow.push(line);
                }
            }
            MarkdownBlockKind::List {
                ordered_start,
                items,
            } => {
                let context = MarkdownListContext {
                    ordered_start: *ordered_start,
                    range,
                };
                render_markdown_list(flow, items, theme, wrap_w, style, depth, context);
            }
            MarkdownBlockKind::Table { header, rows } => {
                let before = flow.len();
                render_table(
                    flow,
                    header,
                    rows,
                    theme,
                    wrap_w,
                    style.base,
                    fg(theme, "accent").bold(),
                );
                for line in &mut flow[before..] {
                    line.source_range = range;
                }
            }
        }
    }
}

fn render_markdown_list(
    flow: &mut Vec<FlowLine>,
    items: &[replen_ui::markdown::MarkdownItem],
    theme: &Theme,
    wrap_w: usize,
    style: FlowStyle,
    depth: usize,
    context: MarkdownListContext,
) {
    use replen_ui::markdown::MarkdownBlockKind;
    let indent = "  ".repeat(depth + 1);
    for (index, item) in items.iter().enumerate() {
        let marker = context.ordered_start.map_or_else(
            || String::from("•"),
            |start| format!("{}", start + index as u64),
        );
        let separator = if context.ordered_start.is_some() {
            ". "
        } else {
            " "
        };
        let prefix = format!("{indent}{marker}{separator}");
        let mut rendered_any = false;
        for block in &item.blocks {
            match &block.kind {
                MarkdownBlockKind::Paragraph(spans) => {
                    let before = flow.len();
                    if rendered_any {
                        push_prefixed_inline(
                            flow,
                            &format!("{indent}  "),
                            spans,
                            theme,
                            wrap_w,
                            style,
                            context.range,
                        );
                    } else {
                        push_prefixed_inline(
                            flow,
                            &prefix,
                            spans,
                            theme,
                            wrap_w,
                            style,
                            context.range,
                        );
                    }
                    for line in &mut flow[before..] {
                        line.source_range = context.range;
                    }
                    rendered_any = true;
                }
                MarkdownBlockKind::List {
                    ordered_start,
                    items,
                } => {
                    let nested = MarkdownListContext {
                        ordered_start: *ordered_start,
                        range: context.range,
                    };
                    render_markdown_list(flow, items, theme, wrap_w, style, depth + 1, nested);
                    rendered_any = true;
                }
                _ => {
                    let before = flow.len();
                    render_markdown_blocks(
                        flow,
                        std::slice::from_ref(block),
                        theme,
                        wrap_w.saturating_sub(indent.chars().count()),
                        style,
                        depth,
                    );
                    for line in &mut flow[before..] {
                        line.source_range = context.range;
                    }
                    rendered_any = true;
                }
            }
        }
        if !rendered_any {
            let mut line = FlowLine::plain(prefix, style.base);
            line.source_range = context.range;
            flow.push(line);
        }
    }
}

/// Render Markdown through the shared CommonMark/GFM display model, keeping
/// block and inline source byte ranges for selection and source copy.
fn push_markdown_with_fences(
    flow: &mut Vec<FlowLine>,
    source: &str,
    theme: &Theme,
    wrap_w: usize,
    style: FlowStyle,
    strip_markers: StripMarkers,
) {
    let _ = strip_markers;
    let document = replen_ui::markdown::parse_markdown(source);
    render_markdown_blocks(flow, &document.blocks, theme, wrap_w, style, 0);
}

/// Render attached artifacts: diffs keep +/− gutters and tinted backgrounds
/// with AST-highlighted tokens; code files are syntax highlighted by filename.
fn push_say_artifacts(
    flow: &mut Vec<FlowLine>,
    block: &Value,
    theme: &Theme,
    wrap_w: usize,
    base: Style,
) {
    let Some(artifacts) = block.get("artifacts").and_then(Value::as_array) else {
        return;
    };
    for artifact in artifacts {
        let content = text(artifact, "content");
        if content.is_empty() {
            continue;
        }
        let filename = text(artifact, "filename");
        let title = artifact
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(filename);
        let summary = artifact
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("");
        let header = if summary.is_empty() {
            format!("diff {title}")
        } else {
            format!("diff {title}  {summary}")
        };
        flow.push(FlowLine::plain(header, fg(theme, "accent").bold()));
        let explicit_language = text(artifact, "language");
        let language = Language::detect(explicit_language).or_else(|| Language::detect(filename));
        if content.contains("diff --git")
            || content.starts_with("--- ")
            || content.starts_with("@@")
        {
            for line in highlighted_diff_lines(content, theme, language, wrap_w.saturating_sub(1)) {
                let plain: String = line.spans.iter().map(|(chunk, _)| chunk.as_str()).collect();
                let style = line.spans.first().map_or(base, |(_, style)| *style);
                flow.push(FlowLine {
                    text: plain,
                    style,
                    spans: Some(line.spans),
                    bg: None,
                    align: FlowAlign::Left,
                    source_range: None,
                    source_block: None,
                    image: None,
                    card_reveal: None,
                });
            }
        } else {
            let lines = language.map_or_else(
                || {
                    highlighted_fence_lines(
                        content,
                        explicit_language,
                        theme,
                        wrap_w.saturating_sub(2),
                    )
                },
                |language| {
                    highlighted_code_lines_for(content, language, theme, wrap_w.saturating_sub(2))
                },
            );
            push_highlighted_block(
                flow,
                lines,
                base,
                Some(solid(theme, "surface", "text")),
                FlowAlign::Left,
            );
        }
        flow.push(FlowLine::plain("", base));
    }
}

/// Cell keys and default-open states present in a snapshot.
pub(crate) fn cell_states(snapshot: &Value) -> Vec<(String, bool)> {
    let mut states = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut add = |key: String, default_open: bool| {
        if seen.insert(key.clone()) {
            states.push((key, default_open));
        }
    };
    if let Some(blocks) = snapshot.get("transcript").and_then(Value::as_array) {
        let start = crate::transcript_window::transcript_start(snapshot);
        for (index, block) in blocks.iter().enumerate() {
            if text(block, "type") == "cell" {
                add(
                    cell_key(block, start.saturating_add(index)),
                    cell_default_expanded(block),
                );
            }
        }
    }
    if let Some(cells) = snapshot
        .get("repl")
        .and_then(|repl| repl.get("cells"))
        .and_then(Value::as_array)
    {
        for (index, cell) in cells.iter().enumerate() {
            add(cell_key(cell, index), cell_default_expanded(cell));
        }
    }
    if let Some(terminals) = snapshot.get("terminals").and_then(Value::as_array) {
        for terminal in terminals {
            let terminal_id = terminal.get("id").and_then(Value::as_str).unwrap_or("main");
            let mut order = Vec::new();
            let mut runs: std::collections::BTreeMap<String, String> =
                std::collections::BTreeMap::new();
            for event in terminal
                .get("events")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let kind = event.get("kind").and_then(Value::as_str).unwrap_or("");
                if kind == "run_started" {
                    let payload = event.get("payload").unwrap_or(&Value::Null);
                    let run_id = payload
                        .get("run_id")
                        .and_then(Value::as_str)
                        .unwrap_or("run")
                        .to_owned();
                    if !runs.contains_key(&run_id) {
                        order.push(run_id.clone());
                    }
                    let state = payload
                        .get("state")
                        .and_then(Value::as_str)
                        .unwrap_or("running")
                        .to_owned();
                    runs.insert(run_id, state);
                } else if kind == "run_finished" {
                    let payload = event.get("payload").unwrap_or(&Value::Null);
                    let run_id = payload
                        .get("run_id")
                        .and_then(Value::as_str)
                        .unwrap_or("run")
                        .to_owned();
                    if !runs.contains_key(&run_id) {
                        order.push(run_id.clone());
                    }
                    let state = payload
                        .get("run_state")
                        .and_then(Value::as_str)
                        .unwrap_or("ok")
                        .to_owned();
                    runs.insert(run_id, state);
                }
            }
            for run_id in order {
                let state = runs.get(&run_id).map_or("running", String::as_str);
                add(run_key(terminal_id, &run_id), state == "error");
            }
        }
    }
    states
}

fn snapshot_has_cells(snapshot: &Value) -> bool {
    snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .is_some_and(|blocks| blocks.iter().any(|block| text(block, "type") == "cell"))
        || snapshot
            .get("repl")
            .and_then(|repl| repl.get("cells"))
            .and_then(Value::as_array)
            .is_some_and(|cells| !cells.is_empty())
        || snapshot
            .get("terminals")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty())
}

fn show_line(flow: &mut Vec<FlowLine>, line: impl Into<String>, style: Style, bg: Option<Style>) {
    flow.push(FlowLine::styled(line, style, bg, FlowAlign::Left));
}

fn show_spans_line(
    flow: &mut Vec<FlowLine>,
    spans: Vec<(String, Style)>,
    base: Style,
    bg: Option<Style>,
) {
    let text: String = spans.iter().map(|(chunk, _)| chunk.as_str()).collect();
    flow.push(FlowLine {
        text,
        style: base,
        spans: Some(spans),
        bg,
        align: FlowAlign::Left,
        source_range: None,
        source_block: None,
        image: None,
        card_reveal: None,
    });
}

const SHOW_INDENT: &str = "  ";

/// Reserve a block of rows for one inline image overlay.
fn push_image_slot(
    flow: &mut Vec<FlowLine>,
    source: &replen_ui::show_media::MediaSource,
    label: &str,
    rows: usize,
    base: Style,
    surface: Option<Style>,
) {
    for row in 0..rows.max(1) {
        let mut line = FlowLine::styled("", base, surface, FlowAlign::Left);
        if row == 0 {
            line.text = format!("{SHOW_INDENT}[image: {label}]");
            line.image = Some(ImageSlot {
                source: (*source).clone(),
                label: label.to_owned(),
                rows,
            });
        }
        flow.push(line);
    }
}

fn show_packet_line(flow: &mut Vec<FlowLine>, line: &str, style: Style, bg: Option<Style>) {
    show_line(flow, format!("{SHOW_INDENT}{line}"), style, bg);
}

fn insert_show_header(
    flow: &mut Vec<FlowLine>,
    start: usize,
    header: &str,
    style: Style,
    bg: Option<Style>,
) {
    flow.insert(
        start,
        FlowLine::styled(format!("{SHOW_INDENT}{header}"), style, bg, FlowAlign::Left),
    );
}

fn indent_flow_lines(flow: &mut [FlowLine], start: usize, base: Style) {
    for line in &mut flow[start..] {
        line.text.insert_str(0, SHOW_INDENT);
        if let Some(spans) = &mut line.spans {
            spans.insert(0, (String::from(SHOW_INDENT), base));
        }
    }
}

fn show_field(
    flow: &mut Vec<FlowLine>,
    label: &str,
    value: &str,
    wrap_w: usize,
    base: Style,
    bg: Option<Style>,
) {
    if !value.is_empty() {
        push_show_plain(flow, &format!("{label}: {value}"), wrap_w, base, bg);
    }
}

fn push_show_plain(
    flow: &mut Vec<FlowLine>,
    source: &str,
    wrap_w: usize,
    base: Style,
    bg: Option<Style>,
) {
    for line in source.lines() {
        for wrapped in wrap(line, wrap_w.saturating_sub(4)) {
            show_packet_line(flow, &wrapped, base, bg);
        }
    }
}

fn push_show_log(
    flow: &mut Vec<FlowLine>,
    lines: &[String],
    wrap_w: usize,
    base: Style,
    muted: Style,
    bg: Option<Style>,
) {
    let width = lines.len().max(1).to_string().len();
    for (index, line) in lines.iter().enumerate() {
        let number = format!("{:>width$}", index + 1);
        let avail = wrap_w.saturating_sub(width + 7);
        let wrapped = wrap(line, avail.max(8));
        for (part, wrapped_line) in wrapped.into_iter().enumerate() {
            let prefix = if part == 0 {
                format!("  {number} \u{2502} ")
            } else {
                format!("  {} \u{2502} ", " ".repeat(width))
            };
            show_spans_line(flow, vec![(prefix, muted), (wrapped_line, base)], base, bg);
        }
    }
}

fn push_show_json_line(
    flow: &mut Vec<FlowLine>,
    line: &str,
    theme: &Theme,
    base: Style,
    muted: Style,
    bg: Option<Style>,
) {
    let key_style = fg(theme, "accent").bold();
    let string_style = fg(theme, "success");
    let number_style = fg(theme, "warning");
    let keyword_style = fg(theme, "danger").bold();
    let mut spans: Vec<(String, Style)> = vec![(String::from("  "), base)];
    let chars: Vec<char> = line.chars().collect();
    let mut index = 0usize;
    let push = |spans: &mut Vec<(String, Style)>, text: String, style: Style| {
        if let Some((last, last_style)) = spans.last_mut()
            && *last_style == style
        {
            last.push_str(&text);
        } else {
            spans.push((text, style));
        }
    };
    while index < chars.len() {
        let ch = chars[index];
        if ch == '"' {
            let start = index;
            index += 1;
            while index < chars.len() {
                if chars[index] == '\\' {
                    index = (index + 2).min(chars.len());
                    continue;
                }
                if chars[index] == '"' {
                    index += 1;
                    break;
                }
                index += 1;
            }
            let token: String = chars[start..index].iter().collect();
            let mut next = index;
            while next < chars.len() && chars[next].is_whitespace() {
                next += 1;
            }
            let is_key = next < chars.len() && chars[next] == ':';
            let style = if is_key { key_style } else { string_style };
            push(&mut spans, token, style);
        } else if ch.is_ascii_digit()
            || (ch == '-' && index + 1 < chars.len() && chars[index + 1].is_ascii_digit())
        {
            let start = index;
            index += 1;
            while index < chars.len()
                && (chars[index].is_ascii_digit()
                    || matches!(chars[index], '.' | 'e' | 'E' | '+' | '-'))
            {
                index += 1;
            }
            push(
                &mut spans,
                chars[start..index].iter().collect(),
                number_style,
            );
        } else if ch.is_ascii_alphabetic() {
            let start = index;
            index += 1;
            while index < chars.len() && chars[index].is_ascii_alphabetic() {
                index += 1;
            }
            let token: String = chars[start..index].iter().collect();
            let style = if matches!(token.as_str(), "true" | "false" | "null") {
                keyword_style
            } else {
                base
            };
            push(&mut spans, token, style);
        } else {
            let style = if ch.is_whitespace() { base } else { muted };
            push(&mut spans, ch.to_string(), style);
            index += 1;
        }
    }
    show_spans_line(flow, spans, base, bg);
}
fn push_show_diff(
    flow: &mut Vec<FlowLine>,
    value: &Value,
    theme: &Theme,
    wrap_w: usize,
    muted: Style,
    bg: Option<Style>,
) -> (String, usize, usize) {
    let path = text(value, "path");
    let add_style = fg(theme, "diff-add");
    let remove_style = fg(theme, "diff-remove");
    let mut added_total = 0usize;
    let mut removed_total = 0usize;
    if let Some(hunks) = value.get("hunks").and_then(Value::as_array) {
        for hunk in hunks {
            let line_no = hunk.get("line").and_then(Value::as_u64).unwrap_or(0);
            let removed: Vec<&str> = hunk
                .get("removed")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let added: Vec<&str> = hunk
                .get("added")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            removed_total += removed.len();
            added_total += added.len();
            show_packet_line(flow, &format!("@@ {line_no} @@"), muted, bg);
            for line in removed {
                let parts = wrap(line, wrap_w.saturating_sub(6).max(8));
                for (part, wrapped) in parts.into_iter().enumerate() {
                    let prefix = if part == 0 { "  - " } else { "    " };
                    show_line(flow, format!("{prefix}{wrapped}"), remove_style, bg);
                }
            }
            for line in added {
                let parts = wrap(line, wrap_w.saturating_sub(6).max(8));
                for (part, wrapped) in parts.into_iter().enumerate() {
                    let prefix = if part == 0 { "  + " } else { "    " };
                    show_line(flow, format!("{prefix}{wrapped}"), add_style, bg);
                }
            }
        }
    }
    (path.to_owned(), added_total, removed_total)
}

fn show_table_pad(text: &str, width: usize, right: TableAlign) -> String {
    let clipped = clip_ellipsis(text, width);
    let pad = width.saturating_sub(text_width(&clipped));
    if right.is_right() {
        format!("{}{clipped}", " ".repeat(pad))
    } else {
        format!("{clipped}{}", " ".repeat(pad))
    }
}

fn show_table_right_aligned(rows: &[Vec<String>], visible: usize) -> Vec<bool> {
    (0..visible)
        .map(|col| {
            let mut any = false;
            for row in rows {
                let Some(cell) = row.get(col) else {
                    continue;
                };
                let trimmed = cell.trim();
                if trimmed.is_empty() {
                    continue;
                }
                any = true;
                if trimmed.parse::<f64>().is_err() {
                    return false;
                }
            }
            any
        })
        .collect()
}

fn push_show_table(
    flow: &mut Vec<FlowLine>,
    value: &Value,
    wrap_w: usize,
    base: Style,
    muted: Style,
    accent: Style,
    bg: Option<Style>,
) -> (usize, usize) {
    let headers: Vec<String> = value
        .get("headers")
        .and_then(Value::as_array)
        .map_or_default(|items| items.iter().map(show_cell_text).collect());
    let rows: Vec<Vec<String>> =
        value
            .get("rows")
            .and_then(Value::as_array)
            .map_or_default(|items| {
                items
                    .iter()
                    .filter_map(Value::as_array)
                    .map(|cells| cells.iter().map(show_cell_text).collect())
                    .collect()
            });
    let mut columns = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    while columns > 1
        && headers.get(columns - 1).is_none_or(String::is_empty)
        && rows
            .iter()
            .all(|row| row.get(columns - 1).is_none_or(String::is_empty))
    {
        columns -= 1;
    }
    if columns == 0 {
        return (0, 0);
    }
    let sep = " \u{2502} ";
    let sep_w = text_width(sep);
    let avail = wrap_w.saturating_sub(2).max(8);
    let mut widths = vec![1usize; columns];
    for (col, width) in widths.iter_mut().enumerate() {
        let mut w = headers.get(col).map_or(0, |cell| text_width(cell));
        for row in &rows {
            if let Some(cell) = row.get(col) {
                w = w.max(text_width(cell));
            }
        }
        *width = w.max(1);
    }
    while widths.iter().sum::<usize>() + sep_w * columns.saturating_sub(1) > avail {
        let widest = widths
            .iter()
            .enumerate()
            .filter(|(_, width)| **width > 4)
            .max_by_key(|(_, width)| **width)
            .map(|(index, _)| index);
        let Some(index) = widest else {
            break;
        };
        widths[index] -= 1;
    }
    let mut visible = columns;
    while visible > 1 && widths[..visible].iter().sum::<usize>() + sep_w * (visible - 1) > avail {
        visible -= 1;
    }
    let right_aligned = show_table_right_aligned(&rows, visible);
    let format_row = |cells: &[String]| -> String {
        (0..visible)
            .map(|col| {
                let cell = cells.get(col).map_or("", String::as_str);
                show_table_pad(cell, widths[col], TableAlign::from(right_aligned[col]))
            })
            .collect::<Vec<_>>()
            .join(sep)
    };
    if !headers.is_empty() {
        show_packet_line(flow, &format_row(&headers), accent.bold(), bg);
        let rule_line = widths[..visible]
            .iter()
            .map(|width| "\u{2500}".repeat(*width))
            .collect::<Vec<_>>()
            .join("\u{2500}\u{253c}\u{2500}");
        show_packet_line(flow, &rule_line, muted, bg);
    }
    for row in &rows {
        show_packet_line(flow, &format_row(row), base, bg);
    }
    (visible, rows.len())
}
fn show_tree_sort(nodes: &[Value], indices: &mut [usize]) {
    indices.sort_by_key(|index| text(&nodes[*index], "path").to_ascii_lowercase());
}

fn show_tree_parent(nodes: &[Value], index: usize) -> Option<usize> {
    let parent = nodes
        .get(index)?
        .get("parent")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())?;
    (parent < nodes.len() && parent != index).then_some(parent)
}

fn show_tree_has_cycle(nodes: &[Value], index: usize) -> bool {
    let mut current = index;
    let mut seen = std::collections::BTreeSet::new();
    loop {
        if !seen.insert(current) {
            return true;
        }
        let Some(parent) = show_tree_parent(nodes, current) else {
            return false;
        };
        if parent == index {
            return true;
        }
        current = parent;
    }
}

#[derive(Clone, Copy)]
struct ShowTreeStyle<'a> {
    theme: &'a Theme,
    base: Style,
    accent: Style,
    bg: Option<Style>,
    wrap_w: usize,
}

fn push_show_tree_node(
    flow: &mut Vec<FlowLine>,
    nodes: &[Value],
    children: &[Vec<usize>],
    index: usize,
    ancestors: &[bool],
    last: TreeLast,
    style: ShowTreeStyle<'_>,
) {
    let ShowTreeStyle {
        theme,
        base,
        accent,
        bg,
        wrap_w,
    } = style;
    let node = &nodes[index];
    let mut guide = String::from("  ");
    for ancestor_last in ancestors {
        guide.push_str(if *ancestor_last { "   " } else { "\u{2502}  " });
    }
    guide.push_str(if last.is_last() {
        "\u{2514}\u{2500} "
    } else {
        "\u{251c}\u{2500} "
    });
    let path = text(node, "path");
    let dir = node.get("dir").and_then(Value::as_bool).unwrap_or(false);
    let mut label_path = path.to_owned();
    if dir && !label_path.ends_with('/') {
        label_path.push('/');
    }
    let status = text(node, "status");
    let mut line = format!("{guide}{label_path}");
    if !status.is_empty() {
        line.push(' ');
        line.push_str(status);
    }
    if let Some(added) = node.get("added").and_then(Value::as_u64) {
        let _ = write!(line, " +{added}");
    }
    if let Some(removed) = node.get("removed").and_then(Value::as_u64) {
        let _ = write!(line, " -{removed}");
    }
    let style = match status {
        "M" | "modified" => fg(theme, "warning").bold(),
        "A" | "added" | "??" => fg(theme, "success").bold(),
        "D" | "deleted" => fg(theme, "danger").bold(),
        "R" | "renamed" => accent.bold(),
        _ if dir => accent.bold(),
        _ => base,
    };
    let line = if text_width(&line) > wrap_w {
        clip_ellipsis(&line, wrap_w)
    } else {
        line
    };
    show_line(flow, line, style, bg);
    let mut next_ancestors = ancestors.to_vec();
    next_ancestors.push(last.is_last());
    let mut kids = children[index].clone();
    show_tree_sort(nodes, &mut kids);
    for (child_pos, child) in kids.iter().enumerate() {
        let child_last = child_pos + 1 == kids.len();
        push_show_tree_node(
            flow,
            nodes,
            children,
            *child,
            &next_ancestors,
            TreeLast::from(child_last),
            ShowTreeStyle {
                theme,
                base,
                accent,
                bg,
                wrap_w,
            },
        );
    }
}

fn push_show_tree(
    flow: &mut Vec<FlowLine>,
    value: &Value,
    wrap_w: usize,
    theme: &Theme,
    base: Style,
    accent: Style,
    bg: Option<Style>,
) -> (String, usize) {
    let root = text(value, "root");
    if !root.is_empty() {
        show_packet_line(flow, root, accent.bold(), bg);
    }
    let nodes = value
        .get("nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let count = nodes.len();
    let cyclic: Vec<bool> = (0..count)
        .map(|index| show_tree_has_cycle(&nodes, index))
        .collect();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut roots = Vec::new();
    for (index, is_cyclic) in cyclic.iter().enumerate() {
        if *is_cyclic {
            roots.push(index);
            continue;
        }
        if let Some(parent) = show_tree_parent(&nodes, index) {
            children[parent].push(index);
        } else {
            roots.push(index);
        }
    }
    show_tree_sort(&nodes, &mut roots);
    let ancestors = Vec::new();
    for (position, index) in roots.iter().enumerate() {
        let last = position + 1 == roots.len();
        push_show_tree_node(
            flow,
            &nodes,
            &children,
            *index,
            &ancestors,
            TreeLast::from(last),
            ShowTreeStyle {
                theme,
                base,
                accent,
                bg,
                wrap_w,
            },
        );
    }
    (root.to_owned(), count)
}
#[derive(Clone, Copy)]
struct ShowStyle<'a> {
    theme: &'a Theme,
    base: Style,
    muted: Style,
    accent: Style,
    surface: Option<Style>,
}

fn show_text_arms(
    flow: &mut Vec<FlowLine>,
    show_kind: &str,
    value: &Value,
    fallback: &str,
    wrap_w: usize,
    style: ShowStyle<'_>,
) {
    let ShowStyle {
        theme,
        base,
        muted,
        accent,
        surface,
    } = style;
    let header_style = accent.bold();
    match show_kind {
        "plain" => {
            let source = value.as_str().unwrap_or(fallback);
            show_packet_line(flow, "show \u{00b7} plain", header_style, surface);
            push_show_plain(flow, source, wrap_w, base, surface);
        }

        "markdown" => {
            let source = value.as_str().unwrap_or(fallback);
            show_packet_line(flow, "show \u{00b7} markdown", header_style, surface);
            let start = flow.len();
            push_markdown_with_fences(
                flow,
                source,
                theme,
                wrap_w,
                FlowStyle {
                    base,
                    bg: surface,
                    align: FlowAlign::Left,
                },
                StripMarkers::Strip,
            );
            indent_flow_lines(flow, start, base);
        }

        "latex" => {
            let source = value.as_str().unwrap_or(fallback);
            show_packet_line(flow, "show \u{00b7} latex", header_style, surface);
            let rendered = replen_ui::math::render_latex(source);
            push_show_plain(flow, &rendered, wrap_w, accent, surface);
        }

        "log" => {
            let lines: Vec<String> = value.get("lines").and_then(Value::as_array).map_or_else(
                || fallback.lines().map(str::to_owned).collect(),
                |items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                },
            );
            show_packet_line(
                flow,
                &format!("show \u{00b7} log  {} lines", lines.len()),
                header_style,
                surface,
            );
            push_show_log(flow, &lines, wrap_w, base, muted, surface);
        }

        "code" => {
            let source = value.as_str().unwrap_or(fallback);
            show_packet_line(
                flow,
                &format!("show \u{00b7} code  {} lines", source.lines().count()),
                header_style,
                surface,
            );
            let lines = highlighted_fence_lines(source, "", theme, wrap_w.saturating_sub(4));
            for spans in lines {
                let mut prefixed = vec![(String::from("  "), base)];
                prefixed.extend(spans);
                show_spans_line(flow, prefixed, base, surface);
            }
        }

        _ => {}
    }
}

fn show_image_arm(
    flow: &mut Vec<FlowLine>,
    value: &Value,
    fallback: &str,
    wrap_w: usize,
    style: ShowStyle<'_>,
) {
    let ShowStyle {
        base,
        muted,
        accent,
        surface,
        ..
    } = style;
    let header_style = accent.bold();
    match replen_ui::show_media::parse_image(value) {
        Ok(image) => {
            show_packet_line(flow, "show \u{00b7} image", header_style, surface);
            show_field(
                flow,
                "source",
                &format!("{} ({})", image.source.label(), image.mime),
                wrap_w,
                base,
                surface,
            );
            if let (Some(width), Some(height)) = (image.width, image.height) {
                show_field(
                    flow,
                    "size",
                    &format!("{width}x{height}"),
                    wrap_w,
                    base,
                    surface,
                );
            }
            show_field(flow, "alt", &image.alt, wrap_w, base, surface);
            show_field(flow, "caption", &image.caption, wrap_w, base, surface);
            if crate::image_protocol::is_pixel(crate::image_protocol::GraphicsProtocol::detect()) {
                push_image_slot(
                    flow,
                    &image.source,
                    &image.source.label(),
                    10,
                    base,
                    surface,
                );
            } else {
                show_packet_line(
                    flow,
                    "[image preview unavailable in terminal]",
                    muted,
                    surface,
                );
            }
        }
        Err(error) => {
            show_packet_line(flow, "show \u{00b7} image", header_style, surface);
            push_show_plain(flow, fallback, wrap_w, base, surface);
            show_field(flow, "media error", &error, wrap_w, muted, surface);
        }
    }
}

fn show_video_arm(
    flow: &mut Vec<FlowLine>,
    value: &Value,
    fallback: &str,
    wrap_w: usize,
    style: ShowStyle<'_>,
) {
    let ShowStyle {
        base,
        muted,
        accent,
        surface,
        ..
    } = style;
    let header_style = accent.bold();
    match replen_ui::show_media::parse_video(value) {
        Ok(video) => {
            show_packet_line(flow, "show \u{00b7} video", header_style, surface);
            show_field(
                flow,
                "source",
                &format!("{} ({})", video.source.label(), video.mime),
                wrap_w,
                base,
                surface,
            );
            if let Some(duration) = video.duration_ms {
                show_field(
                    flow,
                    "duration",
                    &format!("{duration} ms"),
                    wrap_w,
                    base,
                    surface,
                );
            }
            if let Some(poster) = &video.poster {
                show_field(flow, "poster", &poster.label(), wrap_w, base, surface);
            }
            show_field(flow, "poster alt", &video.poster_alt, wrap_w, base, surface);
            show_field(flow, "caption", &video.caption, wrap_w, base, surface);
            if let Some(poster) = &video.poster
                && crate::image_protocol::is_pixel(crate::image_protocol::GraphicsProtocol::detect())
            {
                push_image_slot(flow, poster, &poster.label(), 10, base, surface);
            } else {
                show_packet_line(
                    flow,
                    "[video playback unavailable in terminal]",
                    muted,
                    surface,
                );
            }
        }
        Err(error) => {
            show_packet_line(flow, "show \u{00b7} video", header_style, surface);
            push_show_plain(flow, fallback, wrap_w, base, surface);
            show_field(flow, "media error", &error, wrap_w, muted, surface);
        }
    }
}

fn show_data_arms(
    flow: &mut Vec<FlowLine>,
    show_kind: &str,
    value: &Value,
    fallback: &str,
    wrap_w: usize,
    style: ShowStyle<'_>,
) {
    let ShowStyle {
        theme,
        base,
        muted,
        accent,
        surface,
    } = style;
    let header_style = accent.bold();
    match show_kind {
        "diff" => {
            let start = flow.len();
            let (path, added, removed) = push_show_diff(flow, value, theme, wrap_w, muted, surface);
            let header = if path.is_empty() {
                format!("show \u{00b7} diff  +{added} -{removed}")
            } else {
                format!("show \u{00b7} diff {path}  +{added} -{removed}")
            };
            insert_show_header(flow, start, &header, header_style, surface);
        }
        "table" => {
            let start = flow.len();
            let (columns, rows) =
                push_show_table(flow, value, wrap_w, base, muted, accent, surface);
            let header = format!("show \u{00b7} table  {columns} cols \u{00b7} {rows} rows");
            insert_show_header(flow, start, &header, header_style, surface);
        }
        "tree" => {
            let start = flow.len();
            let (root, count) = push_show_tree(flow, value, wrap_w, theme, base, accent, surface);
            let header = if root.is_empty() {
                format!("show \u{00b7} tree  {count} nodes")
            } else {
                format!("show \u{00b7} tree {root}  {count} nodes")
            };
            insert_show_header(flow, start, &header, header_style, surface);
        }
        "json" => {
            let pretty =
                serde_json::to_string_pretty(value).unwrap_or_else(|_| fallback.to_owned());
            show_packet_line(flow, "show \u{00b7} json", header_style, surface);
            for line in pretty.lines() {
                push_show_json_line(flow, line, theme, base, muted, surface);
            }
        }
        _ => {}
    }
}

fn show_fallback_arm(
    flow: &mut Vec<FlowLine>,
    show_kind: &str,
    fallback: &str,
    wrap_w: usize,
    style: ShowStyle<'_>,
) {
    let ShowStyle {
        base,
        accent,
        surface,
        ..
    } = style;
    let header_style = accent.bold();
    show_packet_line(
        flow,
        &format!("show \u{00b7} {show_kind}"),
        header_style,
        surface,
    );
    push_show_plain(flow, fallback, wrap_w, base, surface);
}

fn push_show_block(
    flow: &mut Vec<FlowLine>,
    block: &Value,
    theme: &Theme,
    wrap_w: usize,
    transparent: Transparency,
) {
    let base = fg(theme, "text");
    let muted = fg(theme, "muted");
    let accent = fg(theme, "accent");
    let surface = if transparent.is_transparent() {
        None
    } else {
        Some(solid(theme, "surface", "text"))
    };
    let show_kind = text(block, "show_kind");
    let value = block.get("value").unwrap_or(&Value::Null);
    let fallback = text(block, "fallback");
    let targets = block
        .get("targets")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        });
    let to_user = targets.is_empty() || targets.iter().any(|target| target == "user");
    let to_context = targets.iter().any(|target| target == "context");

    if to_user || to_context {
        let style = ShowStyle {
            theme,
            base,
            muted,
            accent,
            surface,
        };
        match show_kind {
            "plain" | "markdown" | "latex" | "log" | "code" => {
                show_text_arms(flow, show_kind, value, fallback, wrap_w, style);
            }
            "image" => show_image_arm(flow, value, fallback, wrap_w, style),
            "video" => show_video_arm(flow, value, fallback, wrap_w, style),
            "diff" | "table" | "tree" | "json" => {
                show_data_arms(flow, show_kind, value, fallback, wrap_w, style);
            }
            _ => show_fallback_arm(flow, show_kind, fallback, wrap_w, style),
        }
    }
    if to_context {
        let label = block
            .get("context")
            .and_then(|context| context.get("label"))
            .and_then(Value::as_str)
            .unwrap_or("show");
        let keep = block
            .get("context")
            .and_then(|context| context.get("keep"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let chars = fallback.chars().count();
        let suffix = if keep { " \u{00b7} keep" } else { "" };
        flow.push(FlowLine::plain(
            format!("  context [{label}] \u{00b7} {show_kind} \u{00b7} {chars} chars{suffix}"),
            muted,
        ));
    }
    flow.push(FlowLine::plain("", base));
}

fn show_cell_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::from("-"),
        other => other.to_string(),
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ConversationKey {
    generation: u64,
    fingerprint: Option<u64>,
    width: usize,
    style: String,
    theme: String,
    expanded: Vec<String>,
    expanded_cells: Vec<String>,
    collapsed_cells: Vec<String>,
    transparent: bool,
    terminals_present: bool,
    /// Fingerprint of the compact terminal summary (ids, states, unread). The
    /// summary lines lead the rendered conversation; when they change the
    /// document is rebuilt, otherwise the rendered header is reusable.
    terminal_summary: u64,
}

fn terminal_summary_fingerprint(snapshot: &Value) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match snapshot.get("terminals").and_then(Value::as_array) {
        Some(terminals) if !terminals.is_empty() => {
            1u8.hash(&mut hasher);
            for terminal in terminals {
                text(terminal, "id").hash(&mut hasher);
                text(terminal, "state").hash(&mut hasher);
                terminal
                    .get("unread")
                    .and_then(Value::as_u64)
                    .hash(&mut hasher);
            }
        }
        _ => 0u8.hash(&mut hasher),
    }
    hasher.finish()
}

impl ConversationKey {
    /// Layout and display settings must match before an old document can be
    /// reused as the prefix of a new generation.
    fn same_layout(&self, other: &Self) -> bool {
        self.width == other.width
            && self.style == other.style
            && self.theme == other.theme
            && self.expanded == other.expanded
            && self.expanded_cells == other.expanded_cells
            && self.collapsed_cells == other.collapsed_cells
            && self.transparent == other.transparent
            && self.terminals_present == other.terminals_present
            && self.terminal_summary == other.terminal_summary
    }
}

fn hash_conversation_value<H: std::hash::Hasher>(value: Option<&Value>, state: &mut H) {
    use std::hash::Hash as _;
    match value {
        None | Some(Value::Null) => 0u8.hash(state),
        Some(Value::Bool(flag)) => {
            1u8.hash(state);
            flag.hash(state);
        }
        Some(Value::Number(number)) => {
            2u8.hash(state);
            if let Some(value) = number.as_i64() {
                value.hash(state);
            } else if let Some(value) = number.as_u64() {
                value.hash(state);
            } else {
                number.to_string().hash(state);
            }
        }
        Some(Value::String(text)) => {
            3u8.hash(state);
            text.hash(state);
        }
        Some(Value::Array(items)) => {
            4u8.hash(state);
            items.len().hash(state);
            for item in items {
                hash_conversation_value(Some(item), state);
            }
        }
        Some(Value::Object(object)) => {
            5u8.hash(state);
            for (key, value) in object {
                key.hash(state);
                hash_conversation_value(Some(value), state);
            }
        }
    }
}

fn conversation_fingerprint(snapshot: &Value) -> u64 {
    use std::hash::Hasher as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hash_conversation_value(snapshot.get("transcript"), &mut hasher);
    hash_conversation_value(snapshot.get("queue"), &mut hasher);
    hash_conversation_value(snapshot.get("queue_paused"), &mut hasher);
    hasher.finish()
}

fn conversation_block_fingerprint(block: &Value) -> u64 {
    use std::hash::Hasher as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hash_conversation_value(Some(block), &mut hasher);
    hasher.finish()
}

/// One clickable region anchored to a rendered conversation line.
#[derive(Clone, Debug)]
struct ActionRegion {
    line: usize,
    /// Column offset relative to the content area's left edge.
    x_off: usize,
    /// Zero means the whole content row (used for message selection).
    width: usize,
    id: String,
}

/// Mutable lengths of the derived conversation structures at a block
/// boundary, used to reuse an unchanged transcript prefix in place.
#[derive(Clone, Copy, Default)]
struct ConversationBoundary {
    flow: usize,
    actions: usize,
    sources: usize,
}

#[derive(Clone, Copy)]
struct BlockSpan {
    /// Global transcript index of the block (independent of the loaded
    /// window's start, so trimming the head keeps the rendered prefix usable).
    global_index: usize,
    fingerprint: u64,
    start: ConversationBoundary,
}

/// Drop a rendered prefix from the reusable conversation parts and shift every
/// remaining line, action, source reference and span boundary back to zero.
fn drop_conversation_prefix(
    flow: &mut Vec<FlowLine>,
    syntax_lines: &mut std::collections::BTreeMap<usize, Vec<(String, Style)>>,
    toggle_lines: &mut std::collections::BTreeMap<usize, String>,
    actions: &mut Vec<ActionRegion>,
    sources: &mut Vec<String>,
    blocks: &mut [BlockSpan],
    cut: ConversationBoundary,
) {
    if cut.flow >= flow.len() {
        flow.clear();
    } else {
        flow.drain(..cut.flow);
    }
    if cut.sources > 0 {
        for line in flow.iter_mut() {
            if let Some(block) = line.source_block.as_mut() {
                *block = block.saturating_sub(cut.sources);
            }
        }
        let drop_sources = cut.sources.min(sources.len());
        sources.drain(..drop_sources);
    }
    if cut.flow > 0 {
        let taken = std::mem::take(syntax_lines);
        *syntax_lines = taken
            .into_iter()
            .filter(|(line, _)| *line >= cut.flow)
            .map(|(line, value)| (line - cut.flow, value))
            .collect();
        let taken = std::mem::take(toggle_lines);
        *toggle_lines = taken
            .into_iter()
            .filter(|(line, _)| *line >= cut.flow)
            .map(|(line, value)| (line - cut.flow, value))
            .collect();
        actions.retain(|action| action.line >= cut.flow);
        for action in actions.iter_mut() {
            action.line -= cut.flow;
        }
    }
    for span in blocks.iter_mut() {
        span.start.flow = span.start.flow.saturating_sub(cut.flow);
        span.start.actions = span.start.actions.saturating_sub(cut.actions);
        span.start.sources = span.start.sources.saturating_sub(cut.sources);
    }
}

/// Combine a freshly rendered prefix (older transcript page) with the
/// previously rendered document, which begins at the first block after the
/// prefix. Both the header (terminal summary) and the suffix keep their
/// rendered lines; only their offsets and source references move.
type MergedConversationParts = (
    Vec<FlowLine>,
    std::collections::BTreeMap<usize, Vec<(String, Style)>>,
    std::collections::BTreeMap<usize, String>,
    Vec<ActionRegion>,
    Vec<String>,
    Vec<BlockSpan>,
);

fn merge_line_map<T>(
    existing: std::collections::BTreeMap<usize, T>,
    prefix: std::collections::BTreeMap<usize, T>,
    cut_flow: usize,
    prefix_flow_len: usize,
    header_flow: usize,
) -> std::collections::BTreeMap<usize, T> {
    let mut merged = std::collections::BTreeMap::new();
    for (line, value) in existing {
        let line = if line >= cut_flow {
            line + prefix_flow_len
        } else {
            line
        };
        merged.insert(line, value);
    }
    for (line, value) in prefix {
        merged.insert(line + header_flow, value);
    }
    merged
}

fn merge_prepended_flow(
    mut flow: Vec<FlowLine>,
    prefix_flow: Vec<FlowLine>,
    cut: ConversationBoundary,
    prefix_source_len: usize,
) -> Vec<FlowLine> {
    let mut merged_flow = Vec::with_capacity(flow.len() + prefix_flow.len());
    merged_flow.extend(flow.drain(..cut.flow.min(flow.len())));
    let mut shifted_prefix_flow = prefix_flow;
    for line in &mut shifted_prefix_flow {
        if let Some(source) = line.source_block.as_mut() {
            *source = source.saturating_add(cut.sources);
        }
    }
    merged_flow.extend(shifted_prefix_flow);
    for line in &mut flow {
        if let Some(source) = line.source_block.as_mut() {
            *source = source.saturating_add(prefix_source_len);
        }
    }
    merged_flow.append(&mut flow);
    merged_flow
}

fn merge_prepended_document(
    prefix_flow: Vec<FlowLine>,
    prefix_syntax: std::collections::BTreeMap<usize, Vec<(String, Style)>>,
    prefix_toggles: std::collections::BTreeMap<usize, String>,
    prefix_actions: Vec<ActionRegion>,
    prefix_sources: Vec<String>,
    prefix_spans: Vec<BlockSpan>,
    previous: ConversationDocument,
) -> MergedConversationParts {
    let ConversationDocument {
        flow,
        syntax_lines,
        toggle_lines,
        actions,
        sources,
        blocks,
        ..
    } = previous;
    let mut owned_sources =
        std::rc::Rc::try_unwrap(sources).unwrap_or_else(|sources| (*sources).clone());
    let cut = blocks
        .first()
        .map_or_else(ConversationBoundary::default, |span| span.start);
    let prefix_flow_len = prefix_flow.len();
    let prefix_action_len = prefix_actions.len();
    let prefix_source_len = prefix_sources.len();
    let merged_flow = merge_prepended_flow(flow, prefix_flow, cut, prefix_source_len);
    let header_flow = cut.flow;
    let merged_syntax = merge_line_map(
        syntax_lines,
        prefix_syntax,
        cut.flow,
        prefix_flow_len,
        header_flow,
    );
    let merged_toggles = merge_line_map(
        toggle_lines,
        prefix_toggles,
        cut.flow,
        prefix_flow_len,
        header_flow,
    );
    let mut merged_actions = Vec::with_capacity(actions.len() + prefix_action_len);
    merged_actions.extend(actions.iter().take(cut.actions.min(actions.len())).cloned());
    for mut action in prefix_actions {
        action.line += header_flow;
        merged_actions.push(action);
    }
    for mut action in actions.into_iter().skip(cut.actions) {
        action.line += prefix_flow_len;
        merged_actions.push(action);
    }
    let mut merged_sources = Vec::with_capacity(owned_sources.len() + prefix_source_len);
    merged_sources.extend(owned_sources.drain(..cut.sources.min(owned_sources.len())));
    merged_sources.extend(prefix_sources);
    merged_sources.append(&mut owned_sources);
    let mut merged_spans = Vec::with_capacity(blocks.len() + prefix_spans.len());
    for mut span in prefix_spans {
        span.start.flow += cut.flow;
        span.start.actions += cut.actions;
        span.start.sources += cut.sources;
        merged_spans.push(span);
    }
    for mut span in blocks {
        span.start.flow += prefix_flow_len;
        span.start.actions += prefix_action_len;
        span.start.sources += prefix_source_len;
        merged_spans.push(span);
    }
    (
        merged_flow,
        merged_syntax,
        merged_toggles,
        merged_actions,
        merged_sources,
        merged_spans,
    )
}

struct ConversationDocument {
    flow: Vec<FlowLine>,
    syntax_lines: std::collections::BTreeMap<usize, Vec<(String, Style)>>,
    toggle_lines: std::collections::BTreeMap<usize, String>,
    actions: Vec<ActionRegion>,
    /// Markdown source text per source id carried by rendered lines.
    sources: std::rc::Rc<Vec<String>>,
    /// Rendered transcript blocks in display order, with the boundary at which
    /// each starts and a content fingerprint for incremental suffix rebuilds.
    blocks: Vec<BlockSpan>,
    /// End of the transcript section, before queued prompt bubbles.
    transcript_end: ConversationBoundary,
    /// Last search term and its matching flow-line indices for this document.
    search_cache: std::cell::RefCell<Option<(String, std::rc::Rc<Vec<usize>>)>>,
}

#[derive(Clone, Copy)]
struct MarkdownSourceOptions {
    style: FlowStyle,
    strip_markers: bool,
}

fn push_markdown_source(
    flow: &mut Vec<FlowLine>,
    view: &ViewState,
    source: &str,
    theme: &Theme,
    wrap_w: usize,
    options: MarkdownSourceOptions,
    sources: &mut Vec<String>,
) {
    let id = sources.len();
    sources.push(source.to_owned());
    let before = flow.len();
    push_markdown_cached(
        flow,
        view,
        source,
        theme,
        wrap_w,
        options.style,
        StripMarkers::from(options.strip_markers),
    );
    for line in &mut flow[before..] {
        line.source_block = Some(id);
    }
}

fn terminal_sanitize(input: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if ch == '\n' || ch == '\t' || ch == '\r' {
            out.push(ch);
        } else if ch.is_control() {
            out.push('\u{b7}');
        } else {
            out.push(ch);
        }
    }
    if out.chars().count() <= max_chars {
        return out;
    }
    let keep = max_chars.saturating_sub(14);
    out.chars().take(keep).collect::<String>() + "… [truncated]"
}

fn terminal_fallback(event: &Value) -> String {
    let kind = event
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let payload = event.get("payload").cloned().unwrap_or(Value::Null);
    let text = payload
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            payload
                .get("summary")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| {
            payload
                .get("diff")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    if matches!(
        kind,
        "run_started" | "output_delta" | "semantic_cell" | "run_finished" | "terminal_state"
    ) {
        if let Some(text) = text {
            return terminal_sanitize(&text, 4096);
        }
    } else if let Some(text) = text {
        return format!("[{kind}] {}", terminal_sanitize(&text, 4096));
    }
    match kind {
        "run_finished" => format!(
            "[run finished: {}]",
            payload
                .get("run_state")
                .and_then(Value::as_str)
                .unwrap_or("done")
        ),
        "terminal_state" => format!(
            "[terminal {}]",
            payload
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("updated")
        ),
        other => format!("[{other}] {}", terminal_sanitize(&payload.to_string(), 512)),
    }
}

const MAX_RENDERED_JOURNAL_EVENTS: usize = 24;
const MAX_RENDERED_JOURNAL_RUNS: usize = 64;

fn terminal_list(snapshot: &Value) -> Vec<Value> {
    snapshot
        .get("terminals")
        .and_then(Value::as_array)
        .or_else(|| {
            snapshot
                .get("terminal_snapshot")
                .and_then(|value| value.get("terminals"))
                .and_then(Value::as_array)
        })
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn terminal_tab_label(
    index: usize,
    id: &str,
    state: &str,
    unread: u64,
    numbering: TabNumbering,
) -> String {
    let mut label = if numbering.is_numbered() {
        format!(" {:02} {id} \u{00b7} {state} ", index + 1)
    } else {
        format!(" {id} \u{00b7} {state} ")
    };
    if unread > 0 {
        let _ = write!(label, "\u{00b7} {unread} unread ");
    }
    label
}

/// Lay out terminal tabs for the Terminals view: (index, row, x, width) plus
/// the number of rows occupied.
pub(crate) fn terminal_tab_layout(
    snapshot: &Value,
    width: usize,
    numbering: TabNumbering,
) -> (Vec<(usize, usize, usize, usize)>, usize) {
    let terminals = terminal_list(snapshot);
    let width = width.max(1);
    let gap = usize::from(!numbering.is_numbered());
    let mut tabs = Vec::new();
    let mut x = 0usize;
    let mut row = 0usize;
    for (index, terminal) in terminals.iter().enumerate() {
        let id = terminal.get("id").and_then(Value::as_str).unwrap_or("main");
        let state = terminal
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("idle");
        let unread = terminal.get("unread").and_then(Value::as_u64).unwrap_or(0);
        let label = terminal_tab_label(index, id, state, unread, numbering);
        let needed = text_width(&label).max(4).min(width);
        if x > 0 && x + needed > width {
            row += 1;
            x = 0;
        }
        tabs.push((index, row, x, needed));
        x += needed + gap;
    }
    let rows = if tabs.is_empty() { 0 } else { row + 1 };
    (tabs, rows)
}

pub(crate) fn terminal_journal_lines(
    snapshot: &Value,
    theme: &Theme,
    width: usize,
    selected: Option<usize>,
) -> Vec<(String, Style)> {
    let terminals = terminal_list(snapshot);
    let picked: Vec<Value> = match selected {
        Some(index) => terminals.get(index).cloned().into_iter().collect(),
        None => terminals,
    };
    replay_journal_lines(snapshot, &picked, theme, width)
}

fn replay_journal_run_lines(
    run_id: &str,
    terminal_id: &str,
    run_events: &[&Value],
    theme: &Theme,
    width: usize,
) -> Vec<(String, Style)> {
    let state = run_events
        .iter()
        .rev()
        .find_map(|event| {
            (event.get("kind").and_then(Value::as_str) == Some("run_finished"))
                .then(|| {
                    event
                        .get("payload")
                        .and_then(|payload| payload.get("run_state"))
                        .and_then(Value::as_str)
                })
                .flatten()
        })
        .or_else(|| {
            run_events.iter().find_map(|event| {
                (event.get("kind").and_then(Value::as_str) == Some("run_started"))
                    .then(|| {
                        event
                            .get("payload")
                            .and_then(|payload| payload.get("state"))
                            .and_then(Value::as_str)
                    })
                    .flatten()
            })
        })
        .unwrap_or("running");
    let mut generations: Vec<String> = Vec::new();
    for event in run_events {
        let Some(generation) = event
            .get("payload")
            .and_then(|payload| payload.get("generation"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        if !generations.iter().any(|known| known == generation) {
            generations.push(generation.to_owned());
        }
    }
    let changed = generations.len() > 1;
    let generation_label = if generations.is_empty() {
        String::new()
    } else {
        format!(
            " · generation {}{}",
            generations.join(", "),
            if changed {
                " (changed generation components)"
            } else {
                ""
            }
        )
    };
    let mut lines = Vec::new();
    let head = format!(
        "  {run_id} · {terminal_id} · {state}{generation_label} · {} events",
        run_events.len()
    );
    for line in wrap(&head, width) {
        lines.push((line, fg(theme, "accent").bold()));
    }
    let omitted = run_events.len().saturating_sub(MAX_RENDERED_JOURNAL_EVENTS);
    if omitted > 0 {
        lines.push((
            format!("    {omitted} earlier event(s) omitted (bounded journal)"),
            fg(theme, "muted"),
        ));
    }
    for event in &run_events[omitted..] {
        let seq = event.get("seq").and_then(Value::as_u64).unwrap_or(0);
        let kind = event
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let cursor = event.get("cursor").and_then(Value::as_str).unwrap_or("c0");
        let generation = event
            .get("payload")
            .and_then(|payload| payload.get("generation"))
            .and_then(Value::as_str);
        let text = terminal_sanitize(&terminal_fallback(event), 512);
        let line = generation.map_or_else(
            || format!("    {seq} {kind} {cursor} {text}"),
            |generation| format!("    {seq} {kind} {cursor} [{generation}] {text}"),
        );
        for wrapped in wrap(&line, width) {
            lines.push((wrapped, fg(theme, "muted")));
        }
    }
    lines
}

fn replay_journal_lines(
    snapshot: &Value,
    terminals: &[Value],
    theme: &Theme,
    width: usize,
) -> Vec<(String, Style)> {
    let observer = snapshot
        .get("read_only")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || snapshot
            .get("observer")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let mut entries: Vec<(String, Vec<(String, Style)>)> = Vec::new();
    for terminal in terminals {
        let terminal_id = terminal.get("id").and_then(Value::as_str).unwrap_or("main");
        let Some(events) = terminal.get("events").and_then(Value::as_array) else {
            continue;
        };
        let mut order: Vec<String> = Vec::new();
        let mut grouped: std::collections::BTreeMap<String, Vec<&Value>> =
            std::collections::BTreeMap::new();
        for event in events {
            if let Some(run_id) = event.get("run_id").and_then(Value::as_str) {
                if !grouped.contains_key(run_id) {
                    order.push(run_id.to_owned());
                }
                grouped.entry(run_id.to_owned()).or_default().push(event);
            }
        }
        let omitted_runs = order.len().saturating_sub(MAX_RENDERED_JOURNAL_RUNS);
        if omitted_runs > 0 {
            entries.push((
                String::from("omitted-runs"),
                vec![(
                    format!("    {omitted_runs} earlier run(s) omitted (bounded journal)"),
                    fg(theme, "muted"),
                )],
            ));
        }
        for run_id in order.into_iter().skip(omitted_runs) {
            let Some(run_events) = grouped.get(&run_id) else {
                continue;
            };
            let lines = replay_journal_run_lines(&run_id, terminal_id, run_events, theme, width);
            entries.push((run_id, lines));
        }
    }
    if entries.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let note = if observer {
        "REPLAY & JOURNAL · READ-ONLY · recorded replay exact · fork disabled · live re-execution can diverge"
    } else {
        "REPLAY & JOURNAL · recorded replay exact · fork branches session (Alt-E/f) · live re-execution can diverge"
    };
    for line in wrap(note, width) {
        out.push((line, fg(theme, "accent").bold()));
    }
    for (_, lines) in entries {
        out.extend(lines);
    }
    out
}

pub(crate) const fn terminal_focus_line(
    _snapshot: &Value,
    _theme: &Theme,
    _width: usize,
    _selected: usize,
) -> usize {
    0
}

thread_local! {
    static CONVERSATION_CACHE: std::cell::RefCell<Option<(ConversationKey, std::rc::Rc<ConversationDocument>)>> =
        const { std::cell::RefCell::new(None) };
}

fn conversation_key(
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    area: Rect,
    style: &str,
) -> Option<ConversationKey> {
    let terminals_present = snapshot
        .get("terminals")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty());
    if view.theme_editor.is_some() || view.picker.as_deref() == Some("theme") {
        None
    } else {
        let generation = view.render_generation;
        Some(ConversationKey {
            generation: generation.unwrap_or(0),
            // The interactive loop advances `render_generation` on every
            // committed state change and leaves it alone for animation-only
            // frames. Trust that token instead of hashing the whole transcript
            // on every spinner tick. Public/test callers leave it unset and
            // keep the content fingerprint for cache invalidation.
            fingerprint: generation
                .is_none()
                .then(|| conversation_fingerprint(snapshot)),
            width: area.w,
            style: style.to_owned(),
            theme: theme.name.clone(),
            expanded: view.expanded_shows.iter().cloned().collect(),
            expanded_cells: view.expanded_cells.iter().cloned().collect(),
            collapsed_cells: view.collapsed_cells.iter().cloned().collect(),
            transparent: view.display.transparent_background,
            terminals_present,
            terminal_summary: terminal_summary_fingerprint(snapshot),
        })
    }
}

fn conversation_order(
    snapshot: &Value,
    transcript_blocks: Option<&Vec<Value>>,
) -> Vec<(usize, usize, u64)> {
    let loaded_start = crate::transcript_window::transcript_start(snapshot);
    // (local index in the loaded array, global index, content fingerprint)
    let order: Vec<(usize, usize, u64)> = transcript_blocks.map_or_else(Vec::new, |blocks| {
        let mut regular = Vec::with_capacity(blocks.len());
        let mut permission = Vec::new();
        let mut push = |index: usize, block: &Value| {
            let item = (
                index,
                loaded_start.saturating_add(index),
                conversation_block_fingerprint(block),
            );
            if text(block, "type") == "permission" {
                permission.push(item);
            } else {
                regular.push(item);
            }
        };
        for (index, block) in blocks.iter().enumerate() {
            let kind = text(block, "type");
            if kind == "permission"
                && text(block, "action") != "operator.ask"
                && text(block, "state") != "pending"
            {
                continue;
            }
            push(index, block);
        }
        regular.extend(permission);
        regular
    });
    order
}

fn take_seeded_document(
    key: Option<&ConversationKey>,
    view: &ViewState,
) -> Option<ConversationDocument> {
    // A new generation with the same layout can reuse the unchanged transcript
    // prefix in place instead of re-wrapping every historical block. The
    // terminal summary fingerprint is part of same_layout, so a summary change
    // rebuilds the document while an unchanged summary is reused like any
    // other leading content.
    let seeded: Option<ConversationDocument> = if view.render_generation.is_some() {
        CONVERSATION_CACHE.with(|cell| {
            let mut slot = cell.borrow_mut();
            let reusable = slot.as_ref().is_some_and(|(existing, _)| {
                key.as_ref().is_some_and(|key| {
                    existing.same_layout(key) && existing.generation != key.generation
                })
            });
            if !reusable {
                return None;
            }
            let (_, document) = slot.take()?;
            std::rc::Rc::try_unwrap(document).ok()
        })
    } else {
        None
    };
    seeded
}

struct TranscriptCtx<'a> {
    snapshot: &'a Value,
    theme: &'a Theme,
    view: &'a ViewState,
    spec: &'a StyleSpec,
    area: Rect,
    wrap_w: usize,
    gutter: usize,
    glyphs: Glyphs,
    fg_style: Style,
    muted: Style,
    accent: Style,
    success: Style,
    danger: Style,
    warning: Style,
    border: Style,
    surface: Style,
    raised: Style,
    has_terminals: bool,
    flow: Vec<FlowLine>,
    syntax_lines: std::collections::BTreeMap<usize, Vec<(String, Style)>>,
    toggle_lines: std::collections::BTreeMap<usize, String>,
    actions: Vec<ActionRegion>,
    sources: Vec<String>,
    spans: Vec<BlockSpan>,
}

impl<'a> TranscriptCtx<'a> {
    fn new(
        snapshot: &'a Value,
        theme: &'a Theme,
        view: &'a ViewState,
        spec: &'a StyleSpec,
        area: Rect,
        seeded: SeededBuild,
    ) -> Self {
        Self {
            snapshot,
            theme,
            view,
            spec,
            area,
            wrap_w: area.w.saturating_sub(4).max(16),
            gutter: if spec.line_numbers.is_on() { 5 } else { 1 },
            glyphs: spec.glyphs(),
            fg_style: fg(theme, "text"),
            muted: fg(theme, "muted"),
            accent: fg(theme, "accent"),
            success: fg(theme, "success"),
            danger: fg(theme, "danger"),
            warning: fg(theme, "warning"),
            border: fg(theme, "border"),
            surface: solid(theme, "surface", "text"),
            raised: solid(theme, "surface-raised", "text"),
            has_terminals: snapshot
                .get("terminals")
                .and_then(Value::as_array)
                .is_some_and(|items| !items.is_empty()),
            flow: seeded.flow,
            syntax_lines: seeded.syntax_lines,
            toggle_lines: seeded.toggle_lines,
            actions: seeded.actions,
            sources: seeded.sources,
            spans: seeded.spans,
        }
    }

    const fn transcript_boundary(&self) -> ConversationBoundary {
        ConversationBoundary {
            flow: self.flow.len(),
            actions: self.actions.len(),
            sources: self.sources.len(),
        }
    }

    fn into_document(self, transcript_end: ConversationBoundary) -> ConversationDocument {
        ConversationDocument {
            flow: self.flow,
            syntax_lines: self.syntax_lines,
            toggle_lines: self.toggle_lines,
            actions: self.actions,
            sources: std::rc::Rc::new(self.sources),
            blocks: self.spans,
            transcript_end,
            search_cache: std::cell::RefCell::new(None),
        }
    }
}

fn apply_prepended_document(ctx: &mut TranscriptCtx<'_>, previous: ConversationDocument) {
    let flow = std::mem::take(&mut ctx.flow);
    let syntax_lines = std::mem::take(&mut ctx.syntax_lines);
    let toggle_lines = std::mem::take(&mut ctx.toggle_lines);
    let actions = std::mem::take(&mut ctx.actions);
    let sources = std::mem::take(&mut ctx.sources);
    let spans = std::mem::take(&mut ctx.spans);
    let (merged_flow, merged_syntax, merged_toggles, merged_actions, merged_sources, merged_spans) =
        merge_prepended_document(
            flow,
            syntax_lines,
            toggle_lines,
            actions,
            sources,
            spans,
            previous,
        );
    ctx.flow = merged_flow;
    ctx.syntax_lines = merged_syntax;
    ctx.toggle_lines = merged_toggles;
    ctx.actions = merged_actions;
    ctx.sources = merged_sources;
    ctx.spans = merged_spans;
}

struct SeededBuild {
    flow: Vec<FlowLine>,
    syntax_lines: std::collections::BTreeMap<usize, Vec<(String, Style)>>,
    toggle_lines: std::collections::BTreeMap<usize, String>,
    actions: Vec<ActionRegion>,
    sources: Vec<String>,
    spans: Vec<BlockSpan>,
    seeded_existing: bool,
    keep_blocks: usize,
    render_limit: usize,
    prepend_doc: Option<ConversationDocument>,
}

fn prepend_alignment(
    order: &[(usize, usize, u64)],
    previous: &ConversationDocument,
) -> Option<usize> {
    previous.blocks.first().and_then(|first| {
        order
            .iter()
            .position(|(_, global_index, fingerprint)| {
                *global_index == first.global_index && *fingerprint == first.fingerprint
            })
            .filter(|align| {
                *align > 0
                    && order.len() >= align + previous.blocks.len()
                    && previous.blocks.iter().enumerate().all(|(index, span)| {
                        let (_, global_index, fingerprint) = order[align + index];
                        span.global_index == global_index && span.fingerprint == fingerprint
                    })
            })
    })
}

type ReusedPreviousParts = (
    Vec<FlowLine>,
    std::collections::BTreeMap<usize, Vec<(String, Style)>>,
    std::collections::BTreeMap<usize, String>,
    Vec<ActionRegion>,
    Vec<String>,
    Vec<BlockSpan>,
    usize,
);

fn reuse_previous_document(
    previous: ConversationDocument,
    order: &[(usize, usize, u64)],
) -> ReusedPreviousParts {
    let ConversationDocument {
        mut flow,
        mut syntax_lines,
        mut toggle_lines,
        mut actions,
        sources,
        mut blocks,
        transcript_end,
        ..
    } = previous;
    let mut owned_sources =
        std::rc::Rc::try_unwrap(sources).unwrap_or_else(|sources| (*sources).clone());
    let drop_blocks = match order.first().copied() {
        Some((_, first_global, first_fingerprint)) => blocks
            .iter()
            .position(|span| {
                span.global_index == first_global && span.fingerprint == first_fingerprint
            })
            .unwrap_or(0),
        None => 0,
    };
    let offset = if drop_blocks > 0 {
        let cut = if drop_blocks < blocks.len() {
            blocks[drop_blocks].start
        } else {
            transcript_end
        };
        drop_conversation_prefix(
            &mut flow,
            &mut syntax_lines,
            &mut toggle_lines,
            &mut actions,
            &mut owned_sources,
            &mut blocks,
            cut,
        );
        blocks.drain(..drop_blocks);
        cut
    } else {
        ConversationBoundary::default()
    };
    let mut keep = 0usize;
    while keep < blocks.len() && keep < order.len() {
        let span = blocks[keep];
        let (_, global_index, fingerprint) = order[keep];
        if span.global_index != global_index || span.fingerprint != fingerprint {
            break;
        }
        keep += 1;
    }
    let cut = if keep < blocks.len() {
        blocks[keep].start
    } else {
        ConversationBoundary {
            flow: transcript_end.flow.saturating_sub(offset.flow),
            actions: transcript_end.actions.saturating_sub(offset.actions),
            sources: transcript_end.sources.saturating_sub(offset.sources),
        }
    };
    flow.truncate(cut.flow);
    actions.truncate(cut.actions);
    syntax_lines.retain(|line, _| *line < cut.flow);
    toggle_lines.retain(|line, _| *line < cut.flow);
    owned_sources.truncate(cut.sources);
    blocks.truncate(keep);
    (
        flow,
        syntax_lines,
        toggle_lines,
        actions,
        owned_sources,
        blocks,
        keep,
    )
}

type SeededParts = (
    Vec<FlowLine>,
    std::collections::BTreeMap<usize, Vec<(String, Style)>>,
    std::collections::BTreeMap<usize, String>,
    Vec<ActionRegion>,
    Vec<String>,
    Vec<BlockSpan>,
);

const fn empty_seeded_parts() -> SeededParts {
    (
        Vec::new(),
        std::collections::BTreeMap::new(),
        std::collections::BTreeMap::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
}

fn seed_conversation_build(
    seeded: &mut Option<ConversationDocument>,
    order: &[(usize, usize, u64)],
) -> SeededBuild {
    let mut seeded_existing = seeded.is_some();
    let mut keep_blocks = 0usize;
    let mut render_limit = usize::MAX;
    let mut prepend_doc: Option<ConversationDocument> = None;
    let (flow, syntax_lines, toggle_lines, actions, sources, spans) =
        seeded.take().map_or_else(empty_seeded_parts, |previous| {
            // An older page was prepended while scrolling back: the new
            // order starts with the older blocks followed by the entire
            // previously rendered window. Render just the new prefix and
            // reattach the old document after it.
            if let Some(align) = prepend_alignment(order, &previous) {
                prepend_doc = Some(previous);
                render_limit = align;
                // The terminal summary header is part of the previous
                // document and is merged with it; skip rendering a second.
                seeded_existing = true;
                empty_seeded_parts()
            } else {
                let (flow, syntax_lines, toggle_lines, actions, sources, spans, keep) =
                    reuse_previous_document(previous, order);
                keep_blocks = keep;
                (flow, syntax_lines, toggle_lines, actions, sources, spans)
            }
        });
    SeededBuild {
        flow,
        syntax_lines,
        toggle_lines,
        actions,
        sources,
        spans,
        seeded_existing,
        keep_blocks,
        render_limit,
        prepend_doc,
    }
}

fn render_terminal_summary(ctx: &mut TranscriptCtx<'_>) {
    let snapshot = ctx.snapshot;
    let view = ctx.view;
    let flow = &mut ctx.flow;
    let actions = &mut ctx.actions;
    let wrap_w = ctx.wrap_w;
    let accent = ctx.accent;
    let muted = ctx.muted;
    let fg_style = ctx.fg_style;
    let surface = ctx.surface;
    let terminals = terminal_list(snapshot);
    let running = terminals
        .iter()
        .filter(|terminal| terminal.get("state").and_then(Value::as_str) == Some("running"))
        .count();
    let unread: u64 = terminals
        .iter()
        .filter_map(|terminal| terminal.get("unread").and_then(Value::as_u64))
        .sum();
    let summary_bg = if view.display.transparent_background {
        None
    } else {
        Some(surface)
    };
    let summary_line = flow.len();
    let observer_label = if snapshot
        .get("read_only")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || snapshot
            .get("observer")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        " \u{00b7} OBSERVER READ-ONLY"
    } else {
        ""
    };
    flow.push(FlowLine::styled(
        format!(
            "  {} terminal(s) \u{00b7} {} running \u{00b7} {} unread \u{00b7} open Terminals (Alt-2){observer_label}",
            terminals.len(),
            running,
            unread
        ),
        accent.bold(),
        summary_bg,
        FlowAlign::Left,
    ));
    let ids = terminals
        .iter()
        .map(|terminal| {
            let id = terminal.get("id").and_then(Value::as_str).unwrap_or("main");
            let state = terminal
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("idle");
            let marker = if state == "running" { "*" } else { "\u{00b7}" };
            format!("{marker}{id} {state}")
        })
        .collect::<Vec<_>>()
        .join("  ");
    for line in wrap(&format!("  {ids}"), wrap_w) {
        flow.push(FlowLine::styled(line, muted, summary_bg, FlowAlign::Left));
    }
    for line_index in summary_line..flow.len() {
        actions.push(ActionRegion {
            line: line_index,
            x_off: 0,
            width: 0,
            id: String::from("tab:1"),
        });
    }
    flow.push(FlowLine::plain("", fg_style));
}

fn render_queue_item(
    ctx: &mut TranscriptCtx<'_>,
    item: &replen_ui::projection::QueueItemProjection,
    index: usize,
    paused: Option<&str>,
) {
    let theme = ctx.theme;
    let view = ctx.view;
    let area = ctx.area;
    let fg_style = ctx.fg_style;
    let muted = ctx.muted;
    let accent = ctx.accent;
    let warning = ctx.warning;
    let surface = ctx.surface;
    let raised = ctx.raised;
    let line_base = ctx.gutter;
    let flow = &mut ctx.flow;
    let actions = &mut ctx.actions;
    let sources = &mut ctx.sources;
    let bubble_w = area.w;
    let align = FlowAlign::Left;
    let bubble_bg = if item.claimed { raised } else { surface };
    let delivery = if item.mode == "next_round" {
        "next model round"
    } else {
        "next turn"
    };
    let mut label = if item.claimed {
        format!("You · sending to model · {delivery}")
    } else {
        format!("You · queued · {delivery}")
    };
    if index == 0
        && !item.claimed
        && let Some(reason) = paused
    {
        let _ = write!(label, " · paused: {reason}");
    }
    if !item.attachments.is_empty() {
        let _ = write!(label, " · {} attachment(s)", item.attachments.len());
    }
    let label_style = if item.claimed {
        accent.bold()
    } else {
        warning.bold()
    };
    flow.push(FlowLine::styled(label, label_style, Some(bubble_bg), align));
    push_markdown_source(
        flow,
        view,
        &item.text,
        theme,
        bubble_w.saturating_sub(4),
        MarkdownSourceOptions {
            style: FlowStyle {
                base: if item.claimed { fg_style } else { muted },
                bg: Some(bubble_bg),
                align,
            },
            strip_markers: false,
        },
        sources,
    );
    if let Some(dispatch) = &item.dispatch {
        let effort = dispatch.effort.as_deref().unwrap_or("default");
        let mut detail = format!(
            "  dispatched {}/{effort} {}",
            dispatch.model, dispatch.agent
        );
        if !dispatch.permissions.is_empty() {
            let _ = write!(detail, " · {}", dispatch.permissions);
        }
        flow.push(FlowLine::styled(detail, muted, Some(bubble_bg), align));
    }
    if !item.claimed {
        let line_index = flow.len();
        flow.push(FlowLine::styled(
            "  [ Edit ]  [ Cancel ]",
            warning.bold(),
            Some(bubble_bg),
            align,
        ));
        actions.push(ActionRegion {
            line: line_index,
            x_off: line_base.saturating_add(2),
            width: 8,
            id: format!("queue:edit:{}", item.id),
        });
        actions.push(ActionRegion {
            line: line_index,
            x_off: line_base.saturating_add(12),
            width: 10,
            id: format!("queue:cancel:{}", item.id),
        });
    }
    flow.push(FlowLine::plain("", fg_style));
}

fn render_queue_bubbles(ctx: &mut TranscriptCtx<'_>) {
    let snapshot = ctx.snapshot;
    let Some(queue) = snapshot.get("queue").and_then(Value::as_array) else {
        return;
    };
    let paused = snapshot
        .get("queue_paused")
        .and_then(Value::as_str)
        .filter(|reason| !reason.is_empty());
    let transcript = snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let items: Vec<replen_ui::projection::QueueItemProjection> = queue
        .iter()
        .filter_map(replen_ui::projection::QueueItemProjection::from_json)
        .collect();
    let mut rendered_any = false;
    for (index, item) in items.iter().enumerate() {
        let already_sent = item.claimed
            && transcript.iter().rev().take(8).any(|block| {
                block.get("type").and_then(Value::as_str) == Some("user")
                    && block.get("text").and_then(Value::as_str) == Some(item.text.as_str())
            });
        if already_sent {
            continue;
        }
        rendered_any = true;
        render_queue_item(ctx, item, index, paused);
    }
    if rendered_any {
        ctx.flow.push(FlowLine::plain("", ctx.fg_style));
    }
}

fn render_section_block(
    ctx: &mut TranscriptCtx<'_>,
    block: &Value,
    blocks: &[Value],
    order: &[(usize, usize, u64)],
    position: usize,
    global_index: usize,
    skip_until: &mut usize,
) {
    let view = ctx.view;
    let fg_style = ctx.fg_style;
    let accent = ctx.accent;
    let flow = &mut ctx.flow;
    let toggle_lines = &mut ctx.toggle_lines;
    let section_id = block
        .get("id")
        .and_then(Value::as_str)
        .map_or_else(|| format!("section-{global_index}"), str::to_owned);
    let title = text(block, "title");
    let summary = text(block, "summary");
    let mut end_position = order.len();
    let mut tools = 0usize;
    let mut thinkings = 0usize;
    for (child_position, (child_index, _, _)) in
        order.iter().copied().enumerate().skip(position + 1)
    {
        let child_kind = text(&blocks[child_index], "type");
        if matches!(child_kind, "section" | "user") {
            end_position = child_position;
            break;
        }
        match child_kind {
            "cell" => tools += 1,
            "thought" => thinkings += 1,
            _ => {}
        }
    }
    let expanded = view.expanded_shows.contains(&section_id);
    let marker = if expanded { "▾" } else { "▸" };
    let mut header = format!("{marker} {title} · {tools} tools · {thinkings} thinkings");
    if !summary.is_empty() {
        header.push_str(" · ");
        header.push_str(summary);
    }
    let index = flow.len();
    toggle_lines.insert(index, format!("show:toggle:{section_id}"));
    flow.push(FlowLine::plain(header, accent.bold()));
    flow.push(FlowLine::plain("", fg_style));
    if !expanded {
        *skip_until = end_position;
    }
}

fn render_user_block(ctx: &mut TranscriptCtx<'_>, block: &Value) {
    let theme = ctx.theme;
    let view = ctx.view;
    let spec = ctx.spec;
    let area = ctx.area;
    let fg_style = ctx.fg_style;
    let accent = ctx.accent;
    let warning = ctx.warning;
    let surface = ctx.surface;
    let raised = ctx.raised;
    let flow = &mut ctx.flow;
    let sources = &mut ctx.sources;
    // User prompts always fill the conversation width. The
    // skin's legacy bubble field is accepted for config
    // compatibility but no longer narrows or right-aligns
    // the prompt.
    let bubble_w = area.w;
    let align = FlowAlign::Left;
    let bubble_bg = if spec.bubble == BubbleStyle::Left {
        surface
    } else {
        raised
    };
    let label = if spec.tabs == TabStyle::Numbered {
        "YOU  prompt"
    } else {
        "You"
    };
    let mut label_line = FlowLine::styled(label, accent.bold(), Some(bubble_bg), align);
    if spec.tabs == TabStyle::Numbered {
        label_line.style = warning.bold();
    }
    flow.push(label_line);
    push_markdown_source(
        flow,
        view,
        text(block, "text"),
        theme,
        bubble_w.saturating_sub(4),
        MarkdownSourceOptions {
            style: FlowStyle {
                base: fg_style,
                bg: Some(bubble_bg),
                align,
            },
            strip_markers: false,
        },
        sources,
    );
    flow.push(FlowLine::plain("", fg_style));
}

fn render_system_block(ctx: &mut TranscriptCtx<'_>, block: &Value, global_index: usize) {
    let view = ctx.view;
    let wrap_w = ctx.wrap_w;
    let fg_style = ctx.fg_style;
    let muted = ctx.muted;
    let flow = &mut ctx.flow;
    let toggle_lines = &mut ctx.toggle_lines;
    let system_id = block
        .get("id")
        .and_then(Value::as_str)
        .map_or_else(|| format!("system-{global_index}"), str::to_owned);
    let expanded = view.expanded_shows.contains(&system_id);
    let kind = text(block, "system_kind");
    let title = text(block, "title");
    let what = if !title.is_empty() {
        title.to_owned()
    } else if !kind.is_empty() {
        kind.to_owned()
    } else {
        String::from("notice")
    };
    let heading = format!("System - {what}");
    let body = text(block, "text");
    let summary = text(block, "summary");
    let summary = if summary.is_empty() {
        body.lines().next().unwrap_or("").to_owned()
    } else {
        summary.to_owned()
    };
    let marker = if expanded { "▾" } else { "▸" };
    let index = flow.len();
    toggle_lines.insert(index, format!("show:toggle:{system_id}"));
    flow.push(FlowLine::plain(
        format!("{marker} {heading}  {summary}"),
        muted,
    ));
    if expanded {
        for line in body.lines().skip(1) {
            for wrapped in wrap(line, wrap_w.saturating_sub(2)) {
                flow.push(FlowLine::plain(format!("  {wrapped}"), muted));
            }
        }
    }
    flow.push(FlowLine::plain("", fg_style));
}

fn render_thought_block(
    ctx: &mut TranscriptCtx<'_>,
    block: &Value,
    global_index: usize,
    fingerprint: u64,
    block_start: usize,
    block_boundary: ConversationBoundary,
) -> bool {
    let view = ctx.view;
    let wrap_w = ctx.wrap_w;
    let fg_style = ctx.fg_style;
    let muted = ctx.muted;
    let flow = &mut ctx.flow;
    let toggle_lines = &mut ctx.toggle_lines;
    let actions = &mut ctx.actions;
    let spans = &mut ctx.spans;
    let thought_id = block
        .get("id")
        .and_then(Value::as_str)
        .map_or_else(|| format!("thought-{global_index}"), str::to_owned);
    let unavailable = block
        .get("unavailable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if unavailable {
        let kind = block
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("encrypted");
        let label = match kind {
            "redacted_thinking" | "responses_reasoning" => {
                "Reasoning summary unavailable (encrypted)"
            }
            _ => "Reasoning summary unavailable",
        };
        flow.push(FlowLine::plain(label.to_owned(), muted));
        flow.push(FlowLine::plain("", fg_style));
        for line in block_start..flow.len() {
            actions.push(ActionRegion {
                line,
                x_off: 0,
                width: 0,
                id: format!("message:{global_index}"),
            });
        }
        spans.push(BlockSpan {
            global_index,
            fingerprint,
            start: block_boundary,
        });
        return true;
    }
    let expanded = view.expanded_shows.contains(&thought_id);
    let seconds =
        block
            .get("seconds")
            .and_then(Value::as_f64)
            .map_or_else(String::new, |seconds| {
                if seconds < 0.05 {
                    String::from(" · <0.1s")
                } else {
                    format!(" · {seconds:.1}s")
                }
            });
    let body = text(block, "text");
    let marker = if expanded { "▾" } else { "▸" };
    let index = flow.len();
    toggle_lines.insert(index, format!("show:toggle:{thought_id}"));
    flow.push(FlowLine::plain(
        format!("{marker} Thinking summary{seconds}"),
        muted,
    ));
    if expanded {
        for line in body.lines() {
            for wrapped in wrap(line, wrap_w.saturating_sub(2)) {
                flow.push(FlowLine::plain(format!("  {wrapped}"), muted));
            }
        }
    }
    flow.push(FlowLine::plain("", fg_style));
    false
}

fn render_recap_block(ctx: &mut TranscriptCtx<'_>, block: &Value) {
    let wrap_w = ctx.wrap_w;
    let fg_style = ctx.fg_style;
    let muted = ctx.muted;
    let flow = &mut ctx.flow;
    for line in wrap(text(block, "text"), wrap_w) {
        flow.push(FlowLine::plain(line, muted));
    }
    flow.push(FlowLine::plain("", fg_style));
}

fn render_say_math(
    flow: &mut Vec<FlowLine>,
    block: &Value,
    wrap_w: usize,
    border: Style,
    surface: Style,
    fg_style: Style,
    muted: Style,
) {
    let math_w = wrap_w.saturating_sub(4).max(24);
    let top = format!("┌ math {}", "─".repeat(math_w.saturating_sub(7)));
    flow.push(FlowLine::styled(
        top,
        border,
        Some(surface),
        FlowAlign::Left,
    ));
    for line in wrap(text(block, "text"), wrap_w.saturating_sub(4)) {
        flow.push(FlowLine::styled(
            format!("│ {line}"),
            fg_style,
            Some(surface),
            FlowAlign::Left,
        ));
    }
    let caption = text(block, "caption");
    if !caption.is_empty() {
        for line in wrap(caption, wrap_w.saturating_sub(4)) {
            flow.push(FlowLine::styled(
                format!("  {line}"),
                muted,
                Some(surface),
                FlowAlign::Left,
            ));
        }
    }
    let bottom = format!("└{}", "─".repeat(math_w.saturating_sub(1)));
    flow.push(FlowLine::styled(
        bottom,
        border,
        Some(surface),
        FlowAlign::Left,
    ));
}

fn render_say_diagram(
    flow: &mut Vec<FlowLine>,
    block: &Value,
    wrap_w: usize,
    glyphs: &Glyphs,
    fg_style: Style,
    muted: Style,
) {
    let labels: Vec<String> = block
        .get("labels")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
    let flow_text = labels.join(&format!(" {} ", glyphs.arrow));
    for line in wrap(&format!("[diagram] {flow_text}"), wrap_w) {
        flow.push(FlowLine::plain(line, fg_style));
    }
    let caption = text(block, "caption");
    if !caption.is_empty() {
        flow.push(FlowLine::plain(caption.to_owned(), muted));
    }
}

fn render_say_block(ctx: &mut TranscriptCtx<'_>, block: &Value) {
    let theme = ctx.theme;
    let view = ctx.view;
    let spec = ctx.spec;
    let wrap_w = ctx.wrap_w;
    let glyphs = ctx.glyphs;
    let fg_style = ctx.fg_style;
    let muted = ctx.muted;
    let accent = ctx.accent;
    let border = ctx.border;
    let surface = ctx.surface;
    let flow = &mut ctx.flow;
    let sources = &mut ctx.sources;
    let say_kind = text(block, "say_kind");
    let block_title = text(block, "title");
    if !block_title.is_empty() {
        let title = if spec.upper_labels.is_on() {
            block_title.to_uppercase()
        } else {
            block_title.to_owned()
        };
        flow.push(FlowLine::plain(title, accent.bold()));
    }
    match say_kind {
        "math" => render_say_math(flow, block, wrap_w, border, surface, fg_style, muted),
        "diagram" => render_say_diagram(flow, block, wrap_w, &glyphs, fg_style, muted),
        _ => {
            push_markdown_source(
                flow,
                view,
                text(block, "text"),
                theme,
                wrap_w,
                MarkdownSourceOptions {
                    style: FlowStyle {
                        base: fg_style,
                        bg: None,
                        align: FlowAlign::Left,
                    },
                    strip_markers: true,
                },
                sources,
            );
        }
    }
    push_say_artifacts(flow, block, theme, wrap_w, fg_style);
    flow.push(FlowLine::plain("", fg_style));
}

fn render_closing_block(ctx: &mut TranscriptCtx<'_>, block: &Value) {
    let theme = ctx.theme;
    let view = ctx.view;
    let wrap_w = ctx.wrap_w;
    let fg_style = ctx.fg_style;
    let muted = ctx.muted;
    let accent = ctx.accent;
    let flow = &mut ctx.flow;
    let sources = &mut ctx.sources;
    let prose = text(block, "prose");
    if !prose.is_empty() {
        push_markdown_source(
            flow,
            view,
            prose,
            theme,
            wrap_w,
            MarkdownSourceOptions {
                style: FlowStyle {
                    base: fg_style,
                    bg: None,
                    align: FlowAlign::Left,
                },
                strip_markers: false,
            },
            sources,
        );
    }
    flow.push(FlowLine::plain("Closing", accent.bold()));
    push_markdown_source(
        flow,
        view,
        text(block, "summary"),
        theme,
        wrap_w,
        MarkdownSourceOptions {
            style: FlowStyle {
                base: fg_style,
                bg: None,
                align: FlowAlign::Left,
            },
            strip_markers: false,
        },
        sources,
    );
    let list = |label: &str, key: &str, flow: &mut Vec<FlowLine>| {
        let items: Vec<&str> = block
            .get(key)
            .and_then(Value::as_array)
            .map_or_default(|entries| {
                entries
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|entry| !entry.trim().is_empty())
                    .collect()
            });
        if items.is_empty() {
            return;
        }
        flow.push(FlowLine::plain(label.to_owned(), accent.bold()));
        for item in items {
            for (index, line) in wrap(item, wrap_w.saturating_sub(2)).into_iter().enumerate() {
                let prefix = if index == 0 { "- " } else { "  " };
                flow.push(FlowLine::plain(format!("{prefix}{line}"), muted));
            }
        }
    };
    list("Suggestions", "suggestions", flow);
    list("Questions", "questions", flow);
    flow.push(FlowLine::plain("", fg_style));
}

fn render_permission_block(ctx: &mut TranscriptCtx<'_>, block: &Value) {
    let wrap_w = ctx.wrap_w;
    let glyphs = ctx.glyphs;
    let fg_style = ctx.fg_style;
    let muted = ctx.muted;
    let accent = ctx.accent;
    let success = ctx.success;
    let danger = ctx.danger;
    let warning = ctx.warning;
    let flow = &mut ctx.flow;
    let state = text(block, "state");
    let action = text(block, "action");
    if action == "operator.ask" {
        let (state_label, state_style) = match state {
            "answered" => ("Question answered", success.bold()),
            "declined" => ("Question declined", danger.bold()),
            "cancelled" => ("Question cancelled", muted),
            "expired" => ("Question expired", muted),
            _ => ("Question pending", warning.bold()),
        };
        flow.push(FlowLine::plain(
            format!("{} {state_label}", glyphs.permission),
            state_style,
        ));
        for line in wrap(text(block, "ask"), wrap_w) {
            flow.push(FlowLine::plain(line, fg_style));
        }
        let options: Vec<&str> = block
            .get("options")
            .and_then(Value::as_array)
            .map_or_default(|items| items.iter().filter_map(Value::as_str).collect());
        for (index, option) in options.iter().enumerate() {
            flow.push(FlowLine::plain(
                format!("  {}. {option}", index + 1),
                accent,
            ));
        }
        let answer = text(block, "answer");
        if !answer.is_empty() {
            for line in wrap(&format!("  answer: {answer}"), wrap_w) {
                flow.push(FlowLine::plain(line, muted));
            }
        }
        if state == "pending" {
            let hint = if options.is_empty() {
                "  Alt-P to answer   Alt-D to decline"
            } else {
                "  Alt-P to choose an option   Alt-D to decline"
            };
            flow.push(FlowLine::plain(hint, accent));
        }
    } else {
        flow.push(FlowLine::plain(
            format!("{} Permission pending", glyphs.permission),
            warning.bold(),
        ));
        for line in wrap(text(block, "ask"), wrap_w) {
            flow.push(FlowLine::plain(line, fg_style));
        }
        flow.push(FlowLine::plain(
            format!(
                "  action: {}   resource: {}",
                action,
                text(block, "resource")
            ),
            muted,
        ));
        for line in permission_provenance_lines(block) {
            flow.push(FlowLine::plain(format!("  {line}"), muted));
        }
        if state == "pending" {
            flow.push(FlowLine::plain(
                "  [ Deny ]   [ Approve once ]   [ Session ]   [ Workspace ]   [ Global ]",
                accent,
            ));
        }
    }
    flow.push(FlowLine::plain("", fg_style));
}

fn render_default_block(ctx: &mut TranscriptCtx<'_>, block: &Value) {
    let wrap_w = ctx.wrap_w;
    let fg_style = ctx.fg_style;
    let flow = &mut ctx.flow;
    for line in wrap(text(block, "text"), wrap_w) {
        flow.push(FlowLine::plain(line, fg_style));
    }
    flow.push(FlowLine::plain("", fg_style));
}

struct CellBlockInfo<'a> {
    key: String,
    state: &'a str,
    expanded: bool,
    repl_style: crate::style::ReplStyle,
    cell_bg: Option<Style>,
    header_bg: Option<Style>,
    header: String,
    state_style: Style,
    code: &'a str,
    stdout: &'a str,
    result: &'a str,
    traceback: &'a str,
    annotations: Vec<&'a str>,
    has_body: bool,
}

fn cell_state_label_style(
    state: &str,
    danger: Style,
    warning: Style,
    success: Style,
) -> (&'static str, Style) {
    let label = match state {
        "error" => "FAILED",
        "cancelled" => "CANCELLED",
        "running" => "RUNNING",
        _ => "DONE",
    };
    let style = match state {
        "error" => danger.bold(),
        "cancelled" | "running" => warning.bold(),
        _ => success.bold(),
    };
    (label, style)
}

fn cell_block_info<'a>(
    ctx: &TranscriptCtx<'_>,
    block: &'a Value,
    global_index: usize,
) -> CellBlockInfo<'a> {
    let view = ctx.view;
    let spec = ctx.spec;
    let success = ctx.success;
    let danger = ctx.danger;
    let warning = ctx.warning;
    let surface = ctx.surface;
    let raised = ctx.raised;
    let n = block.get("n").and_then(Value::as_u64).unwrap_or(0);
    let state = text(block, "state");
    let key = cell_key(block, global_index);
    let default_open = cell_default_expanded(block);
    let expanded = view.cell_is_expanded(&key, CellDefault::from(default_open));
    let summary = cell_summary(block);
    let summary_suffix = if summary.is_empty() {
        String::new()
    } else {
        format!(" \u{00b7} {summary}")
    };
    let marker = if expanded { "\u{25be}" } else { "\u{25b8}" };
    let (state_label, state_style) = cell_state_label_style(state, danger, warning, success);
    let rerun = block
        .get("rerun_of")
        .and_then(Value::as_u64)
        .map_or_default(|of| format!("  (rerun of cell {of})"));
    let repl_style = view.repl_style();
    let bare = spec.code_style == CodeStyle::Bare || repl_style == crate::style::ReplStyle::Ledger;
    let cell_bg = if bare || view.display.transparent_background {
        None
    } else {
        Some(surface)
    };
    let header_bg = if view.display.transparent_background {
        None
    } else {
        match repl_style {
            crate::style::ReplStyle::Notebook => Some(raised),
            crate::style::ReplStyle::Ledger => None,
            crate::style::ReplStyle::Instrument => Some(surface),
        }
    };
    let header = match repl_style {
        crate::style::ReplStyle::Notebook => {
            format!(" {marker} REPL cell {n} \u{00b7} {state_label}{rerun}{summary_suffix} ")
        }
        crate::style::ReplStyle::Ledger => {
            format!(" {marker} REPL cell {n}  {state_label}{rerun}{summary_suffix}")
        }
        crate::style::ReplStyle::Instrument => {
            format!(" {marker} [{n}] REPL cell \u{00b7} {state_label}{rerun}{summary_suffix}")
        }
    };
    let code = text(block, "code");
    let stdout = text(block, "stdout");
    let result = text(block, "result");
    let traceback = text(block, "traceback");
    let annotations: Vec<&str> = block
        .get("annotations")
        .and_then(Value::as_array)
        .map_or_default(|items| items.iter().filter_map(Value::as_str).collect());
    let has_output = !stdout.trim().is_empty()
        || !result.trim().is_empty()
        || !traceback.trim().is_empty()
        || !annotations.is_empty();
    let has_body = !code.is_empty() || has_output;
    CellBlockInfo {
        key,
        state,
        expanded,
        repl_style,
        cell_bg,
        header_bg,
        header,
        state_style,
        code,
        stdout,
        result,
        traceback,
        annotations,
        has_body,
    }
}

fn render_cell_code(ctx: &mut TranscriptCtx<'_>, block: &Value, info: &CellBlockInfo<'_>) {
    let theme = ctx.theme;
    let wrap_w = ctx.wrap_w;
    let fg_style = ctx.fg_style;
    let border = ctx.border;
    let flow = &mut ctx.flow;
    let syntax_lines = &mut ctx.syntax_lines;
    let code = info.code;
    let repl_style = info.repl_style;
    let cell_bg = info.cell_bg;
    if !code.is_empty() {
        let language = Language::detect(text(block, "language")).unwrap_or(Language::Python);
        let gutter = match repl_style {
            crate::style::ReplStyle::Instrument => ("\u{2502} ", border),
            _ => ("  ", border),
        };
        for spans in highlighted_code_lines_for(code, language, theme, wrap_w.saturating_sub(3)) {
            let mut prefixed = vec![(gutter.0.to_owned(), gutter.1)];
            prefixed.extend(spans);
            let plain: String = prefixed.iter().map(|(chunk, _)| chunk.as_str()).collect();
            let index = flow.len();
            syntax_lines.insert(index, prefixed);
            flow.push(FlowLine {
                text: plain,
                style: fg_style,
                spans: None,
                bg: cell_bg,
                align: FlowAlign::Left,
                source_range: None,
                source_block: None,
                image: None,
                card_reveal: None,
            });
        }
    }
}

fn render_cell_output(ctx: &mut TranscriptCtx<'_>, info: &CellBlockInfo<'_>) {
    let wrap_w = ctx.wrap_w;
    let muted = ctx.muted;
    let accent = ctx.accent;
    let danger = ctx.danger;
    let flow = &mut ctx.flow;
    let repl_style = info.repl_style;
    let cell_bg = info.cell_bg;
    let stdout = info.stdout;
    let result = info.result;
    let traceback = info.traceback;
    let annotations = &info.annotations;
    if !stdout.trim().is_empty() {
        for line in wrap(stdout.trim_end(), wrap_w.saturating_sub(3)) {
            let prefix = if repl_style == crate::style::ReplStyle::Instrument {
                "  \u{203a} "
            } else {
                "   "
            };
            flow.push(FlowLine::styled(
                format!("{prefix}{line}"),
                muted,
                cell_bg,
                FlowAlign::Left,
            ));
        }
    }
    if !result.trim().is_empty() {
        for (index, line) in result.lines().enumerate() {
            let prefix = if index == 0 { "  => " } else { "     " };
            flow.push(FlowLine::styled(
                format!("{prefix}{line}"),
                accent,
                cell_bg,
                FlowAlign::Left,
            ));
        }
    }
    if !traceback.trim().is_empty() {
        for (index, line) in traceback.lines().enumerate() {
            let prefix = if index == 0 {
                "  \u{25b8} Traceback: "
            } else {
                "    "
            };
            flow.push(FlowLine::styled(
                format!("{prefix}{line}"),
                danger,
                cell_bg,
                FlowAlign::Left,
            ));
        }
    }
    if !annotations.is_empty() {
        flow.push(FlowLine::styled(
            format!("   annotations: {}", annotations.join(", ")),
            muted,
            cell_bg,
            FlowAlign::Left,
        ));
    }
}

fn render_cell_running_tail(ctx: &mut TranscriptCtx<'_>, block: &Value, info: &CellBlockInfo<'_>) {
    let wrap_w = ctx.wrap_w;
    let muted = ctx.muted;
    let border = ctx.border;
    let flow = &mut ctx.flow;
    let cell_bg = info.cell_bg;
    let repl_style = info.repl_style;
    let tail = live_output_tail(block, 3);
    if !tail.is_empty() {
        let prefix = if repl_style == crate::style::ReplStyle::Instrument {
            "  \u{203a} "
        } else {
            "   "
        };
        for line in tail {
            for wrapped in wrap(&line, wrap_w.saturating_sub(3)) {
                flow.push(FlowLine::styled(
                    format!("{prefix}{wrapped}"),
                    muted,
                    cell_bg,
                    FlowAlign::Left,
                ));
            }
        }
        flow.push(FlowLine::styled(
            "\u{2500}".repeat(wrap_w.saturating_sub(2).max(1)),
            border,
            cell_bg,
            FlowAlign::Left,
        ));
    }
}

const CARD_SPIN_SENTINEL: char = '\u{25ca}';

const fn card_spinner_glyph(frame: usize) -> &'static str {
    const FRAMES: [&str; 10] = [
        "\u{280b}", "\u{2819}", "\u{2839}", "\u{2838}", "\u{283c}", "\u{2834}", "\u{2826}",
        "\u{2827}", "\u{2807}", "\u{280f}",
    ];
    FRAMES[frame % FRAMES.len()]
}

#[derive(Clone, Copy)]
struct ToolCardStyle<'a> {
    theme: &'a Theme,
    base: Style,
    muted: Style,
    accent: Style,
    success: Style,
    danger: Style,
    warning: Style,
    bg: Option<Style>,
}

fn diff_totals(value: &Value) -> (usize, usize) {
    let mut added = 0usize;
    let mut removed = 0usize;
    if let Some(hunks) = value.get("hunks").and_then(Value::as_array) {
        for hunk in hunks {
            added += hunk
                .get("added")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            removed += hunk
                .get("removed")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
        }
    }
    (added, removed)
}

fn first_line_clipped(text: &str, limit: usize) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    clip_ellipsis(line.trim(), limit)
}

fn summary_for_diff(data: &Value) -> String {
    let path = text(data, "path");
    if data.get("created").and_then(Value::as_bool) == Some(true) {
        return format!("Created {path}");
    }
    if data.get("deleted").and_then(Value::as_bool) == Some(true) {
        return format!("Deleted {path}");
    }
    let (added, removed) = diff_totals(data);
    if path.is_empty() {
        format!("diff +{added} -{removed}")
    } else {
        format!("{path}  +{added} -{removed}")
    }
}

fn summary_for_diagnostics(data: &Value) -> String {
    let state = text(data, "state");
    if state == "clean" {
        let path = text(data, "path");
        let elsewhere = data.get("elsewhere").and_then(Value::as_u64).unwrap_or(0);
        return if elsewhere > 0 {
            format!("diagnostics clean {path} (+{elsewhere} elsewhere)")
        } else {
            format!("diagnostics clean {path}")
        };
    }
    if state == "pending" || state == "unavailable" {
        return format!("diagnostics {state}");
    }
    let severity = text(data, "severity");
    let label = if severity.is_empty() {
        "diagnostic"
    } else {
        severity
    };
    let path = text(data, "path");
    let message = text(data, "message");
    if path.is_empty() {
        format!("{label} {message}").trim().to_owned()
    } else {
        format!("{label} {path} {message}").trim().to_owned()
    }
}

fn display_summary_value(kind: &str, data: &Value, fallback: &str) -> String {
    match kind {
        "diff" => summary_for_diff(data),
        "diagnostics" => summary_for_diagnostics(data),
        "tree" => {
            let root = text(data, "root");
            let count = data
                .get("nodes")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if root.is_empty() {
                format!("tree {count} nodes")
            } else {
                format!("{root}  {count} nodes")
            }
        }
        "table" => {
            let rows = data
                .get("rows")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let columns = data
                .get("headers")
                .and_then(Value::as_array)
                .map_or(0, Vec::len)
                .max(
                    data.get("rows")
                        .and_then(Value::as_array)
                        .and_then(|rows| {
                            rows.iter().filter_map(Value::as_array).map(Vec::len).max()
                        })
                        .unwrap_or(0),
                );
            format!("table {columns} cols  {rows} rows")
        }
        "json" => String::from("json"),
        "log" => {
            let lines = data
                .get("lines")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            format!("log {lines} lines")
        }
        "note" => first_line_clipped(text(data, "text"), 72),
        "tests" => {
            let passed = data.get("passed").and_then(Value::as_u64).unwrap_or(0);
            let failed = data.get("failed").and_then(Value::as_u64).unwrap_or(0);
            let skipped = data.get("skipped").and_then(Value::as_u64).unwrap_or(0);
            if skipped > 0 {
                format!("{passed} passed, {failed} failed, {skipped} skipped")
            } else {
                format!("{passed} passed, {failed} failed")
            }
        }
        "github" => {
            if fallback.is_empty() {
                let kind = text(data, "kind");
                let prefix = if kind == "pull_request" {
                    "PR"
                } else {
                    "Issue"
                };
                let number = data.get("number").and_then(Value::as_u64).unwrap_or(0);
                let state = text(data, "state");
                let title = text(data, "title");
                format!("{prefix} #{number} [{state}] {title}")
            } else {
                first_line_clipped(fallback, 80)
            }
        }
        "markdown" | "latex" | "code" | "plain" => {
            let source = if fallback.trim().is_empty() {
                data.as_str().unwrap_or("")
            } else {
                fallback
            };
            let line = first_line_clipped(source, 72);
            if line.is_empty() {
                kind.to_owned()
            } else {
                line
            }
        }
        _ => {
            if fallback.trim().is_empty() {
                kind.to_owned()
            } else {
                first_line_clipped(fallback, 72)
            }
        }
    }
}

fn display_fact_summary(fact: &Value) -> String {
    let kind = text(fact, "kind");
    let data = fact.get("data").unwrap_or(&Value::Null);
    if kind == "show" {
        let inner = text(data, "kind");
        let value = data.get("value").unwrap_or(&Value::Null);
        display_summary_value(inner, value, text(data, "fallback"))
    } else {
        display_summary_value(kind, data, "")
    }
}

fn tool_card_summary(displays: &[Value]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for fact in displays {
        let summary = display_fact_summary(fact);
        if !summary.trim().is_empty() {
            parts.push(summary);
        }
        if parts.len() >= 2 {
            break;
        }
    }
    if parts.is_empty() {
        String::from("tool result")
    } else {
        parts.join("  \u{00b7} ")
    }
}

fn push_tool_diff(
    flow: &mut Vec<FlowLine>,
    value: &Value,
    wrap_w: usize,
    style: ToolCardStyle<'_>,
) {
    let created = value
        .get("created")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let deleted = value
        .get("deleted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let start = flow.len();
    let (path, added, removed) =
        push_show_diff(flow, value, style.theme, wrap_w, style.muted, style.bg);
    let (label, label_style) = if created {
        (format!("created {path}"), style.success.bold())
    } else if deleted {
        (format!("deleted {path}"), style.danger.bold())
    } else if path.is_empty() {
        (format!("diff  +{added} -{removed}"), style.accent.bold())
    } else {
        (format!("{path}  +{added} -{removed}"), style.accent.bold())
    };
    insert_show_header(flow, start, &label, label_style, style.bg);
}

fn push_tool_tree(
    flow: &mut Vec<FlowLine>,
    value: &Value,
    wrap_w: usize,
    style: ToolCardStyle<'_>,
) {
    let start = flow.len();
    let (root, count) = push_show_tree(
        flow,
        value,
        wrap_w,
        style.theme,
        style.base,
        style.accent,
        style.bg,
    );
    let label = if root.is_empty() {
        format!("tree  {count} nodes")
    } else {
        format!("{root}  {count} nodes")
    };
    insert_show_header(flow, start, &label, style.accent.bold(), style.bg);
}

fn push_tool_json(flow: &mut Vec<FlowLine>, value: &Value, style: ToolCardStyle<'_>) {
    let pretty = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    for line in pretty.lines() {
        push_show_json_line(flow, line, style.theme, style.base, style.muted, style.bg);
    }
}

fn push_tool_code(flow: &mut Vec<FlowLine>, source: &str, wrap_w: usize, style: ToolCardStyle<'_>) {
    let language = Language::detect("").unwrap_or(Language::Python);
    for spans in highlighted_code_lines_for(source, language, style.theme, wrap_w.saturating_sub(4))
    {
        let mut prefixed: Vec<(String, Style)> = vec![(String::from("  "), style.muted)];
        prefixed.extend(spans);
        show_spans_line(flow, prefixed, style.base, style.bg);
    }
}

fn push_tool_diagnostics(
    flow: &mut Vec<FlowLine>,
    data: &Value,
    wrap_w: usize,
    style: ToolCardStyle<'_>,
) {
    let state = text(data, "state");
    if state == "clean" {
        let path = text(data, "path");
        let elsewhere = data.get("elsewhere").and_then(Value::as_u64).unwrap_or(0);
        let suffix = if elsewhere > 0 {
            format!(" (+{elsewhere} elsewhere)")
        } else {
            String::new()
        };
        show_packet_line(
            flow,
            &format!("{path} clean{suffix}"),
            style.success.bold(),
            style.bg,
        );
        return;
    }
    if state == "pending" || state == "unavailable" {
        let detail = text(data, "reason");
        let code = text(data, "code");
        let suffix = if !detail.trim().is_empty() {
            format!(": {detail}")
        } else if !code.is_empty() {
            format!(": {code}")
        } else {
            String::new()
        };
        show_packet_line(
            flow,
            &format!("diagnostics {state}{suffix}"),
            style.warning.bold(),
            style.bg,
        );
        return;
    }
    let severity = text(data, "severity");
    let row_style = match severity {
        "error" | "Error" | "1" => style.danger.bold(),
        "warning" | "Warning" | "2" => style.warning.bold(),
        _ => style.accent.bold(),
    };
    let path = text(data, "path");
    let line = data
        .get("line")
        .and_then(Value::as_u64)
        .or_else(|| {
            data.get("range")
                .and_then(|range| range.get("start"))
                .and_then(|start| start.get("line"))
                .and_then(Value::as_u64)
                .map(|line| line + 1)
        })
        .unwrap_or(0);
    let location = if path.is_empty() {
        String::new()
    } else if line > 0 {
        format!("{path}:{line}")
    } else {
        path.to_owned()
    };
    let message = text(data, "message");
    let label = if severity.is_empty() {
        String::from("diagnostic")
    } else {
        severity.to_owned()
    };
    let header = if location.is_empty() {
        format!("{label}  {message}")
    } else {
        format!("{label} {location}  {message}")
    };
    for part in wrap(&header, wrap_w.saturating_sub(4).max(8)) {
        show_packet_line(flow, &part, row_style, style.bg);
    }
}

fn push_tool_tests(
    flow: &mut Vec<FlowLine>,
    data: &Value,
    wrap_w: usize,
    style: ToolCardStyle<'_>,
) {
    let passed = data.get("passed").and_then(Value::as_u64).unwrap_or(0);
    let failed = data.get("failed").and_then(Value::as_u64).unwrap_or(0);
    let skipped = data.get("skipped").and_then(Value::as_u64).unwrap_or(0);
    let total = data.get("total").and_then(Value::as_u64).unwrap_or(0);
    let duration = data.get("duration_ms").and_then(Value::as_u64);
    let summary_style = if failed > 0 {
        style.danger.bold()
    } else {
        style.success.bold()
    };
    let glyph = if failed > 0 { "\u{2717}" } else { "\u{2713}" };
    let mut summary = format!("{glyph} {passed} passed, {failed} failed");
    if skipped > 0 {
        let _ = write!(summary, ", {skipped} skipped");
    }
    if total > 0 {
        let _ = write!(summary, ", {total} total");
    }
    if let Some(duration) = duration {
        let _ = write!(summary, "  {duration} ms");
    }
    show_packet_line(flow, &summary, summary_style, style.bg);
    let Some(cases) = data.get("cases").and_then(Value::as_array) else {
        return;
    };
    for case in cases {
        let state = text(case, "state");
        let name = text(case, "name");
        let (case_style, case_glyph) = match state {
            "failed" => (style.danger, "\u{2717}"),
            "skipped" => (style.warning, "\u{2296}"),
            _ => (style.success, "\u{2713}"),
        };
        let mut line = format!("  {case_glyph} {name}");
        if let Some(ms) = case.get("duration_ms").and_then(Value::as_u64) {
            let _ = write!(line, "  {ms} ms");
        }
        show_packet_line(flow, &line, case_style, style.bg);
        let message = text(case, "message");
        if !message.trim().is_empty() {
            for part in wrap(message, wrap_w.saturating_sub(8).max(8)) {
                show_packet_line(flow, &part, style.danger, style.bg);
            }
        }
    }
}

fn push_tool_github(
    flow: &mut Vec<FlowLine>,
    data: &Value,
    wrap_w: usize,
    style: ToolCardStyle<'_>,
) {
    let kind = text(data, "kind");
    let prefix = if kind == "pull_request" {
        "PR"
    } else {
        "Issue"
    };
    let number = data.get("number").and_then(Value::as_u64).unwrap_or(0);
    let title = text(data, "title");
    let state = text(data, "state");
    let draft = data.get("draft").and_then(Value::as_bool).unwrap_or(false);
    let state_style = match state {
        "open" => style.success.bold(),
        "closed" => style.muted.bold(),
        _ => style.accent.bold(),
    };
    let draft_suffix = if draft { " (draft)" } else { "" };
    show_packet_line(
        flow,
        &format!("{prefix} #{number} [{state}] {title}{draft_suffix}"),
        state_style,
        style.bg,
    );
    let mut meta = Vec::new();
    let author = text(data, "author");
    if !author.is_empty() {
        meta.push(format!("@{author}"));
    }
    if let Some(labels) = data.get("labels").and_then(Value::as_array) {
        let names: Vec<&str> = labels.iter().filter_map(Value::as_str).collect();
        if !names.is_empty() {
            meta.push(format!("labels: {}", names.join(", ")));
        }
    }
    if !meta.is_empty() {
        show_packet_line(flow, &meta.join("  \u{00b7} "), style.muted, style.bg);
    }
    if let Some(checks) = data.get("checks")
        && let Some(object) = checks.as_object()
    {
        let passed = object.get("passed").and_then(Value::as_u64).unwrap_or(0);
        let failed = object.get("failed").and_then(Value::as_u64).unwrap_or(0);
        let pending = object.get("pending").and_then(Value::as_u64).unwrap_or(0);
        let checks_style = if failed > 0 {
            style.danger.bold()
        } else if pending > 0 {
            style.warning.bold()
        } else {
            style.success.bold()
        };
        show_packet_line(
            flow,
            &format!("checks: {passed} passed, {failed} failed, {pending} pending"),
            checks_style,
            style.bg,
        );
    }
    let url = text(data, "url");
    if !url.is_empty() {
        show_packet_line(flow, url, style.muted, style.bg);
    }
    let summary = text(data, "summary");
    if !summary.trim().is_empty() {
        for part in wrap(summary, wrap_w.saturating_sub(4).max(8)) {
            show_packet_line(flow, &part, style.base, style.bg);
        }
    }
}

fn render_show_fact(
    flow: &mut Vec<FlowLine>,
    data: &Value,
    wrap_w: usize,
    style: ToolCardStyle<'_>,
) {
    let inner = text(data, "kind");
    let value = data.get("value").unwrap_or(&Value::Null);
    let fallback = text(data, "fallback");
    match inner {
        "markdown" => {
            let source = value.as_str().unwrap_or(fallback);
            let start = flow.len();
            push_markdown_with_fences(
                flow,
                source,
                style.theme,
                wrap_w,
                FlowStyle {
                    base: style.base,
                    bg: style.bg,
                    align: FlowAlign::Left,
                },
                StripMarkers::Strip,
            );
            indent_flow_lines(flow, start, style.base);
        }
        "plain" => {
            let source = value.as_str().unwrap_or(fallback);
            push_show_plain(flow, source, wrap_w, style.base, style.bg);
        }
        "latex" => {
            let source = value.as_str().unwrap_or(fallback);
            let rendered = replen_ui::math::render_latex(source);
            push_show_plain(flow, &rendered, wrap_w, style.accent, style.bg);
        }
        "code" => {
            let source = value.as_str().unwrap_or(fallback);
            push_tool_code(flow, source, wrap_w, style);
        }
        "log" => {
            let lines: Vec<String> = value.get("lines").and_then(Value::as_array).map_or_else(
                || fallback.lines().map(str::to_owned).collect(),
                |items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                },
            );
            push_show_log(flow, &lines, wrap_w, style.base, style.muted, style.bg);
        }
        "json" => push_tool_json(flow, value, style),
        "diff" => push_tool_diff(flow, value, wrap_w, style),
        "table" => {
            let _ = push_show_table(
                flow,
                value,
                wrap_w,
                style.base,
                style.muted,
                style.accent,
                style.bg,
            );
        }
        "tree" => push_tool_tree(flow, value, wrap_w, style),
        "tests" => push_tool_tests(flow, value, wrap_w, style),
        "github" => push_tool_github(flow, value, wrap_w, style),
        "image" | "video" => {
            if fallback.trim().is_empty() {
                push_show_plain(flow, &value.to_string(), wrap_w, style.base, style.bg);
            } else {
                push_show_plain(flow, fallback, wrap_w, style.base, style.bg);
            }
        }
        _ => {
            if fallback.trim().is_empty() {
                push_tool_json(flow, value, style);
            } else {
                push_show_plain(flow, fallback, wrap_w, style.base, style.bg);
            }
        }
    }
}

fn render_cell_display_fact(
    flow: &mut Vec<FlowLine>,
    fact: &Value,
    wrap_w: usize,
    style: ToolCardStyle<'_>,
) {
    let kind = text(fact, "kind");
    let data = fact.get("data").unwrap_or(&Value::Null);
    match kind {
        "show" => render_show_fact(flow, data, wrap_w, style),
        "diff" => push_tool_diff(flow, data, wrap_w, style),
        "diagnostics" => push_tool_diagnostics(flow, data, wrap_w, style),
        "tree" => push_tool_tree(flow, data, wrap_w, style),
        "table" => {
            let _ = push_show_table(
                flow,
                data,
                wrap_w,
                style.base,
                style.muted,
                style.accent,
                style.bg,
            );
        }
        "json" => push_tool_json(flow, data, style),
        "log" => {
            let lines: Vec<String> =
                data.get("lines")
                    .and_then(Value::as_array)
                    .map_or_else(Vec::new, |items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    });
            push_show_log(flow, &lines, wrap_w, style.base, style.muted, style.bg);
        }
        "note" => push_show_plain(flow, text(data, "text"), wrap_w, style.base, style.bg),
        "progress" => {
            let label = text(data, "label");
            let done = data.get("done").and_then(Value::as_u64).unwrap_or(0);
            let total = data.get("total").and_then(Value::as_u64).unwrap_or(0);
            let line = if label.is_empty() {
                format!("{done}/{total}")
            } else {
                format!("{label}  {done}/{total}")
            };
            show_packet_line(flow, &line, style.accent, style.bg);
        }
        "cell" => {
            let status = text(data, "status");
            let source = text(data, "source");
            let line = if source.is_empty() {
                format!("cell {status}")
            } else {
                format!("cell {status}  {source}")
            };
            show_packet_line(flow, &line, style.accent, style.bg);
        }
        _ => {
            let fallback = data.as_str().unwrap_or("");
            if fallback.trim().is_empty() {
                push_tool_json(flow, data, style);
            } else {
                push_show_plain(flow, fallback, wrap_w, style.base, style.bg);
            }
        }
    }
}

/// Total completion reveal window in milliseconds (must stay under 250 ms).
pub(crate) const CARD_REVEAL_WINDOW_MS: u64 = 200;

fn line_hidden_by_card_reveal(view: &ViewState, line: &FlowLine) -> bool {
    let Some(reveal) = &line.card_reveal else {
        return false;
    };
    let Some(elapsed) = view.card_reveal_elapsed_ms.get(&reveal.key) else {
        return false;
    };
    if *elapsed >= CARD_REVEAL_WINDOW_MS {
        return false;
    }
    let total = u64::from(reveal.total.max(1));
    let slot = CARD_REVEAL_WINDOW_MS / total.max(1);
    let start = u64::from(reveal.display) * slot;
    *elapsed < start
}

fn annotate_card_reveal(flow: &mut [FlowLine], start: usize, key: &str, display: u16, total: u16) {
    for line in &mut flow[start..] {
        line.card_reveal = Some(CardRevealRef {
            key: key.to_owned(),
            display,
            total,
        });
    }
}

fn render_tool_card(ctx: &mut TranscriptCtx<'_>, block: &Value, global_index: usize) {
    let view = ctx.view;
    let style = ToolCardStyle {
        theme: ctx.theme,
        base: ctx.fg_style,
        muted: ctx.muted,
        accent: ctx.accent,
        success: ctx.success,
        danger: ctx.danger,
        warning: ctx.warning,
        bg: if view.display.transparent_background {
            None
        } else {
            Some(ctx.surface)
        },
    };
    let wrap_w = ctx.wrap_w;
    let chevron_x = ctx.gutter.saturating_add(1);
    let displays = block
        .get("displays")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let state = text(block, "state");
    let key = cell_key(block, global_index);
    let expanded = view.cell_is_expanded(&key, CellDefault::from(true));
    let (state_label, state_style) =
        cell_state_label_style(state, style.danger, style.warning, style.success);
    let summary = tool_card_summary(&displays);
    let glyph = if state == "running" {
        String::from(CARD_SPIN_SENTINEL)
    } else if expanded {
        String::from("\u{25be}")
    } else {
        String::from("\u{25b8}")
    };
    let rerun = block
        .get("rerun_of")
        .and_then(Value::as_u64)
        .map_or_default(|of| format!("  (rerun of cell {of})"));
    let header = format!(" {glyph} {summary}  {state_label}{rerun}");
    let flow = &mut ctx.flow;
    let actions = &mut ctx.actions;
    let header_line = flow.len();
    flow.push(FlowLine::styled(
        header,
        state_style,
        style.bg,
        FlowAlign::Left,
    ));
    if expanded {
        let total = u16::try_from(displays.len()).unwrap_or(u16::MAX);
        for (display_index, fact) in displays.iter().enumerate() {
            let start = flow.len();
            render_cell_display_fact(flow, fact, wrap_w, style);
            let display = u16::try_from(display_index).unwrap_or(u16::MAX);
            annotate_card_reveal(flow, start, &key, display, total);
        }
        let traceback = text(block, "traceback");
        if !traceback.trim().is_empty() {
            for line in traceback.trim_end().lines() {
                for part in wrap(line, wrap_w.saturating_sub(4).max(8)) {
                    show_packet_line(flow, &part, style.danger, style.bg);
                }
            }
        }
    } else if state == "running" {
        for line in live_output_tail(block, 3) {
            for part in wrap(&line, wrap_w.saturating_sub(4).max(8)) {
                show_packet_line(flow, &part, style.muted, style.bg);
            }
        }
    }
    flow.push(FlowLine::plain("", style.base));
    let end_line = flow.len();
    for line in header_line..end_line {
        actions.push(ActionRegion {
            line,
            x_off: 0,
            width: 0,
            id: format!("cell:open:{key}"),
        });
    }
    actions.push(ActionRegion {
        line: header_line,
        x_off: chevron_x,
        width: 2,
        id: format!("cell:toggle:{key}"),
    });
}

fn render_cell_block(ctx: &mut TranscriptCtx<'_>, block: &Value, global_index: usize) {
    if block
        .get("displays")
        .and_then(Value::as_array)
        .is_some_and(|displays| !displays.is_empty())
    {
        render_tool_card(ctx, block, global_index);
        return;
    }
    let info = cell_block_info(ctx, block, global_index);
    let header_line = ctx.flow.len();
    if info.has_body {
        ctx.toggle_lines
            .insert(header_line, format!("cell:toggle:{}", info.key));
    }
    let row_bg = info.header_bg.or(info.cell_bg);
    ctx.flow.push(FlowLine::styled(
        info.header.clone(),
        info.state_style,
        row_bg,
        FlowAlign::Left,
    ));
    if info.expanded {
        render_cell_code(ctx, block, &info);
        render_cell_output(ctx, &info);
    } else if info.state == "running" {
        render_cell_running_tail(ctx, block, &info);
    }
    ctx.flow.push(FlowLine::plain("", ctx.fg_style));
}

fn push_block_span(
    ctx: &mut TranscriptCtx<'_>,
    global_index: usize,
    fingerprint: u64,
    start: ConversationBoundary,
) {
    ctx.spans.push(BlockSpan {
        global_index,
        fingerprint,
        start,
    });
}

fn render_transcript_blocks(
    ctx: &mut TranscriptCtx<'_>,
    blocks: &[Value],
    order: &[(usize, usize, u64)],
    keep_blocks: usize,
    render_limit: usize,
) {
    let mut skip_until = 0usize;
    for (position, (block_index, global_index, fingerprint)) in order.iter().copied().enumerate() {
        if position >= render_limit {
            break;
        }
        if position < keep_blocks {
            continue;
        }
        let block = &blocks[block_index];
        let block_kind = text(block, "type");
        if position < skip_until && !matches!(block_kind, "say" | "closing") {
            push_block_span(
                ctx,
                global_index,
                fingerprint,
                ConversationBoundary {
                    flow: ctx.flow.len(),
                    actions: ctx.actions.len(),
                    sources: ctx.sources.len(),
                },
            );
            continue;
        }
        let block_start = ctx.flow.len();
        let block_boundary = ConversationBoundary {
            flow: ctx.flow.len(),
            actions: ctx.actions.len(),
            sources: ctx.sources.len(),
        };
        if position < skip_until && !matches!(block_kind, "say" | "closing") {
            push_block_span(ctx, global_index, fingerprint, block_boundary);
            continue;
        }
        match block_kind {
            "section" => render_section_block(
                ctx,
                block,
                blocks,
                order,
                position,
                global_index,
                &mut skip_until,
            ),
            "user" => render_user_block(ctx, block),
            "system" => render_system_block(ctx, block, global_index),
            "thought" => {
                if render_thought_block(
                    ctx,
                    block,
                    global_index,
                    fingerprint,
                    block_start,
                    block_boundary,
                ) {
                    continue;
                }
            }
            "recap" => render_recap_block(ctx, block),
            "say" => render_say_block(ctx, block),
            "closing" => render_closing_block(ctx, block),
            "show" => push_show_block(
                &mut ctx.flow,
                block,
                ctx.theme,
                ctx.wrap_w,
                Transparency::from(ctx.view.display.transparent_background),
            ),
            "cell" => render_cell_block(ctx, block, global_index),
            "permission" => render_permission_block(ctx, block),
            _ => render_default_block(ctx, block),
        }
        if matches!(
            block_kind,
            "user" | "say" | "closing" | "thought" | "system"
        ) {
            for line in block_start..ctx.flow.len() {
                ctx.actions.push(ActionRegion {
                    line,
                    x_off: 0,
                    width: 0,
                    id: format!("message:{global_index}"),
                });
            }
        }
        push_block_span(ctx, global_index, fingerprint, block_boundary);
    }
}

fn build_conversation_document(
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    area: Rect,
    order: &[(usize, usize, u64)],
    mut seeded: Option<ConversationDocument>,
) -> ConversationDocument {
    let mut seed = seed_conversation_build(&mut seeded, order);
    let seeded_existing = seed.seeded_existing;
    let keep_blocks = seed.keep_blocks;
    let render_limit = seed.render_limit;
    let mut prepend_doc = seed.prepend_doc.take();
    let mut ctx = TranscriptCtx::new(snapshot, theme, view, spec, area, seed);
    if !seeded_existing && ctx.has_terminals {
        render_terminal_summary(&mut ctx);
    }
    if let Some(blocks) = snapshot.get("transcript").and_then(Value::as_array) {
        render_transcript_blocks(&mut ctx, blocks, order, keep_blocks, render_limit);
    }
    if let Some(previous) = prepend_doc.take() {
        apply_prepended_document(&mut ctx, previous);
    }
    let transcript_end = ctx.transcript_boundary();
    render_queue_bubbles(&mut ctx);
    ctx.into_document(transcript_end)
}

fn conversation_document(
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    area: Rect,
    style: &str,
) -> std::rc::Rc<ConversationDocument> {
    let key = conversation_key(snapshot, theme, view, area, style);
    let transcript_blocks = snapshot.get("transcript").and_then(Value::as_array);
    // A cache hit must not walk or fingerprint the whole transcript: idle
    // frames and spinner ticks hit this path with nothing changed.
    if let Some(key) = &key {
        let hit = CONVERSATION_CACHE.with(|cell| {
            let slot = cell.borrow();
            slot.as_ref().and_then(|(existing, document)| {
                (existing == key).then(|| std::rc::Rc::clone(document))
            })
        });
        if let Some(document) = hit {
            return document;
        }
    }
    let order = conversation_order(snapshot, transcript_blocks);
    let mut seeded = take_seeded_document(key.as_ref(), view);
    let mut build = move || {
        build_conversation_document(snapshot, theme, view, spec, area, &order, seeded.take())
    };
    if let Some(key) = key {
        CONVERSATION_CACHE.with(|cell| {
            let mut slot = cell.borrow_mut();
            if let Some((existing, document)) = slot.as_ref()
                && existing == &key
            {
                return std::rc::Rc::clone(document);
            }
            let document = std::rc::Rc::new(build());
            *slot = Some((key, std::rc::Rc::clone(&document)));
            document
        })
    } else {
        std::rc::Rc::new(build())
    }
}

fn draw_pulse_welcome_frame(
    buffer: &mut CellBuffer,
    theme: &Theme,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
) {
    let border = fg(theme, "border");
    fill(
        buffer,
        Rect::new(x, y, width, height),
        solid(theme, "surface", "text"),
    );
    for col in (x + 1)..(x + width.saturating_sub(1)) {
        buffer.set(col, y, '\u{2500}', border);
        buffer.set(col, y + height - 1, '\u{2500}', border);
    }
    for row in (y + 1)..(y + height - 1) {
        buffer.set(x, row, '\u{2502}', border);
        buffer.set(x + width - 1, row, '\u{2502}', border);
    }
    buffer.set(x, y, '\u{256d}', border);
    buffer.set(x + width - 1, y, '\u{256e}', border);
    buffer.set(x, y + height - 1, '\u{2570}', border);
    buffer.set(x + width - 1, y + height - 1, '\u{256f}', border);
}

fn render_pulse_welcome(buffer: &mut CellBuffer, snapshot: &Value, theme: &Theme, area: Rect) {
    let meta = snapshot_meta(snapshot);
    let width = area.w.saturating_sub(4).min(96);
    if width < 48 || area.h < 9 {
        return;
    }
    let height = area.h.saturating_sub(2).min(12);
    let x = area.x + (area.w.saturating_sub(width)) / 2;
    let y = area.y + 1;
    draw_pulse_welcome_frame(buffer, theme, x, y, width, height);
    write(
        buffer,
        x + 3,
        y + 1,
        "\u{03bb}",
        4,
        fg(theme, "accent").bold(),
    );
    write(buffer, x + 3, y + 2, "replen", 16, fg(theme, "text").bold());
    write(buffer, x + 3, y + 3, "pulse", 16, fg(theme, "link").bold());
    write(
        buffer,
        x + 3,
        y + 5,
        &clip_ellipsis(&meta.model, 20),
        20,
        fg(theme, "accent"),
    );
    write(
        buffer,
        x + 3,
        y + 6,
        &clip_ellipsis(&format!("effort {}", meta.effort), 20),
        20,
        fg(theme, "muted"),
    );
    write(
        buffer,
        x + 3,
        y + 7,
        &clip_ellipsis(&format!("ctx {}", context_usage_label(snapshot)), 20),
        20,
        fg(theme, "muted"),
    );
    let split = x + 24;
    for row in (y + 1)..(y + height - 1) {
        buffer.set(split, row, '\u{2502}', fg(theme, "border"));
    }
    let rx = split + 2;
    let rw = width.saturating_sub(28);
    write(buffer, rx, y + 1, "START HERE", rw, fg(theme, "faint"));
    let keys = [
        ("Ctrl-P", "commands and styles"),
        ("F1", "keyboard help"),
        ("Alt-1..9", "core views and plugin tabs"),
        ("Ctrl-Tab", "next tab"),
    ];
    let mut row = y + 2;
    for (key, label) in keys {
        if row >= y + height - 1 {
            break;
        }
        write(buffer, rx, row, key, 10, fg(theme, "accent").bold());
        write_ellipsis(
            buffer,
            rx + 11,
            row,
            label,
            rw.saturating_sub(11),
            fg(theme, "muted"),
        );
        row += 1;
    }
    row += 1;
    if row < y + height - 1 {
        write(buffer, rx, row, "RECENT SESSIONS", rw, fg(theme, "faint"));
        row += 1;
    }
    if let Some(sessions) = snapshot.get("sessions").and_then(Value::as_array) {
        for session in sessions
            .iter()
            .filter(|item| !item.get("active").and_then(Value::as_bool).unwrap_or(false))
            .take(3)
        {
            if row >= y + height - 1 {
                break;
            }
            let title = text(session, "title");
            write_ellipsis(buffer, rx, row, title, rw, fg(theme, "text"));
            row += 1;
        }
    }
}

fn lowercase_stable_outside_ascii(text: &str) -> bool {
    text.bytes().all(|byte| byte < 0x80)
        || text.chars().all(|ch| {
            ch.is_ascii() || {
                let mut lower = ch.to_lowercase();
                lower.next() == Some(ch) && lower.next().is_none()
            }
        })
}

fn contains_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    if lowercase_stable_outside_ascii(haystack) {
        let needle = needle_lower.as_bytes();
        if needle.is_empty() {
            return true;
        }
        let haystack = haystack.as_bytes();
        if needle.len() > haystack.len() {
            return false;
        }
        let first = needle[0];
        let last_start = haystack.len() - needle.len();
        for start in 0..=last_start {
            if haystack[start].to_ascii_lowercase() != first {
                continue;
            }
            if haystack[(start + 1)..(last_start + needle.len())]
                .iter()
                .zip(&needle[1..])
                .all(|(hay, needle)| hay.to_ascii_lowercase() == *needle)
            {
                return true;
            }
        }
        false
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

struct ConversationFrame {
    document: std::rc::Rc<ConversationDocument>,
    search_visible: Option<std::rc::Rc<Vec<usize>>>,
    selected_match: usize,
    match_count: usize,
    total_lines: usize,
    start: usize,
    effective_scroll: usize,
    content_height: usize,
    gutter: usize,
    log_gutter: bool,
}

fn conversation_search_matches(
    document: &ConversationDocument,
    term: &str,
) -> std::rc::Rc<Vec<usize>> {
    let cached = document
        .search_cache
        .borrow()
        .as_ref()
        .and_then(|(cached_term, matches)| {
            (cached_term == term).then(|| std::rc::Rc::clone(matches))
        });
    if let Some(matches) = cached {
        return matches;
    }
    let needle = term.to_lowercase();
    let matches = std::rc::Rc::new(
        document
            .flow
            .iter()
            .enumerate()
            .filter(|(_, line)| contains_case_insensitive(&line.text, &needle))
            .map(|(index, _)| index)
            .collect::<Vec<_>>(),
    );
    *document.search_cache.borrow_mut() = Some((term.to_owned(), std::rc::Rc::clone(&matches)));
    matches
}

fn prepare_conversation_frame(
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    area: Rect,
    style: &str,
) -> ConversationFrame {
    let document = conversation_document(snapshot, theme, view, spec, area, style);
    *view.conversation_sources.borrow_mut() = std::rc::Rc::clone(&document.sources);
    let search_term = view.search.as_deref().filter(|term| !term.is_empty());
    let search_visible = search_term.map(|term| conversation_search_matches(&document, term));
    let match_count = search_visible.as_ref().map_or(0, |visible| visible.len());
    let selected_match = if match_count == 0 {
        0
    } else {
        view.search_selected.min(match_count - 1)
    };
    let content_height = area.h;
    let total_lines = search_visible
        .as_ref()
        .map_or(document.flow.len(), |visible| visible.len());
    let max_scroll = total_lines.saturating_sub(content_height);
    view.conversation_metrics.set(ConversationMetrics {
        total_lines,
        content_height,
        search_active: search_term.is_some(),
        viewport_x: area.x,
        viewport_y: area.y,
        viewport_w: area.w,
    });
    let detached = !view.follow_live && search_term.is_none();
    let start = if search_term.is_some() && total_lines > 0 {
        selected_match
            .saturating_sub(content_height / 2)
            .min(max_scroll)
    } else if detached {
        view.detached_top.unwrap_or(max_scroll).min(max_scroll)
    } else {
        max_scroll
    };
    let effective_scroll = if detached {
        max_scroll.saturating_sub(start)
    } else {
        0
    };
    let log_gutter = spec.line_numbers.is_on();
    let gutter = if log_gutter { 5 } else { 1 };
    view.selection_clip.set(Some(SelectionClip::new(
        area.x.saturating_add(gutter),
        area.y,
        area.w.saturating_sub(gutter + 1),
        area.h,
    )));
    ConversationFrame {
        document,
        search_visible,
        selected_match,
        match_count,
        total_lines,
        start,
        effective_scroll,
        content_height,
        gutter,
        log_gutter,
    }
}

#[derive(Clone, Copy)]
struct RowGeometry {
    area: Rect,
    row: usize,
    gutter: usize,
    log_gutter: bool,
}

fn conversation_row_regions(
    regions: &mut HitMap,
    document: &ConversationDocument,
    toggle_lines: &std::collections::BTreeMap<usize, String>,
    line_index: usize,
    geometry: RowGeometry,
) {
    let area = geometry.area;
    let row = geometry.row;
    let gutter = geometry.gutter;
    let first_action = document
        .actions
        .partition_point(|action| action.line < line_index);
    let line_actions = &document.actions[first_action..];
    for action in line_actions
        .iter()
        .take_while(|action| action.line == line_index)
        .filter(|action| action.width == 0)
    {
        regions.push(
            action.id.clone(),
            Rect::new(area.x + gutter, row, area.w.saturating_sub(gutter + 1), 1),
        );
    }
    if let Some(region_id) = toggle_lines.get(&line_index) {
        regions.push(
            region_id.clone(),
            Rect::new(area.x + gutter, row, area.w.saturating_sub(gutter + 1), 1),
        );
    }
    for action in line_actions
        .iter()
        .take_while(|action| action.line == line_index)
        .filter(|action| action.width > 0)
    {
        regions.push(
            action.id.clone(),
            Rect::new(area.x + action.x_off, row, action.width, 1),
        );
    }
}

fn draw_conversation_row_search(
    buffer: &mut CellBuffer,
    theme: &Theme,
    geometry: RowGeometry,
    line_index: usize,
    line: &FlowLine,
    syntax_lines: &std::collections::BTreeMap<usize, Vec<(String, Style)>>,
    selected: Selected,
) {
    let area = geometry.area;
    let row = geometry.row;
    let accent = fg(theme, "accent");
    let muted = fg(theme, "muted");
    let prefix = if selected.is_selected() { "› " } else { "  " };
    let prefix_style = if selected.is_selected() {
        accent.bold()
    } else {
        muted
    };
    write(buffer, area.x + 1, row, prefix, 2, prefix_style);
    let x = area.x + 3;
    let width = area.w.saturating_sub(4);
    if let Some(spans) = syntax_lines.get(&line_index) {
        write_spans(buffer, x, row, spans, width);
    } else if let Some(spans) = &line.spans {
        write_spans(buffer, x, row, spans, width);
    } else {
        let style = if selected.is_selected() {
            accent.bold()
        } else {
            line.style
        };
        write(buffer, x, row, &line.text, width, style);
    }
}

fn draw_conversation_row_default(
    buffer: &mut CellBuffer,
    theme: &Theme,
    view: &ViewState,
    geometry: RowGeometry,
    line_index: usize,
    line: &FlowLine,
    syntax_lines: &std::collections::BTreeMap<usize, Vec<(String, Style)>>,
) {
    match line.align {
        FlowAlign::Left => {}
    }
    let area = geometry.area;
    let row = geometry.row;
    let gutter = geometry.gutter;
    let border = fg(theme, "border");
    if geometry.log_gutter {
        write_right(
            buffer,
            area.x,
            row,
            3,
            &format!("{:03}", line_index + 1),
            fg(theme, "faint"),
        );
        buffer.set(area.x + 4, row, '│', border);
    }
    if let Some(bg_style) = line.bg {
        fill(buffer, Rect::new(area.x, row, area.w, 1), bg_style);
    }
    if line_hidden_by_card_reveal(view, line) {
        return;
    }
    let content_x = area.x + gutter;
    let content_w = area.w.saturating_sub(gutter + 1);
    if let Some(image) = &line.image {
        view.graphics_slots.borrow_mut().push(GraphicsSlot {
            source: image.source.clone(),
            label: image.label.clone(),
            x: content_x + 1,
            y: row,
            cols: content_w.saturating_sub(2).min(64),
            rows: image.rows.min(area.bottom().saturating_sub(row)),
        });
    }
    if let Some(spans) = syntax_lines.get(&line_index) {
        write_spans(
            buffer,
            content_x + 1,
            row,
            spans,
            content_w.saturating_sub(1),
        );
    } else if let Some(spans) = &line.spans {
        write_spans(buffer, content_x, row, spans, content_w);
    } else if line.text.contains(CARD_SPIN_SENTINEL) {
        let rendered = line
            .text
            .replace(CARD_SPIN_SENTINEL, card_spinner_glyph(view.spinner_frame));
        write(buffer, content_x, row, &rendered, content_w, line.style);
    } else {
        write(buffer, content_x, row, &line.text, content_w, line.style);
    }
}

fn draw_conversation_rows(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    frame: &ConversationFrame,
    area: Rect,
    regions: &mut HitMap,
) {
    let RenderEnv { theme, view, .. } = env;
    let document = &frame.document;
    let search_term = view.search.as_deref().filter(|term| !term.is_empty());
    let mut source_rows = Vec::new();
    let rows_to_draw = frame
        .total_lines
        .saturating_sub(frame.start)
        .min(frame.content_height);
    for offset in 0..rows_to_draw {
        let display_index = frame.start + offset;
        let line_index = frame
            .search_visible
            .as_ref()
            .map_or(display_index, |visible| visible[display_index]);
        let row = area.y + offset;
        let line = &document.flow[line_index];
        source_rows.push((row, line.source_block, line.source_range));
        let geometry = RowGeometry {
            area,
            row,
            gutter: frame.gutter,
            log_gutter: frame.log_gutter,
        };
        conversation_row_regions(
            regions,
            document,
            &document.toggle_lines,
            line_index,
            geometry,
        );
        if search_term.is_some() {
            let selected = Selected::from(display_index == frame.selected_match);
            draw_conversation_row_search(
                buffer,
                theme,
                geometry,
                line_index,
                line,
                &document.syntax_lines,
                selected,
            );
            continue;
        }
        draw_conversation_row_default(
            buffer,
            theme,
            view,
            geometry,
            line_index,
            line,
            &document.syntax_lines,
        );
    }
    *view.conversation_source_rows.borrow_mut() = source_rows;
}

fn render_pulse_empty_conversation(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    area: Rect,
    composer: Rect,
    show_context: ShowContext,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        ..
    } = env;
    render_pulse_welcome(buffer, snapshot, theme, area);
    view.conversation_metrics.set(ConversationMetrics {
        total_lines: 0,
        content_height: area.h,
        search_active: false,
        viewport_x: area.x,
        viewport_y: area.y,
        viewport_w: area.w,
    });
    let meta = meta_for_composer(snapshot);
    render_composer(buffer, env, composer, &meta, regions);
    let footer = FooterContext {
        composer,
        search_term: None,
        match_count: 0,
        selected_match: 0,
        effective_scroll: 0,
        show_context: show_context.is_shown(),
    };
    render_dock_footer(buffer, env, &footer, regions);
}

fn render_conversation(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    style: &str,
    area: Rect,
    composer: Rect,
    show_context: ShowContext,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    // Drop the previous frame's source handle before building: an incremental
    // document reuses its source table in place when it is the sole owner.
    *view.conversation_sources.borrow_mut() = std::rc::Rc::new(Vec::new());
    view.graphics_slots.borrow_mut().clear();
    let transcript_empty = snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    let queue_empty = snapshot
        .get("queue")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    if spec.name == "pulse" && transcript_empty && queue_empty && view.search.is_none() {
        render_pulse_empty_conversation(buffer, env, area, composer, show_context, regions);
        return;
    }
    let frame = prepare_conversation_frame(snapshot, theme, view, spec, area, style);
    let search_term = view.search.as_deref().filter(|term| !term.is_empty());
    if search_term.is_some() && frame.total_lines == 0 {
        write(
            buffer,
            area.x + 1,
            area.y,
            "No transcript matches",
            area.w.saturating_sub(1),
            fg(theme, "muted"),
        );
    }
    draw_conversation_rows(buffer, env, &frame, area, regions);
    let meta = meta_for_composer(snapshot);
    render_composer(buffer, env, composer, &meta, regions);
    let footer = FooterContext {
        composer,
        search_term,
        match_count: frame.match_count,
        selected_match: frame.selected_match,
        effective_scroll: frame.effective_scroll,
        show_context: show_context.is_shown(),
    };
    render_dock_footer(buffer, env, &footer, regions);
}

fn meta_for_composer(snapshot: &Value) -> Meta {
    snapshot_meta(snapshot)
}

pub struct ComposerDraftLayout {
    pub lines: Vec<String>,
    /// Draft char offset where each rendered line begins.
    pub line_starts: Vec<usize>,
    pub cursor_row: usize,
    pub cursor_char: usize,
}

#[must_use]
pub fn composer_input_width(spec: &StyleSpec, width: usize) -> usize {
    let inward = if spec.composer == ComposerStyle::Box {
        2
    } else {
        1
    };
    let prompt_x = inward;
    let input_x = prompt_x + 2;
    let send_w = text_width("[ Send ]");
    let send_x = width.saturating_sub(send_w + 2);
    send_x.saturating_sub(input_x + 1)
}

#[must_use]
pub fn layout_composer_draft(draft: &str, cursor: usize, max_width: usize) -> ComposerDraftLayout {
    let max_width = max_width.max(1);
    let chars: Vec<char> = draft.chars().collect();
    let cursor = cursor.min(chars.len());
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut paragraph_start = 0usize;
    let mut index = 0usize;
    while index <= chars.len() {
        if index == chars.len() || chars[index] == '\n' {
            layout_composer_paragraph(&chars, paragraph_start, index, max_width, &mut ranges);
            index += 1;
            paragraph_start = index;
        } else {
            index += 1;
        }
    }
    if ranges.is_empty() {
        ranges.push((0, 0));
    }
    let cursor_row = ranges
        .iter()
        .rposition(|(start, _)| *start <= cursor)
        .unwrap_or(0);
    let line_starts: Vec<usize> = ranges.iter().map(|(start, _)| *start).collect();
    let lines: Vec<String> = ranges
        .iter()
        .map(|&(start, end)| chars[start..end].iter().filter(|&&ch| ch != '\r').collect())
        .collect();
    let cursor_char = cursor.saturating_sub(line_starts[cursor_row]);
    ComposerDraftLayout {
        lines,
        line_starts,
        cursor_row,
        cursor_char,
    }
}

fn layout_composer_paragraph(
    chars: &[char],
    start: usize,
    end: usize,
    max_width: usize,
    ranges: &mut Vec<(usize, usize)>,
) {
    if start == end {
        ranges.push((start, end));
        return;
    }
    let mut line_start = start;
    let mut index = start;
    let mut line_width = 0usize;
    let mut space_break: Option<usize> = None;
    let mut punct_break: Option<usize> = None;
    while index < end {
        let ch = chars[index];
        let cw = if ch == '\r' {
            0
        } else {
            unicode_width::UnicodeWidthChar::width(ch)
                .unwrap_or(1)
                .max(1)
        };
        if line_width > 0 && line_width + cw > max_width {
            let split = space_break
                .filter(|break_at| *break_at > line_start && *break_at <= index)
                .or_else(|| {
                    punct_break.filter(|break_at| *break_at > line_start && *break_at <= index)
                });
            let split = split.unwrap_or(index);
            ranges.push((line_start, split));
            line_start = split;
            line_width = 0;
            space_break = None;
            punct_break = None;
            for (offset, &moved) in chars[split..index].iter().enumerate() {
                let moved_width = if moved == '\r' {
                    0
                } else {
                    unicode_width::UnicodeWidthChar::width(moved)
                        .unwrap_or(1)
                        .max(1)
                };
                line_width += moved_width;
                if moved == ' ' || moved == '\t' {
                    space_break = Some(split + offset + 1);
                } else if crate::paint::is_soft_wrap_break(moved) {
                    punct_break = Some(split + offset + 1);
                }
            }
            continue;
        }
        line_width += cw;
        index += 1;
        if ch == ' ' || ch == '\t' {
            space_break = Some(index);
        } else if crate::paint::is_soft_wrap_break(ch) {
            punct_break = Some(index);
        }
    }
    ranges.push((line_start, end));
}

fn composer_preview_rows_for(pixel_protocol: PixelProtocol, draft: &str) -> usize {
    if pixel_protocol.is_pixel() && !draft_attachments(draft).is_empty() {
        2
    } else {
        0
    }
}

fn composer_preview_rows(draft: &str) -> usize {
    composer_preview_rows_for(
        PixelProtocol::from(crate::image_protocol::is_pixel(
            crate::image_protocol::GraphicsProtocol::detect(),
        )),
        draft,
    )
}

#[must_use]
pub fn layout_composer_draft_lines(draft: &str, max_width: usize) -> Vec<String> {
    layout_composer_draft(draft, 0, max_width).lines
}

/// Composer widget rectangle for the active conversation view.
#[must_use]
pub fn composer_rect(
    spec: &StyleSpec,
    view: &ViewState,
    width: usize,
    height: usize,
) -> Option<Rect> {
    if view.tab != Tab::Conversation {
        return None;
    }
    let layout = compute_layout(spec, view, width);
    let composer_h = composer_height_for(
        &view.draft,
        view.cursor,
        spec,
        layout.col_w,
        height,
        layout.content_y,
    );
    let composer_top = height.saturating_sub(1 + composer_h);
    if composer_top >= height {
        return None;
    }
    Some(Rect::new(
        layout.col_x,
        composer_top,
        layout.col_w,
        composer_h.min(height.saturating_sub(composer_top)),
    ))
}

fn snap_draft_cursor(text: &str, cursor: usize) -> usize {
    let byte = text
        .char_indices()
        .nth(cursor)
        .map_or(text.len(), |(index, _)| index);
    let snapped = replen_ui::selection::snap_to_grapheme_boundary(text, byte);
    text[..snapped].chars().count()
}

/// Resolve a pointer position over the composer draft to a draft char offset.
///
/// With clamp true, positions outside the input clamp to the start, end or
/// visible row edges so dragging a selection past the composer still extends
/// it predictably.
#[must_use]
pub fn composer_cursor_at(
    view: &ViewState,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    clamp: CursorClamp,
) -> Option<usize> {
    let spec = &view.style_spec;
    let rect = composer_rect(spec, view, width, height)?;
    if rect.h < 4 || rect.w < 20 {
        return None;
    }
    let inward = if spec.composer == ComposerStyle::Box {
        2
    } else {
        1
    };
    let input_x = rect.x + inward + 2;
    let input_w = composer_input_width(spec, rect.w).max(1);
    let first_y = rect.y + 1;
    let max_lines = rect
        .h
        .saturating_sub(3 + composer_preview_rows(&view.draft))
        .max(1);
    if !clamp.is_clamped()
        && (x < input_x || x >= input_x + input_w || y < first_y || y >= first_y + max_lines)
    {
        return None;
    }
    let layout = layout_composer_draft(&view.draft, view.cursor, input_w);
    let scroll_start = if layout.lines.len() <= max_lines {
        0
    } else {
        layout.cursor_row.saturating_sub(max_lines - 1)
    };
    let draft_len = view.draft.chars().count();
    if clamp.is_clamped() {
        if y < first_y {
            return Some(0);
        }
        if y >= first_y + max_lines {
            return Some(draft_len);
        }
    }
    let row = (y - first_y + scroll_start).min(layout.lines.len().saturating_sub(1));
    let line = layout.lines.get(row)?;
    let col = x.saturating_sub(input_x);
    let mut offset = 0usize;
    let mut used = 0usize;
    for ch in line.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch)
            .unwrap_or(1)
            .max(1);
        if used + cw > col {
            break;
        }
        used += cw;
        offset += 1;
    }
    let prefix = layout.line_starts.get(row).copied().unwrap_or(0);
    let cursor = (prefix + offset).min(draft_len);
    Some(snap_draft_cursor(&view.draft, cursor))
}

#[must_use]
pub fn composer_height_for(
    draft: &str,
    cursor: usize,
    spec: &StyleSpec,
    width: usize,
    height: usize,
    content_y: usize,
) -> usize {
    let input_width = composer_input_width(spec, width).max(1);
    let layout = layout_composer_draft(draft, cursor, input_width);
    let preview_rows = composer_preview_rows(draft);
    let max_composer = height.saturating_sub(content_y + 4).max(4);
    let max_input_lines = max_composer.saturating_sub(3 + preview_rows).clamp(1, 8);
    let visible_lines = layout.lines.len().clamp(1, max_input_lines);
    (visible_lines + 3 + preview_rows).min(max_composer).max(4)
}

struct ComposerArea {
    rect: Rect,
    inward: usize,
    input_x: usize,
    input_w: usize,
    input_first_y: usize,
    input_rows: usize,
    chips_y: usize,
    preview_rows: usize,
    send_x: usize,
    send_w: usize,
}

fn composer_area(spec: &StyleSpec, rect: Rect, draft: &str) -> ComposerArea {
    let inward = if spec.composer == ComposerStyle::Box {
        2
    } else {
        1
    };
    let input_first_y = rect.y + 1;
    let preview_rows = composer_preview_rows(draft);
    let chips_y = rect.y + rect.h.saturating_sub(2 + preview_rows);
    let input_rows = chips_y.saturating_sub(input_first_y).max(1);
    let prompt_x = rect.x + inward;
    let input_x = prompt_x + 2;
    let send_w = text_width("[ Send ]");
    let send_x = rect.right().saturating_sub(send_w + 2);
    let input_w = composer_input_width(spec, rect.w).max(1);
    ComposerArea {
        rect,
        inward,
        input_x,
        input_w,
        input_first_y,
        input_rows,
        chips_y,
        preview_rows,
        send_x,
        send_w,
    }
}

fn render_composer_observer(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    rect: Rect,
) -> bool {
    let observer = snapshot
        .get("read_only")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || snapshot
            .get("observer")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if !observer {
        return false;
    }
    let surface = widget_surface(
        theme,
        Transparency::from(view.display.transparent_background),
        "surface",
        "text",
    );
    let border = fg(theme, "border");
    let warning = fg(theme, "warning");
    fill(buffer, rect, surface);
    rule(buffer, rect.x, rect.y, rect.w, '─', border);
    rule(
        buffer,
        rect.x,
        rect.bottom().saturating_sub(1),
        rect.w,
        '─',
        border,
    );
    write(
        buffer,
        rect.x + 2,
        rect.y + 1,
        "Observer view · read-only transcript · input disabled",
        rect.w.saturating_sub(4),
        warning.bold(),
    );
    true
}

fn draw_composer_frame(
    buffer: &mut CellBuffer,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    area: &ComposerArea,
) {
    if spec.composer == ComposerStyle::Plain {
        return;
    }
    let rect = area.rect;
    let border = fg(theme, "border");
    let boxed = spec.composer == ComposerStyle::Box;
    let surface = widget_surface(
        theme,
        Transparency::from(view.display.transparent_background),
        "surface",
        "text",
    );
    fill(
        buffer,
        Rect::new(rect.x, rect.y + 1, rect.w, rect.h.saturating_sub(2)),
        surface,
    );
    let ch = spec.divider_char().unwrap_or('─');
    let bottom = rect.bottom().saturating_sub(1);
    rule(buffer, rect.x, rect.y, rect.w, ch, border);
    if boxed {
        buffer.set(rect.x, rect.y, '┌', border);
        buffer.set(rect.right().saturating_sub(1), rect.y, '┐', border);
        for row in (rect.y + 1)..bottom {
            buffer.set(rect.x, row, '│', border);
            buffer.set(rect.right().saturating_sub(1), row, '│', border);
        }
    }
    rule(buffer, rect.x, bottom, rect.w, ch, border);
    if boxed {
        buffer.set(rect.x, bottom, '└', border);
        buffer.set(rect.right().saturating_sub(1), bottom, '┘', border);
    }
}

fn composer_display_line(draft: &str, line: &str, start: usize) -> (String, Vec<(usize, usize)>) {
    let line_chars: Vec<char> = line.chars().collect();
    let mut display_chars = line_chars.clone();
    let mut chips: Vec<(usize, usize)> = Vec::new();
    for (span_start, span_end, name) in attachment_chip_spans(draft) {
        let lo = span_start.max(start);
        let hi = span_end.min(start + line_chars.len());
        if lo >= hi {
            continue;
        }
        let from = lo - start;
        let to = hi - start;
        let len = to - from;
        let label = format!("[{name}]");
        let mut chip: Vec<char> = label.chars().take(len).collect();
        while chip.len() < len {
            chip.push(' ');
        }
        for (offset, ch) in chip.into_iter().enumerate() {
            if from + offset < display_chars.len() {
                display_chars[from + offset] = ch;
            }
        }
        chips.push((from, to));
    }
    (display_chars.into_iter().collect(), chips)
}

fn apply_composer_selection(
    buffer: &mut CellBuffer,
    theme: &Theme,
    view: &ViewState,
    area: &ComposerArea,
    row: usize,
    line: &str,
    start: usize,
) {
    let Some((anchor, focus)) = view.draft_selection else {
        return;
    };
    let (lo, hi) = if anchor <= focus {
        (anchor, focus)
    } else {
        (focus, anchor)
    };
    let mut col = 0usize;
    let mut sel_start: Option<usize> = None;
    let mut sel_end: Option<usize> = None;
    for (offset, ch) in line.chars().enumerate() {
        let draft_index = start + offset;
        let cw = unicode_width::UnicodeWidthChar::width(ch)
            .unwrap_or(1)
            .max(1);
        if draft_index >= lo && draft_index < hi {
            if sel_start.is_none() {
                sel_start = Some(col);
            }
            sel_end = Some(col + cw);
        }
        col += cw;
    }
    if let (Some(from), Some(to)) = (sel_start, sel_end) {
        let style = solid(theme, "selection", "text");
        for x in from..to.min(area.input_w) {
            buffer.set_style(area.input_x + x, row, style);
        }
    }
}

fn apply_composer_caret(
    buffer: &mut CellBuffer,
    area: &ComposerArea,
    row: usize,
    line: &str,
    cursor_char: usize,
    input_style: Style,
) {
    let col = line
        .chars()
        .take(cursor_char)
        .map(|ch| {
            unicode_width::UnicodeWidthChar::width(ch)
                .unwrap_or(1)
                .max(1)
        })
        .sum::<usize>();
    if col < area.input_w {
        if col < text_width(line) {
            if let Some(cell) = buffer.cell(area.input_x + col, row).cloned() {
                let style = cell.style.reverse();
                buffer.set_style(area.input_x + col, row, style);
            }
        } else {
            buffer.set(area.input_x + col, row, '▏', input_style);
        }
    }
}

fn draw_composer_input(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    area: &ComposerArea,
    regions: &mut HitMap,
) {
    let glyphs = spec.glyphs();
    let prompt_x = area.rect.x + area.inward;
    let prompt_glyph = if text(snapshot, "status") == "streaming" {
        const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        FRAMES[view.spinner_frame % FRAMES.len()].to_string()
    } else {
        glyphs.prompt.to_owned()
    };
    write(
        buffer,
        prompt_x,
        area.input_first_y,
        &prompt_glyph,
        2,
        fg(theme, "accent").bold(),
    );
    let layout = layout_composer_draft(&view.draft, view.cursor, area.input_w);
    let max_lines = area.input_rows.max(1);
    regions.push(
        "composer.input",
        Rect::new(area.input_x, area.input_first_y, area.input_w, max_lines),
    );
    let scroll_start = if layout.lines.len() <= max_lines {
        0
    } else {
        layout.cursor_row.saturating_sub(max_lines - 1)
    };
    let input_style = if view.draft.is_empty() {
        fg(theme, "muted")
    } else {
        fg(theme, "text")
    };
    if view.draft.is_empty() {
        write_ellipsis(
            buffer,
            area.input_x,
            area.input_first_y,
            "Message the agent…",
            area.input_w,
            input_style,
        );
        return;
    }
    for (index, line) in layout
        .lines
        .iter()
        .enumerate()
        .skip(scroll_start)
        .take(max_lines)
    {
        let row = area.input_first_y + (index - scroll_start);
        let start = layout.line_starts.get(index).copied().unwrap_or(0);
        let (display_line, chips) = composer_display_line(&view.draft, line, start);
        write(
            buffer,
            area.input_x,
            row,
            &display_line,
            area.input_w,
            input_style,
        );
        for (from, to) in chips {
            let style = solid(theme, "accent", "bg").bold();
            for offset in from..to {
                buffer.set_style(area.input_x + offset, row, style);
            }
        }
        apply_composer_selection(buffer, theme, view, area, row, line, start);
        if index == layout.cursor_row && view.caret_on {
            apply_composer_caret(buffer, area, row, line, layout.cursor_char, input_style);
        }
    }
}

fn draw_composer_send(
    buffer: &mut CellBuffer,
    theme: &Theme,
    view: &ViewState,
    area: &ComposerArea,
    regions: &mut HitMap,
) {
    if area.rect.w <= area.send_w + 6 {
        return;
    }
    let send_hovered = view.hovered.as_deref() == Some("composer.send");
    let send_style = if send_hovered {
        solid(theme, "focus", "bg").bold()
    } else {
        solid(theme, "accent", "bg").bold()
    };
    write(
        buffer,
        area.send_x,
        area.chips_y,
        "[ Send ]",
        area.send_w,
        send_style,
    );
    regions.push(
        "composer.send",
        Rect::new(area.send_x, area.chips_y, area.send_w, 1),
    );
}

fn draw_composer_chips(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    meta: &Meta,
    area: &ComposerArea,
    regions: &mut HitMap,
) {
    let mut x = area.rect.x + area.inward;
    let max_x = area.send_x.saturating_sub(1);
    let mut chips = Vec::new();
    if matches!(text(snapshot, "status"), "streaming" | "permission") {
        chips.push((
            "composer.delivery",
            format!(
                " {} ▾ ",
                if view.queue_next_round {
                    "next model round"
                } else {
                    "next turn"
                }
            ),
        ));
    }
    chips.extend([
        ("composer.model", format!(" {} ▾ ", meta.model)),
        ("composer.effort", format!(" effort {} ▾ ", meta.effort)),
        ("composer.agent", format!(" {} ▾ ", meta.agent)),
    ]);
    for (id, label) in chips {
        let chip_w = text_width(&label);
        if x + chip_w > max_x {
            break;
        }
        let chip_style = if view.pressed.as_deref() == Some(id) {
            solid(theme, "accent", "bg").bold().underline()
        } else if view.hovered.as_deref() == Some(id)
            || view.picker.as_deref() == Some(id.trim_start_matches("composer."))
        {
            solid(theme, "focus", "bg").bold()
        } else {
            solid(theme, "selection", "text")
        };
        write_strip(buffer, x, area.chips_y, &label, chip_w, chip_style);
        regions.push(id, Rect::new(x, area.chips_y, chip_w, 1));
        x += chip_w + 1;
    }
}

fn draw_composer_attachments(
    buffer: &mut CellBuffer,
    theme: &Theme,
    view: &ViewState,
    area: &ComposerArea,
) {
    if area.preview_rows == 0 {
        return;
    }
    let rect = area.rect;
    let attachments = draft_attachments(&view.draft);
    let names = attachments
        .iter()
        .map(|(_, name)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let preview_y = area.chips_y + 1;
    write_ellipsis(
        buffer,
        rect.x + area.inward,
        preview_y,
        &format!("image: {names}"),
        rect.w.saturating_sub(area.inward * 2),
        fg(theme, "muted"),
    );
    let cols = 8usize;
    let max_cols = rect.w.saturating_sub(area.inward * 2);
    let visible_attachments = max_cols / cols;
    let base_x = rect.x + area.inward;
    for (index, (id, name)) in attachments.iter().take(visible_attachments).enumerate() {
        view.graphics_slots.borrow_mut().push(GraphicsSlot {
            source: replen_ui::show_media::MediaSource::Attachment(id.clone()),
            label: name.clone(),
            x: base_x + index * cols,
            y: preview_y,
            cols,
            rows: area.preview_rows,
        });
    }
}

fn render_composer(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    rect: Rect,
    meta: &Meta,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    if rect.h < 4 || rect.w < 20 {
        return;
    }
    if render_composer_observer(buffer, snapshot, theme, view, rect) {
        return;
    }
    let area = composer_area(spec, rect, &view.draft);
    draw_composer_frame(buffer, theme, view, spec, &area);
    draw_composer_input(buffer, snapshot, theme, view, spec, &area, regions);
    draw_composer_send(buffer, theme, view, &area, regions);
    draw_composer_chips(buffer, snapshot, theme, view, meta, &area, regions);
    draw_composer_attachments(buffer, theme, view, &area);
    render_slash_menu(buffer, snapshot, theme, view, rect, regions);
}

fn render_slash_menu(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    composer: Rect,
    regions: &mut HitMap,
) {
    if view.modal.is_some()
        || view.picker.is_some()
        || view.theme_editor.is_some()
        || view.input.slash_dismissed
    {
        return;
    }
    let Some(query) = replen_ui::slash::menu_query(&view.draft) else {
        return;
    };
    let entries =
        replen_ui::slash::menu_entries(snapshot, replen_ui::slash::SlashSurface::Tui, query);
    if entries.is_empty() || composer.w < 24 || composer.y == 0 {
        return;
    }
    let visible = entries.len().min(8);
    let selected = view.slash_selected.min(entries.len().saturating_sub(1));
    let first = if selected >= visible {
        selected + 1 - visible
    } else {
        0
    };
    let height = visible + 2;
    let y = composer.y.saturating_sub(height);
    let width = composer
        .w
        .max(24)
        .min(buffer.width().saturating_sub(composer.x));
    let surface = solid(theme, "surface-raised", "text");
    let border = fg(theme, "border");
    let muted = fg(theme, "muted");
    let accent = fg(theme, "accent");
    for row in y..(y + height).min(composer.y) {
        fill(buffer, Rect::new(composer.x, row, width, 1), surface);
    }
    write(buffer, composer.x, y, " Commands ", width, accent.bold());
    write(
        buffer,
        composer.x,
        y + height.saturating_sub(1),
        " ↑↓ select  Tab complete  Enter run  Esc close ",
        width,
        muted,
    );
    for (offset, entry) in entries.iter().enumerate().skip(first).take(visible) {
        let row = y + 1 + (offset - first);
        if row + 1 >= y + height {
            break;
        }
        let is_selected = offset == selected;
        let style = if is_selected {
            solid(theme, "selection", "text").bold()
        } else {
            fg(theme, "text")
        };
        let mut line = format!(" {}  {}", entry.name, entry.description);
        if let Some(arguments) = &entry.arguments {
            line.push(' ');
            line.push_str(arguments);
        }
        let label = format!(" {line}");
        if is_selected {
            fill(
                buffer,
                Rect::new(composer.x, row, width, 1),
                solid(theme, "selection", "text"),
            );
        }
        write_ellipsis(buffer, composer.x, row, &label, width, style);
        regions.push(
            format!("slash:pick:{offset}"),
            Rect::new(composer.x, row, width, 1),
        );
    }
    let _ = border;
}

fn footer_primary_hint(
    buffer: &CellBuffer,
    snapshot: &Value,
    view: &ViewState,
    footer: &FooterContext<'_>,
) -> String {
    if let Some(error) = &view.error {
        return format!("! {error}");
    }
    if let Some(notice) = &view.notice {
        return notice.clone();
    }
    if let Some(selection) = view.selection {
        let count = selected_text(buffer, selection).chars().count();
        return format!("{count} selected · Ctrl+C or Ctrl+Shift+C copy · Esc clear");
    }
    if !draft_attachments(&view.draft).is_empty() {
        let attachments = draft_attachments(&view.draft);
        let names = attachments
            .iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let detail = attachments
            .first()
            .and_then(|(id, _)| view.attachment_metadata.get(id))
            .map_or_else(String::new, |meta| {
                format!(
                    " · {}",
                    replen_ui::projection::AttachmentProjection::from_json(meta).detail()
                )
            });
        return format!("Attachments: {} · {names}{detail}", attachments.len());
    }
    if let Some(term) = footer.search_term {
        return format!(
            "Search: {term}   {}/{}   n/N next/prev   Ctrl-F edit   Esc clear",
            if footer.match_count == 0 {
                0
            } else {
                footer.selected_match + 1
            },
            footer.match_count
        );
    }
    footer_default_hint(snapshot, view, footer)
}

fn footer_default_hint(snapshot: &Value, view: &ViewState, footer: &FooterContext<'_>) -> String {
    let spec = &view.style_spec;
    let w = footer.composer.w;
    let show_context = footer.show_context;
    let ctx_label = context_usage_label(snapshot);
    let status = text(snapshot, "status");
    let queued = snapshot
        .get("queue")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let paused = snapshot
        .get("queue_paused")
        .and_then(Value::as_str)
        .filter(|reason| !reason.is_empty());
    let queue_prefix = match (queued, paused) {
        (0, _) => String::new(),
        (count, Some(_)) => format!("{count} queued paused · "),
        (count, None) => format!("{count} queued · "),
    };
    let scroll_prefix = if footer.effective_scroll > 0 {
        format!("{queue_prefix}↑{}   ", footer.effective_scroll)
    } else {
        queue_prefix
    };
    let stream_suffix = if status == "streaming" {
        format!("   streaming {}s", view.stream_elapsed)
    } else {
        String::new()
    };
    let budget = budget_summary_in(snapshot, view.currency.as_deref());
    let ctx_suffix = if show_context {
        if budget.is_empty() {
            format!("   ctx {ctx_label}")
        } else {
            format!("   ctx {ctx_label} \u{00b7} {budget}")
        }
    } else if budget.is_empty() {
        String::new()
    } else {
        format!("   {budget}")
    };
    let paused = snapshot
        .get("paused")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let paused_suffix = if paused { "   PAUSED" } else { "" };
    if spec.name == "pulse" {
        let meta = snapshot_meta(snapshot);
        let agents = snapshot
            .get("subagents")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let mut line = format!(
            "{scroll_prefix}\u{03bb} replen  {}  ctx {ctx_label}",
            meta.model
        );
        if !budget.is_empty() {
            let _ = write!(line, "  \u{00b7} {budget}");
        }
        if agents > 0 {
            let _ = write!(line, "  \u{203a}  {agents} agents");
        }
        line.push_str(&stream_suffix);
        if status == "permission" && pending_operator_ask(snapshot).is_some() {
            line.push_str("  \u{203a}  Alt-P question  Alt-D decline");
        } else if status == "permission" {
            line.push_str("  \u{203a}  Enter send  Alt-A/D permission");
        } else if w >= 88 {
            line.push_str("  \u{203a}  F1 help  Ctrl-P commands  Shift-Tab agent");
        } else if w >= 64 {
            line.push_str("  \u{203a}  F1 help  Ctrl-P");
        }
        line.push_str(paused_suffix);
        line
    } else if !spec.footer_hints.is_on() {
        if show_context {
            format!("{scroll_prefix}ctx {ctx_label}{paused_suffix}{stream_suffix}")
        } else {
            format!("{scroll_prefix}{paused_suffix}{stream_suffix}")
        }
    } else if w < 66 {
        format!("{scroll_prefix}F1 help  Ctrl-P cmds  Enter send{ctx_suffix}{paused_suffix}")
    } else if status == "permission" && pending_operator_ask(snapshot).is_some() {
        format!(
            "{scroll_prefix}F1 help   Alt-P question   Alt-D decline{ctx_suffix}{paused_suffix}"
        )
    } else if status == "permission" {
        format!(
            "{scroll_prefix}F1 help   Ctrl-P actions   Enter send   Alt-A/D permission{ctx_suffix}{paused_suffix}"
        )
    } else {
        format!(
            "{scroll_prefix}F1 help   Ctrl-P commands   Shift-Tab agent   Ctrl-T effort{ctx_suffix}{paused_suffix}{stream_suffix}"
        )
    }
}

struct FooterContext<'a> {
    composer: Rect,
    search_term: Option<&'a str>,
    match_count: usize,
    selected_match: usize,
    effective_scroll: usize,
    show_context: bool,
}

fn render_dock_footer(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    footer: &FooterContext<'_>,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    let composer = footer.composer;
    let search_term = footer.search_term;
    let y = composer.bottom();
    if y >= buffer.height() || composer.w < 4 {
        return;
    }
    let x = composer.x;
    let w = composer.w;
    let bar = spec.footer == FooterStyle::Bar;
    if bar {
        fill(
            buffer,
            Rect::new(x, y, w, 1),
            widget_surface(
                theme,
                Transparency::from(view.display.transparent_background),
                "surface",
                "muted",
            ),
        );
    }
    let hint = footer_primary_hint(buffer, snapshot, view, footer);
    let style = if view.error.is_some() {
        if bar {
            solid(theme, "surface", "danger").bold()
        } else {
            fg(theme, "danger").bold()
        }
    } else if view.notice.is_some() {
        if bar {
            solid(theme, "surface", "accent").bold()
        } else {
            fg(theme, "accent").bold()
        }
    } else if search_term.is_some() {
        if bar {
            solid(theme, "surface", "accent")
        } else {
            fg(theme, "accent")
        }
    } else if bar {
        solid(theme, "surface", "muted")
    } else {
        fg(theme, "muted")
    };
    let jump_label = if view.conversation_detached() {
        let metrics = view.conversation_metrics.get();
        if metrics.total_lines > view.detached_baseline {
            " Jump to current · new "
        } else {
            " Jump to current "
        }
    } else {
        ""
    };
    let jump_w = if jump_label.is_empty() {
        0
    } else {
        (jump_label.chars().count() + 2).min(w.saturating_sub(2))
    };
    // The workspace footer owns the rightmost cells of this row; keep the
    // jump button immediately to its left so the later draw cannot erase it.
    let path_reserve = if jump_w > 0 {
        text_width(&workspace_path(snapshot))
            .min(w / 2)
            .saturating_add(2)
    } else {
        0
    };
    let hint_w = w.saturating_sub(2).saturating_sub(jump_w + path_reserve);
    write_ellipsis(buffer, x + 1, y, &hint, hint_w, style);
    if jump_w > 0 {
        let bx = x + w.saturating_sub(jump_w + path_reserve + 1);
        let button_style = if bar {
            solid(theme, "surface", "accent").bold()
        } else {
            fg(theme, "accent").bold()
        };
        write_ellipsis(
            buffer,
            bx,
            y,
            &format!("[{jump_label}]"),
            jump_w,
            button_style,
        );
        regions.push(
            "conversation.jump_current".to_owned(),
            Rect::new(bx, y, jump_w, 1),
        );
    }
}

/// Resolve the plugin region overlay over the default region document and
/// return the replacement/append entries with visible text for TUI drawing.
fn region_overlay_entries(snapshot: &Value, view: &ViewState) -> Vec<(String, String)> {
    let Some(overlay) = &view.region_overlay else {
        return Vec::new();
    };
    let Ok(merge) = replen_ui::regions::merge_overlay(overlay) else {
        return Vec::new();
    };
    let Ok(resolved) =
        replen_ui::regions::resolve_merged_for_surface(&merge, snapshot, UiSurface::Tui)
    else {
        return Vec::new();
    };
    let mut map = std::collections::BTreeMap::new();
    collect_region_text(&resolved.root, &mut map);
    // The host already draws its default region document.  A plugin may send
    // that document back as metadata, so only draw entries whose resolved text
    // actually differs from the host default (or adds a new region).
    let mut default_map = std::collections::BTreeMap::new();
    if let Ok(default_document) = replen_ui::regions::default_document()
        && let Ok(default_merge) = replen_ui::regions::merge_overlay(&default_document)
        && let Ok(default_resolved) =
            replen_ui::regions::resolve_merged_for_surface(&default_merge, snapshot, UiSurface::Tui)
    {
        collect_region_text(&default_resolved.root, &mut default_map);
    }
    let mut entries = Vec::new();
    for id in merge.replaced.iter().chain(merge.appended.iter()) {
        if let Some(text) = map.get(id).filter(|text| !text.is_empty())
            && default_map.get(id) != Some(text)
            && !entries
                .iter()
                .any(|(seen, _): &(String, String)| seen == id)
        {
            entries.push((id.clone(), text.clone()));
        }
    }
    entries
}

fn collect_region_text(node: &ResolvedNode, map: &mut std::collections::BTreeMap<String, String>) {
    match node {
        ResolvedNode::Fallback { id, text, .. } => {
            map.insert(id.clone(), text.clone());
        }
        ResolvedNode::Rendered {
            id,
            text,
            title,
            children,
            hints,
            ..
        } => {
            let value = hints
                .get("tui.label")
                .cloned()
                .or_else(|| text.clone())
                .or_else(|| title.clone())
                .unwrap_or_default();
            map.insert(id.clone(), value);
            for child in children {
                collect_region_text(child, map);
            }
        }
    }
}

fn region_anchor(
    id: &str,
    width: usize,
    height: usize,
    header_y: usize,
    index: usize,
) -> (usize, usize) {
    let max_x = width.saturating_sub(1);
    let max_y = height.saturating_sub(1);
    let (x, y) = match id {
        replen_ui::regions::HEADER => (2, 0),
        replen_ui::regions::SESSION_TABS => (2, header_y),
        replen_ui::regions::SESSION_TAB_HOVER => (2, height.saturating_sub(4)),
        replen_ui::regions::SIDEBAR => (2, header_y.saturating_add(1)),
        replen_ui::regions::SIDEBAR_PANEL => (2, header_y.saturating_add(2)),
        replen_ui::regions::TRANSCRIPT => (width / 3, height / 3),
        replen_ui::regions::VIEW_TABS => (width / 2, header_y),
        replen_ui::regions::COMPOSER => (width / 3, height.saturating_sub(5)),
        replen_ui::regions::FOOTER => (2, height.saturating_sub(1)),
        replen_ui::regions::MODAL => (width / 4, height / 3),
        replen_ui::regions::PICKER => (width / 4, height / 3 + 1),
        replen_ui::regions::PALETTE => (width / 4, height / 3 + 2),
        replen_ui::regions::TOASTS => (width.saturating_sub(24), height.saturating_sub(2)),
        _ => (width / 2, 2usize.saturating_add(index)),
    };
    (x.min(max_x), y.min(max_y))
}

fn draw_region_overlays(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
) {
    let entries = region_overlay_entries(snapshot, view);
    if entries.is_empty() {
        return;
    }
    let width = buffer.width();
    let height = buffer.height();
    let header_y = view
        .style_spec
        .header_height()
        .min(height.saturating_sub(1));
    let style = fg(theme, "accent").bold();
    for (index, (id, text)) in entries.iter().enumerate() {
        let (x, y) = region_anchor(id, width, height, header_y, index);
        if x >= width || y >= height {
            continue;
        }
        write_ellipsis(buffer, x, y, text, width.saturating_sub(x), style);
    }
}

fn render_snapshot_header(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    layout: &Layout,
    width: usize,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    let show_workspace_in_header = ShowWorkspace::from(!layout.sidebar);
    let session_tabs_y = if spec.navigation == Navigation::LeftRail
        && !(spec.sidebar.is_on()
            && spec.sidebar_style == SidebarStyle::Rail
            && view.display.sidebar_visible
            && width >= spec.sidebar_min_width)
    {
        3
    } else {
        spec.header_height()
    };
    if spec.name == "pulse" {
        render_pulse_header(buffer, env, width, regions, show_workspace_in_header);
    } else if spec.navigation == Navigation::LeftRail && !layout.rail {
        let mut fallback = (*spec).clone();
        fallback.header = HeaderStyle::Bar;
        fallback.tabs = TabStyle::Inline;
        let fallback_env = RenderEnv {
            snapshot,
            theme,
            view,
            spec: &fallback,
        };
        render_ayu_header(
            buffer,
            &fallback_env,
            width,
            regions,
            show_workspace_in_header,
        );
    } else {
        match spec.header {
            HeaderStyle::Editorial => {
                render_paper_header(buffer, env, width, regions);
            }
            HeaderStyle::Instrument => {
                render_phosphor_header(buffer, env, width, regions);
            }
            HeaderStyle::Fields => {
                render_orchid_header(buffer, env, width, regions, show_workspace_in_header);
            }
            HeaderStyle::Bar => {
                render_ayu_header(buffer, env, width, regions, show_workspace_in_header);
            }
        }
    }
    render_workspace_session_tabs(buffer, env, session_tabs_y, width, regions);
}

fn render_snapshot_sidebars(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    layout: &Layout,
    height: usize,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        ..
    } = env;
    if layout.rail {
        render_orchid_rail(
            buffer,
            env,
            layout.rail_w,
            layout.content_y,
            height,
            ShowContext::from(!layout.inspector),
            regions,
        );
    } else if layout.sidebar {
        render_sidebar(
            buffer,
            env,
            layout.sidebar_w,
            layout.content_y,
            height,
            regions,
        );
    }
    if layout.inspector {
        render_inspector(buffer, snapshot, theme, view, layout, height);
    }
}

fn render_no_open_sessions(buffer: &mut CellBuffer, theme: &Theme, layout: &Layout, height: usize) {
    let area = Rect::new(
        layout.col_x,
        layout.content_y,
        layout.col_w,
        height.saturating_sub(layout.content_y + 1),
    );
    let title = "No open session tab";
    let hint = "Ctrl-P → Sessions: manage sessions to open a session tab";
    let center_y = area.y + area.h.saturating_sub(2) / 2;
    let title_w = text_width(title);
    let hint_w = text_width(hint);
    write(
        buffer,
        area.x + area.w.saturating_sub(title_w) / 2,
        center_y,
        title,
        area.w,
        fg(theme, "text").bold(),
    );
    write_ellipsis(
        buffer,
        area.x + area.w.saturating_sub(hint_w.min(area.w)) / 2,
        center_y + 1,
        hint,
        area.w,
        fg(theme, "muted"),
    );
}

fn render_conversation_area(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    style: &str,
    layout: &Layout,
    height: usize,
    show_footer_context: ShowContext,
    regions: &mut HitMap,
) {
    let RenderEnv { view, spec, .. } = env;
    let composer_h = composer_height_for(
        &view.draft,
        view.cursor,
        spec,
        layout.col_w,
        height,
        layout.content_y,
    );
    let composer_top = height.saturating_sub(1 + composer_h);
    let content_h = composer_top.saturating_sub(layout.content_y);
    let area = Rect::new(layout.col_x, layout.content_y, layout.col_w, content_h);
    let composer = Rect::new(
        layout.col_x,
        composer_top,
        layout.col_w,
        composer_h.min(height.saturating_sub(composer_top)),
    );
    render_conversation(
        buffer,
        env,
        style,
        area,
        composer,
        show_footer_context,
        regions,
    );
}

fn render_tab_content(
    buffer: &mut CellBuffer,
    env: &RenderEnv<'_>,
    layout: &Layout,
    height: usize,
    show_footer_context: ShowContext,
    regions: &mut HitMap,
) {
    let RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    } = env;
    let content_h = height.saturating_sub(layout.content_y).saturating_sub(1);
    let area = Rect::new(layout.col_x, layout.content_y, layout.col_w, content_h);
    view.selection_clip
        .set(Some(SelectionClip::new(area.x, area.y, area.w, area.h)));
    render_tab_view(buffer, snapshot, theme, view, area, regions);
    let base_hint = if view.plugin_tab.is_some() {
        "\u{2191}\u{2193} select/scroll   PgUp/PgDn scroll   Esc conversation   Ctrl-Tab next"
    } else {
        tab_footer_hint(view.tab)
    };
    let hint = if show_footer_context.is_shown() {
        format!("{base_hint}   ctx {}", context_usage_label(snapshot))
    } else {
        base_hint.to_owned()
    };
    let footer = if spec.footer_hints.is_on() {
        hint
    } else {
        String::new()
    };
    if footer.is_empty() {
        return;
    }
    let y = height.saturating_sub(1);
    let bar = spec.footer == FooterStyle::Bar;
    if bar {
        fill(
            buffer,
            Rect::new(layout.col_x, y, layout.col_w, 1),
            solid(theme, "surface", "muted"),
        );
    }
    let style = if bar {
        solid(theme, "surface", "muted")
    } else {
        fg(theme, "muted")
    };
    write_ellipsis(
        buffer,
        layout.col_x + 1,
        y,
        &footer,
        layout.col_w.saturating_sub(2),
        style,
    );
}

fn render_snapshot_base(
    snapshot: &Value,
    width: usize,
    height: usize,
    style: &str,
    theme: &Theme,
    view: &ViewState,
    regions: &mut HitMap,
) -> CellBuffer {
    let mut buffer = CellBuffer::new(width, height);
    if width < 60 || height < 16 {
        let line_one = "terminal too small";
        let line_two = format!("{width}x{height} (min 60x16)");
        let x1 = width.saturating_sub(line_one.len()) / 2;
        let x2 = width.saturating_sub(line_two.chars().count()) / 2;
        let y = height / 2;
        buffer.write_text(x1, y, line_one, width, Style::default().bold());
        buffer.write_text(x2, y + 1, &line_two, width, Style::default());
        return buffer;
    }
    let background = if view.display.transparent_background {
        Style::default().fg(crate::paint::colour(theme, "text"))
    } else {
        Style::default()
            .fg(crate::paint::colour(theme, "bg"))
            .bg(crate::paint::colour(theme, "bg"))
    };
    fill(&mut buffer, Rect::new(0, 0, width, height), background);
    let spec = &view.style_spec;
    let layout = compute_layout(spec, view, width);
    let show_footer_context =
        ShowContext::from(!layout.sidebar && !layout.rail && !layout.inspector);
    let env = RenderEnv {
        snapshot,
        theme,
        view,
        spec,
    };
    render_snapshot_header(&mut buffer, &env, &layout, width, regions);
    render_snapshot_sidebars(&mut buffer, &env, &layout, height, regions);
    let open_tabs_empty = snapshot
        .get("open_sessions")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty);
    if open_tabs_empty {
        render_no_open_sessions(&mut buffer, theme, &layout, height);
    } else if view.is_conversation() {
        render_conversation_area(
            &mut buffer,
            &env,
            style,
            &layout,
            height,
            show_footer_context,
            regions,
        );
    } else {
        render_tab_content(
            &mut buffer,
            &env,
            &layout,
            height,
            show_footer_context,
            regions,
        );
    }
    draw_workspace_footer(&mut buffer, snapshot, theme, spec, view, regions);
    buffer
}

/// Render the base frame plus one modal overlay: `help`, `palette`,
/// `artifact` or `permission`. Unknown names render the base frame unchanged.
#[must_use]
pub fn render_snapshot_with_modal(
    snapshot: &Value,
    width: usize,
    height: usize,
    style: &str,
    modal: Option<&str>,
) -> CellBuffer {
    let theme = style_theme(style);
    render_snapshot_themed(snapshot, width, height, style, theme, modal)
}

fn wrap_name_list(prefix: &str, names: &[&str], max_width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = format!("{prefix}: ");
    let indent = " ".repeat(prefix.len() + 2);
    for (index, name) in names.iter().enumerate() {
        let suffix = if index + 1 == names.len() { "" } else { "," };
        let piece = format!("{name}{suffix}");
        let separator = if current.ends_with(": ") || current == indent {
            ""
        } else {
            " "
        };
        if current.chars().count() + separator.len() + piece.chars().count() > max_width {
            lines.push(current.trim_end().to_owned());
            current = format!("{indent}{piece}");
        } else {
            current.push_str(separator);
            current.push_str(&piece);
        }
    }
    if !current.trim().is_empty() {
        lines.push(current);
    }
    lines
}

struct OverlaySpec<'a> {
    title: &'a str,
    lines: &'a [(String, Style)],
    footer_hint: &'a str,
    region_prefix: &'a str,
}

fn draw_overlay_lines(
    buffer: &mut CellBuffer,
    theme: &Theme,
    width: usize,
    height: usize,
    spec: &OverlaySpec<'_>,
    regions: &mut HitMap,
) {
    let accent = style_for_theme(theme, "accent");
    let muted = style_for_theme(theme, "muted");
    let box_width = width.min(76).saturating_sub(4).max(34);
    let box_height = (spec.lines.len() + 4).min(height.saturating_sub(2));
    let x = width.saturating_sub(box_width) / 2;
    let y = height.saturating_sub(box_height) / 2;
    for row in y..(y + box_height).min(height) {
        for col in x..(x + box_width).min(width) {
            buffer.set(col, row, ' ', solid(theme, "surface-raised", "text"));
        }
    }
    let top = format!(
        "┌ {} {}┐",
        spec.title,
        "─".repeat(box_width.saturating_sub(spec.title.chars().count() + 4))
    );
    buffer.write_text(x, y, &top, box_width, accent);
    let visible = box_height.saturating_sub(3);
    for (index, (line, style)) in spec.lines.iter().take(visible).enumerate() {
        let row = y + 1 + index;
        buffer.write_text(x + 2, row, line, box_width.saturating_sub(4), *style);
        if spec.region_prefix != "theme-editor" {
            regions.push(
                format!("{}:{index}", spec.region_prefix),
                Rect::new(x + 1, row, box_width.saturating_sub(2), 1),
            );
        }
    }
    let bottom_y = (y + box_height)
        .saturating_sub(1)
        .min(height.saturating_sub(1));
    let hint = format!(
        "└ {} {}┘",
        spec.footer_hint,
        "─".repeat(box_width.saturating_sub(spec.footer_hint.chars().count() + 4))
    );
    buffer.write_text(x, bottom_y, &hint, box_width, muted);
}

fn draw_picker_overlay(
    buffer: &mut CellBuffer,
    theme: &Theme,
    width: usize,
    height: usize,
    view: &ViewState,
    regions: &mut HitMap,
) {
    let accent = style_for_theme(theme, "accent");
    let text = style_for_theme(theme, "text");
    let muted = style_for_theme(theme, "muted");
    let selected_style = solid(theme, "selection", "text").bold();
    let mut lines: Vec<(String, Style)> = Vec::new();
    if !view.picker_query.is_empty() {
        lines.push((format!("› {}▏", view.picker_query), accent));
    }
    if view.picker_items.is_empty() {
        lines.push((String::from("No matching options"), muted));
    } else {
        let selected = view
            .picker_selected
            .min(view.picker_items.len().saturating_sub(1));
        let window = height.saturating_sub(8).max(3);
        let start = selected.saturating_sub(window / 2);
        let end = (start + window).min(view.picker_items.len());
        let start = end.saturating_sub(window);
        for (offset, item) in view.picker_items[start..end].iter().enumerate() {
            let index = start + offset;
            let is_group = view
                .picker_ids
                .get(index)
                .is_some_and(|id| id == "__group__");
            if is_group {
                lines.push((item.clone(), accent.bold()));
                continue;
            }
            let marker = if index == selected { "▸ " } else { "  " };
            let style = if index == selected {
                selected_style
            } else {
                text
            };
            lines.push((format!("{marker}{item}"), style));
        }
    }
    if !view.picker_hint.is_empty() {
        lines.push((view.picker_hint.clone(), muted));
    }
    draw_overlay_lines(
        buffer,
        theme,
        width,
        height,
        &OverlaySpec {
            title: &view.picker_title,
            lines: &lines,
            footer_hint: "Esc close  Enter select  ↑/↓ move",
            region_prefix: "picker",
        },
        regions,
    );
}

fn draw_theme_editor(
    buffer: &mut CellBuffer,
    theme: &Theme,
    width: usize,
    height: usize,
    editor: &ThemeEditorState,
    regions: &mut HitMap,
) {
    let accent = style_for_theme(theme, "accent");
    let text = style_for_theme(theme, "text");
    let muted = style_for_theme(theme, "muted");
    let selected_style = solid(theme, "selection", "text").bold();
    let roles = ThemeEditorState::roles();
    let selected = editor.role_index.min(roles.len().saturating_sub(1));
    let mut lines: Vec<(String, Style)> = Vec::new();
    lines.push((
        format!(
            "editing copy of {}  (s save user theme, Esc cancel)",
            editor.original
        ),
        muted,
    ));
    let window = height.saturating_sub(10).max(4);
    let start = selected.saturating_sub(window / 2);
    let end = (start + window).min(roles.len());
    let start = end.saturating_sub(window);
    for (offset, role) in roles[start..end].iter().enumerate() {
        let index = start + offset;
        let value = if index == selected {
            if editor.editing {
                format!("› {role:<22} {}▏", editor.input)
            } else {
                format!("› {role:<22} {}", editor.current_value())
            }
        } else {
            let saved = ThemeEditorState {
                theme: editor.theme.clone(),
                original: editor.original.clone(),
                role_index: index,
                editing: false,
                input: String::new(),
                message: String::new(),
            };
            format!("  {role:<22} {}", saved.current_value())
        };
        let style = if index == selected {
            selected_style
        } else {
            text
        };
        lines.push((value, style));
    }
    if !editor.message.is_empty() {
        lines.push((editor.message.clone(), accent));
    }
    for (index, (line, style)) in lines.iter().enumerate() {
        let _ = index;
        let _ = (line, style, accent);
    }
    draw_overlay_lines(
        buffer,
        theme,
        width,
        height,
        &OverlaySpec {
            title: &format!("Theme editor · {}", editor.theme.name),
            lines: &lines,
            footer_hint: "↑/↓ role  Enter edit  b i u d r attrs  s save  Esc cancel",
            region_prefix: "theme-editor",
        },
        regions,
    );
}

fn civil_date(day: u64) -> (i64, u64, u64) {
    let day = i64::try_from(day).unwrap_or(i64::MAX);
    let z = day + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = u64::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::try_from(yoe).unwrap_or(i64::MAX) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

fn session_day_label(updated_ms: u64, now_ms: u64) -> String {
    const DAY: u64 = 86_400_000;
    if updated_ms == 0 {
        return String::from("Undated");
    }
    let today = now_ms / DAY;
    let day = updated_ms / DAY;
    let (y, m, d) = civil_date(day);
    let date = format!("{y:04}-{m:02}-{d:02}");
    if day >= today {
        format!("Today - {date}")
    } else if day + 1 == today {
        format!("Yesterday - {date}")
    } else {
        date
    }
}

fn draw_workspace_footer(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    spec: &StyleSpec,
    view: &ViewState,
    regions: &mut HitMap,
) {
    let height = buffer.height();
    let width = buffer.width();
    if height == 0 || width == 0 {
        return;
    }
    if view.error.is_some() {
        // An error banner needs the whole bottom row.
        return;
    }
    let y = height - 1;
    let bar = spec.footer == FooterStyle::Bar;
    let raw_path = workspace_path(snapshot);
    let display_path = match std::env::var("HOME")
        .ok()
        .and_then(|home| raw_path.strip_prefix(&home).map(|rest| format!("~{rest}")))
    {
        Some(home_relative) if width_of_text(&home_relative) < width_of_text(&raw_path) => {
            home_relative
        }
        _ => raw_path,
    };
    let path = display_path;
    let path_budget = if spec.name == "pulse" && width < 100 {
        width / 3
    } else {
        width.saturating_sub(2).min(60)
    };
    let label = clip_ellipsis(&path, path_budget);
    let label_w = text_width(&label);
    let x = width.saturating_sub(label_w + 1);
    fill(
        buffer,
        Rect::new(
            x.saturating_sub(1),
            y,
            width.saturating_sub(x.saturating_sub(1)),
            1,
        ),
        if bar {
            solid(theme, "surface", "muted")
        } else {
            widget_surface(
                theme,
                Transparency::from(view.display.transparent_background),
                "bg",
                "text",
            )
        },
    );
    write(buffer, x, y, &label, label_w, fg(theme, "link").underline());
    regions.push(String::from("workspace.path"), Rect::new(x, y, label_w, 1));
}

fn draw_kernel_popup(
    buffer: &mut CellBuffer,
    width: usize,
    height: usize,
    theme: &Theme,
    title: &str,
    message: &str,
    regions: &mut HitMap,
) {
    let accent = style_for_theme(theme, "danger");
    let border = style_for_theme(theme, "border");
    let text_style = style_for_theme(theme, "text");
    let muted = style_for_theme(theme, "muted");
    let box_width = width.min(76).saturating_sub(4).max(36);
    let inner = box_width.saturating_sub(4).max(16);
    let mut lines: Vec<String> = Vec::new();
    for raw in message.lines() {
        if raw.trim().is_empty() {
            lines.push(String::new());
            continue;
        }
        lines.extend(wrap(raw, inner));
    }
    if lines.is_empty() {
        lines.push(String::from("the session kernel reported an error"));
    }
    let max_lines = height.saturating_sub(8).max(3);
    let box_height = (lines.len().min(max_lines) + 4)
        .min(height.saturating_sub(2))
        .max(6);
    let x = width.saturating_sub(box_width) / 2;
    let y = height.saturating_sub(box_height) / 2;
    regions.push(
        String::from("modal:kernel_error"),
        Rect::new(x, y, box_width, box_height),
    );
    for row in y..(y + box_height).min(height) {
        for col in x..(x + box_width).min(width) {
            buffer.set(col, row, ' ', solid(theme, "surface-raised", "text"));
        }
    }
    let head = format!(
        "┌ {} {}┐",
        title,
        "─".repeat(box_width.saturating_sub(title.chars().count() + 4))
    );
    buffer.write_text(x, y, &head, box_width, accent.bold());
    for (index, line) in lines.iter().take(box_height.saturating_sub(4)).enumerate() {
        buffer.write_text(x + 2, y + 1 + index, line, inner, text_style);
    }
    buffer.write_text(x, y + box_height - 1, "└", 1, border);
    buffer.write_text(x + box_width - 1, y + box_height - 1, "┘", 1, border);
    buffer.write_text(
        x + 2,
        y + box_height - 1,
        "Esc dismiss · kernel restarts automatically",
        box_width.saturating_sub(4),
        muted,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuestionLineKind {
    StatusPending,
    StatusAnswered,
    StatusDeclined,
    StatusMuted,
    Body,
    Option,
    OptionSelected,
    OptionMuted,
    Muted,
    Input,
    Answer,
}

#[derive(Clone)]
pub(crate) struct QuestionLine {
    pub text: String,
    pub kind: QuestionLineKind,
    pub option: Option<usize>,
}

pub(crate) struct QuestionModalLayout {
    pub title: &'static str,
    pub pending: bool,
    pub selected: usize,
    pub lines: Vec<QuestionLine>,
    pub option_ranges: Vec<(usize, usize)>,
    pub footer_hint: String,
}

pub(crate) struct QuestionModalView {
    pub layout: QuestionModalLayout,
    pub box_width: usize,
    pub box_height: usize,
    pub content_rows: usize,
    pub max_start: usize,
}

impl QuestionModalView {
    pub(crate) fn selected_range(&self) -> Option<(usize, usize)> {
        self.layout.option_ranges.get(self.layout.selected).copied()
    }
}

fn question_box_width(width: usize) -> usize {
    width.saturating_sub(4).clamp(34, 104).min(width)
}

fn question_state_label(state: &str) -> (&'static str, QuestionLineKind) {
    match state {
        "answered" => ("answered", QuestionLineKind::StatusAnswered),
        "declined" => ("declined", QuestionLineKind::StatusDeclined),
        "cancelled" => ("cancelled", QuestionLineKind::StatusMuted),
        "expired" => ("expired", QuestionLineKind::StatusMuted),
        _ => ("pending", QuestionLineKind::StatusPending),
    }
}

fn push_question_options(
    lines: &mut Vec<QuestionLine>,
    option_ranges: &mut Vec<(usize, usize)>,
    options: &[String],
    pending: QuestionPending,
    selected: usize,
    content_width: usize,
) {
    lines.push(QuestionLine {
        text: String::new(),
        kind: QuestionLineKind::Body,
        option: None,
    });
    for (index, option) in options.iter().enumerate() {
        let start = lines.len();
        let prefix_width = 5usize;
        let option_width = content_width.saturating_sub(prefix_width).max(4);
        let parts = wrap(option, option_width);
        let marker = if pending.is_pending() && index == selected {
            "\u{25b8} "
        } else {
            "  "
        };
        let kind = if !pending.is_pending() {
            QuestionLineKind::OptionMuted
        } else if index == selected {
            QuestionLineKind::OptionSelected
        } else {
            QuestionLineKind::Option
        };
        for (part_index, part) in parts.iter().enumerate() {
            let line = if part_index == 0 {
                format!("{marker}{}. {part}", index + 1)
            } else {
                format!("     {part}")
            };
            lines.push(QuestionLine {
                text: line,
                kind,
                option: Some(index),
            });
        }
        option_ranges.push((start, lines.len()));
    }
}

fn question_modal_layout(
    block: &Value,
    view: &ViewState,
    content_width: usize,
) -> QuestionModalLayout {
    let state = text(block, "state");
    let (state_label, status_kind) = question_state_label(state);
    let pending = state_label == "pending";
    let options: Vec<String> = block
        .get("options")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
    let selected = if pending && !options.is_empty() {
        view.ask_selected.min(options.len() - 1)
    } else {
        0
    };
    let mut lines = Vec::new();
    lines.push(QuestionLine {
        text: format!("\u{25cf} {state_label}"),
        kind: status_kind,
        option: None,
    });
    for part in wrap(text(block, "ask"), content_width) {
        lines.push(QuestionLine {
            text: part,
            kind: QuestionLineKind::Body,
            option: None,
        });
    }
    let mut option_ranges = Vec::new();
    if !options.is_empty() {
        push_question_options(
            &mut lines,
            &mut option_ranges,
            &options,
            QuestionPending::from(pending),
            selected,
            content_width,
        );
    }
    let answer = text(block, "answer");
    if pending && options.is_empty() {
        lines.push(QuestionLine {
            text: String::new(),
            kind: QuestionLineKind::Body,
            option: None,
        });
        lines.push(QuestionLine {
            text: String::from("Your answer"),
            kind: QuestionLineKind::Muted,
            option: None,
        });
        let input = format!("\u{203a} {}\u{258f}", view.ask_answer);
        for part in wrap(&input, content_width) {
            lines.push(QuestionLine {
                text: part,
                kind: QuestionLineKind::Input,
                option: None,
            });
        }
    }
    if !pending && !answer.is_empty() {
        lines.push(QuestionLine {
            text: String::new(),
            kind: QuestionLineKind::Body,
            option: None,
        });
        for part in wrap(&format!("answer: {answer}"), content_width) {
            lines.push(QuestionLine {
                text: part,
                kind: QuestionLineKind::Answer,
                option: None,
            });
        }
    }
    let footer_hint = if pending {
        if options.is_empty() {
            String::from("Esc hide   Enter send   Alt-D decline")
        } else {
            String::from("Esc hide   Up/Down choose   Enter send   Alt-D decline")
        }
    } else {
        String::from("Esc close")
    };
    QuestionModalLayout {
        title: "Question",
        pending,
        selected,
        lines,
        option_ranges,
        footer_hint,
    }
}

pub(crate) fn question_modal_view(
    snapshot: &Value,
    view: &ViewState,
    width: usize,
    height: usize,
) -> Option<QuestionModalView> {
    let block = selected_question_block(snapshot)?;
    let box_width = question_box_width(width);
    let content_width = box_width.saturating_sub(4).max(8);
    let layout = question_modal_layout(block, view, content_width);
    let desired = layout.lines.len().saturating_add(3);
    let box_height = desired.min(height.saturating_sub(2));
    let content_rows = box_height.saturating_sub(2);
    let max_start = layout.lines.len().saturating_sub(content_rows);
    Some(QuestionModalView {
        layout,
        box_width,
        box_height,
        content_rows,
        max_start,
    })
}

#[derive(Clone, Copy)]
struct QuestionLineArea {
    x: usize,
    row: usize,
    box_width: usize,
    width: usize,
}

fn draw_question_line(
    buffer: &mut CellBuffer,
    line: &QuestionLine,
    area: QuestionLineArea,
    pending: QuestionPending,
    theme: &Theme,
    regions: &mut HitMap,
) {
    let accent = style_for_theme(theme, "accent");
    let muted = style_for_theme(theme, "muted");
    let text_style = style_for_theme(theme, "text");
    let success = style_for_theme(theme, "success");
    let warning = style_for_theme(theme, "warning");
    let danger = style_for_theme(theme, "danger");
    let selected_style = solid(theme, "selection", "text").bold();
    let style = match line.kind {
        QuestionLineKind::StatusPending => warning.bold(),
        QuestionLineKind::StatusAnswered => success.bold(),
        QuestionLineKind::StatusDeclined => danger.bold(),
        QuestionLineKind::StatusMuted
        | QuestionLineKind::OptionMuted
        | QuestionLineKind::Muted
        | QuestionLineKind::Answer => muted,
        QuestionLineKind::Body => text_style,
        QuestionLineKind::Option => accent,
        QuestionLineKind::OptionSelected => selected_style,
        QuestionLineKind::Input => accent.bold(),
    };
    if line.kind == QuestionLineKind::OptionSelected {
        for col in (area.x + 2)..(area.x + area.box_width.saturating_sub(2)).min(area.width) {
            buffer.set(col, area.row, ' ', selected_style);
        }
    }
    buffer.write_text(
        area.x + 2,
        area.row,
        &line.text,
        area.box_width.saturating_sub(4),
        style,
    );
    if pending.is_pending()
        && let Some(index) = line.option
    {
        regions.push(
            format!("question:option:{index}"),
            Rect::new(area.x + 2, area.row, area.box_width.saturating_sub(4), 1),
        );
    }
}

fn draw_question_modal(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    width: usize,
    height: usize,
    theme: &Theme,
    view: &ViewState,
    regions: &mut HitMap,
) {
    let Some(view_data) = question_modal_view(snapshot, view, width, height) else {
        return;
    };
    if view_data.box_width == 0 || view_data.box_height < 3 {
        return;
    }
    let layout = &view_data.layout;
    let box_width = view_data.box_width;
    let box_height = view_data.box_height;
    let content_rows = view_data.content_rows;
    let total = layout.lines.len();
    let start = view.ask_scroll.min(view_data.max_start);
    let x = width.saturating_sub(box_width) / 2;
    let y = height.saturating_sub(box_height) / 2;
    let accent = style_for_theme(theme, "accent");
    let muted = style_for_theme(theme, "muted");
    let base = solid(theme, "surface-raised", "text");
    regions.push(
        String::from("modal:permission"),
        Rect::new(
            x,
            y,
            box_width.min(width.saturating_sub(x)),
            box_height.min(height.saturating_sub(y)),
        ),
    );
    for row in y..(y + box_height).min(height) {
        for col in x..(x + box_width).min(width) {
            buffer.set(col, row, ' ', base);
        }
    }
    let title = layout.title;
    let counter = if view_data.max_start > 0 && content_rows > 0 {
        format!(
            "[{}-{}/{}]",
            start + 1,
            (start + content_rows).min(total),
            total
        )
    } else {
        String::new()
    };
    let left = format!("\u{250c} {title} ");
    let right = if counter.is_empty() {
        String::from("\u{2510}")
    } else {
        format!("{counter} \u{2510}")
    };
    let fill = box_width.saturating_sub(left.chars().count() + right.chars().count());
    let top = format!("{left}{}{right}", "\u{2500}".repeat(fill));
    buffer.write_text(x, y, &top, box_width, accent);
    for (offset, line) in layout
        .lines
        .iter()
        .skip(start)
        .take(content_rows)
        .enumerate()
    {
        let area = QuestionLineArea {
            x,
            row: y + 1 + offset,
            box_width,
            width,
        };
        draw_question_line(
            buffer,
            line,
            area,
            QuestionPending::from(layout.pending),
            theme,
            regions,
        );
    }
    let hint = layout.footer_hint.as_str();
    let bottom_y = (y + box_height)
        .saturating_sub(1)
        .min(height.saturating_sub(1));
    let bottom = format!(
        "\u{2514} {} {}",
        hint,
        "\u{2500}".repeat(box_width.saturating_sub(hint.chars().count() + 4))
    );
    buffer.write_text(x, bottom_y, &format!("{bottom}\u{2518}"), box_width, muted);
}

fn modal_help() -> ModalContent {
    (
        "Keyboard shortcuts",
        vec![
            String::from("Enter    send prompt"),
            String::from("Alt-Enter insert newline"),
            String::from("Ctrl+P   command palette"),
            String::from("Ctrl+F   search transcript"),
            String::from("Alt-O    toggle all REPL cells"),
            String::from("Ctrl+O   artifact viewer"),
            String::from("F1       help"),
            String::from("Ctrl+B   toggle sidebar"),
            String::from("Ctrl+T   choose effort level"),
            String::from("Shift-Tab cycle agent (Plan/Build)"),
            String::from("F2       cycle recent models"),
            String::from("Alt-M    model picker"),
            String::from("Alt-T    theme picker / editor"),
            String::from("Alt-S    cycle skin layout"),
            String::from("Ctrl+N   new session"),
            String::from("Alt-J/K  next / previous session"),
            String::from("Alt-P    questions / permissions"),
            String::from("Alt-A/D  approve / deny permission"),
            String::from("Ctrl-R / Alt-R rename hovered tab"),
            String::from("Alt-X    delete session"),
            String::from("Alt-C    plugin controls"),
            String::from("Esc      close overlay / cancel run / clear"),
            String::from("Ctrl+C   quit"),
        ],
        "Esc close",
    )
}

const fn palette_section_header(section: PaletteSection) -> &'static str {
    match section {
        PaletteSection::Sessions => "SESSIONS",
        PaletteSection::Conversation => "CONVERSATION",
        PaletteSection::Appearance => "APPEARANCE",
        PaletteSection::WorkspaceTools => "WORKSPACE & TOOLS",
        PaletteSection::Attachments => "ATTACHMENTS",
        PaletteSection::System => "SYSTEM",
    }
}

fn is_palette_section_header(line: &str) -> bool {
    let trimmed = line.trim();
    PaletteSection::ALL
        .iter()
        .any(|section| palette_section_header(*section) == trimmed)
}

fn palette_static_binding<'a>(id: &str, keymap: &'a Keymap) -> Option<&'a KeyBinding> {
    match id {
        "new_session" => Some(&keymap.new_session),
        "toggle_sidebar" => Some(&keymap.toggle_sidebar),
        "next_session" => Some(&keymap.next_session),
        "prev_session" => Some(&keymap.prev_session),
        "style_cycle" => Some(&keymap.style_cycle),
        "theme_menu" | "theme_picker" => Some(&keymap.theme_picker),
        "effort_picker" => Some(&keymap.effort_picker),
        "model_picker" => Some(&keymap.model_picker),
        "agent_cycle" => Some(&keymap.agent_cycle),
        "stop" => Some(&keymap.cancel),
        "send_now" => Some(&keymap.send_now),
        "search" => Some(&keymap.search),
        "jump_current" => Some(&keymap.jump_current),
        "queue_toggle_mode" => Some(&keymap.queue_toggle),
        "rewind_conversation" => Some(&keymap.rewind_conversation),
        "undo_rewind" => Some(&keymap.undo_rewind),
        "help" => Some(&keymap.help),
        "permission_modal" => Some(&keymap.permission),
        "approve_permission" => Some(&keymap.approve),
        "deny_permission" => Some(&keymap.deny),
        "rename_session" => Some(&keymap.rename_session),
        "delete_session" => Some(&keymap.delete_session),
        "close_session_tab" => Some(&keymap.close_tab),
        "plugin_control" => Some(&keymap.plugin_control),
        "tab_next" => Some(&keymap.next_tab),
        "tab_prev" => Some(&keymap.prev_tab),
        "cell:toggle_all" => Some(&keymap.expand_all),
        _ => None,
    }
}

fn palette_tab_binding(keymap: &Keymap, index: usize) -> Option<&KeyBinding> {
    [
        &keymap.tab_1,
        &keymap.tab_2,
        &keymap.tab_3,
        &keymap.tab_4,
        &keymap.tab_5,
        &keymap.tab_6,
        &keymap.tab_7,
        &keymap.tab_8,
        &keymap.tab_9,
    ]
    .get(index)
    .copied()
}

fn palette_key_hint(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn plugin_override_binding<'a>(keymap: &'a Keymap, canonical_id: &str) -> Option<&'a str> {
    keymap.plugin_bindings.iter().find_map(|(raw, spec)| {
        (canonical_plugin_action_id(raw) == canonical_id).then_some(spec.as_str())
    })
}

fn snapshot_plugin_keys(entry: &Value) -> Option<String> {
    let keys = entry.get("keys")?.as_array()?;
    let joined = keys
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    palette_key_hint(&joined)
}

fn find_plugin_entry<'a>(entries: &'a [Value], canonical: &str) -> Option<&'a Value> {
    entries.iter().find(|entry| {
        entry
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| canonical_plugin_action_id(id) == canonical)
    })
}

fn plugin_action_hint(action_id: &str, snapshot: &Value, keymap: &Keymap) -> Option<String> {
    let canonical = canonical_plugin_action_id(action_id);
    if let Some(spec) = plugin_override_binding(keymap, &canonical) {
        return palette_key_hint(spec);
    }
    let entries = snapshot
        .get("plugin_control")?
        .get("keybindings")?
        .as_array()?;
    snapshot_plugin_keys(find_plugin_entry(entries, &canonical)?)
}

fn plugin_command_hint(command_id: &str, snapshot: &Value, keymap: &Keymap) -> Option<String> {
    let canonical = canonical_plugin_action_id(command_id);
    if let Some(spec) = plugin_override_binding(keymap, &canonical) {
        return palette_key_hint(spec);
    }
    let entries = snapshot.get("plugin_commands")?.as_array()?;
    snapshot_plugin_keys(find_plugin_entry(entries, &canonical)?)
}

fn palette_hint(id: &str, snapshot: &Value, keymap: &Keymap) -> Option<String> {
    if let Some(binding) = palette_static_binding(id, keymap) {
        return palette_key_hint(&binding.text);
    }
    if let Some(slug) = id.strip_prefix("tab:") {
        for (index, tab) in crate::tabs::strip_tabs(snapshot).iter().enumerate() {
            if tab.label.to_lowercase().replace(' ', "_") == slug {
                return palette_tab_binding(keymap, index)
                    .and_then(|binding| palette_key_hint(&binding.text));
            }
        }
        return None;
    }
    if let Some(action_id) = id.strip_prefix("plugin_action:") {
        return plugin_action_hint(action_id, snapshot, keymap);
    }
    if let Some(command_id) = id.strip_prefix("plugin_command:") {
        return plugin_command_hint(command_id, snapshot, keymap);
    }
    None
}

#[derive(Clone, Copy)]
enum PaletteRowMarker {
    Selected,
    Unselected,
}

impl PaletteRowMarker {
    const fn text(self) -> &'static str {
        match self {
            Self::Selected => "\u{25b8} ",
            Self::Unselected => "  ",
        }
    }
}

fn palette_row_line(
    label: &str,
    marker: PaletteRowMarker,
    hint: Option<&str>,
    width: usize,
) -> String {
    let marker = marker.text();
    let left = format!("{marker}{label}");
    let Some(hint) = hint else {
        return left;
    };
    let hint_width = text_width(hint);
    let left_width = text_width(&left);
    let gap = 2usize;
    if left_width.saturating_add(gap).saturating_add(hint_width) <= width {
        let spaces = width.saturating_sub(left_width + hint_width);
        return format!("{left}{}{hint}", " ".repeat(spaces));
    }
    let marker_width = text_width(marker);
    if width >= marker_width + gap + hint_width {
        let budget = width.saturating_sub(gap + hint_width);
        let clipped = clip_ellipsis(&left, budget);
        let clipped_width = text_width(&clipped);
        let spaces = width.saturating_sub(clipped_width + hint_width);
        return format!("{clipped}{}{hint}", " ".repeat(spaces));
    }
    clip_ellipsis(&left, width)
}

fn modal_palette(snapshot: &Value, view: &ViewState, width: usize, height: usize) -> ModalContent {
    let box_width = width.saturating_sub(4).min(96).max(30.min(width));
    let inner_width = box_width.saturating_sub(4);
    let keymap = view.keymap.clone().unwrap_or_default();
    let filtered = filtered_palette_for_view(snapshot, &view.palette_query, view);
    let mut lines = vec![format!("\u{203a} {}\u{258f}", view.palette_query)];
    if filtered.is_empty() {
        lines.push(String::from("No matching commands"));
    } else {
        let selected = view.palette_selected.min(filtered.len().saturating_sub(1));
        let max_rows = height.saturating_sub(6).max(1);
        for row in palette_rows(&filtered, selected, max_rows) {
            match row {
                PaletteRow::Header(section) => {
                    lines.push(format!("  {}", palette_section_header(section)));
                }
                PaletteRow::Item(index) => {
                    let item = &filtered[index];
                    let hint = palette_hint(&item.id, snapshot, &keymap);
                    let marker = if index == selected {
                        PaletteRowMarker::Selected
                    } else {
                        PaletteRowMarker::Unselected
                    };
                    lines.push(palette_row_line(
                        &item.label,
                        marker,
                        hint.as_deref(),
                        inner_width,
                    ));
                }
                PaletteRow::OverflowAbove(count) => {
                    lines.push(format!("  ... {count} more above"));
                }
                PaletteRow::OverflowBelow(count) => {
                    lines.push(format!("  ... {count} more below"));
                }
            }
        }
    }
    ("Command palette", lines, "Esc close  Enter run")
}

struct OverlayLine {
    text: String,
    spans: Option<Vec<(String, Style)>>,
    style: Style,
}

fn overlay_plain(style: Style, text: impl Into<String>) -> OverlayLine {
    OverlayLine {
        text: text.into(),
        spans: None,
        style,
    }
}

fn push_overlay_section(
    lines: &mut Vec<OverlayLine>,
    title: &str,
    body: &str,
    width: usize,
    style: Style,
    heading: Style,
) {
    if body.trim().is_empty() {
        return;
    }
    lines.push(overlay_plain(heading, format!("-- {title} --")));
    for line in body.trim_end().lines() {
        for part in wrap(line, width.max(8)) {
            lines.push(overlay_plain(style, part));
        }
    }
}

fn overlay_cell_body(block: &Value, theme: &Theme, width: usize) -> Vec<OverlayLine> {
    let base = fg(theme, "text");
    let muted = fg(theme, "muted");
    let accent = fg(theme, "accent");
    let danger = fg(theme, "danger");
    let heading = accent.bold();
    let mut lines = Vec::new();
    let n = block.get("n").and_then(Value::as_u64).unwrap_or(0);
    let state = text(block, "state");
    let tool = text(block, "tool");
    let call = text(block, "call");
    let mut header = format!("REPL cell {n}  \u{00b7} {state}");
    if !tool.is_empty() {
        let _ = write!(header, "  \u{00b7} {tool}");
    }
    if !call.is_empty() {
        let _ = write!(header, "  \u{00b7} {call}");
    }
    lines.push(overlay_plain(heading, header));
    let code = text(block, "code");
    if !code.trim().is_empty() {
        lines.push(overlay_plain(heading, "-- REPL code --"));
        let language = Language::detect(text(block, "language")).unwrap_or(Language::Python);
        let spans = highlighted_code_lines_for(code, language, theme, width.max(16));
        for spans in spans {
            let text: String = spans.iter().map(|(chunk, _)| chunk.as_str()).collect();
            lines.push(OverlayLine {
                text,
                spans: Some(spans),
                style: base,
            });
        }
    }
    push_overlay_section(
        &mut lines,
        "stdout",
        text(block, "stdout"),
        width,
        muted,
        heading,
    );
    push_overlay_section(
        &mut lines,
        "result",
        text(block, "result"),
        width,
        accent,
        heading,
    );
    push_overlay_section(
        &mut lines,
        "traceback",
        text(block, "traceback"),
        width,
        danger,
        heading,
    );
    let annotations = block
        .get("annotations")
        .and_then(Value::as_array)
        .map_or_else(String::new, |items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        });
    push_overlay_section(
        &mut lines,
        "annotations",
        &annotations,
        width,
        muted,
        heading,
    );
    if let Some(displays) = block.get("displays").and_then(Value::as_array)
        && !displays.is_empty()
    {
        lines.push(overlay_plain(
            heading,
            format!("-- displays ({}) --", displays.len()),
        ));
        for fact in displays {
            lines.push(overlay_plain(muted, format!("  {}", text(fact, "kind"))));
        }
    }
    lines
}

fn window_overlay_lines(
    lines: Vec<OverlayLine>,
    scroll: usize,
    height: usize,
    muted: Style,
) -> Vec<OverlayLine> {
    let visible = height.saturating_sub(6).max(3);
    let total = lines.len();
    let scroll = scroll.min(total.saturating_sub(visible));
    let mut window = Vec::new();
    if scroll > 0 {
        window.push(overlay_plain(muted, format!("  ... {scroll} lines above")));
    }
    let reserved = usize::from(scroll > 0) + usize::from(total > scroll + visible);
    let capacity = visible.saturating_sub(reserved);
    let end = (scroll + capacity.max(1)).min(total);
    window.extend(lines.into_iter().skip(scroll).take(end - scroll));
    if end < total {
        window.push(overlay_plain(
            muted,
            format!("  ... {} lines below", total - end),
        ));
    }
    window
}

fn build_cell_overlay_lines(
    snapshot: &Value,
    view: &ViewState,
    theme: &Theme,
    width: usize,
    height: usize,
) -> Vec<OverlayLine> {
    let key = view.cell_overlay_key.as_deref().unwrap_or("");
    let found = snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .and_then(|blocks| {
            blocks.iter().enumerate().find_map(|(index, block)| {
                (text(block, "type") == "cell" && cell_key(block, index) == key).then_some(block)
            })
        });
    let lines = found.map_or_else(
        || {
            vec![overlay_plain(
                fg(theme, "muted"),
                "The selected REPL cell is no longer available.",
            )]
        },
        |block| overlay_cell_body(block, theme, width),
    );
    window_overlay_lines(lines, view.cell_overlay_scroll, height, fg(theme, "muted"))
}

fn draw_cell_overlay_box(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    view: &ViewState,
    theme: &Theme,
    width: usize,
    height: usize,
    regions: &mut HitMap,
) {
    let box_width = width.saturating_sub(4).min(120).max(30.min(width));
    let content_width = box_width.saturating_sub(4).max(8);
    let lines = build_cell_overlay_lines(snapshot, view, theme, content_width, height);
    let box_height = (lines.len() + 4).min(height.saturating_sub(2));
    let x = width.saturating_sub(box_width) / 2;
    let y = height.saturating_sub(box_height) / 2;
    regions.push(
        String::from("modal:cell"),
        Rect::new(
            x,
            y,
            box_width.min(width.saturating_sub(x)),
            box_height.min(height.saturating_sub(y)),
        ),
    );
    for row in y..(y + box_height).min(height) {
        for col in x..(x + box_width).min(width) {
            buffer.set(col, row, ' ', solid(theme, "surface-raised", "text"));
        }
    }
    let accent = style_for_theme(theme, "accent");
    let border = style_for_theme(theme, "border");
    let muted = style_for_theme(theme, "muted");
    let top = format!(
        "\u{250c} REPL cell {}\u{2510}",
        "\u{2500}".repeat(box_width.saturating_sub(13))
    );
    buffer.write_text(x, y, &top, box_width, accent);
    for (index, line) in lines.iter().take(box_height.saturating_sub(3)).enumerate() {
        let row = y + 1 + index;
        if let Some(spans) = &line.spans {
            write_spans(buffer, x + 2, row, spans, content_width);
        } else {
            buffer.write_text(x + 2, row, &line.text, content_width, line.style);
        }
    }
    buffer.write_text(x, y + box_height - 1, "\u{2514}", 1, border);
    buffer.write_text(x + box_width - 1, y + box_height - 1, "\u{2518}", 1, border);
    buffer.write_text(
        x + 2,
        y + box_height - 1,
        "PgUp/PgDn scroll  Esc close",
        box_width.saturating_sub(4),
        muted,
    );
}

fn modal_artifact(snapshot: &Value) -> ModalContent {
    let mut lines = Vec::new();
    if let Some(blocks) = snapshot.get("transcript").and_then(Value::as_array) {
        for block in blocks {
            if let Some(artifacts) = block.get("artifacts").and_then(Value::as_array) {
                for artifact in artifacts {
                    lines.push(format!(
                        "{}  ({})",
                        text(artifact, "title"),
                        text(artifact, "summary")
                    ));
                }
            }
        }
    }
    if lines.is_empty() {
        lines.push(String::from("No artifacts in this session."));
    }
    ("Artifacts", lines, "Esc close")
}

fn modal_permission(snapshot: &Value) -> ModalContent {
    let mut lines = Vec::new();
    if let Some(block) = snapshot
        .get("transcript")
        .and_then(Value::as_array)
        .and_then(|blocks| {
            blocks.iter().rev().find(|block| {
                text(block, "type") == "permission"
                    && text(block, "state") == "pending"
                    && text(block, "action") != "operator.ask"
            })
        })
    {
        let action = text(block, "action");
        lines.push(format!("{action}  {}", text(block, "resource")));
        lines.push(format!("state: {}", text(block, "state")));
        for part in wrap(text(block, "ask"), 60) {
            lines.push(part);
        }
        lines.extend(permission_provenance_lines(block));
        lines.push(String::from(
            "[ Approve once ]   [ Session ]   [ Workspace ]   [ Global ]",
        ));
        lines.push(String::from("[ Deny ]"));
        lines.push(String::from(
            "Alt-A approve once   Alt-D deny   click an option for session/workspace/global",
        ));
    } else {
        lines.push(String::from("No pending permission requests."));
    }
    ("Permission", lines, "Esc close")
}

fn modal_session_search(view: &ViewState) -> ModalContent {
    let mut lines = vec![format!("› {}▏", view.session_search_query)];
    lines.push(String::from("Enter search   Esc close"));
    if view.session_search_hits.is_empty() {
        lines.push(String::from("No session search results yet."));
    } else {
        for hit in &view.session_search_hits {
            lines.push(hit.clone());
        }
    }
    ("Search sessions", lines, "Esc close")
}

fn modal_search(view: &ViewState) -> ModalContent {
    (
        "Search transcript",
        vec![
            format!("› {}▏", view.search_query),
            String::from("Enter search   n/N next/prev   Esc cancel"),
        ],
        "Esc close",
    )
}

fn modal_rename(view: &ViewState) -> ModalContent {
    (
        "Rename session",
        vec![
            format!("› {}▏", view.rename_draft),
            String::from("Enter save   Esc cancel"),
        ],
        "Esc close",
    )
}

fn modal_attach_path(view: &ViewState) -> ModalContent {
    (
        "Attach file",
        vec![
            format!("Path: {}▏", view.attach_path_draft),
            String::from("Enter upload   Esc cancel"),
            String::from("The file is sent to the session attachment store (max 25 MiB)."),
        ],
        "Esc close",
    )
}

fn modal_attachment_preview(view: &ViewState) -> ModalContent {
    (
        "Attachment preview",
        view.attachment_preview.clone(),
        "Esc close",
    )
}

fn modal_attachments(view: &ViewState) -> ModalContent {
    let attachments = draft_attachments(&view.draft);
    let mut lines = Vec::new();
    if attachments.is_empty() {
        lines.push(String::from("No attachment mentions in the draft."));
    } else {
        let selected = view
            .attachment_selected
            .min(attachments.len().saturating_sub(1));
        for (index, (id, name)) in attachments.iter().enumerate() {
            let marker = if index == selected { "▸ " } else { "  " };
            lines.push(format!("{marker}{name}  [{}…]", &id[..id.len().min(12)]));
        }
        if let Some((id, _)) = attachments.get(selected)
            && let Some(meta) = view.attachment_metadata.get(id)
        {
            lines.push(format!(
                "  {}",
                replen_ui::projection::AttachmentProjection::from_json(meta).detail()
            ));
        }
        lines.push(String::from(
            "Attachments are sent to the model provider when submitted.",
        ));
        lines.push(String::from(
            "Image secrets cannot be removed by text redaction.",
        ));
    }
    (
        "Draft attachments",
        lines,
        "↑/↓ select  Enter show details  Delete remove  Esc close",
    )
}

fn modal_message_actions(snapshot: &Value, view: &ViewState) -> ModalContent {
    let target = view
        .message_actions_index
        .and_then(|index| crate::transcript_window::block_at_index(snapshot, index));
    let mut lines = Vec::new();
    if let Some(block) = target {
        let kind = text(block, "type");
        let label = match kind {
            "user" => "You",
            "system" => "System",
            "say" => "Assistant",
            "closing" => "Closing summary",
            "thought" => "Thinking summary",
            other => other,
        };
        let body = block
            .get("text")
            .or_else(|| block.get("summary"))
            .or_else(|| block.get("prose"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let preview: String = body.lines().next().unwrap_or("").chars().take(56).collect();
        lines.push(format!("{label}: {preview}"));
        lines.push(String::new());
        let options = [
            "[ Revert to here ]",
            "[ Fork from here ]",
            "[ Copy markdown ]",
            "[ Close ]",
        ];
        for (index, option) in options.iter().enumerate() {
            let marker = if index == view.message_actions_selected.min(3) {
                "▸ "
            } else {
                "  "
            };
            lines.push(format!("{marker}{option}"));
        }
        lines.push(String::from(
            "Revert hides later messages; files and kernel state are unchanged.",
        ));
    } else {
        lines.push(String::from("That message no longer exists."));
    }
    ("Message actions", lines, "↑/↓ choose  Enter run  Esc close")
}

fn modal_rewind(snapshot: &Value, view: &ViewState, modal: &str) -> ModalContent {
    let targets = rewind_targets(snapshot);
    let selected = view.rewind_selected.min(targets.len().saturating_sub(1));
    let mut lines = Vec::new();
    if targets.is_empty() {
        lines.push(String::from("No complete messages to rewind to."));
    } else if modal == "rewind" {
        for (position, (_, label)) in targets.iter().enumerate() {
            let marker = if position == selected { "▸ " } else { "  " };
            lines.push(format!("{marker}{label}"));
        }
    } else {
        let (index, label) = &targets[selected];
        let blocks = crate::transcript_window::transcript_total(snapshot);
        lines.push(format!("Keep: {label}"));
        if view.flow.rewind_fork {
            lines.push(format!(
                "Copy {} message(s) into a new forked session.",
                index + 1
            ));
            lines.push(String::from(
                "The original session and workspace files are unchanged.",
            ));
            lines.push(String::from("[ Fork session ]   Esc cancel"));
        } else if view.flow.rewind_restore_workspace {
            lines.push(format!(
                "Hide {} later message(s) from this conversation.",
                blocks.saturating_sub(index + 1)
            ));
            lines.push(String::from(
                "Workspace restore uses the Git checkpoint: tracked files and untracked files captured at that message are restored; untracked files created later remain; ignored files, submodule contents and effects of external commands are not restored. Kernel state is unchanged.",
            ));
            lines.push(String::from(
                "The audit log keeps the hidden events. Queued prompts are paused.",
            ));
            lines.push(String::from(
                "[ Rewind and restore workspace ]   Esc cancel",
            ));
        } else {
            lines.push(format!(
                "Hide {} later message(s) from this conversation.",
                blocks.saturating_sub(index + 1)
            ));
            lines.push(String::from(
                "Workspace files and kernel state are NOT changed.",
            ));
            lines.push(String::from(
                "The audit log keeps the hidden events. Queued prompts are paused.",
            ));
            lines.push(String::from("[ Rewind conversation ]   Esc cancel"));
        }
    }
    let title = if modal == "rewind" {
        if view.flow.rewind_fork {
            "Fork session — choose a message"
        } else if view.flow.rewind_restore_workspace {
            "Rewind and restore workspace — choose a message"
        } else {
            "Rewind conversation — choose a message"
        }
    } else if view.flow.rewind_fork {
        "Confirm session fork"
    } else if view.flow.rewind_restore_workspace {
        "Confirm rewind and workspace restore"
    } else {
        "Confirm conversation rewind"
    };
    (
        title,
        lines,
        "↑/↓ choose  Enter continue/confirm  Esc cancel",
    )
}

fn modal_confirm_delete(snapshot: &Value) -> ModalContent {
    (
        "Delete session",
        vec![
            format!(
                "Delete session \"{}\"?",
                text(snapshot.get("session").unwrap_or(&Value::Null), "title")
            ),
            String::from("[ Delete ]   Esc cancel"),
        ],
        "Esc close",
    )
}

fn modal_connect_provider(view: &ViewState) -> ModalContent {
    let mut lines = Vec::new();
    if view.input.connect_key_step {
        lines.push(format!("Provider: {}", view.connect_provider));
        let masked: String = "•".repeat(view.connect_key.chars().count().min(48));
        lines.push(String::from("API key (masked; never displayed):"));
        lines.push(format!("› {masked}▏"));
        lines.push(String::from("Enter save to replen auth store   Esc cancel"));
    } else {
        lines.push(String::from("Provider id (for example refuseless):"));
        lines.push(format!("› {}▏", view.connect_provider));
        lines.push(String::from("Enter continue   Esc cancel"));
    }
    ("Connect provider", lines, "Esc close")
}

fn modal_sessions(snapshot: &Value, view: &ViewState) -> ModalContent {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        });
    let query = view.sessions_query.trim().to_lowercase();
    let mut rows: Vec<(u64, String, String)> = snapshot
        .get("sessions")
        .and_then(Value::as_array)
        .map_or_default(|sessions| {
            sessions
                .iter()
                .filter_map(|item| {
                    let id = item.get("id").and_then(Value::as_str)?.to_owned();
                    let title = item
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("Session")
                        .to_owned();
                    let status = item
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("idle")
                        .to_owned();
                    let updated = item.get("updated_at").and_then(Value::as_u64).unwrap_or(0);
                    if !query.is_empty()
                        && !title.to_lowercase().contains(&query)
                        && !id.to_lowercase().contains(&query)
                        && !status.to_lowercase().contains(&query)
                    {
                        return None;
                    }
                    Some((updated, id, title))
                })
                .collect()
        });
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    let selected = view
        .sessions_selected_id
        .as_ref()
        .and_then(|id| rows.iter().position(|(_, row_id, _)| row_id == id))
        .unwrap_or_else(|| view.sessions_selected.min(rows.len().saturating_sub(1)));
    let prefix = if view.flow.sessions_filter_mode {
        "Filter: "
    } else {
        "› "
    };
    let mut lines = vec![format!("{prefix}{}▏", view.sessions_query)];
    let mut last_bucket = String::new();
    if rows.is_empty() {
        lines.push(String::from("No matching sessions"));
    }
    for (index, (updated, id, title)) in rows.iter().enumerate() {
        let bucket = session_day_label(*updated, now);
        if bucket != last_bucket {
            lines.push(format!("── {bucket} ──"));
            last_bucket = bucket;
        }
        let marker = if index == selected { "▸ " } else { "  " };
        let line = format!("{marker}{title}  · {id}");
        if index == selected {
            for (part_index, part) in wrap(&line, 62).into_iter().enumerate() {
                if part_index == 0 {
                    lines.push(part);
                } else {
                    lines.push(format!("   {part}"));
                }
            }
        } else {
            lines.push(clip_ellipsis(&line, 66));
        }
    }
    if let Some(armed) = view.sessions_delete_armed.as_deref()
        && view
            .sessions_delete_armed_at
            .is_some_and(|at| at.elapsed() <= std::time::Duration::from_millis(2000))
        && rows.get(selected).is_some_and(|(_, id, _)| id == armed)
        && let Some((_, _, title)) = rows.get(selected)
    {
        lines.push(format!(
            "! Press d again to delete \"{}\"  (Esc cancels)",
            clip_ellipsis(title, 42)
        ));
    }
    let footer = if view.flow.sessions_filter_mode {
        "type to filter  Enter apply  Esc leave filter"
    } else {
        "↑↓ select  Enter open  / filter  n new  d d delete  Esc close"
    };
    ("Sessions", lines, footer)
}

fn modal_providers(view: &ViewState) -> ModalContent {
    let mut lines: Vec<String> = Vec::new();
    match view.provider_step {
        0 => {
            lines.push(format!("› {}▏", view.provider_query));
            let needle = view.provider_query.trim().to_lowercase();
            let mut visible: Vec<(String, String)> = Vec::new();
            for provider in crate::interactive::KNOWN_PROVIDERS {
                let label = format!("{}  {}  {}", provider.label, provider.id, provider.base_url);
                if needle.is_empty()
                    || provider.id.contains(&needle)
                    || provider.label.to_lowercase().contains(&needle)
                {
                    visible.push((provider.id.to_owned(), label));
                }
            }
            if needle.is_empty() || "custom".contains(&needle) {
                visible.push((
                    String::from("custom"),
                    String::from("Custom provider…  id · base_url · API key"),
                ));
            }
            let selected = view.provider_selected.min(visible.len().saturating_sub(1));
            if visible.is_empty() {
                lines.push(String::from("No matching providers"));
            }
            for (index, (_, label)) in visible.iter().enumerate() {
                let marker = if index == selected { "▸ " } else { "  " };
                lines.push(format!("{marker}{label}"));
            }
        }
        1 | 4 => {
            lines.push(format!("provider: {}", view.provider_id));
            lines.push(format!("endpoint: {}", view.provider_base));
            let masked = "•".repeat(view.provider_key.chars().count().min(48));
            lines.push(format!("API key (masked, stored securely): › {masked}▏"));
            lines.push(String::from("Enter connect + discover models   Esc close"));
        }
        2 | 3 => {
            if view.provider_step == 2 {
                lines.push(String::from(
                    "Custom provider id (for example my-endpoint):",
                ));
                lines.push(format!("› {}▏", view.provider_id));
            } else {
                lines.push(format!("provider: {}", view.provider_id));
                lines.push(String::from(
                    "Base URL (OpenAI-compatible, /models discovered):",
                ));
                lines.push(format!("› {}▏", view.provider_base));
            }
            lines.push(String::from("Enter continue   Esc close"));
        }
        5 => {
            lines.push(format!("Discovered models for {}:", view.provider_id));
            if view.provider_models.is_empty() {
                lines.push(String::from("No models discovered"));
            }
            let selected = view
                .provider_models_selected
                .min(view.provider_models.len().saturating_sub(1));
            for (index, model) in view.provider_models.iter().enumerate() {
                let marker = if index == selected { "▸ " } else { "  " };
                lines.push(format!("{marker}{model}"));
            }
            lines.push(String::from("Enter choose model   Esc close"));
        }
        _ => lines.push(String::from("Esc close")),
    }
    ("Providers", lines, "Esc close  Enter select  ↑/↓ move")
}

fn modal_workspace_picker(snapshot: &Value, view: &ViewState) -> ModalContent {
    let current = snapshot
        .get("workspace")
        .and_then(|workspace| workspace.get("path").or(Some(workspace)))
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut lines = vec![
        format!("current: {current}"),
        String::from("Known workspaces:"),
    ];
    let workspaces: Vec<&str> = snapshot
        .get("workspaces")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(|item| item.get("path").and_then(Value::as_str))
                .collect()
        });
    if workspaces.is_empty() {
        lines.push(String::from("(none yet)"));
    }
    for (index, path) in workspaces.iter().enumerate() {
        let marker = if index == view.workspace_selected {
            "▸ "
        } else {
            "  "
        };
        lines.push(format!("{marker}{path}"));
    }
    lines.push(String::from("Absolute workspace path:"));
    lines.push(format!("› {}▏", view.workspace_draft));
    lines.push(String::from("Enter switch   Esc cancel"));
    ("Switch workspace", lines, "Esc close")
}

fn modal_new_session_path(snapshot: &Value, view: &ViewState) -> ModalContent {
    let current = snapshot
        .get("workspace")
        .and_then(|workspace| workspace.get("path").or(Some(workspace)))
        .and_then(Value::as_str)
        .unwrap_or("");
    (
        "New session in workspace",
        vec![
            format!("current: {current}"),
            String::from("Absolute workspace path:"),
            format!("› {}▏", view.new_workspace_draft),
            String::from("Enter create session   Esc cancel"),
        ],
        "Esc close",
    )
}

fn modal_plugin_control(snapshot: &Value, view: &ViewState) -> ModalContent {
    let mut lines = Vec::new();
    if let Some(label) = &view.plugin_label {
        lines.push(format!("plugin: {label}"));
    } else {
        lines.push(String::from(
            "plugin: built-in presets (no UI plugin connected)",
        ));
    }
    lines.extend(plugin_security_labels(snapshot));
    let mut style_names: Vec<String> = view.control_styles.clone();
    if style_names.is_empty() {
        style_names = BUILTIN_PRESET_STYLES
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect();
    }
    let mut theme_names: Vec<String> = snapshot
        .get("plugin_control")
        .and_then(|control| control.get("themes"))
        .and_then(Value::as_array)
        .map_or_default(|themes| {
            themes
                .iter()
                .filter_map(|item| item.get("name").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        });
    if theme_names.is_empty() {
        theme_names.clone_from(&view.control_themes);
    }
    if theme_names.is_empty() {
        theme_names = BUILTIN_PRESET_STYLES
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect();
    }
    let style_refs: Vec<&str> = style_names.iter().map(String::as_str).collect();
    let theme_refs: Vec<&str> = theme_names.iter().map(String::as_str).collect();
    lines.extend(wrap_name_list("styles", &style_refs, 56));
    lines.extend(wrap_name_list("themes", &theme_refs, 56));
    if let Some(bindings) = snapshot
        .get("plugin_control")
        .and_then(|control| control.get("keybindings"))
        .and_then(Value::as_array)
    {
        for binding in bindings {
            let id = binding.get("id").and_then(Value::as_str).unwrap_or("");
            let label = binding.get("label").and_then(Value::as_str).unwrap_or(id);
            let keys = binding
                .get("keys")
                .and_then(Value::as_array)
                .map_or_default(|keys| {
                    keys.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(",")
                });
            lines.push(format!("key: {keys} -> {label} ({id})"));
        }
    }
    let mut hints: Vec<String> = snapshot
        .get("plugin_control")
        .and_then(|control| control.get("key_hints"))
        .and_then(Value::as_array)
        .map_or_default(|hints| {
            hints
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
    if hints.is_empty() {
        hints.clone_from(&view.plugin_hints);
    }
    if hints.is_empty() {
        hints = vec![
            String::from("Alt-1..9 switch tabs"),
            String::from("Ctrl-P palette: plugin styles/themes"),
        ];
    }
    for hint in hints {
        lines.push(format!("hint: {hint}"));
    }
    if lines.len() == 1 {
        lines.push(String::from("No plugin controls available."));
    }
    lines.push(String::from("Use Ctrl-P to pick plugin styles/themes"));
    lines.push(String::from("r reload user skins from disk"));
    ("Plugin controls", lines, "Esc close  r reload")
}

fn modal_panel(snapshot: &Value, view: &ViewState, modal: &str) -> ModalContent {
    let panel_id = modal.strip_prefix("panel:").unwrap_or("");
    let panel = snapshot
        .get("plugin_control")
        .and_then(|control| control.get("sidebar"))
        .and_then(Value::as_array)
        .and_then(|panels| {
            panels
                .iter()
                .find(|panel| panel.get("id").and_then(Value::as_str) == Some(panel_id))
        });
    let mut lines = Vec::new();
    if let Some(panel) = panel {
        let items = panel
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if items.is_empty() {
            lines.push(String::from("No todo items."));
        } else {
            let selected = view.panel_selected.min(items.len().saturating_sub(1));
            for (index, item) in items.iter().enumerate() {
                let label = item
                    .get("label")
                    .and_then(Value::as_str)
                    .or_else(|| item.as_str())
                    .unwrap_or("");
                let state = item.get("state").and_then(Value::as_str).unwrap_or("");
                let marker = if index == selected { "▸" } else { " " };
                let glyph = if state.is_empty() {
                    String::new()
                } else {
                    format!("{} ", sidebar_state_glyph(state))
                };
                lines.push(format!("{marker} {glyph}{label}"));
            }
            lines.push("─".repeat(60));
            lines.push(format!("{}/{} selected", selected + 1, items.len()));
            if let Some(detail) = items[selected].get("detail") {
                let title = text(detail, "title");
                if !title.is_empty() {
                    lines.push(title.to_owned());
                }
                let subtitle = text(detail, "subtitle");
                if !subtitle.is_empty() {
                    lines.push(subtitle.to_owned());
                }
                if let Some(sections) = detail.get("sections").and_then(Value::as_array) {
                    for section in sections {
                        let label = text(section, "label");
                        if !label.is_empty() {
                            lines.push(String::new());
                            lines.push(format!("{label}:"));
                        }
                        if let Some(body) = section.get("text").and_then(Value::as_str) {
                            for line in wrap(body, 60) {
                                lines.push(format!("  {line}"));
                            }
                        }
                        if let Some(entries) = section.get("items").and_then(Value::as_array) {
                            for entry in entries {
                                if let Some(body) = entry.as_str() {
                                    lines.push(format!("  • {body}"));
                                } else {
                                    let body = text(entry, "text");
                                    let mark = match entry.get("ok").and_then(Value::as_bool) {
                                        Some(true) => "✓",
                                        Some(false) => "✗",
                                        None => "○",
                                    };
                                    lines.push(format!("  {mark} {body}"));
                                }
                            }
                        }
                    }
                }
            }
        }
    } else {
        lines.push(String::from("This panel is no longer available."));
    }
    ("Todolist", lines, "↑/↓ select  Esc close")
}

type ModalContent = (&'static str, Vec<String>, &'static str);

fn modal_content(
    snapshot: &Value,
    view: &ViewState,
    modal: &str,
    width: usize,
    height: usize,
) -> Option<ModalContent> {
    match modal {
        "help" => Some(modal_help()),
        "palette" => Some(modal_palette(snapshot, view, width, height)),
        "artifact" => Some(modal_artifact(snapshot)),
        "permission" => Some(modal_permission(snapshot)),
        "session_search" => Some(modal_session_search(view)),
        "search" => Some(modal_search(view)),
        "rename" => Some(modal_rename(view)),
        "attach_path" => Some(modal_attach_path(view)),
        "attachment_preview" => Some(modal_attachment_preview(view)),
        "attachments" => Some(modal_attachments(view)),
        "message_actions" => Some(modal_message_actions(snapshot, view)),
        "rewind" | "confirm_rewind" => Some(modal_rewind(snapshot, view, modal)),
        "confirm_delete" => Some(modal_confirm_delete(snapshot)),
        "connect_provider" => Some(modal_connect_provider(view)),
        "sessions" => Some(modal_sessions(snapshot, view)),
        "providers" => Some(modal_providers(view)),
        "workspace_picker" => Some(modal_workspace_picker(snapshot, view)),
        "new_session_path" => Some(modal_new_session_path(snapshot, view)),
        "plugin_control" => Some(modal_plugin_control(snapshot, view)),
        other if other.starts_with("panel:") => Some(modal_panel(snapshot, view, other)),
        _ => None,
    }
}

struct ModalBox<'a> {
    modal: &'a str,
    title: &'a str,
    lines: &'a [String],
    footer_hint: &'a str,
}

fn draw_modal_box(
    buffer: &mut CellBuffer,
    theme: &Theme,
    width: usize,
    height: usize,
    content: &ModalBox<'_>,
    regions: &mut HitMap,
) {
    let modal = content.modal;
    let title = content.title;
    let lines = content.lines;
    let footer_hint = content.footer_hint;
    let text_style = style_for_theme(theme, "text");
    let border = style_for_theme(theme, "border");
    let accent = style_for_theme(theme, "accent");
    let muted = style_for_theme(theme, "muted");
    let box_width = if modal == "palette" {
        width.saturating_sub(4).min(96).max(30.min(width))
    } else if modal == "cell" {
        width.saturating_sub(4).min(120).max(30.min(width))
    } else {
        width.min(72).saturating_sub(4).max(30)
    };
    let box_height = (lines.len() + 4).min(height.saturating_sub(2));
    let x = width.saturating_sub(box_width) / 2;
    let y = height.saturating_sub(box_height) / 2;
    regions.push(
        format!("modal:{modal}"),
        Rect::new(
            x,
            y,
            box_width.min(width.saturating_sub(x)),
            box_height.min(height.saturating_sub(y)),
        ),
    );
    for row in y..(y + box_height).min(height) {
        for col in x..(x + box_width).min(width) {
            buffer.set(col, row, ' ', solid(theme, "surface-raised", "text"));
        }
    }
    let top = format!(
        "┌ {} {}┐",
        title,
        "─".repeat(box_width.saturating_sub(title.len() + 4))
    );
    buffer.write_text(x, y, &top, box_width, accent);
    for (index, line) in lines.iter().take(box_height.saturating_sub(3)).enumerate() {
        let style = if (modal == "palette" || modal.starts_with("panel:"))
            && index > 0
            && line.starts_with("\u{25b8} ")
        {
            accent.bold()
        } else if modal == "palette" && is_palette_section_header(line) {
            muted.bold()
        } else if modal == "cell" && line.starts_with("-- ") {
            accent.bold()
        } else {
            text_style
        };
        buffer.write_text(
            x + 2,
            y + 1 + index,
            line,
            box_width.saturating_sub(4),
            style,
        );
    }
    buffer.write_text(x, y + box_height - 1, "└", 1, border);
    buffer.write_text(x + box_width - 1, y + box_height - 1, "┘", 1, border);
    buffer.write_text(
        x + 2,
        y + box_height - 1,
        footer_hint,
        box_width.saturating_sub(4),
        muted,
    );
}

fn draw_modal(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    width: usize,
    height: usize,
    theme: &Theme,
    view: &ViewState,
    regions: &mut HitMap,
) {
    if let Some(message) = &view.kernel_popup {
        let title = view.kernel_popup_title.as_deref().unwrap_or("Kernel error");
        draw_kernel_popup(buffer, width, height, theme, title, message, regions);
        return;
    }
    if view.picker.is_some() {
        draw_picker_overlay(buffer, theme, width, height, view, regions);
        return;
    }
    if let Some(editor) = &view.theme_editor {
        if let Some(preview) = view.theme_override.as_ref() {
            let _ = preview;
        }
        draw_theme_editor(buffer, theme, width, height, editor, regions);
        return;
    }
    let Some(modal) = view.modal.as_deref() else {
        return;
    };
    if modal == "permission" && selected_question_block(snapshot).is_some() {
        draw_question_modal(buffer, snapshot, width, height, theme, view, regions);
        return;
    }
    if modal == "cell" {
        draw_cell_overlay_box(buffer, snapshot, view, theme, width, height, regions);
        return;
    }
    let Some((title, mut lines, footer_hint)) = modal_content(snapshot, view, modal, width, height)
    else {
        return;
    };
    if modal == "help" && !view.plugin_hints.is_empty() {
        for hint in &view.plugin_hints {
            lines.push(format!("plugin: {hint}"));
        }
    }
    let content = ModalBox {
        modal,
        title,
        lines: &lines,
        footer_hint,
    };
    draw_modal_box(buffer, theme, width, height, &content, regions);
}
/// Render with ANSI truecolour.
#[must_use]
pub fn render_snapshot_coloured(
    snapshot: &Value,
    width: usize,
    height: usize,
    style: &str,
) -> String {
    render_snapshot(snapshot, width, height, style).ansi_full()
}

#[cfg(test)]
mod selection_tests {
    use super::{StripMarkers, TextPoint, TextSelection, selected_text};
    use crate::buffer::CellBuffer;
    use crate::options::CellDefault;

    #[test]
    fn selected_text_normalises_order_and_trims_row_padding() {
        let mut buffer = CellBuffer::new(12, 3);
        buffer.write_text(0, 0, "alpha beta", 12, crate::buffer::Style::default());
        buffer.write_text(0, 1, "gamma delta", 12, crate::buffer::Style::default());
        buffer.write_text(0, 2, "omega", 12, crate::buffer::Style::default());
        let selection = TextSelection {
            anchor: TextPoint { x: 4, y: 1 },
            focus: TextPoint { x: 2, y: 0 },
        };
        assert_eq!(selected_text(&buffer, selection), "pha beta\ngamma");
        let single = TextSelection {
            anchor: TextPoint { x: 0, y: 2 },
            focus: TextPoint { x: 4, y: 2 },
        };
        assert_eq!(selected_text(&buffer, single), "omega");
    }

    #[test]
    fn inline_markdown_spans_preserve_styles_and_link_destinations() {
        use super::{fg, inline_spans, ordered_item, task_item};
        let theme = crate::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .unwrap_or_else(|_| panic!("theme"))
            .clone();
        let base = fg(&theme, "text");
        let line =
            "**bold** and *italic* and [docs](https://x) and \u{0060}code\u{0060} \u{001b}[31m";
        let spans = inline_spans(line, &theme, base);
        let text: String = spans.iter().map(|(chunk, _)| chunk.as_str()).collect();
        assert_eq!(text, "bold and italic and docs (https://x) and code ·[31m");
        assert!(
            !text.contains("\u{001b}]8;;"),
            "untrusted links must not become OSC 8 hyperlinks"
        );
        let bold = spans
            .iter()
            .find(|(chunk, _)| chunk == "bold")
            .unwrap_or_else(|| panic!("bold span"));
        assert!(bold.1.is_bold());
        let italic = spans
            .iter()
            .find(|(chunk, _)| chunk == "italic")
            .unwrap_or_else(|| panic!("italic span"));
        assert!(italic.1.is_italic());
        let code = spans
            .iter()
            .find(|(chunk, _)| chunk == "code")
            .unwrap_or_else(|| panic!("code span"));
        assert_eq!(code.1, fg(&theme, "accent"));
        assert!(
            text.contains("(https://x)"),
            "link destination must stay visible"
        );
        assert_eq!(ordered_item("12. item"), Some("item"));
        assert_eq!(task_item("- [x] done"), Some("done"));
        assert_eq!(task_item("- [ ] todo"), Some("todo"));
    }

    #[test]
    fn markdown_tables_fall_back_to_stacked_rows_and_nested_lists_indent() {
        use super::{
            FlowAlign, FlowStyle, fg, is_table_separator, push_markdown_with_fences, render_table,
            table_cells,
        };
        let theme = crate::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .unwrap_or_else(|_| panic!("theme"))
            .clone();
        let base = fg(&theme, "text");
        let header = table_cells("| Name | Value |").unwrap_or_else(|| panic!("header"));
        let separator = table_cells("|---|---|").unwrap_or_else(|| panic!("separator"));
        assert!(is_table_separator(&separator));
        let rows = vec![table_cells("| alpha | one |").unwrap_or_else(|| panic!("row"))];
        let mut wide = Vec::new();
        render_table(&mut wide, &header, &rows, &theme, 60, base, base.bold());
        assert_eq!(wide[0].text, "  Name │ Value");
        assert!(wide[0].style.is_bold());
        assert_eq!(wide[1].text, "  alpha │ one");
        let mut narrow = Vec::new();
        render_table(&mut narrow, &header, &rows, &theme, 12, base, base.bold());
        let stacked: String = narrow
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(stacked.contains("Name:") && stacked.contains("alpha"));
        assert!(stacked.contains("Value:") && stacked.contains("one"));

        let mut flow = Vec::new();
        push_markdown_with_fences(
            &mut flow,
            "| Name | Value |\n|---|---|\n| alpha | one |\n\n- outer\n  - nested",
            &theme,
            60,
            FlowStyle {
                base,
                bg: None,
                align: FlowAlign::Left,
            },
            StripMarkers::Keep,
        );
        assert!(flow.iter().any(|line| line.text.contains("Name │ Value")));
        assert!(flow.iter().any(|line| line.text.contains("alpha │ one")));
        let joined_flow = flow
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(
            flow.iter().any(|line| line.text.contains("    • nested")),
            "{joined_flow}"
        );
    }

    #[test]
    fn indented_code_blocks_render_while_nested_list_items_do_not_become_code() {
        use super::{FlowAlign, FlowStyle, fg, push_markdown_with_fences};
        let theme = crate::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .unwrap_or_else(|_| panic!("theme"))
            .clone();
        let base = fg(&theme, "text");
        let source = "prose\n\n    let x = 1;\n    println!(x);\n\n- outer\n    - nested";
        let mut flow = Vec::new();
        push_markdown_with_fences(
            &mut flow,
            source,
            &theme,
            60,
            FlowStyle {
                base,
                bg: None,
                align: FlowAlign::Left,
            },
            StripMarkers::Keep,
        );
        assert!(flow.iter().any(|line| line.text.contains("let x = 1;")));
        assert!(flow.iter().any(|line| line.text.contains("println!(x);")));
        assert!(flow.iter().any(|line| line.text.contains("• outer")));
        assert!(flow.iter().any(|line| line.text.contains("    • nested")));
    }

    #[test]
    fn markdown_lines_carry_source_ranges_for_selection_mapping() {
        use super::{FlowAlign, FlowStyle, fg, push_markdown_with_fences};
        let theme = crate::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .unwrap_or_else(|_| panic!("theme"))
            .clone();
        let base = fg(&theme, "text");
        let source = "intro paragraph\n\n## Heading\n\n    let code = 1;\n\n- item";
        let mut flow = Vec::new();
        push_markdown_with_fences(
            &mut flow,
            source,
            &theme,
            60,
            FlowStyle {
                base,
                bg: None,
                align: FlowAlign::Left,
            },
            StripMarkers::Keep,
        );
        let intro = flow
            .iter()
            .find(|line| line.text.contains("intro paragraph"))
            .unwrap_or_else(|| panic!("intro flow line"));
        let (start, end) = intro
            .source_range
            .unwrap_or_else(|| panic!("intro source range"));
        assert_eq!(&source[start..end], "intro paragraph");
        let heading = flow
            .iter()
            .find(|line| line.text.contains("Heading"))
            .unwrap_or_else(|| panic!("heading flow line"));
        let (start, end) = heading
            .source_range
            .unwrap_or_else(|| panic!("heading range"));
        assert!(source[start..end].contains("## Heading"));
        let code = flow
            .iter()
            .find(|line| line.text.contains("let code"))
            .unwrap_or_else(|| panic!("code line"));
        let (start, end) = code.source_range.unwrap_or_else(|| panic!("code range"));
        assert!(source[start..end].contains("let code"));
        let item = flow
            .iter()
            .find(|line| line.text.contains("item"))
            .unwrap_or_else(|| panic!("item line"));
        let (start, end) = item.source_range.unwrap_or_else(|| panic!("item range"));
        assert!(source[start..end].contains("- item"));
    }

    #[test]
    fn rendered_conversation_rows_map_back_to_markdown_source_range() {
        use super::{TextPoint, TextSelection, render_snapshot_view_frame};
        use crate::ViewState;
        let source = "intro\n\n## Heading\n\nbody";
        let snapshot = serde_json::json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "status": "complete", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [{"type": "say", "id": "say-1", "say_kind": "markdown", "title": "", "text": source}],
            "context": {"rounds": []},
            "workspace": {"name": "w", "path": "/tmp"}
        });
        let view = ViewState::default();
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let row = (0..buffer.height())
            .find(|row| buffer.row_text(*row).contains("Heading"))
            .unwrap_or_else(|| panic!("rendered heading row"));
        let selection = TextSelection {
            anchor: TextPoint { x: 2, y: row },
            focus: TextPoint { x: 8, y: row },
        };
        let source_selection = view
            .source_selection_for_selection(selection)
            .unwrap_or_else(|| panic!("source selection for rendered heading"));
        let (start, end) = source_selection.normalized();
        assert!(source[start..end].contains("## Heading"));
        assert!(
            view.selected_source_text(selection, source)
                .is_some_and(|text| text.contains("## Heading"))
        );
        let markdown = view
            .selected_markdown(selection)
            .unwrap_or_else(|| panic!("markdown source for selected row"));
        assert!(markdown.contains("## Heading"), "{markdown}");
        assert!(!markdown.contains("You"), "{markdown}");
        let clip = view
            .selection_clip
            .get()
            .unwrap_or_else(|| panic!("selection clip"));
        assert!(clip.x > 0 && clip.w > 0 && clip.h > 0, "{clip:?}");
        let (cell_start, cell_end) = view
            .source_range_at_cell(TextPoint { x: 3, y: row })
            .unwrap_or_else(|| panic!("cell source range"));
        assert!(source[cell_start..cell_end].contains("## Heading"));
    }

    #[test]
    fn queue_strip_labels_both_delivery_modes_and_composer_shows_selected_mode() {
        use super::render_snapshot_view_frame;
        use crate::ViewState;
        let snapshot = serde_json::json!({
            "status": "streaming",
            "session": {"id": "s", "title": "s", "status": "streaming", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [],
            "context": {"rounds": []},
            "workspace": {"name": "w", "path": "/tmp"},
            "queue": [
                {"id": "q1", "text": "after this", "mode": "queue", "attachments": ["abc"],
                 "dispatch": {"model": "m", "effort": "high", "agent": "build",
                              "permissions": "2 permission layer(s) evaluated"}},
                {"id": "q2", "text": "between tools", "mode": "next_round", "attachments": []}
            ],
            "queue_paused": null
        });
        let view = ViewState {
            queue_next_round: true,
            ..ViewState::default()
        };
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 140, 36, "loom", "ayu-slate", &view);
        let rendered = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("You · queued · next turn"), "{rendered}");
        assert!(
            rendered.contains("dispatched m/high build") || rendered.contains("permission layer"),
            "{rendered}"
        );
        assert!(
            rendered.contains("You · queued · next model round"),
            "{rendered}"
        );
        assert!(rendered.contains("[ Edit ]"), "{rendered}");
        assert!(rendered.contains("[ Cancel ]"), "{rendered}");
        assert!(rendered.contains("next model round ▾"), "{rendered}");
        assert!(rendered.contains("1 attachment(s)"), "{rendered}");
    }

    fn test_snapshot(transcript: &serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "status": "complete", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": transcript,
            "context": {"rounds": []},
            "workspace": {"name": "w", "path": "/tmp"}
        })
    }

    fn rendered_text(snapshot: &serde_json::Value, view: &crate::ViewState) -> String {
        let (buffer, _) =
            super::render_snapshot_view_frame(snapshot, 120, 36, "loom", "ayu-slate", view);
        (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn collapsed_thought_hides_its_first_line_until_expanded() {
        let snapshot = test_snapshot(&serde_json::json!([
            {"type": "thought", "id": "t1", "seconds": 1.4, "text": "secret first line\nsecond"}
        ]));
        let view = crate::ViewState::default();
        let collapsed = rendered_text(&snapshot, &view);
        assert!(
            collapsed.contains("Thinking summary \u{00b7} 1.4s"),
            "{collapsed}"
        );
        assert!(!collapsed.contains("secret first line"), "{collapsed}");
        let mut expanded_view = crate::ViewState::default();
        expanded_view.expanded_shows.insert(String::from("t1"));
        let expanded = rendered_text(&snapshot, &expanded_view);
        assert!(expanded.contains("secret first line"), "{expanded}");
    }

    #[test]
    fn a_measured_zero_thought_renders_as_a_range_not_zero() {
        let snapshot = test_snapshot(&serde_json::json!([
            {"type": "thought", "id": "t1", "seconds": 0.0, "text": "instant"}
        ]));
        let rendered = rendered_text(&snapshot, &crate::ViewState::default());
        assert!(
            rendered.contains("Thinking summary \u{00b7} <0.1s"),
            "{rendered}"
        );
        assert!(!rendered.contains("0.0s"), "{rendered}");
    }

    #[test]
    fn section_header_counts_children_and_collapses_them() {
        let snapshot = test_snapshot(&serde_json::json!([
            {"type": "section", "id": "sec-1", "title": "Fix parser tests"},
            {"type": "thought", "id": "t1", "seconds": 1.0, "text": "think"},
            {"type": "say", "id": "s0", "say_kind": "markdown", "title": "", "text": "before text"},
            {"type": "cell", "id": "c1", "n": 0, "code": "x = 1", "state": "ok", "stdout": "", "result": ""},
            {"type": "cell", "id": "c2", "n": 1, "code": "y = 2", "state": "ok", "stdout": "", "result": ""},
            {"type": "say", "id": "s1", "say_kind": "markdown", "title": "", "text": "done text"}
        ]));
        let view = crate::ViewState::default();
        let collapsed = rendered_text(&snapshot, &view);
        assert!(collapsed.contains("Fix parser tests"), "{collapsed}");
        assert!(collapsed.contains("2 tools"), "{collapsed}");
        assert!(collapsed.contains("1 thinkings"), "{collapsed}");
        assert!(!collapsed.contains("1 texts"), "{collapsed}");
        assert!(collapsed.contains("before text"), "{collapsed}");
        assert!(collapsed.contains("done text"), "{collapsed}");
        assert!(!collapsed.contains("x = 1"), "{collapsed}");
        let mut expanded_view = crate::ViewState::default();
        expanded_view.expanded_shows.insert(String::from("sec-1"));
        let expanded = rendered_text(&snapshot, &expanded_view);
        assert!(expanded.contains("done text"), "{expanded}");
    }

    #[test]
    fn budget_summary_shows_tokens_and_money_or_unknown() {
        let priced = serde_json::json!({
            "budget": {
                "totals": {"input": 12400, "output": 3100, "weighted": 152_000},
                "money": {"micros": 12345}
            }
        });
        let text = super::budget_summary(&priced);
        assert!(text.contains("in 12.4k out 3.1k"), "{text}");
        assert!(text.contains("$0.0123"), "{text}");
        let unpriced = serde_json::json!({
            "budget": {
                "totals": {"input": 100, "output": 20, "weighted": 200},
                "money": null
            }
        });
        assert!(super::budget_summary(&unpriced).contains("cost unknown"));
    }

    #[test]
    fn composer_caret_never_inserts_a_character_and_attachment_renders_as_a_chip() {
        let snapshot = test_snapshot(&serde_json::json!([]));
        let mut view = crate::ViewState {
            draft: String::from("abcdef"),
            cursor: 2,
            caret_on: true,
            ..crate::ViewState::default()
        };
        let text = rendered_text(&snapshot, &view);
        assert!(text.contains("abcdef"), "{text}");
        assert!(!text.contains("ab\u{258f}cdef"), "{text}");
        let digest = "a".repeat(64);
        view.draft = format!("look @attachment:{digest} (shot.png) ");
        view.cursor = view.draft.chars().count();
        let chip = rendered_text(&snapshot, &view);
        assert!(chip.contains("[shot.png]"), "{chip}");
        assert!(!chip.contains(&digest), "{chip}");
    }

    #[test]
    fn unavailable_reasoning_renders_an_explicit_encrypted_label() {
        use super::render_snapshot_view_frame;
        use crate::ViewState;
        let snapshot = serde_json::json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "status": "complete", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [
                {"type": "thought", "id": "t1", "kind": "redacted_thinking", "unavailable": true, "seconds": 0.0, "text": ""}
            ],
            "context": {"rounds": []},
            "workspace": {"name": "w", "path": "/tmp"}
        });
        let view = ViewState::default();
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view);
        let rendered = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("Reasoning summary unavailable (encrypted)"),
            "{rendered}"
        );
        assert!(!rendered.contains("Thinking summary"), "{rendered}");
    }

    #[test]
    fn footer_attachment_tray_shows_type_size_and_dimensions() {
        use super::render_snapshot_view_frame;
        use crate::ViewState;
        let digest = "a".repeat(64);
        let mut view = ViewState {
            draft: format!("look @attachment:{digest} (shot.png)"),
            ..ViewState::default()
        };
        view.attachment_metadata.insert(
            digest,
            serde_json::json!({
                "kind": "image", "mime": "image/png", "bytes": 1234,
                "width": 800, "height": 600
            }),
        );
        let snapshot = serde_json::json!({
            "status": "idle",
            "session": {"id": "s", "title": "s", "status": "idle", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [],
            "context": {"rounds": []},
            "workspace": {"name": "w", "path": "/tmp"}
        });
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 140, 30, "loom", "ayu-slate", &view);
        let rendered = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("shot.png"), "{rendered}");
        assert!(rendered.contains("image/png"), "{rendered}");
        assert!(rendered.contains("800x600"), "{rendered}");
        assert!(rendered.contains("1234 bytes"), "{rendered}");
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum CellBlock {
        Cell,
        Block,
    }

    impl CellBlock {
        const fn is_cell(self) -> bool {
            matches!(self, Self::Cell)
        }
    }

    impl From<bool> for CellBlock {
        fn from(is_cell: bool) -> Self {
            if is_cell { Self::Cell } else { Self::Block }
        }
    }

    fn assert_block_renders(block: &serde_json::Value, needle: &str, is_cell: CellBlock) {
        let snapshot = serde_json::json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "status": "complete", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [block],
            "context": {"rounds": []},
            "workspace": {"name": "w", "path": "/tmp"}
        });
        let mut view = crate::ViewState::default();
        if is_cell.is_cell() {
            view.toggle_cell("id:cell-0", CellDefault::Closed);
        }
        let (buffer, _) =
            super::render_snapshot_view_frame(&snapshot, 80, 24, "loom", "ayu-slate", &view);
        for y in 0..buffer.height() {
            assert!(
                unicode_width::UnicodeWidthStr::width(buffer.row_text(y).as_str())
                    <= buffer.width()
            );
        }
        assert!(
            buffer.as_text().contains(needle),
            "missing {needle}: {}",
            buffer.as_text()
        );
    }

    #[test]
    fn malformed_partial_markdown_and_long_text_render_safely() {
        use super::{FlowAlign, FlowStyle, fg, push_markdown_with_fences};
        let theme = crate::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .unwrap_or_else(|_| panic!("theme"))
            .clone();
        let base = fg(&theme, "text");
        let fence = char::from(96).to_string().repeat(3);
        let source = format!(
            "intro\n\n{fence}rust\nfn main() {{\n    let x = 1;\n\n## no close\n| a | b |\n|---|---|\n| 1 | 2 |"
        );
        let mut flow = Vec::new();
        push_markdown_with_fences(
            &mut flow,
            &source,
            &theme,
            40,
            FlowStyle {
                base,
                bg: None,
                align: FlowAlign::Left,
            },
            StripMarkers::Keep,
        );
        assert!(flow.iter().any(|line| line.text.contains("rust")));
        assert!(flow.iter().any(|line| line.text.contains("fn main")));
        assert!(
            flow.iter()
                .any(|line| line.text.starts_with("    let x = 1;")),
            "fenced code must preserve leading whitespace"
        );
        let long = "x".repeat(500);
        let mut long_flow = Vec::new();
        push_markdown_with_fences(
            &mut long_flow,
            &long,
            &theme,
            30,
            FlowStyle {
                base,
                bg: None,
                align: FlowAlign::Left,
            },
            StripMarkers::Keep,
        );
        assert!(long_flow.len() > 1);
        assert!(
            long_flow
                .iter()
                .all(|line| unicode_width::UnicodeWidthStr::width(line.text.as_str()) <= 30)
        );
        for (block, needle) in [
            (
                serde_json::json!({"type": "say", "id": "m", "say_kind": "math", "title": "", "text": "x^2 + y^2 = z^2"}),
                "x^2",
            ),
            (
                serde_json::json!({"type": "say", "id": "d", "say_kind": "diagram", "title": "", "text": "a -> b", "labels": ["a", "b"]}),
                "[diagram]",
            ),
            (
                serde_json::json!({"type": "say", "id": "c", "say_kind": "code", "title": "source", "text": "fn f() {}"}),
                "source",
            ),
            (
                serde_json::json!({"type": "cell", "id": "cell-0", "n": 0, "code": "print(1)", "state": "ok", "stdout": "1", "result": "", "annotations": []}),
                "print(1)",
            ),
        ] {
            let is_cell = block.get("type").and_then(serde_json::Value::as_str) == Some("cell");
            assert_block_renders(&block, needle, CellBlock::from(is_cell));
        }
        let snapshot = serde_json::json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "status": "complete", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [{"type": "say", "id": "say-1", "say_kind": "markdown", "title": "", "text": format!("你好世界🙂 **bold**\n\n{}", "a".repeat(200))}],
            "context": {"rounds": []},
            "workspace": {"name": "w", "path": "/tmp"}
        });
        let view = crate::ViewState::default();
        for width in [60usize, 80, 120] {
            let (buffer, _) =
                super::render_snapshot_view_frame(&snapshot, width, 30, "loom", "ayu-slate", &view);
            for y in 0..buffer.height() {
                assert!(
                    unicode_width::UnicodeWidthStr::width(buffer.row_text(y).as_str())
                        <= buffer.width()
                );
            }
        }
    }

    #[test]
    fn markdown_constructs_render_headings_quotes_rules_lists_and_inline_styles() {
        use super::{FlowAlign, FlowStyle, fg, push_markdown_with_fences};
        let theme = crate::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .unwrap_or_else(|_| panic!("theme"))
            .clone();
        let base = fg(&theme, "text");
        let source = "# Head\n\n> quote\n\n---\n\n1. ordered\n- [ ] task\n\n**bold** [link](https://x) {0}code{0}";
        let source = source.replace("{0}", &char::from(96).to_string());
        let mut flow = Vec::new();
        push_markdown_with_fences(
            &mut flow,
            &source,
            &theme,
            60,
            FlowStyle {
                base,
                bg: None,
                align: FlowAlign::Left,
            },
            StripMarkers::Keep,
        );
        let joined = flow
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("Head"));
        assert!(joined.contains("│ quote"));
        assert!(joined.contains("─"));
        assert!(joined.contains("1. ordered"));
        assert!(joined.contains("• task"));
        assert!(joined.contains("bold"));
        assert!(joined.contains("(https://x)"));
        assert!(joined.contains("code"));
    }
    #[test]
    fn attachment_preview_modal_renders_bounded_cell_safe_lines() {
        use super::ViewState;
        use serde_json::json;
        let snapshot = json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "status": "complete", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [],
            "context": {"rounds": []}
        });
        let view = ViewState {
            modal: Some(String::from("attachment_preview")),
            attachment_preview: vec![
                String::from("shot.png · image · image/png"),
                String::from("Will send exactly 123 bytes (123 fetched)"),
                String::from("Dimensions: 800x600"),
                String::from("Cell-safe PNG preview (source 800x600, bounded 36x12):"),
                String::from(" ░▒▓█"),
            ],
            ..ViewState::default()
        };
        let (buffer, _) =
            super::render_snapshot_view_frame(&snapshot, 80, 24, "loom", "ayu-slate", &view);
        let rendered = (0..buffer.height())
            .map(|y| buffer.row_text(y))
            .collect::<Vec<_>>()
            .join(
                "
",
            );
        assert!(rendered.contains("Attachment preview"), "{rendered}");
        assert!(
            rendered.contains("Will send exactly 123 bytes"),
            "{rendered}"
        );
        assert!(rendered.contains("Cell-safe PNG preview"), "{rendered}");
        assert!(rendered.contains("░▒▓█"), "{rendered}");
    }
    #[test]
    fn incremental_streaming_matches_a_fresh_full_render() {
        use super::{ViewState, render_snapshot_view_frame};
        let mut snapshot = serde_json::json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "status": "complete", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [
                {"type": "user", "id": "u", "text": "Start"},
                {"type": "say", "id": "say-1", "say_kind": "markdown", "title": "", "text": "first **answer**"},
                {"type": "cell", "id": "cell-1", "n": 1, "code": "print('one')", "state": "ok", "stdout": "one\n", "result": "", "annotations": []},
                {"type": "say", "id": "say-2", "say_kind": "markdown", "title": "", "text": "streaming"}
            ],
            "context": {"rounds": []}
        });
        let mut view = ViewState {
            render_generation: Some(1),
            ..ViewState::default()
        };
        let first = render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view)
            .0
            .as_text();
        assert!(first.contains("streaming"));

        // Suffix update: only the last block changes.
        snapshot["transcript"][3]["text"] = serde_json::json!("streaming continued");
        view.render_generation = Some(2);
        let streamed = render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view)
            .0
            .as_text();
        let fresh = render_snapshot_view_frame(
            &snapshot,
            100,
            30,
            "loom",
            "ayu-slate",
            &ViewState::default(),
        )
        .0
        .as_text();
        assert_eq!(
            streamed, fresh,
            "incremental suffix must match a cold render"
        );

        // Rewind/removal in the middle must discard the stale suffix too.
        snapshot["transcript"]
            .as_array_mut()
            .unwrap_or_else(|| panic!("unexpected None"))
            .truncate(2);
        snapshot["transcript"][1]["text"] = serde_json::json!("rewritten **answer**");
        view.render_generation = Some(3);
        let rewound = render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view)
            .0
            .as_text();
        let fresh = render_snapshot_view_frame(
            &snapshot,
            100,
            30,
            "loom",
            "ayu-slate",
            &ViewState::default(),
        )
        .0
        .as_text();
        assert_eq!(rewound, fresh, "rewind must match a cold render");
    }

    #[test]
    fn prepended_transcript_page_reuses_the_cached_document_and_matches_a_fresh_render() {
        use super::{ViewState, render_snapshot_view_frame};
        let make_block = |index: usize| {
            serde_json::json!({
                "type": "say",
                "id": format!("say-{index}"),
                "say_kind": "markdown",
                "title": "",
                "text": format!("**answer** {index}\n\nsecond paragraph {index}")
            })
        };
        let mut blocks: Vec<serde_json::Value> = (4..8).map(make_block).collect();
        let mut snapshot = serde_json::json!({
            "status": "streaming",
            "session": {"id": "s", "title": "s", "status": "streaming", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript_windowed": true,
            "transcript_start": 4,
            "transcript_total": 8,
            "transcript": blocks,
            "terminals": [{"id": "main", "state": "idle", "unread": 0, "purpose": "main", "events": []}],
            "context": {"rounds": []}
        });
        let mut view = ViewState {
            render_generation: Some(1),
            ..ViewState::default()
        };
        let first = render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view)
            .0
            .as_text();
        assert!(first.contains("second paragraph 4"));

        // Prepend an older page: start moves 4 -> 0 with four more blocks while
        // the previously loaded blocks stay identical.
        let mut newer: Vec<serde_json::Value> = (0..4).map(make_block).collect();
        newer.append(&mut blocks);
        blocks = newer;
        snapshot["transcript"] = serde_json::json!(blocks);
        snapshot["transcript_start"] = serde_json::json!(0);
        snapshot["transcript_total"] = serde_json::json!(8);
        view.render_generation = Some(2);
        let prepended = render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view)
            .0
            .as_text();
        let fresh_view = ViewState {
            render_generation: None,
            ..ViewState::default()
        };
        let fresh =
            render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &fresh_view)
                .0
                .as_text();
        assert_eq!(
            prepended, fresh,
            "prepended incremental render must match a cold render"
        );
        assert!(prepended.contains("second paragraph 7"));
    }

    #[test]
    fn head_trimmed_windowed_transcript_reuses_cache_and_matches_a_fresh_render() {
        use super::{ViewState, render_snapshot_view_frame};
        let mut snapshot = serde_json::json!({
            "status": "streaming",
            "session": {"id": "s", "title": "s", "status": "streaming", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript_windowed": true,
            "transcript_start": 10,
            "transcript_total": 14,
            "transcript": [
                {"type": "user", "id": "u-10", "text": "question ten"},
                {"type": "say", "id": "say-11", "say_kind": "markdown", "title": "", "text": "**answer** eleven"},
                {"type": "say", "id": "say-12", "say_kind": "markdown", "title": "", "text": "streaming twelve"},
                {"type": "say", "id": "say-13", "say_kind": "markdown", "title": "", "text": "thirteen"}
            ],
            "context": {"rounds": []}
        });
        let mut view = ViewState {
            render_generation: Some(1),
            ..ViewState::default()
        };
        let first = render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view)
            .0
            .as_text();
        assert!(first.contains("thirteen"));

        // Trim the head block (transcript_start 10 -> 11) and append a new
        // block: the cached suffix must stay valid and match a cold render.
        let blocks = snapshot["transcript"]
            .as_array_mut()
            .unwrap_or_else(|| panic!("transcript"));
        blocks.remove(0);
        blocks.push(serde_json::json!({
            "type": "say", "id": "say-14", "say_kind": "markdown", "title": "",
            "text": "new **fourteen**"
        }));
        snapshot["transcript_start"] = serde_json::json!(11);
        snapshot["transcript_total"] = serde_json::json!(15);
        view.render_generation = Some(2);
        let trimmed = render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view)
            .0
            .as_text();
        let fresh_view = ViewState {
            render_generation: None,
            ..ViewState::default()
        };
        let fresh =
            render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &fresh_view)
                .0
                .as_text();
        assert_eq!(
            trimmed, fresh,
            "head-trimmed incremental render must match a cold render"
        );
    }

    #[test]
    fn markdown_blocks_are_cached_until_streamed_text_changes() {
        use super::ViewState;
        let snapshot = serde_json::json!({
            "status": "streaming",
            "session": {"id": "s", "title": "s", "status": "streaming", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [{"type": "say", "id": "delta-1", "say_kind": "markdown", "title": "", "text": "hello **world**"}],
            "context": {"rounds": []}
        });
        let view = ViewState::default();
        let (first, _) =
            super::render_snapshot_view_frame(&snapshot, 80, 24, "loom", "ayu-slate", &view);
        assert!(first.as_text().contains("hello"));
        let cached = view.markdown_cache.borrow().len();
        assert!(
            cached >= 1,
            "rendered markdown block must populate the cache"
        );
        let (second, _) =
            super::render_snapshot_view_frame(&snapshot, 80, 24, "loom", "ayu-slate", &view);
        assert_eq!(first.as_text(), second.as_text());
        let mut changed = snapshot;
        changed["transcript"][0]["text"] = serde_json::json!("hello final text");
        let (third, _) =
            super::render_snapshot_view_frame(&changed, 80, 24, "loom", "ayu-slate", &view);
        assert!(third.as_text().contains("final text"));
        assert!(view.markdown_cache.borrow().len() >= 2);
    }

    #[test]
    fn markdown_cache_bounds_entries_and_oversized_blocks() {
        use super::{FlowLine, MarkdownCache};
        let style = crate::buffer::Style::default();
        let mut cache = MarkdownCache::default();
        for key in 0..MarkdownCache::MAX_ENTRIES {
            cache.insert(key as u64, vec![FlowLine::plain("x".repeat(16), style)]);
        }
        assert_eq!(cache.len(), MarkdownCache::MAX_ENTRIES);
        assert!(cache.bytes <= MarkdownCache::MAX_BYTES);
        cache.insert(9999, vec![FlowLine::plain("y".repeat(8), style)]);
        assert!(cache.get(9999).is_some());
        assert!(cache.get(0).is_none());
        assert!(cache.len() <= MarkdownCache::MAX_ENTRIES);
        let oversized = FlowLine::plain("z".repeat(MarkdownCache::MAX_BYTES + 1), style);
        cache.insert(10000, vec![oversized]);
        assert!(cache.get(10000).is_none());
        assert!(cache.bytes <= MarkdownCache::MAX_BYTES);
    }

    #[test]
    fn case_insensitive_search_handles_ascii_and_unicode() {
        assert!(super::contains_case_insensitive("Paragraph", "paragraph"));
        assert!(super::contains_case_insensitive(
            "\u{00b7} Paragraph text",
            "paragraph"
        ));
        assert!(super::contains_case_insensitive(
            "\u{00c9}CLAIR",
            "\u{00e9}clair"
        ));
        assert!(!super::contains_case_insensitive("plain", "absent"));
    }

    #[test]
    fn selection_copy_survives_streaming_append_and_resize() {
        use super::{TextPoint, TextSelection, ViewState, selected_text};
        let snapshot = serde_json::json!({
            "status": "streaming",
            "session": {"id": "s", "title": "s", "status": "streaming", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [{"type": "say", "id": "delta-1", "say_kind": "markdown", "title": "", "text": "alpha βeta 東京 🙂"}],
            "context": {"rounds": []}
        });
        let view = ViewState::default();
        let (buffer, _) =
            super::render_snapshot_view_frame(&snapshot, 80, 24, "loom", "ayu-slate", &view);
        let row = (0..buffer.height())
            .find(|y| buffer.row_text(*y).contains("alpha"))
            .unwrap_or_else(|| panic!("rendered row"));
        let text_row = buffer.row_text(row);
        let x = text_row
            .find("alpha")
            .unwrap_or_else(|| panic!("alpha position"));
        let selection = TextSelection {
            anchor: TextPoint { x, y: row },
            focus: TextPoint {
                x: x + "alpha".len(),
                y: row,
            },
        };
        assert!(selected_text(&buffer, selection).contains("alpha"));
        let mut streamed = snapshot;
        streamed["transcript"][0]["text"] =
            serde_json::json!("alpha βeta 東京 🙂 appended streaming text");
        let (streamed_buffer, _) =
            super::render_snapshot_view_frame(&streamed, 80, 24, "loom", "ayu-slate", &view);
        assert!(selected_text(&streamed_buffer, selection).contains("alpha"));
        let (resized, _) =
            super::render_snapshot_view_frame(&streamed, 60, 24, "loom", "ayu-slate", &view);
        let row = (0..resized.height())
            .find(|y| resized.row_text(*y).contains("alpha"))
            .unwrap_or_else(|| panic!("resized row"));
        let text_row = resized.row_text(row);
        let x = text_row
            .find("alpha")
            .unwrap_or_else(|| panic!("alpha position"));
        let selection = TextSelection {
            anchor: TextPoint { x, y: row },
            focus: TextPoint {
                x: x + "alpha".len(),
                y: row,
            },
        };
        assert_eq!(selected_text(&resized, selection), "alpha");
    }

    #[test]
    fn permission_blocks_render_after_cells_even_when_cells_arrive_later() {
        use super::render_snapshot_view_frame;
        use crate::ViewState;
        let snapshot = serde_json::json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "status": "complete", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [
                {"type": "cell", "n": 1, "code": "first = 1", "state": "ok", "stdout": "", "result": "", "duration": "1 ms"},
                {"type": "permission", "id": "perm_1", "action": "fs.write", "resource": "a.txt", "ask": "Allow fs.write on a.txt?", "state": "pending"},
                {"type": "cell", "n": 2, "code": "second = 2", "state": "ok", "stdout": "", "result": "", "duration": "1 ms"}
            ],
            "context": {"rounds": []},
            "workspace": {"name": "w", "path": "/tmp"}
        });
        let view = ViewState::default();
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let text = buffer.as_text();
        let first = text
            .find("REPL cell 1")
            .unwrap_or_else(|| panic!("first cell rendered"));
        let second = text
            .find("REPL cell 2")
            .unwrap_or_else(|| panic!("later cell rendered"));
        let permission = text
            .find("Permission pending")
            .unwrap_or_else(|| panic!("permission rendered"));
        assert!(
            first < second && second < permission,
            "permission must render after later cells: first={first} second={second} permission={permission}\n{text}"
        );
    }

    #[test]
    fn answered_permission_blocks_are_not_displayed() {
        use super::render_snapshot_view_frame;
        use crate::ViewState;
        let snapshot = serde_json::json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "status": "complete", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "transcript": [
                {"type": "permission", "id": "perm_ok", "action": "fs.write", "resource": "a.txt", "ask": "Allow fs.write on a.txt?", "state": "approved"},
                {"type": "permission", "id": "perm_no", "action": "fs.write", "resource": "b.txt", "ask": "Allow fs.write on b.txt?", "state": "denied"}
            ],
            "context": {"rounds": []},
            "workspace": {"name": "w", "path": "/tmp"}
        });
        let view = ViewState::default();
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let text = buffer.as_text();
        assert!(!text.contains("Permission approved"), "{text}");
        assert!(!text.contains("Permission denied"), "{text}");
        assert!(!text.contains("Allow fs.write"), "{text}");
    }
}

#[cfg(test)]
mod session_tab_tests {
    use super::*;
    use crate::custom::UiCatalogs;
    use serde_json::json;

    fn tab_session(id: &str, title: &str, active: TabActive) -> Value {
        json!({
            "id": id,
            "title": title,
            "status": if active.is_active() { "permission" } else { "complete" },
            "cells": 4,
            "active": active.is_active(),
            "updated_at": 7,
            "branch": "review/stream",
            "model": "deepseek-flash",
            "agent": "implementer",
            "workspace": "/workspace/replen",
            "context": {
                "used": 53760,
                "window": 1_048_576,
                "percent": 5,
                "measured": true
            }
        })
    }

    fn rich_snapshot() -> Value {
        let long_title = "Review parser patch across every streaming boundary and report stale annotations safely";
        json!({
            "status": "permission",
            "session": {"id": "sess_review", "title": long_title, "status": "permission"},
            "open_sessions": [
                tab_session("sess_parser", "Fix streamed parser", TabActive::Inactive),
                tab_session("sess_review", long_title, TabActive::Active),
                tab_session("sess_flaky", "Investigate flaky test", TabActive::Inactive),
                tab_session("sess_audit", "Audit symbols", TabActive::Inactive)
            ],
            "sessions": [
                tab_session("sess_parser", "Fix streamed parser", TabActive::Inactive),
                tab_session("sess_review", long_title, TabActive::Active),
                tab_session("sess_flaky", "Investigate flaky test", TabActive::Inactive),
                tab_session("sess_audit", "Audit symbols", TabActive::Inactive)
            ],
            "transcript": [],
            "context": {"used": 53760, "window": 1_048_576, "percent": 5, "measured": true, "rounds": []},
            "workspace": {"name": "replen", "path": "/workspace/replen"}
        })
    }

    #[test]
    fn fixed_width_tab_layout_keeps_positions_until_overflow() {
        let spec = SessionTabsSpec::default();
        let items: Vec<Value> = (0..10)
            .map(|index| {
                tab_session(
                    &format!("s{index}"),
                    &format!("Session {index}"),
                    TabActive::from(index == 0),
                )
            })
            .collect();
        let (before, after, start, slots) = session_tab_layout(&items, Some(0), 160, &spec, 0);
        assert_eq!(before, 0);
        assert_eq!(after, 10 - slots.len());
        assert_eq!(start, 0);
        assert!(
            slots.len() >= 6,
            "wide terminal must show most tabs: {slots:?}"
        );
        let first: Vec<usize> = slots.iter().map(|(index, _)| *index).collect();
        assert!(slots.iter().all(|(_, width)| *width == spec.width));
        let (_, _, next_start, next_slots) = session_tab_layout(&items, Some(1), 160, &spec, start);
        assert_eq!(next_start, 0, "selection inside the window must not scroll");
        assert_eq!(
            next_slots
                .iter()
                .map(|(index, _)| *index)
                .collect::<Vec<_>>(),
            first,
            "selection must not reorder or resize fixed tabs"
        );

        let (_, _, overflow_start, overflow_slots) =
            session_tab_layout(&items, Some(9), 100, &spec, 0);
        assert!(overflow_start > 0, "last tab must scroll into view");
        assert!(overflow_slots.iter().any(|(index, _)| *index == 9));
        assert!(
            overflow_slots.iter().all(|(_, width)| *width == spec.width),
            "every cell keeps the configured fixed width"
        );
        let mut present: Vec<usize> = overflow_slots.iter().map(|(index, _)| *index).collect();
        let sorted = {
            let mut copy = present.clone();
            copy.sort_unstable();
            copy
        };
        assert_eq!(present, sorted, "canonical presentation order preserved");
        assert_eq!(
            overflow_slots
                .iter()
                .map(|(index, _)| *index)
                .collect::<Vec<_>>(),
            present
        );
        present.sort_unstable();
        assert_eq!(
            present,
            (overflow_start..overflow_start + overflow_slots.len()).collect::<Vec<_>>()
        );

        let centered = SessionTabsSpec {
            selection: crate::custom::SessionTabSelection::Center,
            ..spec
        };
        let (_, _, center_start, center_slots) =
            session_tab_layout(&items, Some(6), 100, &centered, 0);
        assert!(
            center_start > 0,
            "center selection scrolls toward the active tab"
        );
        assert!(
            center_slots.iter().any(|(index, _)| *index == 6),
            "active tab stays visible with centered selection"
        );
    }

    #[test]
    fn hover_card_shows_full_wrapped_title_and_rich_fields() {
        let snapshot = rich_snapshot();
        let view = ViewState {
            hovered: Some(String::from("session:sess_review")),
            ..ViewState::default()
        };
        let (buffer, _regions) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let text = buffer.as_text();
        let title = snapshot["open_sessions"][1]["title"]
            .as_str()
            .unwrap_or_else(|| panic!("title"));
        let inner_w = view.session_tabs.hover_card.max_width.clamp(24, 80) - 4;
        for line in crate::paint::wrap(title, inner_w) {
            let line = line.trim_end();
            assert!(!line.is_empty(), "wrapped title line must be non-empty");
            assert!(
                text.contains(line),
                "full wrapped title line missing: {line:?}\n{text}"
            );
        }
        for needle in [
            "id: sess_review",
            "status: permission",
            "workspace: /workspace/replen",
            "branch: review/stream",
            "model: deepseek-flash",
            "agent: implementer",
            "cells: 4",
            "context: 53760 / 1048576 tokens (5%)",
        ] {
            assert!(
                text.contains(needle),
                "rich hover field missing: {needle}\n{text}"
            );
        }
        for y in 0..buffer.height() {
            assert!(
                width_of_text(&buffer.row_text(y)) <= buffer.width(),
                "row {y} overflowed the terminal"
            );
        }
    }

    #[test]
    fn plugin_document_override_changes_tabs_and_hides_or_resizes_hover_card() {
        let snapshot = rich_snapshot();
        let mut catalogs = UiCatalogs::bundled();
        catalogs
            .apply_plugin_control(&json!({
                "session_tabs": {
                    "width": 18,
                    "title_template": "{index} {title}",
                    "order": "reverse",
                    "hover_card": false
                }
            }))
            .unwrap_or_else(|_| panic!("override"));
        let mut view = ViewState {
            session_tabs: catalogs.session_tabs.clone(),
            hovered: Some(String::from("session:sess_review")),
            ..ViewState::default()
        };
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 140, 36, "loom", "ayu-slate", &view);
        let text = buffer.as_text();
        assert!(
            text.contains("4 Audit symbols"),
            "reverse order and template: {text}"
        );
        let row = buffer.row_text(view.style_spec.header_height());
        let first = row
            .find("4 Audit symbols")
            .unwrap_or_else(|| panic!("reverse first tab"));
        let last = row
            .find("1 Fix streamed")
            .unwrap_or_else(|| panic!("reverse last tab"));
        assert!(
            first < last,
            "reverse presentation order must show last first: {row}"
        );
        assert!(
            !text.contains("branch:"),
            "hidden hover card must not render fields: {text}"
        );

        catalogs
            .apply_plugin_control(&json!({
                "session_tabs": {
                    "hover_card": {"max_width": 32, "fields": ["id"]}
                }
            }))
            .unwrap_or_else(|_| panic!("card override"));
        view.session_tabs = catalogs.session_tabs;
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let text = buffer.as_text();
        assert!(text.contains("id: sess_review"), "{text}");
        assert!(
            !text.contains("branch:"),
            "unlisted field must be hidden: {text}"
        );
        let top = format!("+{}+", "-".repeat(30));
        assert!(
            text.contains(&top),
            "max_width 32 must draw a 30-column rule: {text}"
        );
    }

    #[test]
    fn hover_card_clamps_inside_narrow_terminal_bounds() {
        let snapshot = rich_snapshot();
        let view = ViewState {
            hovered: Some(String::from("session:sess_parser")),
            ..ViewState::default()
        };
        let (buffer, _) = render_snapshot_view_frame(&snapshot, 64, 20, "loom", "ayu-slate", &view);
        let text = buffer.as_text();
        assert!(text.contains("id: sess_parser"), "{text}");
        for y in 0..buffer.height() {
            let row = buffer.row_text(y);
            assert!(
                width_of_text(&row) <= buffer.width(),
                "card row {y} escaped terminal width"
            );
        }
    }
    #[test]
    fn region_catalog_has_default_and_override_output_for_every_region() {
        let default =
            replen_ui::regions::default_document().unwrap_or_else(|_| panic!("default regions"));
        for spec in replen_ui::regions::DISPLAYED_REGIONS {
            assert!(default.root.find(spec.id).is_some(), "missing {}", spec.id);
        }
        let snapshot = json!({
            "status": "idle",
            "session": {"id": "s1", "title": "Region session", "status": "idle", "model": "m", "agent": "build"},
            "sessions": [{"id": "s1", "title": "Region session", "active": true}],
            "open_sessions": [{"id": "s1", "title": "Region session", "status": "idle", "active": true}],
            "transcript": [{"type": "say", "id": "m1", "say_kind": "text", "title": "", "text": "hello"}],
            "context": {"rounds": []},
            "workspace": {"name": "replen", "path": "/workspace/replen"}
        });
        for (index, spec) in replen_ui::regions::DISPLAYED_REGIONS.iter().enumerate() {
            let marker = format!("REGIONMARK{index}");
            let nodes = json!([{
                "id": spec.id,
                "kind": "stack",
                "title": marker,
                "text": marker,
                "fallback": marker
            }]);
            let overlay = replen_ui::regions::overlay_from_nodes(&nodes)
                .unwrap_or_else(|_| panic!("overlay"));
            let view = ViewState {
                region_overlay: Some(overlay),
                ..ViewState::default()
            };
            let buffer = render_snapshot_view(&snapshot, 120, 36, "loom", "ayu-slate", &view);
            let text = buffer.as_text();
            assert!(
                text.contains(&marker),
                "region {} replacement did not change output",
                spec.id
            );
        }
        let append = replen_ui::regions::overlay_from_nodes(&json!([{
            "id": "plugin.extra_region",
            "kind": "text",
            "text": "APPENDEDREGIONMARK",
            "fallback": "append"
        }]))
        .unwrap_or_else(|_| panic!("append overlay"));
        let view = ViewState {
            region_overlay: Some(append),
            ..ViewState::default()
        };
        let buffer = render_snapshot_view(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        assert!(buffer.as_text().contains("APPENDEDREGIONMARK"));
    }

    #[test]
    fn region_overlay_control_rejects_protected_and_invalid_documents_atomically() {
        let mut catalogs = UiCatalogs::bundled();
        // The host draws its default regions itself; a plugin overlay is optional
        // and must not double-draw the default document.
        assert_eq!(catalogs.region_overlay, None);
        let default_document = replen_ui::regions::default_document()
            .unwrap_or_else(|_| panic!("default region document"));
        let default_merge = replen_ui::regions::merge_overlay(&default_document)
            .unwrap_or_else(|_| panic!("default"));
        assert_eq!(
            default_merge.replaced.len(),
            replen_ui::regions::DISPLAYED_REGIONS.len()
        );
        assert_eq!(default_merge.appended.len(), 0);
        assert_eq!(default_merge.document, default_document);
        let error = catalogs
            .apply_plugin_control(&json!({
                "regions": [{"id": "permission.prompt", "kind": "modal", "text": "claimed"}]
            }))
            .err()
            .unwrap_or_else(|| panic!("protected region must be refused"));
        assert!(error.contains("protected"), "{error}");
        assert_eq!(catalogs.region_overlay, None);
        let error = catalogs
            .apply_plugin_control(&json!({
                "regions": [{"id": "header", "kind": "script", "text": "bad"}]
            }))
            .err()
            .unwrap_or_else(|| panic!("unknown intrinsic refused"));
        assert!(
            error.contains("invalid intrinsic") || error.contains("unknown"),
            "{error}"
        );
        assert_eq!(catalogs.region_overlay, None);
        catalogs
            .apply_plugin_control(&json!({
                "regions": [{"id": "header", "kind": "box", "text": "Plugin header override"}]
            }))
            .unwrap_or_else(|_| panic!("valid region control"));
        assert!(catalogs.region_overlay.is_some());
        assert_eq!(catalogs.session_tabs, super::SessionTabsSpec::default());
    }

    #[test]
    fn default_plugin_region_document_is_not_drawn_twice() {
        let snapshot = rich_snapshot();
        let mut view = ViewState::default();
        let mut catalogs = UiCatalogs::bundled();
        catalogs
            .apply_plugin_control(&json!({
                "regions": [{
                    "id": "header",
                    "kind": "box",
                    "title": "Header",
                    "text": "Header region",
                    "fallback": "Header"
                }]
            }))
            .unwrap_or_else(|_| panic!("default header region"));
        view.region_overlay = catalogs.region_overlay.clone();
        assert!(
            super::region_overlay_entries(&snapshot, &view).is_empty(),
            "default plugin region must not double-draw the host header"
        );
        catalogs
            .apply_plugin_control(&json!({
                "regions": [{
                    "id": "header",
                    "kind": "box",
                    "title": "Header",
                    "text": "Custom header",
                    "fallback": "Header"
                }]
            }))
            .unwrap_or_else(|_| panic!("custom header region"));
        view.region_overlay = catalogs.region_overlay.clone();
        let entries = super::region_overlay_entries(&snapshot, &view);
        assert!(
            entries
                .iter()
                .any(|(id, text)| id == "header" && text == "Custom header"),
            "custom plugin region must still draw: {entries:?}"
        );
    }
    #[test]
    fn custom_pane_canvas_and_scene_render_and_unsupported_falls_back() {
        let mut view = ViewState {
            style_spec: crate::style::StyleCatalog::bundled()
                .get("pulse")
                .cloned()
                .unwrap_or_default(),
            ..ViewState::default()
        };
        view.switch_plugin_tab("plugins");
        let base = json!({
            "status": "idle",
            "session": {"id": "s1", "title": "Pane session", "status": "idle", "model": "m", "agent": "build", "branch": "main"},
            "sessions": [{"id": "s1", "title": "Pane session", "active": true}],
            "open_sessions": [{"id": "s1", "title": "Pane session", "status": "idle", "active": true}],
            "transcript": [{"type": "say", "id": "m1", "say_kind": "text", "title": "", "text": "hello"}],
            "context": {"rounds": []},
            "workspace": {"name": "replen", "path": "/workspace/replen"}
        });
        let mut canvas = base.clone();
        canvas["plugin_pane"] = json!({
            "custom_pane": {
                "schema_version": 1,
                "id": "sample.chart",
                "title": "Activity chart",
                "targets": ["tui", "web", "gui"],
                "actions": ["focus", "toggle"],
                "update_rate_hz": 5,
                "max_width": 24,
                "max_height": 10,
                "fallback": "Chart fallback",
                "render": {"kind": "canvas", "width": 8, "height": 3, "rows": ["  ▃  ▅  ", "  █  █  ", "▁██▁██▁"]}
            }
        });
        let rendered = render_snapshot_view(&canvas, 120, 36, "loom", "ayu-slate", &view).as_text();
        assert!(rendered.contains("Activity chart"), "{rendered}");
        assert!(rendered.contains("▁██▁██▁"), "{rendered}");

        let mut scene = base.clone();
        scene["plugin_pane"] = json!({
            "custom_pane": {
                "schema_version": 1,
                "id": "sample.scene",
                "title": "Scene pane",
                "targets": ["tui"],
                "fallback": "Scene fallback",
                "max_width": 16,
                "max_height": 6,
                "render": {"kind": "scene", "primitives": [
                    {"kind": "rect", "x": 0, "y": 0, "width": 6, "height": 3},
                    {"kind": "text", "x": 1, "y": 1, "text": "75%"}
                ]}
            }
        });
        let rendered = render_snapshot_view(&scene, 120, 36, "loom", "ayu-slate", &view).as_text();
        assert!(rendered.contains("Scene pane"), "{rendered}");
        assert!(rendered.contains("75%"), "{rendered}");

        let mut fallback = base.clone();
        fallback["plugin_pane"] = json!({
            "custom_pane": {
                "schema_version": 1,
                "id": "sample.web",
                "title": "Web pane",
                "targets": ["web"],
                "fallback": "Web fallback",
                "render": {"kind": "html", "html": "<div>web</div>"}
            }
        });
        let rendered =
            render_snapshot_view(&fallback, 120, 36, "loom", "ayu-slate", &view).as_text();
        assert!(rendered.contains("Web pane"), "{rendered}");
        assert!(rendered.contains("Web fallback"), "{rendered}");

        let mut hostile = base;
        hostile["plugin_pane"] = json!({
            "custom_pane": {
                "schema_version": 1,
                "id": "sample.bad",
                "title": "Bad pane",
                "targets": ["web"],
                "fallback": "Bad fallback",
                "render": {"kind": "html", "html": "<script>alert(1)</script>"}
            }
        });
        let rendered =
            render_snapshot_view(&hostile, 120, 36, "loom", "ayu-slate", &view).as_text();
        assert!(rendered.contains("Custom pane unavailable"), "{rendered}");
        assert!(!rendered.contains("alert(1)"), "{rendered}");
    }
    #[test]
    fn plugin_security_labels_show_trust_isolation_and_capabilities() {
        let snapshot = json!({
            "plugin_projections": {
                "plugins": [
                    {
                        "name": "signed",
                        "trust_label": "signed:acme",
                        "signature": "verified",
                        "isolation": "sandbox:landlock",
                        "declared_capabilities": ["tool:register", "interceptor:register"]
                    },
                    {
                        "name": "loose",
                        "trust_label": "unsigned",
                        "signature": "unsigned",
                        "isolation": "unsandboxed",
                        "isolation_warning": "runs UNSANDBOXED"
                    }
                ]
            }
        });
        let labels = plugin_security_labels(&snapshot);
        assert_eq!(labels.len(), 2);
        assert!(labels[0].contains("trust signed:acme"), "{labels:?}");
        assert!(
            labels[0].contains("isolation sandbox:landlock"),
            "{labels:?}"
        );
        assert!(labels[0].contains("tool:register"), "{labels:?}");
        assert!(labels[1].contains("unsigned"), "{labels:?}");
        assert!(labels[1].contains("runs UNSANDBOXED"), "{labels:?}");
        assert!(plugin_footer_label(&snapshot, "signed").contains("signed:acme"));
    }
}

#[cfg(test)]
mod slash_system_tests {
    use super::{render_snapshot_view_frame, session_day_label};
    use crate::ViewState;

    fn snapshot(
        transcript: &serde_json::Value,
        plugin_commands: &serde_json::Value,
    ) -> serde_json::Value {
        serde_json::json!({
            "status": "complete",
            "session": {"id": "s", "title": "s", "status": "complete", "model": "m", "agent": "build"},
            "sessions": [{"id": "s", "title": "s", "active": true}],
            "open_sessions": [{"id": "s", "title": "s", "active": true}],
            "plugin_commands": plugin_commands,
            "transcript": transcript,
            "context": {"rounds": []},
            "workspace": {"name": "w", "path": "/tmp"}
        })
    }

    #[test]
    fn slash_menu_lists_builtin_and_plugin_commands() {
        let snapshot = snapshot(
            &serde_json::json!([]),
            &serde_json::json!([{
                "id": "replen-ui.status",
                "title": "Show status",
                "description": "Notify status",
                "contexts": ["global", "slash"],
                "slash": "/status"
            }]),
        );
        let mut view = ViewState {
            draft: String::from("/go"),
            cursor: 3,
            ..ViewState::default()
        };
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let text: String = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Commands"), "{text}");
        assert!(text.contains("/goal"), "{text}");
        view.draft = String::from("/sta");
        view.cursor = 4;
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let text: String = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("/status"), "{text}");
    }

    #[test]
    fn system_blocks_render_collapsed_and_expand() {
        let snapshot = snapshot(
            &serde_json::json!([{
                "type": "system",
                "id": "system-1",
                "system_kind": "wake",
                "title": "Harness wake",
                "summary": "1 job finished",
                "text": "The harness woke this turn: 1 job finished\nsecret detail line",
                "collapsed": true
            }]),
            &serde_json::json!([]),
        );
        let view = ViewState::default();
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let text: String = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("▸ System - Harness wake  1 job finished"),
            "{text}"
        );
        assert!(!text.contains("secret detail line"), "{text}");
        let mut expanded = ViewState::default();
        expanded.expanded_shows.insert(String::from("system-1"));
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &expanded);
        let text: String = (0..buffer.height())
            .map(|row| buffer.row_text(row))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("secret detail line"), "{text}");
    }

    #[test]
    fn user_prompt_box_starts_at_the_left_gutter() {
        let snapshot = snapshot(
            &serde_json::json!([{"type": "user", "id": "u1", "text": "Test"}]),
            &serde_json::json!([]),
        );
        let view = ViewState::default();
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let row = (0..buffer.height())
            .find(|row| buffer.row_text(*row).contains("Test"))
            .unwrap_or_else(|| panic!("user row"));
        let col = buffer
            .row_text(row)
            .find("Test")
            .unwrap_or_else(|| panic!("text col"));
        assert!(col < 45, "user prompt must not be right aligned: col {col}");
    }

    #[test]
    fn session_date_labels_are_explicit_and_undated_is_separate() {
        let day = 86_400_000;
        assert_eq!(session_day_label(0, 2 * day), "Undated");
        assert_eq!(session_day_label(day, day + 10), "Today - 1970-01-02");
        assert_eq!(session_day_label(0, day), "Undated");
        assert_eq!(session_day_label(day, 2 * day), "Yesterday - 1970-01-02");
        assert_eq!(session_day_label(day, 4 * day), "1970-01-02");
    }
}

#[cfg(test)]
mod composer_pointer_tests {
    use super::{
        composer_cursor_at, composer_input_width, composer_rect, layout_composer_draft,
        render_snapshot_view_frame, solid,
    };
    use crate::ViewState;
    use crate::custom::UiCatalogs;
    use crate::options::CursorClamp;
    use crate::style::StyleSpec;
    use serde_json::json;

    fn conversation_view(style: &str) -> ViewState {
        ViewState {
            style_spec: StyleSpec::builtin(style).unwrap_or_else(|| panic!("style")),
            ..ViewState::default()
        }
    }

    #[test]
    fn composer_pointer_maps_sidebar_offset_and_wrapped_rows() {
        let mut view = conversation_view("loom");
        let initial = composer_rect(&view.style_spec, &view, 120, 36)
            .unwrap_or_else(|| panic!("composer rect"));
        let input_w = composer_input_width(&view.style_spec, initial.w).max(1);
        view.draft = "abcdefghij".repeat((input_w / 4) + 4);
        view.cursor = 0;
        let rect = composer_rect(&view.style_spec, &view, 120, 36)
            .unwrap_or_else(|| panic!("composer rect"));
        assert!(rect.x >= 28, "sidebar must offset the composer");
        let input_x = rect.x + 4;
        let first_y = rect.y + 1;
        let cursor =
            composer_cursor_at(&view, input_x + 5, first_y, 120, 36, CursorClamp::Unclamped)
                .unwrap_or_else(|| panic!("click on first row"));
        assert_eq!(cursor, 5);
        let wrapped =
            composer_cursor_at(&view, input_x, first_y + 1, 120, 36, CursorClamp::Unclamped)
                .unwrap_or_else(|| panic!("click on wrapped row"));
        let layout = layout_composer_draft(&view.draft, view.cursor, input_w);
        assert_eq!(
            wrapped, layout.line_starts[1],
            "wrapped row must map to its exact draft offset"
        );
        assert_eq!(
            composer_cursor_at(
                &view,
                input_x,
                first_y.saturating_sub(4),
                120,
                36,
                CursorClamp::Clamped,
            ),
            Some(0)
        );
        assert_eq!(
            composer_cursor_at(&view, input_x, first_y + 40, 120, 36, CursorClamp::Clamped,),
            Some(view.draft.chars().count())
        );
    }

    #[test]
    fn composer_selection_highlight_paints_selected_cells() {
        let mut view = conversation_view("loom");
        view.draft = String::from("hello world");
        view.cursor = 5;
        view.caret_on = false;
        view.draft_selection = Some((0, 5));
        let snapshot = json!({
            "status": "idle",
            "transcript": [],
            "workspace": {"name": "w", "path": "/tmp"}
        });
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let rect = composer_rect(&view.style_spec, &view, 120, 36)
            .unwrap_or_else(|| panic!("composer rect"));
        let input_x = rect.x + 4;
        let row = rect.y + 1;
        let theme = UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .unwrap_or_else(|_| panic!("theme"))
            .clone();
        let selected = solid(&theme, "selection", "text");
        for offset in 0..5 {
            let cell = buffer
                .cell(input_x + offset, row)
                .unwrap_or_else(|| panic!("cell"));
            assert_eq!(
                cell.style, selected,
                "selected cell {offset} must use selection colours"
            );
        }
        let unselected = buffer
            .cell(input_x + 5, row)
            .unwrap_or_else(|| panic!("cell"));
        assert_ne!(unselected.style, selected);
    }
}

#[cfg(test)]
mod improvement_tests {
    use super::{
        PixelProtocol, budget_money_label_in, budget_summary_in, composer_preview_rows_for,
        context_percent_value, context_usage_label, context_usage_summary, context_window_for,
        layout_composer_draft, subagent_cost_label,
    };
    use serde_json::json;

    #[test]
    fn context_usage_falls_back_to_model_provider_window() {
        let snapshot = json!({
            "session": {"model": "deepseek-v4.1-flash-1214"},
            "context": {"used": 53760, "window": 0, "percent": 5},
            "models": [
                {"id": "other", "context": 128_000, "current": false},
                {"id": "deepseek-v4.1-flash-1214", "context": 1_048_576, "current": true}
            ]
        });
        assert_eq!(context_usage_label(&snapshot), "53.8k/1.0M (5%)");
    }

    #[test]
    fn context_window_resolves_nested_provider_models_and_prefixes() {
        let snapshot = json!({
            "session": {"model": "deepseek-v4.1-flash-1214"},
            "providers": [
                {"id": "other", "models": [{"id": "other", "context": 65536}]},
                {"id": "vendor", "models": [
                    {"id": "vendor/deepseek-v4.1-flash-1214", "limits": {"context": 262_144}}
                ]}
            ]
        });
        let context = json!({"used": 131_072, "window": 0, "percent": 0});
        assert_eq!(context_window_for(&snapshot, &context, None), Some(262_144));
        assert_eq!(
            context_usage_summary(&snapshot, &context, None).as_deref(),
            Some("131.1k/262.1k (0%)")
        );
        assert_eq!(context_percent_value(&snapshot, &context, None), Some(0));
    }

    #[test]
    fn context_usage_supports_single_model_and_nested_context_object() {
        let snapshot = json!({
            "session": {"model": "m"},
            "context": {"used": 64000},
            "models": [{"id": "m", "context": {"window": 128_000}}]
        });
        assert_eq!(context_usage_label(&snapshot), "64.0k/128.0k (50%)");
        let single = json!({"models": [{"id": "only", "context_window": 32000}]});
        assert_eq!(context_window_for(&single, &json!({}), None), Some(32_000));
    }

    #[test]
    fn subagent_cost_and_budget_follow_the_display_currency() {
        let agent = json!({"cost": {"micros": 12345, "currency": "USD"}});
        assert_eq!(
            subagent_cost_label(&agent, Some("EUR")).as_str(),
            "\u{20ac}0.0123"
        );
        let text = json!({"cost": "$1.50"});
        assert_eq!(
            subagent_cost_label(&text, Some("GBP")).as_str(),
            "\u{00a3}1.50"
        );
        assert_eq!(
            subagent_cost_label(&json!({}), Some("EUR")).as_str(),
            "unknown"
        );
        let snapshot = json!({"budget": {"money": {"micros": 12345, "currency": "USD"}}});
        assert_eq!(
            budget_money_label_in(&snapshot, Some("EUR")).as_deref(),
            Some("\u{20ac}0.0123")
        );
    }

    #[test]
    fn budget_summary_respects_currency_setting() {
        let snapshot = json!({
            "budget": {
                "totals": {"input": 12400, "output": 3100, "weighted": 152_000},
                "money": {"currency": "USD", "micros": 12345}
            }
        });
        assert!(budget_summary_in(&snapshot, Some("EUR")).contains("\u{20ac}0.0123"));
        assert!(budget_summary_in(&snapshot, Some("USD")).contains("$0.0123"));
        assert!(budget_summary_in(&snapshot, Some("CHF")).contains("0.0123 CHF"));
    }

    #[test]
    fn pending_usage_is_explicit_before_the_next_usage_frame() {
        let waiting = json!({"budget": {"pending": true}});
        assert_eq!(
            budget_money_label_in(&waiting, None).as_deref(),
            Some("usage pending")
        );
        assert_eq!(budget_summary_in(&waiting, None), "usage pending");
        let settled = json!({
            "budget": {
                "pending": true,
                "totals": {"input": 100, "output": 20, "weighted": 500},
                "money": {"currency": "USD", "micros": 12345}
            }
        });
        assert_eq!(
            budget_money_label_in(&settled, None).as_deref(),
            Some("$0.0123 pending")
        );
    }

    #[test]
    fn hidden_billed_calls_appear_in_the_budget_breakdown() {
        let snapshot = json!({
            "budget": {
                "totals": {"input": 100, "output": 20, "weighted": 500},
                "money": {"currency": "USD", "micros": 12345},
                "hidden": [
                    {"kind": "title", "totals": {"turns": 1}, "money": {"currency": "USD", "micros": 12}},
                    {"kind": "compaction", "totals": {"turns": 2}, "money": {"currency": "USD", "micros": 34}}
                ]
            }
        });
        let summary = budget_summary_in(&snapshot, None);
        assert!(summary.contains("hidden: title 1 call(s)"), "{summary}");
        assert!(summary.contains("compaction 2 call(s)"), "{summary}");
    }

    #[test]
    fn child_spend_and_pricing_source_are_visible_in_the_budget_breakdown() {
        let snapshot = json!({
            "budget": {
                "totals": {"input": 100, "output": 20, "weighted": 500},
                "money": {"currency": "USD", "micros": 12345},
                "children": [
                    {"role": "implementer", "totals": {"turns": 1}, "money": {"currency": "USD", "micros": 40}}
                ],
                "pricing": [
                    {"model": "m", "source": "models_dev"},
                    {"model": "n", "source": "config"}
                ]
            }
        });
        let summary = budget_summary_in(&snapshot, None);
        assert!(
            summary.contains("children: implementer 1 call(s)"),
            "{summary}"
        );
        assert!(summary.contains("pricing: config, models_dev"), "{summary}");
    }

    #[test]
    fn composer_wraps_at_word_boundaries_and_preserves_offsets() {
        let layout = layout_composer_draft("replen harness", 7, 10);
        assert_eq!(layout.lines, vec!["replen ", "harness"]);
        assert_eq!(layout.line_starts, vec![0, 7]);
        assert_eq!(layout.cursor_row, 1);
        assert_eq!(layout.cursor_char, 0);
        let layout = layout_composer_draft("alpha beta gamma", 0, 9);
        assert_eq!(layout.lines, vec!["alpha ", "beta ", "gamma"]);
    }

    #[test]
    fn preview_rows_live_inside_pixel_composer_only_with_attachments() {
        let draft = "look @attachment:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef (shot.png) ";
        assert_eq!(composer_preview_rows_for(PixelProtocol::Text, draft), 0);
        assert_eq!(composer_preview_rows_for(PixelProtocol::Pixel, draft), 2);
        assert_eq!(
            composer_preview_rows_for(PixelProtocol::Pixel, "plain draft"),
            0
        );
    }
}
