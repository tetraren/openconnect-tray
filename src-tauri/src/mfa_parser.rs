use crate::models::{MfaChoice, MfaPromptEvent};
use regex::Regex;
use std::collections::VecDeque;
use std::sync::OnceLock;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptKind {
    Username,
    VpnPassword,
    KeyPassword,
    ServerCertAccept,
    Mfa,
}

#[derive(Debug, Clone)]
pub struct DetectedPrompt {
    pub kind: PromptKind,
    pub event: MfaPromptEvent,
}

/// Strips ANSI CSI/OSC escape sequences from ConPTY output while preserving
/// ConPTY line breaks (`CSI H/f/E/B`) as `\n` and forward cursor skips (`CSI C`) as space.
pub fn strip_ansi(input: &str) -> String {
    static VERT_MOVE_RE: OnceLock<Regex> = OnceLock::new();
    static HORIZ_SKIP_RE: OnceLock<Regex> = OnceLock::new();
    static ANSI_RE: OnceLock<Regex> = OnceLock::new();

    // ConPTY frequently jumps to a new row via CSI <row>;<col>H (or f/E/B) without emitting '\n'
    let vert_re = VERT_MOVE_RE.get_or_init(|| Regex::new(r"\x1B\[\d*(?:;\d*)?[HfEB]").unwrap());
    let s1 = vert_re.replace_all(input, "\n");

    // ConPTY uses CSI <n>C for horizontal spacing
    let horiz_re = HORIZ_SKIP_RE.get_or_init(|| Regex::new(r"\x1B\[\d*C").unwrap());
    let s2 = horiz_re.replace_all(&s1, " ");

    let ansi_re = ANSI_RE.get_or_init(|| {
        Regex::new(r"\x1B(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1B]*(?:\x07|\x1B\\)|[@-Z\\-_])")
            .unwrap()
    });
    ansi_re.replace_all(&s2, "").to_string()
}

fn is_technical_noise(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return true;
    }
    let prefixes = [
        "POST ",
        "GET ",
        "HTTP/",
        "HTTP ",
        "X-",
        "Cross-Origin-",
        "Content-",
        "Cache-",
        "Set-Cookie",
        "Strict-Transport",
        "Transfer-Encoding",
        "Connection:",
        "Server:",
        "Date:",
        "Pragma:",
        "Expires:",
        "Vary:",
        "Location:",
        "Got HTTP response:",
        "XML POST enabled",
        "SSL negotiation",
        "Connected to HTTPS",
        "Connected to ",
        "Using client certificate",
        "SSL connection failure",
        "CSTP connected",
        "Established DTLS",
        "[vpnc-script]",
    ];
    prefixes
        .iter()
        .any(|p| trimmed.to_ascii_lowercase().starts_with(&p.to_ascii_lowercase()))
}

pub fn extract_choices_from_lines(lines: &[String], prompt_line: &str) -> Vec<MfaChoice> {
    static NUM_CHOICE_RE: OnceLock<Regex> = OnceLock::new();
    let num_re = NUM_CHOICE_RE
        .get_or_init(|| Regex::new(r"^\s*(\d{1,2})\s*[:.)\-]\s+(.+)$").unwrap());

    let mut choices = Vec::new();
    for line in lines {
        if let Some(caps) = num_re.captures(line) {
            let val = caps[1].trim().to_string();
            let label_text = caps[2].trim();
            choices.push(MfaChoice {
                label: format!("{}: {}", val, label_text),
                value: val,
            });
        }
    }

    // Also detect OpenConnect GROUP prompt format: `GROUP: [GroupA|GroupB]:`
    if choices.is_empty() {
        static GROUP_RE: OnceLock<Regex> = OnceLock::new();
        let grp_re = GROUP_RE.get_or_init(|| Regex::new(r"\[([^\]]+\|[^\]]+)\]").unwrap());
        if let Some(caps) = grp_re.captures(prompt_line) {
            for item in caps[1].split('|') {
                let t = item.trim();
                if !t.is_empty() {
                    choices.push(MfaChoice {
                        value: t.to_string(),
                        label: t.to_string(),
                    });
                }
            }
        }
    }

    choices
}

pub fn extract_vpn_ip_from_line(line: &str) -> Option<String> {
    static IP_RE: OnceLock<Regex> = OnceLock::new();
    let re = IP_RE.get_or_init(|| {
        Regex::new(r"(?:Configured as|Connected as|VPN IP=)\s*(\d{1,3}(?:\.\d{1,3}){3})").unwrap()
    });
    re.captures(line).map(|c| c[1].to_string())
}

