//! AST-backed syntax highlighting for TUI cell code and diffs.
//!
//! Uses tree-sitter grammars to assign semantic roles to leaf tokens. Each
//! role maps to a theme's `SyntaxStyle` (foreground colour plus bold, italic,
//! underline, dim and reverse attributes), with longest-prefix fallback.

use automata_ui::{SyntaxStyle, SyntaxTokens, Theme};
use tree_sitter::{Node, Parser};

/// One semantic syntax role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyntaxRole {
    Keyword,
    KeywordControl,
    KeywordFunction,
    KeywordType,
    String,
    StringEscape,
    StringRegex,
    Comment,
    CommentDoc,
    Number,
    NumberFloat,
    Constant,
    ConstantBuiltin,
    Function,
    FunctionMethod,
    FunctionCall,
    FunctionBuiltin,
    TypeName,
    TypeDefinition,
    TypeBuiltin,
    TypeParameter,
    Variable,
    VariableDefinition,
    VariableParameter,
    VariableMember,
    Property,
    Decorator,
    TagAttribute,
    Operator,
    OperatorKeyword,
    Punctuation,
    Delimiter,
    Markup,
    MarkupHeading,
    MarkupLink,
    MarkupCode,
    MarkupQuote,
    MarkupList,
    Tag,
    Special,
    Invalid,
}

impl SyntaxRole {
    /// Canonical theme role name (tree-sitter/Helix style scope).
    #[must_use]
    pub fn token_name(self) -> &'static str {
        match self {
            Self::Keyword => "keyword",
            Self::KeywordControl => "keyword.control",
            Self::KeywordFunction => "keyword.function",
            Self::KeywordType => "keyword.type",
            Self::String => "string",
            Self::StringEscape => "string.escape",
            Self::StringRegex => "string.regex",
            Self::Comment => "comment",
            Self::CommentDoc => "comment.doc",
            Self::Number => "number",
            Self::NumberFloat => "number.float",
            Self::Constant => "constant",
            Self::ConstantBuiltin => "constant.builtin",
            Self::Function => "function",
            Self::FunctionMethod => "function.method",
            Self::FunctionCall => "function.call",
            Self::FunctionBuiltin => "function.builtin",
            Self::TypeName => "type",
            Self::TypeDefinition => "type.definition",
            Self::TypeBuiltin => "type.builtin",
            Self::TypeParameter => "type.parameter",
            Self::Variable => "variable",
            Self::VariableDefinition => "variable.definition",
            Self::VariableParameter => "variable.parameter",
            Self::VariableMember => "variable.member",
            Self::Property => "property",
            Self::Decorator => "attribute",
            Self::TagAttribute => "tag.attribute",
            Self::Operator => "operator",
            Self::OperatorKeyword => "operator.keyword",
            Self::Punctuation => "punctuation",
            Self::Delimiter => "delimiter",
            Self::Markup => "markup",
            Self::MarkupHeading => "markup.heading",
            Self::MarkupLink => "markup.link",
            Self::MarkupCode => "markup.code",
            Self::MarkupQuote => "markup.quote",
            Self::MarkupList => "markup.list",
            Self::Tag => "tag",
            Self::Special => "special",
            Self::Invalid => "invalid",
        }
    }

    /// Legacy colour lookup from a theme's base syntax tokens.
    #[must_use]
    pub fn colour(self, syntax: &SyntaxTokens) -> &str {
        syntax.role(self.token_name()).unwrap_or("#bfbdb6")
    }

    /// Resolve the full styled role from a theme.
    #[must_use]
    pub fn style(self, theme: &Theme) -> SyntaxStyle {
        theme.syntax_style(self.token_name())
    }
}

/// A highlighted line as `(text, role)` segments. `None` is whitespace/plain.
pub type HighlightedLine = Vec<(String, Option<SyntaxRole>)>;

/// Supported tree-sitter languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Python,
    Rust,
    TypeScript,
    JavaScript,
    Json,
    Bash,
    Cpp,
    Luau,
    Glsl,
}

