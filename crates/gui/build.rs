//! Sous Windows, inscrit l'icône et le nom du programme dans l'exécutable (Explorateur, barre des tâches).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/icon.ico").set("ProductName", "DirScope").set("FileDescription", "DirScope");
        r.compile().expect("icône");
    }
}
