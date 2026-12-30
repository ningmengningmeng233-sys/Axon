//! MCP 工具 JSON Schema 递归清洗器。
//!
//! 兼容性目标：
//! - 递归剥离 `$schema`、`additionalProperties`、`const` 以及空的 `properties: {}` 歧义结构；
//! - 将 `anyOf` / `oneOf` 可空联合类型（如 `[{"type": "string"}, {"type": "null"}]`）与
//!   `type: ["string", "null"]` 扁平化为单一兼容类型，适配严格 MCP 客户端（Gemini / Claude / Codex）；
//! - **安全红线**：本模块仅接受并变换 `input_schema` JSON 对象，**绝对不触碰、不伪造**任何工具的
//!   `annotations`（严禁伪造 `readOnlyHint: true`）。

use serde_json::{Map, Value};

/// 对单个工具的 `input_schema` 顶层 Map 执行就地递归清洗。
pub fn clean_tool_input_schema_map(schema: &mut Map<String, Value>) {
    let mut wrapped = Value::Object(std::mem::take(schema));
    clean_schema_value(&mut wrapped, true);
    if let Value::Object(cleaned) = wrapped {
        *schema = cleaned;
    }
}

/// 对任意 JSON Schema 节点执行递归清洗。
pub fn clean_schema_value(val: &mut Value, is_root: bool) {
    match val {
        Value::Object(map) => clean_schema_object(map, is_root),
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                clean_schema_value(item, false);
            }
        }
        _ => {}
    }
}

fn is_pure_null_branch(v: &Value) -> bool {
    let Some(obj) = v.as_object() else {
        return false;
    };
    if obj.get("type").and_then(Value::as_str) != Some("null") {
        return false;
    }
    // 允许存在纯描述性元字段（description/title/default），只要不包含其他结构约束
    obj.keys().all(|k| {
        matches!(
            k.as_str(),
            "type" | "description" | "title" | "default" | "nullable"
        )
    })
}

fn infer_type_from_const(c: &Value) -> Option<&'static str> {
    match c {
        Value::String(_) => Some("string"),
        Value::Bool(_) => Some("boolean"),
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                Some("integer")
            } else {
                Some("number")
            }
        }
        Value::Array(_) => Some("array"),
        Value::Object(_) => Some("object"),
        Value::Null => None,
    }
}

fn flatten_nullable_union(map: &mut Map<String, Value>, key: &str) {
    let Some(Value::Array(branches)) = map.get_mut(key) else {
        return;
    };
    for branch in branches.iter_mut() {
        clean_schema_value(branch, false);
    }

    let had_null = branches.iter().any(is_pure_null_branch);
    let non_null: Vec<Value> = branches
        .iter()
        .filter(|b| !is_pure_null_branch(b))
        .cloned()
        .collect();

    if non_null.len() == 1 && non_null[0].is_object() {
        if let Some(Value::Object(inner)) = non_null.into_iter().next() {
            map.remove(key);
            // 合并单一有效分支字段，外层已有 description / default / title 优先保留
            for (k, v) in inner {
                if matches!(k.as_str(), "description" | "default" | "title")
                    && map.contains_key(&k)
                {
                    continue;
                }
                map.insert(k, v);
            }
            return;
        }
        return;
    }

    if had_null && !non_null.is_empty() {
        // 多分支含 null：移除 null 分支以减少客户端联合类型歧义
        map.insert(key.to_string(), Value::Array(non_null));
    }
}

fn flatten_nullable_type_array(map: &mut Map<String, Value>) {
    let Some(Value::Array(types)) = map.get("type") else {
        return;
    };
    let non_null: Vec<Value> = types
        .iter()
        .filter(|v| v.as_str() != Some("null"))
        .cloned()
        .collect();
    if non_null.len() == 1 {
        if let Some(single) = non_null.into_iter().next() {
            map.insert("type".to_string(), single);
        }
    } else if non_null.len() < types.len() && !non_null.is_empty() {
        map.insert("type".to_string(), Value::Array(non_null));
    }
}

