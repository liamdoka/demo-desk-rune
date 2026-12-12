fn main() {
    println!("cargo:rerun-if-changed=src/import/vision.m");
    cc::Build::new()
        .file("src/import/vision.m")
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .compile("screenshot");
    for framework in ["Vision", "ImageIO", "CoreGraphics", "Foundation"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
