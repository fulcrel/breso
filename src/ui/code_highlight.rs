use crate::artifacts::{clean_url_edges, is_safe_http_url};
use gpui::{rgba, Rgba};
use std::path::Path;

/// Detected programming / markup / data language for syntax highlighting and smart preview modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeLanguage {
    Rust,
    TypeScript,
    JavaScript,
    Python,
    Go,
    Json,
    Yaml,
    Toml,
    Shell,
    Sql,
    Html,
    Css,
    CLike,
    Dockerfile,
    Markdown,
    Plain,
}

impl CodeLanguage {
    pub fn detect(filename: &str, content: &str) -> Self {
        let lower_name = Path::new(filename)
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_else(|| filename.to_ascii_lowercase());

        if lower_name == "dockerfile" || lower_name.starts_with("dockerfile.") {
            return Self::Dockerfile;
        }
        if matches!(
            lower_name.as_str(),
            "makefile" | ".zshrc" | ".bashrc" | ".profile" | ".zprofile" | ".env"
        ) || lower_name.starts_with(".env.")
        {
            return Self::Shell;
        }
        if lower_name == "cargo.lock" {
            return Self::Toml;
        }

        let ext = Path::new(&lower_name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        match ext {
            "rs" => Self::Rust,
            "ts" | "tsx" | "mts" | "cts" => Self::TypeScript,
            "js" | "jsx" | "mjs" | "cjs" => Self::JavaScript,
            "py" | "pyi" | "pyw" => Self::Python,
            "go" => Self::Go,
            "json" | "jsonc" | "jsonl" | "ndjson" | "geojson" => Self::Json,
            "yaml" | "yml" => Self::Yaml,
            "toml" => Self::Toml,
            "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" => Self::Shell,
            "sql" => Self::Sql,
            "html" | "htm" | "xml" | "svg" | "plist" | "xhtml" | "vue" | "svelte" => Self::Html,
            "css" | "scss" | "sass" | "less" => Self::Css,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "java" | "kt" | "kts" | "swift"
            | "cs" | "m" | "mm" => Self::CLike,
            "md" | "mdx" | "markdown" | "mkd" => Self::Markdown,
            _ => {
                // Content-based fallback when extension is missing or generic
                let trimmed = content.trim_start();
                if trimmed.starts_with("#!") {
                    let first = trimmed.lines().next().unwrap_or("");
                    if first.contains("python") {
                        return Self::Python;
                    }
                    if first.contains("node") || first.contains("deno") || first.contains("bun") {
                        return Self::JavaScript;
                    }
                    if first.contains("sh") || first.contains("zsh") || first.contains("bash") {
                        return Self::Shell;
                    }
                }
                if (trimmed.starts_with('{') || trimmed.starts_with('['))
                    && serde_json::from_str::<serde_json::Value>(trimmed).is_ok()
                {
                    return Self::Json;
                }
                Self::Plain
            }
        }
    }

    pub fn from_fence_tag(tag: &str) -> Self {
        match tag.trim().to_ascii_lowercase().as_str() {
            "rs" | "rust" => Self::Rust,
            "ts" | "tsx" | "typescript" => Self::TypeScript,
            "js" | "jsx" | "javascript" | "mjs" | "cjs" => Self::JavaScript,
            "py" | "python" | "python3" => Self::Python,
            "go" | "golang" => Self::Go,
            "json" | "jsonc" | "json5" | "jsonl" => Self::Json,
            "yaml" | "yml" => Self::Yaml,
            "toml" => Self::Toml,
            "sh" | "bash" | "zsh" | "shell" | "console" | "fish" | "ps1" | "powershell" => {
                Self::Shell
            }
            "sql" | "postgres" | "mysql" | "sqlite" => Self::Sql,
            "html" | "xml" | "svg" | "jsx-html" | "vue" => Self::Html,
            "css" | "scss" | "sass" | "less" => Self::Css,
            "c" | "cpp" | "c++" | "cxx" | "java" | "kotlin" | "swift" | "cs" | "csharp" => {
                Self::CLike
            }
            "dockerfile" | "docker" => Self::Dockerfile,
            "md" | "markdown" => Self::Markdown,
            _ => Self::Plain,
        }
    }

    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::Rust => "RUST",
            Self::TypeScript => "TYPESCRIPT",
            Self::JavaScript => "JAVASCRIPT",
            Self::Python => "PYTHON",
            Self::Go => "GO",
            Self::Json => "JSON",
            Self::Yaml => "YAML",
            Self::Toml => "TOML",
            Self::Shell => "SHELL",
            Self::Sql => "SQL",
            Self::Html => "HTML / XML",
            Self::Css => "CSS",
            Self::CLike => "C / JAVA / SWIFT",
            Self::Dockerfile => "DOCKERFILE",
            Self::Markdown => "MARKDOWN",
            Self::Plain => "TEXT",
        }
    }

    pub const fn supports_markdown_preview(self) -> bool {
        matches!(self, Self::Markdown)
    }

    pub const fn supports_json_format(self) -> bool {
        matches!(self, Self::Json)
    }
}

