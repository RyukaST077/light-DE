//! マニフェスト（asInvoker・PerMonitorV2・UTF-8・comctl32 v6）を MSVC リンカーで埋め込む（research R-04、A-016）。
//! 単位 #3：ole32・shell32・comctl32・bcrypt を遅延ロードにする（research R-09、contracts/platform-fs-dialogs.md §5）。

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let manifest = std::path::Path::new(&dir).join("ulide.exe.manifest");
    println!("cargo:rerun-if-changed=ulide.exe.manifest");
    println!("cargo:rustc-link-arg-bin=ulide=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bin=ulide=/MANIFESTINPUT:{}",
        manifest.display()
    );

    // 起動時に読み込まない DLL（ダイアログ・COM・乱数を最初に使うときまで読み込まない：原則 III）
    for dll in ["ole32.dll", "shell32.dll", "comctl32.dll", "bcrypt.dll"] {
        println!("cargo:rustc-link-arg-bin=ulide=/DELAYLOAD:{dll}");
    }
    println!("cargo:rustc-link-arg-bin=ulide=delayimp.lib");
}
