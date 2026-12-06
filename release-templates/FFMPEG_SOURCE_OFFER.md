# FFmpeg source availability and rebuild information

This file describes the intended source location for a Windows release. It is not a written offer or a completed legal commitment. The maintainer must verify that the source bundle matches the released executable and publish the actual source asset before distributing the binary.

## Windows x64 release

RY MangaReader v2.0.0 for Windows x64 uses FFmpeg 7.1.5 (upstream tag `n7.1.5`), licensed under GNU LGPL 2.1-or-later, statically linked using vcpkg triplet `x64-windows-static-md`.

- Matching source bundle: to be identified on the GitHub Release page for this exact application version. No download URL is asserted here.
- Bundle filename: `ffmpeg-7.1.5-source-for-RY_MangaReader.zip`
- A source bundle is currently present in the maintainer's local release-preparation directory. Its final review, correspondence to the released executable, and public upload remain unconfirmed.
- Build and license evidence must be reviewed and included with the applicable release materials.
- Rebuild instructions: `REBUILD-WINDOWS.md` inside the verified bundle and the project `BUILDING.md`.

The source bundle has not been independently rebuilt in a clean environment. Do not describe application relinking as verified until that validation has been completed and recorded. This file does not assert that LGPL static-link distribution requirements have been satisfied.

FFmpeg upstream source: https://github.com/FFmpeg/FFmpeg/tree/n7.1.5

This software is based in part on the work of the Independent JPEG Group.

macOS is used privately by the author and is not a supported or downloadable release platform.
