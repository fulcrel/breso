//! Guards auto-generated session titles against credential leakage.
//!
//! Titles are derived from terminal OSC titles or the user's first submitted prompt line.
//! A CLI auth prompt for an API key/password must never turn the entered value into a title
//! (which would be rendered in the fleet UI and persisted in `tasks.json`).

const SECRET_TERMS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "api key",
    "api-key",
    "apikey",
    "api_key",
    "secret key",
    "client secret",
    "access token",
    "auth token",
    "refresh token",
    "private key",
    "credential",
    "token",
    "verification code",
    "device code",
    "authorization code",
    "auth code",
    "one-time code",
    "confirmation code",
    "security code",
    "login code",
    "enter code",
    "enter the code",
    "paste code",
    "paste the code",
    "密码",
    "密钥",
    "令牌",
];

const ASSIGNMENT_KEYWORDS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "api_key",
    "api-key",
    "apikey",
    "secret_key",
    "client_secret",
    "access_token",
    "auth_token",
    "refresh_token",
    "private_key",
    "credential",
    "token",
    "secret",
    "authorization",
];

/// Returns true when `raw` looks like a credential value, credential assignment, or header.
pub fn contains_secret_value(raw: &str) -> bool {
    let tokens = split_tokens(raw);
    for (idx, token) in tokens.iter().enumerate() {
        let has_prefix_anywhere = token_has_secret_prefix(token)
            || token
                .split(['/', '\\'])
                .any(|seg| !seg.is_empty() && token_has_secret_prefix(seg));
        if has_prefix_anywhere || looks_like_opaque_secret(token) {
            return true;
        }
        let lower = token.to_ascii_lowercase();
        if matches!(lower.as_str(), "bearer" | "basic") {
            if let Some(next) = tokens.get(idx + 1) {
                if looks_like_token_value(next) || token_has_secret_prefix(next) {
                    return true;
                }
            }
        }
    }
    contains_sensitive_assignment(raw)
}

fn split_tokens(raw: &str) -> Vec<String> {
    raw.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '=' | ':'
                    | '"'
                    | '\''
                    | ','
                    | ';'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '<'
                    | '>'
                    | '`'
                    | '?'
                    | '&'
                    | '|'
            )
    })
    .map(|t| {
        t.trim_matches(|c: char| {
            !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '.' | '+' | '/' | '~')
        })
        .to_string()
    })
    .filter(|t| !t.is_empty())
    .collect()
}

fn token_has_secret_prefix(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    let len = token.len();
    // Common API key / token prefixes.
    if (lower.starts_with("sk-") || lower.starts_with("sk_") || lower.starts_with("sk."))
        && len >= 12
    {
        return true;
    }
    if (lower.starts_with("rk_live_")
        || lower.starts_with("rk_test_")
        || lower.starts_with("sk_live_")
        || lower.starts_with("sk_test_")
        || lower.starts_with("pk_live_")
        || lower.starts_with("pk_test_"))
        && len >= 16
    {
        return true;
    }
    if (lower.starts_with("ghp_")
        || lower.starts_with("gho_")
        || lower.starts_with("ghu_")
        || lower.starts_with("ghs_")
        || lower.starts_with("ghr_")
        || lower.starts_with("github_pat_")
        || lower.starts_with("glpat-"))
        && len >= 16
    {
        return true;
    }
    if (lower.starts_with("xoxb-")
        || lower.starts_with("xoxa-")
        || lower.starts_with("xoxp-")
        || lower.starts_with("xoxr-")
        || lower.starts_with("xoxs-"))
        && len >= 16
    {
        return true;
    }
    if (lower.starts_with("hf_") || lower.starts_with("sg.")) && len >= 16 {
        return true;
    }
    if lower.starts_with("aiza") && len >= 20 {
        return true;
    }
    if (lower.starts_with("akia") || lower.starts_with("asia")) && len >= 16 {
        return true;
    }
    if lower.starts_with("eyj") && len >= 24 && token.matches('.').count() >= 2 {
        return true;
    }
    false
}

fn looks_like_opaque_secret(token: &str) -> bool {
    let len = token.chars().count();
    if len < 20 {
        return false;
    }
    if token.starts_with("http://")
        || token.starts_with("https://")
        || token.matches('-').count() >= 2
    {
        return false;
    }
    // Lowercase slash-separated paths (e.g. `repo-name/build20261223`) are rarely opaque secrets;
    // real base64/slash tokens carry mixed case or `+`/`=`.
    if token.contains('/')
        && !token.chars().any(|c| c.is_ascii_uppercase())
        && !token.contains('+')
        && !token.contains('=')
    {
        return false;
    }
    let letters = token.chars().filter(|c| c.is_ascii_alphabetic()).count();
    let digits = token.chars().filter(|c| c.is_ascii_digit()).count();
    letters >= 4 && digits >= 4
}

