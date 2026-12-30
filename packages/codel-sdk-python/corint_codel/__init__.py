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
                "E_TIMEOUT", "E_TRANSPORT", "E_STATE_CONFLICT", "E_STATE_ROUTE", "E_PROVIDER_BUSY"):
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


def check_sql_schema(resources, provider=None):
    """Inspect all configured SQL sources or require one named provider."""
    return _invoke("check_sql_schema", provider_id=provider,
                   resources=resources if isinstance(resources, dict) else os.fspath(resources))


class Policy:
    """Fixed policy, optionally pinned from a live engine."""

    def __init__(self, root, provider=None, entry="registry.yaml", input_schema="input-schema.yaml", *, resources=None):
        self._open("compile", root, provider, entry, input_schema, resources)

    def _open(self, op, root, provider, entry, input_schema, resources, **options):
        if resources is not None and provider is not None:
            raise ValueError("choose resources or a callback")
        if resources is not None:
            options["resources"] = resources if isinstance(resources, dict) else os.fspath(resources)
        result = _invoke(op, root=os.fspath(root), entry=entry, input=input_schema,
                         host_provider=provider is not None, **options)
        self._attach(result, provider)

    def _attach(self, result, provider):
        self._managed = result["managed"]
        self._handle = result["handle"]
        self._revision = result["revision"]
        self.provider = provider

    @property
    def revision(self):
        return self._revision

    def execute_response(self, facts, as_of, *, trace=False):
        """Return execution_id and public decision. Trace operands are for trusted diagnostics only."""
        return _invoke("execute_response", self.provider, handle=self._handle, facts=facts, as_of=as_of, trace=trace)

    def execute(self, facts, as_of):
        return _invoke("execute", self.provider, handle=self._handle, facts=facts, as_of=as_of)

    def inspect(self, resource=None):
        """Return static policy references, warnings and revision, without evaluating."""
        return _invoke("inspect", handle=self._handle, resource=resource)

    def catalog(self):
        """Return logical metadata for the active managed runtime."""
        return _invoke("catalog", handle=self._handle)

    def dispatch(self, facts, as_of, request_id=None, journal=None):
        """Without a host request ID, each dispatch starts a new execution."""
        return _invoke("dispatch", self.provider, handle=self._handle, facts=facts, as_of=as_of,
                       request_id=request_id, journal=os.fspath(journal))

    def recover_actions(self, request_id=None, journal=None, *, execution_id=None):
        return _invoke("recover_actions", self.provider, handle=self._handle,
                       request_id=request_id, execution_id=execution_id, journal=os.fspath(journal))

    def action_status(self, journal, request_id=None, *, execution_id=None):
        return _invoke("action_status", handle=self._handle, request_id=request_id,
                       execution_id=execution_id, journal=os.fspath(journal))

    def abandon_action(self, journal, request_id=None, *, execution_id=None):
        return _invoke("abandon_action", handle=self._handle, request_id=request_id,
                       execution_id=execution_id, journal=os.fspath(journal))

    def execute_batch(self, requests, as_of):
        return _invoke("execute_batch", self.provider, handle=self._handle, facts=requests, as_of=as_of)

    async def execute_async(self, facts, as_of):
        import asyncio
        import inspect

        provider = self.provider
        if self._managed:
            if provider is not None:
                raise ValueError("choose resources or a callback")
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

    def record_detailed(self, facts, as_of):
        """Evaluate once and return a replayable record and separate trace details."""
        return _invoke("record_detailed", self.provider, handle=self._handle, facts=facts, as_of=as_of)

    def check_catalog(self, catalog):
        """Return the compatible Catalog revision without opening providers."""
        return _invoke("check_catalog", handle=self._handle, catalog=catalog)

    def simulate(self, record, *, catalog=None):
        """Simulate the current policy using only unambiguous frozen observations."""
        return _invoke("simulate", handle=self._handle, record=record, catalog=catalog)

    def replay(self, record, *, catalog=None):
        """Verify a recorded decision with its original offline Catalog, when pinned."""
        return _invoke("replay", handle=self._handle, record=record, catalog=catalog)

    def close(self):
        _invoke("close", handle=self._handle)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


class Engine(Policy):
    """Reloadable repository. Close each pinned Policy independently."""

    def __init__(self, root, provider=None, entry="registry.yaml", input_schema="input-schema.yaml", *,
                 resources=None, reload="manual", debounce_ms=500, poll_interval_ms=5000):
        config = dict(mode=reload, debounce_ms=debounce_ms, poll_interval_ms=poll_interval_ms)
        self._open("open", root, provider, entry, input_schema, resources, reload=config)

    def reload_status(self):
        return _invoke("reload_status", handle=self._handle)

    @property
    def revision(self):
        return _invoke("revision", handle=self._handle)

    def reload(self):
        return _invoke("reload", handle=self._handle)

    def snapshot(self):
        pinned = Policy.__new__(Policy)
        pinned._attach(_invoke("snapshot", handle=self._handle), self.provider)
        return pinned


def capabilities():
    """Return the loaded native library's language and tool contract."""
    return _invoke("capabilities")
