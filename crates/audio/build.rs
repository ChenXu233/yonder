//! Builds the jitter buffer (WebRTC NetEq) and its C bridge.
use std::path::Path;

fn main() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.join("../../vendor/webrtc_neteq");
    let bridge = manifest.join("src/neteq_bridge.cc");
    println!("cargo:rerun-if-changed={}", root.display());
    println!("cargo:rerun-if-changed={}", bridge.display());
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").expect("Cargo target OS");
    let windows = target_os == "windows";
    let sources = std::fs::read_to_string(root.join("sources.txt")).expect("NetEq source manifest");
    let mut cpp = cc::Build::new();
    let mut c = cc::Build::new();
    for build in [&mut cpp, &mut c] {
        build
            .opt_level(3)
            .include(&root)
            .define("NDEBUG", None)
            .define("RTC_DISABLE_LOGGING", None)
            .define("RTC_DISABLE_TRACE_EVENTS", None)
            .define("WEBRTC_APM_DEBUG_DUMP", "0")
            .define("WEBRTC_OPUS_SUPPORT_120MS_PTIME", "1")
            .warnings(false);
        if windows {
            build
                .define("WEBRTC_WIN", None)
                .define("NOMINMAX", None)
                .define("WIN32_LEAN_AND_MEAN", None);
        } else {
            // Not built outside Windows yet; these are the library's own
            // switches for the other systems.
            build.define("WEBRTC_POSIX", None);
            match target_os.as_str() {
                "linux" => build.define("WEBRTC_LINUX", None),
                "android" => build.define("WEBRTC_LINUX", None).define("WEBRTC_ANDROID", None),
                "macos" => build.define("WEBRTC_MAC", None),
                "ios" => build.define("WEBRTC_MAC", None).define("WEBRTC_IOS", None),
                _ => build,
            };
        }
    }
    cpp.cpp(true).std("c++17");
    if windows {
        cpp.flag_if_supported("/EHsc")
            .flag_if_supported("/Zc:__cplusplus");
    }
    cpp.file(&bridge);
    for source in sources
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        if source.ends_with(".cc") {
            cpp.file(root.join(source));
        } else if source.ends_with(".c") {
            c.file(root.join(source));
        }
    }
    cpp.compile("farwing_neteq");
    c.compile("farwing_neteq_dsp");
    if windows {
        println!("cargo:rustc-link-lib=winmm");
        println!("cargo:rustc-link-lib=ws2_32");
    }
}
