fn main() {
    slint_build::compile("ui/app.slint").unwrap();
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rustc-link-arg-bins=app.res");
    }
}