#[derive(Clone, Copy)]
struct SyntaxPalette {
    plain: Rgba,
    keyword: Rgba,
    string: Rgba,
    comment: Rgba,
    number: Rgba,
    ty: Rgba,
    function: Rgba,
    property: Rgba,
    operator: Rgba,
    macro_attr: Rgba,
}

impl SyntaxPalette {
    fn for_theme(is_light: bool) -> Self {
        if is_light {
            Self {
                plain: rgba(0x1f2430ff),
                keyword: rgba(0x7c3aedff),
                string: rgba(0x15803dff),
                comment: rgba(0x6b7280ff),
                number: rgba(0xb45309ff),
                ty: rgba(0x0369a1ff),
                function: rgba(0x1d4ed8ff),
                property: rgba(0x0284c7ff),
                operator: rgba(0xbe185dff),
                macro_attr: rgba(0xc2410cff),
            }
        } else {
            Self {
                plain: rgba(0xe4e8f0ff),
                keyword: rgba(0xc084fcff),
                string: rgba(0x86efacff),
                comment: rgba(0x6b7280ff),
                number: rgba(0xfbbf24ff),
                ty: rgba(0x38bdf8ff),
                function: rgba(0x60a5faff),
                property: rgba(0x7dd3fcff),
                operator: rgba(0xf472b6ff),
                macro_attr: rgba(0xfb923cff),
            }
        }
    }
}

/// Pretty-formats valid JSON (or multi-line JSONL / NDJSON) with 2-space indentation.
/// Returns `None` if the input cannot be parsed cleanly as JSON.
pub fn format_json_pretty(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return serde_json::to_string_pretty(&val).ok();
    }
    // Support JSONL / NDJSON (each non-empty line is a valid JSON value)
    let lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() >= 2 && lines.len() <= 200 {
        let mut formatted_items = Vec::with_capacity(lines.len());
        for line in lines {
            let val: serde_json::Value = serde_json::from_str(line).ok()?;
            formatted_items.push(serde_json::to_string_pretty(&val).ok()?);
        }
        return Some(formatted_items.join("\n\n"));
    }
    None
}

fn push_span(out: &mut Vec<(String, Rgba)>, text: &str, color: Rgba) {
    if text.is_empty() {
        return;
    }
    if let Some((prev_text, prev_col)) = out.last_mut() {
        if *prev_col == color {
            prev_text.push_str(text);
            return;
        }
    }
    out.push((text.to_string(), color));
}

/// Tokenizes a single line of source code into merged `(text, color)` spans harmonized with light/dark skins.
pub fn highlight_code_line(line: &str, lang: CodeLanguage, is_light: bool) -> Vec<(String, Rgba)> {
    let pal = SyntaxPalette::for_theme(is_light);
    if line.is_empty() {
        return vec![(" ".to_string(), pal.plain)];
    }
    match lang {
        CodeLanguage::Plain => vec![(line.to_string(), pal.plain)],
        CodeLanguage::Json => highlight_json_line(line, pal),
        CodeLanguage::Yaml => highlight_yaml_line(line, pal),
        CodeLanguage::Toml => highlight_toml_line(line, pal),
        CodeLanguage::Html => highlight_html_line(line, pal),
        CodeLanguage::Markdown => highlight_markdown_source_line(line, pal),
        _ => highlight_general_code_line(line, lang, pal),
    }
}

fn highlight_json_line(line: &str, pal: SyntaxPalette) -> Vec<(String, Rgba)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = line[i..].chars().next().unwrap();
        if ch.is_whitespace() {
            let start = i;
            while i < bytes.len() && line[i..].chars().next().is_some_and(char::is_whitespace) {
                i += line[i..].chars().next().unwrap().len_utf8();
            }
            push_span(&mut out, &line[start..i], pal.plain);
            continue;
        }
        // JSONC comments
        if line[i..].starts_with("//") {
            push_span(&mut out, &line[i..], pal.comment);
            break;
        }
        if ch == '"' {
            let end = scan_quoted_string(line, i, '"');
            let after = line[end..].trim_start();
            let col = if after.starts_with(':') {
                pal.property
            } else {
                pal.string
            };
            push_span(&mut out, &line[i..end], col);
            i = end;
            continue;
        }
        if ch == '-' || ch.is_ascii_digit() {
            let end = scan_number(line, i);
            if end > i {
                push_span(&mut out, &line[i..end], pal.number);
                i = end;
                continue;
            }
        }
        if ch.is_ascii_alphabetic() {
            let end = scan_ident(line, i);
            let word = &line[i..end];
            let col = match word {
                "true" | "false" | "null" => pal.keyword,
                _ => pal.plain,
            };
            push_span(&mut out, word, col);
            i = end;
            continue;
        }
        let next = i + ch.len_utf8();
        let col = if matches!(ch, '{' | '}' | '[' | ']' | ':' | ',') {
            pal.comment
        } else {
            pal.plain
        };
        push_span(&mut out, &line[i..next], col);
        i = next;
    }
    out
}

