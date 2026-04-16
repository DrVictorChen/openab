//! `!sh <command>` host-shell bypass.
//!
//! When `DiscordConfig::allow_host_shell` is `true`, messages starting with
//! `!sh ` (or one of a small set of Chinese natural-language prefixes like
//! `請執行`) short-circuit ACP and run the command locally on the host.
//!
//! This is intentionally opt-in and gated behind both the config flag and
//! the regular `allowed_users` allowlist — effectively an authenticated
//! shell for the operator. Useful when the underlying agent's sandboxing
//! or toolchain (e.g. a containerised Cursor CLI) can't reach host-level
//! resources like `launchctl` / `log show` / `dscacheutil`.
//!
//! Natural-language matching is conservative: we only route when the
//! command after the prefix starts with a known safe-ish utility name or
//! an absolute path, so casual chat like "執行一下功能測試" is not
//! interpreted as a shell request.

use std::time::Duration;
use tokio::process::Command;
use tokio::time::timeout;

/// Parse `!sh …` with flexible whitespace after the prefix (case-insensitive).
pub fn parse_sh_bypass_command(text: &str) -> Option<&str> {
    let t = trim_leading_invisibles(text);
    let lower = t.to_ascii_lowercase();
    const PREFIX: &str = "!sh";
    if !lower.starts_with(PREFIX) {
        return None;
    }
    let cmd = t.get(PREFIX.len()..)?.trim_start();
    if cmd.is_empty() {
        None
    } else {
        Some(cmd)
    }
}

/// Natural-language requests like `請執行 launchctl list | head` (first line only).
pub fn parse_implicit_shell_command(text: &str) -> Option<&str> {
    let line = trim_leading_invisibles(text.lines().next()?);
    if line.is_empty() {
        return None;
    }

    const ZH_PREFIXES: &[&str] = &[
        "請幫我執行",
        "幫我執行",
        "替我執行",
        "請執行",
        "幫我跑一下",
        "幫我跑",
        "請跑",
        "跑一下",
        "執行",
    ];

    let mut stripped: Option<&str> = None;
    for &p in ZH_PREFIXES {
        if let Some(s) = line.strip_prefix(p) {
            stripped = Some(s.trim_start());
            break;
        }
    }

    let rest = if let Some(s) = stripped {
        s
    } else {
        strip_prefix_ci(line, "execute ")
            .or_else(|| strip_prefix_ci(line, "exec "))
            .or_else(|| strip_prefix_ci(line, "run "))?
    };

    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }

    let first = first_shell_token(rest)?;
    if looks_like_shell_command(first) {
        Some(rest)
    } else {
        None
    }
}

/// Try `!sh` first (explicit), then the natural-language variants. Returns
/// `(command, how_it_matched)` or `None`.
pub fn resolve<'a>(raw: &'a str, cleaned: &'a str) -> Option<(&'a str, &'static str)> {
    if let Some(cmd) = parse_sh_bypass_command(raw).or_else(|| parse_sh_bypass_command(cleaned)) {
        return Some((cmd, "!sh"));
    }
    if let Some(cmd) =
        parse_implicit_shell_command(raw).or_else(|| parse_implicit_shell_command(cleaned))
    {
        return Some((cmd, "implicit"));
    }
    None
}

/// Run `cmd` through `/bin/bash -lc` (so pipes/redirects work) with a
/// 15-second timeout. Returns a pre-formatted Markdown body ready to be
/// sent straight to chat, plus the exit status.
pub async fn execute(cmd: &str, via: &str, working_dir: Option<&str>) -> String {
    let mut c = Command::new("/bin/bash");
    c.arg("-lc").arg(cmd);
    if let Some(wd) = working_dir {
        c.current_dir(wd);
    }

    let out = match timeout(Duration::from_secs(15), c.output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return format!("⚠️ host shell 執行失敗（{via}）：{e}"),
        Err(_) => return format!("⚠️ host shell 執行逾時（15s）（{via}）"),
    };

    let mut text = String::new();
    if !out.stdout.is_empty() {
        text.push_str(&String::from_utf8_lossy(&out.stdout));
    }
    if !out.stderr.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&String::from_utf8_lossy(&out.stderr));
    }
    if text.trim().is_empty() {
        text = "(no output)".to_string();
    }

    let exit = out
        .status
        .code()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "null".into());
    let mut body = format!("✅ host shell（{via}）exit_code={exit}\n\n```\n{}\n```", text.trim_end());
    if body.chars().count() > 1900 {
        // Truncate at char boundary, not byte boundary — bodies can contain UTF-8.
        let truncated: String = body.chars().take(1900).collect();
        body = format!("{truncated}\n…(truncated)\n```");
    }
    // Defense-in-depth: scrub sensitive credential / identity-file content
    // from shell output before it leaves the bot. `cat /etc/passwd` and
    // friends are exactly the kind of thing that can land here.
    crate::redact::redact_sensitive(&body)
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let n = prefix.len();
    let head = s.get(..n)?;
    if head.eq_ignore_ascii_case(prefix) {
        Some(s.get(n..)?.trim_start())
    } else {
        None
    }
}

