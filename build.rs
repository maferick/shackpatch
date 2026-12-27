fn main() {
    println!("cargo:rerun-if-changed=shackpatch.manifest");
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    // Otherwise the program names the folder its debug file was made in.
    println!("cargo:rustc-link-arg-bins=/PDBALTPATH:shackpatch.pdb");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{dir}\\shackpatch.manifest");
}
