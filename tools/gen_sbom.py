#!/usr/bin/env python3
"""由 Cargo.lock 產生 SPDX 2.3 JSON SBOM（離線可執行）。
授權欄位一律為 NOASSERTION：本工具不會憑記憶填寫授權。
要補全授權請執行 `cargo license --json` 或 `cargo about`，再合併進來。
用法：python3 tools_gen_sbom.py <Cargo.lock> > SBOM.spdx.json
"""
import re, sys, json, hashlib, datetime

lock = open(sys.argv[1], encoding="utf-8").read()
blocks = lock.split("[[package]]\n")[1:]
pk = []
for b in blocks:
    name = re.search(r'^name = "([^"]+)"', b, re.M).group(1)
    ver = re.search(r'^version = "([^"]+)"', b, re.M).group(1)
    src = re.search(r'^source = "([^"]+)"', b, re.M)
    chk = re.search(r'^checksum = "([^"]+)"', b, re.M)
    deps = re.search(r'^dependencies = \[(.*?)\]', b, re.M | re.S)
    dl = re.findall(r'"([^"]+)"', deps.group(1)) if deps else []
    pk.append(dict(name=name, ver=ver, src=src.group(1) if src else None,
                   chk=chk.group(1) if chk else None, deps=dl))

def spdxid(n, v):
    return "SPDXRef-Package-" + re.sub(r"[^A-Za-z0-9.\-]", "-", f"{n}-{v}")

by_name = {}
for p in pk:
    by_name.setdefault(p["name"], []).append(p)

def resolve(dep):
    parts = dep.split(" ")
    cands = by_name.get(parts[0], [])
    if len(parts) >= 2:
        for c in cands:
            if c["ver"] == parts[1]:
                return c
    return cands[0] if len(cands) == 1 else None

# vendor/ 下的 path 相依也沒有 source，所以要指名找本專案，不能取第一個沒有 source 的套件
root = next(p for p in pk if p["name"] == "ry-mangareader")
packages, rels = [], []
for p in pk:
    pid = spdxid(p["name"], p["ver"])
    pkg = {
        "SPDXID": pid, "name": p["name"], "versionInfo": p["ver"],
        "downloadLocation": (f"https://crates.io/api/v1/crates/{p['name']}/{p['ver']}/download"
                             if p["src"] else "NOASSERTION"),
        "filesAnalyzed": False,
        "licenseConcluded": "NOASSERTION", "licenseDeclared": "NOASSERTION",
        "copyrightText": "NOASSERTION",
        "externalRefs": [{"referenceCategory": "PACKAGE-MANAGER", "referenceType": "purl",
                          "referenceLocator": f"pkg:cargo/{p['name']}@{p['ver']}"}],
    }
    if p["chk"]:
        pkg["checksums"] = [{"algorithm": "SHA256", "checksumValue": p["chk"]}]
    packages.append(pkg)
    for d in p["deps"]:
        t = resolve(d)
        if t:
            rels.append({"spdxElementId": pid, "relationshipType": "DEPENDS_ON",
                         "relatedSpdxElement": spdxid(t["name"], t["ver"])})

# Cargo.lock 之外、實際連結進執行檔的原生元件
extra = [
    ("SPDXRef-Package-ffmpeg", "FFmpeg", "7.1.5",
     "https://github.com/FFmpeg/FFmpeg/archive/refs/tags/n7.1.5.tar.gz",
     "NOASSERTION", "LGPL-2.1-or-later",
     "靜態連結；授權依 vcpkg configure 記錄判定（無 --enable-gpl/version3/nonfree），"
     "請以 ffmpeg-license-evidence.txt（讀自 avutil 靜態函式庫）佐證；Windows 透過 vcpkg overlay port 建置，可能含 vcpkg 修補。",
     "pkg:generic/ffmpeg@7.1.5"),
    ("SPDXRef-Package-dav1d", "dav1d", "1.5.1",
     "https://code.videolan.org/videolan/dav1d/-/archive/1.5.1/dav1d-1.5.1.tar.gz",
     "NOASSERTION", "BSD-2-Clause",
     "靜態連結；FFmpeg 以 --enable-libdav1d 建置，提供 AV1 軟體解碼；由 vcpkg 建置。",
     "pkg:generic/dav1d@1.5.1"),
    ("SPDXRef-Package-unrar-source", "UnRAR (RARLAB source, bundled by unrar_sys)", "NOASSERTION",
     "NOASSERTION", "NOASSERTION", "LicenseRef-UnRAR",
     "靜態連結（C++）；RARLAB 自訂授權，與 GPL 不相容；版本待查 unrar_sys 原始碼。",
     None),
    ("SPDXRef-Package-SDL2", "SDL2 (bundled by sdl2-sys)", "2.32.10",
     "https://github.com/libsdl-org/SDL/archive/refs/tags/release-2.32.10.tar.gz",
     "NOASSERTION", "Zlib",
     "靜態連結；sdl2-sys 0.39.0 內附的 SDL 2.32.10 原始碼（SDL_version.h）。HIDAPI 採其 BSD 授權選項。",
     "pkg:generic/sdl2@2.32.10"),
]
for pid, name, ver, dl, lc, ld, cm, purl in extra:
    e = {"SPDXID": pid, "name": name, "versionInfo": ver, "downloadLocation": dl,
         "filesAnalyzed": False, "licenseConcluded": lc, "licenseDeclared": ld,
         "copyrightText": "NOASSERTION", "comment": cm}
    if purl:
        e["externalRefs"] = [{"referenceCategory": "PACKAGE-MANAGER", "referenceType": "purl",
                              "referenceLocator": purl}]
    packages.append(e)
    rels.append({"spdxElementId": spdxid(root["name"], root["ver"]),
                 "relationshipType": "DEPENDS_ON", "relatedSpdxElement": pid})

doc = {
    "spdxVersion": "SPDX-2.3", "dataLicense": "CC0-1.0", "SPDXID": "SPDXRef-DOCUMENT",
    # 版本跟著 Cargo.lock 的根套件走，升版時不用再改這支腳本
    "name": f"RY MangaReader {root['ver']} SBOM",
    "documentNamespace": f"https://example.invalid/spdx/ry-mangareader-{root['ver']}-" +
                         hashlib.sha256(lock.encode()).hexdigest()[:16],
    "creationInfo": {"created": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
                     "creators": ["Tool: tools_gen_sbom.py (generated from Cargo.lock)"],
                     "comment": "授權欄位為 NOASSERTION＝尚未驗證，不是『沒有授權』。"
                                "請以 cargo license / cargo about 補全；documentNamespace 發布前請改為專案自己的網址。"},
    "hasExtractedLicensingInfos": [{
        "licenseId": "LicenseRef-UnRAR", "name": "UnRAR license (RARLAB)",
        "extractedText": "TODO：請自 unrar_sys 原始碼中的 unrar 授權檔複製完整原文。重點：原始碼可用於任何軟體處理 RAR 壓縮檔，"
                         "但不得用來重建 RAR 壓縮演算法；散布修改版須聲明不得用於開發 RAR 相容壓縮程式。"}],
    "documentDescribes": [spdxid(root["name"], root["ver"])],
    "packages": packages, "relationships": rels,
}
json.dump(doc, sys.stdout, ensure_ascii=False, indent=1)
