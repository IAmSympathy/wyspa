//! The icon, the version and the manifest of wyspa.exe.

fn main() {
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.manifest");
    println!("cargo:rerun-if-changed=res/ripple.ico");
    let v: Vec<String> = ["MAJOR", "MINOR", "PATCH"].iter().map(|p| std::env::var(format!("CARGO_PKG_VERSION_{p}")).unwrap()).collect();
    let defines = [format!("VERSION_NUMBERS={},0", v.join(",")), format!("VERSION_TEXT=\"{}\"", v.join("."))];
    embed_resource::compile("res/app.rc", &defines).manifest_required().expect("the resources of wyspa.exe");
}
