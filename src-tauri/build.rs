fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/32x32.png");
    println!("cargo:rerun-if-changed=icons/128x128.png");
    println!("cargo:rerun-if-changed=icons/128x128@2x.png");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-changed=capabilities/default.json");
    println!("cargo:rerun-if-changed=capabilities/approve.json");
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