impl Language {
    /// Detect a language from a fence tag or file extension.
    #[must_use]
    pub fn detect(label: &str) -> Option<Self> {
        let lowered = label.trim().to_ascii_lowercase();
        let token = lowered
            .rsplit(['/', '\\', '.'])
            .next()
            .unwrap_or(lowered.as_str());
        match token {
            "py" | "pyi" | "python" | "python3" => Some(Self::Python),
            "rs" | "rust" => Some(Self::Rust),
            "ts" | "tsx" | "mts" | "cts" | "typescript" => Some(Self::TypeScript),
            "js" | "jsx" | "javascript" | "mjs" | "cjs" => Some(Self::JavaScript),
            "json" | "jsonc" => Some(Self::Json),
            "sh" | "bash" | "shell" | "zsh" => Some(Self::Bash),
            "c" | "h" | "cc" | "cpp" | "c++" | "cxx" | "hpp" | "hh" | "hxx" => Some(Self::Cpp),
            "lua" | "luau" => Some(Self::Luau),
            "glsl" | "vert" | "frag" | "vs" | "fs" => Some(Self::Glsl),
            _ => None,
        }
    }

    fn grammar(self) -> tree_sitter::Language {
        match self {
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::TypeScript | Self::JavaScript => {
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
            }
            Self::Json => tree_sitter_json::LANGUAGE.into(),
            Self::Bash => tree_sitter_bash::LANGUAGE.into(),
            Self::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Self::Luau => tree_sitter_luau::LANGUAGE.into(),
            Self::Glsl => tree_sitter_glsl::LANGUAGE_GLSL.into(),
        }
    }
}

/// Highlight Python source (compatibility entry point).
#[must_use]
pub fn highlight_python(source: &str) -> Vec<HighlightedLine> {
    highlight(source, Language::Python)
}

/// Lexical fallback for languages without a bundled tree-sitter grammar.
///
/// Emits the same `SyntaxRole` spans as the AST path so unknown fenced or
/// file blocks still resolve through the theme's syntax palette.
#[must_use]
pub fn highlight_fallback(source: &str) -> Vec<HighlightedLine> {
    let mut spans: Vec<(String, Option<SyntaxRole>)> = Vec::new();
    let chars: Vec<(usize, char)> = source.char_indices().collect();
    let byte_at = |index: usize| chars.get(index).map_or(source.len(), |(byte, _)| *byte);
    let is_op = |ch: char| "+-*/%=<>!&|^~?".contains(ch);
    let is_punct = |ch: char| "()[]{}.,;:@".contains(ch);
    let mut index = 0usize;
    while index < chars.len() {
        let (start, ch) = chars[index];
        let next = chars.get(index + 1).map(|(_, c)| *c);
        if (ch == '/' && next == Some('/')) || ch == '#' {
            let mut end_index = index;
            while end_index < chars.len() && chars[end_index].1 != '\n' {
                end_index += 1;
            }
            push_merged(
                &mut spans,
                &source[start..byte_at(end_index)],
                Some(SyntaxRole::Comment),
            );
            index = end_index;
            continue;
        }
        if ch == '/' && next == Some('*') {
            let mut end_index = index + 2;
            while end_index + 1 < chars.len()
                && !(chars[end_index].1 == '*' && chars[end_index + 1].1 == '/')
            {
                end_index += 1;
            }
            end_index = if end_index + 1 < chars.len() {
                end_index + 2
            } else {
                chars.len()
            };
            push_merged(
                &mut spans,
                &source[start..byte_at(end_index)],
                Some(SyntaxRole::Comment),
            );
            index = end_index;
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            let mut end_index = index + 1;
            let mut escaped = false;
            while end_index < chars.len() {
                let current = chars[end_index].1;
                if escaped {
                    escaped = false;
                } else if current == '\\' {
                    escaped = true;
                } else if current == ch {
                    end_index += 1;
                    break;
                }
                end_index += 1;
            }
            push_merged(
                &mut spans,
                &source[start..byte_at(end_index)],
                Some(SyntaxRole::String),
            );
            index = end_index;
            continue;
        }
        if ch.is_ascii_digit() {
            let mut end_index = index + 1;
            while end_index < chars.len()
                && (chars[end_index].1.is_ascii_alphanumeric()
                    || matches!(chars[end_index].1, '.' | '_'))
            {
                end_index += 1;
            }
            push_merged(
                &mut spans,
                &source[start..byte_at(end_index)],
                Some(SyntaxRole::Number),
            );
            index = end_index;
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let mut end_index = index + 1;
            while end_index < chars.len()
                && (chars[end_index].1.is_ascii_alphanumeric() || chars[end_index].1 == '_')
            {
                end_index += 1;
            }
            let word = &source[start..byte_at(end_index)];
            let role = if fallback_control_keyword(word) {
                SyntaxRole::KeywordControl
            } else if is_constant(word) {
                SyntaxRole::Constant
            } else if fallback_keyword(word) {
                SyntaxRole::Keyword
            } else {
                SyntaxRole::Variable
            };
            push_merged(&mut spans, word, Some(role));
            index = end_index;
            continue;
        }
        if is_punct(ch) {
            push_merged(
                &mut spans,
                &source[start..byte_at(index + 1)],
                Some(SyntaxRole::Punctuation),
            );
            index += 1;
            continue;
        }
        if is_op(ch) {
            let mut end_index = index + 1;
            while end_index < chars.len() && is_op(chars[end_index].1) {
                end_index += 1;
            }
            push_merged(
                &mut spans,
                &source[start..byte_at(end_index)],
                Some(SyntaxRole::Operator),
            );
            index = end_index;
            continue;
        }
        let mut end_index = index + 1;
        while end_index < chars.len() {
            let current = chars[end_index].1;
            let token_start = current.is_ascii_alphanumeric()
                || current == '_'
                || matches!(
                    current,
                    '"' | '\''
                        | '`'
                        | '/'
                        | '#'
                        | '('
                        | ')'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '.'
                        | ','
                        | ';'
                        | ':'
                        | '@'
                )
                || is_op(current);
            if token_start {
                break;
            }
            end_index += 1;
        }
        push_merged(&mut spans, &source[start..byte_at(end_index)], None);
        index = end_index;
    }
    split_lines(&spans)
}

