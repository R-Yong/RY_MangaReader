# 專案授權狀態（LICENSE_STATUS）

## 目前狀態（2026-12-12）

- 專案授權為 MPL-2.0，著作權標示為 R-Yong, 2026；以根目錄 `LICENSE`、`Cargo.toml` 與 `README.md` 為準。
- Windows x64 發布使用 FFmpeg 7.1.5，靜態連結；本機建置證據記錄 LGPL 2.1-or-later，且 GPL、version3、nonfree 未啟用。實際 release binary 的對應性仍須按發行資料核對。
- v2.1.0 起 FFmpeg 以 `--enable-libdav1d` 建置，靜態連結 dav1d 1.5.1（BSD-2-Clause），須隨發布附上其授權聲明；仍為 LGPL 2.1-or-later 組態。
- FFmpeg source bundle ZIP 已附在 2.0.0、2.0.1（未含 dav1d）與 2.1.0（含 dav1d）的 GitHub Release，不再由 git 追蹤；目前不能據此聲稱已在乾淨環境完成重新建置或重新連結驗證。
- 本文件不構成法律意見或合規認證。第三方元件各自保留其授權；靜態連結的 LGPL 散布與重新連結安排仍待核實。

<details>
<summary>歷史授權稽核紀錄（2026-12-03 至 2026-12-04，已被目前狀態取代）</summary>

以下保留當時的調查材料。當中的 UNKNOWN、MIT/GPL/MPL 候選、FFmpeg 7.1.2 版本及未建立 LICENSE 等描述均為歷史結論，不是目前專案狀態或發布指示。

**歷史狀態：UNKNOWN（尚未由作者正式確認）**　審核日期：2026-12-03

本審核依「不得自行選擇授權、不得在作者確認前建立正式 LICENSE」的原則，**沒有建立 `LICENSE` 檔，也沒有修改 `Cargo.toml` 的 `license` 欄位**。以下是已查證的事實、第三方義務與可選方案，供作者決定。這不是法律意見。

## 1. 已查證的事實

| 項目 | 發現 |
|---|---|
| `LICENSE` / `COPYING` / `NOTICE` 檔案 | 專案資料夾**沒有** |
| `Cargo.toml` | `license = "MIT"` |
| `README.md` | 寫「以 MIT License 釋出」，並連結到不存在的 `LICENSE` |
| Windows 資源（`build.rs`） | `LegalCopyright = "Copyright (c) 2026 RYong"` |
| Git 歷史 | **NOT VERIFIED**：提供的壓縮檔不含 `.git`，無法查是否有過去的授權承諾或其他貢獻者 |
| 程式碼作者 / 貢獻者 | 只能確認版權標示為 RYong；是否有他人貢獻或 AI 產生內容之外的第三方程式碼，須作者確認 |
| 圖示素材（`assets/icon.*`、`AppIcon.icns`） | 來源與授權 **UNKNOWN**，須作者確認是自己製作或有授權 |
| 作者已表達的偏好（討論紀錄） | 允許商業使用；允許修改與再散布；散布衍生作品時須維持開源（copyleft）；接受標準專利授權條款 |

**兩份討論紀錄互相矛盾**：`Licensing_Audit_Discussion_Summary.md` 寫「作者選擇選項 2（GPL），已建立 LICENSE」；`授權決策與發布合規討論紀錄.md` 寫「GPL-3.0-or-later 只是優先候選，作者尚未正式確認，不建立 LICENSE」。後者要求作者明確表示「正式採用 GPL-3.0-or-later」才算確認。**本審核以後者為準**：作者尚未確認。

## 2. 影響授權選擇的第三方義務

| 元件 | 授權 | 對專案授權的影響 |
|---|---|---|
| FFmpeg 7.1.2（靜態連結） | LGPL-2.1-or-later（依建置記錄，見 `FFmpeg_LICENSING.md`） | 專案可用寬鬆或 copyleft 授權，但須履行靜態連結的 LGPL 義務 |
| **UnRAR 原始碼**（`unrar_sys 0.5.8` 把 RARLAB 的 C++ 原始碼編進執行檔） | RARLAB 自訂授權：可用於任何軟體解壓縮 RAR、免費；**不得用來重建 RAR 壓縮演算法**；散布修改版時須在文件與原始碼註解中聲明此限制 | **與 GPL 不相容**（見下） |
| SDL2（`sdl2-sys` 內建、靜態連結） | zlib license | 寬鬆，無衝突；內建版本未確認 |
| SQLite 3.55.0（`libsqlite3-sys` 內建、靜態連結，只用來唯讀開啟 .clip 檔的預覽圖） | 公眾領域（public domain） | 無義務、無衝突 |
| 其餘 Rust 套件（共 535 個，不含本專案） | 多為 MIT / Apache-2.0 / BSD / zlib / Unicode-3.0 等（**未逐一驗證**） | 見 `SBOM.spdx.json`；請用 `cargo license` / `cargo deny` 驗證 |

