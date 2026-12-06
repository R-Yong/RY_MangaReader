# RY MangaReader 發布前審核報告

> **更新（2026-12-04）**：作者已把 FFmpeg 升級到 **7.1.5** 並重新建置成功。本文件中以 7.1.2 為基礎的敘述（建置記錄、vcpkg 修補清單、執行檔內的路徑字串、已知漏洞影響）對應審核當時的舊版本；請依 `BUILDING.md` 重新保存 7.1.5 的建置資訊與授權佐證（`ffmpeg-license-evidence.txt`）。

審核日期：2026-12-03　版本：2.0.0　目標：發布到 GitHub

## 0. 最終判定

# **RELEASE BLOCKED**

| 阻擋原因 | 說明 | 解除條件 |
|---|---|---|
| 專案授權未經作者確認 | 沒有 `LICENSE`；`Cargo.toml` / README 寫 MIT，但作者表示授權未定；兩份討論紀錄互相矛盾 | 作者決定授權並建立 `LICENSE`（`LICENSE_STATUS.md`） |
| FFmpeg 7.1.2 含已知漏洞 | 本程式會開啟使用者的影片檔 | 升級 7.1.5 以上並重建 |
| 發布物的 LGPL 靜態連結義務未完成 | 缺授權全文、對應原始碼、「關於」聲明等 | `DISTRIBUTION_COMPLIANCE.md` §3 |

**本審核最重要的三項發現**

1. **「執行檔含 libx264、整體為 GPL」是誤判。** 另外兩個 AI 的文件把 H.264 *解碼器*用來辨識影片來源的 `x264` 字串當成 libx264 編碼器。證據顯示 FFmpeg 為 **LGPL-2.1-or-later**（`FFmpeg_LICENSING.md` §2、§5）。
2. **「改成 GPL 就能不改程式碼合法分享」不成立。** 專案靜態包含 UnRAR 原始碼，其授權與 GPL 不相容（`LICENSE_STATUS.md` §2）。依目前的事實，**寬鬆授權或 MPL-2.0 反而是不改程式的可行路徑**；選 GPL 則必須先處理 RAR 支援。
3. **FFmpeg 7.1.2 過時**：CVE-2026-8461（MagicYUV）、CVE-2026-6385（DVD 字幕）等已在 7.1.4 / 7.1.5 修補。

## A. 審核總結

| 項目 | 結果 |
|---|---|
| 審核範圍 | `reader2mac_project.zip`（最終專案）、`reader.zip`、Grok / Gemini 發行包、三份討論紀錄、`審核.md`；作者貼出的 vcpkg 與 macOS 建置輸出 |
| 授權狀態 | **UNKNOWN** |
| FFmpeg 授權組態 | LGPL-2.1-or-later（高確信度，待 `config.h` 佐證） |
| GPL 元件 | 未發現 |
| nonfree | 未發現 |
| 第三方授權風險 | 中：UnRAR（與 GPL 不相容）；514 個套件的授權尚未逐一驗證 |
| 安全風險 | 高（FFmpeg 版本）；中（RAR 大小檢查依賴標頭、無測試／fuzz／CI 掃描） |
| 程式品質 | 良好的防護設計；結構集中在單一檔案（另見先前的程式碼審查） |
| 發布合規 | 未完成（`DISTRIBUTION_COMPLIANCE.md`） |

## B. FFmpeg 專項（對應審核要求的 10 題）

| # | 問題 | 結論 | 證據 |
|---|---|---|---|
| 1 | FFmpeg 授權？ | LGPL-2.1-or-later | `FFmpeg_LICENSING.md` §2 的 configure 參數無 gpl / version3 / nonfree；FFmpeg `configure` 的授權判定邏輯 |
| 2 | 是否包含 GPL 元件？ | 否 | 無 `--enable-gpl`、`--disable-libx264 --disable-libx265 --disable-postproc`；執行檔無 libx264 / libpostproc 特徵 |
| 3 | 是否 nonfree？ | 否 | 無 `--enable-nonfree`；`libfdk-aac`、`openssl` 皆 `--disable` |
| 4 | 靜態或動態？ | 靜態（Windows `x64-windows-static-md`、macOS 腳本自編） | 連結指令列、`dumpbin` 輸出 |
| 5 | 是否修改？ | 專案未改；vcpkg 套用 13 個修補 | vcpkg 輸出 |
| 6 | 來源與版本？ | 官方 tag `n7.1.2`；commit **UNKNOWN**（離線） | vcpkg 輸出、exe 內路徑 |
| 7 | 能否隨程式發布？ | **條件式可以**：須履行 LGPL 靜態連結義務（尚未完成） | `FFmpeg_LICENSING.md` §7 |
| 8 | 需提供什麼？ | 授權全文、確切版本原始碼、修補與 configure 參數、聲明；靜態連結另需讓使用者能重新連結 | 同上；https://ffmpeg.org/legal.html |
| 9 | 是否衝突？ | FFmpeg（LGPL）本身與寬鬆授權、MPL、GPL 都可組合；**衝突來自 UnRAR 與 GPL** | `LICENSE_STATUS.md` §2 |
| 10 | 其他風險？ | 版本漏洞（高）；專利（H.264/HEVC/AAC，LGPL 不授予專利權）；`config.h` 佐證尚缺 | `FFmpeg_LICENSING.md` §4、§6 |

