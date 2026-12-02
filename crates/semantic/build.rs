// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    let compilers_dir = std::path::Path::new("compilers");
    let out_dir: std::path::PathBuf =
        std::env::var("OUT_DIR").expect("cargo sets OUT_DIR for build scripts").into();
    if let Err(e) = compilers_codegen::generate(compilers_dir, &out_dir) {
        eprintln!("error: flag codegen failed");
        for cause in e.chain() {
            eprintln!("  caused by: {}", cause);
        }
        std::process::exit(1);
    }
}
