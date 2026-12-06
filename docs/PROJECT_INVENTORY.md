# 專案盤點（PROJECT_INVENTORY）

> **更新（2026-12-04）**：作者已把 FFmpeg 升級到 **7.1.5** 並重新建置成功。本文件中以 7.1.2 為基礎的敘述（建置記錄、vcpkg 修補清單、執行檔內的路徑字串、已知漏洞影響）對應審核當時的舊版本；請依 `BUILDING.md` 重新保存 7.1.5 的建置資訊與授權佐證（`ffmpeg-license-evidence.txt`）。

審核日期：2026-12-03　審核依據：`reader2mac_project.zip`（作者指定的最終專案）、`reader.zip`（舊版 Windows 動態連結版）、Grok / Gemini 兩份發行包、作者貼出的 vcpkg 與 macOS 編譯輸出。

## 1. 專案結構

```
reader2_project/
├─ Cargo.toml / Cargo.lock          Rust 專案設定與鎖定檔（514 個套件）
├─ build.rs                         嵌入 Windows 圖示／版本資訊，補連結 Windows 系統函式庫
├─ package-windows.ps1              Windows 打包腳本（靜態 FFmpeg）
├─ .cargo/config.toml               指定 vcpkg triplet（x64-windows-static-md）
├─ src/main.rs                      5,963 行：全部邏輯與介面
├─ src/reader_layout.rs             102 行：頁面排版純函式（含 4 個單元測試）
├─ assets/                          icon.ico / icon.png / icon.icns / AppIcon.icns
├─ README.md、SECURITY.md
├─ dist/windows/RY_MangaReader.exe  已編譯的 Windows 執行檔（37,288,448 bytes）
└─ target/                          建置產物（不應發布或提交）
```

`package-macos.sh`（macOS 打包腳本）在對話中提供，**不在上述壓縮檔內**。

## 2. 基本資訊

| 項目 | 內容 |
|---|---|
| 語言 | Rust（edition 2021）；C/C++ 部分來自相依套件（UnRAR、SDL2、FFmpeg） |
| 版本 | 2.0.0 |
| 建置工具 | cargo；Windows：MSVC、vcpkg、CMake、LLVM/libclang；macOS：Xcode CLT、cmake、pkgconf、curl |
| 平台 | Windows x64（已建置）、macOS Apple Silicon（作者自建，未提供檔案）；macOS Intel、Linux：**未建置、未審核** |
| CI/CD | **無**（沒有 `.github/`） |
| 測試 | 只有 `reader_layout.rs` 的 4 個單元測試；`main.rs` 無測試 |
| Git submodules / LFS / vendored | **無**（無 `.gitmodules`、無 `vendor/`）；`.git` 未包含於壓縮檔 |
| 設定檔 | `.cargo/config.toml` 只設定 `VCPKGRS_TRIPLET` |
| 安裝程式 | 無（Windows 僅單一 exe；macOS 為 `.app`） |

## 3. 主要模組（`src/main.rs`）

| 區塊 | 功能 |
|---|---|
| 解碼與限制（約 L60–L450） | 圖片解碼、像素與記憶體上限、`natural_cmp` 檔名排序、`decode_name` |
| PDF（L449–） | `hayro` 轉圖 |
| `Extractor`、`extract_archive`（L880–L1050） | RAR / 7z 解壓縮到隨機暫存資料夾，數量與容量上限 |
| `Book`（L764–L1217） | 資料夾 / ZIP / 已解壓 / PDF 的統一介面 |
| 背景工作（L1219–、L1729–） | 縮圖佇列（LIFO + 世代作廢）、頁面解碼執行緒 |
| `ThumbnailDiskCache`（L1313–） | 縮圖磁碟快取（`tempfile` 原子寫入） |
| 影片縮圖 `make_video_thumb`（L1690–） | FFmpeg 解第一格 |
| 多語系 `tr()` / `localize_message()`（L2022–L2725） | 繁中／簡中／英／日 |
| `State`（L2761–） | 設定與閱讀進度（自訂 tab 分隔格式） |
| `App`（L2941–） | 介面狀態；`update()` 約 1,166 行 |

## 4. 依賴

- **直接依賴與版本**：見 `THIRD_PARTY_NOTICES.md` §4。
- **間接依賴**：514 個套件（含本專案），全部來自 crates.io，無 git / path 依賴；有 47 個套件同時存在多個版本（例如 `windows*`、`objc2*`、`zbus*`、`syn`、`rand*`、`thiserror`、`bitflags`、`miniz_oxide` 的新舊版並存）。
- **含原生（C/C++）程式碼的相依**：`unrar_sys`（C++）、`sdl2-sys`（C，cmake 編譯）、`ffmpeg-sys-the-third`（連結外部 FFmpeg，以 `bindgen` 產生綁定）、`cc`、`cmake`、`pkg-config`、`vcpkg`、`clang-sys`。
- **外部工具**：vcpkg（`C:\vcpkg-ffmpeg7`）、msys2（vcpkg 內部用於編 FFmpeg）、cmake、libclang、Windows SDK / Xcode SDK。

## 5. 發布產物

| 產物 | 內容 | 狀態 |
|---|---|---|
| `dist/windows/RY_MangaReader.exe` | SHA256 `6d3d8777eb0e87f21c4a8035d0e4b1b8c282f0e2006263de98a42cfd08fe638b`；與 Grok 發行包中的 exe **雜湊相同** | 已審核 |
| `RY MangaReader.app`（macOS） | 作者自建，31 MB | **未提供，未審核** |
| 舊版 `reader.zip` 內 exe | SHA256 `155be6e3…`；動態連結（需 av*.dll、SDL2.dll） | 舊版，非發布對象 |

**Windows 執行檔相依性**：不直接匯入 `av*.dll` 與 `SDL2.dll`；仍動態依賴 `MSVCP140.dll`、`VCRUNTIME140.dll`、`VCRUNTIME140_1.dll`（使用者需安裝 Visual C++ 可轉散布套件）。

## 6. 尚未確認的元件／事項

| 項目 | 原因 |
|---|---|
| FFmpeg `config.h` 的最終授權判定 | 未取得建置樹中的檔案（`FFmpeg_LICENSING.md` §4） |
| macOS 二進位的 FFmpeg 組態與依賴 | 未提供檔案；腳本會在編完後刪除原始碼樹，建議保存 `config.h` |
| FFmpeg tag `n7.1.2` 對應的 git commit | 離線無法查詢 |
| `sdl2-sys` 內含的 SDL2 精確版本、`unrar_sys` 內含的 UnRAR 版本與授權檔 | 需檢視 crate 原始碼 |
| 514 個套件逐一的授權、已知 CVE | 離線環境，`cargo audit` / `cargo license` **NOT RUN** |
| 圖示素材來源與授權 | 作者未說明 |
| Git 歷史、貢獻者、既有授權承諾 | 壓縮檔不含 `.git` |
| Intel Mac、Linux 版本 | 未建置 |
