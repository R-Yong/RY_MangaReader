RY MangaReader v2.1.0 — Windows x64
==================================

Run RY_MangaReader.exe. If Windows reports a missing VCRUNTIME140.dll, install the Microsoft Visual C++ Redistributable (x64):
https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist

LICENSE                         RY MangaReader project license (MPL-2.0)
THIRD_PARTY_NOTICES.md          Third-party inventory and separate license notices
licenses/                       Collected third-party license texts (include only after review)
ffmpeg-license-evidence.txt     Evidence for the FFmpeg build used by this release
ffmpeg-config-evidence.txt      Recorded FFmpeg build configuration evidence

RY MangaReader uses FFmpeg 7.1.5 under GNU LGPL 2.1-or-later, statically linked for Windows x64, together with dav1d 1.5.1 (BSD-2-Clause) for AV1 decoding. The recorded build configuration evidence identifies GPL, version3, and nonfree options as disabled. The matching FFmpeg source bundle is intended as a separate asset for the same release. Verify its presence and version on the release page; this ZIP alone does not establish that source materials have been published:

  ffmpeg-7.1.5-source-for-RY_MangaReader.zip

If that asset is not present in the release, the corresponding source materials have not yet been published. See THIRD_PARTY_NOTICES.md and the release page for the source location and rebuild status.

This software is based in part on the work of the Independent JPEG Group.

Copyright (c) 2026 R-Yong. The project license does not replace the separate licenses of third-party components listed in THIRD_PARTY_NOTICES.md.
