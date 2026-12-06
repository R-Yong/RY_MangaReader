#!/usr/bin/env python3
"""把「作者已決定」的授權套用到專案：寫入 LICENSE、更新 Cargo.toml 與 README 的授權段落，
並可選擇在原始碼檔案開頭加上授權標頭。

用法（在專案根目錄執行）：
    python tools/apply-license.py mit    --holder "RYong" --year 2026 [--headers]
    python tools/apply-license.py apache --holder "RYong" --year 2026 [--headers]
    python tools/apply-license.py mpl    --holder "RYong" --year 2026 [--headers]

注意：
  * 這個工具只負責「執行」你的決定，不替你選授權。選擇前請先讀 docs/LICENSE_STATUS.md。
  * 若要選 GPL 系列：專案目前靜態包含 UnRAR，與 GPL 不相容，請先處理 RAR 支援，本工具不提供 GPL 選項。
  * apache / mpl 的授權全文會從官方來源下載（需要網路）；mit 的全文已內建，不需要網路。
"""
import argparse, datetime, pathlib, re, sys, urllib.request

MIT_TEXT = """MIT License

Copyright (c) {year} {holder}

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
"""

MPL_HEADER = """// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""

LICENSES = {
    "mit": dict(
        spdx="MIT", name="MIT License", sentence="本專案以 [MIT License](LICENSE) 釋出。",
        urls=[], must=[], min_len=0,
    ),
    "apache": dict(
        spdx="Apache-2.0", name="Apache License 2.0",
        sentence="本專案以 [Apache License 2.0](LICENSE) 釋出（含專利授權條款）。",
        urls=["https://www.apache.org/licenses/LICENSE-2.0.txt",
              "https://raw.githubusercontent.com/spdx/license-list-data/main/text/Apache-2.0.txt"],
        must=["Apache License", "Version 2.0, January 2004", "TERMS AND CONDITIONS FOR USE"], min_len=9000,
    ),
    "mpl": dict(
        spdx="MPL-2.0", name="Mozilla Public License 2.0",
        sentence="本專案以 [Mozilla Public License 2.0](LICENSE) 釋出（檔案層級的 copyleft，含專利授權條款）。",
        urls=["https://www.mozilla.org/media/MPL/2.0/index.f75d2927d3c1.txt",
              "https://raw.githubusercontent.com/spdx/license-list-data/main/text/MPL-2.0.txt",
              "https://raw.githubusercontent.com/spdx/license-list-data/master/text/MPL-2.0.txt"],
        must=["Mozilla Public License Version 2.0", "Larger Work", "Secondary License"], min_len=14000,
    ),
}


def download(info):
    last = None
    for url in info["urls"]:
        try:
            with urllib.request.urlopen(url, timeout=30) as r:
                text = r.read().decode("utf-8")
            if len(text) >= info["min_len"] and all(m in text for m in info["must"]):
                print(f"  已從 {url} 取得授權全文（{len(text)} 字元）")
                return text.replace("\r\n", "\n")
            last = f"{url}：內容不像預期的授權全文"
        except Exception as e:  # 網路錯誤、404 等
            last = f"{url}：{e}"
    sys.exit("無法下載授權全文：" + str(last) +
             "\n請手動從官方網站取得全文，存成專案根目錄的 LICENSE，再重新執行並加上 --skip-license-file。")


def set_cargo_license(path, spdx):
    s = path.read_text(encoding="utf-8")
    if re.search(r'^license\s*=\s*"[^"]*"', s, re.M):
        s = re.sub(r'^license\s*=\s*"[^"]*"', f'license = "{spdx}"', s, count=1, flags=re.M)
    else:
        s = re.sub(r'^(version\s*=\s*"[^"]*"\n)', r'\1' + f'license = "{spdx}"\n', s, count=1, flags=re.M)
    path.write_text(s, encoding="utf-8")


def set_readme(path, info, holder, year):
    s = path.read_text(encoding="utf-8")
    pat = re.compile(r"<!-- LICENSE:START -->.*?<!-- LICENSE:END -->", re.S)
    if not pat.search(s):
        print("  README 找不到 LICENSE:START / LICENSE:END 標記，略過 README 更新")
        return
    body = f"<!-- LICENSE:START -->\n{info['sentence']}\n\nCopyright (c) {year} {holder}\n<!-- LICENSE:END -->"
    path.write_text(pat.sub(lambda m: body, s), encoding="utf-8")


def add_headers(root, key, info, holder, year):
    files = sorted(list((root / "src").rglob("*.rs"))) + [root / "build.rs"]
    if key == "mpl":
        header = MPL_HEADER
    else:
        header = f"// SPDX-License-Identifier: {info['spdx']}\n// Copyright (c) {year} {holder}\n"
    n = 0
    for f in files:
        if not f.exists():
            continue
        t = f.read_text(encoding="utf-8")
        if "SPDX-License-Identifier" in t[:400] or "Mozilla Public License" in t[:400]:
            continue
        f.write_text(header + "\n" + t, encoding="utf-8")
        n += 1
    print(f"  已在 {n} 個原始碼檔案開頭加上授權標頭")


def append_decision(path, info, holder, year):
    if not path.exists():
        return
    s = path.read_text(encoding="utf-8")
    s += (f"\n\n## 決定紀錄\n\n- {datetime.date.today().isoformat()}：作者決定採用 **{info['spdx']}**"
          f"（著作權人：{holder}，{year}），已用 `tools/apply-license.py` 套用。\n")
    path.write_text(s, encoding="utf-8")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("license", choices=sorted(LICENSES))
    ap.add_argument("--holder", required=True, help="著作權人名稱（例如 RYong）")
    ap.add_argument("--year", default=str(datetime.date.today().year))
    ap.add_argument("--headers", action="store_true", help="在 src/*.rs 與 build.rs 開頭加上授權標頭")
    ap.add_argument("--skip-license-file", action="store_true", help="不寫 LICENSE（已手動放好時使用）")
    ap.add_argument("--root", default=".", help="專案根目錄（預設為目前資料夾）")
    a = ap.parse_args()

    root = pathlib.Path(a.root).resolve()
    if not (root / "Cargo.toml").exists():
        sys.exit("找不到 Cargo.toml：請在專案根目錄執行，或用 --root 指定。")
    info = LICENSES[a.license]
    print(f"套用授權：{info['name']}（{info['spdx']}），著作權人：{a.holder} {a.year}")

    if not a.skip_license_file:
        text = MIT_TEXT.format(year=a.year, holder=a.holder) if a.license == "mit" else download(info)
        (root / "LICENSE").write_text(text if text.endswith("\n") else text + "\n", encoding="utf-8", newline="\n")
        print("  已寫入 LICENSE")
    set_cargo_license(root / "Cargo.toml", info["spdx"])
    print(f"  已更新 Cargo.toml：license = \"{info['spdx']}\"")
    set_readme(root / "README.md", info, a.holder, a.year)
    append_decision(root / "docs" / "LICENSE_STATUS.md", info, a.holder, a.year)
    if a.headers:
        add_headers(root, a.license, info, a.holder, a.year)
    print("\n完成。請檢查 git diff，並記得：\n"
          "  1. build.rs 內 Windows 資源的 LegalCopyright 是否要同步修改\n"
          "  2. THIRD_PARTY_NOTICES.md 與 README 的第三方聲明保持不變\n"
          "  3. 提交後再發布 Release（見 GITHUB_GUIDE.md）")


if __name__ == "__main__":
    main()