pub fn is_tunnel_connected_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("configured as ")
        || lower.contains("connected as ")
        || lower.contains("cstp connected")
        || lower.contains("established dtls connection")
}

pub struct PromptDetector {
    history: VecDeque<String>,
    pending: String,
    last_emitted_sig: Option<String>,
}

impl PromptDetector {
    pub fn new() -> Self {
        Self {
            history: VecDeque::with_capacity(32),
            pending: String::new(),
            last_emitted_sig: None,
        }
    }

    /// Feeds cleaned text chunk from ConPTY. Returns newly completed lines.
    pub fn push_text(&mut self, clean_text: &str) -> Vec<String> {
        let mut completed = Vec::new();
        let normalized = clean_text.replace("\r\n", "\n");

        for ch in normalized.chars() {
            if ch == '\n' {
                let line = std::mem::take(&mut self.pending);
                let trimmed = line.trim_end().to_string();
                if !trimmed.is_empty() {
                    self.push_history(trimmed.clone());
                    completed.push(trimmed);
                }
                self.last_emitted_sig = None;
            } else if ch == '\r' {
                // Carriage return resets current line (ConPTY progress/overwrite)
                self.pending.clear();
            } else {
                self.pending.push(ch);
            }
        }

        completed
    }

    fn push_history(&mut self, line: String) {
        if self.history.len() >= 25 {
            self.history.pop_front();
        }
        self.history.push_back(line);
    }

    pub fn clear_pending_after_input(&mut self) {
        self.pending.clear();
        self.history.clear();
        self.last_emitted_sig = None;
    }

    /// Checks whether the current unfinished line (or idle trailing prompt) looks like an
    /// interactive OpenConnect prompt. `is_idle` should be true when no new bytes arrived for ~250ms.
    pub fn check_prompt(&mut self, is_idle: bool) -> Option<DetectedPrompt> {
        let trimmed = self.pending.trim();
        if trimmed.is_empty() {
            return None;
        }

        let lower = trimmed.to_ascii_lowercase();

        // Reject obvious non-prompt HTTP headers / URLs
        if is_technical_noise(trimmed) {
            return None;
        }

        let known_kind = if lower == "username:"
            || lower.ends_with("username:")
            || lower == "login:"
            || lower == "логин:"
        {
            Some((PromptKind::Username, false))
        } else if lower.contains("pass phrase")
            || lower.contains("passphrase")
            || lower.contains("pkcs#12")
            || lower.contains("pkcs12")
            || (lower.contains("password") && lower.contains("key"))
            || (lower.contains("password") && lower.contains("cert"))
        {
            Some((PromptKind::KeyPassword, true))
        } else if lower == "password:"
            || lower.ends_with("password:")
            || lower == "пароль:"
            || lower.ends_with("пароль:")
        {
            Some((PromptKind::VpnPassword, true))
        } else if lower.contains("enter 'yes' to accept") {
            Some((PromptKind::ServerCertAccept, false))
        } else if lower == "response:"
            || lower.ends_with("response:")
            || lower.starts_with("group:")
            || lower.contains("passcode:")
            || lower.contains("otp:")
            || lower.contains("token:")
            || lower.contains("code:")
            || lower.contains("код:")
            || lower.contains("ответ:")
            || lower.contains("challenge:")
        {
            let secret = lower.contains("passcode") || lower.contains("pin:");
            Some((PromptKind::Mfa, secret))
        } else if is_idle && (trimmed.ends_with(':') || trimmed.ends_with('?')) && trimmed.len() <= 140
        {
            // Catch-all for any arbitrary corporate MFA prompt!
            let secret = lower.contains("pass") || lower.contains("secret") || lower.contains("парол");
            Some((PromptKind::Mfa, secret))
        } else {
            None
        };

        let (kind, is_secret) = known_kind?;

        let context_lines = self.collect_context();
        let sig = format!("{}|{}", trimmed, context_lines.join("|"));
        if self.last_emitted_sig.as_deref() == Some(sig.as_str()) {
            return None;
        }
        self.last_emitted_sig = Some(sig);

        let choices = extract_choices_from_lines(&context_lines, trimmed);
        let allow_empty_enter = matches!(kind, PromptKind::Mfa);

        Some(DetectedPrompt {
            kind,
            event: MfaPromptEvent {
                prompt_id: Uuid::new_v4().to_string(),
                prompt_label: trimmed.to_string(),
                context_lines,
                choices,
                is_secret,
                allow_empty_enter,
            },
        })
    }

