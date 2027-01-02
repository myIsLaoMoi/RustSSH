fn main() {
    println!("cargo:rerun-if-changed=assets/rustssh.rc");
    println!("cargo:rerun-if-changed=assets/rustssh.ico");
    let version = env!("CARGO_PKG_VERSION");
    let defines = [
        format!(
            "APP_VERSION={},{},{},0",
            env!("CARGO_PKG_VERSION_MAJOR"),
            env!("CARGO_PKG_VERSION_MINOR"),
            env!("CARGO_PKG_VERSION_PATCH")
        ),
        format!("APP_VERSION_STRING=\"{version}\""),
    ];
    // A Windows build without its Explorer icon is incomplete.
    embed_resource::compile("assets/rustssh.rc", defines)
        .manifest_required()
        .expect("failed to embed RustSSH resources using the Windows SDK");
}