fn highlight_yaml_line(line: &str, pal: SyntaxPalette) -> Vec<(String, Rgba)> {
    let mut out = Vec::new();
    let trimmed = line.trim_start();
    let lead_len = line.len() - trimmed.len();
    if lead_len > 0 {
        push_span(&mut out, &line[..lead_len], pal.plain);
    }
    if trimmed.starts_with('#') {
        push_span(&mut out, trimmed, pal.comment);
        return out;
    }
    if trimmed == "---" || trimmed == "..." {
        push_span(&mut out, trimmed, pal.keyword);
        return out;
    }
    let mut rest = trimmed;
    if let Some(after_dash) = rest.strip_prefix("- ") {
        push_span(&mut out, "- ", pal.operator);
        rest = after_dash;
    }
    if let Some(colon_idx) = find_unquoted_char(rest, ':') {
        let key_part = &rest[..colon_idx];
        let after_colon = &rest[colon_idx + 1..];
        if !key_part.is_empty() && !key_part.contains("://") {
            push_span(&mut out, key_part, pal.property);
            push_span(&mut out, ":", pal.comment);
            highlight_kv_value(after_colon, pal, &mut out);
            return out;
        }
    }
    highlight_kv_value(rest, pal, &mut out);
    out
}

fn highlight_toml_line(line: &str, pal: SyntaxPalette) -> Vec<(String, Rgba)> {
    let mut out = Vec::new();
    let trimmed = line.trim_start();
    let lead_len = line.len() - trimmed.len();
    if lead_len > 0 {
        push_span(&mut out, &line[..lead_len], pal.plain);
    }
    if trimmed.starts_with('#') {
        push_span(&mut out, trimmed, pal.comment);
        return out;
    }
    if trimmed.starts_with('[') {
        push_span(&mut out, trimmed, pal.ty);
        return out;
    }
    if let Some(eq_idx) = find_unquoted_char(trimmed, '=') {
        push_span(&mut out, &trimmed[..eq_idx], pal.property);
        push_span(&mut out, "=", pal.operator);
        highlight_kv_value(&trimmed[eq_idx + 1..], pal, &mut out);
        return out;
    }
    highlight_kv_value(trimmed, pal, &mut out);
    out
}

fn highlight_kv_value(val: &str, pal: SyntaxPalette, out: &mut Vec<(String, Rgba)>) {
    let mut i = 0usize;
    let bytes = val.as_bytes();
    while i < bytes.len() {
        let ch = val[i..].chars().next().unwrap();
        if ch == '#' && (i == 0 || val[..i].ends_with(' ')) {
            push_span(out, &val[i..], pal.comment);
            break;
        }
        if ch == '"' || ch == '\'' {
            let end = scan_quoted_string(val, i, ch);
            push_span(out, &val[i..end], pal.string);
            i = end;
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '-'
                && val[i + 1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit()))
        {
            let end = scan_number(val, i);
            push_span(out, &val[i..end], pal.number);
            i = end;
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let end = scan_ident(val, i);
            let word = &val[i..end];
            let col = match word {
                "true" | "false" | "null" | "yes" | "no" | "on" | "off" => pal.keyword,
                _ => pal.plain,
            };
            push_span(out, word, col);
            i = end;
            continue;
        }
        let next = i + ch.len_utf8();
        push_span(out, &val[i..next], pal.plain);
        i = next;
    }
}

fn highlight_html_line(line: &str, pal: SyntaxPalette) -> Vec<(String, Rgba)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if line[i..].starts_with("<!--") {
            if let Some(end_rel) = line[i..].find("-->") {
                let end = i + end_rel + 3;
                push_span(&mut out, &line[i..end], pal.comment);
                i = end;
            } else {
                push_span(&mut out, &line[i..], pal.comment);
                break;
            }
            continue;
        }
        let ch = line[i..].chars().next().unwrap();
        if ch == '<' {
            let start = i;
            i += 1;
            if i < bytes.len() && (bytes[i] == b'/' || bytes[i] == b'!' || bytes[i] == b'?') {
                i += 1;
            }
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':'))
            {
                i += 1;
            }
            push_span(&mut out, &line[start..i], pal.keyword);
            // Attributes until `>`
            while i < bytes.len() {
                let c2 = line[i..].chars().next().unwrap();
                if c2 == '>' {
                    push_span(&mut out, ">", pal.keyword);
                    i += 1;
                    break;
                }
                if c2 == '/' && line[i..].starts_with("/>") {
                    push_span(&mut out, "/>", pal.keyword);
                    i += 2;
                    break;
                }
                if c2 == '"' || c2 == '\'' {
                    let end = scan_quoted_string(line, i, c2);
                    push_span(&mut out, &line[i..end], pal.string);
                    i = end;
                    continue;
                }
                if c2.is_ascii_alphabetic() || c2 == '_' || c2 == '@' || c2 == ':' {
                    let s = i;
                    while i < bytes.len()
                        && (bytes[i].is_ascii_alphanumeric()
                            || matches!(bytes[i], b'-' | b'_' | b':' | b'@' | b'.'))
                    {
                        i += 1;
                    }
                    push_span(&mut out, &line[s..i], pal.property);
                    continue;
                }
                let next = i + c2.len_utf8();
                push_span(&mut out, &line[i..next], pal.plain);
                i = next;
            }
            continue;
        }
        let next = i + ch.len_utf8();
        push_span(&mut out, &line[i..next], pal.plain);
        i = next;
    }
    out
}

