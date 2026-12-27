use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::HashSet;
use std::fmt;

pub const SLOT_RANGE_FIRST: u32 = 800;
pub const SLOT_EXEC_FIRST: u32 = 864;
pub const SLOT_LEGACY_FIRST: u32 = 1200;
pub const SLOT_RANGE_LAST: u32 = 1650;

const EFFORT_SUFFIXES: &[&str] = &[
    "-none", "-minimal", "-low", "-medium", "-high", "-xhigh", "-max",
];
const SPEED_SUFFIXES: &[&str] = &["-ultrafast", "-fast"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonLineStyle {
    Compact,
    PrettyLf,
    PrettyCrlf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFileFormat {
    pub has_bom: bool,
    pub style: JsonLineStyle,
    pub indent: String,
    pub trailing_newline: bool,
    pub has_jsonc_comments: bool,
}

impl Default for TextFileFormat {
    fn default() -> Self {
        Self {
            has_bom: false,
            style: JsonLineStyle::PrettyLf,
            indent: "  ".to_string(),
            trailing_newline: false,
            has_jsonc_comments: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlotsError {
    UnsupportedEncoding(String),
    JsoncCommentsPresent,
    InvalidJson(String),
}

impl fmt::Display for SlotsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedEncoding(msg) => write!(f, "配置文件编码不受支持: {}", msg),
            Self::JsoncCommentsPresent => {
                write!(f, "配置文件包含 JSONC 注释，无法安全无损重写")
            }
            Self::InvalidJson(msg) => write!(f, "配置文件 JSON 格式无效: {}", msg),
        }
    }
}

impl std::error::Error for SlotsError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKeyKind {
    Primary,
    Exec,
    ExecWindow(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotKeyRef {
    pub short_id: String,
    pub speed: String,
    pub effort: String,
    pub kind: SlotKeyKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SlotReadonlyDiagnostic {
    pub total_entries: usize,
    pub has_official_slots: bool,
    pub parsed_slot_count: usize,
    pub primary_slot_count: usize,
    pub exec_slot_count: usize,
    pub unparsed_keys: Vec<String>,
    pub out_of_range_keys: Vec<String>,
}

/// Derives the client `<shortId12>` from a `model-connections.json` entry `id`:
/// strips all non-alphanumeric separators (e.g. `-`) and takes the first 12 ASCII alphanumeric chars.
pub fn derive_short_id12(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect()
}

pub fn parse_slot_key(key: &str) -> Option<SlotKeyRef> {
    if key == "officialSlots" {
        return None;
    }
    let (kind, mut rest) = if let Some(after_exec) = key.strip_prefix("agy-ext--exec-") {
        if let Some(idx) = after_exec.rfind("--window") {
            let win_str = &after_exec[idx + "--window".len()..];
            if !win_str.is_empty() && win_str.bytes().all(|b| b.is_ascii_digit()) {
                let win_num = win_str.parse::<u32>().ok()?;
                (SlotKeyKind::ExecWindow(win_num), &after_exec[..idx])
            } else {
                (SlotKeyKind::Exec, after_exec)
            }
        } else {
            (SlotKeyKind::Exec, after_exec)
        }
    } else if let Some(after_primary) = key.strip_prefix("agy-ext-") {
        (SlotKeyKind::Primary, after_primary)
    } else {
        return None;
    };

    let mut effort = String::new();
    for sfx in EFFORT_SUFFIXES {
        if let Some(stripped) = rest.strip_suffix(sfx) {
            effort = (*sfx).to_string();
            rest = stripped;
            break;
        }
    }

    let mut speed = String::new();
    for sfx in SPEED_SUFFIXES {
        if let Some(stripped) = rest.strip_suffix(sfx) {
            speed = (*sfx).to_string();
            rest = stripped;
            break;
        }
    }

    if rest.is_empty() || rest.len() > 12 || !rest.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }

    Some(SlotKeyRef {
        short_id: rest.to_string(),
        speed,
        effort,
        kind,
    })
}

pub fn diagnose_slots_readonly(slots: &OrderedJsonObject) -> SlotReadonlyDiagnostic {
    let mut diag = SlotReadonlyDiagnostic {
        total_entries: slots.len(),
        ..Default::default()
    };
    for (key, val) in &slots.0 {
        if key == "officialSlots" {
            diag.has_official_slots = true;
            continue;
        }
        let Some(parsed) = parse_slot_key(key) else {
            diag.unparsed_keys.push(key.clone());
            continue;
        };
        diag.parsed_slot_count += 1;
        match parsed.kind {
            SlotKeyKind::Primary => diag.primary_slot_count += 1,
            SlotKeyKind::Exec | SlotKeyKind::ExecWindow(_) => diag.exec_slot_count += 1,
        }
        if let Some(num) = val.as_u64() {
            if !(SLOT_RANGE_FIRST as u64..=SLOT_RANGE_LAST as u64).contains(&num) {
                diag.out_of_range_keys.push(key.clone());
            }
        }
    }
    diag
}

#[cfg(test)]
pub fn all_slot_keys_for_short_id(short_id: &str) -> Vec<String> {
    let mut keys = Vec::with_capacity(24);
    let efforts = ["", "-low", "-medium", "-high", "-minimal", "-xhigh"];
    for eff in efforts {
        keys.push(format!("agy-ext-{}{}", short_id, eff));
    }
    for eff in efforts {
        keys.push(format!("agy-ext--exec-{}{}", short_id, eff));
    }
    for win in [0, 1] {
        for eff in efforts {
            keys.push(format!("agy-ext--exec-{}{}--window{}", short_id, eff, win));
        }
    }
    keys
}

pub fn detect_jsonc_comments(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b'/' || next == b'*' {
                return true;
            }
        }
        i += 1;
    }
    false
}

pub fn decode_utf8_preserving_bom(bytes: &[u8]) -> Result<(bool, &str), SlotsError> {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return Err(SlotsError::UnsupportedEncoding(
            "检测到 UTF-16 BOM，拒绝静默转码".to_string(),
        ));
    }
    let (has_bom, slice) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        (true, rest)
    } else {
        (false, bytes)
    };
    let text = std::str::from_utf8(slice)
        .map_err(|_| SlotsError::UnsupportedEncoding("非有效 UTF-8 文本".to_string()))?;
    Ok((has_bom, text))
}

