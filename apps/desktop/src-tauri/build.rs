fn main() {
    println!("cargo:rerun-if-changed=../../../assets/brand/rallysmith-icon.png");
    println!("cargo:rerun-if-changed=../../../assets/brand/rallysmith-icon.ico");
    tauri_build::build();
}
