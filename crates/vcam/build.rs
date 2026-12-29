fn main() {
    let native = "../../native";
    println!("cargo:rerun-if-changed={native}/src");
    println!("cargo:rerun-if-changed={native}/CMakeLists.txt");
    println!("cargo:rerun-if-changed={native}/cmake");
    let out = cmake::Config::new(native).profile("Release").build_target("replay_native").build();
    let b = out.join("build");
    for dir in [b.join("Release"), b.join("third_party/libyuv/Release")] {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    for lib in ["replay_native", "softcam_core", "yuv"] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    for lib in ["winmm", "advapi32", "user32"] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
