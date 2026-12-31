//! Layout and chrome style definitions, including user/plugin-provided skins.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Primary navigation layout for a style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Navigation {
    /// Horizontal tab strip under the header.
    #[default]
    TopTabs,
    /// Vertical view rail on the left (Orchid Blueprint).
    LeftRail,
}

/// Header recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HeaderStyle {
    /// Single bar with breadcrumb left, model/status right.
    #[default]
    Bar,
    /// Editorial three-line masthead with actions and underline tabs.
    Editorial,
    /// Reverse-video instrument bar with numbered tabs.
    Instrument,
    /// Field header with brand chip and hairline rule.
    Fields,
}

/// Tab strip recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabStyle {
    /// Inline labels with counts and active raised background.
    #[default]
    Inline,
    /// Spaced labels with an accent underline on the divider row.
    Underline,
    /// Reverse-video numbered tabs.
    Numbered,
    /// Rounded pill tabs.
    Pills,
    /// Vertical navigation rail.
    Rail,
}

/// Divider glyph recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DividerStyle {
    /// Solid rule (`─`).
    #[default]
    Rule,
    /// Dotted hairline (`┄`).
    Hairline,
    /// Dashed rule (`┄`).
    Dashed,
    /// Double rule (`═`).
    Double,
    /// ASCII hyphen rule (`-`).
    Ascii,
    /// No divider.
    None,
}

/// Sidebar recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SidebarStyle {
    /// Surface panel with brand, workspace and session list.
    #[default]
    Panel,
    /// Log-style sidebar with section comments and gauges.
    Log,
    /// Flat background sidebar without surface fill.
    Plain,
    /// Vertical view rail.
    Rail,
    /// No sidebar.
    None,
}

/// Composer recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComposerStyle {
    /// Top and bottom rules with vertical sides.
    #[default]
    Box,
    /// Top and bottom rules only.
    Rule,
    /// No borders, whitespace separation.
    Plain,
}

/// Footer recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FooterStyle {
    /// Hint text on the page background.
    #[default]
    Plain,
    /// Filled status-bar row.
    Bar,
}

/// Vertical rhythm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Density {
    /// Tight spacing.
    Compact,
    /// Default spacing.
    #[default]
    Comfy,
    /// Generous spacing.
    Spacious,
}

/// Named glyph family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GlyphSet {
    /// Geometric markers (◆ ● ○ ⑂ ❯).
    #[default]
    Geometric,
    /// Minimal markers (◆ ◇ › ·).
    Minimal,
    /// Pure ASCII markers (`* - > |`).
    Ascii,
    /// Braille markers.
    Braille,
}

/// User bubble alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BubbleStyle {
    /// Right-aligned bubble.
    #[default]
    Right,
    /// Left-aligned full-width block.
    Left,
}

/// Code cell chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodeStyle {
    /// Background surface with rules.
    #[default]
    Ruled,
    /// Indented text without a background or rules.
    Bare,
}

/// REPL / terminal cell presentation recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReplStyle {
    /// Card header strip with code and output zones.
    #[default]
    Notebook,
    /// Flat editorial ledger with hairline rules.
    Ledger,
    /// Dense instrument split with compact headers.
    Instrument,
}

impl ReplStyle {
    /// Parse a style name from a CLI/env value.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().replace('_', "-").as_str() {
            "notebook" | "cards" => Some(Self::Notebook),
            "ledger" | "editorial" => Some(Self::Ledger),
            "instrument" | "split" | "compact" => Some(Self::Instrument),
            _ => None,
        }
    }
}

/// Resolved glyphs for a skin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyphs {
    pub brand: &'static str,
    pub active: &'static str,
    pub idle: &'static str,
    pub branch: &'static str,
    pub prompt: &'static str,
    pub bullet: &'static str,
    pub warning: &'static str,
    pub arrow: &'static str,
    pub rail_active: &'static str,
    pub permission: &'static str,
    pub trace: &'static str,
    pub tab_icons: [&'static str; 7],
}

