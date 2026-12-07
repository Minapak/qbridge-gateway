fn main() {
    // macOS: allow `cargo build` (not only maturin) to link the extension module
    // (-undefined dynamic_lookup). No-op on Linux.
    pyo3_build_config::add_extension_module_link_args();
}
