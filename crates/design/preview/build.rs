fn main() {
    let dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(dir.join("frame.rs"), design_codegen::FRAME).unwrap();
}