/// A configuration boolean that keeps the flat `true`/`false` wire format in
/// style files while giving the field its own type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Flag(bool);

impl Flag {
    /// Enabled.
    pub const ON: Self = Self(true);
    /// Disabled.
    pub const OFF: Self = Self(false);

    /// Whether the flag is enabled.
    #[must_use]
    pub const fn is_on(self) -> bool {
        self.0
    }
}

impl Default for Flag {
    fn default() -> Self {
        Self::OFF
    }
}

/// One layout and chrome style definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StyleSpec {
    /// Stable style name.
    pub name: String,
    /// Human-readable label.
    #[serde(default)]
    pub label: String,
    /// Short description shown in pickers.
    #[serde(default)]
    pub description: String,
    /// Whether the sidebar is shown when there is room.
    #[serde(default = "default_true")]
    pub sidebar: Flag,
    /// Sidebar / left-rail width in columns.
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: usize,
    /// Minimum terminal width before the sidebar appears.
    #[serde(default = "default_sidebar_min_width")]
    pub sidebar_min_width: usize,
    /// Whether the footer shows key hints.
    #[serde(default = "default_true")]
    pub footer_hints: Flag,
    /// Top tab strip or left vertical rail.
    #[serde(default)]
    pub navigation: Navigation,
    /// Persistent right-hand inspector (Orchid Blueprint).
    #[serde(default)]
    pub inspector: Flag,
    /// Inspector width in columns.
    #[serde(default = "default_inspector_width")]
    pub inspector_width: usize,
    /// Maximum centered content width in columns; zero means full width.
    #[serde(default)]
    pub content_width: usize,
    /// Header recipe.
    #[serde(default)]
    pub header: HeaderStyle,
    /// Tab strip recipe.
    #[serde(default)]
    pub tabs: TabStyle,
    /// Divider glyph recipe.
    #[serde(default)]
    pub divider: DividerStyle,
    /// Sidebar recipe.
    #[serde(default)]
    pub sidebar_style: SidebarStyle,
    /// Composer recipe.
    #[serde(default)]
    pub composer: ComposerStyle,
    /// Footer recipe.
    #[serde(default)]
    pub footer: FooterStyle,
    /// Vertical rhythm.
    #[serde(default)]
    pub density: Density,
    /// Glyph family.
    #[serde(default)]
    pub glyph_set: GlyphSet,
    /// User bubble alignment.
    #[serde(default)]
    pub bubble: BubbleStyle,
    /// Code cell chrome.
    #[serde(default)]
    pub code_style: CodeStyle,
    /// REPL/terminal cell presentation recipe.
    #[serde(default)]
    pub repl_style: ReplStyle,
    /// Show a line-number gutter in the transcript.
    #[serde(default)]
    pub line_numbers: Flag,
    /// Render section labels in upper case.
    #[serde(default = "default_true")]
    pub upper_labels: Flag,
}

const fn default_true() -> Flag {
    Flag::ON
}

const fn default_sidebar_width() -> usize {
    28
}

const fn default_sidebar_min_width() -> usize {
    100
}

const fn default_inspector_width() -> usize {
    34
}

impl Default for StyleSpec {
    fn default() -> Self {
        Self::builtin("pulse").unwrap_or_else(|| Self {
            name: String::from("pulse"),
            label: String::from("Pulse"),
            description: String::new(),
            sidebar: Flag::OFF,
            sidebar_width: 28,
            sidebar_min_width: 100,
            footer_hints: Flag::ON,
            navigation: Navigation::TopTabs,
            inspector: Flag::OFF,
            inspector_width: 34,
            content_width: 0,
            header: HeaderStyle::Bar,
            tabs: TabStyle::Inline,
            divider: DividerStyle::Rule,
            sidebar_style: SidebarStyle::Panel,
            composer: ComposerStyle::Box,
            footer: FooterStyle::Plain,
            density: Density::Comfy,
            glyph_set: GlyphSet::Geometric,
            bubble: BubbleStyle::Right,
            code_style: CodeStyle::Ruled,
            repl_style: ReplStyle::Notebook,
            line_numbers: Flag::OFF,
            upper_labels: Flag::ON,
        })
    }
}

