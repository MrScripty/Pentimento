"""Drive real Linux desktop hosts in a private X server and compare the artwork.

Run from the workspace root. Pass --egui, --dioxus, --cef or --electron with
the path to each executable to compare. CEF needs its matching runtime and
helper next to the executable. Electron needs the built shell, UI and WASM.
Each run uses fresh application state.
"""
import argparse
from contextlib import contextmanager
from dataclasses import dataclass
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

from PIL import Image, ImageChops, ImageGrab, ImageStat

from animation import sample
from rendering import PROFILE
from workflow import Client

HOSTS = ("egui", "dioxus", "cef", "electron")


def input_event(*args):
    return subprocess.run(
        ["xdotool", *args], capture_output=True, text=True, timeout=90, check=True
    ).stdout.strip()


def shortcut(editor, key, batch):
    if not batch:
        input_event("keydown", "Control_L", "sleep", "0.4", "key", key,
                    "sleep", "0.4", "keyup", "Control_L")
        return
    # Deliver the full chord between frames as on a busy editor. Pause only
    # this test's private process. Always resume it, even on xdotool failure.
    os.kill(editor.pid, signal.SIGSTOP)
    try:
        input_event("key", "--delay", "0", "ctrl+" + key)
    finally:
        os.kill(editor.pid, signal.SIGCONT)


@dataclass(frozen=True)
class Display:
    """Use the same logical coordinates at each device scale."""
    scale: float

    def physical(self, logical):
        return round(logical * self.scale)

    def xserver(self, width=1920, height=1080):
        return f"-screen 0 {self.physical(width)}x{self.physical(height)}x24 -nolisten tcp"

    def click(self, x, y, *button):
        input_event("mousemove", str(self.physical(x)), str(self.physical(y)),
                    "sleep", "0.4", "click", *button)

    def grab(self):
        image = ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
        assert image.size == (self.physical(1920), self.physical(1080)), image.size
        return image.resize((1920, 1080), Image.Resampling.LANCZOS) if self.scale != 1 else image


def private_display(display):
    """Keep synthetic input, captures and dialogs on a dedicated X server."""
    if not os.environ.get("PENTIMENTO_TEST_X_SERVER"):
        env = dict(os.environ, PENTIMENTO_TEST_X_SERVER="1")
        for key in ("DISPLAY", "WAYLAND_DISPLAY", "PENTIMENTO_DEV"):
            env.pop(key, None)
        os.execvpe("xvfb-run", ["xvfb-run", "-a", "-s", display.xserver(),
                                 "dbus-run-session", "--", sys.executable, "-B", *sys.argv], env)


def capture(display, process, evidence, stage, ready):
    """A window alone says nothing about scene, controls or project readiness."""
    end = time.monotonic() + 90
    while time.monotonic() < end:
        if process.poll() is not None:
            raise RuntimeError(f"Editor exited at {stage} with {process.returncode}. See {evidence}/app.log")
        frame = display.grab()
        if ready(frame):
            frame.save(evidence / f"{stage}.png")
            return
        time.sleep(0.2)
    frame.save(evidence / f"{stage}-timeout.png")
    raise TimeoutError(f"Editor did not reach {stage}. See {evidence}")


def depth_view(display, editor, evidence):
    """The toolbar must switch the rendered pixels and then restore them."""
    def depth(frame):
        channels = frame.crop((780, 360, 1140, 720)).split()
        spread = ImageChops.difference(
            ImageChops.lighter(ImageChops.lighter(*channels[:2]), channels[2]),
            ImageChops.darker(ImageChops.darker(*channels[:2]), channels[2]))
        colored = sum(spread.histogram()[4:])
        return colored < 0.001 * 360**2 and len(channels[0].getcolors()) >= 12

    # Find the D using the host's font metrics. The engine and the toolbar
    # can present a reply a frame apart, so compare both in the same shot.
    with Image.open(evidence / "start.png") as initial:
        label = initial.crop((1650, 10, 1820, 38)).convert("L").point(lambda p: 255 if p > 60 else 0)
        bounds = label.getbbox()
        assert bounds is not None
        x = 1650 + bounds[0] + 5

    def selected(frame):
        r, g, b = frame.getpixel((x - 11, 20))
        return g > 150 and g > r + 10 and g > b + 30

    display.click(x, 24, "1")
    capture(display, editor, evidence, "depth", lambda frame: selected(frame) and depth(frame))
    display.click(x, 24, "1")
    input_event("mousemove", str(display.physical(960)), str(display.physical(540)))
    capture(display, editor, evidence, "restored", lambda frame: (
        max(frame.getpixel((x - 11, 20))) < 50
        and frame.crop((x - 8, 12, x + 8, 36)).convert("L").getextrema()[1] > 135
        and frame.getpixel((960, 500))[0] > 150 and frame.getpixel((960, 500))[1] < 105
    ))


