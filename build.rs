// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// 把 assets/icon.ico 與版本資訊嵌進 Windows 的 exe：
// 檔案總管、桌面捷徑看到的圖示，以及「內容 → 詳細資料」裡的產品名稱都來自這裡
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");

    link_static_ffmpeg_system_libs();

    #[cfg(windows)]
    {
        // 版本號一律取自 Cargo.toml，避免 exe 內嵌版本和套件版本不一致
        let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "RY MangaReader");
        res.set("FileDescription", "RY MangaReader");
        res.set("OriginalFilename", "RY_MangaReader.exe");
        res.set("FileVersion", &format!("{version}.0"));
        res.set("ProductVersion", &version);
        res.set("LegalCopyright", "Copyright (c) 2026 R-Yong");
        if let Err(e) = res.compile() {
            // 嵌入失敗（例如沒有 Windows SDK）不影響程式本身，只是 exe 會是預設圖示
            println!("cargo:warning=無法嵌入 exe 圖示 / 版本資訊：{e}");
        }
    }
}

/// 靜態連結 FFmpeg 後，它用到的 Windows 系統函式庫要由我們自己補連結（vcpkg crate 不會自動帶）。
/// 這些都是 Windows SDK 內建的 .lib，多連結不會有副作用。
/// 若連結時還有 unresolved external symbol，把缺少的函式庫名稱加進這份清單即可。
fn link_static_ffmpeg_system_libs() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    for lib in [
        "ws2_32", "secur32", "bcrypt", "ncrypt", "crypt32", "ole32", "oleaut32", "user32", "gdi32",
        "advapi32", "shell32", "shlwapi", "psapi", "strmiids", "uuid", "mfuuid", "mfplat", "vfw32",
    ] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