fn fallback_control_keyword(text: &str) -> bool {
    matches!(
        text,
        "if" | "else"
            | "elif"
            | "for"
            | "while"
            | "do"
            | "switch"
            | "case"
            | "default"
            | "try"
            | "catch"
            | "except"
            | "finally"
            | "return"
            | "break"
            | "continue"
            | "yield"
            | "await"
            | "async"
            | "throw"
            | "raise"
            | "match"
            | "when"
            | "in"
            | "of"
            | "and"
            | "or"
            | "not"
            | "is"
            | "with"
            | "as"
            | "then"
            | "fi"
            | "done"
            | "esac"
    )
}

fn fallback_keyword(text: &str) -> bool {
    matches!(
        text,
        "def"
            | "fn"
            | "func"
            | "function"
            | "class"
            | "struct"
            | "enum"
            | "trait"
            | "impl"
            | "interface"
            | "type"
            | "const"
            | "let"
            | "var"
            | "val"
            | "mut"
            | "static"
            | "public"
            | "private"
            | "protected"
            | "export"
            | "import"
            | "from"
            | "include"
            | "using"
            | "namespace"
            | "module"
            | "package"
            | "use"
            | "mod"
            | "pub"
            | "extern"
            | "crate"
            | "where"
            | "new"
            | "this"
            | "self"
            | "super"
            | "extends"
            | "implements"
            | "defer"
            | "go"
            | "select"
            | "chan"
            | "range"
            | "pass"
            | "lambda"
            | "none"
            | "null"
            | "nil"
            | "true"
            | "false"
            | "None"
            | "True"
            | "False"
    )
}

/// Highlight source in a given language.
#[must_use]
pub fn highlight(source: &str, language: Language) -> Vec<HighlightedLine> {
    let mut spans: Vec<(String, Option<SyntaxRole>)> = Vec::new();
    if let Some(tree) = parse(source, language) {
        let mut leaves = Vec::new();
        collect_leaves(tree.root_node(), &mut leaves);
        leaves.sort_by_key(Node::start_byte);
        let mut cursor = 0usize;
        for node in leaves {
            let start = node.start_byte();
            let end = node.end_byte();
            if start < cursor || end <= start || end > source.len() {
                continue;
            }
            if start > cursor {
                spans.push((source[cursor..start].to_owned(), None));
            }
            let text = &source[start..end];
            let role = classify(language, node, text);
            push_merged(&mut spans, text, Some(role));
            cursor = end;
        }
        if cursor < source.len() {
            spans.push((source[cursor..].to_owned(), None));
        }
    } else {
        spans.push((source.to_owned(), None));
    }
    split_lines(&spans)
}

