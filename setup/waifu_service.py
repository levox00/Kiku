"""Studio's private pipe adapter for the optional, separately installed Kiku Waifu service."""
import base64
import importlib.util
import inspect
import json
import math
from pathlib import Path
import secrets
import sys
import time

SIDE = 448
INPUTS = {"FaceAngleX", "FaceAngleY", "FaceAngleZ", "MouthOpen", "MouthSmile",
          "EyeOpenLeft", "EyeOpenRight", "BrowLeftY", "BrowRightY"}


def movement(drive):
    """Only channel values from Kiku's own playout, never free-form instructions."""
    mouth = min(1.0, max(0.0, float(drive.get("mouth", 0))))
    t = min(1.0, max(0.0, float(drive.get("elapsed", 0)) / 1250))
    cue = drive.get("gesture")
    arc = math.sin(math.pi * t) ** 2
    beat = math.sin(4 * math.pi * t) * arc
    lift = arc if cue == "surprise" else 0
    blink = math.sin(math.pi * min(1, t * 5)) ** 2 if cue == "blink" else 0
    return {
        "MouthOpen": max(mouth, 0.32 * lift),
        "MouthSmile": 0.88 * arc if cue == "smile" else 0.0,
        "FaceAngleX": 15 * beat if cue == "shake" else 0.0,
        "FaceAngleY": (-13 * beat if cue == "nod" else 0.0) + 7 * lift - mouth * 2.4,
        "FaceAngleZ": 13 * arc if cue == "tilt" else 0.0,
        "EyeOpenLeft": 1 - blink, "EyeOpenRight": 1 - blink,
        "BrowLeftY": 0.5 + 0.38 * lift, "BrowRightY": 0.5 + 0.38 * lift,
    }


def local(path):
    if not isinstance(path, str) or path.startswith(("//", "\\\\")) or not Path(path).is_absolute():
        raise ValueError("Local file required")
    p = Path(path).resolve(strict=True)
    if str(p).startswith(("//", "\\\\")) or not p.is_file():
        raise ValueError("Local file required")
    return p


def load_viewer(path):
    # The user links the trusted viewer installation, separately from any model.
    p = local(path)
    if p.name.lower() != "viewer.py" or not (p.parent / "brand.json").is_file():
        raise ValueError("Viewer installation required")
    spec = importlib.util.spec_from_file_location("kiku_viewer", p)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    if "service" not in inspect.signature(module.start).parameters:
        raise ValueError("Service mode required")
    return module


class Service:
    def __init__(self, viewer):
        self.viewer = viewer
        self.session = "companion-" + secrets.token_hex(8)
        self.model = None
        self.inputs = set()
        self.status = {}
        self.checked = 0
        self.last = {}
        self.trial = None
        self.tracking = False
        self.started = False

    def request(self, op, **args):
        res = self.viewer.request(dict(op=op, modelId=self.model, **args), session=self.session)
        if res.get("modelId") != self.model:
            raise ValueError("Model changed")
        return res

    def start(self, path):
        model = local(path)
        if not model.name.lower().endswith(".model3.json"):
            raise ValueError("Runtime export required")
        self.started = True
        state = self.viewer.start(str(model), session=self.session, service=True)
        if state.get("session") != self.session or not state.get("service") or not state.get("modelId"):
            raise ValueError("Mismatched service")
        self.model = state["modelId"]
        info = self.request("inspect", section="actions")["actions"]
        self.inputs = INPUTS.intersection(info["inputs"])
        self.status = self.request("playback", idle=True, playing=True)
        self.checked = time.monotonic()

    def close(self):
        if self.started:
            # Only this randomly named child belongs to us, even if its model changed.
            self.started = False
            try:
                self.viewer.request({"op": "close"}, session=self.session)
            except Exception:
                pass

    def track(self, drive, now):
        testing = self.trial is not None
        if testing:
            elapsed = (now - self.trial) * 1000
            if elapsed >= 2500:
                self.trial = None
                testing = False
            else:
                drive = {"mouth": 0.45 - 0.45 * math.cos(elapsed / 66),
                         "gesture": "nod" if elapsed < 1250 else "smile", "elapsed": elapsed % 1250}
        if not self.inputs:
            return False
        active = drive and (drive.get("gesture") or drive.get("mouth", 0) > 0.015)
        if active:
            values = {k: round(v, 3) for k, v in movement(drive).items() if k in self.inputs}
            if values != self.last:
                self.status = self.request("track", values=values)
                self.last = values
            self.tracking = True
        elif self.tracking:
            # Removing the tracking layer releases eyes and head to the authored idle.
            playing = self.status.get("playback", {}).get("idle", False)
            self.status = self.request("stop")
            if playing:
                self.status = self.request("playback", idle=True, playing=True)
            self.last = {}
            self.tracking = False
        return testing

    def tick(self, message):
        now = time.monotonic()
        command = message.get("action", "")
        notice = ""
        if command in ("show", "hide"):
            self.status = self.request("window", visible=command == "show")
        elif command in ("camera-on", "camera-off"):
            try:
                self.status = self.request("camera", enabled=command == "camera-on")
            except Exception:
                notice = "Camera unavailable. Check OBS Virtual Camera and close any other sender."
                self.status = self.request("status")
        elif command == "test":
            self.trial = now
        elif command:
            raise ValueError("Unknown command")
        drive = message.get("drive")
        testing = self.track(drive, now)
        if now - self.checked >= 0.5:
            self.status = self.request("status")
            self.checked = now
        camera = self.status.get("camera", {})
        if camera.get("error"):
            notice = "Camera unavailable. Check OBS Virtual Camera and close any other sender."
        png = b""
        if message.get("preview"):
            side = 2 * SIDE if message.get("detail") else SIDE
            frame = self.request("frame", width=side, height=side, transparent=True)
            png = base64.b64decode(frame["png"], validate=True)
            if not 0 < len(png) <= 4_000_000:
                raise ValueError("Invalid frame")
        header = dict(size=len(png), visible=bool(self.status.get("visible")), notice=notice,
                      camera=bool(camera.get("active")), cameraAvailable="active" in camera,
                      width=camera.get("width"), height=camera.get("height"), fps=camera.get("fps"),
                      tracking=bool(self.inputs), mouth="MouthOpen" in self.inputs,
                      testing=testing, playing=bool(self.status.get("playback", {}).get("playing")))
        return header, png


def send(header, frame=b""):
    out = sys.stdout.buffer
    out.write(json.dumps(header, ensure_ascii=True).encode() + b"\n")
    out.write(frame)
    out.flush()


def main():
    service = None
    # Keep private file paths and exceptions away from the public UI and logs.
    error = "Link a trusted Kiku Waifu viewer.py with service mode."
    try:
        config = json.loads(sys.stdin.buffer.readline())
        service = Service(load_viewer(config["viewer"]))
        error = "Cannot start the viewer. Check the Live2D export and viewer dependencies."
        service.start(config["model"])
        error = "Viewer connection lost or model changed. Restart the service."
        for line in sys.stdin.buffer:
            message = json.loads(line)
            if message.get("action") == "stop":
                break
            send(*service.tick(message))
    except (BrokenPipeError, KeyboardInterrupt):
        pass
    except Exception:
        send({"error": error})
    finally:
        if service:
            service.close()


if __name__ == "__main__":
    main()
