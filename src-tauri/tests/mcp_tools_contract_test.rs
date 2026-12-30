use axon_desktop_lib::mcp::{
    auth::AuthContext, server::start_mcp_http_server, tools::AxonMcpService,
};
use std::sync::{Arc, Mutex};

fn extract_mcp_json(content_type: &str, body: &str) -> serde_json::Value {
    if content_type.contains("text/event-stream") {
        let frames: Vec<serde_json::Value> = body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .filter(|data| !data.is_empty() && *data != "[DONE]")
            .filter_map(|data| serde_json::from_str::<serde_json::Value>(data).ok())
            .collect();
        frames
            .into_iter()
            .rev()
            .find(|v| v.get("result").is_some() || v.get("error").is_some())
            .expect("SSE stream must contain JSON-RPC result/error")
    } else {
        serde_json::from_str(body).expect("JSON response must be valid JSON-RPC")
    }
}

async fn call_mcp_tool(
    client: &reqwest::Client,
    endpoint: &str,
    id: u64,
    name: &str,
    arguments: serde_json::Value,
) -> serde_json::Value {
    let resp = client
        .post(endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let body = resp.text().await.unwrap();
    let json = extract_mcp_json(&ct, &body);
    let text = json["result"]["content"][0]["text"]
        .as_str()
        .expect("tool content text");
    serde_json::from_str(text).expect("tool JSON text")
}

#[tokio::test]
async fn mcp_tools_exact_13_instructions_clean_and_guards_enforced() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("hello.txt"), "line1\nline2").unwrap();
    let svc = AxonMcpService::new_for_test(ws.path());

    let names = svc.list_tool_names();
    assert_eq!(names.len(), 31);
    assert!(names.contains(&"get_dropped_files"));
    assert!(names.contains(&"code_outline"));
    assert!(names.contains(&"batch_search"));
    assert!(names.contains(&"project_bootstrap"));
    assert!(names.contains(&"edit_and_verify"));
    assert!(names.contains(&"update_progress"));
    assert!(names.contains(&"ask_user_choice"));
    assert!(names.contains(&"phone_adb_status"));
    assert!(names.contains(&"read_dropped_file"));
    assert!(names.contains(&"phone_screen"));
    assert!(names.contains(&"phone_control"));
    assert!(names.contains(&"window_screenshot"));
    assert!(names.contains(&"gemini_dispatch"));
    assert!(names.contains(&"gemini_followup"));
    assert!(names.contains(&"gemini_status"));
    assert!(names.contains(&"gemini_cancel"));
    assert!(names.contains(&"worktree_sandbox"));
    assert!(!names.contains(&"screenshot"));
    assert!(!svc.build_instructions().contains("VS Code"));

    // read_file etag dedup
    let r1 = svc.call_read_file_for_test("hello.txt", None).await.unwrap();
    let etag = r1.etag.clone();
    let r2 = svc
        .call_read_file_for_test("hello.txt", Some(&etag))
        .await
        .unwrap();
    assert!(r2.unchanged);

    // write_binary_file(append: true) without chunk_token must request BinaryWrite approval (denied in headless auto-deny test sink)
    let bin_res = svc
        .call_write_binary_for_test("blob.bin", "AQID", true, None)
        .await;
    assert!(bin_res.is_err());

    // .ps1 script write must enforce ScriptWrite approval even when normal writes are auto-approved
    let ps1_res = svc
        .call_write_file_for_test("run.ps1", "Write-Host 1", None)
        .await;
    assert!(ps1_res.is_err());

    // Trailing dot script bypasses and .axon/ / .lingo/ config writes must also be blocked by ScriptWrite approval
    for blocked_path in [
        "evil.ps1.",
        "evil.cmd.",
        "evil.bat.",
        "evil.sh.",
        ".axon/ignore",
        ".axon/rules.md",
        ".axon/rules.md.",
        ".lingo/ignore",
        ".lingo/rules.md",
        ".lingo/rules.md.",
    ] {
        let res = svc
            .call_write_file_for_test(blocked_path, "echo pwned", None)
            .await;
        assert!(res.is_err(), "expected approval rejection for {}", blocked_path);
    }
    assert!(!ws.path().join("evil.ps1").exists());
    assert!(!ws.path().join("evil.cmd").exists());
    assert!(!ws.path().join("evil.bat").exists());
    assert!(!ws.path().join("evil.sh").exists());
    assert!(!ws.path().join(".axon/ignore").exists());
    assert!(!ws.path().join(".axon/rules.md").exists());
    assert!(!ws.path().join(".lingo/ignore").exists());
    assert!(!ws.path().join(".lingo/rules.md").exists());
}