fn parse(source: &str, language: Language) -> Option<tree_sitter::Tree> {
    let mut parser = Parser::new();
    parser.set_language(&language.grammar()).ok()?;
    parser.parse(source, None)
}

fn collect_leaves<'a>(node: Node<'a>, out: &mut Vec<Node<'a>>) {
    if node.child_count() == 0 {
        if node.end_byte() > node.start_byte() {
            out.push(node);
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_leaves(child, out);
    }
}

fn is_control_keyword(language: Language, text: &str) -> bool {
    match language {
        Language::Python => matches!(
            text,
            "if" | "elif"
                | "else"
                | "for"
                | "while"
                | "try"
                | "except"
                | "finally"
                | "with"
                | "match"
                | "case"
                | "return"
                | "yield"
                | "break"
                | "continue"
                | "raise"
                | "pass"
                | "assert"
                | "and"
                | "or"
                | "not"
                | "in"
                | "is"
                | "await"
                | "async"
                | "lambda"
        ),
        Language::Rust => matches!(
            text,
            "if" | "else"
                | "match"
                | "loop"
                | "while"
                | "for"
                | "in"
                | "return"
                | "break"
                | "continue"
                | "await"
                | "async"
                | "move"
                | "where"
                | "unsafe"
        ),
        Language::TypeScript | Language::JavaScript => matches!(
            text,
            "if" | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "try"
                | "catch"
                | "finally"
                | "return"
                | "throw"
                | "break"
                | "continue"
                | "yield"
                | "await"
                | "in"
                | "of"
                | "typeof"
                | "instanceof"
                | "new"
                | "delete"
                | "void"
                | "with"
        ),
        Language::Json => false,
        Language::Bash => matches!(
            text,
            "if" | "then"
                | "elif"
                | "else"
                | "fi"
                | "for"
                | "while"
                | "until"
                | "do"
                | "done"
                | "case"
                | "esac"
                | "in"
                | "return"
                | "exit"
                | "break"
                | "continue"
        ),
        Language::Cpp => matches!(
            text,
            "if" | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "try"
                | "catch"
                | "throw"
                | "return"
                | "break"
                | "continue"
                | "goto"
                | "sizeof"
        ),
        Language::Luau => matches!(
            text,
            "if" | "then"
                | "elseif"
                | "else"
                | "for"
                | "while"
                | "do"
                | "repeat"
                | "until"
                | "return"
                | "break"
                | "continue"
                | "and"
                | "or"
                | "not"
                | "in"
                | "end"
        ),
        Language::Glsl => matches!(
            text,
            "if" | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "return"
                | "break"
                | "continue"
                | "discard"
        ),
    }
}

fn is_declaration_keyword(language: Language, text: &str) -> bool {
    match language {
        Language::Python => matches!(
            text,
            "def" | "class" | "import" | "from" | "as" | "global" | "nonlocal" | "del"
        ),
        Language::Rust => matches!(
            text,
            "fn" | "let"
                | "mut"
                | "const"
                | "static"
                | "struct"
                | "enum"
                | "trait"
                | "impl"
                | "mod"
                | "use"
                | "pub"
                | "crate"
                | "super"
                | "type"
                | "dyn"
                | "ref"
        ),
        Language::TypeScript | Language::JavaScript => matches!(
            text,
            "function"
                | "class"
                | "interface"
                | "type"
                | "enum"
                | "import"
                | "export"
                | "from"
                | "as"
                | "const"
                | "let"
                | "var"
                | "extends"
                | "implements"
                | "public"
                | "private"
                | "protected"
                | "readonly"
                | "static"
                | "abstract"
        ),
        Language::Json => false,
        Language::Bash => matches!(
            text,
            "function" | "export" | "local" | "readonly" | "declare" | "source" | "alias"
        ),
        Language::Cpp => matches!(
            text,
            "int"
                | "float"
                | "double"
                | "char"
                | "void"
                | "bool"
                | "auto"
                | "const"
                | "static"
                | "struct"
                | "class"
                | "enum"
                | "union"
                | "namespace"
                | "using"
                | "typedef"
                | "template"
                | "typename"
                | "public"
                | "private"
                | "protected"
                | "virtual"
                | "override"
                | "new"
                | "delete"
                | "include"
        ),
        Language::Luau => matches!(text, "local" | "function" | "type" | "export"),
        Language::Glsl => matches!(
            text,
            "uniform"
                | "in"
                | "out"
                | "inout"
                | "const"
                | "struct"
                | "layout"
                | "precision"
                | "highp"
                | "mediump"
                | "lowp"
                | "void"
                | "float"
                | "int"
                | "bool"
                | "vec2"
                | "vec3"
                | "vec4"
                | "mat2"
                | "mat3"
                | "mat4"
                | "sampler2D"
        ),
    }
}

