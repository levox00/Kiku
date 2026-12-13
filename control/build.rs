use std::{env, fs, path::PathBuf};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    println!("cargo:rerun-if-changed=../package.json");
    println!("cargo:rerun-if-changed=../assets/kiku-studio.ico");
    println!("cargo:rerun-if-changed=kiku.rc");

    // Explorer should show the Studio release, not the internal crate version.
    let package: serde_json::Value = serde_json::from_str(include_str!("../package.json")).unwrap();
    let version = package["version"].as_str().expect("Missing Studio version");
    let parts: Vec<u16> = version
        .split(['-', '+'])
        .next()
        .unwrap()
        .split('.')
        .map(|part| part.parse().expect("Invalid Studio version"))
        .collect();
    let [major, minor, patch] = parts[..] else {
        panic!("Expected a three-part Studio version");
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(
        out.join("kiku-version.h"),
        format!("#define KIKU_VERSION {major},{minor},{patch},0\n#define KIKU_VERSION_STR \"{version}\"\n"),
    )
    .unwrap();
    embed_resource::compile("kiku.rc", embed_resource::NONE)
        .manifest_required()
        .expect("Building Kiku Studio requires the Windows SDK resource compiler");
}
