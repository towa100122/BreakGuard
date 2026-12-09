fn main() {
    println!("cargo:rerun-if-changed=assets/breakguard.rc");
    println!("cargo:rerun-if-changed=assets/breakguard.ico");
    println!("cargo:rerun-if-changed=assets/fluent/LICENSE.txt");
    for name in ["warning", "rest", "temporary"] {
        println!("cargo:rerun-if-changed=assets/{name}.ico");
    }
    embed_resource::compile("assets/breakguard.rc", embed_resource::NONE)
        .manifest_required()
        .expect("compile the BreakGuard window icon");
}