def picture(display, editor, evidence):
    """Open Present and save the path-traced camera image through the host."""
    def last_line(frame):
        # Locate the last line of bright text in the dock. Subpixel rasterization
        # and host scrollbars differ, so the click stays inside the label.
        light = frame.crop((1629, 480, 1900, 1080)).convert("L").point(lambda p: 255 if p > 152 else 0)
        bounds = light.getbbox()
        assert bounds
        return bounds[3] + 480 - 6

    with Image.open(evidence / "saved.png") as frame:
        y = last_line(frame)
    display.click(1680, y, "1")
    capture(display, editor, evidence, "present", lambda frame: last_line(frame) > y + 90)
    display.click(1710, 910, "--repeat", "5", "5")
    time.sleep(1.1)
    frame = display.grab()
    frame.save(evidence / "settings.png")
    display.click(1765, last_line(frame), "1")
    capture(display, editor, evidence, "dialog", lambda frame: max(frame.getpixel((960, 500))) < 90)
    path = evidence / "desktop.png"
    time.sleep(0.5)
    input_event("type", "--delay", "60", str(path))
    time.sleep(0.4)
    input_event("key", "Return")
    capture(display, editor, evidence, "rendered", lambda _: path.exists() and path.stat().st_size > 0)


def request_close(window):
    """Send the same protocol message as a window manager's Close action."""
    from Xlib import X, display, protocol
    connection = display.Display()
    try:
        target = connection.create_resource_object("window", int(window))
        event = protocol.event.ClientMessage(
            window=target, client_type=connection.intern_atom("WM_PROTOCOLS"),
            data=(32, [connection.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0]))
        target.send_event(event)
        connection.sync()
    finally:
        connection.close()


def cancel_close(display, editor, window, evidence):
    request_close(window)
    dialog = input_event("search", "--sync", "--onlyvisible", "--class", "zenity").splitlines()[0]
    input_event("windowfocus", dialog)
    time.sleep(0.3)
    display.grab().save(evidence / "unsaved.png")
    input_event("key", "Escape")
    input_event("windowfocus", window)
    time.sleep(0.6)
    assert editor.poll() is None, "A cancelled close discarded the unsaved edit"


@contextmanager
def native_editor(display, frontend, binary, temporary, evidence, startup=None):
    """Run an isolated native editor, closing its subprocesses even on failed assertions."""
    env = dict(os.environ, HOME=temporary, XDG_STATE_HOME=temporary, XDG_RUNTIME_DIR=temporary,
               XDG_CONFIG_HOME=temporary, XDG_CACHE_HOME=temporary, GDK_BACKEND="x11",
               WINIT_X11_SCALE_FACTOR=str(display.scale),
               PENTIMENTO_COMPOSITE=frontend, PENTIMENTO_NATIVE_DIAGNOSTICS="1")
    args = [str(binary)]
    if frontend == "cef":
        env["LD_LIBRARY_PATH"] = os.pathsep.join([str(binary.parent), env.get("LD_LIBRARY_PATH", "")])
        if os.environ.get("PENTIMENTO_CEF_RENDERING") == "software":
            args.extend(["--disable-gpu", "--disable-gpu-compositing"])
    if startup is not None:
        args.extend(["--open", str(startup)])
    with (evidence / "app.log").open("w") as log:
        editor = subprocess.Popen(args, env=env, stdout=log, stderr=log, start_new_session=True)
        try:
            window = input_event("search", "--sync", "--onlyvisible", "--name", "^Pentimento$").splitlines()[0]
            width, height = str(display.physical(1920)), str(display.physical(1080))
            input_event("windowsize", "--sync", window, width, height, "windowfocus", window)
            yield editor, window
        finally:
            if editor.poll() is None:
                os.killpg(editor.pid, signal.SIGTERM)
            try:
                editor.wait(timeout=12)
            except subprocess.TimeoutExpired:
                os.killpg(editor.pid, signal.SIGKILL)
                editor.wait()
    assert "panicked at" not in (evidence / "app.log").read_text(errors="replace")


