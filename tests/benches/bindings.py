"""Run from the repo root with the release native library and local SDK."""
import asyncio
import ctypes
import json
import os
from pathlib import Path
from time import perf_counter_ns

from corint_codel import Policy

facts = json.loads(Path("tests/bindings/request.json").read_text())


def provider(call):
    return {"committed": True} if call["kind"] == "commit" else {"found": False}


def report(name, samples):
    data = sorted(samples[100:])
    print(f"{name},{data[499]},{data[949]},{data[989]}")


def measure(label, run):
    samples = []
    for _ in range(1100):
        start = perf_counter_ns()
        value = run()
        samples.append(perf_counter_ns() - start)
        assert value["outcome"] == "APPROVE"
    report(label, samples)


async def main():
    print("method,p50_ns,p95_ns,p99_ns")
    with Policy("tests/policies/case-review", provider) as policy:
        measure("python_sync", lambda: policy.execute(facts, 0))
        samples = []
        for _ in range(1100):
            start = perf_counter_ns()
            decision = await policy.execute_async(facts, 0)
            samples.append(perf_counter_ns() - start)
            assert decision["outcome"] == "APPROVE"
        report("python_async", samples)

        async def delayed(call):
            await asyncio.sleep(0.001)
            return provider(call)

        policy.provider = delayed
        # Simulate independent requests without changing the order of each
        # request's reads or touching a real State store.
        for concurrency in (1, 8):
            chunks = 80 // concurrency
            start = perf_counter_ns()
            for _ in range(chunks):
                results = await asyncio.gather(*(policy.execute_async(facts, 0)
                                                 for _ in range(concurrency)))
                assert all(r["outcome"] == "APPROVE" for r in results)
            print(f"# delayed mock, concurrency={concurrency}, total_80_ns={perf_counter_ns()-start}")

    # Pre-encode the native request and provider replies to isolate wire overhead.
    lib = ctypes.CDLL(os.environ["CODEL_LIBRARY"])
    callback = ctypes.CFUNCTYPE(None, ctypes.c_size_t, ctypes.c_char_p, ctypes.c_void_p)
    lib.codel_invoke.argtypes = [ctypes.c_char_p, callback, ctypes.c_size_t]
    lib.codel_invoke.restype = ctypes.c_void_p
    lib.codel_reply.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    lib.codel_free.argtypes = [ctypes.c_void_p]
    lib.codel_free.restype = lib.codel_reply.restype = None

    @callback
    def reply(_, call, sink):
        commit = b'"kind":"commit"' in call
        lib.codel_reply(sink, b'{"ok":{"committed":true}}' if commit else b'{"ok":{"found":false}}')

    def invoke(data):
        ptr = lib.codel_invoke(data, reply, 0)
        try:
            return json.loads(ctypes.string_at(ptr))["ok"]
        finally:
            lib.codel_free(ptr)

    handle = invoke(b'{"op":"compile","root":"tests/policies/case-review"}')["handle"]
    try:
        wire = json.dumps(dict(op="execute", handle=handle, facts=facts, as_of=0)).encode()
        measure("ctypes_preencoded", lambda: invoke(wire))
    finally:
        invoke(json.dumps(dict(op="close", handle=handle)).encode())


asyncio.run(main())