fn looks_like_token_value(token: &str) -> bool {
    if token_has_secret_prefix(token) || looks_like_opaque_secret(token) {
        return true;
    }
    let len = token.chars().count();
    if len < 16 {
        return false;
    }
    let has_digit = token.chars().any(|c| c.is_ascii_digit());
    let has_symbol = token
        .chars()
        .any(|c| matches!(c, '_' | '-' | '.' | '+' | '/' | '=' | '~'));
    has_digit || has_symbol
}

fn contains_sensitive_assignment(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    for keyword in ASSIGNMENT_KEYWORDS {
        let mut start = 0;
        while let Some(found) = lower[start..].find(keyword) {
            let pos = start + found;
            let end = pos + keyword.len();
            let prev_ok = lower[..pos]
                .chars()
                .next_back()
                .map(|c| !c.is_ascii_alphanumeric())
                .unwrap_or(true);
            let next_ok = lower[end..]
                .chars()
                .next()
                .map(|c| !c.is_ascii_alphanumeric())
                .unwrap_or(true);
            if prev_ok && next_ok {
                let after = &lower[end..];
                let after_trimmed = after.trim_start_matches(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | '`')
                });
                if let Some(value) = after_trimmed
                    .strip_prefix('=')
                    .or_else(|| after_trimmed.strip_prefix(':'))
                {
                    let value = value.trim_start_matches(|c: char| {
                        c.is_whitespace() || matches!(c, '"' | '\'' | '`')
                    });
                    if !value.is_empty() {
                        let first = value.split_whitespace().next().unwrap_or("");
                        let first = first.trim_matches(|c: char| {
                            !c.is_ascii_alphanumeric()
                                && !matches!(c, '_' | '-' | '.' | '+' | '/' | '~')
                        });
                        if first.chars().count() >= 4
                            && (after_trimmed.starts_with('=')
                                || *keyword == "authorization"
                                || looks_like_opaque_secret(first)
                                || token_has_secret_prefix(first)
                                || (first.chars().count() >= 8
                                    && (first.chars().any(|c| c.is_ascii_digit())
                                        || first.chars().any(|c| !c.is_ascii_alphanumeric()))))
                        {
                            return true;
                        }
                    }
                } else if lower[..pos].trim_end().ends_with("--") {
                    // CLI flag with a space-separated value: `--api-key VALUE`, `--password VALUE`.
                    let rest = after.trim();
                    if !rest.is_empty() {
                        return true;
                    }
                }
            }
            start = pos + keyword.len();
        }
    }
    false
}

fn line_trimmed(line: &str) -> &str {
    line.trim().trim_matches(|c: char| {
        matches!(
            c,
            '│' | '|'
                | '╭'
                | '╮'
                | '╰'
                | '╯'
                | '─'
                | '━'
                | '┃'
                | '>'
                | '❯'
                | '▸'
                | '›'
                | '·'
                | '•'
                | '◆'
                | '◇'
                | '*'
                | ' '
        )
    })
}

fn line_is_sensitive_prompt(raw: &str) -> bool {
    let line = line_trimmed(raw);
    if line.is_empty() {
        return false;
    }
    let lower = line.to_lowercase();
    if !SECRET_TERMS.iter().any(|term| lower.contains(term)) {
        return false;
    }
    if contains_secret_value(line) {
        return true;
    }
    let imperative_phrases = [
        "enter ",
        "enter your",
        "please enter",
        "type ",
        "type your",
        "paste ",
        "paste your",
        "provide ",
        "provide your",
        "input ",
        "input your",
        "confirm ",
        "re-enter",
        "reenter",
        "set ",
        "请输入",
        "输入",
        "粘贴",
        "提供",
    ];
    if imperative_phrases
        .iter()
        .any(|p| lower.starts_with(p) || lower.contains(&format!(" {p}")))
    {
        return true;
    }
    let compact_end = lower.trim_end_matches(['>', '_', ' ']);
    let char_count = line.chars().count();
    if (compact_end.ends_with(':') || compact_end.ends_with('：')) && char_count <= 100 {
        return true;
    }
    if char_count <= 60
        && SECRET_TERMS.iter().any(|term| {
            lower == *term
                || lower.starts_with(&format!("{term} "))
                || lower.starts_with(&format!("{term}:"))
                || lower.starts_with(&format!("{term}："))
                || lower.starts_with(&format!("{term}("))
                || lower.starts_with(&format!("{term}（"))
        })
    {
        return true;
    }
    (lower.contains("hidden") || lower.contains("masked"))
        && SECRET_TERMS.iter().any(|term| lower.contains(term))
}

/// Detects terminal/auth output asking for a password, API key, token, or similar secret.
/// Ordinary prose such as "Why does password reset fail?" is intentionally not flagged.
pub fn looks_like_sensitive_prompt(text: &str) -> bool {
    text.lines().rev().take(16).any(line_is_sensitive_prompt)
}

fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c as u32,
            0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xF900..=0xFAFF
                | 0x3040..=0x30FF
                | 0xAC00..=0xD7AF
        )
    })
}

