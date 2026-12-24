use super::{error_status, LimitProviderStatus};
use crate::infra::http::build_http_client_lenient;
use serde_json::Value;
use std::time::Duration;

pub(super) const LIMIT_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn build_http_client_with_timeouts(
    proxy_url: Option<&str>,
    connect_timeout: Duration,
    total_timeout: Duration,
) -> reqwest::Client {
    build_http_client_lenient(proxy_url, connect_timeout, total_timeout)
}

pub(super) fn build_http_client(proxy_url: Option<&str>) -> reqwest::Client {
    build_http_client_with_timeouts(proxy_url, Duration::from_secs(6), LIMIT_TIMEOUT)
}

pub(super) fn build_short_http_client(proxy_url: Option<&str>) -> reqwest::Client {
    build_http_client_with_timeouts(proxy_url, Duration::from_secs(2), Duration::from_secs(3))
}


#[inline(never)]
pub(super) fn bearer_get(client: &reqwest::Client, url: &str, key: &str) -> reqwest::RequestBuilder {
    client
        .get(url)
        .header("Authorization", format!("Bearer {}", key))
        .header("Accept", "application/json")
}


pub(super) fn friendly_reqwest_error(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "请求超时，请检查当前网络或代理连接"
    } else if e.is_connect() {
        "无法连接到目标服务器，请检查网络或代理设置"
    } else if e.is_decode() || e.is_body() {
        "读取服务器返回数据时中断或格式异常"
    } else if e.is_request() {
        "构造网络请求失败，请检查接口地址配置"
    } else {
        "网络通信异常，请稍后重试"
    }
}

pub(super) fn friendly_parse_error_hint(raw: &str) -> &'static str {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("timeout") || lower.contains("timed out") {
        "读取响应超时，请稍后重试"
    } else if lower.contains("eof") || lower.contains("empty") {
        "服务器返回空内容或连接提前断开"
    } else {
        "服务器返回数据格式非预期，暂无法解析余额"
    }
}

#[inline(never)]
pub(super) async fn fetch_limit_response(
    req: reqwest::RequestBuilder,
    id: &str,
    label: &str,
    source: &str,
    net_hint: &str,
    status_hint: &str,
) -> Result<reqwest::Response, LimitProviderStatus> {
    let resp = req.send().await.map_err(|e| {
        error_status(
            id,
            label,
            source.to_string(),
            format!("{}（{}）", net_hint, friendly_reqwest_error(&e)),
        )
    })?;
    if !resp.status().is_success() {
        return Err(error_status(
            id,
            label,
            source.to_string(),
            format!("{}（接口返回状态码 {}）", status_hint, resp.status().as_u16()),
        ));
    }
    Ok(resp)
}

#[inline(never)]
pub(super) async fn fetch_limit_json(
    req: reqwest::RequestBuilder,
    id: &str,
    label: &str,
    source: &str,
    net_hint: &str,
    status_hint: &str,
) -> Result<Value, LimitProviderStatus> {
    let resp = fetch_limit_response(req, id, label, source, net_hint, status_hint).await?;
    crate::crypto_util::read_json_value(resp).await.map_err(|e| {
        error_status(
            id,
            label,
            source.to_string(),
            format!("暂时无法读取余额结果（{}）", friendly_parse_error_hint(&e)),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn build_http_client_bypasses_proxy_for_loopback_and_honors_none() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let active_addr = listener.local_addr().unwrap();

        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead_listener.local_addr().unwrap();
        drop(dead_listener);

        let srv = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = sock.read(&mut buf).await;
                    let body = "direct-ok";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let dead_proxy = format!("http://{}", dead_addr);
        let proxied_cli = build_http_client_with_timeouts(
            Some(&dead_proxy),
            Duration::from_millis(500),
            Duration::from_secs(2),
        );
        let resp1 = proxied_cli
            .get(format!("http://{}/ping", active_addr))
            .send()
            .await
            .expect("loopback must bypass configured proxy");
        assert_eq!(resp1.status().as_u16(), 200);
        assert_eq!(resp1.text().await.unwrap(), "direct-ok");

        let direct_cli = build_http_client_with_timeouts(
            None,
            Duration::from_millis(500),
            Duration::from_secs(2),
        );
        let resp2 = direct_cli
            .get(format!("http://{}/ping", active_addr))
            .send()
            .await
            .expect("no-proxy client must reach loopback");
        assert_eq!(resp2.status().as_u16(), 200);
        assert_eq!(resp2.text().await.unwrap(), "direct-ok");

        srv.abort();
    }
}