fn highlight_markdown_source_line(line: &str, pal: SyntaxPalette) -> Vec<(String, Rgba)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![(line.to_string(), pal.ty)];
    }
    if trimmed.starts_with("```") {
        return vec![(line.to_string(), pal.macro_attr)];
    }
    if trimmed.starts_with('>') {
        return vec![(line.to_string(), pal.comment)];
    }
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
        let lead = line.len() - trimmed.len();
        return vec![
            (line[..lead + 2].to_string(), pal.operator),
            (trimmed[2..].to_string(), pal.plain),
        ];
    }
    vec![(line.to_string(), pal.plain)]
}

fn highlight_general_code_line(
    line: &str,
    lang: CodeLanguage,
    pal: SyntaxPalette,
) -> Vec<(String, Rgba)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;

    // Rust attributes `#[...]` / `#![...]`
    let trimmed = line.trim_start();
    if lang == CodeLanguage::Rust && (trimmed.starts_with("#[") || trimmed.starts_with("#![")) {
        return vec![(line.to_string(), pal.macro_attr)];
    }

    while i < bytes.len() {
        let rest = &line[i..];

        // Comments
        let is_line_comment = match lang {
            CodeLanguage::Python | CodeLanguage::Shell | CodeLanguage::Dockerfile => {
                rest.starts_with('#')
            }
            CodeLanguage::Sql => rest.starts_with("--"),
            _ => rest.starts_with("//") || rest.starts_with("/*"),
        };
        if is_line_comment {
            if rest.starts_with("/*") {
                if let Some(end_rel) = rest.find("*/") {
                    let end = i + end_rel + 2;
                    push_span(&mut out, &line[i..end], pal.comment);
                    i = end;
                    continue;
                }
            }
            push_span(&mut out, rest, pal.comment);
            break;
        }

        let ch = rest.chars().next().unwrap();

        // Strings
        if ch == '"'
            || (ch == '\'' && lang != CodeLanguage::Rust)
            || (ch == '`'
                && matches!(
                    lang,
                    CodeLanguage::TypeScript
                        | CodeLanguage::JavaScript
                        | CodeLanguage::Go
                        | CodeLanguage::Shell
                ))
        {
            let end = scan_quoted_string(line, i, ch);
            push_span(&mut out, &line[i..end], pal.string);
            i = end;
            continue;
        }

        // Rust char literal `'a'` vs lifetime `'static`
        if ch == '\'' && lang == CodeLanguage::Rust {
            if let Some(end) = scan_rust_char_or_lifetime(line, i) {
                let col = if line[i..end].ends_with('\'') && end > i + 1 {
                    pal.string
                } else {
                    pal.macro_attr
                };
                push_span(&mut out, &line[i..end], col);
                i = end;
                continue;
            }
        }

        // Python / TS decorators `@foo` or shell `$VAR`
        if (ch == '@'
            && matches!(
                lang,
                CodeLanguage::Python | CodeLanguage::TypeScript | CodeLanguage::CLike
            ))
            || (ch == '$' && lang == CodeLanguage::Shell)
        {
            let end = scan_ident(line, i + 1);
            if end > i + 1 {
                push_span(&mut out, &line[i..end], pal.macro_attr);
                i = end;
                continue;
            }
        }

        // Numbers
        if ch.is_ascii_digit() {
            let end = scan_number(line, i);
            push_span(&mut out, &line[i..end], pal.number);
            i = end;
            continue;
        }

        // Identifiers, keywords, types, functions, macros
        if ch.is_ascii_alphabetic() || ch == '_' {
            let end = scan_ident(line, i);
            let word = &line[i..end];
            let next_ch = line[end..].chars().next();

            if lang == CodeLanguage::Rust && next_ch == Some('!') {
                push_span(&mut out, &line[i..end + 1], pal.macro_attr);
                i = end + 1;
                continue;
            }

            let col = if is_keyword(word, lang) {
                pal.keyword
            } else if is_builtin_type(word, lang)
                || (word.len() >= 2
                    && word.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    && word.chars().any(|c| c.is_ascii_lowercase()))
            {
                pal.ty
            } else if next_ch == Some('(') {
                pal.function
            } else if lang == CodeLanguage::Css && line[end..].trim_start().starts_with(':') {
                pal.property
            } else {
                pal.plain
            };
            push_span(&mut out, word, col);
            i = end;
            continue;
        }

        // Operators
        if matches!(
            ch,
            '=' | '+' | '-' | '*' | '/' | '%' | '&' | '|' | '!' | '<' | '>' | '^'
        ) {
            let next = i + ch.len_utf8();
            push_span(&mut out, &line[i..next], pal.operator);
            i = next;
            continue;
        }

        let next = i + ch.len_utf8();
        push_span(&mut out, &line[i..next], pal.plain);
        i = next;
    }
    out
}

