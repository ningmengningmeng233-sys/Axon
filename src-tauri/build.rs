fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/32x32.png");
    println!("cargo:rerun-if-changed=icons/128x128.png");
    println!("cargo:rerun-if-changed=icons/128x128@2x.png");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-changed=capabilities/default.json");
    println!("cargo:rerun-if-changed=capabilities/approve.json");
    println!("cargo:rerun-if-env-changed=AXON_BUILD_EDITION");

    let resolved_edition = if std::env::var_os("CARGO_FEATURE_PERSONAL_GATEWAYS").is_some() {
        "full"
    } else {
        match std::env::var("AXON_BUILD_EDITION")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("lite") => "lite",
            Some("full") => "full",
            _ => {
                if std::env::var_os("CARGO_FEATURE_AGENT_RULES").is_some()
                    && std::env::var_os("CARGO_FEATURE_MULTI_INSTANCE").is_some()
                {
                    "full"
                } else {
                    "lite"
                }
            }
        }
    };
    println!("cargo:rustc-env=AXON_RESOLVED_EDITION={}", resolved_edition);

    tauri_build::build();
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        if let Ok(out_dir) = std::env::var("OUT_DIR") {
            let res_lib = std::path::Path::new(&out_dir).join("resource.lib");
            if res_lib.is_file() {
                println!("cargo:rustc-link-search=native={}", out_dir);
                println!("cargo:rustc-link-arg-tests={}", res_lib.display());
            }
        }
    }
}
