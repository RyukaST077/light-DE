//! マニフェスト（asInvoker・PerMonitorV2・UTF-8・comctl32 v6）を MSVC リンカーで埋め込む（research R-04、A-016）。
//! 単位 #3：ole32・shell32・comctl32・bcrypt を遅延ロードにする（research R-09、contracts/platform-fs-dialogs.md §5）。
//! アプリケーションアイコン（`ulide.ico`）も外部ツール・追加 crate なしで Win32 `.res` に変換して埋め込む。

use std::fs;
use std::path::Path;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
/// `MOVEABLE | PURE | DISCARDABLE`（標準 `rc.exe` と同じ値）。
const MEM_FLAGS: u16 = 0x1030;
/// グループアイコンのリソース ID（最小 ID 1 にすることでエクスプローラー既定アイコンになる）。
const APP_ICON_GROUP_ID: u16 = 1;

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let manifest = Path::new(&dir).join("ulide.exe.manifest");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=ulide.exe.manifest");
    println!("cargo:rustc-link-arg-bin=ulide=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bin=ulide=/MANIFESTINPUT:{}",
        manifest.display()
    );

    // アプリケーションアイコン（ulide.ico → Win32 .res）をリンクする
    let ico_path = Path::new(&dir).join("ulide.ico");
    println!("cargo:rerun-if-changed=ulide.ico");
    let ico_bytes = fs::read(&ico_path).expect("failed to read crates/app/ulide.ico");
    let res_bytes = ico_to_win32_res(&ico_bytes);
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR");
    let res_path = Path::new(&out_dir).join("ulide-icon.res");
    fs::write(&res_path, res_bytes).expect("failed to write ulide-icon.res");
    println!("cargo:rustc-link-arg-bin=ulide={}", res_path.display());

    // 起動時に読み込まない DLL（ダイアログ・COM・乱数を最初に使うときまで読み込まない：原則 III）
    for dll in ["ole32.dll", "shell32.dll", "comctl32.dll", "bcrypt.dll"] {
        println!("cargo:rustc-link-arg-bin=ulide=/DELAYLOAD:{dll}");
    }
    println!("cargo:rustc-link-arg-bin=ulide=delayimp.lib");
}

/// `.ico` のバイト列から 32-bit Win32 リソースファイル（`.res`）を組み立てる。
fn ico_to_win32_res(ico: &[u8]) -> Vec<u8> {
    assert!(ico.len() >= 6, "invalid ICO: header too short");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    assert!(
        reserved == 0 && ico_type == 1 && count > 0,
        "invalid ICO header"
    );

    let dir_end = 6usize
        .checked_add(usize::from(count) * 16)
        .expect("ICO directory overflow");
    assert!(ico.len() >= dir_end, "invalid ICO: directory truncated");

    let mut res = Vec::with_capacity(ico.len() + 256);
    // 32-bit RES ファイル識別用の空ヘッダ（DataSize = 0, HeaderSize = 32）
    write_res_header(&mut res, 0, 0, 0, 0);

    let mut group = Vec::with_capacity(6 + usize::from(count) * 14);
    group.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    group.extend_from_slice(&1u16.to_le_bytes()); // idType (1 = ICO)
    group.extend_from_slice(&count.to_le_bytes()); // idCount

    for i in 0..usize::from(count) {
        let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
        let bytes_in_res = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let end = offset
            .checked_add(bytes_in_res)
            .expect("ICO entry range overflow");
        assert!(end <= ico.len(), "invalid ICO: image out of bounds");

        let icon_id = u16::try_from(i + 1).expect("too many ICO entries");
        write_res_entry(&mut res, RT_ICON, icon_id, &ico[offset..end]);

        // GRPICONDIRENTRY（14 バイト）: 先頭 12 バイト + 2 バイトのリソース ID
        group.extend_from_slice(&entry[0..12]);
        group.extend_from_slice(&icon_id.to_le_bytes());
    }

    write_res_entry(&mut res, RT_GROUP_ICON, APP_ICON_GROUP_ID, &group);
    res
}

fn write_res_entry(out: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    let len = u32::try_from(data.len()).expect("resource too large");
    write_res_header(out, len, res_type, res_id, MEM_FLAGS);
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn write_res_header(out: &mut Vec<u8>, data_size: u32, res_type: u16, res_id: u16, mem_flags: u16) {
    out.extend_from_slice(&data_size.to_le_bytes()); // DataSize
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // Type (ordinal marker)
    out.extend_from_slice(&res_type.to_le_bytes()); // Type ID
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // Name (ordinal marker)
    out.extend_from_slice(&res_id.to_le_bytes()); // Name ID
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&mem_flags.to_le_bytes()); // MemoryFlags
    out.extend_from_slice(&0u16.to_le_bytes()); // LanguageId (LANG_NEUTRAL)
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
}
