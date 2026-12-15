"""Embedded Codel SDK. The platform wheel includes the native runtime."""
import ctypes as c
from pathlib import Path
import sys
import json
import os


class CodelError(Exception):
    def __init__(self, diagnostic):
        self.diagnostic = diagnostic
        super().__init__(diagnostic["code"] + " " + diagnostic["message"])


_library = "libcodel_ffi.dylib" if sys.platform == "darwin" else "libcodel_ffi.so"
_path = os.environ.get("CODEL_LIBRARY") or str(Path(__file__).with_name(_library))
_lib = c.CDLL(_path)
_callback = c.CFUNCTYPE(None, c.c_size_t, c.c_char_p, c.c_void_p)
_lib.codel_invoke.argtypes = [c.c_char_p, _callback, c.c_size_t]
_lib.codel_invoke.restype = c.c_void_p
_lib.codel_reply.argtypes = [c.c_void_p, c.c_char_p]
_lib.codel_free.argtypes = [c.c_void_p]
_lib.codel_reply.restype = _lib.codel_free.restype = None


def _invoke(op, provider=None, **args):
    @_callback
    def callback(_, call, sink):
        try:
            wire = json.dumps({"ok": provider(json.loads(call))}, allow_nan=False).encode()
        except BaseException as exc:
            wire = b'{"error":"E_STATE_CONFLICT"}' if isinstance(exc, StateConflict) else b'{"error":"E_PROVIDER"}'
        _lib.codel_reply(sink, wire)
    ptr = _lib.codel_invoke(json.dumps(dict(op=op, **args), allow_nan=False).encode(),
                            callback if provider else _callback(), 0)
    try:
        result = json.loads(c.string_at(ptr))
    finally:
        _lib.codel_free(ptr)
    if "error" in result:
        raise CodelError(result["error"])
    return result["ok"]


class StateConflict(Exception):
    """The provider definitively rejected the batch without any writes."""


def validate(source):
    return _invoke("validate", source=source)


class Policy:
    def __init__(self, root, provider=None, entry="registry.yaml", input_schema="input-schema.yaml"):
        result = _invoke("compile", root=os.fspath(root), entry=entry, input=input_schema)
        self._handle = result["handle"]
        self.revision = result["revision"]
        self.provider = provider

    def execute(self, facts, as_of):
        return _invoke("execute", self.provider, handle=self._handle, facts=facts, as_of=as_of)

    def execute_batch(self, requests, as_of):
        return _invoke("execute_batch", self.provider, handle=self._handle, facts=requests, as_of=as_of)

    async def execute_async(self, facts, as_of):
        import asyncio
        return await asyncio.to_thread(self.execute, facts, as_of)

    def record(self, facts, as_of):
        return _invoke("record", self.provider, handle=self._handle, facts=facts, as_of=as_of)

    def replay(self, record):
        return _invoke("replay", handle=self._handle, record=record)

    def close(self):
        _invoke("close", handle=self._handle)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()