/// Input-derived titles must look like a natural prompt (multi-word or CJK), not a single
/// credential/password token.
pub fn looks_like_natural_prompt(raw: &str) -> bool {
    let trimmed = raw.trim();
    if has_cjk(trimmed) {
        return true;
    }
    trimmed
        .split_whitespace()
        .filter(|w| w.chars().any(|c| c.is_alphabetic()))
        .count()
        >= 2
}

/// True when text must never be used/persisted as an automatic session title.
pub fn is_sensitive_auto_title(text: &str) -> bool {
    contains_secret_value(text) || looks_like_sensitive_prompt(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_secret_values_and_assignments() {
        assert!(contains_secret_value("sk-ant-api03-AbCdEf1234567890abcdef"));
        assert!(contains_secret_value(
            "ghp_1234567890abcdefABCDEF1234567890"
        ));
        assert!(contains_secret_value("glpat-abcdef1234567890abcd"));
        assert!(contains_secret_value("xoxb-1234567890-abcdefghij"));
        assert!(contains_secret_value(
            "AIzaSyA1234567890abcdefghijklmnopqrstuv"
        ));
        assert!(contains_secret_value("AKIAIOSFODNN7EXAMPLE"));
        assert!(contains_secret_value(
            "ANTHROPIC_API_KEY=sk-test-1234567890"
        ));
        assert!(contains_secret_value("password=hunter2"));
        assert!(contains_secret_value("cline --api-key sk-123456789012"));
        // Slash-containing opaque secrets remain intact, while normal dashed paths aren't flagged,
        // and prefixed secrets embedded inside POSIX or Windows paths are still caught.
        assert!(contains_secret_value("Ab12Cd34/Ef56Gh78/Ij90Kl12"));
        assert!(!contains_secret_value(
            "repo-with-dashes/build20261223artifact"
        ));
        assert!(!contains_secret_value("repo-name/build20261223"));
        assert!(contains_secret_value(
            r"C:\repo\sk-ant-api03-AbCdEf1234567890"
        ));
        assert!(contains_secret_value(
            "Authorization: Bearer abcdef1234567890xyz"
        ));
        assert!(contains_secret_value(
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signature123"
        ));
        assert!(contains_secret_value("token is AbCdEfGh1234567890IjKlMnOp"));
    }

    #[test]
    fn allows_ordinary_prompt_text_mentioning_sensitive_words() {
        assert!(!contains_secret_value("Fix password reset flow"));
        assert!(!contains_secret_value("Why does password reset fail?"));
        assert!(!contains_secret_value("帮我重构一下 API key 校验逻辑"));
        assert!(!contains_secret_value(
            "Add Bearer token authentication support"
        ));
        assert!(!contains_secret_value(
            "Switch to claude-sonnet-4-5-20250929 model"
        ));
    }

    #[test]
    fn detects_secret_input_prompts_without_flagging_normal_prose() {
        assert!(looks_like_sensitive_prompt("Password:"));
        assert!(looks_like_sensitive_prompt("Enter your API key:"));
        assert!(looks_like_sensitive_prompt(
            "Paste your OpenAI API key here"
        ));
        assert!(looks_like_sensitive_prompt("API Key"));
        assert!(looks_like_sensitive_prompt("Confirm password:"));
        assert!(looks_like_sensitive_prompt(
            "Enter passphrase for key '/Users/alice/.ssh/id_ed25519':"
        ));
        assert!(looks_like_sensitive_prompt("请输入 API Key："));
        assert!(looks_like_sensitive_prompt("API key (hidden):"));
        // Prompt labels verified from installed CLI auth flows (Cline form, Copilot/Amp OAuth).
        assert!(looks_like_sensitive_prompt("API Key\nEnter API key..."));
        assert!(looks_like_sensitive_prompt("Enter code: ABCD-1234"));
        assert!(looks_like_sensitive_prompt(
            "Paste the full URL from the browser address bar, not only the authorization code."
        ));
        assert!(looks_like_sensitive_prompt("Enter your GitHub token:"));

        assert!(!looks_like_sensitive_prompt(
            "Why does password reset fail?"
        ));
        assert!(!looks_like_sensitive_prompt("Fix password reset flow"));
        assert!(!looks_like_sensitive_prompt("帮我修复密码重置逻辑"));
        assert!(!looks_like_sensitive_prompt("How can I help today?\n> "));
        assert!(!looks_like_sensitive_prompt(
            "Fix API key rotation in settings"
        ));
        assert!(!looks_like_sensitive_prompt(
            "Fix the device code login flow"
        ));
        assert!(!looks_like_sensitive_prompt(
            "Why is the authorization code rejected?"
        ));
    }

    #[test]
    fn natural_prompt_gate_rejects_single_tokens_but_allows_sentences_and_cjk() {
        assert!(looks_like_natural_prompt(
            "Fix OAuth refresh race condition"
        ));
        assert!(looks_like_natural_prompt("帮我重构代理超时逻辑"));
        assert!(!looks_like_natural_prompt("hunter2"));
        assert!(!looks_like_natural_prompt("mypassword"));
        assert!(!looks_like_natural_prompt("sk-12345678901234567890"));
    }
}