    fn collect_context(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for line in self.history.iter().rev().take(10) {
            if is_technical_noise(line) {
                if !lines.is_empty() {
                    break;
                }
                continue;
            }
            lines.push(line.clone());
        }
        lines.reverse();
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_aggregate_auth_mfa_prompt() {
        let mut det = PromptDetector::new();
        let sample = "\
Cross-Origin-Opener-Policy: same-origin-allow-popups\r\n\
X-Aggregate-Auth: 1\r\n\
HTTP body chunked (-2)\r\n\
Выберите фактор аутентификации и введите его номер в поле ввода\r\n\
1: TOTP\r\n\
2: Push Authenticator\r\n\
\r\n\
Response:";

        let lines = det.push_text(sample);
        assert!(lines.iter().any(|l| l.contains("Push Authenticator")));

        let detected = det.check_prompt(false).expect("must detect Response: prompt");
        assert_eq!(detected.kind, PromptKind::Mfa);
        assert_eq!(detected.event.prompt_label, "Response:");
        assert_eq!(detected.event.choices.len(), 2);
        assert_eq!(detected.event.choices[0].value, "1");
        assert_eq!(detected.event.choices[0].label, "1: TOTP");
        assert_eq!(detected.event.choices[1].value, "2");
        assert_eq!(detected.event.choices[1].label, "2: Push Authenticator");
        assert!(detected
            .event
            .context_lines
            .iter()
            .any(|l| l.contains("Выберите фактор")));
        assert!(!detected
            .event
            .context_lines
            .iter()
            .any(|l| l.contains("X-Aggregate-Auth")));

        // Step 2 after user selects "1": server asks for TOTP code without old choices leaking
        det.clear_pending_after_input();
        let step2 = "\
Инициализируйте TOTP аутентификатор с помощью QR кода пришедшего на почту, и затем введите TOTP код\r\n\
Response:";
        det.push_text(step2);
        let detected2 = det.check_prompt(false).expect("must detect step 2 Response:");
        assert_eq!(detected2.kind, PromptKind::Mfa);
        assert!(detected2.event.choices.is_empty());
        assert_eq!(detected2.event.context_lines.len(), 1);
        assert!(detected2.event.context_lines[0].contains("TOTP"));
    }

    #[test]
    fn detects_group_and_password_prompts() {
        let mut det = PromptDetector::new();
        det.push_text("Please enter your username and password.\nGROUP: [Corp|Contractor]:");
        let grp = det.check_prompt(false).expect("group prompt");
        assert_eq!(grp.kind, PromptKind::Mfa);
        assert_eq!(grp.event.choices.len(), 2);
        assert_eq!(grp.event.choices[0].value, "Corp");
        assert_eq!(grp.event.choices[1].value, "Contractor");

        det.clear_pending_after_input();
        det.push_text("Password:");
        let pw = det.check_prompt(false).expect("password prompt");
        assert_eq!(pw.kind, PromptKind::VpnPassword);
        assert!(pw.event.is_secret);
    }

    #[test]
    fn strips_ansi_sequences() {
        let s = "\x1b[32mConnected\x1b[0m as 10.20.30.40";
        let clean = strip_ansi(s);
        assert_eq!(clean, "Connected as 10.20.30.40");
        assert_eq!(
            extract_vpn_ip_from_line(&clean).as_deref(),
            Some("10.20.30.40")
        );
    }

    #[test]
    fn handles_conpty_cursor_positioning_between_choices_and_prompt() {
        let raw_conpty = "\
X-Aggregate-Auth: 1\x1b[9;1H\
Выберите фактор аутентификации и введите его номер в поле\x1b[1Cввода\x1b[10;1H\
1: TOTP\x1b[11;1H\
2: Push Authenticator\x1b[13;1H\
Response:";

        let clean = strip_ansi(raw_conpty);
        let mut det = PromptDetector::new();
        det.push_text(&clean);
        let detected = det.check_prompt(false).expect("must detect Response:");
        assert_eq!(detected.kind, PromptKind::Mfa);
        assert_eq!(detected.event.prompt_label, "Response:");
        assert_eq!(detected.event.choices.len(), 2);
        assert_eq!(detected.event.choices[0].label, "1: TOTP");
        assert_eq!(detected.event.choices[1].label, "2: Push Authenticator");
    }
}
