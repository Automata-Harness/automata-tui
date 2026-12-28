//! Scene snapshot to cell-grid rendering.

use automata_ui::document::{ResolvedNode, UiSurface};
use automata_ui::{Theme, ThemeCatalog};
use serde_json::Value;

use crate::buffer::{CellBuffer, Colour, Style};
use crate::custom::{HOVER_CARD_FIELDS, SessionTabOrder, SessionTabSelection, SessionTabsSpec};
use crate::highlighter::Language;
use crate::paint::{
    Rect, clip, clip_ellipsis, fg, fill, highlighted_code_lines_for, highlighted_diff_lines,
    highlighted_fence_lines, rule, solid, thousands, widget_surface, width as text_width, wrap,
    write, write_ellipsis, write_right, write_spans, write_strip,
};
use crate::style::{
    BubbleStyle, CodeStyle, ComposerStyle, DividerStyle, FooterStyle, HeaderStyle, Navigation,
    SidebarStyle, StyleSpec, TabStyle,
};
use crate::tabs::Tab;
use crate::views::{
    cell_default_expanded, cell_key, cell_summary, live_output_tail, render_tab_view, run_key,
    tab_footer_hint,
};

const BUILTIN_PRESET_STYLES: [(&str, &str); 1] = [("pulse", "Pulse")];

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

fn context_meter_role(percent: Option<u64>) -> &'static str {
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
    let segments = ((width + 1) / 2).max(1);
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

#[allow(
    clippy::cast_precision_loss,
    reason = "the compact form is a display estimate, not a persisted count"
)]
pub(crate) fn compact_tokens(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}k", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

