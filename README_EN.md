[繁體中文](README.md) | [English](README_EN.md)
# RY MangaReader

A comic, image, PDF, video, and text document reader for Windows x64, written in Rust with egui.

RY MangaReader supports folders, ZIP/CBZ, RAR/CBR, and 7z/CB7 archives, as well as text documents: TXT, Markdown (MD), Word (DOCX, DOC), and ODT, with automatic encoding detection. FFmpeg (LGPL build) and SDL2 are statically linked. See the [License](#license) section and `THIRD_PARTY_NOTICES.md` for third-party license information.

## Features

- Supports JPG, PNG, GIF, BMP, WebP, TIFF, PSD / PSB, AVIF, JPEG XL, and SVG / SVGZ images, plus CLIP STUDIO PAINT .clip files (shown through their canvas preview).
- Supports PDF reading with page-by-page rendering and thumbnail previews.
- Supports text documents: TXT, LOG, Markdown (MD, shown with formatting), Word (DOCX, DOCM, DOC), and ODT. Encodings such as UTF-8, UTF-16, Big5, GBK, Shift-JIS, and EUC-KR are detected automatically and can also be chosen manually.
- Supports video formats including WebM, FLV, MPG/MPEG, MKV, AVI, WMV, RMVB, MP4, and MOV, using FFmpeg for decoding.
- Supports folders and ZIP / CBZ, RAR / CBR, and 7z / CB7 archives.
- Chinese and Japanese filenames inside ZIP archives are decoded automatically (Big5, GBK, or Shift-JIS), so older archives no longer show garbled names.
- Folder tree and file list on the left, with thumbnail browsing on the right. The file list can be filtered with the search box.
- Sort files by name, type, modification date, or file size, in ascending or descending order.
- Automatically saves settings and reading progress.
- Supports single-page and double-page viewing, separate cover display, and left-to-right / right-to-left page arrangement.
- Supports image viewing and animated GIF / animated WebP playback.
- A magnifier can be toggled while reading (middle mouse button or the 🔍 toolbar button); its zoom and size are set in **View → Magnifier Settings…**.
- Favorites: right-click a folder, image, archive, video, or PDF to add it, then open it with one click from the **Favorites** panel in the sidebar.
- Image Info window: shows the format, original size, displayed size, and file size of the current image.
- The folder tree expands and scrolls to the folder you are reading or browsing.
- Supports video playback, volume control, seeking, and fast forward / rewind, including AV1 video.
- File management: while browsing thumbnails, delete, cut, copy, and paste files from the right-click menu or with keyboard shortcuts. Deleted items always go to the Recycle Bin, after a confirmation prompt.
- Multi-select thumbnails with `Ctrl + click`, `Shift + click`, or by dragging a selection box from empty space; cut, copy, or delete many items at once.
- Image resize filter: 8 resampling algorithms (including Lanczos3 and HALFTONE), scaling by percentage or to a target width and height. Brightness, contrast, gamma, and auto levels (useful for washed-out scans) can also be adjusted.
- `Ctrl + mouse wheel` zoom: zoom images while reading, or resize thumbnails while browsing; the status bar shows the percentage.
- Themes: Light, Dark, or System, selectable from the **Theme** menu. The same menu adjusts the size of the whole interface.
- The interface is available in Traditional Chinese, Simplified Chinese, English, and Japanese.

### Data Storage Locations

- Settings and reading progress: `%APPDATA%\RY_MangaReader\state.txt`
- Thumbnail disk cache: `%LOCALAPPDATA%\RY_MangaReader\thumbnail_cache`
  - Maximum size: 3 GB.
  - Can be cleared from **File → Delete Thumbnail Cache**.
- Temporary files used when extracting RAR / 7z archives are stored in randomly named folders under `%TEMP%`, with names beginning with `RY_MangaReader-`.
  - These folders are removed when the archive is closed or the application exits.

## Download and Installation

Go to the GitHub Releases page and download the latest version.

**Windows x64**

1. Download `RY_MangaReader-v2.4.0-windows-x64.zip`.
2. Extract the ZIP archive.
3. Run `RY_MangaReader.exe`.

The Microsoft Visual C++ Redistributable (x64) is required. If the application reports that `VCRUNTIME140.dll` is missing, install the redistributable first.

RY_MangaReader-v2.4.0-windows-x64.zip

SHA-256: d33a3bc0d4067c7a2a5493ef491e76e29985bdd2998dba59973b515c19d75965

## User Interface

<img width="2168" height="1433" alt="a" src="https://github.com/user-attachments/assets/da8970f8-e6a8-4fe3-9b06-08a0fc615195" />
<img width="2119" height="1373" alt="b" src="https://github.com/user-attachments/assets/d0d7e45d-c577-40b8-a53b-978e07b0f9ed" />

### Upper Left: Folder Tree

- Displays the folder hierarchy.
- Select a folder to switch to it and show its thumbnails on the right.
- When you open a file or change folders, the tree expands to the current location and scrolls to it (it never collapses folders on its own). Turn this off with **View → Folder Tree Follows Location**.
- Right-click a folder for **Add to Favorites** / **Remove from Favorites** or **Collapse All**.

### Middle Left: Favorites

Check **View → Favorites** to show the Favorites panel between the folder tree and the file list. Drag the divider below it to change its height.

- Right-click an item in the thumbnails, the file list, or the folder tree and choose **Add to Favorites** or **Remove from Favorites**. With several items selected, all of them are added or removed at once.
- Click an item in the panel to open it: folders are browsed, archives and PDFs resume from the saved page, images open their folder at that image, and videos start playing.
- Right-click an item in the panel for **Open**, **Open Containing Folder**, or **Remove from Favorites**.
- After clicking an item in the panel, `Delete` only removes it from the Favorites list and never deletes the file. Once you click outside the panel, `Delete` deletes files as usual.
- Items that cannot be found (for example, on a disconnected external drive) are shown struck through in gray; they are never removed automatically.

### Lower Left: Current Folder Contents

- Displays images, PDFs, archives, and subfolders.
- Select a file to open it, or select a folder to enter it.
- Select `..` to go up one directory.
- When an archive is open, this list displays the files inside the archive. Select an item to jump to that page.
- Select `..` while browsing an archive to close it and return to thumbnail browsing.
- Sorting options are available at the top of the list.

### Right Side: Thumbnails and Reading View

When no file is open, the right side displays thumbnails for images, videos, PDFs, archives, and folders.

- Video thumbnails use the first frame.
- PDF thumbnails show the first page.
- Folder thumbnails use the first image found inside the folder.
- Double-click a thumbnail to open the file or enter the folder.
- Hover over a thumbnail to see its modification date and file size.
- Adjust thumbnail size using the control in the upper-right corner, or hold `Ctrl` and scroll the mouse wheel (up to enlarge, down to shrink).
- Right-click a thumbnail to open, delete, cut, copy, or paste. Right-click empty space to paste.
- Select multiple items: `Ctrl + click` adds or removes an item, `Shift + click` selects a range, or hold the left button on empty space and drag a selection box. Click empty space to clear the selection.

### File Management

- A confirmation dialog always appears before deleting: press `Enter` to confirm or `Esc` to cancel. Confirmed items are moved to the Recycle Bin, not permanently deleted.
- While viewing images from a folder or playing a video, press `Delete` to delete the current file. The next item opens automatically; if it was the last item, the view returns to thumbnail browsing. Individual pages inside archives cannot be deleted.
- Cut, copy, and paste work only within this application and do not share the Windows Explorer clipboard. Several selected items can be handled at once.
- When deleting several items, the confirmation dialog shows the item count and the first few file names.
- When pasting, a file with the same name is never overwritten; the pasted file is renamed to `name (2).ext`.
- Cutting across drives copies the file first, then moves the source to the Recycle Bin.

When a file is opened, the right side switches to the reading or video playback view.

### Filter

Check **View → Filter** to show the filter panel in the sidebar below the file list. Drag the divider above it to change its height. Unchecking the menu item or hiding the sidebar hides the panel.

- With **Enable filter** checked, images are resized according to the settings before display. Original files are never modified.
- Resize by: Scale (10%–400%), Width, height (fit within the given size, keeping the aspect ratio), Width, or Height.
- Resize filter: Nearest neighbor, HALFTONE, Box average, Lanczos3, Bicubic, Bilinear, Box average + light sharpen, Box average + strong sharpen.
- GIF and animated WebP animations, videos, and PDFs are never filtered; the panel is locked while one of them is open.
- The filter sets the pixel size of the decoded image. The display is still scaled afterwards by Fit to window / Fit width / Original size.
- The **Tone** section in the lower part of the panel adjusts brightness and contrast (-100 to 100) and gamma (0.20 to 5.00). **Auto Levels** stretches washed-out or dark scans to the full black-to-white range. Tone adjustment and resizing can be enabled separately.

### Magnifier Settings and Image Info

- **View → Magnifier Settings…** has two sliders for the zoom (1.5× to 8×) and the size of the square magnifier (100 to 600 px). The settings are saved.
- **View → Image Info** opens a small window. While reading, it shows the current page's name, location, page number, format (detected from the file header), original size, file size, and displayed size (after the filter). While playing a video, it shows the duration; while browsing, it shows the selected item's size and modification date.

### Interface Size

**Theme → Interface Size** adjusts the size of the whole interface (menus, text, buttons) with a slider or the Smaller / Reset / Larger buttons, from 50% to 300%. The setting is saved.

### Reading Text Documents

- Select a TXT, MD, DOCX, DOC, or ODT file to open it. The content scrolls continuously.
- The status bar shows the encoding, text size, and reading progress. The encoding of plain text and Markdown files is detected automatically; if the text is garbled, pick the right one from the **Encoding** menu.
- Drag with the left mouse button to select text, and press `Ctrl + C` to copy it.
- Web links open in the system browser (http, https, and mailto only). Links inside the document scroll to their target.
- The reading position is remembered, so the document reopens where you left off.

## Controls

| Key / Action | Function |
|---|---|
| `→` / Space | Next page; advances one spread in double-page mode |
| `←` | Previous page; goes back one spread in double-page mode |
| `Shift + ←` / `Shift + →` | Move one page or one spread, depending on the current viewing mode |
| `PageDown` / `PageUp` | Move forward / backward by 10 pages; stops at the first or last page |
| `Home` / `End` | First page / last page |
| Left / right mouse button (while reading) | Next page / previous page |
| `←` `→` `↑` `↓` (thumbnail browsing) | Move the selection; the view scrolls automatically |
| `Enter` (thumbnail browsing) | Open the selected file |
| `Home` / `End` (thumbnail browsing) | Select the first / last item |
| `Ctrl + click` (thumbnail browsing) | Add or remove the item from the selection |
| `Shift + click` (thumbnail browsing) | Select the range from the last clicked item |
| Drag from empty space (thumbnail browsing) | Select items with a selection box |
| `Shift + ←` `→` `↑` `↓` / `Shift + Home` / `Shift + End` (thumbnail browsing) | Extend or shrink the selection |
| `Ctrl + A` (thumbnail browsing) | Select all |
| `Backspace` | While viewing an image, archive, or folder: close it and return to thumbnails. While browsing thumbnails: go to the parent folder and select the folder just left |
| `Esc` | In fullscreen: exit fullscreen. While reading or playing: close and return to thumbnails |
| `Delete` | While browsing thumbnails: delete all selected items. While viewing folder images or playing a video: delete the current file (a confirmation prompt appears first; items go to the Recycle Bin) |
| `Enter` / `Esc` (delete confirmation) | Confirm / cancel the deletion |
| `Ctrl + X` (thumbnail browsing) | Cut all selected items |
| `Ctrl + C` (thumbnail browsing) | Copy all selected items |
| `Ctrl + V` (thumbnail browsing) | Paste into the current folder (renamed automatically if the name exists; never overwrites) |
| Middle mouse button (while reading) | Toggle the magnifier |
| `F5` | Refresh the current folder |
| `S` | Toggle double-page view (single-page view is the default) |
| `R` | Change double-page arrangement (right-to-left / left-to-right); affects only the left-right placement of the two pages |
| `C` | Toggle separate cover display; in double-page mode, the cover is displayed alone with a blank page beside it |
| `1` / `2` / `3` | Fit to window / fit to width / original size (switching resets the zoom to 100%) |
| `Ctrl + mouse wheel` | While reading: zoom the image in / out around the pointer (10% per step). While browsing: change the thumbnail size |
| `Ctrl + 0` | While reading: reset the zoom to 100%. While browsing: reset the thumbnail size |
| `Ctrl + Shift + +` / `Ctrl + Shift + -` | Enlarge / shrink the whole interface |
| `F11` | Toggle fullscreen |
| `Ctrl + O` | Open file |
| `P` | After opening an image, archive, or folder: start / pause / resume forward slideshow. If reverse playback is active, pressing `P` switches to forward playback |
| `Ctrl + P` | Start / pause / resume reverse slideshow. If forward playback is active, pressing `Ctrl + P` switches to reverse playback |
| `Ctrl + ←` / `Ctrl + →` | Switch to the previous / next file, folder, or video. Holding the keys does not repeatedly skip items |

### Text Document Controls

- `↑` / `↓`: scroll a few lines. The mouse wheel also scrolls.
- `←` / `→`, `PageUp` / `PageDown`, Space: previous / next page.
- `Home` / `End`: start / end of the document.
- `Ctrl + mouse wheel`: change the text size (50%–400%); `Ctrl + 0` resets it to 100%.
- `Ctrl + ←` / `Ctrl + →`: previous / next document in the same folder.
- `Delete`: delete the current document (a confirmation prompt appears first; it goes to the Recycle Bin).

### Video Playback Controls

- `←` / `→`: Rewind / fast-forward by 1 second per press; holding the key continues seeking.
- `↑` / `↓`: Adjust volume.
- Bottom volume slider: Adjust volume.
- Space or clicking the video: Pause / resume playback.
- Scroll the mouse wheel over the video: Adjust volume (scroll up to increase, down to decrease).
- Bottom progress bar: Drag to seek.
- `|<` / `>|`: Switch to the previous / next video in the same folder.

Video volume is retained when switching between videos and is remembered after restarting the application.

**Note: Videos cannot be played directly from inside archives.**

### Other Reading Behavior

- Landscape pages (width greater than height) are automatically displayed as single pages.
- Reading progress, the last browsed folder, double-page mode, cover display, page direction, zoom, and sorting preferences are saved.

## Continuous Reading

- At the last page, pressing **Next Page** automatically opens the next archive / folder and starts from its first page.
- At the first page, pressing **Previous Page** opens the previous archive / folder and starts from that source's first page.
- The order of next / previous sources follows the current sorting settings:
  - When reading an archive, navigation switches between archives in the same folder.
  - When reading a folder, navigation switches between other folders at the same directory level.
- Folders and archives that contain no images are skipped automatically.
- The status bar displays a message when the first or last item has been reached.
- A delay of approximately 0.5 seconds is applied between source switches to prevent holding a key from skipping through multiple books.

## Sorting

Sorting is applied consistently to the left-side file list, thumbnails, and page order when browsing folders or individual images.

- Sort by name, type, modification date, or file size.
- Each sorting method supports ascending and descending order.
- Type is determined by file extension; files of the same type are then sorted by name.
- Folders are always listed before files.
- Pages inside ZIP / RAR / 7z archives are sorted naturally by filename. For example, `page2` comes before `page10`.

## Known Limitations

### Archives

- Archive thumbnails use the first page as shown when reading (natural filename order).
- Thumbnail generation may take longer for large solid RAR / 7z archives.
- Files inside archives that are not displayed (videos, PDFs, and so on) are skipped and do not prevent the archive from opening.
- Password-protected archives, split archives, LZH, and CAB are not currently supported.
- Videos inside archives cannot be played.

### Images and Animation

- GIF animations play automatically and restart from the beginning when changing pages.
- To prevent excessive memory use, GIFs with too many frames or very large dimensions are only played partially, up to approximately 300 frames.
- Animated GIF and animated WebP playback are supported.
- Slideshow playback waits for the current page's animation to finish before moving to the next page.
- Animated thumbnails display only the first frame.
- For PSD / PSB, only the merged image Photoshop stores when saving is shown; layers are not processed. Files saved with "Maximize Compatibility" turned off may have no merged image. RGB, Grayscale, CMYK, Indexed, and Bitmap modes are supported; Lab and Multichannel are not.
- CLIP STUDIO PAINT .clip files show only the canvas preview stored in the file; for large canvases the preview is scaled down (a 6031×6853 canvas has a preview of about a quarter of that size).
- AVIF and JPEG XL show only the first frame and do not animate; AVIF transparency is not kept. HEIC is not supported.
- SVG is drawn on a white background at a resolution that suits the screen (long side at least 2048 and at most 8192 pixels), so the original size in Image Info is the drawn size. Animations and scripts in SVG are not run. For safety, external files and URLs referenced by an SVG are not loaded; only images embedded in the file are shown. Text uses the fonts installed on the system.
- GIF and animated WebP animations are not filtered.

### PDF

- PDF rendering is implemented in pure Rust.
- Password-protected PDFs are not currently supported.
- Some advanced transparency effects or non-embedded fonts may not render correctly.
- Maximum PDF file size: 512 MiB.
- PDFs are not filtered.
- Maximum number of pages: 20,000.
- Pages are rendered in the background, with a maximum width or height of 4096 pixels.

### Text Documents

- The older Word format (.doc, 97–2003) shows text only, without formatting or images; table cells are separated by tabs. Word 95 and earlier, password-protected files, and RTF are not supported.
- Word and ODT files are laid out again for reading. Pages, headers and footers, fonts, text colors, and columns are not kept.
- Very short files without an encoding mark (for example, a Big5 file with only a few characters) may be detected incorrectly; choose the encoding manually.
- Markdown images are read only from local files given by a relative path. Web images are not downloaded, and HTML and scripts are not run.
- Right-to-left text such as Arabic and Hebrew, and scripts that need shaping such as Hindi, are decoded correctly but not laid out correctly.
- Plain text files are limited to 32 MiB; Word and ODT files are limited to 256 MiB.
- Thumbnail browsing shows only the file type, not the content. Text documents inside archives are not shown.

### Video

- Video decoding uses a minimal FFmpeg build statically linked into the application.
- The build includes FFmpeg's built-in decoders plus dav1d for AV1 decoding. No other third-party decoding libraries (such as libvpx) are included.
- AV1 is decoded in software, so high-resolution AV1 video may not play smoothly on older computers.
- Actual playback support depends on the video's encoding format and the decoders included in the build.

### Offline Operation and Network Limitations

This software is a standalone, offline application. All operations are performed locally on the user's device, and no user account or password is provided or required. It does not support online content browsing or streaming, and cannot access comics, images, or videos hosted on the internet. It only supports opening and viewing files stored locally on the user's device.

## License

<!-- LICENSE:START -->
This project is licensed under the Mozilla Public License 2.0 (MPL-2.0), which provides file-level copyleft and includes patent license provisions.

Copyright (c) 2026 R-Yong
<!-- LICENSE:END -->

MPL-2.0 applies only to this project's own source code. Third-party components remain subject to their respective licenses. See `THIRD_PARTY_NOTICES.md` and the accompanying license files.

### FFmpeg

The Windows x64 version of this software uses FFmpeg 7.1.5 libraries, including:

- libavcodec
- libavformat
- libavutil
- libavfilter
- libavdevice
- libswscale
- libswresample

FFmpeg is licensed under LGPL 2.1-or-later and is statically linked into the executable.

The corresponding FFmpeg 7.1.5 source ZIP (`ffmpeg-7.1.5-source-for-RY_MangaReader.zip`) is attached to each version's [GitHub Release](https://github.com/R-Yong/RY_MangaReader/releases) page for users to obtain and inspect. Verification that the source package corresponds to the released executable, the ability to relink the application, and compliance with LGPL distribution requirements should be assessed against the actual released source, build materials, and license documents. Providing the source package alone does not mean that all of these matters have been fully verified.

FFmpeg is not developed by this project. FFmpeg is a trademark of Fabrice Bellard.

### Other Third-Party Components

- This software is based in part on the work of the Independent JPEG Group.
- **dav1d**: AV1 decoding uses VideoLAN's dav1d, licensed under BSD-2-Clause and statically linked into the executable.
- **UnRAR**: RAR extraction uses RARLAB's UnRAR source code, compiled through the `unrar` crate. It may be used for extraction, but must not be used to recreate the RAR compression algorithm. Copyright belongs to Alexander Roshal.

The main third-party packages and their versions are listed in `THIRD_PARTY_NOTICES.md` and `SBOM.spdx.json`. Refer to each package's own license for its applicable terms.

This reader was independently designed and written based on its intended functionality. It does not include code, icons, or assets from other reading applications.