fn is_builtin_type(language: Language, text: &str) -> bool {
    match language {
        Language::Python => matches!(
            text,
            "int"
                | "str"
                | "float"
                | "bool"
                | "list"
                | "dict"
                | "set"
                | "tuple"
                | "bytes"
                | "object"
                | "NoneType"
                | "Any"
        ),
        Language::Rust => matches!(
            text,
            "i8" | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "f32"
                | "f64"
                | "bool"
                | "char"
                | "str"
                | "String"
                | "Vec"
                | "Option"
                | "Result"
                | "Box"
                | "Arc"
        ),
        Language::TypeScript | Language::JavaScript => matches!(
            text,
            "number"
                | "string"
                | "boolean"
                | "any"
                | "unknown"
                | "never"
                | "void"
                | "object"
                | "symbol"
                | "bigint"
        ),
        Language::Cpp => matches!(
            text,
            "int"
                | "float"
                | "double"
                | "char"
                | "void"
                | "bool"
                | "size_t"
                | "uint8_t"
                | "uint32_t"
                | "int32_t"
                | "int64_t"
                | "string"
        ),
        Language::Glsl => matches!(
            text,
            "void"
                | "float"
                | "int"
                | "bool"
                | "vec2"
                | "vec3"
                | "vec4"
                | "mat2"
                | "mat3"
                | "mat4"
                | "sampler2D"
        ),
        _ => false,
    }
}

fn is_constant(text: &str) -> bool {
    matches!(
        text,
        "True" | "False" | "None" | "true" | "false" | "null" | "nil" | "undefined"
    )
}

fn is_special(text: &str) -> bool {
    matches!(text, "self" | "this" | "super" | "cls")
}

fn is_operator_text(text: &str) -> bool {
    matches!(
        text,
        "=" | "+"
            | "-"
            | "*"
            | "/"
            | "//"
            | "%"
            | "**"
            | "=="
            | "!="
            | "<"
            | ">"
            | "<="
            | ">="
            | "+="
            | "-="
            | "*="
            | "/="
            | "->"
            | "=>"
            | ":="
            | "<<"
            | ">>"
            | "&"
            | "|"
            | "^"
            | "~"
            | "&&"
            | "||"
            | "!"
            | "?"
            | "??"
            | "?."
            | "::"
            | ".."
            | "..="
            | "..."
            | "++"
            | "--"
            | "|>"
            | "<-"
            | "and"
            | "or"
            | "not"
            | "in"
            | "is"
    )
}

fn is_punctuation_text(text: &str) -> bool {
    matches!(
        text,
        "(" | ")" | "[" | "]" | "{" | "}" | "," | ":" | "." | ";" | "@" | "#" | "'" | "\\"
    )
}

fn ancestor_has_kind(mut node: Node<'_>, needle: &str) -> bool {
    let mut depth = 0;
    while let Some(parent) = node.parent() {
        if parent.kind().contains(needle) {
            return true;
        }
        node = parent;
        depth += 1;
        if depth > 4 {
            break;
        }
    }
    false
}

