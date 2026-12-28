//! The page of the app: `src/ui.html`, or a smaller copy of it for a release.
fn main() {
    let page = std::env::var("TITIP_PAGE").unwrap_or_else(|_| format!("{}/src/ui.html", std::env::var("CARGO_MANIFEST_DIR").unwrap()));
    println!("cargo:rerun-if-env-changed=TITIP_PAGE");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-env=TITIP_PAGE={page}");
    #[cfg(windows)]
    winresource::WindowsResource::new().set_icon("../assets/Titip.ico").set("ProductName", "Titip").set("FileDescription", "Titip")
        .compile().expect("the icon");
}
