//! Build script: give the Windows executables the FluxLimiter
//! icon (`assets/icon.ico`), degrading gracefully if the resource
//! compiler is unavailable.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    // The git hash below must follow new commits: HEAD names the
    // branch, the branch ref moves on commit.
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/refs/heads");
    println!("cargo:rerun-if-changed=.git/packed-refs");
    // Stamp the build with the short git hash when building
    // from a checkout (CI does), so the running build can be
    // told apart from a stale copy in Settings > About.
    if let Ok(out) = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
    {
        if out.status.success() {
            let hash = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !hash.is_empty() {
                println!("cargo:rustc-env=FLUX_BUILD_HASH={hash}");
            }
        }
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if !std::path::Path::new("assets/icon.ico").exists() {
        println!("cargo:warning=assets/icon.ico missing; building without an exe icon");
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico");
    res.set("ProductName", "FluxLimiter");
    res.set("FileDescription", "FluxLimiter - network monitor and limiter");
    if let Err(e) = res.compile() {
        // Never fail the whole build over an icon.
        println!("cargo:warning=icon resource not embedded ({e}); continuing without it");
    }
}