fn format_money_micros(micros: u64) -> String {
    format_money_micros_in(micros, "USD")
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
    if let Some(items) = budget.get("hidden").and_then(Value::as_array) {
        let parts: Vec<String> = items
            .iter()
            .filter_map(|item| {
                let kind = item.get("kind").and_then(Value::as_str)?;
                let turns = item
                    .get("totals")
                    .and_then(|totals| totals.get("turns"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if turns == 0 {
                    return None;
                }
                let shown = item
                    .get("money")
                    .and_then(|money| money.get("micros"))
                    .and_then(Value::as_u64)
                    .map_or_else(
                        || format!("{turns} call(s), cost unknown"),
                        |micros| {
                            let currency = item
                                .get("money")
                                .and_then(|money| money.get("currency"))
                                .and_then(Value::as_str)
                                .unwrap_or(currency);
                            format!(
                                "{turns} call(s) {}",
                                format_money_micros_in(micros, currency)
                            )
                        },
                    );
                Some(format!("{kind} {shown}"))
            })
            .collect();
        if !parts.is_empty() {
            summary.push_str(&format!(" \u{00b7} hidden: {}", parts.join(", ")));
        }
    }
    if let Some(children) = budget.get("children").and_then(Value::as_array) {
        let parts: Vec<String> = children
            .iter()
            .filter_map(|child| {
                let turns = child
                    .get("totals")
                    .and_then(|totals| totals.get("turns"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if turns == 0 {
                    return None;
                }
                let role = child.get("role").and_then(Value::as_str).unwrap_or("agent");
                let shown = child
                    .get("money")
                    .and_then(|money| money.get("micros"))
                    .and_then(Value::as_u64)
                    .map_or_else(
                        || format!("{turns} call(s), cost unknown"),
                        |micros| {
                            let currency = child
                                .get("money")
                                .and_then(|money| money.get("currency"))
                                .and_then(Value::as_str)
                                .unwrap_or(currency);
                            format!(
                                "{turns} call(s) {}",
                                format_money_micros_in(micros, currency)
                            )
                        },
                    );
                Some(format!("{role} {shown}"))
            })
            .collect();
        if !parts.is_empty() {
            summary.push_str(&format!(" \u{00b7} children: {}", parts.join(", ")));
        }
    }
    if let Some(items) = budget.get("pricing").and_then(Value::as_array) {
        let mut sources: Vec<&str> = items
            .iter()
            .filter_map(|item| item.get("source").and_then(Value::as_str))
            .collect();
        sources.sort_unstable();
        sources.dedup();
        if !sources.is_empty() {
            summary.push_str(&format!(" \u{00b7} pricing: {}", sources.join(", ")));
        }
    }
    summary
}

fn numeric_value(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| {
            value
                .as_i64()
                .and_then(|number| (number >= 0).then_some(number as u64))
        })
        .or_else(|| {
            value.as_f64().and_then(|number| {
                (number.is_finite() && (0.0..18_446_744_073_709_551_616.0).contains(&number))
                    .then_some(number as u64)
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
        if let Some(value) = model.get(nested) {
            if let Some(window) = first_positive(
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
            ) {
                return Some(window);
            }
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
    if let Some(name) = hint {
        if let Some(window) = models
            .iter()
            .find(|model| model_name_matches(model, name))
            .and_then(|model| model_context_window(model))
        {
            return Some(window);
        }
    }
    if let Some(window) = models
        .iter()
        .find(|model| model.get("current").and_then(Value::as_bool) == Some(true))
        .and_then(|model| model_context_window(model))
    {
        return Some(window);
    }
    if models.len() == 1 {
        if let Some(window) = models.first().and_then(|model| model_context_window(model)) {
            return Some(window);
        }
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
    let percent_text = percent
        .map(|value| format!("{value}%"))
        .unwrap_or_else(|| String::from("?"));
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
    match currency_symbol(currency) {
        Some(symbol) => format!("{sign}{symbol}{unsigned}"),
        None => format!("{amount} {}", currency.trim().to_ascii_uppercase()),
    }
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
    if let Some(money) = agent.get("money").filter(|value| value.is_object()) {
        if let Some(micros) = money.get("micros").and_then(Value::as_u64) {
            let currency = preferred_currency
                .filter(|value| !value.trim().is_empty())
                .or_else(|| money.get("currency").and_then(Value::as_str))
                .unwrap_or("USD");
            return format_money_micros_in(micros, currency);
        }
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
            let micros = (value * 1_000_000.0).round() as u64;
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
    match context.get("used").and_then(Value::as_u64) {
        Some(used) => format!(
            "{} / {} tokens",
            thousands(used),
            thousands(context_window(snapshot, context).unwrap_or(0))
        ),
        None => String::from("not measured yet"),
    }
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
    pulse.syntax = automata_ui::SyntaxTokens::from_tokens(&pulse.tokens);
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
            automata_ui::SYNTAX_ROLE_NAMES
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
        if let Some(key) = role.strip_prefix("syntax.") {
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
        } else {
            self.theme
                .tokens
                .role(&role)
                .unwrap_or("#000000")
                .to_owned()
        }
    }

    pub fn apply_input(&mut self) -> Result<(), String> {
        let role = self.selected_role();
        let trimmed = self.input.trim();
        if let Some(key) = role.strip_prefix("syntax.") {
            let mut parts = trimmed.split_whitespace();
            let colour = parts
                .next()
                .ok_or_else(|| String::from("expected hex colour"))?;
            automata_ui::colour::rgb_from_hex(colour)
                .map_err(|error| format!("invalid colour: {error}"))?;
            let flags = parts.next().unwrap_or("");
            if flags.chars().any(|ch| !"BIUDRbiudr".contains(ch)) {
                return Err(String::from("unknown attribute flag (use B I U D R)"));
            }
            let bg = parts.next().map(str::to_owned);
            if let Some(bg) = &bg {
                automata_ui::colour::rgb_from_hex(bg)
                    .map_err(|error| format!("invalid highlight background: {error}"))?;
            }
            if parts.next().is_some() {
                return Err(String::from("expected: #foreground [BIUDR] [#highlight]"));
            }
            self.theme.syntax_styles.insert(
                key.to_owned(),
                automata_ui::SyntaxStyle {
                    fg: colour.to_owned(),
                    bg,
                    bold: flags.contains('B') || flags.contains('b'),
                    italic: flags.contains('I') || flags.contains('i'),
                    underline: flags.contains('U') || flags.contains('u'),
                    dim: flags.contains('D') || flags.contains('d'),
                    reverse: flags.contains('R') || flags.contains('r'),
                },
            );
        } else {
            automata_ui::colour::rgb_from_hex(trimmed)
                .map_err(|error| format!("invalid colour: {error}"))?;
            let normal = role.replace('_', "-");
            let tokens = &mut self.theme.tokens;
            match normal.as_str() {
                "bg" => tokens.bg = trimmed.to_owned(),
                "surface" => tokens.surface = trimmed.to_owned(),
                "text" => tokens.text = trimmed.to_owned(),
                "muted" => tokens.muted = trimmed.to_owned(),
                "faint" => tokens.faint = trimmed.to_owned(),
                "accent" => tokens.accent = trimmed.to_owned(),
                "success" => tokens.success = trimmed.to_owned(),
                "warning" => tokens.warning = trimmed.to_owned(),
                "danger" => tokens.danger = trimmed.to_owned(),
                "border" => tokens.border = trimmed.to_owned(),
                "diff-add" => tokens.diff_add = trimmed.to_owned(),
                "diff-remove" => tokens.diff_remove = trimmed.to_owned(),
                "selection" => tokens.selection = trimmed.to_owned(),
                "surface-raised" => tokens.surface_raised = trimmed.to_owned(),
                "focus" => tokens.focus = trimmed.to_owned(),
                "link" => tokens.link = trimmed.to_owned(),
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

/// Interaction state layered on top of a backend snapshot.
#[derive(Debug, Clone)]
pub struct ViewState {
    /// Open modal: help, palette, artifact, permission, search, rename,
    /// confirm_delete, plugin_control, or `panel:<id>` for a plugin panel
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
    /// Whether the slash menu was dismissed for the current draft.
    pub slash_dismissed: bool,
    /// Palette fuzzy-filter query.
    pub palette_query: String,
    /// Selected palette item index.
    pub palette_selected: usize,
    /// User sidebar toggle (combined with layout rules).
    pub sidebar_visible: bool,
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
    /// Whether a completed mouse selection copies immediately.
    pub copy_on_select: bool,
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
    /// Whether the shared rewind modal is choosing a fork point rather than rewinding.
    pub rewind_fork: bool,
    /// Whether the rewind confirmation also restores the workspace Git checkpoint.
    pub rewind_restore_workspace: bool,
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
    /// Cache of rendered Markdown block flows keyed by content, width, theme
    /// and style. The total retained size is bounded so a long streaming block
    /// cannot grow memory without limit as each update produces a new entry.
    pub(crate) markdown_cache: std::cell::RefCell<MarkdownCache>,
    /// Session whose viewport is currently loaded in this ViewState.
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
    /// Sessions modal input mode: list navigation vs filter editing.
    pub sessions_filter_mode: bool,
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
    /// Whether the REPL detail shows raw JSON.
    pub repl_raw: bool,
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
    /// Whether the selected subagent trace is expanded.
    pub subagent_trace: bool,
    /// Show blocks whose injected context body is expanded. Empty means the
    /// default collapsed state; keys are transcript show block ids.
    pub expanded_shows: std::collections::BTreeSet<String>,
    /// Saved scroll offset for each tab index.
    pub tab_scroll: [usize; 7],
    /// Style names shown in the plugin controls modal/palette fallback.
    pub control_styles: Vec<String>,
    /// Theme names shown in the plugin controls modal/palette fallback.
    pub control_themes: Vec<String>,
    /// Render the theme canvas with the terminal's default background.
    pub transparent_background: bool,
    /// Open picker: model, effort, agent, theme, skin, plugin_action.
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
    pub connect_key_step: bool,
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
    pub region_overlay: Option<automata_ui::document::UiDocument>,
    /// First visible session-tab slot, retained across frames for minimal
    /// overflow scrolling.
    pub session_tab_start: std::cell::Cell<usize>,
    /// Suppress the session-tab hover card after a click or key press until
    /// the pointer moves again.
    pub hover_suppressed: bool,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            modal: None,
            panel_selected: 0,
            draft: String::new(),
            cursor: 0,
            slash_selected: 0,
            slash_dismissed: false,
            palette_query: String::new(),
            palette_selected: 0,
            sidebar_visible: true,
            scroll: 0,
            follow_live: true,
            detached_top: None,
            detached_baseline: 0,
            conversation_metrics: std::cell::Cell::new(ConversationMetrics::default()),
            selection: None,
            copy_on_select: true,
            currency: None,
            queue_next_round: true,
            pending_send_now: None,
            notice: None,
            rewind_selected: 0,
            rewind_revision: None,
            rewind_fork: false,
            rewind_restore_workspace: false,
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
            sessions_filter_mode: false,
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
            repl_raw: false,
            context_selected: 0,
            context_block_selected: 0,
            symbols_selected: 0,
            expanded_symbols: std::collections::BTreeSet::new(),
            symbols_terminal_selected: 0,
            subagents_selected: 0,
            subagent_trace: false,
            expanded_shows: std::collections::BTreeSet::new(),
            tab_scroll: [0; 7],
            control_styles: Vec::new(),
            control_themes: Vec::new(),
            transparent_background: false,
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
            connect_key_step: false,
            ask_answer: String::new(),
            ask_selected: 0,
            ask_question_id: None,
            ask_auto_open_id: None,
            ask_scroll: 0,
            session_tabs: SessionTabsSpec::default(),
            region_overlay: None,
            session_tab_start: std::cell::Cell::new(0),
            hover_suppressed: false,
        }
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
    pub fn cell_is_expanded(&self, key: &str, default_open: bool) -> bool {
        if self.expanded_cells.contains(key) {
            true
        } else if self.collapsed_cells.contains(key) {
            false
        } else {
            default_open
        }
    }

    /// Toggle one cell and record the explicit state.
    pub fn toggle_cell(&mut self, key: &str, default_open: bool) {
        if self.cell_is_expanded(key, default_open) {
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
    ) -> Option<automata_ui::selection::SourceSelection> {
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
        result.map(|(from, to)| automata_ui::selection::SourceSelection::new(from, to))
    }

    /// Source byte range covering the rendered rows touched by a selection.
    #[must_use]
    pub fn source_range_for_selection(&self, selection: TextSelection) -> Option<(usize, usize)> {
        self.source_selection_for_selection(selection)
            .map(automata_ui::selection::SourceSelection::normalized)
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
            if let Some((active, (from, to))) = current.take() {
                if let Some(source) = sources.get(active)
                    && let Some(slice) = source.get(from..to)
                {
                    chunks.push(slice.trim().to_owned());
                }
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
    pub fn jump_to_current(&mut self) {
        self.scroll = 0;
        self.follow_live = true;
        self.detached_top = None;
        self.detached_baseline = 0;
    }

    /// Whether the conversation is detached from the live edge.
    #[must_use]
    pub fn conversation_detached(&self) -> bool {
        !self.follow_live
    }

    /// Freeze the viewport at its current top line while a text selection is
    /// active, so streaming output cannot slide the selected text out from
    /// under the pointer or keyboard caret.
    pub fn suspend_auto_follow_for_selection(&mut self) {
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
        match &self.plugin_tab {
            Some(id) => crate::tabs::TabTarget::Plugin(id.clone()),
            None => crate::tabs::TabTarget::Core(self.tab),
        }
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
        self.repl_raw = false;
        self.subagent_trace = false;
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
        self.repl_raw = false;
        self.subagent_trace = false;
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
                if end + 2 <= chars.len() && chars[end] == ' ' && chars[end + 1] == '(' {
                    if let Some(close) = chars[end + 2..].iter().position(|ch| *ch == ')') {
                        name = chars[end + 2..end + 2 + close].iter().collect();
                        end = end + 2 + close + 1;
                    }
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
    automata_ui::projection::rewind_targets(snapshot)
}

fn palette_items_with_transparency(
    snapshot: &Value,
    transparent_background: bool,
) -> Vec<PaletteItem> {
    let mut items = vec![
        PaletteItem {
            id: String::from("new_session"),
            label: String::from("New session"),
        },
        PaletteItem {
            id: String::from("toggle_sidebar"),
            label: String::from("Toggle sidebar"),
        },
        PaletteItem {
            id: String::from("toggle_transparent_background"),
            label: format!(
                "Background: transparent background ({})",
                if transparent_background { "on" } else { "off" }
            ),
        },
        PaletteItem {
            id: String::from("next_session"),
            label: String::from("Next session"),
        },
        PaletteItem {
            id: String::from("prev_session"),
            label: String::from("Previous session"),
        },
        PaletteItem {
            id: String::from("style_cycle"),
            label: String::from("Skin: cycle layout"),
        },
        PaletteItem {
            id: String::from("sessions_menu"),
            label: String::from("Sessions: manage sessions (find, new, delete)"),
        },
        PaletteItem {
            id: String::from("theme_menu"),
            label: String::from("Theme: choose theme (grouped)"),
        },
        PaletteItem {
            id: String::from("style_menu"),
            label: String::from("Style: choose style (grouped)"),
        },
        PaletteItem {
            id: String::from("providers_menu"),
            label: String::from("Providers: connect or add provider"),
        },
        PaletteItem {
            id: String::from("new_session_path"),
            label: String::from("New session in another workspace…"),
        },
        PaletteItem {
            id: String::from("workspace_picker"),
            label: String::from("Switch workspace (cd)…"),
        },
        PaletteItem {
            id: String::from("theme_picker"),
            label: String::from("Theme: open picker"),
        },
        PaletteItem {
            id: String::from("skin_picker"),
            label: String::from("Skin: open picker"),
        },
        PaletteItem {
            id: String::from("effort_picker"),
            label: String::from("Effort: choose level"),
        },
        PaletteItem {
            id: String::from("model_picker"),
            label: String::from("Model: choose configured model"),
        },
        PaletteItem {
            id: String::from("agent_cycle"),
            label: String::from("Agent: cycle Plan/Build"),
        },
        PaletteItem {
            id: String::from("edit_theme"),
            label: String::from("Theme: edit colours"),
        },
        PaletteItem {
            id: String::from("connect_provider"),
            label: String::from("Provider: connect credential"),
        },
        PaletteItem {
            id: String::from("stop"),
            label: String::from("Stop current run"),
        },
        PaletteItem {
            id: String::from("send_now"),
            label: String::from("Submit: stop active run and send draft now"),
        },
        PaletteItem {
            id: String::from("search"),
            label: String::from("Search transcript"),
        },
        PaletteItem {
            id: String::from("jump_current"),
            label: String::from("Jump to current message"),
        },
        PaletteItem {
            id: String::from("queue_toggle_mode"),
            label: String::from("Queue: toggle delivery mode (next turn / next model round)"),
        },
        PaletteItem {
            id: String::from("queue_take_next"),
            label: String::from("Queue: take next queued prompt back"),
        },
        PaletteItem {
            id: String::from("queue_resume"),
            label: String::from("Queue: resume paused queue"),
        },
        PaletteItem {
            id: String::from("queue_clear"),
            label: String::from("Queue: clear queued prompts"),
        },
        PaletteItem {
            id: String::from("toggle_copy_on_select"),
            label: String::from("Selection: toggle copy on select"),
        },
        PaletteItem {
            id: String::from("clear_selection"),
            label: String::from("Selection: clear"),
        },
        PaletteItem {
            id: String::from("select_all_visible"),
            label: String::from("Selection: select all visible text"),
        },
        PaletteItem {
            id: String::from("rewind_conversation"),
            label: String::from("Rewind conversation to a message…"),
        },
        PaletteItem {
            id: String::from("rewind_conversation_workspace"),
            label: String::from("Rewind conversation and restore workspace…"),
        },
        PaletteItem {
            id: String::from("undo_rewind"),
            label: String::from("Rewind: undo last rewind"),
        },
        PaletteItem {
            id: String::from("fork_conversation"),
            label: String::from("Session: fork from a message…"),
        },
        PaletteItem {
            id: String::from("attachments_remove_last"),
            label: String::from("Attachments: remove last mention"),
        },
        PaletteItem {
            id: String::from("attachments_clear"),
            label: String::from("Attachments: clear mentions"),
        },
        PaletteItem {
            id: String::from("attachments_list"),
            label: String::from("Attachments: list session uploads"),
        },
        PaletteItem {
            id: String::from("attachments_details"),
            label: String::from("Attachments: show last mention details"),
        },
        PaletteItem {
            id: String::from("attachments_manage"),
            label: String::from("Attachments: preview or remove draft attachments"),
        },
        PaletteItem {
            id: String::from("attachments_attach_path"),
            label: String::from("Attachments: attach local file path…"),
        },
        PaletteItem {
            id: String::from("attachments_attach_clipboard"),
            label: String::from("Attachments: attach clipboard media or files"),
        },
        PaletteItem {
            id: String::from("copy_last_source"),
            label: String::from("Copy: last assistant Markdown source"),
        },
        PaletteItem {
            id: String::from("copy_last_code_block"),
            label: String::from("Copy: last fenced code block source"),
        },
        PaletteItem {
            id: String::from("help"),
            label: String::from("Keyboard shortcuts"),
        },
        PaletteItem {
            id: String::from("rename_session"),
            label: String::from("Rename session"),
        },
        PaletteItem {
            id: String::from("delete_session"),
            label: String::from("Delete session"),
        },
        PaletteItem {
            id: String::from("close_session_tab"),
            label: String::from("Close session tab"),
        },
        PaletteItem {
            id: String::from("reopen_session_tab"),
            label: String::from("Reopen closed session tab"),
        },
        PaletteItem {
            id: String::from("plugin_control"),
            label: String::from("Plugin controls"),
        },
        PaletteItem {
            id: String::from("tab_next"),
            label: String::from("Next tab"),
        },
        PaletteItem {
            id: String::from("tab_prev"),
            label: String::from("Previous tab"),
        },
    ];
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
    let mut style_names = std::collections::BTreeSet::new();
    let mut theme_names = std::collections::BTreeSet::new();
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
                let keys = binding
                    .get("keys")
                    .and_then(Value::as_array)
                    .map(|keys| {
                        keys.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                items.push(PaletteItem {
                    id: format!("plugin_action:{id}"),
                    label: format!("Plugin: {label} [{keys}]"),
                });
            }
        }
    }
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
                .map(|slash| format!(" ({slash})"))
                .unwrap_or_default();
            let keys = command
                .get("keys")
                .and_then(Value::as_array)
                .map(|keys| {
                    let joined = keys
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ");
                    if joined.is_empty() {
                        String::new()
                    } else {
                        format!(" [{joined}]")
                    }
                })
                .unwrap_or_default();
            items.push(PaletteItem {
                id: format!("plugin_command:{id}"),
                label: format!("Plugin command: {title}{slash}{keys}"),
            });
        }
    }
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
    for theme in automata_ui::ThemeCatalog::bundled().themes() {
        if !theme_names.contains(&theme.name) {
            items.push(PaletteItem {
                id: format!("plugin_theme:{}", theme.name),
                label: format!("Plugin theme: {}", theme.label),
            });
        }
    }
    items
}

fn fuzzy_match(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let mut wanted = needle.chars().flat_map(char::to_lowercase);
    let mut current = wanted.next();
    for ch in haystack.chars().flat_map(char::to_lowercase) {
        if Some(ch) == current {
            current = wanted.next();
            if current.is_none() {
                return true;
            }
        }
    }
    current.is_none()
}

/// Commands offered by the palette for a snapshot.
#[must_use]
pub fn palette_items(snapshot: &Value) -> Vec<PaletteItem> {
    palette_items_with_transparency(snapshot, false)
}

/// Commands offered by the palette, reflecting view state such as transparency.
#[must_use]
pub fn palette_items_for_view(snapshot: &Value, view: &ViewState) -> Vec<PaletteItem> {
    palette_items_with_transparency(snapshot, view.transparent_background)
}

fn filter_palette(items: Vec<PaletteItem>, query: &str) -> Vec<PaletteItem> {
    items
        .into_iter()
        .filter(|item| fuzzy_match(&item.label, query) || fuzzy_match(&item.id, query))
        .collect()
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
pub fn render_snapshot_view(
    snapshot: &Value,
    width: usize,
    height: usize,
    style: &str,
    theme: &str,
    view: &ViewState,
) -> CellBuffer {
    let bundled;
    let resolved = if let Some(theme) = &view.theme_override {
        theme
    } else {
        let catalog = bundled_theme_catalog();
        bundled = catalog.get(theme).unwrap_or_else(|_| {
            catalog.get("ayu-dark").unwrap_or_else(|_| {
                catalog
                    .themes()
                    .first()
                    .expect("bundled theme catalog is non-empty")
            })
        });
        bundled
    };
    let styled = (style == "pulse").then(|| resolved_style_theme(style, resolved));
    let resolved = styled.as_ref().unwrap_or(resolved);
    let mut regions = HitMap::default();
    let mut buffer =
        render_snapshot_base(snapshot, width, height, style, resolved, view, &mut regions);
    render_session_tab_hover_card(
        &mut buffer,
        snapshot,
        resolved,
        view,
        &view.style_spec,
        width,
        height,
    );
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
    let bundled;
    let resolved = if let Some(theme) = &view.theme_override {
        theme
    } else {
        let catalog = bundled_theme_catalog();
        bundled = catalog.get(theme).unwrap_or_else(|_| {
            catalog.get("ayu-dark").unwrap_or_else(|_| {
                catalog
                    .themes()
                    .first()
                    .expect("bundled theme catalog is non-empty")
            })
        });
        bundled
    };
    let styled = (style == "pulse").then(|| resolved_style_theme(style, resolved));
    let resolved = styled.as_ref().unwrap_or(resolved);
    let mut regions = HitMap::default();
    let mut buffer =
        render_snapshot_base(snapshot, width, height, style, resolved, view, &mut regions);
    render_session_tab_hover_card(
        &mut buffer,
        snapshot,
        resolved,
        view,
        &view.style_spec,
        width,
        height,
    );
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
        apply_selection_highlight(&mut buffer, selection, &resolved, view.selection_clip.get());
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
            .unwrap_or("automata-workspace")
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
        && spec.sidebar
        && spec.sidebar_style == SidebarStyle::Rail
        && view.sidebar_visible
        && width >= spec.sidebar_min_width;
    let narrow_rail = spec.navigation == Navigation::LeftRail && !rail;
    // One row below the header holds this workspace's open session tabs.
    let content_y = (if narrow_rail { 3 } else { spec.header_height() }) + 1;
    let inspector = rail && spec.inspector && width >= 118;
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
        && spec.sidebar
        && spec.sidebar_style != SidebarStyle::None
        && view.sidebar_visible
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
    } else if rail {
        (center_x + 1, center_w.saturating_sub(2).max(1))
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

fn tab_hint(spec: &StyleSpec) -> &'static str {
    match spec.tabs {
        TabStyle::Numbered => "Alt-1..9 view  Ctrl-Tab next  Ctrl-P cmd",
        TabStyle::Underline => "Alt-1..9 view  Ctrl-Tab next  Ctrl-P cmds",
        _ => "Alt-1..9 view  Ctrl-Tab next  Ctrl-P commands",
    }
}

fn render_top_tabs(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    y: usize,
    width: usize,
    regions: &mut HitMap,
) -> (usize, usize) {
    if spec.tabs == TabStyle::Rail {
        return (0, 0);
    }
    let row_style = match spec.tabs {
        TabStyle::Numbered => {
            widget_surface(theme, view.transparent_background, "surface", "muted")
        }
        _ => widget_surface(theme, view.transparent_background, "bg", "muted"),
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
    let label_for = |index: usize, tab: &crate::tabs::StripTab| -> String {
        match spec.tabs {
            TabStyle::Numbered => match tab.count {
                Some(count) => format!(" {} {} {} ", index + 1, tab.upper, count),
                None => format!(" {} {} ", index + 1, tab.upper),
            },
            TabStyle::Pills => match tab.count {
                Some(count) => format!(" {} {} ", tab.label, count),
                None => format!(" {} ", tab.label),
            },
            _ => match tab.count {
                Some(count) => format!("{} {count}", tab.label),
                None => tab.label.clone(),
            },
        }
    };
    let mut tabs_total = if spec.tabs == TabStyle::Numbered {
        0usize
    } else {
        1usize
    };
    for (index, tab) in tabs.iter().enumerate() {
        tabs_total += text_width(&label_for(index, tab)) + gap;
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
    let mut x = if spec.tabs == TabStyle::Numbered {
        0usize
    } else {
        1usize
    };
    let available = hint_start.saturating_sub(1);
    let mut active_span = (0usize, 0usize);
    for (index, tab) in tabs.iter().enumerate() {
        let active = tab.target == active_target;
        let label = label_for(index, tab);
        let needed = text_width(&label) + gap;
        if x + needed > available {
            if x < available {
                write(buffer, x, y, "…", available - x, fg(theme, "faint"));
            }
            break;
        }
        let start = x;
        let total = text_width(&label);
        match spec.tabs {
            TabStyle::Numbered => {
                let (style, count_style) = if active {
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
                    write(buffer, x, y, &label, available - x, style);
                }
            }
            TabStyle::Pills => {
                let bg = if active { "accent" } else { "surface-raised" };
                let fg_role = if active { "bg" } else { "text" };
                fill(
                    buffer,
                    Rect::new(x, y, total, 1),
                    solid(
                        theme,
                        if active { "accent" } else { "surface-raised" },
                        if active { "bg" } else { "text" },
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
                    let count_role = if active { "bg" } else { "accent" };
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
                        &label,
                        available - x,
                        solid(theme, bg, fg_role).bold(),
                    );
                }
            }
            TabStyle::Underline => {
                let (style, count_style) = if active {
                    (fg(theme, "accent").bold(), fg(theme, "accent").bold())
                } else {
                    (fg(theme, "muted"), fg(theme, "faint"))
                };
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
                    write(buffer, x, y, &label, available - x, style);
                }
            }
            _ => {
                if active {
                    fill(
                        buffer,
                        Rect::new(x, y, total, 1),
                        solid(theme, "surface-raised", "text"),
                    );
                }
                let (style, count_style) = if active {
                    (
                        solid(theme, "surface-raised", "text").bold(),
                        solid(theme, "surface-raised", "accent").bold(),
                    )
                } else {
                    (fg(theme, "muted"), fg(theme, "faint"))
                };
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
                    write(buffer, x, y, &label, available - x, style);
                }
            }
        }
        if active {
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
        .unwrap_or("automata-workspace")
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
            indices.sort_by_key(|&index| (status_priority(text(&items[index], "status")), index))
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

fn render_workspace_session_tabs(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    y: usize,
    width: usize,
    regions: &mut HitMap,
) {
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
        let is_active = active == Some(index);
        let hovered = hovered_id.as_deref() == Some(id);
        let pulse = spec.name == "pulse";
        let style = if is_active {
            if pulse {
                solid(theme, "surface-raised", "accent").bold()
            } else {
                solid(theme, "accent", "bg").bold()
            }
        } else if hovered {
            solid(theme, "selection", "text")
        } else if pulse {
            solid(theme, "surface", "muted")
        } else {
            solid(theme, "bg", "text")
        };
        fill(buffer, Rect::new(x, y, slot_w, 1), style);
        let title_w = slot_w.saturating_sub(if hovered { 3 } else { 2 }).max(1);
        let label = session_tab_label(item, index + 1, tab_spec);
        let rendered = if width_of_text(&label) > title_w && is_active && view.marquee_tick > 0 {
            marquee_text(&label, title_w, view.marquee_tick)
        } else {
            clip_ellipsis(&label, title_w)
        };
        write(buffer, x + 1, y, &rendered, title_w, style);
        regions.push(format!("session:{id}"), Rect::new(x, y, slot_w, 1));
        if hovered && slot_w >= 3 {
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
                (Some(used), Some(window)) if window > 0 => match percent {
                    Some(percent) => format!("{used} / {window} tokens ({percent}%)"),
                    None => format!("{used} / {window} tokens"),
                },
                (None, Some(window)) if window > 0 => match percent {
                    Some(percent) => format!("? / {window} tokens ({percent}%)"),
                    None => format!("? / {window} tokens"),
                },
                (Some(used), _) => format!("{used} tokens"),
                _ => String::from("not measured"),
            }
        }
        _ => String::new(),
    }
}

/// Draw the rich full-title hover card beneath a hovered session tab.
///
/// The card is an overlay with no hit region, so it can never steal clicks
/// from tabs, the close button or content underneath.
fn render_session_tab_hover_card(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    width: usize,
    height: usize,
) {
    if view.hover_suppressed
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
    let mut field_rows: Vec<String> = Vec::new();
    for field in &hover_spec.fields {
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
    let available_rows = height.saturating_sub(y + 2);
    let total = title_lines.len() + field_rows.len();
    if total == 0 || available_rows == 0 {
        return;
    }
    let mut rows: Vec<(String, Style)> = Vec::new();
    let title_style = solid(theme, "surface-raised", "text").bold();
    let field_style = solid(theme, "surface-raised", "muted");
    for line in title_lines.into_iter().take(available_rows) {
        rows.push((line, title_style));
    }
    for line in field_rows {
        if rows.len() >= available_rows {
            break;
        }
        rows.push((line, field_style));
    }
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

fn render_pulse_header(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    width: usize,
    regions: &mut HitMap,
    show_workspace: bool,
) {
    let meta = snapshot_meta(snapshot);
    let bar = widget_surface(theme, view.transparent_background, "bg", "muted");
    fill(buffer, Rect::new(0, 1, width, 1), bar);
    let mark = "\u{03bb}";
    write(buffer, 1, 0, mark, 1, fg(theme, "accent").bold());
    write(buffer, 3, 0, "automata", 8, fg(theme, "text").bold());
    write(buffer, 11, 0, " ", 1, fg(theme, "faint"));
    write(buffer, 12, 0, "/", 1, fg(theme, "faint"));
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
        right.push_str(&format!(" · {money}"));
    }
    if let Some(subagents) = snapshot.get("subagents").and_then(Value::as_array)
        && !subagents.is_empty()
    {
        right.push_str(&format!("  {} agents", subagents.len()));
    }
    let right_limit = status_x.saturating_sub(2);
    let left_end = 14usize;
    let mut left = String::new();
    if show_workspace {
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
    let _ = render_top_tabs(buffer, snapshot, theme, view, spec, 1, width, regions);
    rule(buffer, 0, 2, width, '\u{2500}', fg(theme, "border"));
}

fn render_ayu_header(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    width: usize,
    regions: &mut HitMap,
    show_workspace: bool,
) {
    let meta = snapshot_meta(snapshot);
    let glyphs = spec.glyphs();
    let bar = widget_surface(theme, view.transparent_background, "surface", "text");
    fill(buffer, Rect::new(0, 0, width, 1), bar);
    let status = format!("● {}", meta.status_label);
    let status_w = text_width(&status);
    let left_budget = width.saturating_sub(status_w + 3);
    let brand_owned = format!("{} automata / harness", glyphs.brand);
    let brand = brand_owned.as_str();
    let full = format!("{brand}  {}  ⑂ {}", meta.workspace, meta.branch);
    let mid = format!("{brand}  ⑂ {}", meta.branch);
    let compact = brand.to_owned();
    let left = if !show_workspace {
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
    let (active_start, active_end) =
        render_top_tabs(buffer, snapshot, theme, view, spec, 1, width, regions);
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
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    width: usize,
    regions: &mut HitMap,
) {
    let meta = snapshot_meta(snapshot);
    let bg = widget_surface(theme, view.transparent_background, "bg", "text");
    fill(buffer, Rect::new(0, 0, width, 5), bg);
    let actions = "Rename  Clear  Delete";
    let actions_w = text_width(actions);
    let compact = String::from("automata / harness");
    let full = format!(
        "automata / harness  /  {}  /  ⑂ {}",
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
            " automata ",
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
    let (active_start, active_end) =
        render_top_tabs(buffer, snapshot, theme, view, spec, 3, width, regions);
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
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    width: usize,
    regions: &mut HitMap,
) {
    let meta = snapshot_meta(snapshot);
    fill(
        buffer,
        Rect::new(0, 0, width, 1),
        widget_surface(theme, view.transparent_background, "surface", "text"),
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
        " AUTOMATA ",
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
    let _ = render_top_tabs(buffer, snapshot, theme, view, spec, 1, width, regions);
    if let Some(ch) = spec.divider_char() {
        rule(buffer, 0, 2, width, ch, fg(theme, "border"));
    }
}

fn render_orchid_header(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    width: usize,
    regions: &mut HitMap,
    show_workspace: bool,
) {
    let meta = snapshot_meta(snapshot);
    fill(
        buffer,
        Rect::new(0, 0, width, 1),
        widget_surface(theme, view.transparent_background, "surface", "text"),
    );
    let status = format!("● {}", meta.status_label);
    let status_w = text_width(&status);
    let left_budget = width.saturating_sub(status_w + 3);
    let full = format!(
        "  automata / harness  /  {}  /  {}",
        meta.workspace, meta.branch
    );
    let mid = format!("  automata / harness  /  {}", meta.workspace);
    let compact = String::from("  automata / harness");
    let left = if !show_workspace {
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
        let _ = render_top_tabs(buffer, snapshot, theme, view, spec, 1, width, regions);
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
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        let mut line = format!("plugin {name}: trust {trust} ({signature}) isolation {isolation}");
        if !capabilities.is_empty() {
            line.push_str(&format!(" capabilities {capabilities}"));
        }
        if let Some(warning) = plugin
            .get("isolation_warning")
            .and_then(Value::as_str)
            .or_else(|| plugin.get("trust_warning").and_then(Value::as_str))
        {
            line.push_str(&format!(" | {warning}"));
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
            .map_or(first.clone(), |(_, rest)| rest.to_owned()),
    )
}

fn plugin_footer_label(snapshot: &Value, name: &str) -> String {
    match plugin_security_summary(snapshot) {
        Some(summary) => format!("plugin {name} [{summary}]"),
        None => format!("plugin {name}"),
    }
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

#[allow(clippy::too_many_arguments)]
#[allow(clippy::needless_range_loop)]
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
    let Ok(spec) = automata_ui::custom_pane::parse_custom_pane(raw) else {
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
        automata_ui::custom_pane::PaneRender::Canvas(canvas) => {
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
        automata_ui::custom_pane::PaneRender::Scene(scene) => {
            let width = usize::from(spec.max_width).min(inner_w).max(1);
            let height = usize::from(spec.max_height)
                .min(bottom.saturating_sub(y))
                .max(1);
            let mut grid = vec![vec![' '; width]; height];
            for primitive in &scene.primitives {
                match primitive {
                    automata_ui::custom_pane::PanePrimitive::Text { x: tx, y: ty, text } => {
                        let ty = usize::from(*ty);
                        let mut tx = usize::from(*tx);
                        if ty < height {
                            for ch in text.chars() {
                                if tx >= width {
                                    break;
                                }
                                grid[ty][tx] = ch;
                                tx += 1;
                            }
                        }
                    }
                    automata_ui::custom_pane::PanePrimitive::Rect {
                        x: rx,
                        y: ry,
                        width: rw,
                        height: rh,
                    } => {
                        let rx = usize::from(*rx);
                        let ry = usize::from(*ry);
                        let rw = usize::from(*rw);
                        let rh = usize::from(*rh);
                        for row in ry..ry.saturating_add(rh).min(height) {
                            for col in rx..rx.saturating_add(rw).min(width) {
                                let edge_x = col == rx || col + 1 == rx + rw;
                                let edge_y = row == ry || row + 1 == ry + rh;
                                grid[row][col] = if edge_x && edge_y {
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
                    automata_ui::custom_pane::PanePrimitive::Line { x1, y1, x2, y2 } => {
                        let x1 = usize::from(*x1);
                        let y1 = usize::from(*y1);
                        let x2 = usize::from(*x2);
                        let y2 = usize::from(*y2);
                        if y1 == y2 && y1 < height {
                            for col in x1.min(x2)..=x1.max(x2).min(width.saturating_sub(1)) {
                                grid[y1][col] = '-';
                            }
                        } else if x1 == x2 && x1 < width {
                            for row in y1.min(y2)..=y1.max(y2).min(height.saturating_sub(1)) {
                                grid[row][x1] = '|';
                            }
                        }
                    }
                }
            }
            for row in grid {
                if y >= bottom {
                    break;
                }
                let line: String = row.into_iter().collect();
                write(buffer, x, y, line.trim_end(), inner_w, fg(theme, "text"));
                y = y.saturating_add(1);
            }
        }
        automata_ui::custom_pane::PaneRender::Html(_) => {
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

#[allow(clippy::too_many_arguments)]
fn render_sidebar_terminals(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    x: usize,
    mut y: usize,
    inner_w: usize,
    bottom: usize,
    regions: &mut HitMap,
) -> usize {
    let Some(terminals) = snapshot.get("terminals").and_then(Value::as_array) else {
        return y;
    };
    if terminals.is_empty() || inner_w < 8 || y + 2 >= bottom {
        return y;
    }
    let title = if spec.sidebar_style == SidebarStyle::Log {
        "// Terminals"
    } else {
        "Terminals"
    };
    let collapsed = view.collapsed_panels.contains("terminals");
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
        if collapsed { "▸" } else { "▾" },
        terminals.len()
    );
    if collapsed && running > 0 {
        header.push_str(&format!(" · {running} running"));
    }
    if collapsed && unread > 0 {
        header.push_str(&format!(" · {unread} unread"));
    }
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
    if collapsed {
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
            label.push_str(&format!("  {unread} unread"));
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

fn render_sidebar(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    sidebar_w: usize,
    content_y: usize,
    height: usize,
    regions: &mut HitMap,
) {
    if sidebar_w == 0 || height <= content_y {
        return;
    }
    let glyphs = spec.glyphs();
    let log = spec.sidebar_style == SidebarStyle::Log;
    let bg_role = if spec.sidebar_style == SidebarStyle::Plain || log {
        "bg"
    } else {
        "surface"
    };
    let bg = widget_surface(theme, view.transparent_background, bg_role, "text");
    fill(
        buffer,
        Rect::new(0, content_y, sidebar_w, height - content_y),
        bg,
    );
    let inner_w = sidebar_w.saturating_sub(2);
    let x = 1usize;
    let mut y = content_y + 1;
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
        .unwrap_or("automata-workspace")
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
    y += 2;
    if y + 2 < height.saturating_sub(6) {
        y = render_sidebar_terminals(
            buffer,
            snapshot,
            theme,
            view,
            spec,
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
    // Subagents and plugin-contributed sidebar panels, space permitting.
    let bottom_reserved = height.saturating_sub(8);
    if y + 2 < bottom_reserved {
        let subagents = snapshot
            .get("subagents")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let heading = if log { "// Subagents" } else { "Subagents" };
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
            count.push_str(&format!(" · {running} running"));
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
                    let (label, state) = match item.as_str() {
                        Some(label) => (label, ""),
                        None => (
                            item.get("label").and_then(Value::as_str).unwrap_or(""),
                            item.get("state").and_then(Value::as_str).unwrap_or(""),
                        ),
                    };
                    if label.is_empty() {
                        continue;
                    }
                    let style = match state {
                        "active" | "running" => fg(theme, "warning").bold(),
                        "complete" | "done" | "ok" | "success" => fg(theme, "success"),
                        "blocked" => fg(theme, "danger").bold(),
                        "cancelled" | "canceled" | "paused" | "pending" => {
                            fg(theme, "muted").italic()
                        }
                        _ => fg(theme, "text"),
                    };
                    let line = if state.is_empty() {
                        label.to_owned()
                    } else {
                        format!("{} {label}", sidebar_state_glyph(state))
                    };
                    write(
                        buffer,
                        x + 1,
                        y,
                        &clip_ellipsis(&line, inner_w.saturating_sub(1)),
                        inner_w.saturating_sub(1),
                        style,
                    );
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
                        let label = item.get(label_key).and_then(Value::as_str).unwrap_or("");
                        let state = item.get(state_key).and_then(Value::as_str).unwrap_or("");
                        if label.is_empty() {
                            continue;
                        }
                        let line = if state.is_empty() {
                            label.to_owned()
                        } else {
                            format!("{label} · {state}")
                        };
                        write(
                            buffer,
                            x + 1,
                            y,
                            &clip_ellipsis(&line, inner_w.saturating_sub(1)),
                            inner_w.saturating_sub(1),
                            muted,
                        );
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
    // Context pinned to the bottom. The backend/plugin fallback occupies the
    // rows below it only when no contributed plugin panel was rendered.
    let ctx = snapshot.get("context").unwrap_or(&Value::Null);
    let percent = context_percent_value(snapshot, ctx, None);
    let percent_label = percent
        .map(|value| format!("{value}%"))
        .unwrap_or_else(|| context_percent_label(ctx));
    let bottom = height.saturating_sub(if rendered_panels { 4 } else { 6 });
    if bottom > y {
        let role = context_meter_role(percent);
        let section = if log { "// Context" } else { "Context" };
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
            &context_tokens_label(snapshot, &ctx),
            inner_w,
            muted,
        );
        if !rendered_panels {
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
    // Vertical divider.
    if spec.divider != DividerStyle::None {
        for row in content_y..height {
            buffer.set(sidebar_w, row, '│', fg(theme, "border"));
        }
    }
}

fn render_orchid_rail(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    rail_w: usize,
    content_y: usize,
    height: usize,
    show_context: bool,
    regions: &mut HitMap,
) {
    let glyphs = spec.glyphs();
    if rail_w == 0 || height <= content_y {
        return;
    }
    fill(
        buffer,
        Rect::new(0, content_y, rail_w, height - content_y),
        widget_surface(theme, view.transparent_background, "surface", "text"),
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
            widget_surface(theme, view.transparent_background, "surface", "text")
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
        snapshot,
        theme,
        view,
        spec,
        inner_x,
        y,
        inner_w,
        height.saturating_sub(10),
        regions,
    );
    // The inspector owns the context block when it is visible; the rail only
    // shows it in layouts without the inspector so the usage appears once.
    let ctx = snapshot.get("context").unwrap_or(&Value::Null);
    let percent = context_percent_value(snapshot, ctx, None);
    let percent_label = percent
        .map(|value| format!("{value}%"))
        .unwrap_or_else(|| context_percent_label(ctx));
    let role = context_meter_role(percent);
    let box_bottom = height.saturating_sub(2);
    let box_top = box_bottom.saturating_sub(4);
    if show_context && box_top > y + 2 {
        fill(
            buffer,
            Rect::new(0, box_top, rail_w - 1, box_bottom - box_top),
            widget_surface(theme, view.transparent_background, "surface-raised", "text"),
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
            &context_tokens_label(snapshot, &ctx),
            inner_w,
            fg(theme, "muted"),
        );
        if show_context {
            if let Some(name) = plugin_display_name(snapshot) {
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
    for row in content_y..height {
        buffer.set(border_x, row, '│', fg(theme, "border"));
    }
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
        widget_surface(theme, view.transparent_background, "surface", "text"),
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
    if y + 3 < bottom {
        label(buffer, y, "CONTEXT WINDOW");
        y += 1;
        let ctx = snapshot.get("context").unwrap_or(&Value::Null);
        let percent = context_percent_value(snapshot, ctx, None);
        let percent_label = percent
            .map(|value| format!("{value}%"))
            .unwrap_or_else(|| context_percent_label(ctx));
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
                    line.push_str(&format!(" · {money} spent"));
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
    if let Some(files) = snapshot.get("changed_files").and_then(Value::as_array) {
        if y + files.len() + 2 < bottom {
            label(buffer, y, &format!("CHANGED FILES · {}", files.len()));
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
    }
    if let Some(recent) = snapshot.get("recent").and_then(Value::as_array) {
        if y + recent.len() + 2 < bottom {
            label(buffer, y, "RECENT");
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
    }
    if let Some(name) = plugin_display_name(snapshot) {
        if bottom >= 3 {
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
    pub fn contains(self, point: TextPoint) -> bool {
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
}

#[derive(Debug, Clone)]
pub(crate) struct ImageSlot {
    pub source: automata_ui::show_media::MediaSource,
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
    pub source: automata_ui::show_media::MediaSource,
    pub label: String,
    pub x: usize,
    pub y: usize,
    pub cols: usize,
    pub rows: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FlowAlign {
    Left,
    #[allow(dead_code)]
    Right(usize),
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
        }
    }
}

fn strip_inline_markers(text: &str) -> String {
    let mut body = text.to_owned();
    for marker in ["## ", "# ", "- ", "**"] {
        body = body.replace(marker, "");
    }
    body
}

fn push_paragraph(
    flow: &mut Vec<FlowLine>,
    text: &str,
    theme: &Theme,
    width_cols: usize,
    base: Style,
    bg: Option<Style>,
    align: FlowAlign,
) {
    for line in wrap(text, width_cols) {
        let spans = inline_spans(&line, theme, base);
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
        });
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
        });
    }
}

fn ordered_item(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let (number, rest) = trimmed.split_once('.')?;
    if number.is_empty() || !number.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    rest.strip_prefix(' ').map(str::trim_start)
}

fn task_item(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))?;
    if let Some(item) = rest.strip_prefix("[ ] ") {
        Some(item)
    } else if let Some(item) = rest
        .strip_prefix("[x] ")
        .or_else(|| rest.strip_prefix("[X] "))
    {
        Some(item)
    } else {
        None
    }
}

/// Inline spans for emphasis, code and links. The label is shown for a link
/// and the destination stays visible as text. ESC controls are replaced with
/// a visible middle dot before reaching the cell buffer.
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
        if !in_code && ch == '[' {
            if let Some(close) = chars[index + 1..].iter().position(|c| *c == ']') {
                let label_end = index + 1 + close;
                if chars.get(label_end + 1) == Some(&'(') {
                    if let Some(paren) = chars[label_end + 2..].iter().position(|c| *c == ')') {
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

fn indented_code_line(line: &str) -> Option<&str> {
    let rest = line
        .strip_prefix("    ")
        .or_else(|| line.strip_prefix('\t'))?;
    let trimmed = rest.trim_start();
    if trimmed.is_empty()
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("> ")
        || trimmed.starts_with('#')
    {
        return None;
    }
    let digit_prefix = trimmed;
    if let Some(position) = digit_prefix.find(". ") {
        if position > 0
            && digit_prefix[..position]
                .chars()
                .all(|ch| ch.is_ascii_digit())
        {
            return None;
        }
    }
    Some(rest)
}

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

#[allow(clippy::too_many_arguments)]
fn push_markdown_cached(
    flow: &mut Vec<FlowLine>,
    view: &ViewState,
    source: &str,
    theme: &Theme,
    wrap_w: usize,
    base: Style,
    bg: Option<Style>,
    align: FlowAlign,
    strip_markers: bool,
) {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    wrap_w.hash(&mut hasher);
    strip_markers.hash(&mut hasher);
    base.hash(&mut hasher);
    bg.hash(&mut hasher);
    align.hash(&mut hasher);
    theme.name.hash(&mut hasher);
    let key = hasher.finish();
    if let Some(cached) = view.markdown_cache.borrow().get(key) {
        flow.extend(cached.iter().cloned());
        return;
    }
    let before = flow.len();
    push_markdown_with_fences(flow, source, theme, wrap_w, base, bg, align, strip_markers);
    let rendered = flow[before..].to_vec();
    view.markdown_cache.borrow_mut().insert(key, rendered);
}

fn inline_style(kind: &automata_ui::markdown::InlineKind, theme: &Theme, base: Style) -> Style {
    use automata_ui::markdown::InlineKind;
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

fn wrapped_inline_lines(
    spans: &[automata_ui::markdown::InlineSpan],
    theme: &Theme,
    width: usize,
    base: Style,
    override_style: Option<Style>,
) -> Vec<Vec<(String, Style)>> {
    let mut hard_lines: Vec<Vec<Vec<(char, Style)>>> = vec![Vec::new()];
    let mut word: Vec<(char, Style)> = Vec::new();
    for span in spans {
        let style = override_style.unwrap_or_else(|| inline_style(&span.kind, theme, base));
        for ch in span.text.chars() {
            if ch == '\n' {
                if !word.is_empty() {
                    hard_lines
                        .last_mut()
                        .expect("hard line")
                        .push(std::mem::take(&mut word));
                }
                hard_lines.push(Vec::new());
            } else if ch.is_whitespace() {
                if !word.is_empty() {
                    hard_lines
                        .last_mut()
                        .expect("hard line")
                        .push(std::mem::take(&mut word));
                }
            } else {
                word.push((ch, style));
            }
        }
    }
    if !word.is_empty() {
        hard_lines.last_mut().expect("hard line").push(word);
    }
    let max_width = width.max(1);
    let mut out = Vec::new();
    for words in hard_lines {
        let mut line: Vec<(char, Style)> = Vec::new();
        let mut line_width = 0usize;
        for word in words {
            let word_width: usize = word
                .iter()
                .map(|(ch, _)| {
                    unicode_width::UnicodeWidthChar::width(*ch)
                        .unwrap_or(1)
                        .max(1)
                })
                .sum();
            if line_width > 0 && line_width + 1 + word_width > max_width {
                out.push(chars_to_spans(std::mem::take(&mut line), base));
                line_width = 0;
            } else if line_width > 0 {
                line.push((' ', base));
                line_width += 1;
            }
            if word_width > max_width {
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
                    let piece_width: usize = piece
                        .iter()
                        .map(|(ch, _)| {
                            unicode_width::UnicodeWidthChar::width(*ch)
                                .unwrap_or(1)
                                .max(1)
                        })
                        .sum();
                    if piece_width > max_width {
                        for (ch, style) in piece {
                            let cw = unicode_width::UnicodeWidthChar::width(ch)
                                .unwrap_or(1)
                                .max(1);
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
                        line_width += unicode_width::UnicodeWidthChar::width(ch)
                            .unwrap_or(1)
                            .max(1);
                        line.push((ch, style));
                    }
                }
            } else {
                for (ch, style) in word {
                    line.push((ch, style));
                    line_width += unicode_width::UnicodeWidthChar::width(ch)
                        .unwrap_or(1)
                        .max(1);
                }
            }
        }
        out.push(chars_to_spans(line, base));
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
    spans: &[automata_ui::markdown::InlineSpan],
    theme: &Theme,
    wrap_w: usize,
    base: Style,
    bg: Option<Style>,
    align: FlowAlign,
    override_style: Option<Style>,
    source_range: Option<(usize, usize)>,
) {
    for chunks in wrapped_inline_lines(spans, theme, wrap_w, base, override_style) {
        let plain: String = chunks.iter().map(|(chunk, _)| chunk.as_str()).collect();
        flow.push(FlowLine {
            text: plain,
            style: base,
            spans: Some(chunks),
            bg,
            align,
            source_range,
            source_block: None,
            image: None,
        });
    }
}

fn push_prefixed_inline(
    flow: &mut Vec<FlowLine>,
    prefix: &str,
    spans: &[automata_ui::markdown::InlineSpan],
    theme: &Theme,
    wrap_w: usize,
    base: Style,
    bg: Option<Style>,
    align: FlowAlign,
    source_range: Option<(usize, usize)>,
) {
    let prefix_width = text_width(prefix);
    let lines = wrapped_inline_lines(
        spans,
        theme,
        wrap_w.saturating_sub(prefix_width).max(1),
        base,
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
            base
        };
        let mut all = vec![(lead.to_owned(), lead_style)];
        all.extend(chunks);
        let plain: String = all.iter().map(|(chunk, _)| chunk.as_str()).collect();
        flow.push(FlowLine {
            text: plain,
            style: base,
            spans: Some(all),
            bg,
            align,
            source_range,
            source_block: None,
            image: None,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn render_markdown_blocks(
    flow: &mut Vec<FlowLine>,
    blocks: &[automata_ui::markdown::MarkdownBlock],
    theme: &Theme,
    wrap_w: usize,
    base: Style,
    bg: Option<Style>,
    align: FlowAlign,
    depth: usize,
) {
    use automata_ui::markdown::MarkdownBlockKind;
    for block in blocks {
        let range = Some((block.range.start, block.range.end));
        match &block.kind {
            MarkdownBlockKind::Paragraph(spans) => {
                push_inline_lines(flow, spans, theme, wrap_w, base, bg, align, None, range);
            }
            MarkdownBlockKind::Heading { spans, .. } => {
                push_inline_lines(
                    flow,
                    spans,
                    theme,
                    wrap_w,
                    base,
                    bg,
                    align,
                    Some(fg(theme, "accent").bold()),
                    range,
                );
            }
            MarkdownBlockKind::CodeBlock { language, text } => {
                if let Some(lang) = language.as_deref().filter(|lang| !lang.trim().is_empty()) {
                    let mut label =
                        FlowLine::plain(format!("  {}", lang.trim()), fg(theme, "muted"));
                    label.source_range = range;
                    flow.push(label);
                }
                let lines = highlighted_fence_lines(
                    text,
                    language.as_deref().unwrap_or(""),
                    theme,
                    wrap_w.saturating_sub(2),
                );
                let before = flow.len();
                push_highlighted_block(
                    flow,
                    lines,
                    base,
                    Some(solid(theme, "surface", "text")),
                    align,
                );
                for line in &mut flow[before..] {
                    line.source_range = range;
                }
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
                    base,
                    bg,
                    align,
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
                render_markdown_list(
                    flow,
                    items,
                    *ordered_start,
                    theme,
                    wrap_w,
                    base,
                    bg,
                    align,
                    depth,
                    range,
                );
            }
            MarkdownBlockKind::Table { header, rows } => {
                let before = flow.len();
                render_table(
                    flow,
                    header,
                    rows,
                    theme,
                    wrap_w,
                    base,
                    fg(theme, "accent").bold(),
                );
                for line in &mut flow[before..] {
                    line.source_range = range;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_markdown_list(
    flow: &mut Vec<FlowLine>,
    items: &[automata_ui::markdown::MarkdownItem],
    ordered_start: Option<u64>,
    theme: &Theme,
    wrap_w: usize,
    base: Style,
    bg: Option<Style>,
    align: FlowAlign,
    depth: usize,
    range: Option<(usize, usize)>,
) {
    use automata_ui::markdown::MarkdownBlockKind;
    let indent = "  ".repeat(depth + 1);
    for (index, item) in items.iter().enumerate() {
        let marker = match ordered_start {
            Some(start) => format!("{}", start + index as u64),
            None => String::from("•"),
        };
        let separator = if ordered_start.is_some() { ". " } else { " " };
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
                            base,
                            bg,
                            align,
                            range,
                        );
                    } else {
                        push_prefixed_inline(
                            flow, &prefix, spans, theme, wrap_w, base, bg, align, range,
                        );
                    }
                    for line in &mut flow[before..] {
                        line.source_range = range;
                    }
                    rendered_any = true;
                }
                MarkdownBlockKind::List {
                    ordered_start,
                    items,
                } => {
                    render_markdown_list(
                        flow,
                        items,
                        *ordered_start,
                        theme,
                        wrap_w,
                        base,
                        bg,
                        align,
                        depth + 1,
                        range,
                    );
                    rendered_any = true;
                }
                _ => {
                    let before = flow.len();
                    render_markdown_blocks(
                        flow,
                        std::slice::from_ref(block),
                        theme,
                        wrap_w.saturating_sub(indent.chars().count()),
                        base,
                        bg,
                        align,
                        depth,
                    );
                    for line in &mut flow[before..] {
                        line.source_range = range;
                    }
                    rendered_any = true;
                }
            }
        }
        if !rendered_any {
            let mut line = FlowLine::plain(prefix, base);
            line.source_range = range;
            flow.push(line);
        }
    }
}

/// Render Markdown through the shared CommonMark/GFM display model, keeping
/// block and inline source byte ranges for selection and source copy.
#[allow(clippy::too_many_arguments)]
fn push_markdown_with_fences(
    flow: &mut Vec<FlowLine>,
    source: &str,
    theme: &Theme,
    wrap_w: usize,
    base: Style,
    bg: Option<Style>,
    align: FlowAlign,
    strip_markers: bool,
) {
    let _ = strip_markers;
    let document = automata_ui::markdown::parse_markdown(source);
    render_markdown_blocks(flow, &document.blocks, theme, wrap_w, base, bg, align, 0);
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
                });
            }
        } else {
            let lines = if let Some(language) = language {
                highlighted_code_lines_for(content, language, theme, wrap_w.saturating_sub(2))
            } else {
                highlighted_fence_lines(content, explicit_language, theme, wrap_w.saturating_sub(2))
            };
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

#[allow(clippy::too_many_lines)]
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
    });
}

const SHOW_INDENT: &str = "  ";

/// Reserve a block of rows for one inline image overlay.
fn push_image_slot(
    flow: &mut Vec<FlowLine>,
    source: automata_ui::show_media::MediaSource,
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
                source: source.clone(),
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

fn show_table_pad(text: &str, width: usize, right: bool) -> String {
    let clipped = clip_ellipsis(text, width);
    let pad = width.saturating_sub(text_width(&clipped));
    if right {
        format!("{}{clipped}", " ".repeat(pad))
    } else {
        format!("{clipped}{}", " ".repeat(pad))
    }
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
        .map(|items| items.iter().map(show_cell_text).collect())
        .unwrap_or_default();
    let rows: Vec<Vec<String>> = value
        .get("rows")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_array)
                .map(|cells| cells.iter().map(show_cell_text).collect())
                .collect()
        })
        .unwrap_or_default();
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
    let right_aligned: Vec<bool> = (0..visible)
        .map(|col| {
            let mut any = false;
            for row in &rows {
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
        .collect();
    let format_row = |cells: &[String]| -> String {
        (0..visible)
            .map(|col| {
                let cell = cells.get(col).map_or("", String::as_str);
                show_table_pad(cell, widths[col], right_aligned[col])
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

#[allow(clippy::too_many_arguments)]
fn push_show_tree_node(
    flow: &mut Vec<FlowLine>,
    nodes: &[Value],
    children: &[Vec<usize>],
    index: usize,
    ancestors: &[bool],
    last: bool,
    wrap_w: usize,
    theme: &Theme,
    base: Style,
    accent: Style,
    bg: Option<Style>,
) {
    let node = &nodes[index];
    let mut guide = String::from("  ");
    for ancestor_last in ancestors {
        guide.push_str(if *ancestor_last { "   " } else { "\u{2502}  " });
    }
    guide.push_str(if last {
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
        line.push_str(&format!(" +{added}"));
    }
    if let Some(removed) = node.get("removed").and_then(Value::as_u64) {
        line.push_str(&format!(" -{removed}"));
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
    next_ancestors.push(last);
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
            child_last,
            wrap_w,
            theme,
            base,
            accent,
            bg,
        );
    }
}

#[allow(clippy::too_many_arguments)]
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
            flow, &nodes, &children, *index, &ancestors, last, wrap_w, theme, base, accent, bg,
        );
    }
    (root.to_owned(), count)
}
#[allow(clippy::too_many_lines)]
fn push_show_block(
    flow: &mut Vec<FlowLine>,
    block: &Value,
    theme: &Theme,
    wrap_w: usize,
    transparent: bool,
) {
    let base = fg(theme, "text");
    let muted = fg(theme, "muted");
    let accent = fg(theme, "accent");
    let surface = if transparent {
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
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let to_user = targets.is_empty() || targets.iter().any(|target| target == "user");
    let to_context = targets.iter().any(|target| target == "context");

    if to_user || to_context {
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
                    base,
                    surface,
                    FlowAlign::Left,
                    true,
                );
                indent_flow_lines(flow, start, base);
            }
            "latex" => {
                let source = value.as_str().unwrap_or(fallback);
                show_packet_line(flow, "show \u{00b7} latex", header_style, surface);
                let rendered = automata_ui::math::render_latex(source);
                push_show_plain(flow, &rendered, wrap_w, accent, surface);
            }
            "image" => match automata_ui::show_media::parse_image(value) {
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
                    if crate::image_protocol::is_pixel(
                        crate::image_protocol::GraphicsProtocol::detect(),
                    ) {
                        push_image_slot(
                            flow,
                            image.source.clone(),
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
            },
            "video" => match automata_ui::show_media::parse_video(value) {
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
                        && crate::image_protocol::is_pixel(
                            crate::image_protocol::GraphicsProtocol::detect(),
                        )
                    {
                        push_image_slot(flow, poster.clone(), &poster.label(), 10, base, surface);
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
            },
            "log" => {
                let lines: Vec<String> =
                    if let Some(items) = value.get("lines").and_then(Value::as_array) {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    } else {
                        fallback.lines().map(str::to_owned).collect()
                    };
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
            "diff" => {
                let start = flow.len();
                let (path, added, removed) =
                    push_show_diff(flow, value, theme, wrap_w, muted, surface);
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
                let (root, count) =
                    push_show_tree(flow, value, wrap_w, theme, base, accent, surface);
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
            _ => {
                show_packet_line(
                    flow,
                    &format!("show \u{00b7} {show_kind}"),
                    header_style,
                    surface,
                );
                push_show_plain(flow, fallback, wrap_w, base, surface);
            }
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

#[allow(clippy::too_many_arguments)]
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
        mut flow,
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

    // Header (before the first transcript block, e.g. terminal summary) stays
    // at the top; prefix blocks follow; the previous suffix lines move after.
    let mut merged_flow = Vec::with_capacity(flow.len() + prefix_flow_len);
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

    let header_flow = cut.flow;
    let mut merged_syntax = std::collections::BTreeMap::new();
    for (line, value) in syntax_lines {
        let line = if line >= cut.flow {
            line + prefix_flow_len
        } else {
            line
        };
        merged_syntax.insert(line, value);
    }
    for (line, value) in prefix_syntax {
        merged_syntax.insert(line + header_flow, value);
    }
    let mut merged_toggles = std::collections::BTreeMap::new();
    for (line, value) in toggle_lines {
        let line = if line >= cut.flow {
            line + prefix_flow_len
        } else {
            line
        };
        merged_toggles.insert(line, value);
    }
    for (line, value) in prefix_toggles {
        merged_toggles.insert(line + header_flow, value);
    }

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

#[allow(clippy::too_many_arguments)]
fn push_markdown_source(
    flow: &mut Vec<FlowLine>,
    view: &ViewState,
    source: &str,
    theme: &Theme,
    wrap_w: usize,
    base: Style,
    bg: Option<Style>,
    align: FlowAlign,
    strip_markers: bool,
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
        base,
        bg,
        align,
        strip_markers,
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

const MAX_RENDERED_TERMINAL_EVENTS: usize = 512;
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
    numbered: bool,
) -> String {
    let mut label = if numbered {
        format!(" {:02} {id} \u{00b7} {state} ", index + 1)
    } else {
        format!(" {id} \u{00b7} {state} ")
    };
    if unread > 0 {
        label.push_str(&format!("\u{00b7} {unread} unread "));
    }
    label
}

/// Lay out terminal tabs for the Terminals view: (index, row, x, width) plus
/// the number of rows occupied.
pub(crate) fn terminal_tab_layout(
    snapshot: &Value,
    width: usize,
    numbered: bool,
) -> (Vec<(usize, usize, usize, usize)>, usize) {
    let terminals = terminal_list(snapshot);
    let width = width.max(1);
    let gap = if numbered { 0usize } else { 1usize };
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
        let label = terminal_tab_label(index, id, state, unread, numbered);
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

fn terminal_tools_executed(terminal: &Value) -> Vec<String> {
    let mut tools: Vec<String> = Vec::new();
    let mut push_tool = |raw: &str| {
        let name = terminal_sanitize(raw.trim(), 96);
        if name.is_empty() {
            return;
        }
        if !tools.contains(&name) && tools.len() < 32 {
            tools.push(name);
        }
    };
    if let Some(items) = terminal.get("tools_executed").and_then(Value::as_array) {
        for item in items {
            if let Some(name) = item.as_str() {
                push_tool(name);
            }
        }
    }
    for event in terminal
        .get("events")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if matches!(
            event.get("kind").and_then(Value::as_str),
            Some("tool_called" | "tool_executed")
        ) && let Some(name) = event
            .get("payload")
            .and_then(|payload| payload.get("tool"))
            .and_then(Value::as_str)
        {
            push_tool(name);
        }
    }
    tools
}

fn terminal_tools_line(terminal: &Value) -> String {
    let tools = terminal_tools_executed(terminal);
    if tools.is_empty() {
        return String::from("  REPL-Tools: none");
    }
    let shown = tools
        .iter()
        .take(16)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if tools.len() > 16 {
        format!(
            "  REPL-Tools: {shown} (+{} more)",
            tools.len().saturating_sub(16)
        )
    } else {
        format!("  REPL-Tools: {shown}")
    }
}

fn terminal_switcher_lines(
    terminals: &[Value],
    theme: &Theme,
    width: usize,
    selected: Option<usize>,
) -> Vec<(String, Style)> {
    if terminals.is_empty() {
        return Vec::new();
    }
    let mut parts = Vec::new();
    for (index, terminal) in terminals.iter().enumerate() {
        let id = terminal.get("id").and_then(Value::as_str).unwrap_or("main");
        let state = terminal
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("idle");
        let unread = terminal.get("unread").and_then(Value::as_u64).unwrap_or(0);
        let marker = if selected == Some(index) { "▸ " } else { "" };
        let mut part = format!("{marker}[{id}] {state}");
        if unread > 0 {
            part.push_str(&format!(" {unread} unread"));
        }
        parts.push(part);
    }
    let line = format!("TERMINALS  {}", parts.join("  ·  "));
    let style = fg(theme, "accent").bold();
    wrap(&line, width)
        .into_iter()
        .map(|line| (line, style))
        .collect()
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
                let line = match generation {
                    Some(generation) => {
                        format!("    {seq} {kind} {cursor} [{generation}] {text}")
                    }
                    None => format!("    {seq} {kind} {cursor} {text}"),
                };
                for wrapped in wrap(&line, width) {
                    lines.push((wrapped, fg(theme, "muted")));
                }
            }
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

pub(crate) fn terminal_focus_line(
    _snapshot: &Value,
    _theme: &Theme,
    _width: usize,
    _selected: usize,
) -> usize {
    0
}

pub(crate) fn terminal_view_lines(
    snapshot: &Value,
    theme: &Theme,
    width: usize,
) -> Vec<(String, Style)> {
    terminal_view_lines_selected(snapshot, theme, width, None)
}

pub(crate) fn terminal_view_lines_selected(
    snapshot: &Value,
    theme: &Theme,
    width: usize,
    selected_terminal: Option<usize>,
) -> Vec<(String, Style)> {
    let terminals = terminal_list(snapshot);
    if terminals.is_empty() {
        return Vec::new();
    }
    let observer = snapshot
        .get("read_only")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || snapshot
            .get("observer")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let fg_style = fg(theme, "text");
    let muted = fg(theme, "muted");
    let accent = fg(theme, "accent");
    let success = fg(theme, "success");
    let danger = fg(theme, "danger");
    let warning = fg(theme, "warning");
    let add_style = fg(theme, "diff-add");
    let remove_style = fg(theme, "diff-remove");
    let wrap_w = width.saturating_sub(4).max(16);
    let mut lines: Vec<(String, Style)> = Vec::new();
    if observer {
        lines.push((
            String::from("OBSERVER · READ-ONLY · no input/run/terminate"),
            warning.bold(),
        ));
    }
    let terminals: Vec<Value> = match selected_terminal {
        Some(index) => terminals.get(index).cloned().into_iter().collect(),
        None => terminals,
    };
    if selected_terminal.is_none() {
        lines.extend(terminal_switcher_lines(&terminals, theme, width, None));
    }
    for terminal in &terminals {
        let id = terminal.get("id").and_then(Value::as_str).unwrap_or("main");
        let purpose = terminal
            .get("purpose")
            .and_then(Value::as_str)
            .unwrap_or("python terminal");
        let state = terminal
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("idle");
        let unread = terminal.get("unread").and_then(Value::as_u64).unwrap_or(0);
        let read_only = observer
            || terminal
                .get("read_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let mut header = format!("[{id}] {purpose} · {state}");
        if unread > 0 {
            header.push_str(&format!(" · {unread} unread"));
        }
        if read_only {
            header.push_str(" · READ-ONLY");
        }
        let state_style = match state {
            "running" => warning.bold(),
            "exited" => success.bold(),
            "interrupted" | "terminated" => danger.bold(),
            _ => accent.bold(),
        };
        lines.push((header, state_style));
        if selected_terminal.is_some() {
            for wrapped in wrap(&terminal_tools_line(terminal), wrap_w) {
                lines.push((wrapped, muted));
            }
        }
        if let Some(events) = terminal.get("events").and_then(Value::as_array) {
            let start = if events.len() > MAX_RENDERED_TERMINAL_EVENTS {
                let cutoff = events.len() - MAX_RENDERED_TERMINAL_EVENTS;
                events[cutoff..]
                    .iter()
                    .position(|event| {
                        event.get("kind").and_then(Value::as_str) == Some("run_started")
                    })
                    .map_or(cutoff, |offset| cutoff + offset)
            } else {
                0
            };
            if start > 0 {
                lines.push((
                    format!("  {start} earlier event(s) omitted; bounded transcript rendering"),
                    muted,
                ));
            }
            for event in &events[start..] {
                let kind = event
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let payload = event.get("payload").cloned().unwrap_or(Value::Null);
                match kind {
                    "run_started" => {
                        let run_id = payload
                            .get("run_id")
                            .and_then(Value::as_str)
                            .unwrap_or("run");
                        lines.push((format!("  ── run {run_id} ──"), muted));
                        let code = terminal_sanitize(
                            payload.get("text").and_then(Value::as_str).unwrap_or(""),
                            4096,
                        );
                        for line in code.lines() {
                            for wrapped in wrap(line, wrap_w) {
                                lines.push((format!("  > {wrapped}"), fg_style));
                            }
                        }
                    }
                    "output_delta" => {
                        let text = terminal_sanitize(
                            payload.get("text").and_then(Value::as_str).unwrap_or(""),
                            8192,
                        );
                        for line in text.lines() {
                            for wrapped in wrap(line, wrap_w) {
                                lines.push((format!("  {wrapped}"), fg_style));
                            }
                        }
                    }
                    "semantic_cell" => {
                        let cell = payload
                            .get("cell")
                            .and_then(Value::as_str)
                            .unwrap_or("semantic");
                        match cell {
                            "diff" => {
                                let path =
                                    payload.get("path").and_then(Value::as_str).unwrap_or("");
                                let summary = payload
                                    .get("summary")
                                    .and_then(Value::as_str)
                                    .unwrap_or("diff");
                                lines.push((
                                    format!("  diff {path} · {}", terminal_sanitize(summary, 120)),
                                    accent.bold(),
                                ));
                                let diff = terminal_sanitize(
                                    payload.get("diff").and_then(Value::as_str).unwrap_or(""),
                                    8192,
                                );
                                for line in diff.lines() {
                                    let style = if line.starts_with('+') {
                                        add_style
                                    } else if line.starts_with('-') {
                                        remove_style
                                    } else {
                                        muted
                                    };
                                    for wrapped in wrap(line, wrap_w) {
                                        lines.push((format!("  {wrapped}"), style));
                                    }
                                }
                            }
                            "table" => {
                                let columns: Vec<String> = payload
                                    .get("columns")
                                    .and_then(Value::as_array)
                                    .map(|items| {
                                        items
                                            .iter()
                                            .take(16)
                                            .map(|item| terminal_sanitize(&item.to_string(), 64))
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                lines.push((
                                    format!("  table · {}", columns.join(" │ ")),
                                    accent.bold(),
                                ));
                                if let Some(rows) = payload.get("rows").and_then(Value::as_array) {
                                    for row in rows.iter().take(32) {
                                        if let Some(cells) = row.as_array() {
                                            let text = cells
                                                .iter()
                                                .take(16)
                                                .map(|cell| {
                                                    terminal_sanitize(&cell.to_string(), 64)
                                                })
                                                .collect::<Vec<_>>()
                                                .join(" │ ");
                                            lines.push((format!("  {text}"), fg_style));
                                        }
                                    }
                                }
                            }
                            "markdown" => {
                                let text = terminal_sanitize(
                                    payload.get("text").and_then(Value::as_str).unwrap_or(""),
                                    8192,
                                );
                                for line in text.lines() {
                                    for wrapped in wrap(line, wrap_w) {
                                        lines.push((format!("  {wrapped}"), fg_style));
                                    }
                                }
                            }
                            _ => {
                                let text = terminal_sanitize(&payload.to_string(), 512);
                                lines.push((format!("  [{cell}] {text}"), muted));
                            }
                        }
                    }
                    "run_finished" => {
                        let run_state = payload
                            .get("run_state")
                            .and_then(Value::as_str)
                            .unwrap_or("done");
                        lines.push((format!("  run finished · {run_state}"), muted));
                        if let Some(exception) = payload
                            .get("exception")
                            .and_then(Value::as_str)
                            .filter(|value| !value.is_empty())
                        {
                            for line in terminal_sanitize(exception, 4096).lines() {
                                for wrapped in wrap(line, wrap_w) {
                                    lines.push((format!("  {wrapped}"), danger));
                                }
                            }
                        }
                    }
                    "terminal_state" => {
                        lines.push((format!("  {}", terminal_fallback(event)), muted));
                    }
                    _ => {
                        for line in terminal_fallback(event).lines() {
                            lines.push((format!("  {line}"), muted));
                        }
                    }
                }
            }
        }
        lines.push((String::new(), fg_style));
    }
    if selected_terminal.is_some() {
        lines.extend(replay_journal_lines(
            snapshot,
            &terminals,
            theme,
            wrap_w.saturating_add(2),
        ));
    }
    lines
}

thread_local! {
    static CONVERSATION_CACHE: std::cell::RefCell<Option<(ConversationKey, std::rc::Rc<ConversationDocument>)>> =
        const { std::cell::RefCell::new(None) };
}

fn conversation_document(
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    area: Rect,
    style: &str,
) -> std::rc::Rc<ConversationDocument> {
    let terminals_present = snapshot
        .get("terminals")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty());
    let key = if view.theme_editor.is_some() || view.picker.as_deref() == Some("theme") {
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
            transparent: view.transparent_background,
            terminals_present,
            terminal_summary: terminal_summary_fingerprint(snapshot),
        })
    };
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
    // Permission asks stay below every transcript block, including cells that
    // arrive after the ask. Display-only ordering; the original block index is
    // preserved for actions, selection and rewind. Fingerprints align the
    // previous document's rendered prefix with the current display order. The
    // partition is linear: non-permission blocks keep index order, then the
    // visible permission asks keep index order.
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
    // A new generation with the same layout can reuse the unchanged transcript
    // prefix in place instead of re-wrapping every historical block. The
    // terminal summary fingerprint is part of same_layout, so a summary change
    // rebuilds the document while an unchanged summary is reused like any
    // other leading content.
    let mut seeded: Option<ConversationDocument> = if view.render_generation.is_some() {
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
    let mut build = move || {
        let glyphs = spec.glyphs();
        let fg_style = fg(theme, "text");
        let muted = fg(theme, "muted");
        let accent = fg(theme, "accent");
        let success = fg(theme, "success");
        let danger = fg(theme, "danger");
        let warning = fg(theme, "warning");
        let border = fg(theme, "border");
        let surface = solid(theme, "surface", "text");
        let raised = solid(theme, "surface-raised", "text");
        let wrap_w = area.w.saturating_sub(4).max(16);
        let gutter = if spec.line_numbers { 5 } else { 1 };
        let mut seeded_existing = seeded.is_some();
        let mut keep_blocks = 0usize;
        let mut render_limit = usize::MAX;
        let mut prepend_doc: Option<ConversationDocument> = None;
        let (mut flow, mut syntax_lines, mut toggle_lines, mut actions, mut sources, mut spans) =
            if let Some(previous) = seeded.take() {
                // An older page was prepended while scrolling back: the new
                // order starts with the older blocks followed by the entire
                // previously rendered window. Render just the new prefix and
                // reattach the old document after it.
                let prepend_align = previous.blocks.first().and_then(|first| {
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
                                    span.global_index == global_index
                                        && span.fingerprint == fingerprint
                                })
                        })
                });
                if let Some(align) = prepend_align {
                    prepend_doc = Some(previous);
                    render_limit = align;
                    // The terminal summary header is part of the previous
                    // document and is merged with it; skip rendering a second.
                    seeded_existing = true;
                    (
                        Vec::new(),
                        std::collections::BTreeMap::new(),
                        std::collections::BTreeMap::new(),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                    )
                } else {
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
                    let mut owned_sources = std::rc::Rc::try_unwrap(sources)
                        .unwrap_or_else(|sources| (*sources).clone());
                    let drop_blocks = match order.first().copied() {
                        Some((_, first_global, first_fingerprint)) => blocks
                            .iter()
                            .position(|span| {
                                span.global_index == first_global
                                    && span.fingerprint == first_fingerprint
                            })
                            .unwrap_or(0),
                        None => 0,
                    };
                    let mut offset = ConversationBoundary::default();
                    if drop_blocks > 0 {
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
                        offset = cut;
                    }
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
                    keep_blocks = keep;
                    (
                        flow,
                        syntax_lines,
                        toggle_lines,
                        actions,
                        owned_sources,
                        blocks,
                    )
                }
            } else {
                (
                    Vec::new(),
                    std::collections::BTreeMap::new(),
                    std::collections::BTreeMap::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                )
            };
        let has_terminals = snapshot
            .get("terminals")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty());
        if !seeded_existing && has_terminals {
            let terminals = terminal_list(snapshot);
            let running = terminals
                .iter()
                .filter(|terminal| terminal.get("state").and_then(Value::as_str) == Some("running"))
                .count();
            let unread: u64 = terminals
                .iter()
                .filter_map(|terminal| terminal.get("unread").and_then(Value::as_u64))
                .sum();
            let summary_bg = if view.transparent_background {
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
        if let Some(blocks) = transcript_blocks {
            let mut skip_until = 0usize;
            for (position, (block_index, global_index, fingerprint)) in
                order.iter().copied().enumerate()
            {
                if position >= render_limit {
                    break;
                }
                if position < keep_blocks {
                    continue;
                }
                let block = &blocks[block_index];
                let block_kind = text(block, "type");
                if position < skip_until && !matches!(block_kind, "say" | "closing") {
                    spans.push(BlockSpan {
                        global_index,
                        fingerprint,
                        start: ConversationBoundary {
                            flow: flow.len(),
                            actions: actions.len(),
                            sources: sources.len(),
                        },
                    });
                    continue;
                }
                let block_start = flow.len();
                let block_boundary = ConversationBoundary {
                    flow: flow.len(),
                    actions: actions.len(),
                    sources: sources.len(),
                };
                if position < skip_until && !matches!(block_kind, "say" | "closing") {
                    spans.push(BlockSpan {
                        global_index,
                        fingerprint,
                        start: block_boundary,
                    });
                    continue;
                }
                match block_kind {
                    "section" => {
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
                        let mut header =
                            format!("{marker} {title} · {tools} tools · {thinkings} thinkings");
                        if !summary.is_empty() {
                            header.push_str(" · ");
                            header.push_str(&summary);
                        }
                        let index = flow.len();
                        toggle_lines.insert(index, format!("show:toggle:{section_id}"));
                        flow.push(FlowLine::plain(header, accent.bold()));
                        flow.push(FlowLine::plain("", fg_style));
                        if !expanded {
                            skip_until = end_position;
                        }
                    }
                    "user" => {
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
                        let mut label_line =
                            FlowLine::styled(label, accent.bold(), Some(bubble_bg), align);
                        if spec.tabs == TabStyle::Numbered {
                            label_line.style = warning.bold();
                        }
                        flow.push(label_line);
                        push_markdown_source(
                            &mut flow,
                            view,
                            text(block, "text"),
                            theme,
                            bubble_w.saturating_sub(4),
                            fg_style,
                            Some(bubble_bg),
                            align,
                            false,
                            &mut sources,
                        );
                        flow.push(FlowLine::plain("", fg_style));
                    }
                    "system" => {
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
                    "thought" => {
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
                            continue;
                        }
                        let expanded = view.expanded_shows.contains(&thought_id);
                        let seconds = block.get("seconds").and_then(Value::as_f64).map_or_else(
                            String::new,
                            |seconds| {
                                if seconds < 0.05 {
                                    String::from(" · <0.1s")
                                } else {
                                    format!(" · {seconds:.1}s")
                                }
                            },
                        );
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
                    }
                    "recap" => {
                        for line in wrap(text(block, "text"), wrap_w) {
                            flow.push(FlowLine::plain(line, muted));
                        }
                        flow.push(FlowLine::plain("", fg_style));
                    }
                    "say" => {
                        let say_kind = text(block, "say_kind");
                        let block_title = text(block, "title");
                        if !block_title.is_empty() {
                            let title = if spec.upper_labels {
                                block_title.to_uppercase()
                            } else {
                                block_title.to_owned()
                            };
                            flow.push(FlowLine::plain(title, accent.bold()));
                        }
                        match say_kind {
                            "math" => {
                                let math_w = wrap_w.saturating_sub(4).max(24);
                                let top =
                                    format!("┌ math {}", "─".repeat(math_w.saturating_sub(7)));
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
                            "diagram" => {
                                let labels: Vec<String> = block
                                    .get("labels")
                                    .and_then(Value::as_array)
                                    .map(|items| {
                                        items
                                            .iter()
                                            .filter_map(Value::as_str)
                                            .map(str::to_owned)
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                let flow_text = labels.join(&format!(" {} ", glyphs.arrow));
                                for line in wrap(&format!("[diagram] {flow_text}"), wrap_w) {
                                    flow.push(FlowLine::plain(line, fg_style));
                                }
                                let caption = text(block, "caption");
                                if !caption.is_empty() {
                                    flow.push(FlowLine::plain(caption.to_owned(), muted));
                                }
                            }
                            _ => {
                                push_markdown_source(
                                    &mut flow,
                                    view,
                                    text(block, "text"),
                                    theme,
                                    wrap_w,
                                    fg_style,
                                    None,
                                    FlowAlign::Left,
                                    true,
                                    &mut sources,
                                );
                            }
                        }
                        push_say_artifacts(&mut flow, block, theme, wrap_w, fg_style);
                        flow.push(FlowLine::plain("", fg_style));
                    }
                    "closing" => {
                        let prose = text(block, "prose");
                        if !prose.is_empty() {
                            push_markdown_source(
                                &mut flow,
                                view,
                                prose,
                                theme,
                                wrap_w,
                                fg_style,
                                None,
                                FlowAlign::Left,
                                false,
                                &mut sources,
                            );
                        }
                        flow.push(FlowLine::plain("Closing", accent.bold()));
                        push_markdown_source(
                            &mut flow,
                            view,
                            text(block, "summary"),
                            theme,
                            wrap_w,
                            fg_style,
                            None,
                            FlowAlign::Left,
                            false,
                            &mut sources,
                        );
                        let list = |label: &str, key: &str, flow: &mut Vec<FlowLine>| {
                            let items: Vec<&str> = block
                                .get(key)
                                .and_then(Value::as_array)
                                .map(|entries| {
                                    entries
                                        .iter()
                                        .filter_map(Value::as_str)
                                        .filter(|entry| !entry.trim().is_empty())
                                        .collect()
                                })
                                .unwrap_or_default();
                            if items.is_empty() {
                                return;
                            }
                            flow.push(FlowLine::plain(label.to_owned(), accent.bold()));
                            for item in items {
                                for (index, line) in
                                    wrap(item, wrap_w.saturating_sub(2)).into_iter().enumerate()
                                {
                                    let prefix = if index == 0 { "- " } else { "  " };
                                    flow.push(FlowLine::plain(format!("{prefix}{line}"), muted));
                                }
                            }
                        };
                        list("Suggestions", "suggestions", &mut flow);
                        list("Questions", "questions", &mut flow);
                        flow.push(FlowLine::plain("", fg_style));
                    }
                    "show" => {
                        push_show_block(
                            &mut flow,
                            block,
                            theme,
                            wrap_w,
                            view.transparent_background,
                        );
                    }
                    "cell" => {
                        let n = block.get("n").and_then(Value::as_u64).unwrap_or(0);
                        let state = text(block, "state");
                        let key = cell_key(block, global_index);
                        let default_open = cell_default_expanded(block);
                        let expanded = view.cell_is_expanded(&key, default_open);
                        let summary = cell_summary(block);
                        let summary_suffix = if summary.is_empty() {
                            String::new()
                        } else {
                            format!(" \u{00b7} {summary}")
                        };
                        let marker = if expanded { "\u{25be}" } else { "\u{25b8}" };
                        let state_label = match state {
                            "error" => "FAILED",
                            "cancelled" => "CANCELLED",
                            "running" => "RUNNING",
                            _ => "DONE",
                        };
                        let state_style = match state {
                            "error" => danger.bold(),
                            "cancelled" | "running" => warning.bold(),
                            _ => success.bold(),
                        };
                        let rerun = block
                            .get("rerun_of")
                            .and_then(Value::as_u64)
                            .map(|of| format!("  (rerun of cell {of})"))
                            .unwrap_or_default();
                        let repl_style = view.repl_style();
                        let bare = spec.code_style == CodeStyle::Bare
                            || repl_style == crate::style::ReplStyle::Ledger;
                        let cell_bg = if bare || view.transparent_background {
                            None
                        } else {
                            Some(surface)
                        };
                        let header_bg = if view.transparent_background {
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
                                format!(
                                    " {marker} REPL cell {n} \u{00b7} {state_label}{rerun}{summary_suffix} "
                                )
                            }
                            crate::style::ReplStyle::Ledger => {
                                format!(
                                    " {marker} REPL cell {n}  {state_label}{rerun}{summary_suffix}"
                                )
                            }
                            crate::style::ReplStyle::Instrument => {
                                format!(
                                    " {marker} [{n}] REPL cell \u{00b7} {state_label}{rerun}{summary_suffix}"
                                )
                            }
                        };
                        let code = text(block, "code");
                        let stdout = text(block, "stdout");
                        let result = text(block, "result");
                        let traceback = text(block, "traceback");
                        let annotations: Vec<&str> = block
                            .get("annotations")
                            .and_then(Value::as_array)
                            .map(|items| items.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        let has_output = !stdout.trim().is_empty()
                            || !result.trim().is_empty()
                            || !traceback.trim().is_empty()
                            || !annotations.is_empty();
                        let has_body = !code.is_empty() || has_output;
                        let header_line = flow.len();
                        if has_body {
                            toggle_lines.insert(header_line, format!("cell:toggle:{key}"));
                        }
                        flow.push(FlowLine::styled(
                            header,
                            state_style,
                            header_bg.or(cell_bg),
                            FlowAlign::Left,
                        ));
                        flow.push(FlowLine::styled(
                            "\u{2500}".repeat(wrap_w.saturating_sub(2).max(1)),
                            border,
                            header_bg.or(cell_bg),
                            FlowAlign::Left,
                        ));
                        if expanded {
                            if !code.is_empty() {
                                let language = Language::detect(text(block, "language"))
                                    .unwrap_or(Language::Python);
                                let gutter = match repl_style {
                                    crate::style::ReplStyle::Instrument => ("\u{2502} ", border),
                                    _ => ("  ", border),
                                };
                                for spans in highlighted_code_lines_for(
                                    code,
                                    language,
                                    theme,
                                    wrap_w.saturating_sub(3),
                                ) {
                                    let mut prefixed = vec![(gutter.0.to_owned(), gutter.1)];
                                    prefixed.extend(spans);
                                    let plain: String =
                                        prefixed.iter().map(|(chunk, _)| chunk.as_str()).collect();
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
                                    });
                                }
                            }
                            if has_output {
                                flow.push(FlowLine::styled(
                                    "\u{2500}".repeat(wrap_w.saturating_sub(4).max(1)),
                                    border,
                                    cell_bg,
                                    FlowAlign::Left,
                                ));
                            }
                            if !stdout.trim().is_empty() {
                                for line in wrap(stdout.trim_end(), wrap_w.saturating_sub(3)) {
                                    let prefix =
                                        if repl_style == crate::style::ReplStyle::Instrument {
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
                            flow.push(FlowLine::styled(
                                "\u{2500}".repeat(wrap_w.saturating_sub(2).max(1)),
                                border,
                                cell_bg,
                                FlowAlign::Left,
                            ));
                        } else if state == "running" {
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
                        flow.push(FlowLine::plain("", fg_style));
                    }
                    "permission" => {
                        let state = text(block, "state");
                        let action = text(block, "action");
                        if action == "operator.ask" {
                            let (state_label, state_style) = match state {
                                "answered" => ("Question answered", success.bold()),
                                "declined" => ("Question declined", danger.bold()),
                                "cancelled" => ("Question cancelled", muted),
                                "expired" => ("Question expired", muted),
                                "pending" => ("Question pending", warning.bold()),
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
                                .map(|items| items.iter().filter_map(Value::as_str).collect())
                                .unwrap_or_default();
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
                            flow.push(FlowLine::plain("", fg_style));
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
                            flow.push(FlowLine::plain("", fg_style));
                        }
                    }
                    _ => {
                        for line in wrap(text(block, "text"), wrap_w) {
                            flow.push(FlowLine::plain(line, fg_style));
                        }
                        flow.push(FlowLine::plain("", fg_style));
                    }
                }
                if matches!(
                    block_kind,
                    "user" | "say" | "closing" | "thought" | "system"
                ) {
                    for line in block_start..flow.len() {
                        actions.push(ActionRegion {
                            line,
                            x_off: 0,
                            width: 0,
                            id: format!("message:{global_index}"),
                        });
                    }
                }
                spans.push(BlockSpan {
                    global_index,
                    fingerprint,
                    start: block_boundary,
                });
            }
        }
        if let Some(previous) = prepend_doc.take() {
            let (
                merged_flow,
                merged_syntax,
                merged_toggles,
                merged_actions,
                merged_sources,
                merged_spans,
            ) = merge_prepended_document(
                flow,
                syntax_lines,
                toggle_lines,
                actions,
                sources,
                spans,
                previous,
            );
            flow = merged_flow;
            syntax_lines = merged_syntax;
            toggle_lines = merged_toggles;
            actions = merged_actions;
            sources = merged_sources;
            spans = merged_spans;
        }
        let transcript_end = ConversationBoundary {
            flow: flow.len(),
            actions: actions.len(),
            sources: sources.len(),
        };
        // Queued prompts render as message bubbles: pending items use warning
        // styling with edit/cancel controls, claimed items use the sending
        // style, and a claimed item already present as a transcript message is
        // not drawn twice.
        if let Some(queue) = snapshot.get("queue").and_then(Value::as_array) {
            let paused = snapshot
                .get("queue_paused")
                .and_then(Value::as_str)
                .filter(|reason| !reason.is_empty());
            let transcript = snapshot
                .get("transcript")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            let items: Vec<automata_ui::projection::QueueItemProjection> = queue
                .iter()
                .filter_map(automata_ui::projection::QueueItemProjection::from_json)
                .collect();
            let bubble_w = area.w;
            let align = FlowAlign::Left;
            let line_base: usize = gutter;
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
                    label.push_str(&format!(" · paused: {reason}"));
                }
                if !item.attachments.is_empty() {
                    label.push_str(&format!(" · {} attachment(s)", item.attachments.len()));
                }
                let label_style = if item.claimed {
                    accent.bold()
                } else {
                    warning.bold()
                };
                flow.push(FlowLine::styled(label, label_style, Some(bubble_bg), align));
                push_markdown_source(
                    &mut flow,
                    view,
                    &item.text,
                    theme,
                    bubble_w.saturating_sub(4),
                    if item.claimed { fg_style } else { muted },
                    Some(bubble_bg),
                    align,
                    false,
                    &mut sources,
                );
                if let Some(dispatch) = &item.dispatch {
                    let effort = dispatch.effort.as_deref().unwrap_or("default");
                    let mut detail = format!(
                        "  dispatched {}/{effort} {}",
                        dispatch.model, dispatch.agent
                    );
                    if !dispatch.permissions.is_empty() {
                        detail.push_str(&format!(" · {}", dispatch.permissions));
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
            if rendered_any {
                flow.push(FlowLine::plain("", fg_style));
            }
        }
        ConversationDocument {
            flow,
            syntax_lines,
            toggle_lines,
            actions,
            sources: std::rc::Rc::new(sources),
            blocks: spans,
            transcript_end,
            search_cache: std::cell::RefCell::new(None),
        }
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

fn render_pulse_welcome(buffer: &mut CellBuffer, snapshot: &Value, theme: &Theme, area: Rect) {
    let meta = snapshot_meta(snapshot);
    let width = area.w.saturating_sub(4).min(96);
    if width < 48 || area.h < 9 {
        return;
    }
    let height = area.h.saturating_sub(2).min(12);
    let x = area.x + (area.w.saturating_sub(width)) / 2;
    let y = area.y + 1;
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
    write(
        buffer,
        x + 3,
        y + 1,
        "\u{03bb}",
        4,
        fg(theme, "accent").bold(),
    );
    write(
        buffer,
        x + 3,
        y + 2,
        "automata",
        16,
        fg(theme, "text").bold(),
    );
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
    let ctx_label = context_usage_label(snapshot);
    write(
        buffer,
        x + 3,
        y + 7,
        &clip_ellipsis(&format!("ctx {ctx_label}"), 20),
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

#[allow(clippy::too_many_arguments)]
fn render_conversation(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    style: &str,
    view: &ViewState,
    spec: &StyleSpec,
    area: Rect,
    composer: Rect,
    regions: &mut HitMap,
    show_context: bool,
) {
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
        render_pulse_welcome(buffer, snapshot, theme, area);
        view.conversation_metrics.set(ConversationMetrics {
            total_lines: 0,
            content_height: area.h,
            search_active: false,
            viewport_x: area.x,
            viewport_y: area.y,
            viewport_w: area.w,
        });
        render_composer(
            buffer,
            snapshot,
            theme,
            view,
            spec,
            composer,
            &meta_for_composer(snapshot),
            None,
            0,
            0,
            0,
            area.h,
            regions,
        );
        render_dock_footer(
            buffer,
            snapshot,
            theme,
            view,
            spec,
            composer,
            None,
            0,
            0,
            0,
            show_context,
            regions,
        );
        return;
    }
    let document = conversation_document(snapshot, theme, view, spec, area, style);
    *view.conversation_sources.borrow_mut() = std::rc::Rc::clone(&document.sources);
    let flow = &document.flow;
    let syntax_lines = &document.syntax_lines;
    let toggle_lines = &document.toggle_lines;
    let muted = fg(theme, "muted");
    let accent = fg(theme, "accent");
    let border = fg(theme, "border");
    let search_term = view.search.as_deref().filter(|term| !term.is_empty());
    let search_visible: Option<std::rc::Rc<Vec<usize>>> = search_term.map(|term| {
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
            flow.iter()
                .enumerate()
                .filter(|(_, line)| contains_case_insensitive(&line.text, &needle))
                .map(|(index, _)| index)
                .collect::<Vec<_>>(),
        );
        *document.search_cache.borrow_mut() = Some((term.to_owned(), std::rc::Rc::clone(&matches)));
        matches
    });
    let match_count = search_visible.as_ref().map_or(0, |visible| visible.len());
    let selected_match = if match_count == 0 {
        0
    } else {
        view.search_selected.min(match_count - 1)
    };
    let content_height = area.h;
    let total_lines = search_visible
        .as_ref()
        .map_or(flow.len(), |visible| visible.len());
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
    if search_term.is_some() && total_lines == 0 {
        write(
            buffer,
            area.x + 1,
            area.y,
            "No transcript matches",
            area.w.saturating_sub(1),
            muted,
        );
    }
    let log_gutter = spec.line_numbers;
    let gutter = if log_gutter { 5 } else { 1 };
    view.selection_clip.set(Some(SelectionClip::new(
        area.x.saturating_add(gutter),
        area.y,
        area.w.saturating_sub(gutter + 1),
        area.h,
    )));
    let mut source_rows = Vec::new();
    let rows_to_draw = total_lines.saturating_sub(start).min(content_height);
    for offset in 0..rows_to_draw {
        let display_index = start + offset;
        let line_index = search_visible
            .as_ref()
            .map_or(display_index, |visible| visible[display_index]);
        let row = area.y + offset;
        let line = &flow[line_index];
        source_rows.push((row, line.source_block, line.source_range));
        // Action regions are appended in line order. Locate this row once
        // instead of scanning every historical block's regions per row.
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
        if search_term.is_some() {
            let selected = display_index == selected_match;
            let prefix = if selected { "› " } else { "  " };
            let prefix_style = if selected { accent.bold() } else { muted };
            write(buffer, area.x + 1, row, prefix, 2, prefix_style);
            let x = area.x + 3;
            let width = area.w.saturating_sub(4);
            if let Some(spans) = syntax_lines.get(&line_index) {
                write_spans(buffer, x, row, spans, width);
            } else if let Some(spans) = &line.spans {
                write_spans(buffer, x, row, spans, width);
            } else {
                let style = if selected { accent.bold() } else { line.style };
                write(buffer, x, row, &line.text, width, style);
            }
            continue;
        }
        let content_x;
        let content_w;
        if let FlowAlign::Right(bubble_w) = line.align {
            let bx = area.right().saturating_sub(bubble_w);
            if let Some(bg_style) = line.bg {
                fill(buffer, Rect::new(bx, row, bubble_w, 1), bg_style);
            }
            content_x = bx + 2;
            content_w = bubble_w.saturating_sub(4);
            let available = content_w;
            if let Some(spans) = &line.spans {
                write_spans(buffer, content_x, row, spans, available);
            } else {
                write(buffer, content_x, row, &line.text, available, line.style);
            }
        } else {
            if log_gutter {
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
            content_x = area.x + gutter;
            content_w = area.w.saturating_sub(gutter + 1);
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
            } else {
                write(buffer, content_x, row, &line.text, content_w, line.style);
            }
        }
    }
    *view.conversation_source_rows.borrow_mut() = source_rows;
    render_composer(
        buffer,
        snapshot,
        theme,
        view,
        spec,
        composer,
        &meta_for_composer(snapshot),
        search_term,
        match_count,
        selected_match,
        effective_scroll,
        content_height,
        regions,
    );
    render_dock_footer(
        buffer,
        snapshot,
        theme,
        view,
        spec,
        composer,
        search_term,
        match_count,
        selected_match,
        effective_scroll,
        show_context,
        regions,
    );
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

fn composer_preview_rows_for(pixel_protocol: bool, draft: &str) -> usize {
    if pixel_protocol && !draft_attachments(draft).is_empty() {
        2
    } else {
        0
    }
}

fn composer_preview_rows(draft: &str) -> usize {
    composer_preview_rows_for(
        crate::image_protocol::is_pixel(crate::image_protocol::GraphicsProtocol::detect()),
        draft,
    )
}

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
    let snapped = automata_ui::selection::snap_to_grapheme_boundary(text, byte);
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
    clamp: bool,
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
    if !clamp && (x < input_x || x >= input_x + input_w || y < first_y || y >= first_y + max_lines)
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
    if clamp {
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

#[allow(clippy::too_many_arguments)]
fn render_composer(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    rect: Rect,
    meta: &Meta,
    _search_term: Option<&str>,
    _match_count: usize,
    _selected_match: usize,
    _effective_scroll: usize,
    _content_height: usize,
    regions: &mut HitMap,
) {
    if rect.h < 4 || rect.w < 20 {
        return;
    }
    let observer = snapshot
        .get("read_only")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || snapshot
            .get("observer")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if observer {
        let surface = widget_surface(theme, view.transparent_background, "surface", "text");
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
        return;
    }
    let glyphs = spec.glyphs();
    let border = fg(theme, "border");
    let boxed = spec.composer == ComposerStyle::Box;
    let plain = spec.composer == ComposerStyle::Plain;
    let surface = widget_surface(theme, view.transparent_background, "surface", "text");
    let inward = if boxed { 2 } else { 1 };
    let input_first_y = rect.y + 1;
    let preview_rows = composer_preview_rows(&view.draft);
    let chips_y = rect.y + rect.h.saturating_sub(2 + preview_rows);
    let input_rows = chips_y.saturating_sub(input_first_y).max(1);
    if !plain {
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
    let prompt_x = rect.x + inward;
    let input_x = prompt_x + 2;
    let send = "[ Send ]";
    let send_w = text_width(send);
    let send_x = rect.right().saturating_sub(send_w + 2);
    let input_w = composer_input_width(spec, rect.w).max(1);
    let prompt_glyph = if text(snapshot, "status") == "streaming" {
        const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        FRAMES[view.spinner_frame % FRAMES.len()].to_string()
    } else {
        glyphs.prompt.to_owned()
    };
    write(
        buffer,
        prompt_x,
        input_first_y,
        &prompt_glyph,
        2,
        fg(theme, "accent").bold(),
    );
    let layout = layout_composer_draft(&view.draft, view.cursor, input_w);
    let max_lines = input_rows.max(1);
    regions.push(
        "composer.input",
        Rect::new(input_x, input_first_y, input_w, max_lines),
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
            input_x,
            input_first_y,
            "Message the agent…",
            input_w,
            input_style,
        );
    } else {
        for (index, line) in layout
            .lines
            .iter()
            .enumerate()
            .skip(scroll_start)
            .take(max_lines)
        {
            let row = input_first_y + (index - scroll_start);
            let start = layout.line_starts.get(index).copied().unwrap_or(0);
            let line_chars: Vec<char> = line.chars().collect();
            let mut display_chars = line_chars.clone();
            let mut chips: Vec<(usize, usize)> = Vec::new();
            for (span_start, span_end, name) in attachment_chip_spans(&view.draft) {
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
            let display_line: String = display_chars.into_iter().collect();
            write(buffer, input_x, row, &display_line, input_w, input_style);
            for (from, to) in chips {
                let style = solid(theme, "accent", "bg").bold();
                for offset in from..to {
                    buffer.set_style(input_x + offset, row, style);
                }
            }
            if let Some((anchor, focus)) = view.draft_selection {
                let (lo, hi) = if anchor <= focus {
                    (anchor, focus)
                } else {
                    (focus, anchor)
                };
                let start = layout.line_starts.get(index).copied().unwrap_or(0);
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
                    for x in from..to.min(input_w) {
                        buffer.set_style(input_x + x, row, style);
                    }
                }
            }
            if index == layout.cursor_row && view.caret_on {
                // The caret is a restyle of the cell under it, never an
                // inserted glyph: inserting a character shifted every glyph
                // to the right of the cursor by one cell.
                let col = line
                    .chars()
                    .take(layout.cursor_char)
                    .map(|ch| {
                        unicode_width::UnicodeWidthChar::width(ch)
                            .unwrap_or(1)
                            .max(1)
                    })
                    .sum::<usize>();
                if col < input_w {
                    if col < text_width(line) {
                        if let Some(cell) = buffer.cell(input_x + col, row).cloned() {
                            let style = cell.style.reverse();
                            buffer.set_style(input_x + col, row, style);
                        }
                    } else {
                        buffer.set(input_x + col, row, '▏', input_style);
                    }
                }
            }
        }
    }
    if rect.w > send_w + 6 {
        let send_hovered = view.hovered.as_deref() == Some("composer.send");
        let send_style = if send_hovered {
            solid(theme, "focus", "bg").bold()
        } else {
            solid(theme, "accent", "bg").bold()
        };
        write(buffer, send_x, chips_y, send, send_w, send_style);
        regions.push("composer.send", Rect::new(send_x, chips_y, send_w, 1));
    }
    let mut x = rect.x + inward;
    let max_x = send_x.saturating_sub(1);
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
        write_strip(buffer, x, chips_y, &label, chip_w, chip_style);
        regions.push(id, Rect::new(x, chips_y, chip_w, 1));
        x += chip_w + 1;
    }
    if preview_rows > 0 {
        let attachments = draft_attachments(&view.draft);
        let names = attachments
            .iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let preview_y = chips_y + 1;
        write_ellipsis(
            buffer,
            rect.x + inward,
            preview_y,
            &format!("image: {names}"),
            rect.w.saturating_sub(inward * 2),
            fg(theme, "muted"),
        );
        let cols = 8usize;
        let max_cols = rect.w.saturating_sub(inward * 2);
        let visible_attachments = max_cols / cols;
        for (index, (id, name)) in attachments.iter().take(visible_attachments).enumerate() {
            view.graphics_slots.borrow_mut().push(GraphicsSlot {
                source: automata_ui::show_media::MediaSource::Attachment(id.clone()),
                label: name.clone(),
                x: rect.x + inward + index * cols,
                y: preview_y,
                cols,
                rows: preview_rows,
            });
        }
    }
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
        || view.slash_dismissed
    {
        return;
    }
    let Some(query) = automata_ui::slash::menu_query(&view.draft) else {
        return;
    };
    let entries =
        automata_ui::slash::menu_entries(snapshot, automata_ui::slash::SlashSurface::Tui, query);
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

#[allow(clippy::too_many_arguments)]
fn render_dock_footer(
    buffer: &mut CellBuffer,
    snapshot: &Value,
    theme: &Theme,
    view: &ViewState,
    spec: &StyleSpec,
    composer: Rect,
    search_term: Option<&str>,
    match_count: usize,
    selected_match: usize,
    effective_scroll: usize,
    show_context: bool,
    regions: &mut HitMap,
) {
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
            widget_surface(theme, view.transparent_background, "surface", "muted"),
        );
    }
    let hint = if let Some(error) = &view.error {
        format!("! {error}")
    } else if let Some(notice) = &view.notice {
        notice.clone()
    } else if let Some(selection) = view.selection {
        let count = selected_text(buffer, selection).chars().count();
        format!("{count} selected · Ctrl+C or Ctrl+Shift+C copy · Esc clear")
    } else if !draft_attachments(&view.draft).is_empty() {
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
                    automata_ui::projection::AttachmentProjection::from_json(meta).detail()
                )
            });
        format!("Attachments: {} · {names}{detail}", attachments.len())
    } else if let Some(term) = search_term {
        format!(
            "Search: {term}   {}/{}   n/N next/prev   Ctrl-F edit   Esc clear",
            if match_count == 0 {
                0
            } else {
                selected_match + 1
            },
            match_count
        )
    } else {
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
        let scroll_prefix = if effective_scroll > 0 {
            format!("{queue_prefix}↑{effective_scroll}   ")
        } else {
            queue_prefix.clone()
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
                "{scroll_prefix}\u{03bb} automata  {}  ctx {ctx_label}",
                meta.model
            );
            if !budget.is_empty() {
                line.push_str(&format!("  \u{00b7} {budget}"));
            }
            if agents > 0 {
                line.push_str(&format!("  \u{203a}  {agents} agents"));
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
            line.push_str(&paused_suffix);
            line
        } else if !spec.footer_hints {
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
    };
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
    let Ok(merge) = automata_ui::regions::merge_overlay(overlay) else {
        return Vec::new();
    };
    let Ok(resolved) =
        automata_ui::regions::resolve_merged_for_surface(&merge, snapshot, UiSurface::Tui)
    else {
        return Vec::new();
    };
    let mut map = std::collections::BTreeMap::new();
    collect_region_text(&resolved.root, &mut map);
    // The host already draws its default region document.  A plugin may send
    // that document back as metadata, so only draw entries whose resolved text
    // actually differs from the host default (or adds a new region).
    let mut default_map = std::collections::BTreeMap::new();
    if let Ok(default_document) = automata_ui::regions::default_document()
        && let Ok(default_merge) = automata_ui::regions::merge_overlay(&default_document)
        && let Ok(default_resolved) = automata_ui::regions::resolve_merged_for_surface(
            &default_merge,
            snapshot,
            UiSurface::Tui,
        )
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
        automata_ui::regions::HEADER => (2, 0),
        automata_ui::regions::SESSION_TABS => (2, header_y),
        automata_ui::regions::SESSION_TAB_HOVER => (2, height.saturating_sub(4)),
        automata_ui::regions::SIDEBAR => (2, header_y.saturating_add(1)),
        automata_ui::regions::SIDEBAR_PANEL => (2, header_y.saturating_add(2)),
        automata_ui::regions::TRANSCRIPT => (width / 3, height / 3),
        automata_ui::regions::VIEW_TABS => (width / 2, header_y),
        automata_ui::regions::COMPOSER => (width / 3, height.saturating_sub(5)),
        automata_ui::regions::FOOTER => (2, height.saturating_sub(1)),
        automata_ui::regions::MODAL => (width / 4, height / 3),
        automata_ui::regions::PICKER => (width / 4, height / 3 + 1),
        automata_ui::regions::PALETTE => (width / 4, height / 3 + 2),
        automata_ui::regions::TOASTS => (width.saturating_sub(24), height.saturating_sub(2)),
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
    let background = if view.transparent_background {
        Style::default().fg(crate::paint::colour(theme, "text"))
    } else {
        Style::default()
            .fg(crate::paint::colour(theme, "bg"))
            .bg(crate::paint::colour(theme, "bg"))
    };
    fill(&mut buffer, Rect::new(0, 0, width, height), background);
    let spec = &view.style_spec;
    let layout = compute_layout(spec, view, width);
    let show_workspace_in_header = !layout.sidebar;
    let show_footer_context = !layout.sidebar && !layout.rail && !layout.inspector;
    let session_tabs_y = if spec.navigation == Navigation::LeftRail
        && !(spec.sidebar
            && spec.sidebar_style == SidebarStyle::Rail
            && view.sidebar_visible
            && width >= spec.sidebar_min_width)
    {
        3
    } else {
        spec.header_height()
    };
    if spec.name == "pulse" {
        render_pulse_header(
            &mut buffer,
            snapshot,
            theme,
            view,
            spec,
            width,
            regions,
            show_workspace_in_header,
        );
    } else if spec.navigation == Navigation::LeftRail && !layout.rail {
        let mut fallback = (*spec).clone();
        fallback.header = HeaderStyle::Bar;
        fallback.tabs = TabStyle::Inline;
        render_ayu_header(
            &mut buffer,
            snapshot,
            theme,
            view,
            &fallback,
            width,
            regions,
            show_workspace_in_header,
        );
    } else {
        match spec.header {
            HeaderStyle::Editorial => {
                render_paper_header(&mut buffer, snapshot, theme, view, spec, width, regions);
            }
            HeaderStyle::Instrument => {
                render_phosphor_header(&mut buffer, snapshot, theme, view, spec, width, regions);
            }
            HeaderStyle::Fields => {
                render_orchid_header(
                    &mut buffer,
                    snapshot,
                    theme,
                    view,
                    spec,
                    width,
                    regions,
                    show_workspace_in_header,
                );
            }
            HeaderStyle::Bar => {
                render_ayu_header(
                    &mut buffer,
                    snapshot,
                    theme,
                    view,
                    spec,
                    width,
                    regions,
                    show_workspace_in_header,
                );
            }
        }
    }
    render_workspace_session_tabs(
        &mut buffer,
        snapshot,
        theme,
        view,
        spec,
        session_tabs_y,
        width,
        regions,
    );
    if layout.rail {
        render_orchid_rail(
            &mut buffer,
            snapshot,
            theme,
            view,
            spec,
            layout.rail_w,
            layout.content_y,
            height,
            !layout.inspector,
            regions,
        );
    } else if layout.sidebar {
        render_sidebar(
            &mut buffer,
            snapshot,
            theme,
            view,
            spec,
            layout.sidebar_w,
            layout.content_y,
            height,
            regions,
        );
    }
    if layout.inspector {
        render_inspector(&mut buffer, snapshot, theme, view, &layout, height);
    }
    let open_tabs_empty = snapshot
        .get("open_sessions")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty);
    if open_tabs_empty {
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
            &mut buffer,
            area.x + area.w.saturating_sub(title_w) / 2,
            center_y,
            title,
            area.w,
            fg(theme, "text").bold(),
        );
        write_ellipsis(
            &mut buffer,
            area.x + area.w.saturating_sub(hint_w.min(area.w)) / 2,
            center_y + 1,
            hint,
            area.w,
            fg(theme, "muted"),
        );
    } else if view.is_conversation() {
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
            &mut buffer,
            snapshot,
            theme,
            style,
            view,
            spec,
            area,
            composer,
            regions,
            show_footer_context,
        );
    } else {
        let content_h = height.saturating_sub(layout.content_y).saturating_sub(1);
        let area = Rect::new(layout.col_x, layout.content_y, layout.col_w, content_h);
        view.selection_clip
            .set(Some(SelectionClip::new(area.x, area.y, area.w, area.h)));
        render_tab_view(&mut buffer, snapshot, theme, view, area, regions);
        let base_hint = if view.plugin_tab.is_some() {
            "\u{2191}\u{2193} select/scroll   PgUp/PgDn scroll   Esc conversation   Ctrl-Tab next"
        } else {
            tab_footer_hint(view.tab)
        };
        let hint = if show_footer_context {
            format!("{base_hint}   ctx {}", context_usage_label(snapshot))
        } else {
            base_hint.to_owned()
        };
        let footer = if spec.footer_hints {
            hint
        } else {
            String::new()
        };
        if !footer.is_empty() {
            let y = height.saturating_sub(1);
            let bar = spec.footer == FooterStyle::Bar;
            if bar {
                fill(
                    &mut buffer,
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
                &mut buffer,
                layout.col_x + 1,
                y,
                &footer,
                layout.col_w.saturating_sub(2),
                style,
            );
        }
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

fn draw_overlay_lines(
    buffer: &mut CellBuffer,
    theme: &Theme,
    width: usize,
    height: usize,
    title: &str,
    lines: &[(String, Style)],
    footer_hint: &str,
    regions: &mut HitMap,
    region_prefix: &str,
) {
    let text_style = style_for_theme(theme, "text");
    let border = style_for_theme(theme, "border");
    let accent = style_for_theme(theme, "accent");
    let muted = style_for_theme(theme, "muted");
    let box_width = width.min(76).saturating_sub(4).max(34);
    let box_height = (lines.len() + 4).min(height.saturating_sub(2));
    let x = width.saturating_sub(box_width) / 2;
    let y = height.saturating_sub(box_height) / 2;
    for row in y..(y + box_height).min(height) {
        for col in x..(x + box_width).min(width) {
            buffer.set(col, row, ' ', solid(theme, "surface-raised", "text"));
        }
    }
    let top = format!(
        "┌ {} {}┐",
        title,
        "─".repeat(box_width.saturating_sub(title.chars().count() + 4))
    );
    buffer.write_text(x, y, &top, box_width, accent);
    let visible = box_height.saturating_sub(3);
    for (index, (line, style)) in lines.iter().take(visible).enumerate() {
        let row = y + 1 + index;
        buffer.write_text(x + 2, row, line, box_width.saturating_sub(4), *style);
        if region_prefix != "theme-editor" {
            regions.push(
                format!("{region_prefix}:{index}"),
                Rect::new(x + 1, row, box_width.saturating_sub(2), 1),
            );
        }
    }
    let bottom_y = (y + box_height)
        .saturating_sub(1)
        .min(height.saturating_sub(1));
    let hint = format!(
        "└ {} {}┘",
        footer_hint,
        "─".repeat(box_width.saturating_sub(footer_hint.chars().count() + 4))
    );
    buffer.write_text(x, bottom_y, &hint, box_width, muted);
    let _ = (text_style, border);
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
        &view.picker_title,
        &lines,
        "Esc close  Enter select  ↑/↓ move",
        regions,
        "picker",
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
        &format!("Theme editor · {}", editor.theme.name),
        &lines,
        "↑/↓ role  Enter edit  b i u d r attrs  s save  Esc cancel",
        regions,
        "theme-editor",
    );
}

fn civil_date(day: u64) -> (i64, u64, u64) {
    let z = day as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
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
            widget_surface(theme, view.transparent_background, "bg", "text")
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
    pub options: Vec<String>,
    pub selected: usize,
    pub lines: Vec<QuestionLine>,
    pub option_ranges: Vec<(usize, usize)>,
    pub footer_hint: String,
    pub question_id: String,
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
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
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
            let marker = if pending && index == selected {
                "\u{25b8} "
            } else {
                "  "
            };
            let kind = if !pending {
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
        options,
        selected,
        lines,
        option_ranges,
        footer_hint,
        question_id: text(block, "id").to_owned(),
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

#[allow(clippy::too_many_arguments)]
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
    let text_style = style_for_theme(theme, "text");
    let success = style_for_theme(theme, "success");
    let warning = style_for_theme(theme, "warning");
    let danger = style_for_theme(theme, "danger");
    let selected_style = solid(theme, "selection", "text").bold();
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
        let row = y + 1 + offset;
        let style = match line.kind {
            QuestionLineKind::StatusPending => warning.bold(),
            QuestionLineKind::StatusAnswered => success.bold(),
            QuestionLineKind::StatusDeclined => danger.bold(),
            QuestionLineKind::StatusMuted => muted,
            QuestionLineKind::Body => text_style,
            QuestionLineKind::Option => accent,
            QuestionLineKind::OptionSelected => selected_style,
            QuestionLineKind::OptionMuted => muted,
            QuestionLineKind::Muted => muted,
            QuestionLineKind::Input => accent.bold(),
            QuestionLineKind::Answer => muted,
        };
        if line.kind == QuestionLineKind::OptionSelected {
            for col in (x + 2)..(x + box_width.saturating_sub(2)).min(width) {
                buffer.set(col, row, ' ', selected_style);
            }
        }
        buffer.write_text(x + 2, row, &line.text, box_width.saturating_sub(4), style);
        if layout.pending
            && let Some(index) = line.option
        {
            regions.push(
                format!("question:option:{index}"),
                Rect::new(x + 2, row, box_width.saturating_sub(4), 1),
            );
        }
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
    let text_style = style_for_theme(theme, "text");
    let border = style_for_theme(theme, "border");
    let accent = style_for_theme(theme, "accent");
    let muted = style_for_theme(theme, "muted");
    let (title, mut lines, footer_hint): (&str, Vec<String>, &str) = match modal {
        "help" => (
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
        ),
        "palette" => {
            let filtered = filtered_palette_for_view(snapshot, &view.palette_query, view);
            let mut lines = vec![format!("› {}▏", view.palette_query)];
            if filtered.is_empty() {
                lines.push(String::from("No matching commands"));
            } else {
                let selected = view.palette_selected.min(filtered.len().saturating_sub(1));
                for (index, item) in filtered.iter().enumerate() {
                    let marker = if index == selected { "▸ " } else { "  " };
                    lines.push(format!("{marker}{}", item.label));
                }
            }
            ("Command palette", lines, "Esc close  Enter run")
        }
        "artifact" => {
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
        "permission" => {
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
        "session_search" => {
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
        "search" => (
            "Search transcript",
            vec![
                format!("› {}▏", view.search_query),
                String::from("Enter search   n/N next/prev   Esc cancel"),
            ],
            "Esc close",
        ),
        "rename" => (
            "Rename session",
            vec![
                format!("› {}▏", view.rename_draft),
                String::from("Enter save   Esc cancel"),
            ],
            "Esc close",
        ),
        "attach_path" => (
            "Attach file",
            vec![
                format!("Path: {}▏", view.attach_path_draft),
                String::from("Enter upload   Esc cancel"),
                String::from("The file is sent to the session attachment store (max 25 MiB)."),
            ],
            "Esc close",
        ),
        "attachment_preview" => (
            "Attachment preview",
            view.attachment_preview.clone(),
            "Esc close",
        ),
        "attachments" => {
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
                        automata_ui::projection::AttachmentProjection::from_json(meta).detail()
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
        "message_actions" => {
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
        "rewind" | "confirm_rewind" => {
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
                if view.rewind_fork {
                    lines.push(format!(
                        "Copy {} message(s) into a new forked session.",
                        index + 1
                    ));
                    lines.push(String::from(
                        "The original session and workspace files are unchanged.",
                    ));
                    lines.push(String::from("[ Fork session ]   Esc cancel"));
                } else if view.rewind_restore_workspace {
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
                if view.rewind_fork {
                    "Fork session — choose a message"
                } else if view.rewind_restore_workspace {
                    "Rewind and restore workspace — choose a message"
                } else {
                    "Rewind conversation — choose a message"
                }
            } else if view.rewind_fork {
                "Confirm session fork"
            } else if view.rewind_restore_workspace {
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
        "confirm_delete" => (
            "Delete session",
            vec![
                format!(
                    "Delete session \"{}\"?",
                    text(snapshot.get("session").unwrap_or(&Value::Null), "title")
                ),
                String::from("[ Delete ]   Esc cancel"),
            ],
            "Esc close",
        ),
        "connect_provider" => {
            let mut lines = Vec::new();
            if !view.connect_key_step {
                lines.push(String::from("Provider id (for example refuseless):"));
                lines.push(format!("› {}▏", view.connect_provider));
                lines.push(String::from("Enter continue   Esc cancel"));
            } else {
                lines.push(format!("Provider: {}", view.connect_provider));
                let masked: String = "•".repeat(view.connect_key.chars().count().min(48));
                lines.push(String::from("API key (masked; never displayed):"));
                lines.push(format!("› {masked}▏"));
                lines.push(String::from(
                    "Enter save to automata auth store   Esc cancel",
                ));
            }
            ("Connect provider", lines, "Esc close")
        }
        "sessions" => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_millis() as u64);
            let query = view.sessions_query.trim().to_lowercase();
            let mut rows: Vec<(u64, String, String)> = snapshot
                .get("sessions")
                .and_then(Value::as_array)
                .map(|sessions| {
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
                            let updated =
                                item.get("updated_at").and_then(Value::as_u64).unwrap_or(0);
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
                })
                .unwrap_or_default();
            rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
            let selected = view
                .sessions_selected_id
                .as_ref()
                .and_then(|id| rows.iter().position(|(_, row_id, _)| row_id == id))
                .unwrap_or_else(|| view.sessions_selected.min(rows.len().saturating_sub(1)));
            let prefix = if view.sessions_filter_mode {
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
            {
                if let Some((_, _, title)) = rows.get(selected) {
                    lines.push(format!(
                        "! Press d again to delete \"{}\"  (Esc cancels)",
                        clip_ellipsis(title, 42)
                    ));
                }
            }
            let footer = if view.sessions_filter_mode {
                "type to filter  Enter apply  Esc leave filter"
            } else {
                "↑↓ select  Enter open  / filter  n new  d d delete  Esc close"
            };
            ("Sessions", lines, footer)
        }
        "providers" => {
            let mut lines: Vec<String> = Vec::new();
            match view.provider_step {
                0 => {
                    lines.push(format!("› {}▏", view.provider_query));
                    let needle = view.provider_query.trim().to_lowercase();
                    let mut visible: Vec<(String, String)> = Vec::new();
                    for provider in crate::interactive::KNOWN_PROVIDERS {
                        let label =
                            format!("{}  {}  {}", provider.label, provider.id, provider.base_url);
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
        "workspace_picker" => {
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
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.get("path").and_then(Value::as_str))
                        .collect()
                })
                .unwrap_or_default();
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
        "new_session_path" => {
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
        "plugin_control" => {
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
                .map(|themes| {
                    themes
                        .iter()
                        .filter_map(|item| item.get("name").and_then(Value::as_str))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if theme_names.is_empty() {
                theme_names = view.control_themes.clone();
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
                        .map(|keys| {
                            keys.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(",")
                        })
                        .unwrap_or_default();
                    lines.push(format!("key: {keys} -> {label} ({id})"));
                }
            }
            let mut hints: Vec<String> = snapshot
                .get("plugin_control")
                .and_then(|control| control.get("key_hints"))
                .and_then(Value::as_array)
                .map(|hints| {
                    hints
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if hints.is_empty() {
                hints = view.plugin_hints.clone();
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
        other if other.starts_with("panel:") => {
            let panel_id = other.strip_prefix("panel:").unwrap_or("");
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
                                if let Some(entries) =
                                    section.get("items").and_then(Value::as_array)
                                {
                                    for entry in entries {
                                        if let Some(body) = entry.as_str() {
                                            lines.push(format!("  • {body}"));
                                        } else {
                                            let body = text(entry, "text");
                                            let mark =
                                                match entry.get("ok").and_then(Value::as_bool) {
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
        _ => return,
    };
    if modal == "help" && !view.plugin_hints.is_empty() {
        for hint in &view.plugin_hints {
            lines.push(format!("plugin: {hint}"));
        }
    }
    let box_width = width.min(72).saturating_sub(4).max(30);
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
            && line.starts_with("▸ ")
        {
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
    use super::{TextPoint, TextSelection, selected_text};
    use crate::buffer::CellBuffer;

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
            .expect("theme")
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
            .expect("bold span");
        assert!(bold.1.bold);
        let italic = spans
            .iter()
            .find(|(chunk, _)| chunk == "italic")
            .expect("italic span");
        assert!(italic.1.italic);
        let code = spans
            .iter()
            .find(|(chunk, _)| chunk == "code")
            .expect("code span");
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
            FlowAlign, fg, is_table_separator, push_markdown_with_fences, render_table, table_cells,
        };
        let theme = crate::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .expect("theme")
            .clone();
        let base = fg(&theme, "text");
        let header = table_cells("| Name | Value |").expect("header");
        let separator = table_cells("|---|---|").expect("separator");
        assert!(is_table_separator(&separator));
        let rows = vec![table_cells("| alpha | one |").expect("row")];
        let mut wide = Vec::new();
        render_table(&mut wide, &header, &rows, &theme, 60, base, base.bold());
        assert_eq!(wide[0].text, "  Name │ Value");
        assert!(wide[0].style.bold);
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
            base,
            None,
            FlowAlign::Left,
            false,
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
        use super::{FlowAlign, fg, push_markdown_with_fences};
        let theme = crate::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .expect("theme")
            .clone();
        let base = fg(&theme, "text");
        let source = "prose\n\n    let x = 1;\n    println!(x);\n\n- outer\n    - nested";
        let mut flow = Vec::new();
        push_markdown_with_fences(
            &mut flow,
            source,
            &theme,
            60,
            base,
            None,
            FlowAlign::Left,
            false,
        );
        assert!(flow.iter().any(|line| line.text.contains("let x = 1;")));
        assert!(flow.iter().any(|line| line.text.contains("println!(x);")));
        assert!(flow.iter().any(|line| line.text.contains("• outer")));
        assert!(flow.iter().any(|line| line.text.contains("    • nested")));
    }

    #[test]
    fn markdown_lines_carry_source_ranges_for_selection_mapping() {
        use super::{FlowAlign, fg, push_markdown_with_fences};
        let theme = crate::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .expect("theme")
            .clone();
        let base = fg(&theme, "text");
        let source = "intro paragraph\n\n## Heading\n\n    let code = 1;\n\n- item";
        let mut flow = Vec::new();
        push_markdown_with_fences(
            &mut flow,
            source,
            &theme,
            60,
            base,
            None,
            FlowAlign::Left,
            false,
        );
        let intro = flow
            .iter()
            .find(|line| line.text.contains("intro paragraph"))
            .expect("intro flow line");
        let (start, end) = intro.source_range.expect("intro source range");
        assert_eq!(&source[start..end], "intro paragraph");
        let heading = flow
            .iter()
            .find(|line| line.text.contains("Heading"))
            .expect("heading flow line");
        let (start, end) = heading.source_range.expect("heading range");
        assert!(source[start..end].contains("## Heading"));
        let code = flow
            .iter()
            .find(|line| line.text.contains("let code"))
            .expect("code line");
        let (start, end) = code.source_range.expect("code range");
        assert!(source[start..end].contains("let code"));
        let item = flow
            .iter()
            .find(|line| line.text.contains("item"))
            .expect("item line");
        let (start, end) = item.source_range.expect("item range");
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
            .expect("rendered heading row");
        let selection = TextSelection {
            anchor: TextPoint { x: 2, y: row },
            focus: TextPoint { x: 8, y: row },
        };
        let source_selection = view
            .source_selection_for_selection(selection)
            .expect("source selection for rendered heading");
        let (start, end) = source_selection.normalized();
        assert!(source[start..end].contains("## Heading"));
        assert!(
            view.selected_source_text(selection, source)
                .is_some_and(|text| text.contains("## Heading"))
        );
        let markdown = view
            .selected_markdown(selection)
            .expect("markdown source for selected row");
        assert!(markdown.contains("## Heading"), "{markdown}");
        assert!(!markdown.contains("You"), "{markdown}");
        let clip = view.selection_clip.get().expect("selection clip");
        assert!(clip.x > 0 && clip.w > 0 && clip.h > 0, "{clip:?}");
        let (cell_start, cell_end) = view
            .source_range_at_cell(TextPoint { x: 3, y: row })
            .expect("cell source range");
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
        let mut view = ViewState::default();
        view.queue_next_round = true;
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

    fn test_snapshot(transcript: serde_json::Value) -> serde_json::Value {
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
        let snapshot = test_snapshot(serde_json::json!([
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
        let snapshot = test_snapshot(serde_json::json!([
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
        let snapshot = test_snapshot(serde_json::json!([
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
                "totals": {"input": 12400, "output": 3100, "weighted": 152000},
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
        let snapshot = test_snapshot(serde_json::json!([]));
        let mut view = crate::ViewState::default();
        view.draft = String::from("abcdef");
        view.cursor = 2;
        view.caret_on = true;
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
        let mut view = ViewState::default();
        view.draft = format!("look @attachment:{digest} (shot.png)");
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

    #[test]
    fn malformed_partial_markdown_and_long_text_render_safely() {
        use super::{FlowAlign, fg, push_markdown_with_fences};
        let theme = crate::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .expect("theme")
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
            base,
            None,
            FlowAlign::Left,
            false,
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
            base,
            None,
            FlowAlign::Left,
            false,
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
            if is_cell {
                view.toggle_cell("id:cell-0", false);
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
        use super::{FlowAlign, fg, push_markdown_with_fences};
        let theme = crate::custom::UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .expect("theme")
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
            base,
            None,
            FlowAlign::Left,
            false,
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
        let mut view = ViewState::default();
        view.render_generation = Some(1);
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
        snapshot["transcript"].as_array_mut().unwrap().truncate(2);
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
        let mut view = ViewState::default();
        view.render_generation = Some(1);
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
        let mut fresh_view = ViewState::default();
        fresh_view.render_generation = None;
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
        let mut view = ViewState::default();
        view.render_generation = Some(1);
        let first = render_snapshot_view_frame(&snapshot, 100, 30, "loom", "ayu-slate", &view)
            .0
            .as_text();
        assert!(first.contains("thirteen"));

        // Trim the head block (transcript_start 10 -> 11) and append a new
        // block: the cached suffix must stay valid and match a cold render.
        let blocks = snapshot["transcript"].as_array_mut().expect("transcript");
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
        let mut fresh_view = ViewState::default();
        fresh_view.render_generation = None;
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
        let mut changed = snapshot.clone();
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
            .expect("rendered row");
        let text_row = buffer.row_text(row);
        let x = text_row.find("alpha").expect("alpha position");
        let selection = TextSelection {
            anchor: TextPoint { x, y: row },
            focus: TextPoint {
                x: x + "alpha".len(),
                y: row,
            },
        };
        assert!(selected_text(&buffer, selection).contains("alpha"));
        let mut streamed = snapshot.clone();
        streamed["transcript"][0]["text"] =
            serde_json::json!("alpha βeta 東京 🙂 appended streaming text");
        let (streamed_buffer, _) =
            super::render_snapshot_view_frame(&streamed, 80, 24, "loom", "ayu-slate", &view);
        assert!(selected_text(&streamed_buffer, selection).contains("alpha"));
        let (resized, _) =
            super::render_snapshot_view_frame(&streamed, 60, 24, "loom", "ayu-slate", &view);
        let row = (0..resized.height())
            .find(|y| resized.row_text(*y).contains("alpha"))
            .expect("resized row");
        let text_row = resized.row_text(row);
        let x = text_row.find("alpha").expect("alpha position");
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
        let first = text.find("REPL cell 1").expect("first cell rendered");
        let second = text.find("REPL cell 2").expect("later cell rendered");
        let permission = text
            .find("Permission pending")
            .expect("permission rendered");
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

    fn tab_session(id: &str, title: &str, active: bool) -> Value {
        json!({
            "id": id,
            "title": title,
            "status": if active { "permission" } else { "complete" },
            "cells": 4,
            "active": active,
            "updated_at": 7,
            "branch": "review/stream",
            "model": "deepseek-flash",
            "agent": "implementer",
            "workspace": "/workspace/automata",
            "context": {
                "used": 53760,
                "window": 1048576,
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
                tab_session("sess_parser", "Fix streamed parser", false),
                tab_session("sess_review", long_title, true),
                tab_session("sess_flaky", "Investigate flaky test", false),
                tab_session("sess_audit", "Audit symbols", false)
            ],
            "sessions": [
                tab_session("sess_parser", "Fix streamed parser", false),
                tab_session("sess_review", long_title, true),
                tab_session("sess_flaky", "Investigate flaky test", false),
                tab_session("sess_audit", "Audit symbols", false)
            ],
            "transcript": [],
            "context": {"used": 53760, "window": 1048576, "percent": 5, "measured": true, "rounds": []},
            "workspace": {"name": "automata", "path": "/workspace/automata"}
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
                    index == 0,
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
        let mut view = ViewState::default();
        view.hovered = Some(String::from("session:sess_review"));
        let (buffer, _regions) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let text = buffer.as_text();
        let title = snapshot["open_sessions"][1]["title"]
            .as_str()
            .expect("title");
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
            "workspace: /workspace/automata",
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
            .expect("override");
        let mut view = ViewState::default();
        view.session_tabs = catalogs.session_tabs.clone();
        view.hovered = Some(String::from("session:sess_review"));
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 140, 36, "loom", "ayu-slate", &view);
        let text = buffer.as_text();
        assert!(
            text.contains("4 Audit symbols"),
            "reverse order and template: {text}"
        );
        let row = buffer.row_text(view.style_spec.header_height());
        let first = row.find("4 Audit symbols").expect("reverse first tab");
        let last = row.find("1 Fix streamed").expect("reverse last tab");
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
            .expect("card override");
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
        let mut view = ViewState::default();
        view.hovered = Some(String::from("session:sess_parser"));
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
        let default = automata_ui::regions::default_document().expect("default regions");
        for spec in automata_ui::regions::DISPLAYED_REGIONS {
            assert!(default.root.find(spec.id).is_some(), "missing {}", spec.id);
        }
        let snapshot = json!({
            "status": "idle",
            "session": {"id": "s1", "title": "Region session", "status": "idle", "model": "m", "agent": "build"},
            "sessions": [{"id": "s1", "title": "Region session", "active": true}],
            "open_sessions": [{"id": "s1", "title": "Region session", "status": "idle", "active": true}],
            "transcript": [{"type": "say", "id": "m1", "say_kind": "text", "title": "", "text": "hello"}],
            "context": {"rounds": []},
            "workspace": {"name": "automata", "path": "/workspace/automata"}
        });
        for (index, spec) in automata_ui::regions::DISPLAYED_REGIONS.iter().enumerate() {
            let marker = format!("REGIONMARK{index}");
            let nodes = json!([{
                "id": spec.id,
                "kind": "stack",
                "title": marker,
                "text": marker,
                "fallback": marker
            }]);
            let overlay = automata_ui::regions::overlay_from_nodes(&nodes).expect("overlay");
            let mut view = ViewState::default();
            view.region_overlay = Some(overlay);
            let buffer = render_snapshot_view(&snapshot, 120, 36, "loom", "ayu-slate", &view);
            let text = buffer.as_text();
            assert!(
                text.contains(&marker),
                "region {} replacement did not change output",
                spec.id
            );
        }
        let append = automata_ui::regions::overlay_from_nodes(&json!([{
            "id": "plugin.extra_region",
            "kind": "text",
            "text": "APPENDEDREGIONMARK",
            "fallback": "append"
        }]))
        .expect("append overlay");
        let mut view = ViewState::default();
        view.region_overlay = Some(append);
        let buffer = render_snapshot_view(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        assert!(buffer.as_text().contains("APPENDEDREGIONMARK"));
    }

    #[test]
    fn region_overlay_control_rejects_protected_and_invalid_documents_atomically() {
        let mut catalogs = UiCatalogs::bundled();
        // The host draws its default regions itself; a plugin overlay is optional
        // and must not double-draw the default document.
        assert_eq!(catalogs.region_overlay, None);
        let default_document =
            automata_ui::regions::default_document().expect("default region document");
        let default_merge =
            automata_ui::regions::merge_overlay(&default_document).expect("default");
        assert_eq!(
            default_merge.replaced.len(),
            automata_ui::regions::DISPLAYED_REGIONS.len()
        );
        assert_eq!(default_merge.appended.len(), 0);
        assert_eq!(default_merge.document, default_document);
        let error = catalogs
            .apply_plugin_control(&json!({
                "regions": [{"id": "permission.prompt", "kind": "modal", "text": "claimed"}]
            }))
            .expect_err("protected region must be refused");
        assert!(error.contains("protected"), "{error}");
        assert_eq!(catalogs.region_overlay, None);
        let error = catalogs
            .apply_plugin_control(&json!({
                "regions": [{"id": "header", "kind": "script", "text": "bad"}]
            }))
            .expect_err("unknown intrinsic refused");
        assert!(
            error.contains("invalid intrinsic") || error.contains("unknown"),
            "{error}"
        );
        assert_eq!(catalogs.region_overlay, None);
        catalogs
            .apply_plugin_control(&json!({
                "regions": [{"id": "header", "kind": "box", "text": "Plugin header override"}]
            }))
            .expect("valid region control");
        assert!(catalogs.region_overlay.is_some());
        assert!(catalogs.session_tabs == super::SessionTabsSpec::default());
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
            .expect("default header region");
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
            .expect("custom header region");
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
        let mut view = ViewState::default();
        view.style_spec = crate::style::StyleCatalog::bundled()
            .get("pulse")
            .cloned()
            .unwrap_or_default();
        view.switch_plugin_tab("plugins");
        let base = json!({
            "status": "idle",
            "session": {"id": "s1", "title": "Pane session", "status": "idle", "model": "m", "agent": "build", "branch": "main"},
            "sessions": [{"id": "s1", "title": "Pane session", "active": true}],
            "open_sessions": [{"id": "s1", "title": "Pane session", "status": "idle", "active": true}],
            "transcript": [{"type": "say", "id": "m1", "say_kind": "text", "title": "", "text": "hello"}],
            "context": {"rounds": []},
            "workspace": {"name": "automata", "path": "/workspace/automata"}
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
        transcript: serde_json::Value,
        plugin_commands: serde_json::Value,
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
            serde_json::json!([]),
            serde_json::json!([{
                "id": "automata-ui.status",
                "title": "Show status",
                "description": "Notify status",
                "contexts": ["global", "slash"],
                "slash": "/status"
            }]),
        );
        let mut view = ViewState::default();
        view.draft = String::from("/go");
        view.cursor = 3;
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
            serde_json::json!([{
                "type": "system",
                "id": "system-1",
                "system_kind": "wake",
                "title": "Harness wake",
                "summary": "1 job finished",
                "text": "The harness woke this turn: 1 job finished\nsecret detail line",
                "collapsed": true
            }]),
            serde_json::json!([]),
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
            serde_json::json!([{"type": "user", "id": "u1", "text": "Test"}]),
            serde_json::json!([]),
        );
        let view = ViewState::default();
        let (buffer, _) =
            render_snapshot_view_frame(&snapshot, 120, 36, "loom", "ayu-slate", &view);
        let row = (0..buffer.height())
            .find(|row| buffer.row_text(*row).contains("Test"))
            .expect("user row");
        let col = buffer.row_text(row).find("Test").expect("text col");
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
    use crate::style::StyleSpec;
    use serde_json::json;

    fn conversation_view(style: &str) -> ViewState {
        let mut view = ViewState::default();
        view.style_spec = StyleSpec::builtin(style).expect("style");
        view
    }

    #[test]
    fn composer_pointer_maps_sidebar_offset_and_wrapped_rows() {
        let mut view = conversation_view("loom");
        let initial = composer_rect(&view.style_spec, &view, 120, 36).expect("composer rect");
        let input_w = composer_input_width(&view.style_spec, initial.w).max(1);
        view.draft = "abcdefghij".repeat((input_w / 4) + 4);
        view.cursor = 0;
        let rect = composer_rect(&view.style_spec, &view, 120, 36).expect("composer rect");
        assert!(rect.x >= 28, "sidebar must offset the composer");
        let input_x = rect.x + 4;
        let first_y = rect.y + 1;
        let cursor = composer_cursor_at(&view, input_x + 5, first_y, 120, 36, false)
            .expect("click on first row");
        assert_eq!(cursor, 5);
        let wrapped = composer_cursor_at(&view, input_x, first_y + 1, 120, 36, false)
            .expect("click on wrapped row");
        let layout = layout_composer_draft(&view.draft, view.cursor, input_w);
        assert_eq!(
            wrapped, layout.line_starts[1],
            "wrapped row must map to its exact draft offset"
        );
        assert_eq!(
            composer_cursor_at(&view, input_x, first_y.saturating_sub(4), 120, 36, true),
            Some(0)
        );
        assert_eq!(
            composer_cursor_at(&view, input_x, first_y + 40, 120, 36, true),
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
        let rect = composer_rect(&view.style_spec, &view, 120, 36).expect("composer rect");
        let input_x = rect.x + 4;
        let row = rect.y + 1;
        let theme = UiCatalogs::bundled()
            .themes
            .get("ayu-slate")
            .expect("theme")
            .clone();
        let selected = solid(&theme, "selection", "text");
        for offset in 0..5 {
            let cell = buffer.cell(input_x + offset, row).expect("cell");
            assert_eq!(
                cell.style, selected,
                "selected cell {offset} must use selection colours"
            );
        }
        let unselected = buffer.cell(input_x + 5, row).expect("cell");
        assert_ne!(unselected.style, selected);
    }
}

#[cfg(test)]
mod improvement_tests {
    use super::{
        budget_money_label_in, budget_summary_in, composer_preview_rows_for, context_percent_value,
        context_usage_label, context_usage_summary, context_window_for, layout_composer_draft,
        subagent_cost_label,
    };
    use serde_json::json;

    #[test]
    fn context_usage_falls_back_to_model_provider_window() {
        let snapshot = json!({
            "session": {"model": "deepseek-v4.1-flash-1214"},
            "context": {"used": 53760, "window": 0, "percent": 5},
            "models": [
                {"id": "other", "context": 128000, "current": false},
                {"id": "deepseek-v4.1-flash-1214", "context": 1048576, "current": true}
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
                    {"id": "vendor/deepseek-v4.1-flash-1214", "limits": {"context": 262144}}
                ]}
            ]
        });
        let context = json!({"used": 131072, "window": 0, "percent": 0});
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
            "models": [{"id": "m", "context": {"window": 128000}}]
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
                "totals": {"input": 12400, "output": 3100, "weighted": 152000},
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
        let layout = layout_composer_draft("automata harness", 9, 10);
        assert_eq!(layout.lines, vec!["automata ", "harness"]);
        assert_eq!(layout.line_starts, vec![0, 9]);
        assert_eq!(layout.cursor_row, 1);
        assert_eq!(layout.cursor_char, 0);
        let layout = layout_composer_draft("alpha beta gamma", 0, 9);
        assert_eq!(layout.lines, vec!["alpha ", "beta ", "gamma"]);
    }

    #[test]
    fn preview_rows_live_inside_pixel_composer_only_with_attachments() {
        let draft = "look @attachment:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef (shot.png) ";
        assert_eq!(composer_preview_rows_for(false, draft), 0);
        assert_eq!(composer_preview_rows_for(true, draft), 2);
        assert_eq!(composer_preview_rows_for(true, "plain draft"), 0);
    }
}
