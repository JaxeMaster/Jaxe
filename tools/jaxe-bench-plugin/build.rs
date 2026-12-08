fn main() {
    // menyoo loads the DLL by name: no import library, and so no linker note
    // about making one (it comes out in the tools' language).
    println!("cargo:rustc-cdylib-link-arg=/NOIMPLIB");
    println!("cargo:rustc-cdylib-link-arg=/NOEXP");
}
