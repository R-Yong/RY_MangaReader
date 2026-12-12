# Windows x64 發布授權檢核

本清單用於 RY MangaReader v2.1.0 的公開發布準備（沿用 v2.0.0 的項目，另加 dav1d），不構成法律意見或合規完成聲明。公開平台僅 Windows x64；macOS 僅供作者私人使用，不列為支援或下載平台。

## 專案與第三方授權

- 專案本身：MPL-2.0，Copyright R-Yong, 2026；依根目錄 `LICENSE` 及 Cargo metadata 標示。
- 第三方元件仍依各自授權散布。不要把 vendor 的 MIT、WTFPL 或其他授權標成 MPL；隨發布文件保留各自 notices 與授權全文。
- Release 需包含 `THIRD_PARTY_NOTICES.md` 及經核對適用於該二進位的授權全文。本機 staging 不是完整性證明；目前清單仍有未辨識到原始授權檔的套件，且 Cargo inventory 不等同實際連結清單。須完成人工核對後才能核准 Windows ZIP。
- Windows 執行檔另需 Microsoft Visual C++ x64 可轉散布套件；README 提供官方安裝指引。

## FFmpeg 7.1.5 靜態連結材料

本機 Windows build evidence 對應 FFmpeg 7.1.5、`n7.1.5`、vcpkg triplet `x64-windows-static-md`。`avutil.lib` 授權字串、Release `config.h`、`ffbuild/config.mak` 及 build logs 是判定建置實況的依據。證據顯示 LGPL 2.1-or-later，且 GPL、version3、nonfree 未啟用；v2.1.0 起 configure 另含 `--enable-libdav1d`（dav1d 1.5.1，BSD-2-Clause，見下方）；Release 必須附上實際 evidence 文件，不能只附本段敘述。

FFmpeg source bundle（上游 source、overlay／patch 證據、授權、Release 組態及建置材料）已附在 GitHub Release：2.0.0、2.0.1 為未含 dav1d 的版本，2.1.0 為以 dav1d 設定重新產生的版本。bundle 不再由 git 追蹤。

LGPL 2.1 §6 涉及對應 library source、修改內容及使使用者能修改 library 並除錯這些修改的重新連結安排。靜態連結的具體材料要求需按應用程式實際連結方式確認；本專案尚未在乾淨環境完成重新建置與重新連結驗證，因此不能宣稱單靠 source ZIP、Rust 原始碼、`.rlib` 或建置說明已足夠。法律解讀及最終材料應由作者確認。

## 發布前檢查

- [x] Windows x64 ZIP 僅包含 Windows 發布物、`LICENSE`、`THIRD_PARTY_NOTICES.md`、FFmpeg evidence 及核准的授權文件。
- [x] 完成人工核對 Windows x64 實際散布元件、授權適用性及目前缺少原始授權檔的套件；核對後才建立 `release/license-staging/RELEASE-LICENSES-APPROVED.txt`。（v2.1.0：2026-12-12 依作者指示由 Claude Code 核對並建立）
- [ ] 審核本機 source bundle 的 SHA256、版本、triplet、patch 清單及授權全文，並確認其與實際發布的靜態函式庫相符。
- [x] 將已核准的 source bundle 上傳到同一 GitHub Release，並在發布說明填入實際資產位置；上傳前不得宣稱已公開提供。
- [ ] source bundle 中 vcpkg revision、工具版本或其他無法恢復的資訊明確標為缺失，不得猜填。
- [ ] 在乾淨 Windows 環境按 bundle 重建 FFmpeg，確認設定及產物與實際發布版本一致；完成應用程式重新連結與執行驗證。
- [x] Release ZIP 及 source ZIP 的 checksum 清單與下載頁內容互相一致（v2.1.0 `SHA256SUMS.txt`；下載後重算確認）。
- [ ] About/下載頁標示 FFmpeg 7.1.5、LGPL 2.1-or-later、source 取得位置及 IJG 聲明；source 尚未上傳前不可填成已提供的 URL。
- [x] 不發布或宣稱支援 macOS。
- [x] Release ZIP 附上 dav1d 的授權全文（BSD-2-Clause；本機已放在 `release/license-staging/licenses/native/dav1d-1.5.1/COPYING`）。
- [x] 以 dav1d 版的建置設定重新產生 FFmpeg source bundle（含 dav1d 版本與 vcpkg port 資訊）；BSD-2-Clause 不要求提供 dav1d 原始碼，附上可方便重建。
- [x] 2.0.0、2.0.1 的 GitHub Release 補上當時的 FFmpeg source ZIP（2026-12-12，SHA-256 `9d0bf40a…5cd7e44`）。

## IJG 聲明

隨 Windows executable 附帶的第三方授權文件包含：

> This software is based in part on the work of the Independent JPEG Group.

三個實際編譯檔案 `libavcodec/jfdctfst.c`、`libavcodec/jfdctint_template.c`、`libavcodec/jrevdct.c` 已與快取的 FFmpeg n7.1.5 source archive 逐位元比對一致。該結論僅涵蓋這三個檔案。

參考：FFmpeg [`LICENSE.md`](https://github.com/FFmpeg/FFmpeg/blob/n7.1.5/LICENSE.md)、[`COPYING.LGPLv2.1`](https://github.com/FFmpeg/FFmpeg/blob/n7.1.5/COPYING.LGPLv2.1)、[FFmpeg legal page](https://ffmpeg.org/legal.html)。
