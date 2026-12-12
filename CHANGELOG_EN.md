[繁體中文](CHANGELOG.md) | [English](CHANGELOG_EN.md)

# Changelog

## [2.1.0] - 2026-12-12

### New Features
- **Themes**: Light, Dark, or System, selectable from the **Theme** menu. The choice is saved.
- **File management**: while browsing thumbnails, use the right-click menu (Open, Delete, Cut, Copy, Paste) or keyboard shortcuts:
  - `Delete` to delete; `Ctrl + X` / `Ctrl + C` / `Ctrl + V` to cut / copy / paste.
  - While viewing images from a folder or playing a video, press `Delete` to delete the current file.
  - A confirmation always appears first (`Enter` to confirm, `Esc` to cancel). Confirmed items go to the Recycle Bin and are not permanently deleted.
  - After deleting, the next item opens automatically; if it was the last item, the view returns to thumbnail browsing.
  - Pasting a file with the same name never overwrites; the pasted file is renamed to `name (2).ext`.
- **AV1 video playback**.
- **Long-strip comics at full resolution**: tall webtoon-style images are no longer shrunk until they are unreadable.

### Improvements
- Opening network drives or folders with many files no longer freezes the window; "Reading folder…" is shown while the folder loads.
- Startup no longer hangs on offline network drives.
- PDFs larger than 256 MiB now get thumbnails (up to 512 MiB).
- When the thumbnail cache is full, the least recently viewed thumbnails are removed first, so folders you visit often keep their thumbnails.
- Faster seeking and rewinding in HEVC videos.
- Smoother double-page mode, file list search, ZIP page turning, and video playback; lower memory use when reading many PDFs.
- Menus no longer wrap in the English and Japanese interfaces.

### Bug Fixes
- Opening an AV1 video crashed the application.
- Clicking a menu or window over the reading view also turned the page.
- The Light theme had incorrect colors.
- The view did not refresh after delete, cut, copy, or paste.
- Chinese filenames inside ZIP archives appeared garbled (Big5, GBK, and Shift-JIS are now detected automatically).
- RAR / 7z archives containing a very large non-image file could not be opened at all.
- Archive thumbnails did not show the first page as seen when reading.
- Thumbnails of semi-transparent images became darker the second time they were shown.
- A page stayed in an error state if the file was briefly locked by another program (it is now retried automatically).
- In rare cases, all pages stayed on "Loading" forever.
- Symbolic-link and junction folders were not shown.
- Some GIF and animated WebP files played at the wrong speed.
- With a very large reading history, recently read progress could be lost.

## [2.0.1] - 2026-12-08

### New Features
- **Ctrl + ← / →** switches to the previous / next file, folder, or video, the same as the `|<` / `>|` buttons. Holding the keys does not skip repeatedly.
- **Video volume is remembered** when switching videos and after restarting the application.
- **Scroll the mouse wheel over a video to adjust volume** (up to increase, down to decrease).
- Space pauses / resumes video playback.
- While reading images, archives, PDFs, or folders: **P** starts / pauses / resumes the slideshow, **Ctrl + P** plays it in reverse.

### Improvements
- Better side-by-side layout in double-page mode and better grouping when the cover is shown separately.
- The application is a single exe with no separate DLLs (the Visual C++ Redistributable is still required).
- FFmpeg, used for video decoding, was upgraded to 7.1.5 to fix known security vulnerabilities.

### Bug Fixes
- Typing in the search box or the slideshow settings box also triggered shortcuts such as page turning, double-page toggle, or closing the file.
- Pressing Space right after clicking a button triggered that button again.

## [2.0.0] - 2026-12-06
- First official release.
