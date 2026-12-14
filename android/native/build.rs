//! cargo-apk packages NativeActivity without a Java classes.dex. Compile our
//! small Android editor alongside the native library, from source on every ABI.
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=java/RemoteEditor.java");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("android") {
        return;
    }
    for name in ["ANDROID_HOME", "ANDROID_SDK_ROOT", "JAVA_HOME"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let sdk = PathBuf::from(
        env::var_os("ANDROID_HOME")
            .or_else(|| env::var_os("ANDROID_SDK_ROOT"))
            .expect("Android SDK"),
    );
    let android = sdk.join("platforms/android-35/android.jar");
    let d8 = newest_d8(&sdk).expect("Android build-tools with lib/d8.jar");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let java = |tool: &str| {
        let bin = env::var_os("JAVA_HOME")
            .map(|dir| PathBuf::from(dir).join("bin").join(tool))
            .unwrap_or_else(|| tool.into());
        Command::new(bin)
    };
    let status = java("javac")
        .args(["-encoding", "UTF-8", "--release", "8", "-classpath"])
        .arg(&android)
        .arg("-d")
        .arg(&out)
        .arg("java/RemoteEditor.java")
        .status()
        .expect("run javac");
    assert!(
        status.success(),
        "compile Android editor (install Android SDK platform 35)"
    );
    let status = java("java")
        .arg("-cp")
        .arg(d8)
        .args(["com.android.tools.r8.D8", "--min-api", "28", "--lib"])
        .arg(android)
        .arg("--output")
        .arg(&out)
        .arg(out.join("cool/cnb/farwing/RemoteEditor.class"))
        .status()
        .expect("run D8");
    assert!(status.success(), "dex Android editor");
}

fn newest_d8(sdk: &Path) -> Option<PathBuf> {
    std::fs::read_dir(sdk.join("build-tools"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path().join("lib/d8.jar");
            let version = entry
                .file_name()
                .to_str()?
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            path.is_file().then_some((version, path))
        })
        .max()
        .map(|(_, path)| path)
}