fn find_unquoted_char(s: &str, needle: char) -> Option<usize> {
    let mut in_quote: Option<char> = None;
    for (idx, ch) in s.char_indices() {
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
        } else if ch == needle {
            return Some(idx);
        }
    }
    None
}

fn scan_quoted_string(line: &str, start: usize, quote: char) -> usize {
    let mut i = start + quote.len_utf8();
    let mut escaped = false;
    for (rel, ch) in line[i..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == quote {
            return i + rel + ch.len_utf8();
        }
    }
    i = line.len();
    i
}

fn scan_rust_char_or_lifetime(line: &str, start: usize) -> Option<usize> {
    let rest = &line[start + 1..];
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if first == '\\' {
        for (rel, ch) in chars {
            if ch == '\'' {
                return Some(start + 1 + rel + 1);
            }
        }
        return None;
    }
    if let Some((rel, second)) = chars.next() {
        if second == '\'' {
            return Some(start + 1 + rel + 1);
        }
    }
    if first.is_ascii_alphabetic() || first == '_' {
        let end = scan_ident(line, start + 1);
        return Some(end);
    }
    None
}

fn scan_number(line: &str, start: usize) -> usize {
    let mut i = start;
    let bytes = line.as_bytes();
    if i < bytes.len() && bytes[i] == b'-' {
        i += 1;
    }
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_')) {
        i += 1;
    }
    i
}

fn scan_ident(line: &str, start: usize) -> usize {
    let mut i = start;
    let bytes = line.as_bytes();
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    i
}

fn is_keyword(word: &str, lang: CodeLanguage) -> bool {
    match lang {
        CodeLanguage::Rust => matches!(
            word,
            "fn" | "let"
                | "mut"
                | "pub"
                | "struct"
                | "enum"
                | "impl"
                | "trait"
                | "for"
                | "in"
                | "while"
                | "loop"
                | "if"
                | "else"
                | "match"
                | "return"
                | "break"
                | "continue"
                | "use"
                | "mod"
                | "crate"
                | "super"
                | "self"
                | "Self"
                | "where"
                | "async"
                | "await"
                | "move"
                | "ref"
                | "const"
                | "static"
                | "type"
                | "unsafe"
                | "extern"
                | "as"
                | "dyn"
                | "true"
                | "false"
        ),
        CodeLanguage::TypeScript | CodeLanguage::JavaScript => matches!(
            word,
            "function"
                | "const"
                | "let"
                | "var"
                | "return"
                | "if"
                | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "break"
                | "continue"
                | "import"
                | "export"
                | "from"
                | "as"
                | "type"
                | "interface"
                | "enum"
                | "class"
                | "extends"
                | "implements"
                | "new"
                | "this"
                | "super"
                | "async"
                | "await"
                | "try"
                | "catch"
                | "finally"
                | "throw"
                | "typeof"
                | "keyof"
                | "readonly"
                | "public"
                | "private"
                | "protected"
                | "true"
                | "false"
                | "null"
                | "undefined"
        ),
        CodeLanguage::Python => matches!(
            word,
            "def"
                | "class"
                | "return"
                | "if"
                | "elif"
                | "else"
                | "for"
                | "in"
                | "while"
                | "break"
                | "continue"
                | "pass"
                | "import"
                | "from"
                | "as"
                | "with"
                | "try"
                | "except"
                | "finally"
                | "raise"
                | "yield"
                | "lambda"
                | "async"
                | "await"
                | "and"
                | "or"
                | "not"
                | "is"
                | "True"
                | "False"
                | "None"
                | "self"
        ),
        CodeLanguage::Go => matches!(
            word,
            "func"
                | "package"
                | "import"
                | "type"
                | "struct"
                | "interface"
                | "var"
                | "const"
                | "return"
                | "if"
                | "else"
                | "for"
                | "range"
                | "switch"
                | "case"
                | "default"
                | "select"
                | "go"
                | "defer"
                | "chan"
                | "map"
                | "break"
                | "continue"
                | "true"
                | "false"
                | "nil"
        ),
        CodeLanguage::Shell => matches!(
            word,
            "if" | "then"
                | "else"
                | "elif"
                | "fi"
                | "for"
                | "in"
                | "do"
                | "done"
                | "while"
                | "case"
                | "esac"
                | "function"
                | "local"
                | "export"
                | "return"
                | "exit"
                | "set"
                | "unset"
                | "true"
                | "false"
        ),
        CodeLanguage::Sql => matches!(
            word.to_ascii_uppercase().as_str(),
            "SELECT"
                | "FROM"
                | "WHERE"
                | "JOIN"
                | "LEFT"
                | "RIGHT"
                | "INNER"
                | "OUTER"
                | "ON"
                | "GROUP"
                | "BY"
                | "ORDER"
                | "LIMIT"
                | "OFFSET"
                | "INSERT"
                | "INTO"
                | "VALUES"
                | "UPDATE"
                | "SET"
                | "DELETE"
                | "CREATE"
                | "ALTER"
                | "DROP"
                | "TABLE"
                | "INDEX"
                | "AS"
                | "AND"
                | "OR"
                | "NOT"
                | "NULL"
                | "IS"
                | "IN"
                | "DISTINCT"
                | "HAVING"
                | "PRIMARY"
                | "KEY"
                | "UNIQUE"
                | "DEFAULT"
        ),
        CodeLanguage::Dockerfile => matches!(
            word.to_ascii_uppercase().as_str(),
            "FROM"
                | "RUN"
                | "CMD"
                | "LABEL"
                | "EXPOSE"
                | "ENV"
                | "ADD"
                | "COPY"
                | "ENTRYPOINT"
                | "VOLUME"
                | "USER"
                | "WORKDIR"
                | "ARG"
                | "HEALTHCHECK"
                | "AS"
        ),
        CodeLanguage::CLike => matches!(
            word,
            "if" | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "break"
                | "continue"
                | "return"
                | "class"
                | "struct"
                | "enum"
                | "interface"
                | "protocol"
                | "extension"
                | "func"
                | "public"
                | "private"
                | "protected"
                | "static"
                | "final"
                | "const"
                | "void"
                | "new"
                | "try"
                | "catch"
                | "throw"
                | "import"
                | "include"
                | "namespace"
                | "using"
                | "auto"
                | "var"
                | "let"
                | "guard"
                | "true"
                | "false"
                | "null"
                | "nullptr"
                | "nil"
        ),
        _ => false,
    }
}