def web_editor(display, frontend, binary, evidence, **options):
    """Drive either the packaged Electron shell or the standalone WASM application."""
    env = dict(os.environ, PENTIMENTO_PARITY_DIR=str(evidence),
               PENTIMENTO_TEST_SCALE=str(display.scale), HEADED="1",
               OUTPUT_PROJECT=str(evidence / "saved.pentimento"),
               SCREENSHOT=str(evidence / "saved.png"), **options)
    env.pop("PENTIMENTO_ELECTRON_BIN", None)
    env.pop("DBUS_SESSION_BUS_ADDRESS", None)
    if frontend == "electron":
        env["PENTIMENTO_ELECTRON_BIN"] = str(binary)
    else:
        env["CHROMIUM_PATH"] = str(binary)
    # Electron reserves a border if given the whole screen.
    with (evidence / "app.log").open("w") as log:
        subprocess.run(["xvfb-run", "-a", "-s", display.xserver(2304, 1296),
                        "node", "tests/browser/workflow.mjs"], env=env, timeout=360,
                       stdout=log, stderr=log, check=True)


def exercise(display, frontend, binary, source, evidence, *, startup=False, close=False, batch=False):
    evidence.mkdir()
    if frontend == "electron":
        web_editor(display, frontend, binary, evidence, INPUT_PROJECT=str(source),
                   OUTPUT_RENDER=str(evidence / "desktop.png"))
        return
    with tempfile.TemporaryDirectory(prefix="pentimento-") as temporary:
        name = "Ébauche animée.pentimento" if startup else "Animated sketch.pentimento"
        project = Path(temporary) / name
        shutil.copyfile(source, project)
        original = project.read_bytes()
        with native_editor(display, frontend, binary, temporary, evidence,
                           project if startup else None) as (editor, window):
            if not startup:
                capture(display, editor, evidence, "start", lambda frame: (
                    frame.size == (1920, 1080)
                    and frame.getpixel((960, 500))[0] > 150
                    and frame.getpixel((960, 500))[1] < 105
                    # Sky lighting and shadows can arrive after the first object frame.
                    and frame.getpixel((500, 120))[0] > 170
                    and frame.getpixel((921, 530))[0] > 100
                    and 15 < frame.getpixel((500, 20))[0] < 80
                    and 20 < frame.getpixel((1650, 966))[0] < 75
                ))
                depth_view(display, editor, evidence)
                shortcut(editor, "o", batch)
                capture(display, editor, evidence, "open", lambda frame: max(frame.getpixel((960, 500))) < 80)
                input_event("type", "--delay", "85", str(project))
                time.sleep(0.4)
                input_event("key", "Return")
            capture(display, editor, evidence, "scene", lambda frame: (
                90 < frame.getpixel((960, 500))[0] < 190
                and frame.getpixel((960, 500))[2] > frame.getpixel((960, 500))[0]
                and frame.getpixel((752, 545))[0] > 170
                and frame.getpixel((970, 610))[0] > 170
            ))
            display.click(870, 451, "4")
            capture(display, editor, evidence, "zoom", lambda frame: 90 < frame.getpixel((970, 610))[0] < 170)
            if close:
                cancel_close(display, editor, window, evidence)
                assert project.read_bytes() == original, "Cancel must leave the last save intact"
            shortcut(editor, "s", batch)
            capture(display, editor, evidence, "saved", lambda _: project.exists() and project.read_bytes() != original)
            shutil.copyfile(project, evidence / "saved.pentimento")
            picture(display, editor, evidence)
            if close:
                request_close(window)
                assert editor.wait(timeout=30) == 0, "A saved document must close cleanly"