/// First token that is not a leading `VAR=value` assignment.
fn first_shell_token(line: &str) -> Option<&str> {
    for tok in line.split_whitespace() {
        if assignment_prefix_token(tok) {
            continue;
        }
        return Some(tok);
    }
    None
}

fn assignment_prefix_token(tok: &str) -> bool {
    let (key, has_eq_val) = match tok.split_once('=') {
        Some((k, _)) => (k, true),
        None => (tok, false),
    };
    if !has_eq_val {
        return false;
    }
    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn looks_like_shell_command(cmd: &str) -> bool {
    if cmd.starts_with('/') || cmd.starts_with("./") || cmd.starts_with("../") {
        return true;
    }
    const KNOWN: &[&str] = &[
        "launchctl", "ps", "ls", "lsof", "top", "htop", "df", "du", "mount", "sysctl", "defaults",
        "diskutil", "networksetup", "scutil", "log", "tail", "head", "cat", "grep", "find", "kill",
        "killall", "open", "osascript", "pgrep", "pkill", "pwd", "whoami", "id", "env", "printenv",
        "system_profiler", "sw_vers", "uname", "uptime", "which", "wc", "sort", "uniq", "awk",
        "sed", "cut", "xargs", "brew", "cargo", "git", "echo", "printf", "mkdir", "rmdir", "mv",
        "cp", "rm", "chmod", "chown", "touch", "curl", "wget", "ping", "dig", "nslookup",
        "traceroute", "netstat", "ifconfig", "ssh", "scp", "rsync", "tar", "gzip", "gunzip",
        "zip", "unzip", "jq", "python", "python3", "node", "npm", "pnpm", "yarn", "ruby", "perl",
        "bash", "sh", "zsh", "fish", "sqlite3", "sudo", "doas",
    ];
    KNOWN.contains(&cmd)
}

fn trim_leading_invisibles(s: &str) -> &str {
    s.trim_start_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{200e}' | '\u{200f}' | '\u{feff}'
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_prefix_matches() {
        assert_eq!(parse_sh_bypass_command("!sh ls -la"), Some("ls -la"));
        assert_eq!(parse_sh_bypass_command("!SH pwd"), Some("pwd"));
        assert_eq!(parse_sh_bypass_command("!sh"), None);
        assert_eq!(parse_sh_bypass_command("hello"), None);
    }

    #[test]
    fn implicit_chinese_prefixes() {
        assert_eq!(
            parse_implicit_shell_command("請執行 launchctl list | head"),
            Some("launchctl list | head")
        );
        assert_eq!(parse_implicit_shell_command("跑一下 ls"), Some("ls"));
    }

    #[test]
    fn implicit_english_prefixes() {
        assert_eq!(parse_implicit_shell_command("run ls -la"), Some("ls -la"));
        assert_eq!(parse_implicit_shell_command("execute pwd"), Some("pwd"));
    }

    #[test]
    fn implicit_rejects_non_shell_verb() {
        // "執行一下功能測試" — no known command after prefix → reject.
        assert_eq!(parse_implicit_shell_command("執行一下功能測試"), None);
        assert_eq!(parse_implicit_shell_command("run the tests"), None);
    }

    #[test]
    fn implicit_accepts_absolute_path() {
        assert_eq!(
            parse_implicit_shell_command("執行 /usr/local/bin/foo --bar"),
            Some("/usr/local/bin/foo --bar")
        );
    }

    // UTF-8 safety: parsing on Chinese text must not panic even at the
    // borderline where byte index 8 could split a multibyte char.
    #[test]
    fn utf8_safe_on_chinese_input() {
        let inputs = [
            "你能讀到openclaw 或是其他agent共用記憶嗎",
            "回我啊",
            "你現在是什麼model",
            "你",
            "你好",
            "執",
            "執行",
            "執行ls",
            "!s",
            "!sh",
        ];
        for s in inputs {
            let _ = parse_sh_bypass_command(s);
            let _ = parse_implicit_shell_command(s);
            let _ = resolve(s, s);
        }
    }
}