fn is_builtin_type(word: &str, lang: CodeLanguage) -> bool {
    match lang {
        CodeLanguage::Rust => matches!(
            word,
            "bool"
                | "char"
                | "str"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "f32"
                | "f64"
                | "Option"
                | "Result"
                | "Vec"
                | "String"
                | "Arc"
                | "Box"
                | "Some"
                | "None"
                | "Ok"
                | "Err"
        ),
        CodeLanguage::TypeScript => matches!(
            word,
            "string"
                | "number"
                | "boolean"
                | "void"
                | "any"
                | "unknown"
                | "never"
                | "object"
                | "Promise"
                | "Record"
                | "Array"
                | "Map"
                | "Set"
        ),
        CodeLanguage::Go => matches!(
            word,
            "string"
                | "int"
                | "int64"
                | "int32"
                | "uint"
                | "uint64"
                | "byte"
                | "rune"
                | "bool"
                | "float64"
                | "float32"
                | "error"
                | "any"
        ),
        CodeLanguage::CLike => matches!(
            word,
            "int"
                | "long"
                | "short"
                | "char"
                | "bool"
                | "boolean"
                | "float"
                | "double"
                | "size_t"
                | "uint32_t"
                | "uint64_t"
                | "String"
                | "Int"
                | "Bool"
        ),
        _ => false,
    }
}

// ============================================================================
// Lightweight Rich Markdown Parser (Headings, Lists, Blockquotes, Code Fences,
// Tables, Bold/Italic/InlineCode, Clickable Links)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdInline {
    Plain(String),
    Bold(String),
    Italic(String),
    Code(String),
    Link { label: String, url: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdBlock {
    Heading {
        level: u8,
        spans: Vec<MdInline>,
    },
    Paragraph(Vec<MdInline>),
    CodeBlock {
        lang: CodeLanguage,
        lang_label: String,
        lines: Vec<String>,
    },
    ListItem {
        indent: usize,
        marker: String,
        spans: Vec<MdInline>,
    },
    Blockquote(Vec<MdInline>),
    HorizontalRule,
    Table {
        headers: Vec<Vec<MdInline>>,
        rows: Vec<Vec<Vec<MdInline>>>,
    },
}

/// Parses Markdown text into structured blocks for crisp native GPUI rendering.
pub fn parse_markdown_blocks(raw: &str) -> Vec<MdBlock> {
    let lines: Vec<&str> = raw.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0usize;

    while i < lines.len() && blocks.len() < 400 {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block ```lang
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fence = if trimmed.starts_with("```") {
                "```"
            } else {
                "~~~"
            };
            let tag = trimmed.trim_start_matches(fence).trim();
            let lang = CodeLanguage::from_fence_tag(tag);
            let lang_label = if tag.is_empty() {
                "CODE".to_string()
            } else {
                tag.to_ascii_uppercase()
            };
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                if lines[i].trim().starts_with(fence) {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i].to_string());
                i += 1;
            }
            blocks.push(MdBlock::CodeBlock {
                lang,
                lang_label,
                lines: code_lines,
            });
            continue;
        }

        // Horizontal rule
        if is_horizontal_rule(trimmed) {
            blocks.push(MdBlock::HorizontalRule);
            i += 1;
            continue;
        }

        // ATX Heading `#` .. `######`
        if let Some((level, rest)) = parse_heading_line(trimmed) {
            blocks.push(MdBlock::Heading {
                level,
                spans: parse_md_inline(rest),
            });
            i += 1;
            continue;
        }

        // GFM Table (header row + separator row `|---|---|`)
        if trimmed.contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1].trim()) {
            let headers = split_table_cells(trimmed)
                .into_iter()
                .map(|c| parse_md_inline(&c))
                .collect();
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() {
                let row_t = lines[i].trim();
                if row_t.is_empty() || !row_t.contains('|') {
                    break;
                }
                rows.push(
                    split_table_cells(row_t)
                        .into_iter()
                        .map(|c| parse_md_inline(&c))
                        .collect(),
                );
                i += 1;
            }
            blocks.push(MdBlock::Table { headers, rows });
            continue;
        }

        // Blockquote `> ...`
        if trimmed.starts_with('>') {
            let mut quote_lines = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('>') {
                let q = lines[i].trim().trim_start_matches('>').trim_start();
                if !q.is_empty() {
                    quote_lines.push(q);
                }
                i += 1;
            }
            let joined = quote_lines.join(" ");
            blocks.push(MdBlock::Blockquote(parse_md_inline(&joined)));
            continue;
        }

        // Bullet or numbered list item
        if let Some((indent, marker, content)) = parse_list_item(line) {
            blocks.push(MdBlock::ListItem {
                indent,
                marker,
                spans: parse_md_inline(content),
            });
            i += 1;
            continue;
        }

        // Paragraph: join consecutive plain text lines until blank or next block starter
        let mut para = vec![trimmed];
        i += 1;
        while i < lines.len() {
            let next_raw = lines[i];
            let next = next_raw.trim();
            if next.is_empty()
                || next.starts_with("```")
                || next.starts_with("~~~")
                || next.starts_with('#')
                || next.starts_with('>')
                || is_horizontal_rule(next)
                || parse_list_item(next_raw).is_some()
                || (next.contains('|')
                    && i + 1 < lines.len()
                    && is_table_separator(lines[i + 1].trim()))
            {
                break;
            }
            para.push(next);
            i += 1;
        }
        let joined = para.join(" ");
        blocks.push(MdBlock::Paragraph(parse_md_inline(&joined)));
    }

    blocks
}

