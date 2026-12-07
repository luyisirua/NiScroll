fn main() {
    slint_build::compile("ui/app.slint").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // 预编译的 Windows 图标资源，由 resources/app.rc 生成
        println!("cargo:rustc-link-arg-bins=resources/app.res");
        println!("cargo:rerun-if-changed=resources/app.res");
    }
}
