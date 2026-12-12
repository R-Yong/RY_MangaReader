# FFmpeg 授權與 Windows 發布狀態

本文件記錄 RY MangaReader Windows x64 發布所使用的 FFmpeg（v2.0.x 起；v2.1.0 起加入 dav1d）。它是技術狀態紀錄，不是法律意見，也不宣稱靜態重新連結流程已驗證完成。

## 已確認的組態

- 版本：FFmpeg 7.1.5，來源標籤 `n7.1.5`。
- Windows triplet：`x64-windows-static-md`；由 vcpkg overlay 從原始碼建置並靜態連結。
- 授權：FFmpeg build evidence 顯示 LGPL 2.1-or-later。
- `config.h` 及函式庫中的 configure evidence 顯示 GPL、version3、nonfree 未啟用；應隨發布保留這些實際證據，不以本文件文字代替證據。
- 2026-12-12 由 `avutil.lib` 讀出的證據：`libavutil license: LGPL version 2.1 or later`；configure 參數不含 `--enable-gpl`、`--enable-nonfree`、`--enable-version3`，含 `--enable-libdav1d`。
- AV1 解碼：v2.1.0 起以 `ffmpeg[dav1d]` 建置，靜態連結 dav1d 1.5.1（VideoLAN，BSD-2-Clause）。BSD-2-Clause 不要求提供原始碼，但二進位散布必須附上其著作權聲明、條件清單與免責聲明（見 `THIRD_PARTY_NOTICES.md` 第 6 節）。dav1d 與 LGPL 相容，不改變 FFmpeg 的 LGPL 2.1-or-later 授權。
- overlay portfile 列出 13 個實際套用的 patch。完整 overlay 另有一個未列入 `PATCHES` 的檔案；source bundle 必須區分實際套用與未套用項目。
- 本次比對的 `libavcodec/jfdctfst.c`、`jfdctint_template.c`、`jrevdct.c` 與本機快取的 FFmpeg n7.1.5 source archive 內容一致。archive 的 SHA512 與 overlay portfile 預期值一致。這只確認這三個檔案；不代表整份修補後 source tree 未修改。

FFmpeg 原始碼包 `ffmpeg-7.1.5-source-for-RY_MangaReader.zip` 自 2026-12-12 起附在每個 GitHub Release：2.0.0、2.0.1 附的是當時建置用的版本（`--disable-libdav1d`），2.1.0 附的是以 `--enable-libdav1d` 設定重新產生的版本，各版本以 SHA-256 區分。原始碼包已不再由 git 追蹤（舊提交中仍保留）。這些事實不表示已完成乾淨環境重建或重新連結驗證。

## 靜態連結與對應 source

Windows 發布採靜態連結。Source bundle 中的材料應在發布前逐項核對，確認對應版本、triplet、patch 狀態、授權文件、`config.h`、`ffbuild/config.mak`、configure 設定、建置記錄及 ABI 資訊。source ZIP 已附在對應的 GitHub Release；版本、triplet 與 configure 設定已與發布建置比對一致，patch 清單尚未逐項人工審核。Source bundle 能提供重建材料，不等於已成功重建函式庫或重新連結應用程式；此能力仍待乾淨環境驗證。

LGPL 2.1 §6 對 library 的 source、修改及允許使用者修改 library 並除錯該修改的重新連結安排提出要求。具體所需的 relinkable object/material 須依實際連結方式確認；目前未宣稱僅有 Rust 原始碼、FFmpeg source ZIP 或 `.rlib` 已充分滿足要求。參見 [FFmpeg LGPL 2.1](https://github.com/FFmpeg/FFmpeg/blob/n7.1.5/COPYING.LGPLv2.1) 及 [FFmpeg License and Legal Considerations](https://ffmpeg.org/legal.html)。

## IJG 聲明

FFmpeg n7.1.5 的 `LICENSE.md` 要求：若只散布 executable，應在隨程式附帶的文件中致謝 IJG。Release 文件應包含：

> This software is based in part on the work of the Independent JPEG Group.

本機 build log 顯示 `jfdctfst.c`、包含 `jfdctint_template.c` 的 `jfdctint.c`、以及 `jrevdct.c` 編譯，並被歸檔進 `avcodec.lib`。本機快取 source archive SHA512 與 portfile 預期值一致：`eddcd57e4f048f62a95ccbf4ed9ef713d56fe22d4ecaac4175ed3ad8d664c2552f547d668662be04dc469f96109872749bcbbdd2412d3c15d2fa797565028e16`。三個指定檔案各自與該 archive 的 bytes 一致：

| 檔案 | SHA256 |
|---|---|
| `libavcodec/jfdctfst.c` | `ead72c605ae80a82034ed59f84f41c7b501968798c9f0b4b39161c31a0c01deb` |
| `libavcodec/jfdctint_template.c` | `09920f49711889af8d0ae166c57b22b9451985e619ae887c72fae22df105bd99` |
| `libavcodec/jrevdct.c` | `8b63f07d8dd5360c73ee85acdefe7d7122dc806e6c49321cb7d5ef93b5cc1082` |

因此僅這三個檔案可標記為與 n7.1.5 archive 相同；其他 FFmpeg 檔案或 patches 不在此比對結論內。

## 發布前尚待完成

- 審核本機已存在的 source ZIP 及清單、雜湊與檔案來源，確認所有材料均屬 `7.1.5` / `x64-windows-static-md`，並確認與將發布的執行檔相符。
- 以 dav1d 版的建置設定重新產生 source ZIP，並作為同一版本的 GitHub Release 資產上傳（2.0.0、2.0.1 也應補上當時的 ZIP），再更新 README 的下載位置。
- 取得或明確記錄 vcpkg revision 及工具版本；若無可靠資料，標示缺失，不推填。
- 在乾淨 Windows 環境按重建說明重新建置 FFmpeg，並確認能供應用程式重新連結；保存實際結果。
- 由作者確認最終分發材料與法務文字。macOS 不屬公開支援或下載平台。