### UnRAR 與 GPL 的衝突（本次審核的重要發現）

UnRAR 授權中「不得用來重建 RAR 壓縮演算法」是對使用權的額外限制，而 GPL 不允許對使用者加上額外限制。已核對的紀錄：

- Fedora 授權評估頁將 UnRAR 授權列為「BAD」：含有使用限制，因此**與 GPL 不相容**，且不是自由軟體授權（https://fedoraproject.org/wiki/Licensing:Unrar）。
- Fedora 套件審查（Red Hat Bugzilla 319831）：作者 Eugene Roshal 表示只接受「UnRAR 原始碼不得用於重建 RAR 壓縮演算法／開發與 RAR 相容的壓縮程式」這類條款；審查者結論是「這個限制與 GPL 直接衝突」，ClamAV 內衍生自 UnRAR 的程式碼因此必須移除（https://bugzilla.redhat.com/show_bug.cgi?id=319831 、https://bugzilla.redhat.com/show_bug.cgi?id=334371）。
- p7zip 的 Fedora 套件同樣因「RAR 原始碼授權與 LGPL 不相容」而移除 RAR 部分（https://lists.fedoraproject.org/pipermail/test/2013-April/114850.html）。

**因此**：若專案採用 GPL（任何版本），而執行檔又靜態包含 UnRAR 原始碼，這個組合在多數解讀下**無法同時滿足兩邊授權**。討論摘要所稱「選項 2：不改程式碼、改成 GPL 就能合法分享」**不成立**——它建立在「FFmpeg 含 GPL 元件」的誤判上（見 `FFmpeg_LICENSING.md` §5），同時又忽略了 UnRAR。

寬鬆授權（MIT、Apache-2.0）與 MPL-2.0 本身與 UnRAR 的限制不衝突（UnRAR 檔案維持自己的授權，需附聲明）。

## 3. 可選方案與影響

| 方案 | 符合作者偏好？ | 與 FFmpeg（LGPL，靜態）| 與 UnRAR | 需要的動作 |
|---|---|---|---|---|
| **A. 寬鬆授權（MIT 或 Apache-2.0）**——目前 `Cargo.toml` / README 已宣稱 MIT | 允許商業、修改；**不強制**衍生作品開源；Apache-2.0 另含專利授權 | 可，須履行 LGPL 靜態連結義務 | 可，須附 UnRAR 授權聲明 | 補 `LICENSE`、聲明；不需改程式 |
| **B. GPL-3.0-or-later**（討論中的「優先候選」） | 符合 copyleft 偏好 | 可（FFmpeg 為 2.1 or later，可升級使用） | **衝突**：須先移除 UnRAR（即移除 RAR/CBR 支援）、改用授權相容的 RAR 解碼方案，或取得 RARLAB 書面例外 | 需要**改程式**（移除或替換 `unrar`），不是「不改程式碼」 |
| **C. MPL-2.0**（檔案層級 copyleft） | 允許商業、修改；修改到你的檔案須公開；含專利授權；**不是**「整個衍生作品都必須 GPL」 | 可 | 可（UnRAR 檔案維持自有授權，屬「較大作品」組合） | 補 `LICENSE` |
| **（獨立選項）FFmpeg 改動態連結** | 與專案授權無關 | 最易合規（官方建議） | — | 改建置與打包（Windows 附 DLL） |

**作者需要決定**：

1. 專案授權：A、B、C 或其他？（B 需先決定如何處理 RAR 支援。）
2. 作者是否為全部程式碼的唯一著作權人？有無他人貢獻？
3. 圖示素材是否為自製？
4. 是否繼續提供 RAR/CBR 支援？
5. FFmpeg 維持靜態連結，或改動態連結？

## 4. 確認後的下一步

作者回覆「正式採用 ＿＿＿＿」之後：

1. 建立 `LICENSE`（對應授權全文，署名依作者指定）。
2. 更新 `Cargo.toml` 的 `license` 欄位與 README 授權段落。
3. 更新 `THIRD_PARTY_NOTICES.md` 的專案授權說明。
4. 依選擇補齊 `DISTRIBUTION_COMPLIANCE.md` 的對應項目。

**在此之前，請勿將專案描述為已有正式授權的發布版。**


## 決定紀錄

- 2026-12-04：作者決定採用 **MPL-2.0**（著作權人：R-Yong，2026），已用 `tools/apply-license.py` 套用。

</details>
