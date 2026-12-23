pub fn normalize_proxy_entry(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let is_url = trimmed.split_once("://").is_some_and(|(scheme, _)| {
        !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric())
    });
    let selected = if !is_url && trimmed.contains('=') {
        let mut https_val = None;
        let mut http_val = None;
        let mut socks_val = None;
        let mut first_val = None;
        for part in trimmed.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((k, v)) = part.split_once('=') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim();
                if val.is_empty() {
                    continue;
                }
                if first_val.is_none() {
                    first_val = Some((key.clone(), val.to_string()));
                }
                match key.as_str() {
                    "https" => https_val = Some(val.to_string()),
                    "http" => http_val = Some(val.to_string()),
                    "socks" | "socks5" => socks_val = Some(val.to_string()),
                    _ => {}
                }
            }
        }
        if let Some(v) = https_val.or(http_val) {
            v
        } else if let Some(v) = socks_val {
            if v.contains("://") {
                v
            } else {
                format!("socks5://{}", v)
            }
        } else if let Some((k, v)) = first_val {
            if v.contains("://") {
                v
            } else if k.starts_with("socks") {
                format!("socks5://{}", v)
            } else {
                v
            }
        } else {
            return None;
        }
    } else {
        trimmed.to_string()
    };

    let lower = selected.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("socks5://")
        || lower.starts_with("socks5h://")
        || lower.starts_with("socks4://")
    {
        Some(selected)
    } else {
        Some(format!("http://{}", selected))
    }
}