fn classify(language: Language, node: Node<'_>, text: &str) -> SyntaxRole {
    let kind = node.kind();
    if kind == "ERROR" {
        return SyntaxRole::Invalid;
    }
    if kind == "escape_sequence" || kind == "character_escape" {
        return SyntaxRole::StringEscape;
    }
    if language == Language::Json {
        let mut current = node;
        let mut in_key = false;
        let mut inside_string = kind.contains("string") || kind == "\"";
        for _ in 0..4 {
            let Some(parent) = current.parent() else {
                break;
            };
            if parent.kind() == "pair" {
                if parent.child_by_field_name("key") == Some(current) {
                    in_key = true;
                }
                break;
            }
            if parent.kind() == "string" {
                inside_string = true;
            }
            current = parent;
        }
        if in_key {
            return SyntaxRole::Variable;
        }
        if inside_string && kind == "\"" {
            return SyntaxRole::String;
        }
    }
    if kind.contains("doc")
        || text.starts_with("///")
        || text.starts_with("//!")
        || text.starts_with("/**")
        || text.starts_with("/*!")
    {
        return SyntaxRole::CommentDoc;
    }
    if kind.contains("comment") {
        if text.starts_with("##") {
            return SyntaxRole::CommentDoc;
        }
        return SyntaxRole::Comment;
    }
    if kind.contains("regex") {
        return SyntaxRole::StringRegex;
    }
    if kind.contains("string") || kind == "char_literal" || kind == "character" {
        return SyntaxRole::String;
    }
    if kind.contains("float") || (kind.contains("number") && text.contains('.')) {
        return SyntaxRole::NumberFloat;
    }
    if kind.contains("integer") || kind.contains("number_literal") || kind == "number" {
        return SyntaxRole::Number;
    }
    if kind == "null"
        || text == "None"
        || kind.contains("boolean")
        || matches!(text, "true" | "false" | "True" | "False")
    {
        return SyntaxRole::ConstantBuiltin;
    }
    if is_constant(text) {
        return SyntaxRole::Constant;
    }
    if node
        .parent()
        .is_some_and(|parent| parent.kind().contains("attribute") && parent.kind().contains("jsx"))
    {
        return SyntaxRole::TagAttribute;
    }
    if kind.contains("decorator") || kind == "attribute_item" || kind.contains("attribute") {
        return SyntaxRole::Decorator;
    }
    if kind == "primitive_type" {
        return SyntaxRole::TypeBuiltin;
    }
    if kind.contains("tag") || kind == "tag_name" {
        return SyntaxRole::Tag;
    }
    if is_special(text) && kind == "identifier" {
        return SyntaxRole::Special;
    }
    if kind == "identifier"
        || kind.ends_with("_identifier")
        || kind == "property_name"
        || kind == "shorthand_property_identifier"
    {
        if let Some(parent) = node.parent() {
            let parent_kind = parent.kind();
            if (parent_kind.contains("function") || parent_kind.contains("method"))
                && parent.child_by_field_name("name") == Some(node)
            {
                if parent_kind.contains("method") {
                    return SyntaxRole::FunctionMethod;
                }
                return SyntaxRole::Function;
            }
            if (parent_kind.contains("class")
                || parent_kind.contains("struct")
                || parent_kind.contains("enum")
                || parent_kind.contains("interface")
                || parent_kind.contains("trait")
                || parent_kind.contains("type_definition"))
                && parent.child_by_field_name("name") == Some(node)
            {
                return SyntaxRole::TypeName;
            }
            if parent_kind.contains("parameter") {
                return SyntaxRole::VariableParameter;
            }
            if parent_kind.contains("type_parameter") {
                return SyntaxRole::TypeParameter;
            }
            if parent_kind == "call"
                || parent_kind == "call_expression"
                || parent_kind == "method_invocation"
            {
                if parent.child_by_field_name("function") == Some(node)
                    || parent.child_by_field_name("name") == Some(node)
                {
                    return SyntaxRole::FunctionCall;
                }
            }
            if parent.child_by_field_name("property") == Some(node)
                || parent.child_by_field_name("field") == Some(node)
                || parent.child_by_field_name("attribute") == Some(node)
            {
                if parent_kind == "attribute"
                    && parent.parent().is_some_and(|grand| {
                        grand.kind().contains("call")
                            && grand.child_by_field_name("function") == Some(parent)
                    })
                {
                    return SyntaxRole::FunctionMethod;
                }
                return SyntaxRole::VariableMember;
            }
            if parent_kind == "type" || parent_kind == "type_arguments" {
                return SyntaxRole::TypeName;
            }
        }
        if kind == "type_identifier" {
            if is_builtin_type(language, text) {
                return SyntaxRole::TypeBuiltin;
            }
            return SyntaxRole::TypeName;
        }
        if is_builtin_type(language, text) {
            return SyntaxRole::TypeBuiltin;
        }
        return SyntaxRole::Variable;
    }
    if matches!(text, "and" | "or" | "not" | "in" | "is" | "of" | "as") {
        return SyntaxRole::OperatorKeyword;
    }
    if is_control_keyword(language, text) {
        return SyntaxRole::KeywordControl;
    }
    if matches!(text, "def" | "fn" | "func" | "function" | "lambda") {
        return SyntaxRole::KeywordFunction;
    }
    if matches!(
        text,
        "class" | "struct" | "enum" | "trait" | "interface" | "type" | "impl"
    ) {
        return SyntaxRole::KeywordType;
    }
    if is_declaration_keyword(language, text) {
        return SyntaxRole::Keyword;
    }
    if is_operator_text(text) || kind.contains("operator") {
        return SyntaxRole::Operator;
    }
    if matches!(text, "(" | ")" | "[" | "]" | "{" | "}") {
        return SyntaxRole::Delimiter;
    }
    if is_punctuation_text(text) || kind.contains("punctuation") || kind == "delimiter" {
        return SyntaxRole::Punctuation;
    }
    if text
        .chars()
        .all(|ch| ch.is_ascii_alphabetic() || ch == '_' || ch == '-')
        && !text.is_empty()
    {
        return SyntaxRole::Variable;
    }
    SyntaxRole::Variable
}

