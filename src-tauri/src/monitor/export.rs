use crate::config::{CurrencyCode, UsagePeriodKey};
use crate::monitor::{MonitorSnapshot, PeriodMonitorStats};
use serde::Serialize;

const UTF8_BOM: &str = "\u{FEFF}";

fn csv_escape(value: &str) -> String {
    let trimmed_start = value.trim_start();
    let formula_safe = if trimmed_start.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{}", value)
    } else {
        value.to_string()
    };
    if formula_safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", formula_safe.replace('"', "\"\""))
    } else {
        formula_safe
    }
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn period_label_zh(period: UsagePeriodKey) -> &'static str {
    match period {
        UsagePeriodKey::Today => "今日",
        UsagePeriodKey::Week => "本周",
        UsagePeriodKey::Last7d => "近 7 天",
        UsagePeriodKey::Month => "本月",
        UsagePeriodKey::Last30d => "近 30 天",
        UsagePeriodKey::All => "全部历史",
    }
}

fn format_money(cost_usd: f64, currency: CurrencyCode, usd_to_cny: f64) -> String {
    match currency {
        CurrencyCode::CNY => format!("¥{:.2}", cost_usd * usd_to_cny),
        CurrencyCode::USD => format!("${:.2}", cost_usd),
    }
}

fn format_tokens_human(tokens: u64) -> String {
    if tokens >= 1_000_000_000 {
        format!("{:.2}B", tokens as f64 / 1_000_000_000.0)
    } else if tokens >= 1_000_000 {
        format!("{:.2}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

fn get_period_stats<'a>(
    snapshot: &'a MonitorSnapshot,
    period: UsagePeriodKey,
) -> PeriodMonitorStats {
    snapshot
        .periods
        .get(period.as_str())
        .cloned()
        .unwrap_or_else(|| PeriodMonitorStats::empty(period))
}

pub fn format_usage_csv(snapshot: &MonitorSnapshot, period: UsagePeriodKey) -> String {
    let stats = get_period_stats(snapshot, period);
    let rate = snapshot.usd_to_cny.max(0.1);
    let mut lines: Vec<String> = Vec::new();
    lines.push(
        "section,period,name,provider,total_tokens,input_tokens,output_tokens,cache_read_tokens,reasoning_tokens,cost_usd,cost_cny,messages"
            .to_string(),
    );

    lines.push(format!(
        "summary,{},total,all,{},{},{},{},{},{:.4},{:.4},{}",
        period.as_str(),
        stats.total_tokens,
        stats.input_tokens,
        stats.output_tokens,
        stats.cache_read_tokens,
        stats.reasoning_tokens,
        stats.cost_usd,
        stats.cost_usd * rate,
        stats.message_count
    ));

    for c in &stats.clients {
        lines.push(format!(
            "client,{},{},{},{},{},{},{},{},{:.4},{:.4},{}",
            period.as_str(),
            csv_escape(&c.label),
            csv_escape(&c.source),
            c.total_tokens,
            c.input_tokens,
            c.output_tokens,
            c.cache_read_tokens,
            c.reasoning_tokens,
            c.cost_usd,
            c.cost_usd * rate,
            c.message_count
        ));
    }

    for m in &stats.models {
        lines.push(format!(
            "model,{},{},{},{},{},{},{},{},{:.4},{:.4},{}",
            period.as_str(),
            csv_escape(&m.model),
            csv_escape(&m.provider),
            m.total_tokens,
            m.input_tokens,
            m.output_tokens,
            m.cache_read_tokens,
            m.reasoning_tokens,
            m.cost_usd,
            m.cost_usd * rate,
            m.message_count
        ));
    }

    for day in &snapshot.daily_history {
        lines.push(format!(
            "daily,{},{},all,{},{},{},{},0,{:.4},{:.4},{}",
            period.as_str(),
            csv_escape(&day.date),
            day.total_tokens,
            day.input_tokens,
            day.output_tokens,
            day.cache_read_tokens,
            day.cost_usd,
            day.cost_usd * rate,
            day.message_count
        ));
    }

    format!("{}{}\r\n", UTF8_BOM, lines.join("\r\n"))
}

#[derive(Serialize)]
struct ExportJsonEnvelope<'a> {
    app: &'static str,
    period: UsagePeriodKey,
    currency: CurrencyCode,
    usd_to_cny: f64,
    last_scan_ms: u64,
    summary: PeriodMonitorStats,
    kpis: &'a crate::monitor::MonitorSummaryKpis,
    daily_history: &'a [crate::monitor::DailyUsageBucket],
}

pub fn format_usage_json(snapshot: &MonitorSnapshot, period: UsagePeriodKey) -> String {
    let payload = ExportJsonEnvelope {
        app: "LingoHub",
        period,
        currency: snapshot.currency,
        usd_to_cny: snapshot.usd_to_cny,
        last_scan_ms: snapshot.last_scan_ms,
        summary: get_period_stats(snapshot, period),
        kpis: &snapshot.kpis,
        daily_history: &snapshot.daily_history,
    };
    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

pub fn format_usage_html(snapshot: &MonitorSnapshot, period: UsagePeriodKey) -> String {
    let stats = get_period_stats(snapshot, period);
    let rate = snapshot.usd_to_cny.max(0.1);
    let total_cost_str = format_money(stats.cost_usd, snapshot.currency, rate);
    let cache_pct = (stats.cache_hit_ratio * 100.0).clamp(0.0, 100.0);

    let max_client_tok = stats
        .clients
        .iter()
        .map(|c| c.total_tokens)
        .max()
        .unwrap_or(1)
        .max(1);
    let mut client_rows = String::new();
    for c in &stats.clients {
        let bar_pct = ((c.total_tokens as f64 / max_client_tok as f64) * 100.0).clamp(2.0, 100.0);
        client_rows.push_str(&format!(
            "<tr><td><strong>{}</strong><div class=\"bar\"><span style=\"width:{:.1}%\"></span></div></td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
            html_escape(&c.label),
            bar_pct,
            format_tokens_human(c.total_tokens),
            format_money(c.cost_usd, snapshot.currency, rate),
            c.message_count
        ));
    }
    if client_rows.is_empty() {
        client_rows.push_str("<tr><td colspan=\"4\" class=\"empty\">该周期暂无 AI 工具消耗记录</td></tr>");
    }

    let mut model_rows = String::new();
    for m in stats.models.iter().take(40) {
        model_rows.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
            html_escape(&m.model),
            html_escape(&m.provider),
            format_tokens_human(m.total_tokens),
            format_money(m.cost_usd, snapshot.currency, rate),
            m.message_count
        ));
    }
    if model_rows.is_empty() {
        model_rows.push_str("<tr><td colspan=\"5\" class=\"empty\">该周期暂无模型调用明细</td></tr>");
    }

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>智枢 AI 消耗账单 · {period_zh}</title>
<style>
  :root {{ --bg:#0d1017; --card:#161b26; --border:rgba(255,255,255,.09); --text:#eef2ff; --muted:#8e9ab5; --accent:#58a6ff; --green:#3fb950; }}
  * {{ box-sizing:border-box; }}
  body {{ margin:0; padding:32px; background:radial-gradient(circle at 20% 0%,#1a2235,#0d1017 65%); color:var(--text); font:14px/1.6 -apple-system,BlinkMacSystemFont,"Segoe UI","Microsoft YaHei",sans-serif; }}
  .wrap {{ max-width:960px; margin:0 auto; }}
  header {{ display:flex; justify-content:space-between; align-items:flex-end; margin-bottom:24px; border-bottom:1px solid var(--border); padding-bottom:16px; }}
  h1 {{ margin:0; font-size:22px; font-weight:600; }}
  .sub {{ color:var(--muted); font-size:12px; }}
  .kpis {{ display:grid; grid-template-columns:repeat(4,1fr); gap:12px; margin-bottom:24px; }}
  .kpi {{ background:var(--card); border:1px solid var(--border); border-radius:12px; padding:14px 16px; }}
  .kpi .lbl {{ color:var(--muted); font-size:12px; }}
  .kpi .val {{ font-size:22px; font-weight:700; margin-top:4px; }}
  .card {{ background:var(--card); border:1px solid var(--border); border-radius:14px; padding:18px 20px; margin-bottom:20px; }}
  .card h2 {{ margin:0 0 12px; font-size:15px; font-weight:600; }}
  table {{ width:100%; border-collapse:collapse; font-size:13px; }}
  th,td {{ padding:8px 10px; border-bottom:1px solid var(--border); text-align:left; }}
  th {{ color:var(--muted); font-weight:500; font-size:12px; }}
  td.num,th.num {{ text-align:right; font-variant-numeric:tabular-nums; }}
  .bar {{ height:4px; background:rgba(255,255,255,.08); border-radius:99px; margin-top:5px; overflow:hidden; }}
  .bar span {{ display:block; height:100%; background:linear-gradient(90deg,var(--accent),var(--green)); border-radius:99px; }}
  code {{ font-family:ui-monospace,Consolas,monospace; font-size:12px; color:#c8d8ff; }}
  .empty {{ text-align:center; color:var(--muted); padding:20px; }}
  footer {{ text-align:center; color:var(--muted); font-size:12px; margin-top:24px; }}
</style>
</head>
<body>
<div class="wrap">
  <header>
    <div>
      <h1>智枢 · AI 消耗账单报告</h1>
      <div class="sub">统计周期：{period_zh} · 汇率 1 USD = {rate:.2} CNY</div>
    </div>
    <div class="sub">活跃天数 {active_days} 天 · 连续打卡 {streak} 天</div>
  </header>
  <section class="kpis">
    <div class="kpi"><div class="lbl">总 Token 消耗</div><div class="val">{total_tokens}</div></div>
    <div class="kpi"><div class="lbl">预估费用</div><div class="val">{total_cost}</div></div>
    <div class="kpi"><div class="lbl">缓存命中率</div><div class="val">{cache_pct:.1}%</div></div>
    <div class="kpi"><div class="lbl">总对话/消息数</div><div class="val">{messages}</div></div>
  </section>
  <section class="card">
    <h2>按 AI 工具拆解</h2>
    <table>
      <thead><tr><th>工具</th><th class="num">Tokens</th><th class="num">费用</th><th class="num">消息数</th></tr></thead>
      <tbody>{client_rows}</tbody>
    </table>
  </section>
  <section class="card">
    <h2>按模型拆解 (Top 40)</h2>
    <table>
      <thead><tr><th>模型</th><th>厂商</th><th class="num">Tokens</th><th class="num">费用</th><th class="num">消息数</th></tr></thead>
      <tbody>{model_rows}</tbody>
    </table>
  </section>
  <footer>由 智枢 (LingoHub) 本地生成 · 仅包含用量统计，不含任何密钥或对话内容</footer>
</div>
</body>
</html>
"#,
        period_zh = period_label_zh(period),
        rate = rate,
        active_days = snapshot.kpis.active_days,
        streak = snapshot.kpis.current_streak,
        total_tokens = format_tokens_human(stats.total_tokens),
        total_cost = total_cost_str,
        cache_pct = cache_pct,
        messages = stats.message_count,
        client_rows = client_rows,
        model_rows = model_rows,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::{ClientUsageItem, ModelUsageItem};

    #[test]
    fn formats_csv_json_and_html_usage_reports_cleanly() {
        let mut snap = MonitorSnapshot::empty(CurrencyCode::CNY);
        snap.usd_to_cny = 7.25;
        snap.kpis.active_days = 12;
        snap.kpis.current_streak = 5;
        let model = ModelUsageItem {
            model: "claude-sonnet-4".into(),
            provider: "anthropic".into(),
            client_id: "claude".into(),
            input_tokens: 1000,
            output_tokens: 500,
            cache_read_tokens: 8500,
            reasoning_tokens: 0,
            total_tokens: 10000,
            cost_usd: 1.2,
            message_count: 4,
            ms_per_1k_tokens: Some(42.5),
        };
        let client = ClientUsageItem {
            id: "claude".into(),
            label: "Claude Code, Pro".into(),
            input_tokens: 1000,
            output_tokens: 500,
            cache_read_tokens: 8500,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 10000,
            cost_usd: 1.2,
            message_count: 4,
            ms_per_1k_tokens: Some(42.5),
            source: "tokscale".into(),
            models: vec![model.clone()],
        };
        let stats = PeriodMonitorStats {
            period: UsagePeriodKey::Today,
            total_tokens: 10000,
            input_tokens: 1000,
            output_tokens: 500,
            cache_read_tokens: 8500,
            reasoning_tokens: 0,
            cost_usd: 1.2,
            message_count: 4,
            cache_hit_ratio: 0.85,
            clients: vec![client],
            models: vec![model],
            projects: Vec::new(),
        };
        snap.periods.insert("today".into(), stats);

        let csv = format_usage_csv(&snap, UsagePeriodKey::Today);
        assert!(csv.starts_with(UTF8_BOM));
        assert!(csv.contains("\"Claude Code, Pro\""));
        assert!(csv.contains("claude-sonnet-4"));

        let json_str = format_usage_json(&snap, UsagePeriodKey::Today);
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed["app"], "LingoHub");
        assert_eq!(parsed["summary"]["total_tokens"], 10000);

        let html = format_usage_html(&snap, UsagePeriodKey::Today);
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("Claude Code, Pro"));
        assert!(html.contains("¥8.70"));
    }
}
