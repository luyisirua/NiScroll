fn main() {
    slint_build::compile("ui/app.slint").unwrap();
    // 预编译的 Windows 图标资源，由 resources/app.rc 生成
    println!("cargo:rustc-link-arg-bins=resources/app.res");
    println!("cargo:rerun-if-changed=resources/app.res");
}