fn builtin_seed(name: &str) -> StyleSpec {
    StyleSpec {
        name: name.to_owned(),
        label: String::new(),
        description: String::new(),
        sidebar: Flag::ON,
        sidebar_width: 28,
        sidebar_min_width: 100,
        footer_hints: Flag::ON,
        navigation: Navigation::TopTabs,
        inspector: Flag::OFF,
        inspector_width: 34,
        content_width: 0,
        header: HeaderStyle::Bar,
        tabs: TabStyle::Inline,
        divider: DividerStyle::Rule,
        sidebar_style: SidebarStyle::Panel,
        composer: ComposerStyle::Box,
        footer: FooterStyle::Plain,
        density: Density::Comfy,
        glyph_set: GlyphSet::Geometric,
        bubble: BubbleStyle::Right,
        code_style: CodeStyle::Ruled,
        repl_style: ReplStyle::Notebook,
        line_numbers: Flag::OFF,
        upper_labels: Flag::ON,
    }
}

impl StyleSpec {
    /// A built-in style, or None for an unknown name.
    ///
    /// The full generated catalogue lives in `bundled_skins.json`; this
    /// function covers the legacy names and the four original presets so
    /// unit tests and direct renderers keep working.
    #[must_use]
    pub fn builtin(name: &str) -> Option<Self> {
        let mut style = builtin_seed(name);
        match name {
            "loom" => style.label = String::from("Loom"),
            "folio" => {
                style.label = String::from("Folio");
                style.sidebar = Flag::OFF;
                style.sidebar_style = SidebarStyle::None;
                style.content_width = 104;
                style.header = HeaderStyle::Editorial;
                style.tabs = TabStyle::Underline;
                style.divider = DividerStyle::Hairline;
                style.composer = ComposerStyle::Rule;
                style.glyph_set = GlyphSet::Minimal;
                style.code_style = CodeStyle::Bare;
            }
            "signal" => {
                style.label = String::from("Signal");
                style.sidebar_width = 24;
                style.sidebar_style = SidebarStyle::Log;
                style.header = HeaderStyle::Instrument;
                style.tabs = TabStyle::Numbered;
                style.divider = DividerStyle::Double;
                style.composer = ComposerStyle::Rule;
                style.density = Density::Compact;
                style.bubble = BubbleStyle::Left;
                style.line_numbers = Flag::ON;
            }
            "ayu-slate" => {
                style.label = String::from("Ayu Slate");
                style.sidebar_width = 28;
                style.description =
                    String::from("Ink-blue cockpit with cyan tabs and amber syntax");
            }
            "paper-editorial" => {
                style.label = String::from("Paper Editorial");
                style.description = String::from("Warm paper reading room with terracotta accent");
                style.sidebar = Flag::OFF;
                style.sidebar_style = SidebarStyle::None;
                style.content_width = 104;
                style.header = HeaderStyle::Editorial;
                style.tabs = TabStyle::Underline;
                style.divider = DividerStyle::Hairline;
                style.composer = ComposerStyle::Rule;
                style.glyph_set = GlyphSet::Minimal;
                style.code_style = CodeStyle::Bare;
            }
            "phosphor-lab" => {
                style.label = String::from("Phosphor Lab");
                style.description = String::from("Green CRT instrument with line-numbered log");
                style.sidebar_width = 28;
                style.sidebar_style = SidebarStyle::Log;
                style.header = HeaderStyle::Instrument;
                style.tabs = TabStyle::Numbered;
                style.divider = DividerStyle::Double;
                style.composer = ComposerStyle::Rule;
                style.density = Density::Compact;
                style.bubble = BubbleStyle::Left;
                style.line_numbers = Flag::ON;
            }
            "pulse" => {
                style.label = String::from("Pulse");
                style.description =
                    String::from("Black chassis, cyan-magenta statusline and one inset panel");
                style.sidebar = Flag::OFF;
                style.sidebar_style = SidebarStyle::None;
                style.content_width = 112;
                style.tabs = TabStyle::Inline;
                style.composer = ComposerStyle::Box;
                style.footer = FooterStyle::Bar;
                style.glyph_set = GlyphSet::Minimal;
                style.bubble = BubbleStyle::Left;
                style.upper_labels = Flag::OFF;
            }
            "orchid-blueprint" => {
                style.label = String::from("Orchid Blueprint");
                style.description = String::from("Violet rail, persistent inspector, mint focus");
                style.sidebar_width = 28;
                style.navigation = Navigation::LeftRail;
                style.tabs = TabStyle::Rail;
                style.header = HeaderStyle::Fields;
                style.inspector = Flag::ON;
                style.inspector_width = 36;
                style.sidebar_style = SidebarStyle::Rail;
            }
            _ => return None,
        }
        Some(style)
    }

