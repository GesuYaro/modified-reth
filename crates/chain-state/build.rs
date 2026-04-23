fn main() {
    println!("cargo:rustc-check-cfg=cfg(hot_cache_logging)");

    if std::env::var("PROFILE").as_deref() == Ok("profiling-logging") {
        println!("cargo:rustc-cfg=hot_cache_logging");
    }
}