def inspect(binary, path, evidence=None):
    with Client(binary) as client:
        scene = client.send("open", path=str(path))
        mesh = client.send("geometry", id="1")
        if evidence:
            path = evidence / "camera.png"
            client.send("render_project", path=str(path))
            assert (evidence / "desktop.png").read_bytes() == path.read_bytes(), "Desktop and agent pictures differ"
            client.send("render", path=str(evidence / "render.png"), settings={"width": 192, "height": 192})
            next_edit = dict(op="pose", id="1", cursor=dict(clip="Lift", seconds=1.0))
            client.send("edit", edits=[next_edit])
            assert client.send("geometry", id="1")["positions"] != mesh["positions"]
            assert client.send("undo") == scene
            client.send("redo")
            client.send("save", path=str(evidence / "continued.pentimento"))
            client.send("export", path=str(evidence / "continued.glb"))
        return scene, mesh


def compare(reference, evidence, *, startup=False):
    """Check scene pixels separately from font and control rasterization."""
    assert (reference / "render.png").read_bytes() == (evidence / "render.png").read_bytes()
    stages = ("scene", "zoom") if startup else ("start", "depth", "restored", "scene", "zoom")
    return compare_stages(reference, evidence, stages)


def compare_stages(reference, evidence, stages):
    differences = {}
    for stage in stages:
        with Image.open(reference / f"{stage}.png") as a, Image.open(evidence / f"{stage}.png") as b:
            assert a.size == b.size == (1920, 1080), (a.size, b.size)
            delta = ImageChops.difference(a.convert("RGB"), b.convert("RGB"))
            regions = {"viewport": (48, 72, 1560, 960), "toolbar": (0, 0, 1920, 48),
                       "dock": (1616, 48, 1920, 1080)}
            differences[stage] = {name: round(max(ImageStat.Stat(delta.crop(rect)).mean), 3)
                                  for name, rect in regions.items()}
            assert differences[stage]["viewport"] < 3, differences
            assert differences[stage]["toolbar"] < 8, differences
            assert differences[stage]["dock"] < 8, differences
    return differences


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agent", type=Path)
    for host in HOSTS:
        parser.add_argument("--" + host, type=Path)
    parser.add_argument("--evidence", type=Path, required=True, help="Fresh output directory")
    parser.add_argument("--startup", action="store_true",
                        help="Also open the project from the native command line and compare the edit")
    parser.add_argument("--batch", action="store_true",
                        help="Send whole shortcut chords between native frames")
    parser.add_argument("--close", action="store_true",
                        help="Cancel an unsaved native window close and then close after saving (needs python-xlib and Zenity)")
    parser.add_argument("--scale", type=float, default=1.0, choices=(1, 1.25, 1.5, 2),
                        help="Display pixels per logical pixel. The editor is always 1920 × 1080 logical pixels.")
    args = parser.parse_args()
    display = Display(args.scale)
    editors = [(key, getattr(args, key)) for key in HOSTS if getattr(args, key)]
    if not editors:
        parser.error("Select one or more prebuilt desktop hosts")
    private_display(display)
    root = args.evidence.resolve()
    root.mkdir(parents=True)
    binary = str(args.agent.resolve())
    sample(binary, root, reimport=False)
    source = root / "animated.pentimento"
    with Client(binary) as client:
        client.send("open", path=str(source))
        client.send("edit", edits=[dict(op="render_profile", settings=PROFILE)])
        client.send("save", path=str(source))
    original, geometry = inspect(binary, source)
    reference = None
    results = {}
    for name, exe in editors:
        print(f"Exercising {name}", flush=True)
        target = root / name
        exercise(display, name, exe.resolve(), source, target, close=args.close, batch=args.batch)
        after, mesh = inspect(binary, target / "saved.pentimento", target)
        assert mesh == geometry
        assert after == dict(original, camera=after["camera"])
        assert after["camera"]["distance"] < original["camera"]["distance"]
        if reference is None:
            reference = target, after
        assert after == reference[1], name
        results[name] = dict(camera=after["camera"], max_channel_mean_error=compare(reference[0], target))
        if args.startup and name != "electron":
            startup = root / (name + "-startup")
            exercise(display, name, exe.resolve(), source, startup, startup=True, close=args.close, batch=args.batch)
            assert inspect(binary, startup / "saved.pentimento", startup) == (after, mesh)
            results[name]["startup"] = compare(target, startup, startup=True)
        (root / "comparison.json").write_text(json.dumps(results, indent=2) + "\n")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
