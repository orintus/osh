use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/refs/heads");
    println!("cargo:rerun-if-env-changed=OSHELL_BUILD_ID");
    println!("cargo:rerun-if-env-changed=OSHELL_RELEASE_CHANNEL");

    if let Ok(target) = std::env::var("TARGET") {
        println!("cargo:rustc-env=OSHELL_TARGET={target}");
    }
    if let Ok(profile) = std::env::var("PROFILE") {
        println!("cargo:rustc-env=OSHELL_BUILD_PROFILE={profile}");
    }
    if let Ok(build_id) =
        std::env::var("OSHELL_BUILD_ID").or_else(|_| std::env::var("GITHUB_RUN_NUMBER"))
    {
        println!("cargo:rustc-env=OSHELL_BUILD_ID={build_id}");
    }
    if let Ok(channel) =
        std::env::var("OSHELL_RELEASE_CHANNEL").or_else(|_| std::env::var("RELEASE_CHANNEL"))
    {
        println!("cargo:rustc-env=OSHELL_RELEASE_CHANNEL={channel}");
    }

    if let Some(commit) = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    {
        println!("cargo:rustc-env=OSHELL_COMMIT_SHA={commit}");
    }
}
