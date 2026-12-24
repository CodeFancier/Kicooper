fn main() {
    // Package the exact extension sources shipped with this version of the
    // desktop bridge. Installation remains a separate, explicit IDE action.
    println!("cargo:rerun-if-changed=../../kiro-extension");
    println!("cargo:rerun-if-changed=../../LICENSE");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let status = std::process::Command::new("node")
        .arg("../../kiro-extension/package.js")
        .arg(out.join("kicooper-kiro.vsix"))
        .status()
        .expect("Node.js is required to package the Kiro extension");
    assert!(status.success(), "Could not package the Kiro extension");
    // The generated include_bytes! calls only track assets from the previous build.
    // Also watch for new files when embedding the frontend in the executable.
    if !tauri_build::is_dev() {
        println!("cargo:rerun-if-changed=../dist");
    }
    tauri_build::build()
}
