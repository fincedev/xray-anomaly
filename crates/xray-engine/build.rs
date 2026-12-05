fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    const ICON_PATH: &str = "../../src/xrEngine/stalker_cs.ico";
    const ENGINE_NAME: &str = "X-Ray Anomaly Engine";
    println!("cargo:rerun-if-changed={ICON_PATH}");
    println!("cargo:rerun-if-changed=build.rs");

    winresource::WindowsResource::new()
        .set("FileDescription", ENGINE_NAME)
        .set("ProductName", ENGINE_NAME)
        .set("OriginalFilename", "xray-engine.exe")
        .set_icon(ICON_PATH)
        .compile_for("xray-engine")
        .expect("compile Windows executable resources");
}
