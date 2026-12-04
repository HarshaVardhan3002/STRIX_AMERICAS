fn main() {
    println!("cargo:rustc-link-arg-cdylib=/DELAYLOAD:project-probe-delayed.dll");
    println!("cargo:rustc-link-lib=delayimp");
}