    /// Resolved glyph set for this style.
    #[must_use]
    pub const fn glyphs(&self) -> Glyphs {
        match self.glyph_set {
            GlyphSet::Geometric => Glyphs {
                brand: "◆",
                active: "●",
                idle: "○",
                branch: "⑂",
                prompt: "❯",
                bullet: "●",
                warning: "▲",
                arrow: "→",
                rail_active: "▌",
                permission: "◆",
                trace: "▸",
                tab_icons: ["◆", "▤", "◇", "§", "ƒ", "⑂", "{}"],
            },
            GlyphSet::Minimal => Glyphs {
                brand: "◆",
                active: "◆",
                idle: "◇",
                branch: "⑂",
                prompt: "›",
                bullet: "·",
                warning: "!",
                arrow: "›",
                rail_active: "▏",
                permission: "◆",
                trace: "›",
                tab_icons: ["·", "›", "·", "›", "·", "›", "·"],
            },
            GlyphSet::Ascii => Glyphs {
                brand: "*",
                active: "*",
                idle: "-",
                branch: "Y",
                prompt: ">",
                bullet: "*",
                warning: "!",
                arrow: "->",
                rail_active: "|",
                permission: "*",
                trace: ">",
                tab_icons: ["*", ">", "-", "#", "f", "Y", "{}"],
            },
            GlyphSet::Braille => Glyphs {
                brand: "⣿",
                active: "⣿",
                idle: "⠶",
                branch: "⣿",
                prompt: "❯",
                bullet: "⠂",
                warning: "⠠",
                arrow: "→",
                rail_active: "⣿",
                permission: "⣿",
                trace: "⠐",
                tab_icons: ["⣿", "⠶", "⠂", "⠤", "⠒", "⠲", "⠿"],
            },
        }
    }

    /// Divider glyph for this style.
    #[must_use]
    pub const fn divider_char(&self) -> Option<char> {
        match self.divider {
            DividerStyle::Rule | DividerStyle::Hairline => Some('─'),
            DividerStyle::Dashed => Some('┄'),
            DividerStyle::Double => Some('═'),
            DividerStyle::Ascii => Some('-'),
            DividerStyle::None => None,
        }
    }

    /// Number of rows the header occupies before the content starts.
    #[must_use]
    pub fn header_height(&self) -> usize {
        match self.header {
            HeaderStyle::Bar | HeaderStyle::Instrument => 3,
            HeaderStyle::Editorial => 5,
            HeaderStyle::Fields => {
                if self.tabs == TabStyle::Rail && self.navigation == Navigation::LeftRail {
                    2
                } else {
                    3
                }
            }
        }
    }