fn push_merged(
    spans: &mut Vec<(String, Option<SyntaxRole>)>,
    text: &str,
    role: Option<SyntaxRole>,
) {
    if let Some((last_text, last_role)) = spans.last_mut()
        && *last_role == role
    {
        last_text.push_str(text);
    } else {
        spans.push((text.to_owned(), role));
    }
}

fn split_lines(spans: &[(String, Option<SyntaxRole>)]) -> Vec<HighlightedLine> {
    let mut lines = vec![Vec::new()];
    for (text, role) in spans {
        let mut start = 0;
        for (index, ch) in text.char_indices() {
            if ch == '\n' {
                if index > start {
                    lines
                        .last_mut()
                        .expect("line")
                        .push((text[start..index].to_owned(), *role));
                }
                lines.push(Vec::new());
                start = index + 1;
            }
        }
        if start < text.len() {
            lines
                .last_mut()
                .expect("line")
                .push((text[start..].to_owned(), *role));
        }
    }
    lines
}

/// Plain text of highlighted lines.
#[must_use]
pub fn plain(lines: &[HighlightedLine]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            line.iter()
                .map(|(text, _)| text.as_str())
                .collect::<String>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Language, SyntaxRole, highlight, highlight_fallback, highlight_python, plain};

    #[test]
    fn python_ast_roles_cover_keywords_strings_comments_numbers_and_defs() {
        let source = "import os\ndef greet(name: str) -> str:\n    # say hi\n    return f'hi {name}' + str(42)\n";
        let lines = highlight_python(source);
        let all: Vec<SyntaxRole> = lines
            .iter()
            .flat_map(|line| line.iter().filter_map(|(_, role)| *role))
            .collect();
        for role in [
            SyntaxRole::Keyword,
            SyntaxRole::KeywordFunction,
            SyntaxRole::KeywordControl,
            SyntaxRole::String,
            SyntaxRole::Comment,
            SyntaxRole::Function,
            SyntaxRole::TypeName,
            SyntaxRole::Number,
            SyntaxRole::Operator,
        ] {
            assert!(all.contains(&role), "missing {role:?} in {lines:?}");
        }
        assert_eq!(plain(&lines).join("\n").trim_end(), source.trim_end());
    }

    #[test]
    fn class_and_constant_roles_are_detected() {
        let lines = highlight_python("class Widget:\n    ready = True\n");
        let roles: Vec<SyntaxRole> = lines
            .iter()
            .flat_map(|line| line.iter().filter_map(|(_, role)| *role))
            .collect();
        assert!(roles.contains(&SyntaxRole::TypeName));
        assert!(roles.contains(&SyntaxRole::ConstantBuiltin));
    }

    #[test]
    fn invalid_source_still_round_trips() {
        let source = "def broken(:\n  x = \n";
        let lines = highlight_python(source);
        assert_eq!(plain(&lines).join("\n").trim_end(), source.trim_end());
    }

    #[test]
    fn other_languages_parse_with_rich_roles() {
        let rust = highlight("/// doc\nfn add(a: i32) -> i32 { a + 1 }\n", Language::Rust);
        let roles: Vec<SyntaxRole> = rust
            .iter()
            .flat_map(|line| line.iter().filter_map(|(_, role)| *role))
            .collect();
        assert!(roles.contains(&SyntaxRole::CommentDoc), "{roles:?}");
        assert!(roles.contains(&SyntaxRole::Function), "{roles:?}");
        assert!(roles.contains(&SyntaxRole::TypeBuiltin), "{roles:?}");
        assert_eq!(
            plain(&rust).join("\n").trim_end(),
            "/// doc\nfn add(a: i32) -> i32 { a + 1 }"
        );

        let json = highlight("{\"a\": [1, true, \"x\"]}", Language::Json);
        let roles: Vec<SyntaxRole> = json
            .iter()
            .flat_map(|line| line.iter().filter_map(|(_, role)| *role))
            .collect();
        assert!(roles.contains(&SyntaxRole::ConstantBuiltin), "{roles:?}");
        assert!(roles.contains(&SyntaxRole::Number), "{roles:?}");
        assert!(roles.contains(&SyntaxRole::String), "{roles:?}");

        let ts = highlight(
            "export function demo(v: string): number { return v.length; }",
            Language::TypeScript,
        );
        assert!(
            ts.iter()
                .flat_map(|line| line.iter().filter_map(|(_, role)| *role))
                .any(|role| role == SyntaxRole::KeywordControl),
            "{ts:?}"
        );
        assert_eq!(Language::detect("foo.rs"), Some(Language::Rust));
        assert_eq!(Language::detect("py"), Some(Language::Python));
        assert_eq!(Language::detect("c++"), Some(Language::Cpp));
        assert_eq!(Language::detect("foo.mts"), Some(Language::TypeScript));
        assert_eq!(Language::detect("unknown"), None);

        let keyed = highlight("{\"key\": \"value\"}", Language::Json);
        let spans: Vec<(String, Option<SyntaxRole>)> = keyed.into_iter().flatten().collect();
        assert!(
            spans
                .iter()
                .any(|(text, role)| text == "\"key\"" && *role == Some(SyntaxRole::Variable)),
            "{spans:?}"
        );
        assert!(
            spans
                .iter()
                .any(|(text, role)| text == "\"value\"" && *role == Some(SyntaxRole::String)),
            "{spans:?}"
        );
    }

    #[test]
    fn per_symbol_ast_roles_cover_definitions_calls_members_and_highlights() {
        let source = "def build(x: int) -> int:
    return parse(x.value) + 1.5 and True
";
        let lines = highlight_python(source);
        let roles: Vec<SyntaxRole> = lines
            .iter()
            .flat_map(|line| line.iter().filter_map(|(_, role)| *role))
            .collect();
        for role in [
            SyntaxRole::KeywordFunction,
            SyntaxRole::Function,
            SyntaxRole::FunctionCall,
            SyntaxRole::VariableMember,
            SyntaxRole::NumberFloat,
            SyntaxRole::ConstantBuiltin,
            SyntaxRole::OperatorKeyword,
        ] {
            assert!(roles.contains(&role), "missing {role:?} in {roles:?}");
        }
        let theme = automata_ui::ThemeCatalog::bundled()
            .get("dracula")
            .expect("dracula")
            .clone();
        let constant = theme.syntax_style("constant.builtin");
        assert!(
            constant.bg.is_some(),
            "builtin constant has highlight background"
        );
        let call = theme.syntax_style("function.call");
        let definition = theme.syntax_style("function.definition");
        assert_ne!(
            (call.fg, call.bold, call.italic, call.underline),
            (
                definition.fg,
                definition.bold,
                definition.italic,
                definition.underline
            ),
            "call and definition symbols keep distinct AST styles"
        );
    }

    #[test]
    fn lexical_fallback_uses_syntax_roles_and_round_trips() {
        let source = "// note\nlet x = \"hi\" + 42\n";
        let lines = highlight_fallback(source);
        let roles: Vec<SyntaxRole> = lines
            .iter()
            .flat_map(|line| line.iter().filter_map(|(_, role)| *role))
            .collect();
        for role in [
            SyntaxRole::Comment,
            SyntaxRole::Keyword,
            SyntaxRole::String,
            SyntaxRole::Operator,
            SyntaxRole::Number,
        ] {
            assert!(roles.contains(&role), "missing {role:?} in {lines:?}");
        }
        assert_eq!(plain(&lines).join("\n").trim_end(), source.trim_end());
    }
}