fn clean_schema_object(map: &mut Map<String, Value>, is_root: bool) {
    // 1. 剥离不兼容/歧义关键字
    map.remove("$schema");
    map.remove("additionalProperties");
    if let Some(const_val) = map.remove("const") {
        if !map.contains_key("type") {
            if let Some(inferred) = infer_type_from_const(&const_val) {
                map.insert("type".to_string(), Value::String(inferred.to_string()));
            }
        }
    }

    // 2. 扁平化 anyOf / oneOf 可空联合结构
    flatten_nullable_union(map, "anyOf");
    flatten_nullable_union(map, "oneOf");

    // 3. 扁平化 type: ["string", "null"] -> "string"
    flatten_nullable_type_array(map);

    // 4. 递归清洗所有子 schema 容器
    for sub_map_key in [
        "properties",
        "$defs",
        "definitions",
        "patternProperties",
        "dependentSchemas",
    ] {
        if let Some(Value::Object(sub_map)) = map.get_mut(sub_map_key) {
            for (_field_name, field_schema) in sub_map.iter_mut() {
                clean_schema_value(field_schema, false);
            }
        }
    }

    for sub_val_key in ["items", "additionalItems", "not", "contains", "propertyNames"] {
        if let Some(sub_val) = map.get_mut(sub_val_key) {
            clean_schema_value(sub_val, false);
        }
    }

    for sub_arr_key in ["allOf", "prefixItems"] {
        if let Some(Value::Array(items)) = map.get_mut(sub_arr_key) {
            for item in items.iter_mut() {
                clean_schema_value(item, false);
            }
        }
    }

    // 5. 扁平化合入后可能新暴露的顶层歧义关键字再清一遍
    map.remove("$schema");
    map.remove("additionalProperties");
    map.remove("const");
    flatten_nullable_type_array(map);

    // 6. 移除空 `properties: {}` 歧义结构（保留非空 properties；根对象保持 type: "object"）
    if let Some(Value::Object(props)) = map.get("properties") {
        if props.is_empty() {
            map.remove("properties");
        }
    }
    if let Some(Value::Object(defs)) = map.get("$defs") {
        if defs.is_empty() {
            map.remove("$defs");
        }
    }
    if is_root && !map.contains_key("type") {
        map.insert("type".to_string(), Value::String("object".to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::tools::AxonMcpService;
    use serde_json::json;

    fn assert_schema_has_no_forbidden_keys(val: &Value, path: &str) {
        match val {
            Value::Object(map) => {
                assert!(
                    !map.contains_key("$schema"),
                    "found leftover $schema at {}",
                    path
                );
                assert!(
                    !map.contains_key("additionalProperties"),
                    "found leftover additionalProperties at {}",
                    path
                );
                assert!(
                    !map.contains_key("const"),
                    "found leftover const at {}",
                    path
                );
                if let Some(Value::Object(props)) = map.get("properties") {
                    assert!(
                        !props.is_empty(),
                        "found leftover empty properties:{{}} at {}",
                        path
                    );
                }
                for (k, v) in map {
                    assert_schema_has_no_forbidden_keys(v, &format!("{}.{}", path, k));
                }
            }
            Value::Array(arr) => {
                for (i, item) in arr.iter().enumerate() {
                    assert_schema_has_no_forbidden_keys(item, &format!("{}[{}]", path, i));
                }
            }
            _ => {}
        }
    }

    #[test]
    fn clean_schema_strips_forbidden_keys_empty_properties_and_flattens_nullables() {
        let mut raw = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "title": {
                    "description": "可选标题",
                    "anyOf": [
                        { "type": "string", "additionalProperties": false },
                        { "type": "null" }
                    ]
                },
                "count": {
                    "description": "计数",
                    "oneOf": [
                        { "type": "integer", "minimum": 1 },
                        { "type": "null" }
                    ]
                },
                "tag": {
                    "type": ["string", "null"],
                    "description": "标签"
                },
                "mode": {
                    "const": "fixed"
                },
                "nested_empty": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                },
                "items_list": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "opt": {
                                "anyOf": [
                                    { "type": "boolean" },
                                    { "type": "null" }
                                ]
                            }
                        }
                    }
                }
            }
        });
        let map = raw.as_object_mut().unwrap();
        clean_tool_input_schema_map(map);

        let cleaned = Value::Object(map.clone());
        assert_schema_has_no_forbidden_keys(&cleaned, "root");

        assert_eq!(cleaned["properties"]["title"]["type"], "string");
        assert_eq!(cleaned["properties"]["title"]["description"], "可选标题");
        assert!(cleaned["properties"]["title"].get("anyOf").is_none());

        assert_eq!(cleaned["properties"]["count"]["type"], "integer");
        assert_eq!(cleaned["properties"]["count"]["minimum"], 1);
        assert_eq!(cleaned["properties"]["count"]["description"], "计数");
        assert!(cleaned["properties"]["count"].get("oneOf").is_none());

        assert_eq!(cleaned["properties"]["tag"]["type"], "string");
        assert_eq!(cleaned["properties"]["mode"]["type"], "string");
        assert!(cleaned["properties"]["mode"].get("const").is_none());
        assert!(cleaned["properties"]["nested_empty"].get("properties").is_none());
        assert_eq!(
            cleaned["properties"]["items_list"]["items"]["properties"]["opt"]["type"],
            "boolean"
        );
    }

    #[test]
    fn clean_schema_removes_root_empty_properties_while_keeping_object_type() {
        let mut raw = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {},
            "additionalProperties": false
        });
        let map = raw.as_object_mut().unwrap();
        clean_tool_input_schema_map(map);
        assert_eq!(map.get("type"), Some(&json!("object")));
        assert!(!map.contains_key("properties"));
        assert!(!map.contains_key("$schema"));
        assert!(!map.contains_key("additionalProperties"));
    }

    #[test]
    fn build_tool_router_cleans_all_schemas_and_never_mutates_annotations() {
        let raw_router = AxonMcpService::tool_router();
        let built_router = AxonMcpService::build_tool_router();

        assert_eq!(raw_router.map.len(), built_router.map.len());
        for (name, built_route) in &built_router.map {
            let schema_val = Value::Object((*built_route.attr.input_schema).clone());
            assert_schema_has_no_forbidden_keys(&schema_val, name.as_ref());

            let raw_route = raw_router
                .map
                .get(name)
                .unwrap_or_else(|| panic!("missing raw route for {}", name));
            let raw_json = serde_json::to_value(&raw_route.attr).unwrap();
            let built_json = serde_json::to_value(&built_route.attr).unwrap();

            // 严禁修改 annotations（绝不伪造 readOnlyHint: true）
            assert_eq!(
                raw_json.get("annotations"),
                built_json.get("annotations"),
                "annotations must remain untouched for tool {}",
                name
            );
            if let Some(ann) = built_json.get("annotations").and_then(Value::as_object) {
                assert_ne!(
                    ann.get("readOnlyHint"),
                    Some(&Value::Bool(true)),
                    "must never forge readOnlyHint: true on tool {}",
                    name
                );
            }
        }
    }
}
