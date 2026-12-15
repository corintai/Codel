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
            wire = json.dumps(_failure(exc)).encode()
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


class AsOfUnavailable(Exception):
    """The provider cannot honor the requested historical snapshot."""


def _failure(exc):
    if isinstance(exc, AsOfUnavailable):
        return {"error": "E_AS_OF_UNAVAILABLE"}
    code = exc.diagnostic.get("code") if isinstance(exc, CodelError) else getattr(exc, "code", None)
    if code in ("E_FEATURE_FRESHNESS", "E_AS_OF_UNAVAILABLE", "E_BINDING", "E_EXECUTION_LIMIT", "E_LIST_UNAVAILABLE",
                "E_TIMEOUT", "E_TRANSPORT"):
        return {"error": code}
    if isinstance(exc, StateConflict):
        return {"error": "E_STATE_CONFLICT"}
    if isinstance(exc, TimeoutError):
        return {"error": "E_TIMEOUT"}
    if isinstance(exc, ConnectionError):
        return {"error": "E_TRANSPORT"}
    return {"error": "E_PROVIDER"}


def validate(source):
    return _invoke("validate", source=source)


class Policy:
    def __init__(self, root, provider=None, entry="registry.yaml", input_schema="input-schema.yaml", *, bindings=None):
        if bindings is not None and provider is not None:
            raise ValueError("choose bindings or a callback")
        options = {} if bindings is None else {"bindings": os.fspath(bindings)}
        result = _invoke("compile", root=os.fspath(root), entry=entry, input=input_schema, **options)
        self._managed = bindings is not None
        self._handle = result["handle"]
        self.revision = result["revision"]
        self.provider = provider

    def execute(self, facts, as_of):
        return _invoke("execute", self.provider, handle=self._handle, facts=facts, as_of=as_of)

    def execute_batch(self, requests, as_of):
        return _invoke("execute_batch", self.provider, handle=self._handle, facts=requests, as_of=as_of)

    async def execute_async(self, facts, as_of):
        import asyncio
        import inspect

        provider = self.provider
        if self._managed:
            if provider is not None:
                raise ValueError("choose bindings or a callback")
            handle = self._handle
            run = _invoke("reserve_run", handle=handle)
            try:
                step = await asyncio.to_thread(_invoke, "start", handle=handle, facts=facts, as_of=as_of, run=run)
                return step["result"]
            finally:
                try:
                    _invoke("interrupt_run", handle=handle, run=run)
                except CodelError:
                    pass  # close already releases all run tokens
        is_async = (inspect.iscoroutinefunction(provider) or
                    inspect.iscoroutinefunction(getattr(provider, "__call__", None)))

        async def invoke(call):
            if provider is None:
                return {"error": "E_BINDING"}
            try:
                value = await provider(call) if is_async else await asyncio.to_thread(provider, call)
                return {"ok": value}
            except Exception as exc:
                return _failure(exc)

        handle = self._handle

        def discard(step):
            if "pending" in step:
                try:
                    _invoke("cancel", handle=handle, pending=step["pending"])
                except CodelError:
                    pass  # Already closed or consumed.

        async def advance(op, **kwargs):
            task = asyncio.create_task(asyncio.to_thread(_invoke, op, handle=handle, **kwargs))
            try:
                return await asyncio.shield(task)
            except asyncio.CancelledError:
                # Polling native code cannot be interrupted. Release a late continuation.
                task.add_done_callback(lambda t: discard(t.result()) if not t.cancelled() and not t.exception() else None)
                raise

        step = await advance("start", facts=facts, as_of=as_of)
        while "pending" in step:
            try:
                if "siblings" in step:
                    calls = [step["call"], *step["siblings"]]
                    responses = await asyncio.gather(*(invoke(call) for call in calls))
                    step = await advance("resume", pending=step["pending"], responses=responses)
                else:
                    response = await invoke(step["call"])
                    step = await advance("resume", pending=step["pending"], response=response)
            except BaseException:
                discard(step)
                raise
        return step["result"]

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
