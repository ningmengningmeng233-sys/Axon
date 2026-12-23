use regex::Regex;
use std::sync::OnceLock;

enum RedactionRule {
    Replace(Regex, &'static str),
    SkipIfKeyContext(Regex, &'static str),
}

fn redaction_rules() -> &'static Vec<RedactionRule> {
    static RULES: OnceLock<Vec<RedactionRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            RedactionRule::Replace(
                Regex::new(r"/mcp/[A-Za-z0-9_-]{8,}").expect("valid redaction regex"),
                "/mcp/[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r"/webquota/[A-Za-z0-9_-]{8,}").expect("valid redaction regex"),
                "/webquota/[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r"(?i)\b(Set-Cookie|Cookie)\s*:\s*[^\r\n]+")
                    .expect("valid redaction regex"),
                "${1}: [REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(
                    r#"(?i)\b(__Secure-1PSIDTS|__Secure-1PSIDCC|__Secure-1PSID|__Secure-3PSID|SAPISID|APISID|OSID|HSID|SSID|SID)\s*=\s*[^;\s\r\n"']+"#,
                )
                .expect("valid redaction regex"),
                "${1}=[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(
                    r#"(?i)((?:Authorization|x-api-key|x-goog-api-key|x-device-mid)["']?\s*[:=]\s*["']?(?:(?:Bearer|Basic|Token)\s+)?)[A-Za-z0-9._~+/=-]+"#,
                )
                .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r"(?i)(WorkosCursorSessionToken=)[A-Za-z0-9._~+%=-]+")
                    .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r"(?i)(Bearer\s+)[A-Za-z0-9._~+/=-]{6,}")
                    .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(
                    r#"(?i)((?:--admin-token|--api-key|--token|-t)(?:\s+|=)["']?)[A-Za-z0-9._~+/=-]+"#,
                )
                .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(
                    r#"(?i)([?&](?:token|access_token|auth|key|admin_token|webquota_local_key|webquota_remote_key|webquota_gateway_api_key|webquota_admin_token)=)[^&\s"']+"#,
                )
                .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(
                    r#"(?i)((?:ngrok_authtoken|cf_tunnel_token|cloudflare_token|tunnel_token|custom_token|access_token|mcp_token|authtoken|webquota_local_key|webquota_remote_key|webquota_gateway_api_key|webquota_admin_token|admin_token|x[-_]?api[-_]?key|x[-_]?goog[-_]?api[-_]?key|x[-_]?device[-_]?mid|api[-_]?key|billing_?jwt|credential_?token|session_?token|zcodejwttoken|device_?mid|secret)["']?\s*[=:]\s*["']?)[A-Za-z0-9._~+/=-]+"#,
                )
                .expect("valid redaction regex"),
                "${1}[REDACTED]",
            ),
            RedactionRule::SkipIfKeyContext(
                Regex::new(r#"\b(?:cf|ngrok|tok)_[A-Za-z0-9_-]{8,}\b(\s*["']?\s*[=:])?"#)
                    .expect("valid redaction regex"),
                "[REDACTED]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\bsk-(?:proj-|svcacct-|ant-[A-Za-z0-9-]+-)?[A-Za-z0-9_-]{16,}\b")
                    .expect("valid redaction regex"),
                "[REDACTED_API_KEY]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\b[0-9a-fA-F]{24,}\.[A-Za-z0-9_-]{10,}\b")
                    .expect("valid redaction regex"),
                "[REDACTED_API_KEY]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\bAIza[0-9A-Za-z_-]{20,}\b").expect("valid redaction regex"),
                "[REDACTED_API_KEY]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\b(?:ghp|gho|ghu|ghs|github_pat)_[A-Za-z0-9_]{16,}\b")
                    .expect("valid redaction regex"),
                "[REDACTED_GH_TOKEN]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\btskey-(?:auth|api|client)-[A-Za-z0-9_-]{10,}\b")
                    .expect("valid redaction regex"),
                "[REDACTED_TS_KEY]",
            ),
            RedactionRule::Replace(
                Regex::new(r"\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}(?:\.[A-Za-z0-9_-]*)?\b")
                    .expect("valid redaction regex"),
                "[REDACTED_JWT]",
            ),
            RedactionRule::Replace(
                Regex::new(r"eyJ[A-Za-z0-9_.-]{10,}").expect("valid redaction regex"),
                "[REDACTED_JWT]",
            ),
        ]
    })
}

pub fn redact_sensitive_text(input: &str) -> String {
    let mut out = input.to_string();
    for rule in redaction_rules() {
        match rule {
            RedactionRule::Replace(re, rep) => {
                if re.is_match(&out) {
                    out = re.replace_all(&out, *rep).into_owned();
                }
            }
            RedactionRule::SkipIfKeyContext(re, rep) => {
                if re.is_match(&out) {
                    out = re
                        .replace_all(&out, |caps: &regex::Captures<'_>| {
                            if caps.get(1).is_some() {
                                caps[0].to_string()
                            } else {
                                (*rep).to_string()
                            }
                        })
                        .into_owned();
                }
            }
        }
    }
    out
}
