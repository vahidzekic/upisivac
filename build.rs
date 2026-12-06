fn main() {
    println!("cargo:rerun-if-changed=assets/windows");
    // Ikonica i manifest (uvek kao administrator) za Windows .exe – samo kad se gradi na Windowsu.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && cfg!(windows) {
        embed_resource::compile("assets/windows/upisivac.rc", embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
