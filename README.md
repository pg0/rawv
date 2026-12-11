# rawv

A fast, minimal photo and RAW viewer for Windows. One executable, no installer.

- **Gallery**: a folder and its subfolders as film rolls; `N` shows all nested folders.
- **Viewer**: instant stepping with preloading, zoom at the pointer, fullscreen.
- **RAW**: shows the camera's embedded preview at once and, where that is small, the
  developed sensor data in full size. Developed images are cached on the computer.
- **Animated GIF and WebP** play in the viewer.
- **Drag out**: drag an image from the gallery into another program or the browser.
- **Rate, reject, rotate, delete**: stars and the reject mark are saved inside the photo file,
  rotation rewrites the EXIF orientation only, Delete moves the file to the recycle bin.
- **Crop**: drag over the picture, pick a shape (free, original, 1:1, 3:2, 4:3, 5:4, 16:9, phone wallpaper;
  click the chosen shape or the frame icon to turn all of them, 16:9 to 9:16), crop, then Save over the original or Save
  crop as a new file beside it.
- **Copy**: right-click the picture to copy it, its path or its file name.

Reads JPEG, HEIC, PNG, WebP, GIF, BMP, TIFF and the RAW formats `rawler` decodes (ARW, DNG, CR2,
NEF, RAF, RW2, ORF and more).

## Install

Download `rawv-windows-x64.zip` from the releases, unpack it anywhere, run `rawv.exe`.
Put the folder on the `PATH` to start it from a terminal.

### Make rawv the default viewer

Open a terminal in the unpacked folder and run:

```
rawv-cli register
```

This registers `rawv.exe` for JPEG, HEIC, PNG, WebP, GIF, BMP, TIFF and the RAW formats, for your
user only (no admin rights), and opens **Settings > Apps > Default apps > rawv**. Windows lets
only you change the default: pick rawv there for each file type, or right-click a photo,
**Open with > rawv > Always**.

Moved the folder? Run `rawv-cli register` again. `rawv-cli unregister` removes the entries.

```
rawv                    reopen the last folder
rawv C:\photos          open a folder
rawv C:\photos\a.arw    open a file; its folder becomes the image list
rawv --fullscreen ...
```

## Keys

| Key | Does |
|---|---|
| Space, Page Up / Down, Ctrl+Wheel | next / previous image |
| Arrows | move a zoomed-in image (settings: next / previous instead) |
| Wheel, `+` `-` | zoom (`W` swaps wheel and Ctrl+wheel) |
| `/` / `*` | fit to window / 100 % |
| `F`, double click | fullscreen |
| `1`-`5`, `0`, `X` | rate, remove the rating, reject |
| `R`, `L`, `U` | rotate right, left, 180° |
| `Delete` | move to the recycle bin |
| Drag, `C` | mark an area (Shift+drag when zoomed in), crop to it |
| `Ctrl+S`, `Ctrl+Shift+S` | Save: the crop replaces the original (JPEG, PNG); Save crop: a new file |
| `Ctrl+C`, `Ctrl+Shift+C`, right click | copy the image (or the marked part), its path; copy menu |
| `P` | RAW: camera preview / automatic / always full size |
| `N`, `T`, `S`, `A` | gallery: nested folders, thumbnail size, sort order, expand all |
| `O`, `,`, `H` | open folder, settings, all keys |
| `Esc`, `Q` | back, quit |

## Good to know

- Settings live in `%APPDATA%\rawv`, the thumbnail and RAW caches in `%LOCALAPPDATA%\rawv`.
  **Settings > Thumbnail and RAW caches > Clear** empties both.
- Ratings are XMP metadata written into the photo file itself; no sidecar files. A Sony RAW
  file without a rating field grows by about 3 KB the first time it is rated.
- A network share has no recycle bin: there, Delete asks first and then deletes for good.
- HEIC and HEIF (iPhone photos) are shown, but take no rating and rotate for the session only.
- Save crop writes `<name>_crop.jpg` beside the original (`_crop2` and so on when taken),
  as PNG for PNG and other lossless files; the copy carries no EXIF data. Save replaces a
  JPEG or PNG with its crop and moves the original to the recycle bin; a JPEG keeps its EXIF
  and XMP data. On a network share there is no recycle bin and the original is gone. Leaving
  a crop unsaved asks first.
- Not supported: AVIF, JPEG XL, colour management, lens corrections for developed RAW.

## Build

```
cargo build --release          # target/release/rawv.exe and rawv-cli.exe
cargo test --release
python tools/verify.py <photo-tree>    # drives the real window; see AGENTS.md
```
