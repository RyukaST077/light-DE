//! examples（`dialog_smoke` など）だけに、app と同じマニフェスト（comctl32 v6：TaskDialog に必要）と
//! 遅延ロードを付ける。ライブラリ本体・app には影響しない（app は `crates/app/build.rs`）。

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../app/ulide.exe.manifest");
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let manifest = std::path::Path::new(&dir).join("../app/ulide.exe.manifest");
    println!("cargo:rustc-link-arg-examples=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-examples=/MANIFESTINPUT:{}",
        manifest.display()
    );
    for dll in ["ole32.dll", "shell32.dll", "comctl32.dll", "bcrypt.dll"] {
        println!("cargo:rustc-link-arg-examples=/DELAYLOAD:{dll}");
    }
    println!("cargo:rustc-link-arg-examples=delayimp.lib");

    // 単位 #11（PW14）：テストの exe でも shell32 を遅延ロードにして、`data_dir` が
    // 環境変数だけで求まるときに shell32 を読み込まないことを確かめられるようにする（R-05）。
    println!("cargo:rustc-link-arg=/DELAYLOAD:shell32.dll");
    println!("cargo:rustc-link-arg=delayimp.lib");
}