## C. 交付文件

| 文件 | 狀態 |
|---|---|
| `AUDIT_REPORT.md`（本檔） | ✔ |
| `FFmpeg_LICENSING.md` | ✔ |
| `LICENSE_STATUS.md` | ✔（**未建立 `LICENSE`**） |
| `THIRD_PARTY_NOTICES.md` | ✔（尚需補各套件授權全文） |
| `PROJECT_INVENTORY.md` | ✔ |
| `DISTRIBUTION_COMPLIANCE.md` | ✔ |
| `BUILDING.md` | ✔ |
| `SBOM.spdx.json` | ✔（517 個套件、1,510 個依賴關係；授權欄位為 `NOASSERTION`，未驗證）；產生工具 `tools_gen_sbom.py` |
| `SECURITY.md` | ✔ 更新 |
| `README.md` | ✔ 更新（建置、散布、FFmpeg / UnRAR 聲明；授權段落只加上「待確認」警示，**未改授權內容**） |
| `fixed/build.rs`、`fixed/package-windows.ps1` | ✔ 低風險修正（見 §E，**尚未編譯驗證**） |
| `LICENSE` | ✖ 依規定不得在作者確認前建立 |

## D. 問題清單

### 高

| ID | 類別 | 發現 | 修正 |
|---|---|---|---|
| H1 | 安全 | FFmpeg 7.1.2 靜態連結，已知漏洞在 7.1.4 / 7.1.5 修補（CVE-2026-8461 CVSS 8.8、CVE-2026-6385 等）。縮圖會在瀏覽資料夾時自動解碼影片，**不需要使用者主動開啟**；CVE-2026-8461 的通報明確指出「自動產生預覽」即可觸發 | 升級 7.1.5+（Mac：`FFMPEG_VERSION=7.1.5 bash package-macos.sh`；Windows：更新 vcpkg port），重建並測試。**升級後需重新驗證相容性**（我無法在此環境編譯）。暫時緩解：編譯時加 `--disable-decoder=magicyuv`（僅針對 CVE-2026-8461） |
| H2 | 授權 | 專案授權 UNKNOWN，沒有 `LICENSE`，README / `Cargo.toml` 與作者說法不一致 | 作者決定（`LICENSE_STATUS.md` §3、§4） |
| H3 | 授權 | 若選 GPL：UnRAR 與 GPL 不相容 | 先移除／替換 RAR 支援，或選非 GPL 授權 |
| H4 | 文件 | Grok、Gemini 的發行包與討論摘要宣稱含 libx264 / GPL，且 Gemini `BUILDING.md` 指示 `vcpkg install "ffmpeg[core,x264]"`——照做會編出**真正含 GPL** 的不同二進位檔 | **勿使用這兩份發行包內的 LICENSE / THIRD_PARTY_NOTICES / BUILDING / README**；以本次文件取代 |

### 中

| ID | 類別 | 發現 | 修正 |
|---|---|---|---|
| M1 | 安全 | RAR 單檔大小以**標頭宣告的** `unpacked_size` 檢查後才 `header.read()`（`main.rs` 約 L1038、L1608）；標頭可偽造，實際解出資料量沒有獨立上限，惡意 RAR 可能耗盡記憶體。**未實測（NOT RUN）** | 解出後檢查 `data.len()`；或改為串流寫入暫存檔並計數；長期可在子行程中解碼 |
| M2 | 品質 | 僅 `reader_layout.rs` 有 4 個測試；無 CI、無 `cargo audit` / `deny`、無 fuzz | 補測試與 CI（`natural_cmp`、`decode_name`、`State` 讀寫、`Extractor` 上限） |
| M3 | 發布 | Windows 執行檔動態依賴 `VCRUNTIME140.dll` 等；使用者需安裝 VC++ 可轉散布套件 | README 說明，或改 `x64-windows-static` + `crt-static` |
| M4 | 發布 | macOS 二進位未提供；ad-hoc 簽章只能自用，他人使用會被 Gatekeeper 擋下 | 要給他人用須 Developer ID + notarization |
| M5 | 授權 | LGPL 靜態連結義務未完成（授權全文、原始碼、聲明、「關於」視窗） | `DISTRIBUTION_COMPLIANCE.md` §3 |
| M6 | 佐證 | 缺 FFmpeg `config.h` 授權判定檔 | `FFmpeg_LICENSING.md` §4（Windows 打包腳本已改為自動保存） |

### 低

