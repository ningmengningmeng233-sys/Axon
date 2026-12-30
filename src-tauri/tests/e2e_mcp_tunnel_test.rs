use axon_desktop_lib::hub::DroppedFileItem;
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
            .expect("SSE stream must contain at least one JSON-RPC result/error data frame")
    } else {
        serde_json::from_str(body).expect("application/json response must be valid JSON-RPC")
    }
}

#[tokio::test]
async fn e2e_local_mcp_13_tools_sse_keepalive_and_manage_job() {
    let ws = tempfile::tempdir().unwrap();
    let svc = Arc::new(
        AxonMcpService::new_for_test(ws.path()).with_test_approval_resolver(|_req| true),
    );
    let dropped_store = Arc::new(Mutex::new(vec![DroppedFileItem {
        path: ws.path().join("demo.png").display().to_string(),
        name: "demo.png".to_string(),
        is_image: true,
        size_bytes: 1234,
        dropped_at_ms: 1_700_000_000_000,
    }]));
    svc.set_dropped_files(Arc::clone(&dropped_store));
    let auth = Arc::new(AuthContext::new_for_test(
        "tok_test_e2e_000000000000005566",
    ));
    let handle = start_mcp_http_server(0, svc, auth, 1).await.unwrap();
    let base = format!("http://{}", handle.bound_addr);
    let endpoint = format!("{}/mcp/tok_test_e2e_000000000000005566", base);
    let client = reqwest::Client::new();

    assert_eq!(
        client
            .get(format!("{}/health", base))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "ok"
    );

    // 1. initialize
    let init_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"e2e","version":"1"}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(init_resp.status(), 200);

    // 2. tools/list == 16 (includes get_dropped_files & phone_adb_status)
    let list_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}))
        .send()
        .await
        .unwrap();
    assert_eq!(list_resp.status(), 200);
    let list_ct = list_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let list_body = list_resp.text().await.unwrap();
    let list_json = extract_mcp_json(&list_ct, &list_body);
    let tools_arr = list_json["result"]["tools"].as_array().unwrap();
    assert_eq!(tools_arr.len(), 31);
    assert!(tools_arr.iter().any(|t| t["name"] == "get_dropped_files"));
    assert!(tools_arr.iter().any(|t| t["name"] == "phone_adb_status"));
    assert!(tools_arr.iter().any(|t| t["name"] == "read_dropped_file"));
    assert!(tools_arr.iter().any(|t| t["name"] == "phone_screen"));
    assert!(tools_arr.iter().any(|t| t["name"] == "phone_control"));
    assert!(tools_arr.iter().any(|t| t["name"] == "window_screenshot"));
    assert!(tools_arr.iter().any(|t| t["name"] == "gemini_dispatch"));
    assert!(tools_arr.iter().any(|t| t["name"] == "worktree_sandbox"));

    // 2b. tools/call get_dropped_files
    let drop_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc":"2.0","id":21,"method":"tools/call",
            "params":{"name":"get_dropped_files","arguments":{}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(drop_resp.status(), 200);
    let drop_ct = drop_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let drop_body = drop_resp.text().await.unwrap();
    let drop_json = extract_mcp_json(&drop_ct, &drop_body);
    let drop_val: serde_json::Value =
        serde_json::from_str(drop_json["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(drop_val["count"], 1);
    assert_eq!(drop_val["dropped_files"][0]["name"], "demo.png");

    // 2c. tools/call phone_adb_status
    let adb_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc":"2.0","id":22,"method":"tools/call",
            "params":{"name":"phone_adb_status","arguments":{}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(adb_resp.status(), 200);
    let adb_ct = adb_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let adb_body = adb_resp.text().await.unwrap();
    let adb_json = extract_mcp_json(&adb_ct, &adb_body);
    let adb_val: serde_json::Value =
        serde_json::from_str(adb_json["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(adb_val.get("adb_installed").and_then(|v| v.as_bool()).is_some());
    assert!(adb_val.get("devices").and_then(|v| v.as_array()).is_some());
    assert!(adb_val.get("hint").and_then(|v| v.as_str()).is_some());

    // 3. run_command in background -> get job_id -> manage_job read & kill
    let cmd = if cfg!(windows) {
        "Write-Output 'e2e_job_started'; Start-Sleep -Seconds 30"
    } else {
        "echo e2e_job_started && sleep 30"
    };
    let call_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc":"2.0","id":3,"method":"tools/call",
            "params":{"name":"run_command","arguments":{"command":cmd,"background":true}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(call_resp.status(), 200);
    let call_ct = call_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let call_body = call_resp.text().await.unwrap();
    let call_json = extract_mcp_json(&call_ct, &call_body);
    let inner_text = call_json["result"]["content"][0]["text"]
        .as_str()
        .expect("tool content text");
    let inner_val: serde_json::Value = serde_json::from_str(inner_text).unwrap();
    let job_id = inner_val["job_id"].as_str().expect("job_id").to_string();

    tokio::time::sleep(std::time::Duration::from_millis(700)).await;

    // 4. manage_job(read)
    let read_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc":"2.0","id":4,"method":"tools/call",
            "params":{"name":"manage_job","arguments":{"action":"read","job_id":job_id}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(read_resp.status(), 200);
    let read_ct = read_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let read_body = read_resp.text().await.unwrap();
    let read_json = extract_mcp_json(&read_ct, &read_body);
    assert!(read_json.to_string().contains("running"));

    // 5. manage_job(kill)
    let kill_resp = client
        .post(&endpoint)
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc":"2.0","id":5,"method":"tools/call",
            "params":{"name":"manage_job","arguments":{"action":"kill","job_id":job_id}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(kill_resp.status(), 200);
    let kill_ct = kill_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let kill_body = kill_resp.text().await.unwrap();
    let kill_json = extract_mcp_json(&kill_ct, &kill_body);
    assert!(kill_json.to_string().contains("\"killed\": true") || kill_json.to_string().contains("\\\"killed\\\": true"));

    handle.shutdown().await;
}
