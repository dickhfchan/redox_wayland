//! Links libwl-kpi.a (linux-kpi + wl glue + Broadcom blob), built by the
//! recipe with the Redox cross gcc
fn main() {
    println!("cargo:rerun-if-env-changed=WL_KPI_LIB_DIR");
    let dir = std::env::var("WL_KPI_LIB_DIR")
        .expect("WL_KPI_LIB_DIR must name the directory holding libwl-kpi.a");
    println!("cargo:rustc-link-search=native={dir}");
    // Whole archive: the layer reaches wl's module_init through a weak
    // reference (so it also links without a driver), and weak references
    // do not pull archive members in; without this the driver is left out
    println!("cargo:rustc-link-lib=static:+whole-archive=wl-kpi");
    println!("cargo:rerun-if-changed={dir}/libwl-kpi.a");
}