    /// Validate names and bounds for a style definition.
    ///
    /// # Errors
    /// Returns a message naming the invalid field.
    pub fn validate(&self) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty()
            || !name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
        {
            return Err(format!(
                "style name '{}' must contain only letters, digits, '-' or '_'",
                self.name
            ));
        }
        if !(16..=60).contains(&self.sidebar_width) {
            return Err(format!(
                "style '{}' sidebar_width {} is outside 16..=60",
                self.name, self.sidebar_width
            ));
        }
        if !(40..=200).contains(&self.sidebar_min_width) {
            return Err(format!(
                "style '{}' sidebar_min_width {} is outside 40..=200",
                self.name, self.sidebar_min_width
            ));
        }
        if !(20..=60).contains(&self.inspector_width) {
            return Err(format!(
                "style '{}' inspector_width {} is outside 20..=60",
                self.name, self.inspector_width
            ));
        }
        if self.content_width != 0 && !(40..=160).contains(&self.content_width) {
            return Err(format!(
                "style '{}' content_width {} must be 0 or inside 40..=160",
                self.name, self.content_width
            ));
        }
        Ok(())
    }
}

/// The active style catalog: built-ins plus custom/plugin definitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleCatalog {
    styles: Vec<StyleSpec>,
}

impl Default for StyleCatalog {
    fn default() -> Self {
        Self::bundled()
    }
}

/// Skins generated from the Go design catalogue (`bundled_skins.json`).
#[must_use]
pub fn bundled_skins() -> Vec<StyleSpec> {
    let value: Value =
        serde_json::from_str(include_str!("bundled_skins.json")).unwrap_or(Value::Null);
    value
        .get("styles")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(|item| serde_json::from_value(item.clone()).ok())
                .collect()
        })
}

impl StyleCatalog {
    /// Built-in layouts.
    #[must_use]
    pub fn bundled() -> Self {
        let mut catalog = Self {
            styles: std::iter::once("pulse")
                .filter_map(StyleSpec::builtin)
                .collect(),
        };
        for style in bundled_skins() {
            let _ = catalog.insert(style);
        }
        catalog
    }

    /// Look up one style by name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&StyleSpec> {
        self.styles.iter().find(|style| style.name == name)
    }

    /// Style names in cycle order.
    #[must_use]
    pub fn names(&self) -> Vec<&str> {
        self.styles
            .iter()
            .map(|style| style.name.as_str())
            .collect()
    }

    /// All style definitions.
    #[must_use]
    pub fn styles(&self) -> &[StyleSpec] {
        &self.styles
    }

    /// Next style name after current, wrapping.
    #[must_use]
    pub fn next(&self, current: &str) -> String {
        if self.styles.is_empty() {
            return String::from("pulse");
        }
        let index = self
            .styles
            .iter()
            .position(|style| style.name == current)
            .map_or(0, |index| (index + 1) % self.styles.len());
        self.styles[index].name.clone()
    }

    /// Insert or replace a validated style.
    ///
    /// # Errors
    /// Returns a validation message.
    pub fn insert(&mut self, style: StyleSpec) -> Result<(), String> {
        style.validate()?;
        if style.sidebar.is_on() || style.inspector.is_on() {
            return Err(format!(
                "style '{}' uses the retired sidebar layout; use the Pulse layout",
                style.name
            ));
        }
        let mut style = style;
        style.label = if style.label.trim().is_empty() {
            style.name.clone()
        } else {
            style.label.trim().to_owned()
        };
        if let Some(index) = self.styles.iter().position(|item| item.name == style.name) {
            self.styles[index] = style;
        } else {
            self.styles.push(style);
        }
        Ok(())
    }

    /// Load custom styles from a JSON or TOML file.
    ///
    /// # Errors
    /// Returns a message for unreadable files, malformed files or invalid styles.
    pub fn load_file(path: &Path) -> Result<Self, String> {
        Self::load_file_with_defined(path).map(|(catalog, _)| catalog)
    }

    /// Load custom styles and report only the names defined by the file.
    ///
    /// # Errors
    /// Returns a message for unreadable files, malformed files or invalid styles.
    pub fn load_file_with_defined(path: &Path) -> Result<(Self, Vec<String>), String> {
        let text =
            fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut catalog = Self::bundled();
        let specs = parse_style_file(path, &text)?;
        let mut defined = Vec::new();
        for style in specs {
            defined.push(style.name.clone());
            catalog
                .insert(style)
                .map_err(|error| format!("{}: {error}", path.display()))?;
        }
        Ok((catalog, defined))
    }
}

