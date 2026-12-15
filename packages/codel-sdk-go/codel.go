// Package codel embeds the Rust Codel engine via its synchronous C ABI.
package codel

/*
#cgo LDFLAGS: -lcodel_ffi
#include <stdlib.h>
#include <stdint.h>
extern void respond(uintptr_t, char *, void *);
extern void codel_reply(void *,const char *);
extern char *codel_invoke(const char *,void(*)(uintptr_t,const char*,void*),uintptr_t);
extern void codel_free(char *);
static void callback(uintptr_t h, const char *call, void *sink) {respond(h,(char*)call,sink);}
static char *request(const char *wire,uintptr_t h){return codel_invoke(wire,h?callback:NULL,h);}
*/
import "C"

import (
	"encoding/json"
	"errors"
	"runtime/cgo"
	"unsafe"
)

type Provider func(json.RawMessage) (any, error)

var ErrStateConflict = errors.New("state conflict")

type Diagnostic struct{ Code, Message, Source, Field, Operation string }

func (e *Diagnostic) Error() string { return e.Code + ": " + e.Message }

type Policy struct {
	handle   uint32
	Revision string
	provider Provider
}

//export respond
func respond(h C.uintptr_t, call *C.char, sink unsafe.Pointer) {
	data := []byte("{\"error\":\"E_PROVIDER\"}")
	defer func() {
		if recover() != nil {
			data = []byte("{\"error\":\"E_PROVIDER\"}")
		}
		wire := C.CString(string(data))
		defer C.free(unsafe.Pointer(wire))
		C.codel_reply(sink, wire)
	}()
	result, err := cgo.Handle(h).Value().(Provider)(json.RawMessage(C.GoString(call)))
	if errors.Is(err, ErrStateConflict) {
		data = []byte("{\"error\":\"E_STATE_CONFLICT\"}")
	} else if err == nil {
		if out, e := json.Marshal(map[string]any{"ok": result}); e == nil {
			data = out
		}
	}
}

func invoke(args map[string]any, provider Provider) (json.RawMessage, error) {
	body, err := json.Marshal(args)
	if err != nil {
		return nil, err
	}
	wire := C.CString(string(body))
	defer C.free(unsafe.Pointer(wire))
	var h cgo.Handle
	if provider != nil {
		h = cgo.NewHandle(provider)
		defer h.Delete()
	}
	ptr := C.request(wire, C.uintptr_t(h))
	defer C.codel_free(ptr)
	var result struct {
		OK    json.RawMessage
		Error *Diagnostic
	}
	if err = json.Unmarshal([]byte(C.GoString(ptr)), &result); err != nil {
		return nil, err
	}
	if result.Error != nil {
		return nil, result.Error
	}
	return result.OK, nil
}

func Validate(source string) (int, error) {
	data, err := invoke(map[string]any{"op": "validate", "source": source}, nil)
	if err != nil {
		return 0, err
	}
	var count int
	err = json.Unmarshal(data, &count)
	return count, err
}
func Compile(root string, provider Provider) (*Policy, error) {
	return CompileFiles(root, "registry.yaml", "input-schema.yaml", provider)
}
func CompileFiles(root, entry, input string, provider Provider) (*Policy, error) {
	data, err := invoke(map[string]any{"op": "compile", "root": root, "entry": entry, "input": input}, nil)
	if err != nil {
		return nil, err
	}
	var loaded struct {
		Handle   uint32
		Revision string
	}
	if err = json.Unmarshal(data, &loaded); err != nil {
		return nil, err
	}
	return &Policy{loaded.Handle, loaded.Revision, provider}, nil
}
func (p *Policy) Execute(facts any, asOf int64) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "execute", "handle": p.handle, "facts": facts, "as_of": asOf}, p.provider)
}

type Result struct {
	Decision json.RawMessage
	Err      error
}

func (p *Policy) ExecuteAsync(facts any, asOf int64) <-chan Result {
	out := make(chan Result, 1)
	data, err := json.Marshal(facts)
	if err != nil {
		out <- Result{Err: err}
		close(out)
		return out
	}
	go func() {
		defer close(out)
		reply, err := p.Execute(json.RawMessage(data), asOf)
		out <- Result{reply, err}
	}()
	return out
}
func (p *Policy) ExecuteBatch(requests []any, asOf int64) ([]json.RawMessage, error) {
	if requests == nil {
		requests = []any{}
	}
	data, err := invoke(map[string]any{"op": "execute_batch", "handle": p.handle, "facts": requests, "as_of": asOf}, p.provider)
	if err != nil {
		return nil, err
	}
	var result []json.RawMessage
	err = json.Unmarshal(data, &result)
	return result, err
}
func (p *Policy) Record(facts any, asOf int64) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "record", "handle": p.handle, "facts": facts, "as_of": asOf}, p.provider)
}
func (p *Policy) Replay(tape json.RawMessage) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "replay", "handle": p.handle, "record": tape}, nil)
}
func (p *Policy) Close() error {
	_, err := invoke(map[string]any{"op": "close", "handle": p.handle}, nil)
	return err
}
