#[test]
fn skeleton_conf_windows_assets_and_error_contract() {
    let conf: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tauri.conf.json")).unwrap()
    ).unwrap();
    let labels: Vec<&str> = conf["app"]["windows"].as_array().unwrap()
        .iter().map(|w| w["label"].as_str().unwrap()).collect();
    assert_eq!(labels, vec!["ball", "main", "approve", "dashboard", "edge-dock"]);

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
    assert_eq!(dash_win["width"], 960);
    assert_eq!(dash_win["height"], 680);
    assert_eq!(dash_win["minWidth"], 720);
    assert_eq!(dash_win["minHeight"], 520);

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

    for rel in ["assets/skin-glass.png", "assets/skin-light.png", "assets/skin-bridge.svg", "icons/icon.ico"] {
        let meta = std::fs::metadata(format!("{}/{}", env!("CARGO_MANIFEST_DIR"), rel)).unwrap();
        assert!(meta.len() > 64, "asset {} must be non-empty", rel);
    }

    let err = lingoball_v2_lib::AppError::Config("bad port".into());
    assert!(err.to_string().contains("bad port"));
}
