//! Outbound content redaction guard.
//!
//! OpenAB forwards an upstream ACP agent's text output to Discord. If the
//! upstream agent reads a sensitive file (e.g. `cat /etc/passwd`) its
//! contents end up in the outgoing message. This module scans the text
//! for high-signal credential / identity-file patterns and replaces
//! matches with a redaction notice before the message leaves the bot.
//!
//! Scope is intentionally narrow: patterns here are things that almost
//! never appear legitimately in a chat reply. We prefer a small set of
//! high-precision matchers over a broad keyword list to avoid mangling
//! normal agent output.
//!
//! Incident context: 2026-04-16 thread 1494241874108743712 leaked
//! `/etc/passwd` / `/etc/hosts` content via streamed tool output.

use regex::{Regex, RegexBuilder};
use std::sync::OnceLock;

const REDACTION_NOTICE: &str = "[REDACTED: sensitive content blocked by openab guard]";

/// Redact high-risk sensitive content from outgoing text.
///
/// Returns a new string with matches replaced. If nothing is detected the
/// input is returned unchanged (the caller can detect this via pointer
/// equality of the underlying buffer only if desired — we always allocate).
pub fn redact_sensitive(text: &str) -> String {
    let mut out = text.to_string();

    // 1) PEM-style private key blocks (SSH / RSA / EC / DSA / PGP).
    //    Multi-line, DOTALL so `.` crosses newlines inside the block.
    out = private_key_re().replace_all(&out, REDACTION_NOTICE).into_owned();

    // 2) /etc/shadow lines — username:$algo$salt$hash:... Extremely
    //    high precision: the $1/$5/$6/$y/$2b prefixes are distinctive.
    out = shadow_line_re().replace_all(&out, REDACTION_NOTICE).into_owned();

    // 3) /etc/passwd-style lines. A single line is ambiguous (appears in
    //    docs, error messages); require three or more consecutive matches
    //    so we only trip on an actual file dump.
    out = redact_passwd_runs(&out);

    // 4) Well-known credential tokens. Each is distinctive enough that
    //    a stray match is vanishingly unlikely.
    out = aws_key_re().replace_all(&out, REDACTION_NOTICE).into_owned();
    out = github_token_re().replace_all(&out, REDACTION_NOTICE).into_owned();
    out = slack_token_re().replace_all(&out, REDACTION_NOTICE).into_owned();

    out
}

fn private_key_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        RegexBuilder::new(
            r"-----BEGIN (?:OPENSSH|RSA|DSA|EC|ENCRYPTED|PGP) PRIVATE KEY(?: BLOCK)?-----[\s\S]*?-----END [^-]+-----",
        )
        .multi_line(true)
        .dot_matches_new_line(true)
        .build()
        .expect("private_key_re")
    })
}

fn shadow_line_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // user:$1$salt$hash:... or user:$6$salt$hash:... etc.
        // Anchored to line start via multi-line mode.
        RegexBuilder::new(r"^[A-Za-z_][A-Za-z0-9._-]*:\$(?:1|2[ayb]?|5|6|7|y)\$[^:\n]+:[^\n]*")
            .multi_line(true)
            .build()
            .expect("shadow_line_re")
    })
}

fn passwd_line_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // user:x:uid:gid:gecos:home:shell — seven colon-separated fields.
        // Field 2 is typically `x` or `*` on Linux, `*` on BSD, or empty.
        RegexBuilder::new(
            r"^[A-Za-z_][A-Za-z0-9._-]*:[x*!]?:\d+:\d+:[^:\n]*:[^:\n]*:[^\n]*$",
        )
        .multi_line(true)
        .build()
        .expect("passwd_line_re")
    })
}

/// Replace any run of 3+ consecutive `/etc/passwd`-style lines with the
/// redaction notice. Single stray matches (e.g. an error message quoting
/// one line) are left alone to avoid false positives.
fn redact_passwd_runs(text: &str) -> String {
    let re = passwd_line_re();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut is_pw: Vec<bool> = Vec::with_capacity(lines.len());
    for line in &lines {
        is_pw.push(re.is_match(line));
    }

    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut first = true;
    while i < lines.len() {
        if is_pw[i] {
            // Find the end of this run.
            let mut j = i;
            while j < lines.len() && is_pw[j] {
                j += 1;
            }
            let run_len = j - i;
            if run_len >= 3 {
                if !first {
                    out.push('\n');
                }
                out.push_str(REDACTION_NOTICE);
                first = false;
                i = j;
                continue;
            }
        }
        if !first {
            out.push('\n');
        }
        out.push_str(lines[i]);
        first = false;
        i += 1;
    }
    out
}