fn is_horizontal_rule(s: &str) -> bool {
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-')
            || compact.chars().all(|c| c == '*')
            || compact.chars().all(|c| c == '_'))
}

fn parse_heading_line(s: &str) -> Option<(u8, &str)> {
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &s[hashes..];
        if rest.starts_with(' ') || rest.starts_with('\t') {
            return Some((hashes.min(4) as u8, rest.trim()));
        }
    }
    None
}

fn is_table_separator(s: &str) -> bool {
    if !s.contains('-') {
        return false;
    }
    s.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn split_table_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim().trim_start_matches('|').trim_end_matches('|');
    trimmed
        .split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

fn parse_list_item(line: &str) -> Option<(usize, String, &str)> {
    let indent_spaces = line.chars().take_while(|&c| c == ' ' || c == '\t').count();
    let indent = (indent_spaces / 2).min(3);
    let trimmed = line.trim_start();

    for prefix in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            if let Some(task_rest) = rest
                .strip_prefix("[x] ")
                .or_else(|| rest.strip_prefix("[X] "))
            {
                return Some((indent, "☑".to_string(), task_rest.trim()));
            }
            if let Some(task_rest) = rest.strip_prefix("[ ] ") {
                return Some((indent, "☐".to_string(), task_rest.trim()));
            }
            return Some((indent, "•".to_string(), rest.trim()));
        }
    }

    // Numbered list `1. item` or `12) item`
    let digit_len = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=4).contains(&digit_len) {
        let after_num = &trimmed[digit_len..];
        if let Some(rest) = after_num
            .strip_prefix(". ")
            .or_else(|| after_num.strip_prefix(") "))
        {
            let marker = format!("{}.", &trimmed[..digit_len]);
            return Some((indent, marker, rest.trim()));
        }
    }
    None
}

