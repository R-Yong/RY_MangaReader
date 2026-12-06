# FFmpeg 授權與 Windows 發布狀態

本文件記錄 RY MangaReader v2.0.0 預定 Windows x64 發布所使用的 FFmpeg。它是技術狀態紀錄，不是法律意見，也不宣稱靜態重新連結流程已驗證完成。

## 已確認的組態

- 版本：FFmpeg 7.1.5，來源標籤 `n7.1.5`。
- Windows triplet：`x64-windows-static-md`；由 vcpkg overlay 從原始碼建置並靜態連結。
- 授權：FFmpeg build evidence 顯示 LGPL 2.1-or-later。
- `config.h` 及函式庫中的 configure evidence 顯示 GPL、version3、nonfree 未啟用；應隨發布保留這些實際證據，不以本文件文字代替證據。
- overlay portfile 列出 13 個實際套用的 patch。完整 overlay 另有一個未列入 `PATCHES` 的檔案；source bundle 必須區分實際套用與未套用項目。
- 本次比對的 `libavcodec/jfdctfst.c`、`jfdctint_template.c`、`jrevdct.c` 與本機快取的 FFmpeg n7.1.5 source archive 內容一致。archive 的 SHA512 與 overlay portfile 預期值一致。這只確認這三個檔案；不代表整份修補後 source tree 未修改。

本機已存在 `release/ffmpeg-7.1.5-source-for-RY_MangaReader.zip` 與解壓準備目錄，其中包含 source、overlay／patch 清單、授權文件、建置設定及紀錄。這表示材料已在作者電腦準備，不表示已完成逐項發布審核、已上傳 GitHub、已確認與某個公開執行檔完全對應，或已完成乾淨環境重建。

## 靜態連結與對應 source

Windows 發布採靜態連結。Source bundle 中的材料應在發布前逐項核對，確認對應版本、triplet、patch 狀態、授權文件、`config.h`、`ffbuild/config.mak`、configure 設定、建置記錄及 ABI 資訊。source ZIP 目前僅確認本機存在；是否適用於實際發布二進位及是否已正式提供，仍待核實。Source bundle 能提供重建材料，不等於已成功重建函式庫或重新連結應用程式；此能力仍待乾淨環境驗證。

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
- 確認該 source ZIP 已作為同一版本的 GitHub Release 資產上傳，再更新實際下載位置；目前沒有已核實的公開 URL。
- 取得或明確記錄 vcpkg revision 及工具版本；若無可靠資料，標示缺失，不推填。
- 在乾淨 Windows 環境按重建說明重新建置 FFmpeg，並確認能供應用程式重新連結；保存實際結果。
- 由作者確認最終分發材料與法務文字。macOS 不屬公開支援或下載平台。