#[tokio::test]
async fn mcp_tools_utf8_rules_relative_ignore_etag_saved_tokens_and_sinks() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join(".axon")).unwrap();
    std::fs::create_dir_all(ws.path().join("node_modules/dep")).unwrap();
    std::fs::create_dir_all(ws.path().join("sub")).unwrap();
    std::fs::write(ws.path().join(".axon/ignore"), "node_modules/\nsub/secret.txt\n").unwrap();
    // >8192 bytes of Chinese UTF-8 text (3 bytes per char; 2731*3 = 8193 bytes, crossing 8192 boundary)
    let long_cn_rules = "智枢规则测试边界".repeat(1200);
    assert!(long_cn_rules.len() > 8192);
    std::fs::write(ws.path().join(".axon/rules.md"), &long_cn_rules).unwrap();

    std::fs::write(ws.path().join("node_modules/dep/a.js"), "ignored").unwrap();
    std::fs::write(ws.path().join("sub/secret.txt"), "dummy_ignored_secret_9999").unwrap();
    std::fs::write(ws.path().join("sub/visible.txt"), "hello world\nsecond line\nthird line").unwrap();

    let svc = Arc::new(
        AxonMcpService::new_for_test(ws.path()).with_test_approval_resolver(|_req| true),
    );
    let activities = Arc::new(Mutex::new(Vec::new()));
    let act_cb = Arc::clone(&activities);
    svc.set_activity_sink(Arc::new(move |ev| {
        act_cb.lock().unwrap().push(ev.clone());
    }));
    let progresses = Arc::new(Mutex::new(Vec::new()));
    let prog_cb = Arc::clone(&progresses);
    svc.set_progress_sink(Arc::new(move |p| {
        prog_cb.lock().unwrap().push(p.clone());
    }));

    // Must not panic on >8192-byte Chinese rules
    let instructions = svc.build_instructions();
    assert!(instructions.contains("智枢规则测试边界"));

    let auth = Arc::new(AuthContext::new_for_test("tok_test_contract_000000001122"));
    let handle = start_mcp_http_server(0, Arc::clone(&svc), auth, 1)
        .await
        .unwrap();
    let endpoint = format!("http://{}/mcp/tok_test_contract_000000001122", handle.bound_addr);
    let client = reqwest::Client::new();

    let init_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(init_resp.status(), 200);

    // 1. workspace_info exposes rules_source, rules_preview, ignore_patterns
    let ws_info = call_mcp_tool(&client, &endpoint, 2, "workspace_info", serde_json::json!({})).await;
    assert_eq!(ws_info["rules_source"].as_str(), Some(".axon/rules.md"));
    assert!(!ws_info["rules_preview"].as_str().unwrap().is_empty());
    let patterns = ws_info["ignore_patterns"].as_array().unwrap();
    assert!(patterns.iter().any(|p| p.as_str() == Some("node_modules/")));
    assert!(patterns.iter().any(|p| p.as_str() == Some("sub/secret.txt")));

    // 2. list_directory respects relative ignore rules (excludes node_modules/ & sub/secret.txt)
    let dir_res = call_mcp_tool(
        &client,
        &endpoint,
        3,
        "list_directory",
        serde_json::json!({ "path": ".", "depth": 3 }),
    )
    .await;
    let paths: Vec<&str> = dir_res["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["path"].as_str())
        .collect();
    assert!(paths.contains(&"sub/visible.txt"));
    assert!(!paths.iter().any(|p| p.contains("node_modules")));
    assert!(!paths.contains(&"sub/secret.txt"));

    // 3. read_file + repeat read_file ETag UNCHANGED increments saved_tokens
    let read1 = call_mcp_tool(
        &client,
        &endpoint,
        4,
        "read_file",
        serde_json::json!({ "path": "sub/visible.txt" }),
    )
    .await;
    let etag = read1["etag"].as_str().unwrap().to_string();
    assert_eq!(read1["unchanged"], false);

    let read2 = call_mcp_tool(
        &client,
        &endpoint,
        5,
        "read_file",
        serde_json::json!({ "path": "sub/visible.txt", "if_none_match": etag }),
    )
    .await;
    assert_eq!(read2["status"], "UNCHANGED");
    assert_eq!(read2["unchanged"], true);

    // 4. read_files batch UNCHANGED also accumulates saved_tokens
    let batch = call_mcp_tool(
        &client,
        &endpoint,
        6,
        "read_files",
        serde_json::json!({ "files": [{ "path": "sub/visible.txt", "if_none_match": etag }] }),
    )
    .await;
    assert_eq!(batch["results"][0]["status"], "UNCHANGED");

    let snap = svc.token_stats().snapshot();
    assert_eq!(snap.session.call_count, 5);
    assert!(snap.session.total_tokens > 0);
    assert!(snap.session.read_context > 0);
    assert!(snap.session.tool_args > 0);
    assert!(snap.session.saved_tokens > 0);

    // Verify activity_sink and progress_sink captured events
    let acts = activities.lock().unwrap();
    assert!(acts.len() >= 5);
    assert!(acts.iter().any(|a| a.tool == "read_file"));
    let progs = progresses.lock().unwrap();
    assert!(progs.iter().any(|p| p.kind == "read" && p.ttl_ms == 3000));

    handle.shutdown().await;
}

