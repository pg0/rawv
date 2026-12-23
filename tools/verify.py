"""Drives the real rawv window through scripted sessions and checks the resulting state.

Usage: python tools/verify.py PHOTO_TREE [--keep] [--only NAME]

PHOTO_TREE is a folder made by tools/make_test_photos.py. Each session works on a fresh
copy of it with its own settings folder, so nothing outside the temp folder is touched.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import winreg
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
RAWV = REPO / "target" / "release" / "rawv.exe"
CLI = REPO / "target" / "release" / "rawv-cli.exe"
ICON = REPO / "assets" / "rawv.ico"

# Window points for a fresh 1500x950 window at thumbnail scale 1.
FIRST_FRAME = "246,115"
SECOND_FRAME = "372,115"
SECOND_ROLL_TITLE = "60,299"
CENTER = "750,475"
NEXT_BUTTON = "1465,475"
CLOSE_BUTTON = "1469,31"
CLEAR_CACHES_BUTTON = "803,466"
ARROW_KEYS_LIST = "803,379"
NEXT_PREVIOUS_CHOICE = "747,430"
# The crop bar while an area is marked, with the info line shown.
CROP_BUTTON = "917,864"
# The context menu after a right click at CENTER.
COPY_IMAGE_ITEM = "790,493"
COPY_PATH_ITEM = "790,516"
COPY_NAME_ITEM = "790,539"
# The look panel beside the viewer, with a folder of two LUTs.
SWAP_ENTRY = "1300,137"
STRENGTH_FULL = "1475,197"
STRENGTH_HALF = "1364,197"
SAVE_COPY_BUTTON = "1366,294"
# A 6000x4000 picture fitted to the window spans x 37.5..1462.5 and y 0..950.
LANDSCAPE_DRAG = "drag:300,200,700,500"

failures = []


def check(name, condition, detail=""):
    print(f"  {'PASS' if condition else 'FAIL'}  {name}" + (f"  ({detail})" if detail and not condition else ""))
    if not condition:
        failures.append(name)


class Session:
    """One run of the app on a fresh copy of the photo tree."""

    def __init__(self, source, work):
        self.work = Path(work)
        self.photos = self.work / "shoot"
        shutil.copytree(Path(source) / "shoot", self.photos)
        self.data = self.work / "data"
        self.data.mkdir()
        self.dump_file = self.work / "state.jsonl"

    def run(self, target, steps, extra=("--offscreen",)):
        """Runs the app off screen; every `dump` step yields one state dict."""
        if self.dump_file.exists():
            self.dump_file.unlink()
        script = ";".join(step.replace("dump", f"dump:{self.dump_file}") if step == "dump" else step for step in steps)
        env = dict(os.environ, RAWV_DATA_DIR=str(self.data))
        result = subprocess.run(
            [str(RAWV), str(target), "--timing", "--script", script, *extra],
            env=env, capture_output=True, text=True, timeout=180,
        )
        self.stderr = result.stderr
        if not self.dump_file.exists():
            return []
        return [json.loads(line) for line in self.dump_file.read_text(encoding="utf-8").splitlines()]

    def timing(self, label):
        for line in self.stderr.splitlines():
            if line.startswith(f"timing {label} "):
                return float(line.split()[2])
        return None


def cli(*arguments):
    return subprocess.run([str(CLI), *map(str, arguments)], capture_output=True, text=True, encoding="utf-8", timeout=120).stdout


def probe(path, field="orientation"):
    for line in cli("probe", path).splitlines():
        if line.startswith(field + " "):
            return int(line.split()[1])
    return None


def gallery(session):
    states = session.run(session.photos, [
        "dump",
        "right", "right", "down", "dump",
        "select-first", "dump", f"drag:{SECOND_FRAME},700,600", "dump", f"right-click:{SECOND_FRAME}", "show-in-folder", "dump", "escape", "page-down", "dump", "select-last", "dump",
        "select-first", "right", "right", "down",
        "toggle-all", "dump", "toggle-all", "toggle-all", "dump",
        "sort", "dump", "sort", "sort", "sort",
        "thumb-size", "dump", "thumb-size", "thumb-size",
        "thumbs-larger", "dump", "thumbs-smaller",
        f"move:{CENTER}", "ctrl-wheel:1", "dump", "ctrl-wheel:-1",
        f"click:{SECOND_ROLL_TITLE}", "dump",
        "parent", "dump",
        "quit",
    ])
    check("gallery: fifteen state dumps", len(states) == 15, f"got {len(states)}")
    if len(states) != 15:
        return
    first, selected, home, dragged, shown, paged, end, expanded, collapsed, sorted_desc, medium, larger, wheel, entered, parent = states
    titles = [roll["title"] for roll in first["rolls"]]
    counts = [roll["images"] for roll in first["rolls"]]
    check("gallery: folder and subfolders become rolls",
          titles == ["shoot", "2026-05 Berlin", "2026-06 Wedding", "archive", "empty", "odd files", "raw only", "small preview"], str(titles))
    check("gallery: image counts per roll", counts == [15, 40, 14, 0, 0, 1, 6, 1], str(counts))
    check("gallery: natural name order", first["rolls"][0]["first"] == "DSC00000.ARW", first["rolls"][0]["first"])
    check("gallery: only the open folder starts expanded",
          [roll["expanded"] for roll in first["rolls"]] == [True] + [False] * 7)
    check("gallery: arrow keys move the selection by column and row", selected["selection"] == [0, 11], str(selected["selection"]))
    check("gallery: Home selects the first image", home["selection"] == [0, 0], str(home["selection"]))
    check("gallery: Page Down moves the selection several rows", paged["selection"] not in ([0, 0], home["selection"]) and paged["selection"][0] >= 0,
          str(paged["selection"]))
    last_roll, last_index = end["selection"]
    check("gallery: End selects the last image of the last roll",
          last_roll > 0 and last_index == end["rolls"][last_roll]["images"] - 1, str(end["selection"]))
    check("gallery: dragging a frame offers its file to other programs",
          dragged["dragged_out"] is not None and dragged["dragged_out"].endswith("DSC00001.ARW") and dragged["mode"] == "Gallery",
          str(dragged["dragged_out"]))
    check("gallery: the right-click menu's actions go to the selected image",
          shown["handed_over"] is not None and shown["handed_over"][0] == "Shown in its folder"
          and shown["handed_over"][1].endswith("DSC00001.ARW") and shown["selection"] == [0, 1], str(shown["handed_over"]))
    check("gallery: toggle-all expands every roll", all(roll["expanded"] for roll in expanded["rolls"]))
    check("gallery: toggle-all twice returns to all expanded", all(roll["expanded"] for roll in collapsed["rolls"]))
    check("gallery: sort cycles to name descending",
          sorted_desc["sort"] == "NameDescending" and sorted_desc["rolls"][0]["first"] == "portrait_noexif.jpg",
          f'{sorted_desc["sort"]} {sorted_desc["rolls"][0]["first"]}')
    check("gallery: the size switch goes from S to M", abs(medium["thumb_scale"] - 1.6) < 0.001, str(medium["thumb_scale"]))
    check("gallery: thumbnails grow on command", abs(larger["thumb_scale"] - 1.15) < 0.01, str(larger["thumb_scale"]))
    check("gallery: ctrl+wheel scales thumbnails", wheel["thumb_scale"] > 1.0, str(wheel["thumb_scale"]))
    check("gallery: clicking a roll title opens that folder",
          entered["folder"].endswith("2026-05 Berlin") and entered["rolls"][0]["images"] == 40, entered["folder"])
    check("gallery: Backspace returns to the parent folder", parent["folder"].endswith("shoot"), parent["folder"])
    config = json.loads((session.data / "config.json").read_text(encoding="utf-8"))
    check("gallery: last folder and sort are saved on exit",
          config["last_folder"].endswith("shoot") and config["sort"] == "NameAscending", str(config))
    check("gallery: thumbnail cache file exists", (session.data / "thumbs.redb").stat().st_size > 0)

    reopened = session.run("--timing", ["dump", "quit"])
    check("gallery: reopens the last folder without a path argument",
          len(reopened) == 1 and reopened[0]["folder"].endswith("shoot"))


def viewer(session):
    states = session.run(session.photos, [
        f"click:{FIRST_FRAME}", "dump",
        f"move:{CENTER}", "ctrl-wheel:-1", "dump", "ctrl-wheel:1", "dump",
        "next", "next", "next", "next", "dump", "next", "dump",
        "wheel:2", "dump", "zoom-fit", "zoom-actual", "zoom-actual", "dump",
        "drag:700,500,600,450", "dump", f"middle-click:{CENTER}", "dump",
        "zoom-actual", "key:Slash", "dump", "type:*", "dump", "zoom-fit",
        "wheel-action", "wheel:-1", "dump", "wheel:1", "wheel-action",
        f"double-click:{CENTER}", "dump", "pause:800", f"double-click:{CENTER}", "dump",
        "info", "dump", "info",
        "help", "dump", "escape", "dump",
        "last", "dump", "next", "dump", "first", "prev", "dump",
        "escape", "dump",
        "quit",
    ])
    check("viewer: all state dumps arrive", len(states) == 21, f"got {len(states)}")
    if len(states) != 21:
        return
    (opened, wheel_next, wheel_prev, png, jpeg, zoomed, actual, dragged, refit, slash_fit, star_actual, wheel_steps,
     full_on, full_off, info_off, help_on, help_off, last, past_last, before_first, closed) = states
    view = opened["viewer"]
    check("viewer: clicking a frame opens it", opened["mode"] == "Viewer" and view["name"] == "DSC00000.ARW", str(view))
    check("viewer: RAW shows the full-size camera preview",
          view["loaded"] and view["source"] == "RawPreview" and view["size"] == [4240, 2384], str(view))
    check("viewer: ctrl+wheel down goes to the next image", wheel_next["viewer"]["index"] == 1)
    check("viewer: ctrl+wheel up goes back", wheel_prev["viewer"]["index"] == 0)
    check("viewer: PNG loads", png["viewer"]["name"] == "graphic.png" and png["viewer"]["source"] == "Bitmap", str(png["viewer"]))
    check("viewer: 24 MP JPEG loads at full size",
          jpeg["viewer"]["name"] == "IMG_0001.JPG" and jpeg["viewer"]["size"] == [6000, 4000], str(jpeg["viewer"]))
    fit = jpeg["viewer"]["zoom_percent"]
    check("viewer: starts fitted to the window", 20 < fit < 60, str(fit))
    check("viewer: the wheel zooms in by default",
          zoomed["wheel"] == "Zoom" and abs(zoomed["viewer"]["zoom_percent"] - fit * 1.25 ** 2) < 0.5 and zoomed["viewer"]["index"] == 5,
          str(zoomed["viewer"]))
    check("viewer: 100 % zoom stays at 100 % when asked twice",
          abs(actual["viewer"]["zoom_percent"] - 100) < 0.01, str(actual["viewer"]["zoom_percent"]))
    pan_before, pan_after = actual["viewer"]["pan"], dragged["viewer"]["pan"]
    check("viewer: dragging pans by the drag distance",
          abs(pan_after[0] - pan_before[0] + 100) < 1 and abs(pan_after[1] - pan_before[1] + 50) < 1,
          f"{pan_before} -> {pan_after}")
    check("viewer: middle click returns to fit", abs(refit["viewer"]["zoom_percent"] - fit) < 0.5 and refit["viewer"]["pan"] == [0, 0],
          str(refit["viewer"]))
    check("viewer: / fits the image to the window",
          abs(slash_fit["viewer"]["zoom_percent"] - fit) < 0.5 and slash_fit["viewer"]["pan"] == [0, 0], str(slash_fit["viewer"]))
    check("viewer: * zooms to 100 %",
          abs(star_actual["viewer"]["zoom_percent"] - 100) < 0.01, str(star_actual["viewer"]["zoom_percent"]))
    check("viewer: after switching, the wheel steps through images",
          wheel_steps["wheel"] == "Step" and wheel_steps["viewer"]["index"] == 6 and abs(wheel_steps["viewer"]["zoom_percent"] - fit) < 5,
          str(wheel_steps["viewer"]))
    check("viewer: double click enters fullscreen", full_on["fullscreen"] is True)
    check("viewer: double click leaves fullscreen", full_off["fullscreen"] is False)
    check("viewer: info line toggles", info_off["show_info"] is False)
    check("viewer: help opens and Escape closes only the help",
          help_on["help"] is True and help_off["help"] is False and help_off["mode"] == "Viewer")
    check("viewer: End jumps to the last image", last["viewer"]["index"] == 14 and last["viewer"]["name"] == "portrait_noexif.jpg")
    check("viewer: stepping past the end stays on the last image", past_last["viewer"]["index"] == 14)
    check("viewer: stepping before the start stays on the first image", before_first["viewer"]["index"] == 0)
    check("viewer: Escape returns to the gallery", closed["mode"] == "Gallery" and closed["viewer"] is None)


def viewer_close(session):
    states = session.run(session.photos, [
        f"click:{FIRST_FRAME}", "next", "next", "fullscreen", "dump", "escape", "dump", "quit",
    ])
    check("viewer close: two state dumps", len(states) == 2, f"got {len(states)}")
    if len(states) != 2:
        return
    check("viewer close: Escape returns to the gallery and leaves fullscreen",
          states[0]["fullscreen"] is True and states[1]["mode"] == "Gallery" and states[1]["fullscreen"] is False)
    check("viewer close: the last viewed image is selected", states[1]["selection"] == [0, 2], str(states[1]["selection"]))

    # The round buttons at the window's edges, shown while the pointer is near them.
    states = session.run(session.photos, [
        f"click:{FIRST_FRAME}", f"move:{NEXT_BUTTON}", f"click:{NEXT_BUTTON}", "dump",
        f"move:{CLOSE_BUTTON}", f"click:{CLOSE_BUTTON}", "dump", "quit",
    ])
    check("viewer close: the next button at the right edge steps forward",
          len(states) == 2 and states[0]["mode"] == "Viewer" and states[0]["viewer"]["index"] == 1, str(states and states[0]["viewer"]))
    check("viewer close: the close button at the top right returns to the gallery",
          len(states) == 2 and states[1]["mode"] == "Gallery", str(states and states[-1]["mode"]))


def rotation(session):
    jpeg = session.photos / "IMG_0001.JPG"
    raw = session.photos / "DSC00000.ARW"
    plain = session.photos / "portrait_noexif.jpg"
    before = {path: (path.stat().st_size, path.stat().st_mtime_ns, path.read_bytes()) for path in (jpeg, raw, plain)}
    check("rotation: files start upright", probe(jpeg) == 1 and probe(raw) == 1)

    states = session.run(jpeg, ["rotate-cw", "dump", "quit"])
    check("rotation: R shows the image rotated", len(states) == 1 and states[0]["viewer"]["orientation"] == 6)
    check("rotation: saved message", len(states) == 1 and "saved in file" in (states[0]["toast"] or ""), str(states and states[0]["toast"]))
    check("rotation: JPEG orientation written to the file", probe(jpeg) == 6, str(probe(jpeg)))
    after = jpeg.read_bytes()
    differing = sum(1 for a, b in zip(before[jpeg][2], after) if a != b)
    check("rotation: exactly one byte of the JPEG changed", len(after) == before[jpeg][0] and differing == 1, f"{differing} bytes")
    check("rotation: JPEG modification time kept", jpeg.stat().st_mtime_ns == before[jpeg][1])

    states = session.run(jpeg, ["dump", "rotate-ccw", "dump", "quit"])
    check("rotation: reopened image is shown rotated", len(states) == 2 and states[0]["viewer"]["orientation"] == 6)
    check("rotation: counter-clockwise restores the original file", jpeg.read_bytes() == before[jpeg][2])

    states = session.run(raw, ["rotate-180", "dump", "quit"])
    check("rotation: RAW orientation written to the file", probe(raw) == 3, str(probe(raw)))
    after = raw.read_bytes()
    differing = sum(1 for a, b in zip(before[raw][2], after) if a != b)
    check("rotation: exactly one byte of the RAW changed", len(after) == before[raw][0] and differing == 1, f"{differing} bytes")

    states = session.run(plain, ["rotate-cw", "dump", "quit"])
    check("rotation: file without EXIF rotates in view only",
          len(states) == 1 and states[0]["viewer"]["orientation"] == 6 and "this session" in (states[0]["toast"] or ""),
          str(states and states[0]["toast"]))
    check("rotation: file without EXIF is untouched", plain.read_bytes() == before[plain][2])

    states = session.run(session.photos, ["right", "dump", "rotate-cw", "dump", "quit"])
    check("rotation: gallery shows the orientation saved earlier",
          len(states) == 2 and states[0]["selected_orientation"] == 3, str(states and states[0]["selected_orientation"]))
    check("rotation: R rotates the selected thumbnail",
          len(states) == 2 and states[1]["selected_orientation"] == 8, str(states and states[-1]["selected_orientation"]))
    check("rotation: gallery rotation written to the file", probe(raw) == 8, str(probe(raw)))
    states = session.run(session.photos, ["right", "dump", "quit"])
    check("rotation: cached thumbnail keeps the rotation after a restart",
          len(states) == 1 and states[0]["selected_orientation"] == 8, str(states and states[0]["selected_orientation"]))

    states = session.run(session.photos / "IMG_0003.JPG", ["dump", "quit"])
    check("rotation: camera-rotated JPEG is shown upright", len(states) == 1 and states[0]["viewer"]["orientation"] == 6)


def raw(session):
    small = session.photos / "small preview" / "DSC20000.ARW"
    cache = session.data / "developed"
    states = session.run(small, ["dump", "quit"])
    view = states[0]["viewer"] if states else None
    check("raw: automatic mode develops a file whose camera preview is small",
          bool(view) and view["source"] == "RawDeveloped" and view["size"] == [4240, 2832] and view["cached"] is False, str(view))
    stored = list(cache.glob("*.developed"))
    check("raw: the developed image is kept in the local cache", len(stored) == 1 and not list(cache.glob("*.part")), str(stored))
    states = session.run(small, ["dump", "raw-cache", "raw-cache", "raw-cache", "dump", "quit"])
    view = states[0]["viewer"] if states else None
    check("raw: the next start takes it from the cache",
          bool(view) and view["source"] == "RawDeveloped" and view["size"] == [4240, 2832] and view["cached"] is True, str(view))
    check("raw: switching the cache off empties it", len(states) == 2 and not list(cache.glob("*.developed")), str(list(cache.iterdir())))
    (session.data / "config.json").unlink()

    states = session.run(session.photos / "DSC00001.ARW", [
        "dump", "raw-mode", "dump", "raw-mode", "dump", "raw-mode", "raw-mode", "quit",
    ])
    check("raw: three state dumps", len(states) == 3, f"got {len(states)}")
    if len(states) != 3:
        return
    check("raw: automatic mode keeps a full-size camera preview",
          states[0]["raw"] == "Auto" and states[0]["viewer"]["source"] == "RawPreview" and states[0]["viewer"]["size"] == [4240, 2384],
          str(states[0]["viewer"]))
    check("raw: P switches to developing the sensor data",
          states[1]["raw"] == "Developed" and states[1]["viewer"]["source"] == "RawDeveloped"
          and states[1]["viewer"]["size"] == [4240, 2832], str(states[1]["viewer"]))
    check("raw: P again shows the camera preview",
          states[2]["raw"] == "Embedded" and states[2]["viewer"]["source"] == "RawPreview", str(states[2]["viewer"]))
    states = session.run(session.photos / "DSC00001.ARW", ["dump", "quit"])
    check("raw: the chosen mode is kept for the next start",
          len(states) == 1 and states[0]["raw"] == "Developed" and states[0]["viewer"]["source"] == "RawDeveloped",
          str(states and states[0]["viewer"]))


def startup(session):
    states = session.run(session.photos / "IMG_0005.JPG", ["dump", "prev", "dump", "quit"])
    check("startup: two state dumps", len(states) == 2, f"got {len(states)}")
    if len(states) == 2:
        view = states[0]["viewer"]
        check("startup: a file argument opens straight in the viewer", states[0]["mode"] == "Viewer" and view["name"] == "IMG_0005.JPG")
        check("startup: the file's folder becomes the image list", view["total"] == 15 and view["index"] == 9, str(view))
        check("startup: stepping reaches the neighbouring file", states[1]["viewer"]["name"] == "IMG_0004.JPG")
    first_frame, content = session.timing("first-frame"), session.timing("content-ready")
    print(f"        first frame {first_frame} ms, image shown {content} ms after process start")
    check("startup: image shown within one second", content is not None and content < 1000, str(content))

    berlin = session.photos / "2026-05 Berlin"
    states = session.run(session.photos, [f"drop:{berlin / 'IMG_0102.JPG'}", "dump", f"drop:{session.photos}", "dump", "quit"])
    check("startup: dropping a file opens it in the viewer",
          len(states) == 2 and states[0]["mode"] == "Viewer" and states[0]["viewer"]["name"] == "IMG_0102.JPG"
          and states[0]["viewer"]["total"] == 40, str(states and states[0]["viewer"]))
    check("startup: dropping a folder opens it in the gallery",
          len(states) == 2 and states[1]["mode"] == "Gallery" and states[1]["folder"].endswith("shoot"))

    odd = session.photos / "odd files"
    states = session.run(odd / "png_named.jpg", ["dump", "escape", "dump", "quit"])
    view = states[0]["viewer"] if states else None
    check("startup: a file named .jpg that holds a PNG opens",
          bool(view) and view["loaded"] and view["source"] == "Bitmap" and view["size"] == [800, 600], str(view))
    check("startup: and gets a thumbnail", len(states) == 2 and states[1]["rolls"][0]["images"] == 1 and states[1]["toast"] is None,
          str(states and states[-1]["toast"]))

    states = session.run(session.photos, ["dump", "quit"], extra=["--offscreen", "--fullscreen"])
    check("startup: --fullscreen starts fullscreen", len(states) == 1 and states[0]["fullscreen"] is True)


def nested(session):
    states = session.run(session.photos, [
        "nested", "dump",
        f"click:{FIRST_FRAME}", "last", "next", "dump", "prev", "dump",
        "next", "last", "next", "last", "next", "dump", "prev", "dump",
        "escape", "dump",
        "quit",
    ])
    check("nested: six state dumps", len(states) == 6, f"got {len(states)}")
    if len(states) != 6:
        return
    listed, into_next, back, past_container, back_over_container, closed = states
    titles = [roll["title"] for roll in listed["rolls"]]
    counts = [roll["images"] for roll in listed["rolls"]]
    check("nested: every nested folder becomes a roll after its parent",
          titles == ["shoot", "2026-05 Berlin", "2026-06 Wedding", "archive", "2019", "empty", "odd files", "raw only", "small preview"], str(titles))
    check("nested: all rolls are listed without scrolling to them", counts == [15, 40, 14, 0, 3, 0, 1, 6, 1], str(counts))
    check("nested: a deeper roll knows its parent folders", listed["rolls"][4]["trail"] == ["archive"], str(listed["rolls"][4]))
    view = into_next["viewer"]
    check("nested: stepping past the last image enters the next roll",
          view["roll"] == 1 and view["index"] == 0 and view["total"] == 40, str(view))
    view = back["viewer"]
    check("nested: stepping back returns to the last image of the roll before",
          view["roll"] == 0 and view["index"] == 14 and view["name"] == "portrait_noexif.jpg", str(view))
    view = past_container["viewer"]
    check("nested: a folder without images is skipped", view["roll"] == 4 and view["index"] == 0 and view["total"] == 3, str(view))
    view = back_over_container["viewer"]
    check("nested: and skipped on the way back", view["roll"] == 2 and view["index"] == 13, str(view))
    check("nested: closing selects the viewed image in its roll",
          closed["mode"] == "Gallery" and closed["selection"] == [2, 13], str(closed["selection"]))

    states = session.run("--timing", ["dump", "nested", "dump", f"click:{FIRST_FRAME}", "last", "next", "dump", "quit"])
    check("nested: the choice is kept for the next start",
          len(states) == 3 and states[0]["nested"] is True and len(states[0]["rolls"]) == 9)
    check("nested: switching it off shows direct subfolders only",
          len(states) == 3 and states[1]["nested"] is False and len(states[1]["rolls"]) == 8)
    check("nested: without it, stepping stays inside the roll",
          len(states) == 3 and states[2]["viewer"]["roll"] == 0 and states[2]["viewer"]["index"] == 14)


def settings(session):
    states = session.run(session.photos, [
        "settings", "dump", f"shot:{session.work / 'settings.png'}", "escape", "dump",
        "help", "settings", "dump", "help", "dump", "escape",
        "quit",
    ])
    check("settings: four state dumps", len(states) == 4, f"got {len(states)}")
    if len(states) != 4:
        return
    opened, closed, over_help, help_again = states
    check("settings: the panel opens", opened["settings"] is True and opened["mode"] == "Gallery")
    check("settings: Escape closes only the panel", closed["settings"] is False and closed["mode"] == "Gallery")
    check("settings: settings and help replace each other",
          over_help["settings"] is True and over_help["help"] is False
          and help_again["settings"] is False and help_again["help"] is True)
    states = session.run(session.photos, ["settings", f"click:{ARROW_KEYS_LIST}", f"click:{NEXT_PREVIOUS_CHOICE}", "dump", "quit"])
    chosen = states[0]["arrows"] if states else None
    check("settings: a value is picked from a list", chosen == "Step", str(chosen))
    import tomllib
    version = tomllib.loads((REPO / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    commit = subprocess.run(["git", "rev-parse", "--short=7", "HEAD"], cwd=REPO, capture_output=True, text=True).stdout.strip()
    shown = cli("--version").strip()
    check("settings: the build names its version and commit",
          shown in (f"rawv {version} \u00b7 {commit}", f"rawv {version} \u00b7 {commit}+"), shown)


def window(session):
    geometry = {"size": [1200, 800], "position": [150, 90], "maximized": False}
    (session.data / "config.json").write_text(json.dumps({"window": geometry}), encoding="utf-8")
    states = session.run(session.photos, ["dump", "fullscreen", "dump", "fullscreen", "dump", "quit"], extra=())
    check("window: three state dumps", len(states) == 3, f"got {len(states)}")
    if len(states) != 3:
        return
    check("window: opens where it was last time", states[0]["window"] == [[150, 90], [1200, 800], False], str(states[0]["window"]))
    check("window: leaving fullscreen puts it back in the same place",
          states[1]["fullscreen"] is True and states[2]["fullscreen"] is False and states[2]["window"] == states[0]["window"],
          str(states[2]["window"]))


def delete(session):
    png = session.photos / "graphic.png"
    states = session.run(session.photos, [
        f"click:{FIRST_FRAME}", "next", "next", "next", "next", "dump", "remove", "dump", "escape", "dump", "quit",
    ])
    check("delete: three state dumps", len(states) == 3, f"got {len(states)}")
    if len(states) != 3:
        return
    before, after, closed = states
    check("delete: the image to delete is shown", before["viewer"]["name"] == "graphic.png" and before["viewer"]["total"] == 15)
    check("delete: Delete moves the file to the recycle bin",
          not png.exists() and "recycle bin" in (after["toast"] or ""), str(after["toast"]))
    check("delete: the viewer shows the image that followed",
          after["viewer"]["name"] == "IMG_0001.JPG" and after["viewer"]["index"] == 4 and after["viewer"]["total"] == 14,
          str(after["viewer"]))
    check("delete: the gallery no longer lists the file",
          closed["rolls"][0]["images"] == 14 and closed["selection"] == [0, 4], str(closed["selection"]))

    # A network share has no recycle bin; this computer's own share stands in for one.
    share = Path("//localhost/" + str(session.photos).replace(":", "$", 1))
    if not share.is_dir():
        print("        skipped: no local share to test deleting without a recycle bin")
        return
    raw = session.photos / "DSC00000.ARW"
    states = session.run(share, ["right", "remove", "dump", "escape", "dump", "quit"])
    check("delete: two state dumps on a share", len(states) == 2, f"got {len(states)}")
    if len(states) != 2:
        return
    asked, kept = states
    check("delete: without a recycle bin it asks first", asked["confirm_remove"] == "DSC00000.ARW", str(asked["confirm_remove"]))
    check("delete: Escape keeps the file",
          kept["confirm_remove"] is None and raw.exists() and kept["rolls"][0]["images"] == 14, str(kept["rolls"][0]))
    states = session.run(share, ["right", "remove", "accept", "dump", "quit"])
    deleted = states[0] if states else {"rolls": [{}], "selection": None, "toast": None}
    check("delete: after agreeing the file is deleted",
          not raw.exists() and deleted["rolls"][0].get("images") == 13 and deleted["selection"] == [0, 0]
          and "deleted" in (deleted["toast"] or ""), str(deleted["toast"]))


def rating(session):
    raw = session.photos / "DSC00000.ARW"
    original = raw.read_bytes()
    states = session.run(session.photos, ["right", "rate:4", "dump", "reject", "dump", "reject", "dump", "quit"])
    check("rating: three state dumps", len(states) == 3, f"got {len(states)}")
    if len(states) != 3:
        return
    check("rating: a number key rates the selected image", states[0]["selected_rating"] == 4, str(states[0]["selected_rating"]))
    check("rating: X rejects it", states[1]["selected_rating"] == -1, str(states[1]["selected_rating"]))
    check("rating: X again takes the mark back", states[2]["selected_rating"] == 0, str(states[2]["selected_rating"]))
    check("rating: a RAW file with a rating field is changed in place and restored exactly", raw.read_bytes() == original)

    states = session.run(session.photos, ["right", "rate:2", "dump", "quit"])
    changed = raw.read_bytes()
    differing = sum(1 for a, b in zip(original, changed) if a != b)
    check("rating: two stars change one byte of the RAW file",
          len(changed) == len(original) and differing == 1 and probe(raw, "rating") == 2, f"{differing} bytes")

    jpeg = session.photos / "IMG_0002.JPG"
    size, modified, pixels = jpeg.stat().st_size, jpeg.stat().st_mtime_ns, cli("pixels", jpeg)
    states = session.run(jpeg, ["rate:5", "dump", "quit"])
    check("rating: the viewer shows the new rating at once", len(states) == 1 and states[0]["viewer"]["rating"] == 5)
    check("rating: a JPEG without a rating field gets one; picture and date stay",
          probe(jpeg, "rating") == 5 and jpeg.stat().st_size > size and jpeg.stat().st_mtime_ns == modified
          and cli("pixels", jpeg) == pixels and pixels != "", cli("pixels", jpeg))
    check("rating: no helper file is left behind", not list(session.photos.glob("*.rawv-part")) and not list(session.photos.glob("*.xmp")))
    states = session.run(jpeg, ["dump", "escape", "dump", "quit"])
    check("rating: the rating is read back from the file",
          len(states) == 2 and states[0]["viewer"]["rating"] == 5 and states[1]["selected_rating"] == 5, str(states and states[0]["viewer"]))

    png = session.photos / "graphic.png"
    before = png.read_bytes()
    states = session.run(png, ["rate:3", "dump", "quit"])
    check("rating: a file that cannot hold a rating says so and stays untouched",
          len(states) == 1 and "cannot hold a rating" in (states[0]["toast"] or "") and states[0]["viewer"]["rating"] == 0
          and png.read_bytes() == before, str(states and states[0]["toast"]))


def keyboard(session):
    states = session.run(session.photos, [
        f"click:{FIRST_FRAME}", "next", "next", "next", "next", "next", "zoom-actual", "dump",
        "key:ArrowRight", "dump", "key:ArrowDown", "dump", "key:ArrowLeft", "key:ArrowLeft", "dump",
        *["key:ArrowRight"] * 20, "dump",
        "zoom-fit", "key:ArrowRight", "dump", "key:ArrowLeft", "dump", "key:ArrowDown", "dump",
        "key:PageDown", "dump", "key:PageUp", "dump", "key:Space", "dump",
        "arrow-action", "zoom-actual", "key:ArrowDown", "dump", "key:ArrowUp", "dump",
        "quit",
    ])
    check("keyboard: all state dumps arrive", len(states) == 13, f"got {len(states)}")
    if len(states) != 13:
        return
    (actual, right, down, left, edge, fit_right, fit_left, fit_down, page_down, page_up, space,
     step_down, step_up) = states
    view = actual["viewer"]
    check("keyboard: a 24 MP JPEG at 100 %", view["name"] == "IMG_0001.JPG" and abs(view["zoom_percent"] - 100) < 0.01, str(view))
    start = view["pan"]
    moved = right["viewer"]["pan"]
    check("keyboard: Right moves a zoomed-in image to show more on the right",
          moved[0] < start[0] - 50 and moved[1] == start[1] and right["viewer"]["index"] == 5, f"{start} -> {moved}")
    check("keyboard: Down shows more below", down["viewer"]["pan"][1] < moved[1] - 50, str(down["viewer"]["pan"]))
    check("keyboard: Left moves back", left["viewer"]["pan"][0] > down["viewer"]["pan"][0] + 50, str(left["viewer"]["pan"]))
    check("keyboard: at the right edge Right stays on the image",
          edge["viewer"]["index"] == 5 and edge["viewer"]["pan"][0] < left["viewer"]["pan"][0] - 500, str(edge["viewer"]))
    check("keyboard: fitted, arrows never step to another image",
          [fit_right["viewer"]["index"], fit_left["viewer"]["index"], fit_down["viewer"]["index"]] == [5, 5, 5]
          and fit_down["viewer"]["pan"] == [0, 0],
          f'{fit_right["viewer"]["index"]} {fit_left["viewer"]["index"]} {fit_down["viewer"]}')
    check("keyboard: Page Down, Page Up and Space step",
          page_down["viewer"]["index"] == 6 and page_up["viewer"]["index"] == 5 and space["viewer"]["index"] == 6,
          f'{page_down["viewer"]["index"]} {page_up["viewer"]["index"]} {space["viewer"]["index"]}')
    check("keyboard: set to step, arrows step even when zoomed in",
          step_down["arrows"] == "Step" and step_down["viewer"]["index"] == 7 and step_up["viewer"]["index"] == 6,
          f'{step_down["arrows"]} {step_down["viewer"]["index"]} {step_up["viewer"]["index"]}')


def caches(session):
    thumbs = session.data / "thumbs.redb"
    developed = session.data / "developed"
    session.run(session.photos, [f"click:{FIRST_FRAME}", "raw-mode", "escape", "quit"])
    filled = thumbs.stat().st_size if thumbs.exists() else 0
    developed_before = len(list(developed.glob("*.developed")))
    check("caches: viewing fills both caches", filled > 500_000 and developed_before > 0,
          f"thumbs {filled} bytes, {developed_before} developed")
    states = session.run(session.photos / "empty", ["settings", f"click:{CLEAR_CACHES_BUTTON}", "dump", "quit"])
    check("caches: one state dump", len(states) == 1, f"got {len(states)}")
    if len(states) != 1:
        return
    cleared = thumbs.stat().st_size
    check("caches: Clear in the settings empties the thumbnail store", cleared < filled / 2, f"{filled} -> {cleared} bytes")
    check("caches: Clear deletes the developed RAW images",
          not list(developed.glob("*.developed")), str(list(developed.iterdir())[:3]))
    check("caches: a message says so", "cleared" in (states[0]["toast"] or ""), str(states[0]["toast"]))


def registry_key(root, key):
    return winreg.OpenKey(winreg.HKEY_CURRENT_USER, root + "\\" + key if key else root)


def registry_value(root, key, name=""):
    try:
        with registry_key(root, key) as opened:
            return winreg.QueryValueEx(opened, name)[0]
    except OSError:
        return None


def registry_names(root, key):
    try:
        with registry_key(root, key) as opened:
            return {winreg.EnumValue(opened, i)[0] for i in range(winreg.QueryInfoKey(opened)[1])}
    except OSError:
        return set()


def registry_keys_with_values(root, key=""):
    """Every key below `key` that still holds a value."""
    try:
        with registry_key(root, key) as opened:
            subkeys, values, _ = winreg.QueryInfoKey(opened)
            children = [winreg.EnumKey(opened, i) for i in range(subkeys)]
    except OSError:
        return []
    found = [key] if values else []
    for child in children:
        found += registry_keys_with_values(root, key + "\\" + child if key else child)
    return found


def delete_registry_tree(root, key=""):
    try:
        with registry_key(root, key) as opened:
            children = [winreg.EnumKey(opened, i) for i in range(winreg.QueryInfoKey(opened)[0])]
    except OSError:
        return
    for child in children:
        delete_registry_tree(root, key + "\\" + child if key else child)
    winreg.DeleteKey(winreg.HKEY_CURRENT_USER, root + "\\" + key if key else root)


def register(session):
    # Everything goes below a throwaway key instead of the user's real file type settings.
    root = rf"Software\rawv-verify-{os.getpid()}"
    env = dict(os.environ, RAWV_REGISTRY_ROOT=root)
    try:
        result = subprocess.run([str(CLI), "register", str(RAWV)], env=env, capture_output=True, text=True, timeout=60)
        check("register: succeeds", result.returncode == 0, result.stderr.strip())
        command = registry_value(root, r"Software\Classes\rawv.image\shell\open\command")
        check("register: opening a photo runs rawv with its path", command == f'"{RAWV}" "%1"', str(command))
        check("register: the file type icon comes from rawv.exe",
              registry_value(root, r"Software\Classes\rawv.image\DefaultIcon") == f'"{RAWV}",0')
        check("register: listed among the programs Settings offers",
              registry_value(root, r"Software\RegisteredApplications", "rawv") == r"Software\rawv\Capabilities")
        associations = registry_names(root, r"Software\rawv\Capabilities\FileAssociations")
        check("register: offered for JPEG, PNG and RAW files",
              {".jpg", ".jpeg", ".png", ".arw", ".cr2", ".dng", ".nef"} <= associations and len(associations) >= 30,
              str(sorted(associations)))
        check("register: in Open with for .cr2",
              "rawv.image" in registry_names(root, r"Software\Classes\.cr2\OpenWithProgids"))

        result = subprocess.run([str(CLI), "unregister"], env=env, capture_output=True, text=True, timeout=60)
        check("unregister: succeeds", result.returncode == 0, result.stderr.strip())
        leftovers = registry_keys_with_values(root)
        check("unregister: no value of rawv is left", not leftovers, str(leftovers[:5]))
    finally:
        delete_registry_tree(root)

    # The icon Explorer shows for rawv.exe is the one in assets/rawv.ico.
    shown = session.work / "exe-icon.png"
    subprocess.run(["powershell.exe", "-NoProfile", "-Command",
                    "Add-Type -AssemblyName System.Drawing; "
                    f"[System.Drawing.Icon]::ExtractAssociatedIcon('{RAWV}').ToBitmap().Save('{shown}')"],
                   capture_output=True, timeout=60)
    try:
        from PIL import Image, ImageChops
        expected = Image.open(ICON)
        expected.size = (32, 32)
        expected = expected.convert("RGBA")
        actual = Image.open(shown).convert("RGBA")
        difference = max(high for _, high in ImageChops.difference(expected, actual).getextrema())
        check("icon: rawv.exe carries the rawv icon", difference <= 8, f"largest difference {difference}")
    except (ImportError, OSError) as error:
        check("icon: rawv.exe carries the rawv icon", False, str(error))


def animation(session):
    from PIL import Image
    folder = session.work / "gifs"
    folder.mkdir()
    colors = [(220, 40, 40), (40, 200, 60), (40, 80, 230), (240, 220, 40), (200, 40, 200), (40, 220, 220)]
    frames = [Image.new("RGB", (640, 400), color) for color in colors]
    frames[0].save(folder / "a_moving.gif", save_all=True, append_images=frames[1:], duration=150, loop=0)
    frames[0].save(folder / "b_still.gif")
    frames[2].save(folder / "c_still.webp")
    shot = session.work / "frame.png"
    states = session.run(folder / "a_moving.gif", [
        "dump", "pause:400", "dump", "pause:400", "dump", f"shot:{shot}", "next", "dump", "pause:400", "dump",
        "next", "dump", "quit",
    ])
    check("animation: six state dumps", len(states) == 6, f"got {len(states)}")
    if len(states) != 6:
        return
    first, later, latest, still, still_later, webp = (state["viewer"] for state in states)
    check("animation: all frames of an animated GIF load", first["name"] == "a_moving.gif" and first["frames"] == 6, str(first))
    shown = [first["frame"], later["frame"], latest["frame"]]
    check("animation: the frames play one after the other", len(set(shown)) == 3, str(shown))
    if shot.exists():
        image = Image.open(shot).convert("RGB")
        center = image.getpixel((image.width // 2, image.height // 2))
        check("animation: the window shows a frame of the GIF",
              any(sum(abs(a - b) for a, b in zip(center, color)) < 30 for color in colors), str(center))
    else:
        check("animation: the window shows a frame of the GIF", False, "no screenshot")
    check("animation: a still WebP opens as a picture",
          webp["name"] == "c_still.webp" and webp["loaded"] and webp["frames"] == 1 and webp["size"] == [640, 400],
          str(webp))
    check("animation: a single-frame GIF stays still",
          still["name"] == "b_still.gif" and still["frames"] == 1 and still["frame"] == 0 and still_later["frame"] == 0,
          str(still))


def heic(session):
    try:
        import pillow_heif
        from PIL import Image, ImageDraw
    except ImportError:
        print("        skipped: needs pillow and pillow-heif to write a HEIC file")
        return
    pillow_heif.register_heif_opener()
    folder = session.work / "heic"
    folder.mkdir()
    colors = {"top left": (220, 40, 40), "top right": (40, 200, 60), "bottom left": (40, 80, 230), "bottom right": (240, 220, 40)}
    picture = Image.new("RGB", (1200, 900))
    pen = ImageDraw.Draw(picture)
    for (x, y), color in zip([(0, 0), (600, 0), (0, 450), (600, 450)], colors.values()):
        pen.rectangle([x, y, x + 599, y + 449], fill=color)
    picture.save(folder / "a_quadrants.heic", quality=95)
    shutil.copy(session.photos / "IMG_0001.JPG", folder / "b_really_a_jpeg.heic")
    shot = session.work / "heic.png"
    states = session.run(folder / "a_quadrants.heic", ["dump", f"shot:{shot}", "next", "dump", "escape", "dump", "quit"])
    check("heic: three state dumps", len(states) == 3, f"got {len(states)}")
    if len(states) != 3:
        return
    quadrants, jpeg, gallery = states
    check("heic: a HEIC file opens at full size",
          quadrants["viewer"]["source"] == "Heic" and quadrants["viewer"]["size"] == [1200, 900], str(quadrants["viewer"]))
    if shot.exists():
        image = Image.open(shot).convert("RGB")
        middle_x, middle_y = image.width // 2, image.height // 2
        offsets = {"top left": (-1, -1), "top right": (1, -1), "bottom left": (-1, 1), "bottom right": (1, 1)}
        wrong = []
        for name, color in colors.items():
            dx, dy = offsets[name]
            shown = image.getpixel((middle_x + dx * image.width // 8, middle_y + dy * image.height // 8))
            if sum(abs(a - b) for a, b in zip(shown, color)) > 40:
                wrong.append(f"{name} {shown}")
        check("heic: shown upright in its own colours", not wrong, ", ".join(wrong))
    else:
        check("heic: shown upright in its own colours", False, "no screenshot")
    check("heic: a .heic file holding a JPEG opens as one",
          jpeg["viewer"]["name"] == "b_really_a_jpeg.heic" and jpeg["viewer"]["source"] == "Jpeg"
          and jpeg["viewer"]["size"] == [6000, 4000], str(jpeg["viewer"]))
    check("heic: both are listed in the gallery", gallery["rolls"][0]["images"] == 2, str(gallery["rolls"][0]))


def svg(session):
    from PIL import Image

    folder = session.work / "svg"
    folder.mkdir()
    colors = {"top left": (220, 40, 40), "top right": (40, 200, 60), "bottom left": (40, 80, 230), "bottom right": (240, 220, 40)}
    start = '<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}">'
    squares = "".join(
        f'<rect x="{x}" y="{y}" width="600" height="450" fill="rgb{color}"/>'
        for (x, y), color in zip([(0, 0), (600, 0), (0, 450), (600, 450)], colors.values())
    )
    (folder / "a_quadrants.svg").write_text(start.format(1200, 900) + squares + "</svg>", encoding="utf-8")
    # No background of its own: the white paper shows around the black letters.
    words = '<text x="200" y="140" font-family="Arial" font-size="120" text-anchor="middle">rawv</text>'
    (folder / "b_text.svg").write_text(start.format(400, 200) + words + "</svg>", encoding="utf-8")
    shot = session.work / "svg.png"
    text_shot = session.work / "svg_text.png"
    states = session.run(folder / "a_quadrants.svg",
                         ["dump", f"shot:{shot}", "next", "dump", f"shot:{text_shot}", "escape", "dump", "quit"])
    check("svg: three state dumps", len(states) == 3, f"got {len(states)}")
    if len(states) != 3:
        return
    quadrants, text, gallery = states
    check("svg: an SVG opens with a long edge of 4096",
          quadrants["viewer"]["source"] == "Svg" and quadrants["viewer"]["size"] == [4096, 3072], str(quadrants["viewer"]))
    check("svg: an SVG with text opens",
          text["viewer"]["source"] == "Svg" and text["viewer"]["size"] == [4096, 2048], str(text["viewer"]))
    if shot.exists():
        image = Image.open(shot).convert("RGB")
        middle_x, middle_y = image.width // 2, image.height // 2
        offsets = {"top left": (-1, -1), "top right": (1, -1), "bottom left": (-1, 1), "bottom right": (1, 1)}
        wrong = []
        for name, color in colors.items():
            dx, dy = offsets[name]
            shown = image.getpixel((middle_x + dx * image.width // 8, middle_y + dy * image.height // 8))
            if sum(abs(a - b) for a, b in zip(shown, color)) > 40:
                wrong.append(f"{name} {shown}")
        check("svg: shown in its own colours", not wrong, ", ".join(wrong))
    else:
        check("svg: shown in its own colours", False, "no screenshot")
    if text_shot.exists():
        image = Image.open(text_shot).convert("L")
        width, height = image.size
        middle = image.crop((width // 4, height * 3 // 8, width * 3 // 4, height * 5 // 8))
        levels = middle.histogram()
        paper = sum(levels[251:]) / sum(levels)
        ink = sum(levels[:5]) / sum(levels)
        check("svg: black text is drawn on white paper", paper > 0.5 and ink > 0.02, f"paper {paper:.3f}, ink {ink:.3f}")
    else:
        check("svg: black text is drawn on white paper", False, "no screenshot")
    check("svg: both are listed in the gallery", gallery["rolls"][0]["images"] == 2, str(gallery["rolls"][0]))

    # Files that would overflow the stack or exhaust the memory of an unguarded renderer.
    hostile = session.work / "hostile_svg"
    hostile.mkdir()
    square = '<rect width="100" height="100"'
    clips = "".join(f'<clipPath id="c{i}" clip-path="url(#c{i + 1})">{square}/></clipPath>' for i in range(5000))
    (hostile / "a_clips.svg").write_text(
        start.format(100, 100) + clips + square + ' clip-path="url(#c0)"/></svg>', encoding="utf-8")
    patterns = "".join(
        f'<pattern id="p{i}" width="100" height="100" patternUnits="userSpaceOnUse">{square} fill="url(#p{i + 1})"/></pattern>'
        for i in range(5000))
    (hostile / "b_patterns.svg").write_text(
        start.format(100, 100) + patterns + square + ' fill="url(#p0)"/></svg>', encoding="utf-8")
    (hostile / "c_groups.svg").write_text(
        start.format(100, 100) + "<g>" * 100000 + "</g>" * 100000 + "</svg>", encoding="utf-8")
    # The chain is named only in the second style sheet: the first one ends inside a comment.
    rules = "".join(f".c{i}{{fill:url(#p{i})}}" for i in range(1, 20000))
    chain = "".join(
        f'<pattern id="p{i}" width="100" height="100" patternUnits="userSpaceOnUse">{square} class="c{i + 1}"/></pattern>'
        for i in range(20000))
    (hostile / "d_split_style.svg").write_text(
        start.format(100, 100) + f"<style>/*</style><style>{rules}</style>" + chain + square + ' fill="url(#p0)"/></svg>',
        encoding="utf-8")
    shutil.copy(folder / "a_quadrants.svg", hostile / "e_good.svg")
    states = session.run(hostile / "a_clips.svg", ["dump", "next", "next", "next", "next", "dump", "escape", "dump", "quit"])
    check("svg: the window outlives hostile files", len(states) == 3, f"got {len(states)}")
    if len(states) != 3:
        return
    refused, good, gallery = states
    check("svg: a file beyond the limits is not shown",
          refused["viewer"]["name"] == "a_clips.svg" and not refused["viewer"]["loaded"], str(refused["viewer"]))
    check("svg: the good file beside them is shown",
          good["viewer"]["name"] == "e_good.svg" and good["viewer"]["loaded"], str(good["viewer"]))
    check("svg: hostile files stay listed", gallery["rolls"][0]["images"] == 5, str(gallery["rolls"][0]))


def picture_difference(saved, expected):
    """Mean difference per channel of two pictures of the same size, 0 to 255."""
    from PIL import ImageChops, ImageStat
    difference = ImageChops.difference(saved.convert("RGB"), expected.convert("RGB"))
    return sum(ImageStat.Stat(difference).mean) / 3


def crop(session):
    try:
        from PIL import ExifTags, Image, ImageOps
    except ImportError:
        print("        skipped: needs pillow to compare the saved pictures")
        return
    jpeg = session.photos / "IMG_0001.JPG"
    original_bytes = jpeg.read_bytes()
    states = session.run(jpeg, [
        LANDSCAPE_DRAG, "dump", "crop-ratio:3:2", "dump", f"click:{CROP_BUTTON}", "dump",
        "key:ctrl+shift+S", "dump", "next", "dump", "quit",
    ])
    check("crop: five state dumps", len(states) == 5, f"got {len(states)}")
    if len(states) != 5:
        return
    marked, reshaped, cropped, saved, stepped = (state["viewer"] for state in states)
    selection = marked["crop"]["selection"]
    expected = [262.5 / 1425, 200 / 950, 662.5 / 1425, 500 / 950]
    check("crop: a drag over the fitted picture marks that area",
          selection and all(abs(a - b) < 0.002 for a, b in zip(selection, expected)), str(selection))
    shape = reshaped["crop"]["selection"]
    width, height = (shape[2] - shape[0]) * 6000, (shape[3] - shape[1]) * 4000
    check("crop: 3:2 reshapes the marked area to 3:2 pixels",
          reshaped["crop"]["ratio"] == "3:2" and abs(width / height - 1.5) < 0.01, f"{width}x{height}")
    pixels = cropped["crop"]["applied_pixels"]
    check("crop: the Crop button cuts the view down to the marked area",
          cropped["crop"]["applied"] is not None and cropped["crop"]["selection"] is None and pixels is not None
          and abs(pixels[2] / pixels[3] - 1.5) < 0.01, str(cropped["crop"]))
    copy = session.photos / "IMG_0001_crop.JPG"
    check("crop: Ctrl+Shift+S saves the crop beside the original",
          saved["crop"]["saved"] is True and copy.exists() and "IMG_0001_crop.JPG" in (states[3]["toast"] or ""),
          str(states[3]["toast"]))
    check("crop: a saved crop lets the viewer step on without asking",
          states[4]["mode"] == "Viewer" and stepped["index"] == marked["index"] + 1 and stepped["crop"]["applied"] is None,
          f'{states[4]["mode"]} {stepped["index"]}')
    check("crop: the original file stays as it was", jpeg.read_bytes() == original_bytes)
    if copy.exists() and pixels:
        left, top, width, height = pixels
        with Image.open(copy) as written, Image.open(jpeg) as source:
            same_size = written.size == (width, height)
            difference = picture_difference(written, source.crop((left, top, left + width, top + height))) if same_size else 255
        check("crop: the saved file holds the marked pixels", same_size and difference < 3,
              f"{written.size} vs {(width, height)}, difference {difference:.1f}")

    # A picture stored on its side: the crop is of what is shown, saved upright.
    turned = session.photos / "IMG_0003.JPG"
    states = session.run(turned, [
        "drag:600,150,900,700", "crop", "dump", "next", "dump", "escape", "dump",
        "next", "accept", "dump", "quit",
    ])
    check("crop: four state dumps on the turned picture", len(states) == 4, f"got {len(states)}")
    if len(states) != 4:
        return
    cropped, asked, cancelled, accepted = states
    check("crop: leaving an unsaved crop asks first and stays",
          asked["mode"] == "Confirm" and asked["save_crop_question"] == "IMG_0003.JPG"
          and asked["viewer"]["index"] == cropped["viewer"]["index"], str(asked["save_crop_question"]))
    check("crop: Escape cancels the question and keeps the crop",
          cancelled["mode"] == "Viewer" and cancelled["viewer"]["crop"]["applied"] == cropped["viewer"]["crop"]["applied"]
          and cancelled["viewer"]["index"] == cropped["viewer"]["index"])
    turned_copy = session.photos / "IMG_0003_crop.JPG"
    check("crop: saving in the question writes the file and goes on",
          accepted["mode"] == "Viewer" and accepted["viewer"]["index"] == cropped["viewer"]["index"] + 1 and turned_copy.exists(),
          f'{accepted["mode"]} {accepted["viewer"]["index"]}')
    pixels = cropped["viewer"]["crop"]["applied_pixels"]
    if turned_copy.exists() and pixels:
        left, top, width, height = pixels
        with Image.open(turned_copy) as written, Image.open(turned) as source:
            upright = ImageOps.exif_transpose(source)
            same_size = written.size == (width, height)
            difference = picture_difference(written, upright.crop((left, top, left + width, top + height))) if same_size else 255
        check("crop: a turned picture is cropped as shown and saved upright", same_size and difference < 3,
              f"{written.size} vs {(width, height)}, difference {difference:.1f}")

    # Leaving without saving, and quitting with an unsaved crop.
    plain = session.photos / "IMG_0002.JPG"
    copies_before = {path.name for path in session.photos.glob("*_crop*")}
    states = session.run(plain, [
        LANDSCAPE_DRAG, "crop", "prev", "discard", "dump",
        "next", LANDSCAPE_DRAG, "crop", "quit", "dump", "accept",
    ])
    new_copies = {path.name for path in session.photos.glob("*_crop*")} - copies_before
    check("crop: two state dumps when leaving", len(states) == 2, f"got {len(states)}")
    if len(states) == 2:
        check("crop: Don't save goes on", states[0]["mode"] == "Viewer" and states[0]["viewer"]["name"] != "IMG_0002.JPG",
              str(states[0]["viewer"]["name"]))
        check("crop: quitting with an unsaved crop asks first", states[1]["save_crop_question"] == "IMG_0002.JPG")
    check("crop: Don't save writes nothing, saving on the way out writes before the window closes",
          new_copies == {"IMG_0002_crop.JPG"}, str(new_copies))

    # Turning the picture turns the crop with it; RAW and PNG files are saved too.
    raw = session.photos / "DSC00000.ARW"
    states = session.run(raw, [
        LANDSCAPE_DRAG, "crop", "dump", "rotate-cw", "dump", "save-crop", "dump", "quit",
    ])
    check("crop: three state dumps on the RAW file", len(states) == 3, f"got {len(states)}")
    if len(states) == 3:
        before, after = states[0]["viewer"]["crop"]["applied"], states[1]["viewer"]["crop"]["applied"]
        turned_area = before and [1 - before[3], before[0], 1 - before[1], before[2]]
        check("crop: rotating turns the crop with the picture",
              after and all(abs(a - b) < 1e-4 for a, b in zip(after, turned_area)), f"{before} -> {after}")
        pixels = states[1]["viewer"]["crop"]["applied_pixels"]
        raw_copy = session.photos / "DSC00000_crop.jpg"
        size = Image.open(raw_copy).size if raw_copy.exists() else None
        check("crop: a RAW file's crop is saved as a JPEG",
              size is not None and pixels is not None and size == (pixels[2], pixels[3]), f"{size} vs {pixels}")
    png = session.photos / "graphic.png"
    states = session.run(png, ["drag:400,300,900,600", "key:ctrl+shift+S", "dump", "quit"])
    png_copy = session.photos / "graphic_crop.png"
    check("crop: a PNG's crop is saved as a PNG",
          png_copy.exists() and Image.open(png_copy).format == "PNG", str(states and states[-1]["toast"]))

    # Clicking the chosen shape again stands it on its side, and the drag then keeps to that.
    states = session.run(jpeg, [
        LANDSCAPE_DRAG, "crop-ratio:16:9", "dump", "crop-ratio:16:9", "dump", "escape",
        "drag:300,200,700,300", "dump", "crop-ratio:3:2", "dump", "crop-ratio:3:2", "dump",
        "crop-ratio:Original", "dump", "crop-ratio:Original", "dump",
        "escape", "crop-ratio:Free", "crop-ratio:Phone", LANDSCAPE_DRAG, "dump", "quit",
    ])
    check("crop: eight state dumps when turning the shape", len(states) == 8, f"got {len(states)}")
    if len(states) == 8:
        def shape(state):
            crop_state = state["viewer"]["crop"]
            area = crop_state["selection"]
            return crop_state["ratio"], area and (area[2] - area[0]) * 6000 / ((area[3] - area[1]) * 4000)
        shapes = [shape(state) for state in states]
        check("crop: 16:9 marks a wide area", shapes[0][0] == "16:9" and abs(shapes[0][1] - 16 / 9) < 0.01, str(shapes[0]))
        check("crop: clicking 16:9 again makes it 9:16", shapes[1][0] == "9:16" and abs(shapes[1][1] - 9 / 16) < 0.01,
              str(shapes[1]))
        check("crop: a wide drag keeps to 9:16 once chosen", shapes[2][0] == "9:16" and abs(shapes[2][1] - 9 / 16) < 0.01,
              str(shapes[2]))
        check("crop: another shape stays upright once turned: 3:2 becomes 2:3",
              shapes[3][0] == "2:3" and abs(shapes[3][1] - 2 / 3) < 0.01, str(shapes[3]))
        check("crop: clicking the chosen shape once more turns all back: 3:2",
              shapes[4][0] == "3:2" and abs(shapes[4][1] - 3 / 2) < 0.01, str(shapes[4]))
        check("crop: Original keeps the picture's shape on its side",
              shapes[5][0] == "Original" and abs(shapes[5][1] - 3 / 2) < 0.01
              and states[5]["viewer"]["crop"]["upright"] is False, str(shapes[5]))
        check("crop: clicking Original again stands it upright",
              abs(shapes[6][1] - 2 / 3) < 0.01 and states[6]["viewer"]["crop"]["upright"] is True, str(shapes[6]))
        check("crop: Phone marks an upright 9:19.5 area", shapes[7][0] == "Phone" and abs(shapes[7][1] - 9 / 19.5) < 0.01,
              str(shapes[7]))

    # Save puts the crop in the place of the original: upright, with the original's EXIF and
    # without its old thumbnail. The original goes to the recycle bin.
    with Image.open(turned) as source:
        upright_before = ImageOps.exif_transpose(source)
        upright_before.load()
    states = session.run(turned, ["drag:600,150,900,700", "crop", "dump", "key:ctrl+S", "dump", "quit"])
    check("crop: two state dumps when saving over the original", len(states) == 2, f"got {len(states)}")
    if len(states) == 2:
        cropped, saved = states
        pixels = cropped["viewer"]["crop"]["applied_pixels"]
        left, top, width, height = pixels
        check("crop: Save replaces the original and says where it went",
              saved["mode"] == "Viewer" and "IMG_0003.JPG saved" in (saved["toast"] or "") and "recycle bin" in (saved["toast"] or ""),
              str(saved["toast"]))
        check("crop: after Save the viewer shows the new file whole",
              saved["viewer"]["name"] == "IMG_0003.JPG" and saved["viewer"]["crop"]["applied"] is None
              and saved["viewer"]["size"] == [width, height] and saved["viewer"]["orientation"] == 1,
              f'{saved["viewer"]["size"]} {saved["viewer"]["orientation"]} {saved["viewer"]["crop"]["applied"]}')
        check("crop: nothing is left beside the replaced file",
              not list(session.photos.glob("IMG_0003.JPG.rawv-part")))
        with Image.open(turned) as written:
            exif = written.getexif()
            thumbnail_ifd = exif.get_ifd(ExifTags.IFD.IFD1)
            difference = picture_difference(written, upright_before.crop((left, top, left + width, top + height))) \
                if written.size == (width, height) else 255
            check("crop: the replaced file holds the marked pixels, upright",
                  written.size == (width, height) and difference < 3, f"{written.size} vs {(width, height)}, difference {difference:.1f}")
            check("crop: the replaced file keeps its EXIF, upright and without the old thumbnail",
                  exif.get(ExifTags.Base.Orientation) == 1 and exif.get(ExifTags.Base.Make) == "TestCam" and not thumbnail_ifd,
                  f"orientation {exif.get(ExifTags.Base.Orientation)}, make {exif.get(ExifTags.Base.Make)}, thumbnail {dict(thumbnail_ifd)}")

    # A RAW file cannot be replaced: Save says so and leaves the crop unsaved.
    raw_file = session.photos / "DSC00001.ARW"
    raw_bytes = raw_file.read_bytes()
    states = session.run(raw_file, [LANDSCAPE_DRAG, "crop", "key:ctrl+S", "dump", "quit", "discard"])
    check("crop: Save on a RAW file says it cannot replace it and keeps the crop unsaved",
          len(states) == 1 and "Only JPEG and PNG" in (states[0]["toast"] or "") and states[0]["viewer"]["crop"]["saved"] is False,
          str(states and states[0]["toast"]))
    check("crop: the RAW file stays as it was", raw_file.read_bytes() == raw_bytes)

    # A PNG is replaced by a PNG.
    states = session.run(png, ["drag:400,300,900,600", "crop", "dump", "overwrite", "dump", "quit"])
    if len(states) == 2:
        pixels = states[0]["viewer"]["crop"]["applied_pixels"]
        with Image.open(png) as written:
            check("crop: Save replaces a PNG with a PNG of the crop",
                  written.format == "PNG" and list(written.size) == pixels[2:], f"{written.format} {written.size} vs {pixels}")
    else:
        check("crop: two state dumps when replacing a PNG", False, f"got {len(states)}")

    # The context menu and the copy keys. A scripted run notes what it copied instead of
    # touching the clipboard of the person at the computer.
    states = session.run(jpeg, [
        f"right-click:{CENTER}", f"click:{COPY_PATH_ITEM}", "dump",
        f"right-click:{CENTER}", f"click:{COPY_NAME_ITEM}", "dump",
        f"right-click:{CENTER}", f"click:{COPY_IMAGE_ITEM}", "dump",
        f"right-click:{CENTER}", "key:Escape", "dump",
        "key:ctrl+shift+C", "dump", LANDSCAPE_DRAG, "key:ctrl+C", "dump", "quit",
    ])
    check("crop: six state dumps when copying", len(states) == 6, f"got {len(states)}")
    if len(states) != 6:
        return
    copied = [state["copied"] for state in states]
    check("crop: the menu copies the path and file name", copied[0] == {"text": str(jpeg)}, str(copied[0]))
    check("crop: the menu copies the file name", copied[1] == {"text": "IMG_0001.JPG"}, str(copied[1]))
    check("crop: the menu copies the whole picture", copied[2] == {"image": [6000, 4000]}, str(copied[2]))
    check("crop: Escape closes the menu and leaves the viewer open",
          states[3]["mode"] == "Viewer" and states[3]["viewer"]["name"] == "IMG_0001.JPG", states[3]["mode"])
    check("crop: Ctrl+Shift+C copies the path", copied[4] == {"text": str(jpeg)}, str(copied[4]))
    marked_size = copied[5] and copied[5].get("image")
    check("crop: Ctrl+C copies the marked part", marked_size and abs(marked_size[0] - 1684) <= 2 and abs(marked_size[1] - 1263) <= 2,
          str(copied[5]))


def lut(session):
    from PIL import Image

    folder = session.work / "luts"
    folder.mkdir()
    # Swaps red and blue; red changes fastest.
    swap = "TITLE \"swap\"\nLUT_3D_SIZE 2\n" + "".join(
        f"{b} {g} {r}\n" for b in (0, 1) for g in (0, 1) for r in (0, 1))
    (folder / "swap.cube").write_text(swap, encoding="ascii")
    (folder / "broken.cube").write_text("LUT_3D_SIZE 2\n0 0 0\n", encoding="ascii")
    pictures = session.work / "pictures"
    pictures.mkdir()
    orange, blue = (200, 100, 40), (40, 160, 220)
    first, second = pictures / "a.png", pictures / "b.jpg"
    Image.new("RGB", (3000, 2000), orange).save(first)
    Image.new("RGB", (3000, 2000), blue).save(second, quality=95)
    original = first.read_bytes()

    def shot(name):
        return session.work / f"{name}.png"

    def shows(name, colour, at=(600, 475)):
        with Image.open(shot(name)) as picture:
            seen = picture.convert("RGB").getpixel(at)
        return all(abs(a - b) <= 3 for a, b in zip(seen, colour)), str(seen)

    def is_colour(path, colour):
        with Image.open(path) as picture:
            seen = picture.convert("RGB").getpixel((picture.width // 2, picture.height // 2))
            return all(abs(a - b) <= 3 for a, b in zip(seen, colour)), f"{picture.size} {seen}"

    swapped = orange[::-1]
    states = session.run(first, [
        "save-copy", "dump", f"shot:{shot('none')}",
        f"lut-folder:{folder}", "lut:swap.cube", "dump", f"shot:{shot('on')}",
        "key:V", "dump", f"shot:{shot('off')}",
        "key:V", "lut-strength:50", "dump", f"shot:{shot('half')}",
        "lut-strength:100", "next", "dump", f"shot:{shot('next')}", "quit",
    ])
    check("lut: five state dumps", len(states) == 5, f"got {len(states)}")
    if len(states) != 5:
        return
    none, on, off, half, stepped = states
    check("lut: without a LUT Save copy says what to do and writes nothing",
          "Choose a LUT" in (none["toast"] or "") and not list(pictures.glob("*_look*")), str(none["toast"]))
    check("lut: the picture is as it is without a LUT", *shows("none", orange))
    check("lut: the chosen LUT is active and graded at full resolution",
          on["lut"]["name"] == "swap.cube" and on["lut"]["on"] and on["lut"]["active"] and on["lut"]["strength"] == 100
          and on["viewer"]["full_resolution"], f'{on["lut"]} {on["viewer"]["full_resolution"]}')
    check("lut: on screen the channels are swapped", *shows("on", swapped))
    check("lut: V turns it off", off["lut"]["on"] is False and off["lut"]["active"] is False, str(off["lut"]))
    check("lut: off shows the picture's own colours", *shows("off", orange))
    check("lut: at 50 % the colours are half way", *shows("half", tuple((a + b) // 2 for a, b in zip(orange, swapped))))
    check("lut: the next picture has the look too",
          stepped["viewer"]["name"] == "b.jpg" and stepped["viewer"]["full_resolution"], str(stepped["viewer"]))
    check("lut: the next picture's channels are swapped", *shows("next", blue[::-1]))

    states = session.run(first, [
        "dump", f"shot:{shot('restart')}", "save-copy", "dump", "copy-image", "dump",
        "rotate-cw", "save-copy", "rotate-ccw",
        "drag:400,300,800,600", "crop", "save-crop", "reset-crop",
        "next", "drag:400,300,800,600", "crop", "overwrite", "dump", "quit",
    ])
    check("lut: four state dumps after a restart", len(states) == 4, f"got {len(states)}")
    if len(states) != 4:
        return
    restarted, saved, copied, overwritten = states
    check("lut: folder, LUT, strength and on are kept",
          restarted["lut"]["name"] == "swap.cube" and restarted["lut"]["active"] and restarted["lut"]["strength"] == 100,
          str(restarted["lut"]))
    check("lut: after a restart the look shows", *shows("restart", swapped))
    look = pictures / "a_look.jpg"
    check("lut: Save copy says where it saved", "a_look.jpg" in (saved["toast"] or ""), str(saved["toast"]))
    check("lut: the copy is full size with the look", look.exists() and Image.open(look).size == (3000, 2000)
          and is_colour(look, swapped)[0], str(look.exists() and is_colour(look, swapped)[1]))
    check("lut: the original's bytes are unchanged", first.read_bytes() == original)
    check("lut: copying gives the whole picture", copied["copied"] == {"image": [3000, 2000]}, str(copied["copied"]))
    turned = pictures / "a_look2.jpg"
    check("lut: a copy of a turned picture is turned", turned.exists() and Image.open(turned).size == (2000, 3000))
    cropped = pictures / "a_crop.png"
    check("lut: Save crop carries the look", cropped.exists() and is_colour(cropped, swapped)[0],
          str(cropped.exists() and is_colour(cropped, swapped)[1]))
    check("lut: Save over the original keeps its colours",
          Image.open(second).size != (3000, 2000) and is_colour(second, blue)[0], is_colour(second, blue)[1])

    states = session.run(first, [
        "lut:broken.cube", "dump", f"shot:{shot('broken')}", "next", "dump", "quit",
    ])
    check("lut: two state dumps with a broken LUT", len(states) == 2, f"got {len(states)}")
    if len(states) != 2:
        return
    check("lut: a broken LUT gives a message", "broken.cube" in (states[0]["toast"] or ""), str(states[0]["toast"]))
    check("lut: and the picture without it",
          states[0]["lut"]["active"] is False and shows("broken", orange)[0], shows("broken", orange)[1])

    (session.data / "config.json").unlink()
    states = session.run(first, [
        "key:D", f"lut-folder:{folder}", "dump", f"click:{SWAP_ENTRY}", "dump", f"shot:{shot('panel')}",
        f"drag:{STRENGTH_FULL},{STRENGTH_HALF}", "dump", f"shot:{shot('dragged')}",
        f"double-click:{STRENGTH_HALF}", "dump", f"click:{SAVE_COPY_BUTTON}", "dump",
        "lut:none", "dump", f"shot:{shot('chosen-none')}", "key:D", "dump", "quit",
    ])
    check("lut: seven state dumps with the panel", len(states) == 7, f"got {len(states)}")
    if len(states) != 7:
        return
    listed, picked, dragged, reset, copied, cleared, closed = states
    check("lut: D opens the panel and lists the folder's files by name",
          listed["lut"]["panel"] and listed["lut"]["files"] == ["broken.cube", "swap.cube"], str(listed["lut"]))
    check("lut: a click in the list chooses", picked["lut"]["name"] == "swap.cube" and picked["lut"]["active"], str(picked["lut"]))
    check("lut: the picture beside the panel has the look", *shows("panel", swapped))
    check("lut: dragging the slider changes the strength and ends at full resolution",
          35 <= dragged["lut"]["strength"] <= 65 and dragged["viewer"]["full_resolution"],
          f'{dragged["lut"]} {dragged["viewer"]["full_resolution"]}')
    check("lut: a double click resets the strength", reset["lut"]["strength"] == 100, str(reset["lut"]))
    check("lut: the panel's button saves a copy", "a_look3.jpg" in (copied["toast"] or ""), str(copied["toast"]))
    check("lut: None takes the look away", cleared["lut"]["name"] is None and shows("chosen-none", orange)[0],
          shows("chosen-none", orange)[1])
    check("lut: D closes the panel", closed["lut"]["panel"] is False, str(closed["lut"]))


def develop(session):
    from PIL import Image, ImageChops, ImageStat

    raw_file = session.photos / "DSC00001.ARW"
    original = raw_file.read_bytes()
    store = session.data / "develop.json"

    def shot(name):
        return session.work / f"{name}.png"

    def picture(name):
        # Left of the panel and above the info line, which shows load times.
        with Image.open(shot(name)) as image:
            return image.convert("RGB").crop((0, 0, image.width * 4 // 5, image.height * 9 // 10))

    def brightness(name):
        return ImageStat.Stat(picture(name).convert("L")).mean[0]

    def same(a, b):
        box = ImageChops.difference(picture(a), picture(b)).getbbox()
        return box is None, f"differs in {box}"

    def exposure(state):
        return state["develop"]["settings"]["exposure"]

    def photos():
        return json.loads(store.read_text(encoding="utf-8"))["photos"] if store.exists() else {}

    states = session.run(raw_file, [
        "raw-mode", "key:D", "dump", f"shot:{shot('neutral')}",
        "develop:exposure=1", "dump", f"shot:{shot('up')}",
        "develop:exposure=-1", f"shot:{shot('down')}",
        "develop-reset", "dump", f"shot:{shot('reset')}",
        "develop:exposure=1", "next", "dump", "prev", "dump", f"shot:{shot('back')}",
        "save-copy", "dump", "quit",
    ])
    check("develop: six state dumps", len(states) == 6, f"got {len(states)}")
    if len(states) != 6:
        return
    neutral, up, reset, other, back, saved = states
    check("develop: a RAW file starts without settings and takes them",
          exposure(neutral) == 0 and neutral["develop"]["unavailable"] is None
          and neutral["viewer"]["source"] == "RawDeveloped", str(neutral["develop"]))
    check("develop: a value is set and shown at full resolution",
          exposure(up) == 100 and up["viewer"]["full_resolution"] and up["viewer"]["size"] == [4240, 2832],
          f'{up["develop"]} {up["viewer"]}')
    levels = [brightness(name) for name in ("down", "neutral", "up")]
    check("develop: exposure darkens and brightens the picture",
          levels[0] + 20 < levels[1] < levels[2] - 20, str(levels))
    check("develop: Reset returns to exactly the earlier picture", exposure(reset) == 0 and same("neutral", "reset")[0],
          same("neutral", "reset")[1])
    check("develop: the next photo has its own settings", exposure(other) == 0, str(other["develop"]))
    check("develop: they are there again after next and previous", exposure(back) == 100 and same("up", "back")[0],
          f'{back["develop"]} {same("up", "back")[1]}')
    copy = session.photos / "DSC00001_look.jpg"
    size, level = None, None
    if copy.exists():
        with Image.open(copy) as image:
            size = image.size
            level = ImageStat.Stat(image.convert("L")).mean[0]
    check("develop: Save copy writes the photo with its settings at full size",
          size == (4240, 2832) and level > levels[1] + 20, f'{size} {level} {saved["toast"]}')
    check("develop: the original's bytes are unchanged", raw_file.read_bytes() == original)
    check("develop: one photo is stored", len(photos()) == 1, str(photos()))

    states = session.run(raw_file, [
        "dump", f"shot:{shot('restart')}",
        "raw-mode", "dump", "rotate-cw", "key:3", "dump", "next", "prev", "dump", "quit",
    ])
    check("develop: four state dumps after a restart", len(states) == 4, f"got {len(states)}")
    if len(states) != 4:
        return
    restarted, embedded, _, rated = states
    check("develop: the settings are kept for the next start", exposure(restarted) == 100, str(restarted["develop"]))
    check("develop: a photo with settings is shown developed whatever the RAW setting says",
          embedded["raw"] == "Embedded" and embedded["viewer"]["source"] == "RawDeveloped", str(embedded["viewer"]))
    check("develop: rotating and rating keep the settings",
          raw_file.read_bytes() != original and exposure(rated) == 100, f'{rated["develop"]} {rated["toast"]}')

    states = session.run(raw_file, [
        "dump", "develop-reset", "dump", "key:D", "drag:1366,230,1440,230", "dump",
        "double-click:1440,230", "dump", "quit",
    ])
    check("develop: four state dumps with the slider", len(states) == 4, f"got {len(states)}")
    if len(states) != 4:
        return
    before, cleared, dragged, clicked = states
    check("develop: neutral again shows the camera preview and stores nothing",
          exposure(before) == 100 and exposure(cleared) == 0 and cleared["viewer"]["source"] == "RawPreview",
          f'{cleared["develop"]} {cleared["viewer"]["source"]}')
    check("develop: dragging a slider changes the value and ends at full resolution",
          exposure(dragged) > 50 and dragged["viewer"]["full_resolution"]
          and dragged["viewer"]["source"] == "RawDeveloped", f'{dragged["develop"]} {dragged["viewer"]}')
    check("develop: a double click resets the slider", exposure(clicked) == 0 and photos() == {},
          f'{clicked["develop"]} {photos()}')

    states = session.run(session.photos / "IMG_0001.JPG", [
        "key:D", "dump", "develop:exposure=1", "dump", "key:F", "dump", "key:D", "dump", "quit",
    ])
    check("develop: other files say that only RAW files can be developed",
          len(states) == 4 and "RAW" in (states[0]["develop"]["unavailable"] or "")
          and "RAW" in (states[1]["toast"] or "") and photos() == {}, str(states and states[-1]["develop"]))
    check("develop: fullscreen hides the panel until D opens it there",
          len(states) == 4 and states[2]["fullscreen"] and not states[2]["lut"]["panel"] and states[3]["lut"]["panel"],
          str([(state["fullscreen"], state["lut"]["panel"]) for state in states]))


SESSIONS = {
    "gallery": gallery,
    "viewer": viewer,
    "viewer-close": viewer_close,
    "rotation": rotation,
    "raw": raw,
    "startup": startup,
    "nested": nested,
    "settings": settings,
    "window": window,
    "delete": delete,
    "rating": rating,
    "keyboard": keyboard,
    "caches": caches,
    "register": register,
    "animation": animation,
    "heic": heic,
    "svg": svg,
    "crop": crop,
    "lut": lut,
    "develop": develop,
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("photos", help="folder made by tools/make_test_photos.py")
    parser.add_argument("--only", choices=SESSIONS, help="run a single session")
    parser.add_argument("--keep", action="store_true", help="keep the temp folders")
    args = parser.parse_args()
    for binary in (RAWV, CLI):
        if not binary.exists():
            sys.exit(f"missing {binary}: run cargo build --release")
    for name, session_check in SESSIONS.items():
        if args.only and args.only != name:
            continue
        print(name)
        work = tempfile.mkdtemp(prefix=f"rawv-verify-{name}-")
        try:
            session_check(Session(args.photos, work))
        finally:
            if not args.keep:
                shutil.rmtree(work, ignore_errors=True)
    print(f"\n{len(failures)} failed" if failures else "\nall checks passed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
