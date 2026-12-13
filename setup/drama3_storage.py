"""Opt-in local copies of Drama 3 gate/up rows. The model drive stays authoritative."""
from contextlib import ExitStack
from hashlib import sha256
from pathlib import Path
import os
import shutil
import tempfile
import threading
import weakref

MIB = 1024**2
RESERVE = 2 * 1024**3


def _volume(path):
    return path.stat().st_dev


def _read(file, pos, buf):
    file.seek(pos)
    if file.readinto(buf) != len(buf):
        raise OSError("Incomplete expert read.")


def _tag(index, part, buf):
    digest = sha256(f"kiku-drama3-v1/{index}/{part}/{len(buf)}".encode("ascii"))
    digest.update(buf)
    return digest.digest()


def prepare(locations, folders):
    """Write independent files once, reread and verify before registering them."""
    if len(folders) not in (1, 2):
        raise ValueError("Choose one or two additional drives.")
    folders = [Path(p).resolve(strict=True) for p in folders]
    devices = {_volume(path) for path in {v[0] for v in locations.values()}}
    size = 2 * MIB // len(folders)
    total = (size + 32) * len(locations)
    for folder in folders:
        device = _volume(folder)
        if not folder.is_dir() or device in devices:
            raise ValueError("Each cache needs a separate local volume from the weights and other caches.")
        devices.add(device)
        if shutil.disk_usage(folder).free < total + RESERVE:
            raise OSError("Insufficient space for the cache and a 2 GiB reserve.")
    paths = []
    try:
        with ExitStack() as stack:
            outputs = []
            for folder in folders:
                f = stack.enter_context(tempfile.NamedTemporaryFile(
                    dir=folder, prefix="kiku-drama3-", suffix=".stripe", delete=False))
                paths.append(Path(f.name))
                outputs.append(f)
            inputs = {path: stack.enter_context(path.open("rb", buffering=0))
                      for path in {v[0] for v in locations.values()}}
            buf = bytearray(size)
            expected = [sha256() for _ in outputs]
            for i, key in enumerate(sorted(locations)):
                if key != divmod(i, 256):
                    raise ValueError("Invalid expert order.")
                path, offset = locations[key]
                for part, f in enumerate(outputs):
                    _read(inputs[path], offset + MIB + part * size, buf)
                    tag = _tag(i, part, buf)
                    f.write(buf)
                    f.write(tag)
                    expected[part].update(buf)
                    expected[part].update(tag)
            for part, f in enumerate(outputs):
                f.flush()
                os.fsync(f.fileno())
                f.seek(0)
                actual = sha256()
                while chunk := f.read(4 * MIB):
                    actual.update(chunk)
                if f.tell() != total or actual.digest() != expected[part].digest():
                    raise OSError("Cache verification failed.")
        return [str(p) for p in paths]
    except BaseException:
        for path in paths:
            path.unlink(missing_ok=True)
        raise


class _Cursors(dict):
    """Thread-local handle registry released when its executor thread exits."""


class ExpertReader:
    """One file cursor per thread. Each future owns a disjoint pinned row slice."""

    def __init__(self, locations, stripes=()):
        if len(stripes) > 2:
            raise ValueError("Unsupported drive count.")
        self.locations = locations
        self.stripes = tuple(Path(p) for p in stripes)
        self.local = threading.local()
        self.failed = threading.Event()

    @property
    def drives(self):
        return 1 if self.failed.is_set() else 1 + len(self.stripes)

    def _file(self, path):
        if not hasattr(self.local, "cache"):
            self.local.cache = _Cursors()
        if path not in self.local.cache:
            handle = path.open("rb", buffering=0)
            weakref.finalize(self.local.cache, handle.close)
            self.local.cache[path] = handle
        return self.local.cache[path]

    def _extra(self, key, part, target):
        index = key[0] * 256 + key[1]
        try:
            f = self._file(self.stripes[part])
            _read(f, index * (len(target) + 32), target)
            if f.read(32) != _tag(index, part, target):
                raise OSError("Invalid expert cache.")
        except OSError:
            self.failed.set()
            path, pos = self.locations[key]
            _read(self._file(path), pos + MIB + part * len(target), target)

    def primary(self, key, target):
        path, pos = self.locations[key]
        _read(self._file(path), pos, target)

    def submit(self, pool, key, buf):
        if len(buf) != 3 * MIB:
            raise ValueError("Invalid expert row size.")
        if self.drives == 1:
            return [pool.submit(self.primary, key, buf)]
        size = 2 * MIB // len(self.stripes)
        jobs = [pool.submit(self.primary, key, buf[:MIB])]
        for part in range(len(self.stripes)):
            start = MIB + part * size
            jobs.append(pool.submit(self._extra, key, part, buf[start:start + size]))
        return jobs
