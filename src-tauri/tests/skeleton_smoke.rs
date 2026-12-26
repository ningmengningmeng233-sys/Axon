#[test]
fn skeleton_conf_windows_assets_and_error_contract() {
    let conf: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tauri.conf.json")).unwrap()
    ).unwrap();
    let conf_version = conf["version"].as_str().unwrap();
    let resolved_version = if conf_version == "../package.json" {
        let pkg: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../package.json")).unwrap()
        ).unwrap();
        pkg["version"].as_str().unwrap().to_string()
    } else {
        conf_version.to_string()
    };
    assert_eq!(conf["productName"], "Axon");
    assert_eq!(conf["identifier"], "com.axon.desktop");
    assert_eq!(resolved_version, env!("CARGO_PKG_VERSION"));

    let pub_conf: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tauri.public.conf.json")).unwrap()
    ).unwrap();
    assert_eq!(pub_conf["build"]["frontendDist"], "../dist-public");

    let labels: Vec<&str> = conf["app"]["windows"].as_array().unwrap()
        .iter().map(|w| w["label"].as_str().unwrap()).collect();
    assert_eq!(labels, vec!["ball", "main", "approve", "dashboard", "edge-dock", "ball-menu"]);

    let titles: Vec<&str> = conf["app"]["windows"].as_array().unwrap()
        .iter().map(|w| w["title"].as_str().unwrap()).collect();
    assert_eq!(
        titles,
        vec![
            "智枢 · 悬浮球",
            "智枢",
            "智枢 · 安全审批",
            "智枢 · 使用仪表板",
            "智枢 · 侧边停靠",
            "智枢 · 快捷菜单"
        ]
    );

    let main_win = conf["app"]["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["label"] == "main")
        .unwrap();
    assert_eq!(main_win["decorations"], false);
    assert_eq!(main_win["transparent"], true);
    assert_eq!(main_win["width"], 360);
    assert_eq!(main_win["height"], 616);
    assert_eq!(main_win["minWidth"], 240);
    assert_eq!(main_win["minHeight"], 140);

    let dash_win = conf["app"]["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["label"] == "dashboard")
        .unwrap();
    assert_eq!(dash_win["width"], 1140);
    assert_eq!(dash_win["height"], 760);
    assert_eq!(dash_win["minWidth"], 780);
    assert_eq!(dash_win["minHeight"], 540);

    let dock_win = conf["app"]["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["label"] == "edge-dock")
        .unwrap();
    assert_eq!(dock_win["width"], 32);
    assert_eq!(dock_win["height"], 224);
    assert_eq!(dock_win["alwaysOnTop"], true);
    assert_eq!(dock_win["skipTaskbar"], true);

    let cargo_toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    assert!(!cargo_toml.contains("native-tls"));
    assert!(cargo_toml.contains("rustls"));

    for rel in ["icons/32x32.png", "icons/128x128.png", "icons/128x128@2x.png", "icons/icon.ico"] {
        let meta = std::fs::metadata(format!("{}/{}", env!("CARGO_MANIFEST_DIR"), rel)).unwrap();
        assert!(meta.len() > 64, "asset {} must be non-empty", rel);
    }

    let err = axon_desktop_lib::AppError::Config("bad port".into());
    assert!(err.to_string().contains("bad port"));
}
