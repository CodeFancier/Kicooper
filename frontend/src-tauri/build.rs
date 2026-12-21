fn main() {
    // The generated include_bytes! calls only track assets from the previous build.
    // Also watch for new files when embedding the frontend in the executable.
    if !tauri_build::is_dev() {
        println!("cargo:rerun-if-changed=../dist");
    }
    tauri_build::build()
}