fn parse_style_file(path: &Path, text: &str) -> Result<Vec<StyleSpec>, String> {
    #[derive(Deserialize)]
    struct Wrapper {
        styles: Vec<StyleSpec>,
    }
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if extension == "toml" {
        let wrapper: Wrapper = toml::from_str(text).map_err(|error| error.to_string())?;
        Ok(wrapper.styles)
    } else {
        let value: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
        if value.is_array() {
            serde_json::from_value(value).map_err(|error| error.to_string())
        } else {
            let wrapper: Wrapper =
                serde_json::from_value(value).map_err(|error| error.to_string())?;
            Ok(wrapper.styles)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Flag, ReplStyle, StyleCatalog, StyleSpec};

    #[test]
    fn builtins_cycle_and_validate() {
        let catalog = StyleCatalog::bundled();
        assert_eq!(catalog.names(), vec!["pulse"]);
        assert_eq!(catalog.next("pulse"), "pulse");
        let pulse = StyleSpec::builtin("pulse").unwrap_or_else(|| panic!("pulse"));
        assert!(!pulse.sidebar.is_on());
        assert_eq!(catalog.names().first().copied(), Some("pulse"));
    }

    #[test]
    fn generated_catalogue_has_only_pulse_and_custom_styles_still_load() {
        let catalog = StyleCatalog::bundled();
        assert_eq!(catalog.names(), vec!["pulse"]);
        let mut custom = catalog.clone();
        let mut style = StyleSpec::builtin("pulse").unwrap_or_else(|| panic!("pulse"));
        style.name = String::from("custom-reading");
        style.label = String::from("Custom Reading");
        style.upper_labels = Flag::ON;
        style.footer_hints = Flag::OFF;
        custom
            .insert(style)
            .unwrap_or_else(|_| panic!("custom style inserts"));
        assert!(custom.get("custom-reading").is_some());
        assert_eq!(custom.next("pulse"), "custom-reading");
        for retired in [
            "ember-atelier",
            "mono-press",
            "nocturne",
            "paper-editorial",
            "ayu-slate",
        ] {
            assert!(catalog.get(retired).is_none(), "retired style {retired}");
        }
    }

    #[test]
    fn repl_styles_parse_alias_and_serialize() {
        assert_eq!(ReplStyle::parse("notebook"), Some(ReplStyle::Notebook));
        assert_eq!(ReplStyle::parse("cards"), Some(ReplStyle::Notebook));
        assert_eq!(ReplStyle::parse("ledger"), Some(ReplStyle::Ledger));
        assert_eq!(ReplStyle::parse("editorial"), Some(ReplStyle::Ledger));
        assert_eq!(ReplStyle::parse("instrument"), Some(ReplStyle::Instrument));
        assert_eq!(ReplStyle::parse("compact"), Some(ReplStyle::Instrument));
        assert_eq!(ReplStyle::parse("unknown"), None);
        assert_eq!(
            serde_json::to_string(&ReplStyle::Ledger)
                .unwrap_or_else(|_| panic!("serialize repl style")),
            "\"ledger\""
        );
    }

    #[test]
    fn custom_style_is_validated_and_inserted() {
        let mut catalog = StyleCatalog::bundled();
        catalog
            .insert(StyleSpec {
                name: String::from("compact"),
                label: String::from("Compact"),
                sidebar: Flag::OFF,
                sidebar_width: 22,
                sidebar_min_width: 90,
                footer_hints: Flag::OFF,
                ..StyleSpec::default()
            })
            .unwrap_or_else(|_| panic!("valid style"));
        assert_eq!(catalog.names().last().copied(), Some("compact"));
        let bad = catalog.insert(StyleSpec {
            name: String::from("bad name"),
            ..StyleSpec::default()
        });
        assert!(bad.is_err());
        let bad_width = catalog.insert(StyleSpec {
            name: String::from("narrow-inspector"),
            inspector_width: 5,
            ..StyleSpec::default()
        });
        assert!(bad_width.is_err());
    }
}