/// Parses inline Markdown spans (`**bold**`, `*italic*`, `` `code` ``, `[label](url)`, bare `https://...`).
pub fn parse_md_inline(input: &str) -> Vec<MdInline> {
    let mut out = Vec::new();
    let mut plain_buf = String::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;

    let flush_plain = |buf: &mut String, out: &mut Vec<MdInline>| {
        if !buf.is_empty() {
            out.push(MdInline::Plain(std::mem::take(buf)));
        }
    };

    while i < bytes.len() {
        let rest = &input[i..];

        // Inline code `` `...` ``
        if let Some(after_tick) = rest.strip_prefix('`') {
            if let Some(end_rel) = after_tick.find('`') {
                flush_plain(&mut plain_buf, &mut out);
                out.push(MdInline::Code(after_tick[..end_rel].to_string()));
                i += 1 + end_rel + 1;
                continue;
            }
        }

        // Bold `**...**`
        if let Some(after_bold) = rest.strip_prefix("**") {
            if let Some(end_rel) = after_bold.find("**") {
                if end_rel > 0 {
                    flush_plain(&mut plain_buf, &mut out);
                    out.push(MdInline::Bold(after_bold[..end_rel].to_string()));
                    i += 2 + end_rel + 2;
                    continue;
                }
            }
        }

        // Markdown link `[label](url)` (skip leading `!` for images and display label cleanly)
        if let Some(after_open) = rest.strip_prefix('[') {
            if let Some(close_bracket) = after_open.find(']') {
                let after_bracket = &after_open[close_bracket + 1..];
                if let Some(after_paren) = after_bracket.strip_prefix('(') {
                    if let Some(close_paren) = after_paren.find(')') {
                        let label = after_open[..close_bracket].to_string();
                        let url = clean_url_edges(&after_paren[..close_paren]);
                        if !label.is_empty() && !url.is_empty() {
                            flush_plain(&mut plain_buf, &mut out);
                            out.push(MdInline::Link { label, url });
                            i += 1 + close_bracket + 1 + 1 + close_paren + 1;
                            continue;
                        }
                    }
                }
            }
        }

        // Bare HTTP/HTTPS autolink
        if rest.starts_with("https://") || rest.starts_with("http://") {
            let mut end = 0usize;
            for (rel, ch) in rest.char_indices() {
                if !crate::artifacts::is_url_body_char(ch) {
                    break;
                }
                end = rel + ch.len_utf8();
            }
            let cleaned = clean_url_edges(&rest[..end]);
            if is_safe_http_url(&cleaned) && cleaned.len() > 10 {
                flush_plain(&mut plain_buf, &mut out);
                let consumed = cleaned.len();
                out.push(MdInline::Link {
                    label: cleaned.clone(),
                    url: cleaned,
                });
                i += consumed;
                continue;
            }
        }

        // Single-asterisk italic `*...*` (only when closing `*` exists and not followed by space)
        if rest.starts_with('*') && !rest.starts_with("**") && !rest[1..].starts_with(' ') {
            if let Some(end_rel) = rest[1..].find('*') {
                if end_rel > 0 && !rest[1..1 + end_rel].ends_with(' ') {
                    flush_plain(&mut plain_buf, &mut out);
                    out.push(MdInline::Italic(rest[1..1 + end_rel].to_string()));
                    i += 1 + end_rel + 1;
                    continue;
                }
            }
        }

        let ch = rest.chars().next().unwrap();
        plain_buf.push(ch);
        i += ch.len_utf8();
    }

    flush_plain(&mut plain_buf, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_languages_from_extensions_filenames_and_content() {
        assert_eq!(CodeLanguage::detect("main.rs", ""), CodeLanguage::Rust);
        assert_eq!(
            CodeLanguage::detect("App.tsx", ""),
            CodeLanguage::TypeScript
        );
        assert_eq!(
            CodeLanguage::detect("README.md", ""),
            CodeLanguage::Markdown
        );
        assert_eq!(CodeLanguage::detect("config.json", ""), CodeLanguage::Json);
        assert_eq!(
            CodeLanguage::detect("Dockerfile.prod", ""),
            CodeLanguage::Dockerfile
        );
        assert_eq!(
            CodeLanguage::detect("payload", "{\"a\":1}"),
            CodeLanguage::Json
        );
    }

    #[test]
    fn formats_json_and_jsonl_cleanly() {
        let pretty = format_json_pretty("{\"b\":2,\"a\":[true,null]}").expect("formats json");
        assert!(pretty.contains("\n  \"a\": ["));
        assert!(pretty.contains("true"));

        let ndjson = format_json_pretty("{\"id\":1}\n{\"id\":2}").expect("formats ndjson");
        assert!(ndjson.contains("\"id\": 1"));
        assert!(ndjson.contains("\"id\": 2"));
        assert!(format_json_pretty("not valid json").is_none());
    }

    #[test]
    fn highlights_rust_and_json_lines_with_multiple_token_colors() {
        let rs = highlight_code_line(
            "pub fn hello(x: usize) -> bool { true } // hi",
            CodeLanguage::Rust,
            false,
        );
        assert!(
            rs.len() >= 5,
            "expected multiple syntax token spans, got {}",
            rs.len()
        );

        let js = highlight_code_line("  \"host\": \"example.com\",", CodeLanguage::Json, true);
        assert!(js.len() >= 3);
    }

    #[test]
    fn parses_markdown_headings_lists_code_tables_and_links() {
        let md = "# Title\n\nSee [Breso](https://github.com/fulcrel/breso) and `cargo test`.\n\n- [x] Done\n- **Bold** item\n\n```rust\nfn main() {}\n```\n\n| Key | Val |\n|---|---|\n| A | 1 |\n";
        let blocks = parse_markdown_blocks(md);
        assert!(matches!(blocks[0], MdBlock::Heading { level: 1, .. }));
        assert!(matches!(blocks[1], MdBlock::Paragraph(_)));
        if let MdBlock::Paragraph(ref spans) = blocks[1] {
            assert!(spans
                .iter()
                .any(|s| matches!(s, MdInline::Link { url, .. } if url == "https://github.com/fulcrel/breso")));
            assert!(spans
                .iter()
                .any(|s| matches!(s, MdInline::Code(c) if c == "cargo test")));
        }
        assert!(blocks.iter().any(|b| matches!(
            b,
            MdBlock::CodeBlock {
                lang: CodeLanguage::Rust,
                ..
            }
        )));
        assert!(blocks
            .iter()
            .any(|b| matches!(b, MdBlock::Table { headers, rows } if headers.len() == 2 && rows.len() == 1)));
    }
}
