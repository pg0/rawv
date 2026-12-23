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
- **LUT**: `D` in the viewer opens a panel to pick a folder of `.cube` files and apply one to
  every picture, at any strength. `V` turns it on and off.
- **RAW develop**: the same panel has exposure, temperature, tint, contrast, highlights, shadows
  and saturation for RAW files, remembered for each photo. Double click a slider to reset it.
- **Save copy**: writes the picture with its RAW settings and LUT as a new JPEG. The original
  files are not changed.

Reads JPEG, HEIC, PNG, WebP, GIF, BMP, TIFF, SVG (also `.svgz`) and the RAW formats `rawler`
decodes (ARW, DNG, CR2, NEF, RAF, RW2, ORF and more).

## Install

Download `rawv-windows-x64.zip` from the releases, unpack it anywhere, run `rawv.exe`.
Put the folder on the `PATH` to start it from a terminal.

### Make rawv the default viewer

Open a terminal in the unpacked folder and run:

```
rawv-cli register
```

This registers `rawv.exe` for JPEG, HEIC, PNG, WebP, GIF, BMP, TIFF, SVG and the RAW formats, for
your user only (no admin rights), and opens **Settings > Apps > Default apps > rawv**. Windows lets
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
| `D`, `V`, `Ctrl+E` | LUT and RAW develop panel, LUT on / off, Save copy |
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
- SVG files are drawn on white with a long edge of 4096 pixels. They take no rating and rotate for
  the session only. Images they link to as files or web addresses are not loaded.
- Save crop writes `<name>_crop.jpg` beside the original (`_crop2` and so on when taken),
  as PNG for PNG and other lossless files; the copy carries no EXIF data. Save replaces a
  JPEG or PNG with its crop and moves the original to the recycle bin; a JPEG keeps its EXIF
  and XMP data. On a network share there is no recycle bin and the original is gone. Leaving
  a crop unsaved asks first.
- A LUT shows in the viewer only, not on gallery thumbnails. Save crop and Copy image carry
  it; Save over the original never does. Save copy writes `<name>_look.jpg` without EXIF data
  (transparent parts black, an animation's first frame).
- RAW settings are kept in `%APPDATA%\rawv\develop.json`, never in or beside the photo. A photo
  is known by its path and modification time, so a moved or renamed photo starts without
  settings (moving it back restores them). Rating and rotating in rawv keep them.
- A photo with settings is shown developed, whatever `P` says; the info line marks it
  "adjusted". Save copy, Save crop and Copy image carry the settings; gallery thumbnails and
  copying from the gallery do not. Fullscreen hides the panel unless `D` opens it there.
- While the panel is open on a RAW file, or the file has settings, rawv holds its sensor data
  in memory: 6 bytes a pixel (about 150 MB for 24 MP).
- While a LUT is chosen or its panel is open, rawv keeps the decoded pictures a second time in
  memory: about 100 MB for each 24 MP picture, up to five pictures.
- Not supported: AVIF, JPEG XL, colour management, lens corrections for developed RAW.

## Build

```
cargo build --release          # target/release/rawv.exe and rawv-cli.exe
cargo test --release
python tools/verify.py <photo-tree>    # drives the real window; see AGENTS.md
```
