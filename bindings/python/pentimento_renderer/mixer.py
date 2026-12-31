"""Interactive, local Light Mixer for Pentimento editable EXR archives."""

import argparse
import json
import tkinter as tk
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tkinter import filedialog, messagebox, ttk

from . import Worker


def catalog(worker):
    page = worker.request("receivers")
    receivers = page["objects"]
    while len(receivers) < page["total"]:
        receivers.extend(worker.request("receivers", offset=len(receivers))["objects"])
    return page["report"], page["sources"], receivers


def export(worker, mix, path):
    """Publish complete output only. Never replace an existing image."""
    from tempfile import NamedTemporaryFile
    import os

    with NamedTemporaryFile(dir=path.parent, suffix=".exr") as temp:
        with worker.chunks(worker.request("archive", mix=mix)) as blocks:
            for block in blocks:
                temp.write(block)
        temp.flush()
        os.link(temp.name, path)


class Mixer:
    """Tk owns the controls. One background task at a time owns the worker."""

    def __init__(self, root, worker, pool, view="png"):
        self.root, self.worker, self.pool, self.view = root, worker, pool, view
        report, sources, self.receivers = catalog(worker)
        self.width, self.height = report["size"]
        self.mix = {}
        self.task = self.pending_export = None
        self.dirty = True
        self.frame = None
        root.title("Pentimento  /  Light Mixer")
        root.geometry("1330x780")
        root.minsize(780, 680)
        self.status = tk.StringVar(value="Preparing preview…")
        ttk.Label(root, textvariable=self.status, padding=8).pack(side="bottom", fill="x")
        bar = ttk.Frame(root, padding=10)
        bar.pack(side="top", fill="x")
        title = f'{self.width} × {self.height}     {report["working_space"]}     {len(sources)} sources'
        ttk.Label(bar, text=title).pack(side="left")
        self.original = tk.BooleanVar()
        ttk.Checkbutton(bar, text="Compare original", variable=self.original,
                        command=self.refresh).pack(side="left", padx=18)
        ttk.Button(bar, text="Reset all", command=self.reset).pack(side="left")
        self.save = ttk.Button(bar, text="Export editable EXR…", command=self.choose_export)
        self.save.pack(side="right")
        ttk.Button(bar, text="Copy mix JSON", command=self.copy).pack(side="right", padx=8)
        pane = ttk.Frame(root, padding=(8, 4))
        pane.pack(side="right", fill="y")
        self.canvas = tk.Canvas(root, bg="#17191c", highlightthickness=0)
        self.canvas.pack(side="left", fill="both", expand=True)
        self.canvas.bind("<Configure>", self.resize)
        self.global_controls = {}
        self.slider(pane, "Exposure (EV)", -8, 8, 0, self.global_controls, "exposure_stops")
        for key in ("direct", "indirect", "diffuse", "specular", "transmission", "volume"):
            self.slider(pane, key.title(), 0, 4, 1, self.global_controls, key)
        ttk.Separator(pane).pack(fill="x", pady=10)
        self.source = self.combo(pane, "Light", sources)
        self.receiver = self.combo(pane, "Receiver", ["All objects"] + [
            obj["label"] for obj in self.receivers])
        self.controls = ttk.Frame(pane)
        self.controls.pack(fill="x")
        self.select()
        self.root.protocol("WM_DELETE_WINDOW", self.close)
        self.tick()

    def close(self):
        if self.pending_export or (self.task and self.exporting):
            self.status.set("Wait for the current export to finish before closing.")
            return
        self.root.destroy()

    def resize(self, _event):
        if self.frame:
            self.center()
        self.refresh()

    def center(self):
        self.canvas.coords("image", self.canvas.winfo_width() // 2, self.canvas.winfo_height() // 2)

    def combo(self, pane, label, options):
        row = ttk.Frame(pane)
        row.pack(fill="x", pady=3)
        ttk.Label(row, text=label, width=10).pack(side="left")
        control = ttk.Combobox(row, values=options, state="readonly", width=22)
        control.current(0)
        control.pack(side="right")
        control.bind("<<ComboboxSelected>>", self.select)
        return control

    def slider(self, parent, label, low, high, default, target, key):
        row = ttk.Frame(parent)
        row.pack(fill="x", pady=2)
        ttk.Label(row, text=label, width=15).pack(side="left")
        value = tk.DoubleVar(value=target.get(key, default))
        readout = ttk.Label(row, width=6, anchor="e")
        readout.pack(side="right")

        def change(*_):
            v = round(value.get(), 2)
            readout.configure(text=f"{v:.2f}")
            if target is not self.global_controls:
                target[key] = v
            self.refresh()

        value.trace_add("write", change)
        ttk.Scale(row, from_=low, to=high, variable=value, length=148).pack(side="left")
        readout.configure(text=f"{value.get():.2f}")
        if target is self.global_controls:
            target[key] = value
        return value

    def select(self, _event=None):
        for value in getattr(self, "local", {}).values():
            for modes, callback in value.trace_info():
                value.trace_remove(modes, callback)
        for child in self.controls.winfo_children():
            child.destroy()
        source = self.source.get()
        index = self.receiver.current()
        key = (source, self.receivers[index - 1]["id"] if index else None)
        settings = self.mix.setdefault(key, {})
        self.local = {}
        for channel in ("intensity", "red", "green", "blue"):
            self.local[channel] = self.slider(self.controls, channel.title(), 0, 4, 1,
                                              settings, channel)
        if not index:
            for channel in ("direct", "indirect"):
                self.local[channel] = self.slider(self.controls, "Light " + channel, 0, 4, 1,
                                                  settings, channel)
            self.local["kelvin"] = self.slider(self.controls, "Tint (K)", 1000, 20000, 6500,
                                               settings, "kelvin")
            enabled = tk.BooleanVar(value=settings.get("tint", False))
            self.local["tint"] = enabled

            def tint():
                settings["tint"] = enabled.get()
                self.refresh()

            ttk.Checkbutton(self.controls, text="Apply temperature tint", variable=enabled,
                            command=tint).pack(anchor="w")

    def snapshot(self):
        result = {k: round(v.get(), 2) for k, v in self.global_controls.items()}
        groups, objects = {}, {}
        for (source, receiver), settings in self.mix.items():
            if not settings:
                continue
            rgb = [settings.get(key, 1) * settings.get("intensity", 1)
                   for key in ("red", "green", "blue")]
            if receiver is not None:
                objects.setdefault(receiver, {})[source] = rgb
            else:
                group = dict(sources=[source], color=rgb, direct=settings.get("direct", 1),
                             indirect=settings.get("indirect", 1))
                if settings.get("tint"):
                    group["temperature_kelvin"] = settings.get("kelvin", 6500)
                groups[source] = group
        return dict(result, groups=groups, objects=objects)

    def reset(self):
        self.original.set(False)
        self.mix.clear()
        for key, value in self.global_controls.items():
            value.set(0 if key == "exposure_stops" else 1)
        self.select()
        self.refresh()

    def refresh(self):
        self.dirty = True

    def copy(self):
        self.root.clipboard_clear()
        self.root.clipboard_append(json.dumps(self.snapshot(), indent=2))

    def choose_export(self):
        name = filedialog.asksaveasfilename(defaultextension=".exr", confirmoverwrite=False,
                                           filetypes=[("Editable OpenEXR", "*.exr")])
        if name:
            path = Path(name)
            if path.exists() or path.suffix.lower() != ".exr":
                messagebox.showerror("Export", "Choose a new file ending in .exr")
                return
            self.pending_export = (self.snapshot(), path)
            self.save.state(["disabled"])

    def tick(self):
        if self.task and self.task.done():
            try:
                result = self.task.result()
                if self.exporting:
                    self.status.set("Saved " + str(self.exporting))
                elif not self.dirty:
                    self.frame = tk.PhotoImage(data=result["data_base64"], format="png")
                    self.canvas.delete("image")
                    self.canvas.create_image(0, 0, image=self.frame, tags="image")
                    self.center()
                    w, h = result["size"]
                    mode = "Original" if self.original.get() else "Mix"
                    self.status.set(f"{mode}    {w} × {h}    sRGB preview")
            except Exception as error:
                self.status.set(str(error))
            finally:
                if self.exporting:
                    self.save.state(["!disabled"])
                self.task = None
        if not self.task and self.pending_export:
            mix, self.exporting = self.pending_export
            self.pending_export = None
            self.status.set("Exporting full resolution…")
            self.task = self.pool.submit(export, self.worker, mix, self.exporting)
        elif not self.task and self.dirty and self.canvas.winfo_width() > 1:
            self.dirty = False
            self.exporting = None
            w, h = self.canvas.winfo_width(), self.canvas.winfo_height()
            scale = min(64, max(1, -(-self.width // w), -(-self.height // h)))
            mix = {} if self.original.get() else self.snapshot()
            self.task = self.pool.submit(self.worker.request, "view", format=self.view,
                                         mix=mix, downsample=scale)
        self.root.after(30, self.tick)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--worker", default="pentimento-render-agent")
    parser.add_argument("--ocio", nargs=3, metavar=("CONFIG", "DISPLAY", "VIEW"))
    args = parser.parse_args()
    with Worker(args.worker, "--lightmap", args.archive) as worker, ThreadPoolExecutor(1) as pool:
        if args.ocio:
            from .ocio import install_srgb, ocio, processor
            config, display, view = args.ocio
            cpu = processor(ocio.Config.CreateFromFile(config), display, view)
            install_srgb(worker, cpu, view)
        root = tk.Tk()
        Mixer(root, worker, pool, "preview" if args.ocio else "png")
        root.mainloop()


if __name__ == "__main__":
    main()