fn aws_key_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bAKIA[0-9A-Z]{16}\b").expect("aws_key_re"))
}

fn github_token_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // Classic PAT (ghp_), OAuth (gho_), server-to-server (ghs_),
        // user-to-server (ghu_), refresh (ghr_). Minimum 36 chars body.
        Regex::new(r"\bgh[pousr]_[A-Za-z0-9]{36,}\b").expect("github_token_re")
    })
}

fn slack_token_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b").expect("slack_token_re"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passthrough_normal_text() {
        let s = "Hello world, here is a code block:\n```\nlet x = 1;\n```\n";
        assert_eq!(redact_sensitive(s), s);
    }

    #[test]
    fn redacts_ssh_private_key() {
        let s = "prefix\n-----BEGIN OPENSSH PRIVATE KEY-----\nAAAAB3NzaC1yc2E...\nmorekey\n-----END OPENSSH PRIVATE KEY-----\nsuffix";
        let out = redact_sensitive(s);
        assert!(out.contains(REDACTION_NOTICE));
        assert!(!out.contains("AAAAB3NzaC1yc2E"));
        assert!(out.contains("prefix"));
        assert!(out.contains("suffix"));
    }

    #[test]
    fn redacts_rsa_private_key() {
        let s = "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAK...\n-----END RSA PRIVATE KEY-----";
        let out = redact_sensitive(s);
        assert!(out.contains(REDACTION_NOTICE));
        assert!(!out.contains("MIIEowIBAAK"));
    }

    #[test]
    fn redacts_passwd_file_dump() {
        // Three lines → triggers run-based redaction.
        let s = "```\nroot:x:0:0:root:/root:/bin/bash\ndaemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin\nbin:x:2:2:bin:/bin:/usr/sbin/nologin\n```";
        let out = redact_sensitive(s);
        assert!(out.contains(REDACTION_NOTICE));
        assert!(!out.contains("root:x:0:0"));
    }

    #[test]
    fn preserves_single_passwd_line_mention() {
        // One stray line shouldn't trigger — e.g. error message, docs snippet.
        let s = "error parsing line: root:x:0:0:root:/root:/bin/bash\nplease check your input";
        let out = redact_sensitive(s);
        assert!(!out.contains(REDACTION_NOTICE));
        assert!(out.contains("root:x:0:0"));
    }

    #[test]
    fn redacts_shadow_hash_line() {
        let s = "root:$6$Xk3s9a$AbCdEfGh12345IjKlMnOp:19720:0:99999:7:::";
        let out = redact_sensitive(s);
        assert!(out.contains(REDACTION_NOTICE));
        assert!(!out.contains("$6$Xk3s9a"));
    }

    #[test]
    fn redacts_aws_access_key() {
        let s = "env: AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE is set";
        let out = redact_sensitive(s);
        assert!(out.contains(REDACTION_NOTICE));
        assert!(!out.contains("AKIAIOSFODNN7EXAMPLE"));
    }

    #[test]
    fn redacts_github_token() {
        let s = "use token ghp_1234567890abcdefghijklmnopqrstuvwxyzAB please";
        let out = redact_sensitive(s);
        assert!(out.contains(REDACTION_NOTICE));
        assert!(!out.contains("ghp_1234567890"));
    }

    #[test]
    fn redacts_slack_token() {
        let s = "header xoxb-1234567890-0987654321-AbCdEfGhIjKlMnOpQrSt body";
        let out = redact_sensitive(s);
        assert!(out.contains(REDACTION_NOTICE));
        assert!(!out.contains("xoxb-1234567890"));
    }

    #[test]
    fn multiple_patterns_in_same_text() {
        let s = "token=ghp_1234567890abcdefghijklmnopqrstuvwxyzAB\n-----BEGIN OPENSSH PRIVATE KEY-----\nkeydata\n-----END OPENSSH PRIVATE KEY-----";
        let out = redact_sensitive(s);
        assert!(!out.contains("ghp_1234567890"));
        assert!(!out.contains("keydata"));
        // Two redactions expected.
        let count = out.matches(REDACTION_NOTICE).count();
        assert!(count >= 2, "expected >=2 redactions, got {count}: {out}");
    }
}
