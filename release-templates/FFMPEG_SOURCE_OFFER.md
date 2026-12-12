# FFmpeg source availability and rebuild information

This file describes the intended source location for a Windows release. It is not a written offer or a completed legal commitment. The maintainer must verify that the source bundle matches the released executable and publish the actual source asset before distributing the binary.

## Windows x64 release

RY MangaReader v2.1.0 for Windows x64 uses FFmpeg 7.1.5 (upstream tag `n7.1.5`), licensed under GNU LGPL 2.1-or-later, statically linked using vcpkg triplet `x64-windows-static-md`. FFmpeg is configured with `--enable-libdav1d` and statically links dav1d 1.5.1 (BSD-2-Clause) for AV1 decoding.

- Matching source bundle: attached to the GitHub Release page for this exact application version (v2.1.0). No other download URL is asserted here.
- Bundle filename: `ffmpeg-7.1.5-source-for-RY_MangaReader.zip`
- If the bundle is not attached to that release, the corresponding source materials have not yet been published.
- Build and license evidence (`ffmpeg-license-evidence.txt`, `ffmpeg-config-evidence.txt`) are included in this ZIP.
- Rebuild instructions: `REBUILD-WINDOWS.md` inside the source bundle and the project `BUILDING.md`.
- dav1d license text: `licenses/native/dav1d-1.5.1/COPYING`.

The source bundle has not been independently rebuilt in a clean environment. Do not describe application relinking as verified until that validation has been completed and recorded. This file does not assert that LGPL static-link distribution requirements have been satisfied.

FFmpeg upstream source: https://github.com/FFmpeg/FFmpeg/tree/n7.1.5

This software is based in part on the work of the Independent JPEG Group.
