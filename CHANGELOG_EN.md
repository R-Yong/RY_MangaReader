[繁體中文](CHANGELOG.md) | [English](CHANGELOG_EN.md)

# Changelog

## [2.4.0] - 2026-12-30

### New Features
- **Text document reading**: open TXT, LOG, Markdown (MD), Word (DOCX, DOCM, DOC), and ODT files directly.
  - Markdown is shown with its formatting: headings, bold, italic, strikethrough, lists, check boxes, quotes, code, tables, images, links, and footnotes.
  - Word (DOCX) and ODT show headings, text styles, numbering and bullets, tables, images, links, and footnotes. The older DOC format shows text only.
  - Text encoding is detected automatically: UTF-8, UTF-16, UTF-32, Big5, GBK / GB18030, Shift-JIS, EUC-JP, EUC-KR, and more. If the guess is wrong, choose the encoding from the status bar.
  - Characters missing from the main font (Simplified Chinese, Korean, Thai, symbols, and so on) are shown with other system fonts.
  - `Ctrl + mouse wheel` changes the text size (50%–400%), text can be selected and copied, the reading position is remembered, and `Ctrl + ←` / `Ctrl + →` switches to the previous / next document in the folder.

### Changes
- Updated the ZIP library zip to 9.10.1.

## [2.3.1] - 2026-12-23

### Changes
- Updated the 7z library sevenz-rust2 to 0.30.0: the memory limit now also covers header parsing, so malicious or damaged 7z files are rejected earlier.
- Updated trash, the library that moves files to the Trash on macOS, to 5.4.2.

## [2.3.0] - 2026-12-14

### New Features
- **More image formats**: TIFF (including the CCITT G4 compression common in black-and-white scans), PSD / PSB (merged image), AVIF, JPEG XL, SVG / SVGZ (vector images, drawn at a resolution that suits the screen), and CLIP STUDIO PAINT .clip files (canvas preview). Formats are detected from the file header, so files with the wrong extension still open.
- **Favorites**:
  - Right-click a folder, image, archive, video, or PDF in the thumbnails, the file list, or the folder tree and choose **Add to Favorites** / **Remove from Favorites**. Works with multiple selection.
  - **View → Favorites** shows the Favorites panel in the sidebar between the folder tree and the file list; its height can be dragged. Click an item to open it; right-click to open its folder or remove it.
  - Items that cannot be found are shown struck through in gray and are never removed automatically.
  - After clicking an item in the panel, `Delete` removes it from Favorites only; the file is never deleted.
- **Tone adjustment**: the filter panel adds brightness, contrast, gamma, and auto levels, which can be enabled separately from resizing.
- **Magnifier settings**: **View → Magnifier Settings…** sets the zoom (1.5× to 8×) and size (100 to 600 px).
- **Image Info**: **View → Image Info** shows the current image's format, original size, displayed size, file size, and more.
- **Folder tree follows the current location**: when you open a file or change folders, the tree expands and scrolls to the current location. It can be turned off in the **View** menu. The tree's right-click menu adds **Collapse All**.

### Changes
- Updated chrono to 0.4.46.

## [2.2.0] - 2026-12-13

### New Features
- **Image resize filter**: open it from **View → Filter**. The panel sits in the sidebar below the file list, and its height can be dragged.
  - Resize images by percentage (10%–400%) or to a given width and height; original files are never modified.
  - 8 algorithms: Nearest neighbor, HALFTONE, Box average, Lanczos3, Bicubic, Bilinear, Box average + light sharpen, Box average + strong sharpen.
  - GIF and animated WebP animations, videos, and PDFs are never filtered; the panel is locked while one is open.
- **Multi-select thumbnails**:
  - `Ctrl + click` to add or remove, `Shift + click` to select a range, drag a selection box from empty space, `Ctrl + A` to select all, `Shift + arrow keys / Home / End` to extend the selection.
  - Cut, copy, and delete apply to all selected items; the delete confirmation shows the item count and the first few file names.
- **Paste from empty space**: right-click empty space in the thumbnail view (including empty folders) to paste.
- **`Ctrl + mouse wheel` zoom**:
  - While reading, zoom the image in or out around the pointer (10% per step, 10%–800%). The status bar shows the percentage, and `Ctrl + 0` resets it to 100%.
  - While browsing thumbnails, change the thumbnail size; `Ctrl + 0` restores the default size.
- **Interface size**: **Theme → Interface Size** adjusts the size of the whole interface (50%–300%) with a slider or the Smaller / Reset / Larger buttons, and the setting is saved. Shortcuts: `Ctrl + Shift + +` / `Ctrl + Shift + -`.

### Changes
- The shortcuts for scaling the whole interface changed from `Ctrl + +` / `Ctrl + -` to `Ctrl + Shift + +` / `Ctrl + Shift + -`.
- `Ctrl + 0` no longer resets the interface size; it now resets the zoom of the reading view and thumbnails. To reset the interface size, use **Reset** under **Theme → Interface Size**.

### Bug Fixes
- Opening a solid 7z archive containing a large non-image file such as a video (for example, 2.7 GB) closed the application after "Extracting…", and the archive had no thumbnail.
- Some error messages (for example, a damaged PDF, a video that cannot be played, or too much non-image data in an archive) were shown in Traditional Chinese in the Simplified Chinese, English, and Japanese interfaces.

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
