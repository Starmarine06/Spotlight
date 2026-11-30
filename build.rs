fn main() {
    println!("cargo:rerun-if-changed=assets");
    // Link the C runtime statically so the Store package needs no Visual C++ redistributable.
    embed_resource::compile("assets/app.rc", embed_resource::NONE).manifest_required().unwrap();
}