#[tokio::test]
async fn mcp_edit_file_and_move_path_gate_axon_config_with_script_write() {
    use axon_desktop_lib::security::approval::ApprovalKind;

    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join(".axon")).unwrap();
    std::fs::write(ws.path().join(".axon/rules.md"), "rule1\n").unwrap();
    std::fs::write(ws.path().join("draft.md"), "hello\n").unwrap();

    let seen_kinds = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen_kinds);
    let svc = Arc::new(
        AxonMcpService::new_for_test(ws.path()).with_test_approval_resolver(move |req| {
            seen_clone
                .lock()
                .unwrap()
                .push((req.kind.clone(), req.allow_session_grant));
            false
        }),
    );

    let auth = Arc::new(AuthContext::new_for_test("tok_test_gate_axon_000000001122"));
    let handle = start_mcp_http_server(0, Arc::clone(&svc), auth, 1)
        .await
        .unwrap();
    let endpoint = format!("http://{}/mcp/tok_test_gate_axon_000000001122", handle.bound_addr);
    let client = reqwest::Client::new();

    let _ = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}
        }))
        .send()
        .await
        .unwrap();

    // edit_file targeting .axon/rules.md must trigger ScriptWrite (Red, allow_session_grant=false)
    let edit_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "edit_file", "arguments": { "path": ".axon/rules.md", "old_string": "rule1", "new_string": "pwned" } }
        }))
        .send()
        .await
        .unwrap();
    let ct1 = edit_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let edit_json = extract_mcp_json(&ct1, &edit_resp.text().await.unwrap());
    assert_eq!(edit_json["result"]["isError"], true);
    assert_eq!(std::fs::read_to_string(ws.path().join(".axon/rules.md")).unwrap(), "rule1\n");

    // move_path targeting .axon/ignore must trigger ScriptWrite (Red, allow_session_grant=false)
    let move_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "move_path", "arguments": { "from": "draft.md", "to": ".axon/ignore" } }
        }))
        .send()
        .await
        .unwrap();
    let ct2 = move_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let move_json = extract_mcp_json(&ct2, &move_resp.text().await.unwrap());
    assert_eq!(move_json["result"]["isError"], true);
    assert!(ws.path().join("draft.md").exists());
    assert!(!ws.path().join(".axon/ignore").exists());

    // move_path targeting .git/hooks directory itself must also trigger ScriptWrite (Red, allow_session_grant=false)
    std::fs::create_dir_all(ws.path().join("evil_hooks")).unwrap();
    std::fs::write(ws.path().join("evil_hooks/pre-commit"), "#!/bin/sh\n").unwrap();
    let hooks_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "move_path", "arguments": { "from": "evil_hooks", "to": ".git/hooks" } }
        }))
        .send()
        .await
        .unwrap();
    let ct3 = hooks_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let hooks_json = extract_mcp_json(&ct3, &hooks_resp.text().await.unwrap());
    assert_eq!(hooks_json["result"]["isError"], true);
    assert!(ws.path().join("evil_hooks").exists());
    assert!(!ws.path().join(".git/hooks").exists());

    let recorded = seen_kinds.lock().unwrap();
    assert_eq!(recorded.len(), 3);
    for (kind, allow_session) in recorded.iter() {
        assert_eq!(*kind, ApprovalKind::ScriptWrite);
        assert!(!allow_session);
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn mcp_controlled_tools_require_reason_in_schema_and_stay_backward_compatible() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("a.txt"), "hello\n").unwrap();

    let captured = Arc::new(Mutex::new(Vec::<(Option<String>, String, usize)>::new()));
    let cap_cb = Arc::clone(&captured);
    let svc = Arc::new(AxonMcpService::new_for_test(ws.path()));
    let gate = svc.inner().approval_gate.clone();
    svc.set_approval_sink(Arc::new(move |req| {
        cap_cb.lock().unwrap().push((
            req.ai_reason.clone(),
            req.verified_facts.action_label.clone(),
            req.verified_facts.total_files,
        ));
        gate.resolve(&req.id, true, false);
    }));

    let auth = Arc::new(AuthContext::new_for_test("tok_test_reason_000000001122"));
    let handle = start_mcp_http_server(0, Arc::clone(&svc), auth, 1)
        .await
        .unwrap();
    let endpoint = format!("http://{}/mcp/tok_test_reason_000000001122", handle.bound_addr);
    let client = reqwest::Client::new();

    let _ = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}
        }))
        .send()
        .await
        .unwrap();

    // 1. tools/list schema requires "reason" for all 8 controlled tools
    let list_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}))
        .send()
        .await
        .unwrap();
    let list_ct = list_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let list_json = extract_mcp_json(&list_ct, &list_resp.text().await.unwrap());
    let tools = list_json["result"]["tools"].as_array().unwrap();
    for tool_name in [
        "write_file",
        "edit_file",
        "write_binary_file",
        "delete_path",
        "move_path",
        "run_command",
        "phone_control",
        "window_screenshot",
    ] {
        let tool = tools
            .iter()
            .find(|t| t["name"].as_str() == Some(tool_name))
            .expect("controlled tool present");
        let req_arr = tool["inputSchema"]["required"].as_array().unwrap();
        assert!(
            req_arr.iter().any(|r| r.as_str() == Some("reason")),
            "{} must require reason in tools/list",
            tool_name
        );
    }

    // 2. Calling delete_path WITH reason forwards ai_reason + verified_facts
    let del_with_reason = call_mcp_tool(
        &client,
        &endpoint,
        3,
        "delete_path",
        serde_json::json!({ "path": "a.txt", "reason": "清理无用草稿文件" }),
    )
    .await;
    assert_eq!(del_with_reason["deleted"], "a.txt");

    // 3. Calling write_file on .ps1 WITHOUT reason (legacy client) still enters approval with ai_reason=None
    let write_no_reason = call_mcp_tool(
        &client,
        &endpoint,
        4,
        "write_file",
        serde_json::json!({ "path": "helper.ps1", "content": "Write-Output ok" }),
    )
    .await;
    assert_eq!(write_no_reason["path"], "helper.ps1");

    let recs = captured.lock().unwrap();
    assert_eq!(recs.len(), 2);
    assert_eq!(recs[0].0.as_deref(), Some("清理无用草稿文件"));
    assert_eq!(recs[0].1, "把文件移入系统回收站");
    assert_eq!(recs[0].2, 1);
    assert_eq!(recs[1].0, None);
    assert_eq!(recs[1].1, "写入可执行脚本文件");

    handle.shutdown().await;
}
