"""Exercise the private Studio pipe adapter without a renderer or a camera."""
import base64
import json
from pathlib import Path
import tempfile
import unittest

from setup.waifu_service import Service, movement


class Viewer:
    def __init__(self):
        self.ops = []
        self.state = {"modelId": "A", "camera": {"active": False}, "visible": False}

    def start(self, path, session, service):
        self.state.update(session=session, service=service)
        return self.state

    def request(self, data, session):
        assert self.state["session"] == session
        self.ops.append(data)
        op = data["op"]
        if op != "close":
            assert data["modelId"] == self.state["modelId"]
        if op == "window":
            self.state["visible"] = data["visible"]
        if op == "camera":
            self.state["camera"]["active"] = data["enabled"]
        if op == "playback":
            self.state["playback"] = {"idle": data["idle"], "playing": data["playing"]}
        if op == "inspect":
            self.state["actions"] = {"inputs": ["MouthOpen", "FaceAngleY", "Unknown"]}
        if op == "frame":
            self.state["png"] = base64.b64encode(b"example").decode()
        return self.state


class WaifuServiceTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        model = Path(folder.name) / "Sample.model3.json"
        model.touch()
        self.viewer = Viewer()
        self.service = Service(self.viewer)
        self.service.start(str(model))
        self.addCleanup(self.service.close)

    def test_preview_follows_visibility_and_window_shares_the_service(self):
        s = self.service
        self.assertTrue(s.status["service"])
        self.assertFalse(s.status["visible"])
        self.assertFalse(s.status["camera"]["active"])
        state, frame = s.tick({"preview": True, "detail": True})
        self.assertEqual(frame, b"example")
        self.assertEqual(self.viewer.ops[-1]["width"], 896)
        self.assertTrue(self.viewer.ops[-1]["transparent"])
        self.assertNotIn("session", json.dumps(state))
        self.assertNotIn("modelId", state)
        self.assertTrue(s.tick({"action": "show"})[0]["visible"])
        self.assertFalse(s.tick({"action": "hide"})[0]["visible"])
        self.assertEqual(sum(op["op"] == "frame" for op in self.viewer.ops), 1)
        self.assertNotIn("camera", [op["op"] for op in self.viewer.ops])
        self.assertTrue(s.tick({"action": "camera-on"})[0]["camera"])
        self.assertFalse(s.tick({"action": "camera-off"})[0]["camera"])
        s.close()
        s.close()
        self.assertEqual(sum(op["op"] == "close" for op in self.viewer.ops), 1)

    def test_drive_only_sends_known_inputs_then_releases_tracking(self):
        s = self.service
        s.tick({"drive": {"mouth": 2, "gesture": "nod", "elapsed": 125, "camera": True}})
        cmd = self.viewer.ops[-1]
        self.assertEqual(cmd["op"], "track")
        self.assertEqual(set(cmd["values"]), {"MouthOpen", "FaceAngleY"})
        self.assertEqual(cmd["values"]["MouthOpen"], 1)
        self.assertFalse(s.status["camera"]["active"])
        s.tick({"drive": None})
        self.assertFalse(s.tracking)
        self.assertTrue(s.status["playback"]["idle"])
        with self.assertRaises(ValueError):
            s.tick({"action": "open"})
        self.viewer.state["modelId"] = "B"
        with self.assertRaises(AssertionError):
            s.tick({"action": "camera-on"})
        self.assertFalse(s.status["camera"]["active"])

    def test_supported_gestures_change_known_channels(self):
        for gesture, key in [("smile", "MouthSmile"), ("blink", "EyeOpenLeft"),
                             ("nod", "FaceAngleY"), ("tilt", "FaceAngleZ"),
                             ("shake", "FaceAngleX"), ("surprise", "BrowLeftY")]:
            self.assertNotEqual(movement({"gesture": gesture, "elapsed": 118})[key], movement({})[key])


if __name__ == "__main__":
    unittest.main()