pub fn inspect_json_format(bytes: &[u8]) -> Result<TextFileFormat, SlotsError> {
    let (has_bom, text) = decode_utf8_preserving_bom(bytes)?;
    let has_jsonc_comments = detect_jsonc_comments(text);
    let trailing_newline = text.ends_with('\n');
    let has_crlf = text.contains("\r\n");
    let has_lf = text.contains('\n');
    let style = if !has_lf && !text.contains('\r') {
        JsonLineStyle::Compact
    } else if has_crlf {
        JsonLineStyle::PrettyCrlf
    } else {
        JsonLineStyle::PrettyLf
    };

    let mut indent = "  ".to_string();
    if style != JsonLineStyle::Compact {
        for line in text.lines().skip(1) {
            let leading: String = line
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            if !leading.is_empty() && !line.trim().is_empty() {
                indent = leading;
                break;
            }
        }
    }

    Ok(TextFileFormat {
        has_bom,
        style,
        indent,
        trailing_newline,
        has_jsonc_comments,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OrderedJsonObject(pub Vec<(String, Value)>);

impl OrderedJsonObject {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

impl<'de> Deserialize<'de> for OrderedJsonObject {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct OrderedMapVisitor;
        impl<'de> Visitor<'de> for OrderedMapVisitor {
            type Value = OrderedJsonObject;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut entries = Vec::with_capacity(access.size_hint().unwrap_or(0));
                while let Some((k, v)) = access.next_entry::<String, Value>()? {
                    entries.push((k, v));
                }
                Ok(OrderedJsonObject(entries))
            }
        }
        deserializer.deserialize_map(OrderedMapVisitor)
    }
}

impl Serialize for OrderedJsonObject {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

pub fn parse_json_array_with_format(
    bytes: &[u8],
) -> Result<(Vec<Value>, TextFileFormat), SlotsError> {
    let fmt = inspect_json_format(bytes)?;
    if fmt.has_jsonc_comments {
        return Err(SlotsError::JsoncCommentsPresent);
    }
    let (_, text) = decode_utf8_preserving_bom(bytes)?;
    let entries = if text.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_slice::<Vec<Value>>(text.as_bytes())
            .map_err(|e| SlotsError::InvalidJson(e.to_string()))?
    };
    Ok((entries, fmt))
}

pub fn parse_ordered_slots_with_format(
    bytes: &[u8],
) -> Result<(OrderedJsonObject, TextFileFormat), SlotsError> {
    let fmt = inspect_json_format(bytes)?;
    if fmt.has_jsonc_comments {
        return Err(SlotsError::JsoncCommentsPresent);
    }
    let (_, text) = decode_utf8_preserving_bom(bytes)?;
    let obj = if text.trim().is_empty() {
        OrderedJsonObject::default()
    } else {
        serde_json::from_slice::<OrderedJsonObject>(text.as_bytes())
            .map_err(|e| SlotsError::InvalidJson(e.to_string()))?
    };
    Ok((obj, fmt))
}

pub fn render_json_with_format<T: Serialize + ?Sized>(
    value: &T,
    fmt: &TextFileFormat,
) -> Result<Vec<u8>, SlotsError> {
    let body = match fmt.style {
        JsonLineStyle::Compact => {
            serde_json::to_string(value).map_err(|e| SlotsError::InvalidJson(e.to_string()))?
        }
        JsonLineStyle::PrettyLf | JsonLineStyle::PrettyCrlf => {
            let mut buf = Vec::new();
            let formatter =
                serde_json::ser::PrettyFormatter::with_indent(fmt.indent.as_bytes());
            let mut ser = serde_json::Serializer::with_formatter(&mut buf, formatter);
            value
                .serialize(&mut ser)
                .map_err(|e| SlotsError::InvalidJson(e.to_string()))?;
            let s = String::from_utf8(buf)
                .map_err(|e| SlotsError::InvalidJson(e.to_string()))?;
            if fmt.style == JsonLineStyle::PrettyCrlf {
                s.replace("\r\n", "\n").replace('\n', "\r\n")
            } else {
                s
            }
        }
    };

    let mut out = Vec::with_capacity(body.len() + 5);
    if fmt.has_bom {
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    out.extend_from_slice(body.as_bytes());
    if fmt.trailing_newline {
        match fmt.style {
            JsonLineStyle::PrettyCrlf => out.extend_from_slice(b"\r\n"),
            JsonLineStyle::PrettyLf | JsonLineStyle::Compact => out.push(b'\n'),
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanAnalysis {
    pub active_kept_short_ids: HashSet<String>,
    pub confirmed_orphan_keys: Vec<String>,
    pub protected_same_prefix_keys: Vec<String>,
    pub unowned_slot_keys: Vec<String>,
}

/// Analyzes `native-model-slots.json` using BOTH active reference checks from all kept
/// `model-connections.json` entries AND historical ownership evidence.
/// Never infers orphan status from string prefix (`axonwebquota`) or count (`== 24`) alone!
pub fn analyze_orphan_slots(
    kept_connections: &[Value],
    slots: &OrderedJsonObject,
    evidenced_short_ids_lower: &HashSet<String>,
) -> OrphanAnalysis {
    let mut active_kept_short_ids = HashSet::new();
    for entry in kept_connections {
        if let Some(id) = entry.get("id").and_then(|v| v.as_str()) {
            let sid = derive_short_id12(id).to_ascii_lowercase();
            if !sid.is_empty() {
                active_kept_short_ids.insert(sid);
            }
        }
    }

    let mut confirmed_orphan_keys = Vec::new();
    let mut protected_same_prefix_keys = Vec::new();
    let mut unowned_slot_keys = Vec::new();

    for (key, _) in &slots.0 {
        if key == "officialSlots" {
            continue;
        }
        if let Some(parsed) = parse_slot_key(key) {
            let sid_lower = parsed.short_id.to_ascii_lowercase();
            if active_kept_short_ids.contains(&sid_lower) {
                if evidenced_short_ids_lower.contains(&sid_lower) {
                    protected_same_prefix_keys.push(key.clone());
                }
            } else if evidenced_short_ids_lower.contains(&sid_lower) {
                confirmed_orphan_keys.push(key.clone());
            } else {
                unowned_slot_keys.push(key.clone());
            }
        }
    }

    OrphanAnalysis {
        active_kept_short_ids,
        confirmed_orphan_keys,
        protected_same_prefix_keys,
        unowned_slot_keys,
    }
}

pub fn remove_slot_keys(
    slots: &OrderedJsonObject,
    keys_to_remove: &HashSet<String>,
) -> OrderedJsonObject {
    let filtered = slots
        .0
        .iter()
        .filter(|(k, _)| !keys_to_remove.contains(k))
        .cloned()
        .collect();
    OrderedJsonObject(filtered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_slots_with_24_axonwebquota_and_external() -> OrderedJsonObject {
        let mut entries = Vec::new();
        entries.push(("officialSlots".to_string(), json!([])));
        entries.push(("agy-ext-111122223333-low".to_string(), json!(1200)));
        entries.push(("agy-ext-111122223333-high".to_string(), json!(1201)));
        entries.push(("agy-ext-175a339f7a51".to_string(), json!(1210)));
        for (idx, key) in all_slot_keys_for_short_id("axonwebquota")
            .into_iter()
            .enumerate()
        {
            entries.push((key, json!(1255 + idx)));
        }
        OrderedJsonObject(entries)
    }

    #[test]
    fn short_id12_derivation_and_slot_key_parsing_match_client_rule() {
        assert_eq!(
            derive_short_id12("6d04458f-6ee3-4e73-ac07-86f797c6c333"),
            "6d04458f6ee3"
        );
        assert_eq!(
            derive_short_id12("axon-webquota-gemini-4-neon"),
            "axonwebquota"
        );
        assert_eq!(
            derive_short_id12("axonwebquota-custom-user"),
            "axonwebquota"
        );
        assert_eq!(
            derive_short_id12("11112222-3333-4444-5555-666677778888"),
            "111122223333"
        );

        let all_24 = all_slot_keys_for_short_id("axonwebquota");
        assert_eq!(all_24.len(), 24);
        for key in &all_24 {
            let parsed = parse_slot_key(key).expect("every one of 24 keys must parse");
            assert_eq!(parsed.short_id, "axonwebquota");
        }
        assert!(parse_slot_key("officialSlots").is_none());
    }

    #[test]
    fn orphan_analysis_requires_both_inactive_ref_and_historical_evidence() {
        let slots = sample_slots_with_24_axonwebquota_and_external();
        let ext_conn = vec![json!({
            "id": "11112222-3333-4444-5555-666677778888",
            "baseUrl": "http://127.0.0.1:8084/v1",
            "model": "gemini-4-neon"
        })];

        // 1. Without historical evidence: 24 axonwebquota keys MUST NOT be flagged as confirmed orphans
        let empty_ev = HashSet::new();
        let no_ev_res = analyze_orphan_slots(&ext_conn, &slots, &empty_ev);
        assert!(no_ev_res.confirmed_orphan_keys.is_empty());
        assert!(no_ev_res
            .unowned_slot_keys
            .iter()
            .any(|k| k == "agy-ext-axonwebquota"));

        // 2. With historical evidence and NO active axonwebquota entry: all 24 confirmed orphans
        let mut ev = HashSet::new();
        ev.insert("axonwebquota".to_string());
        let pure_orphan_res = analyze_orphan_slots(&ext_conn, &slots, &ev);
        assert_eq!(pure_orphan_res.confirmed_orphan_keys.len(), 24);
        assert!(pure_orphan_res.protected_same_prefix_keys.is_empty());

        let remove_set: HashSet<String> =
            pure_orphan_res.confirmed_orphan_keys.into_iter().collect();
        let cleaned = remove_slot_keys(&slots, &remove_set);
        assert_eq!(cleaned.len(), 4); // officialSlots + 2 external + 1 unknown third-party
        assert!(cleaned.get("officialSlots").is_some());
        assert!(cleaned.get("agy-ext-111122223333-low").is_some());
        assert!(cleaned.get("agy-ext-175a339f7a51").is_some());

        // 3. Mixed same-prefix user custom entry: protects ALL 24 axonwebquota slot keys!
        let mixed_conn = vec![
            ext_conn[0].clone(),
            json!({
                "id": "axonwebquota-custom-user",
                "baseUrl": "https://example.invalid/v1",
                "model": "custom-model",
                "apiKey": "sk-test-placeholder"
            }),
        ];
        let protected_res = analyze_orphan_slots(&mixed_conn, &slots, &ev);
        assert!(protected_res.confirmed_orphan_keys.is_empty());
        assert_eq!(protected_res.protected_same_prefix_keys.len(), 24);
    }

    #[test]
    fn format_preserves_bom_crlf_lf_compact_order_and_rejects_jsonc_comments() {
        // 1. UTF-8 BOM + CRLF + 4-space indent + trailing newline
        let bom_crlf = b"\xEF\xBB\xBF[\r\n    {\r\n        \"id\": \"u1\",\r\n        \"baseUrl\": \"http://127.0.0.1:8084/v1\"\r\n    }\r\n]\r\n";
        let (arr, fmt) = parse_json_array_with_format(bom_crlf).unwrap();
        assert!(fmt.has_bom);
        assert_eq!(fmt.style, JsonLineStyle::PrettyCrlf);
        assert_eq!(fmt.indent, "    ");
        assert!(fmt.trailing_newline);
        assert!(!fmt.has_jsonc_comments); // http:// inside string is NOT a comment!
        let rerendered = render_json_with_format(&arr, &fmt).unwrap();
        assert!(rerendered.starts_with(&[0xEF, 0xBB, 0xBF]));
        assert!(String::from_utf8_lossy(&rerendered[3..]).contains("\r\n    {"));
        assert!(rerendered.ends_with(b"\r\n"));

        // 2. Compact single-line native-model-slots.json preserves key order
        let compact = br#"{"officialSlots":[],"agy-ext-z":2,"agy-ext-a":1}"#;
        let (obj, cfmt) = parse_ordered_slots_with_format(compact).unwrap();
        assert!(!cfmt.has_bom);
        assert_eq!(cfmt.style, JsonLineStyle::Compact);
        assert!(!cfmt.trailing_newline);
        let out_compact = render_json_with_format(&obj, &cfmt).unwrap();
        assert_eq!(out_compact, compact);

        // 3. JSONC comments outside strings trigger JsoncCommentsPresent
        let with_line_comment = b"[\n  // user note\n  {\"id\": \"a\"}\n]\n";
        assert_eq!(
            parse_json_array_with_format(with_line_comment).unwrap_err(),
            SlotsError::JsoncCommentsPresent
        );
        let with_block_comment = b"{/* keep me */ \"officialSlots\": []}";
        assert_eq!(
            parse_ordered_slots_with_format(with_block_comment).unwrap_err(),
            SlotsError::JsoncCommentsPresent
        );

        // 4. UTF-16 BOM rejected cleanly without silent transcoding
        let utf16 = b"\xFF\xFE[\x00]\x00";
        assert!(matches!(
            inspect_json_format(utf16),
            Err(SlotsError::UnsupportedEncoding(_))
        ));
    }

    #[test]
    fn slot_key_parsing_covers_7_efforts_speed_tiers_dynamic_windows_and_readonly_diagnostics() {
        for eff in ["", "-none", "-minimal", "-low", "-medium", "-high", "-xhigh", "-max"] {
            for spd in ["", "-fast", "-ultrafast"] {
                let p_key = format!("agy-ext-a1b2c3d4e5f6{}{}", spd, eff);
                let p_ref = parse_slot_key(&p_key).expect("primary key must parse");
                assert_eq!(p_ref.short_id, "a1b2c3d4e5f6");
                assert_eq!(p_ref.speed, spd);
                assert_eq!(p_ref.effort, eff);
                assert_eq!(p_ref.kind, SlotKeyKind::Primary);

                let w_key = format!("agy-ext--exec-a1b2c3d4e5f6{}{}{}", spd, eff, "--window17");
                let w_ref = parse_slot_key(&w_key).expect("window17 exec key must parse");
                assert_eq!(w_ref.short_id, "a1b2c3d4e5f6");
                assert_eq!(w_ref.speed, spd);
                assert_eq!(w_ref.effort, eff);
                assert_eq!(w_ref.kind, SlotKeyKind::ExecWindow(17));
            }
        }

        // Unknown / retired / custom slot keys are left untouched (parse_slot_key -> None)
        assert!(parse_slot_key("officialSlots").is_none());
        assert!(parse_slot_key("retiredBindings").is_none());
        assert!(parse_slot_key("agy-ext-too_long_13_chars_id-high").is_none());

        let slots = OrderedJsonObject(vec![
            ("officialSlots".to_string(), json!({"m1": 800})),
            ("retiredBindings".to_string(), json!(["keep-me"])),
            ("agy-ext-a1b2c3d4e5f6-ultrafast-max".to_string(), json!(SLOT_RANGE_FIRST)),
            ("agy-ext--exec-a1b2c3d4e5f6-fast-none--window17".to_string(), json!(SLOT_EXEC_FIRST)),
            ("agy-ext-a1b2c3d4e5f6-xhigh".to_string(), json!(SLOT_RANGE_LAST)),
            ("agy-ext-999988887777-low".to_string(), json!(1999)),
        ]);

        let diag = diagnose_slots_readonly(&slots);
        assert_eq!(diag.total_entries, 6);
        assert!(diag.has_official_slots);
        assert_eq!(diag.parsed_slot_count, 4);
        assert_eq!(diag.primary_slot_count, 3);
        assert_eq!(diag.exec_slot_count, 1);
        assert_eq!(diag.unparsed_keys, vec!["retiredBindings".to_string()]);
        assert_eq!(diag.out_of_range_keys, vec!["agy-ext-999988887777-low".to_string()]);

        // Readonly diagnostics and orphan analysis never touch officialSlots or unknown formats
        let mut ev = HashSet::new();
        ev.insert("a1b2c3d4e5f6".to_string());
        let analysis = analyze_orphan_slots(&[], &slots, &ev);
        assert_eq!(analysis.confirmed_orphan_keys.len(), 3);
        let remove_set: HashSet<String> = analysis.confirmed_orphan_keys.into_iter().collect();
        let cleaned = remove_slot_keys(&slots, &remove_set);
        assert!(cleaned.get("officialSlots").is_some());
        assert!(cleaned.get("retiredBindings").is_some());
        assert!(cleaned.get("agy-ext-999988887777-low").is_some());
    }
}
