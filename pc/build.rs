fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon_with_id("assets/orbit.ico", "1");
        r.set("ProductName", "Orbit").set("FileDescription", "Orbit");
        r.compile().expect("embed icon");
    }
}