| ID | 發現 | 修正 |
|---|---|---|
| L1 | `gen` 用作識別字 17 處；Rust 2024 edition 將其列為保留字 | 改名 `generation`（升級 edition 前） |
| L2 | `build.rs` 有重複的 `rerun-if-changed` 與兩段重複的連結函式庫迴圈 | 已提供 `fixed/build.rs`（行為不變） |
| L3 | `package-windows.ps1` 只檢查 `avcodec.lib` | 已提供修正版：檢查 7 個 `.lib`，並自動輸出 SHA256 與 `config.h` 佐證 |
| L4 | 「關於」視窗沒有 FFmpeg 聲明 | 加入建議文字（`DISTRIBUTION_COMPLIANCE.md` §3） |
| L5 | `State` 自訂格式、非原子寫入；進度表儲存時無上限、載入時上限 20,000（超過會隨機丟失） | 改 `serde` + 原子寫入；儲存時只保留最近 N 筆 |
| L6 | 縮圖快取檔名用 `DefaultHasher`，演算法不保證跨 Rust 版本一致 | 改用固定演算法 |
| L7 | `scan_dir` 無數量上限（資料夾含極多檔案時佔用記憶體） | 加上上限或分批 |
| L8 | FFmpeg 依內容而非副檔名偵測格式；理論上偽裝成 `.mp4` 的播放清單檔會被解析 | 風險低（HLS / concat 對本機檔的子協定預設受限）；若 `egui-video` 日後支援，設定 `protocol_whitelist=file` |
| L9 | README 的圖示說明重複、建置說明過時 | 已更新 |
| L10 | `SECURITY.md` 無支援版本與通報前置設定 | 已更新 |

**已確認沒有問題的項目**：程式碼無 `unsafe`、無子行程啟動、無網路連線程式碼；圖片解碼有像素與記憶體上限；ZIP 以 `take()` 限制讀取量；7z 有記憶體與執行緒限制；RAR / 7z 解壓縮不使用壓縮檔內路徑（無路徑穿越）；解碼 panic 以 `catch_unwind` 隔離；Cargo.lock 的 514 個套件全部來自 crates.io（無 git / path 依賴）。

## E. 本次對檔案的修改

| 檔案 | 動作 | 風險 |
|---|---|---|
| `README.md` | 更新建置、散布、FFmpeg / UnRAR 聲明；授權段落僅加警示 | 低 |
| `SECURITY.md` | 更新 | 低 |
| `fixed/build.rs` | 清除重複行；連結清單與原本實際生效的聯集相同 | 低（**未編譯**） |
| `fixed/package-windows.ps1` | 加強檢查；新增 SHA256 與佐證輸出 | 低（**未執行**） |
| `main.rs`、`Cargo.toml`、`LICENSE` | **未修改** | — |

> 先前依你的要求加入的 Ctrl+←／→、影片音量記憶、滾輪音量、P／Ctrl+P 與搜尋框輸入保護，是在審核基準檔之後的修改，**不在本次審核範圍內**。

## F. 執行與未執行

| 項目 | 狀態 |
|---|---|
| 原始碼靜態閱讀（授權、安全、結構） | 已執行 |
| `Cargo.lock` 分析、SBOM 產生與 ID / 關聯完整性檢查 | 已執行 |
| Windows 執行檔字串與依賴分析 | 已執行（`strings`；`dumpbin` 輸出取自作者回報） |
| FFmpeg 原始碼 `configure` 授權邏輯核對 | 已執行 |
| 官方資料查證（FFmpeg 法務頁、Debian 安全追蹤、UnRAR 授權討論） | 已執行 |
| `cargo build` / `test` / `clippy` / `fmt` | **NOT RUN**（此環境無 Rust 工具鏈與網路） |
| `cargo audit` / `cargo deny` / `cargo license` | **NOT RUN**（同上） |
| 單元測試 | **NOT RUN**（`reader_layout.rs` 的 4 個測試作者本機應可執行） |
| Fuzzing、效能基準、記憶體分析 | **NOT RUN** |
| 乾淨機器上的執行測試（Windows / macOS） | **NOT RUN** |
| macOS 二進位檢查 | **NOT VERIFIED**（未提供檔案） |
| Windows 執行檔 Authenticode 簽章 | **NOT VERIFIED**（推測未簽章） |
| SPDX 官方驗證器 | **NOT RUN**（僅檢查 JSON 結構與 ID 完整性） |
| Git 歷史 / 貢獻者 | **NOT VERIFIED**（壓縮檔無 `.git`） |

## G. 建議的下一步（依順序）

1. **作者決定授權**（先看 `LICENSE_STATUS.md` §3；若想要 copyleft，先決定如何處理 RAR）。
2. **升級 FFmpeg 至 7.1.5+**，重建 Windows 與 macOS 版，並保存 `config.h` 佐證。
3. 在 Windows 執行 §4 的 `Select-String` 指令，把結果貼給我或存入發布資料夾。
4. 補齊授權全文與 `cargo license` 清單，依 `DISTRIBUTION_COMPLIANCE.md` 準備 Release。
5. 修 M1（RAR 實際解出量上限）並補測試與 CI。

---

*本報告是技術審核，不是法律意見。授權與專利相關結論請在正式發布前由法律專業人士確認。*
