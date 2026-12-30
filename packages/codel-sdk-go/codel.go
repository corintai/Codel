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
	"context"
	"encoding/json"
	"errors"
	"runtime/cgo"
	"sync"
	"time"
	"unsafe"
)

type Provider func(json.RawMessage) (any, error)

var ErrAsOfUnavailable = errors.New("historical snapshot unavailable")
var ErrFeatureFreshness = errors.New("feature freshness cannot be verified")
var ErrTransport = errors.New("transport failure")
var ErrStateConflict = errors.New("state conflict")
var ErrStateRoute = errors.New("state writes span multiple providers")
var ErrBinding = errors.New("provider not registered")
var ErrExecutionLimit = errors.New("provider budget exhausted")
var ErrListUnavailable = errors.New("list unavailable")
var ErrProviderBusy = errors.New("provider busy")

type Diagnostic struct{ Code, Message, Source, Field, Operation string }

func (e *Diagnostic) Error() string { return e.Code + ": " + e.Message }

type Policy struct {
	*runner
	Revision string
}

// Engine owns a reloadable policy repository.
type Engine struct{ *runner }

type runner struct {
	handle   uint32
	provider Provider
	managed  bool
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
	reply := providerReply(cgo.Handle(h).Value().(Provider), json.RawMessage(C.GoString(call)))
	if out, err := json.Marshal(reply); err == nil {
		data = out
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

// Spec returns the native SDK's bundled documents by path relative to spec/.
func Spec() (map[string]string, error) {
	data, err := invoke(map[string]any{"op": "spec"}, nil)
	if err != nil {
		return nil, err
	}
	var files map[string]string
	err = json.Unmarshal(data, &files)
	return files, err
}

// CheckSQLSchema checks a named SQL provider, or all configured SQL providers when provider is empty.
func CheckSQLSchema(resources, provider string) (json.RawMessage, error) {
	args := map[string]any{"op": "check_sql_schema", "resources": resources}
	if provider != "" {
		args["provider_id"] = provider
	}
	return invoke(args, nil)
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
	return compile(map[string]any{"op": "compile", "root": root, "entry": entry, "input": input}, provider)
}

// CompileWithResources loads a trusted runtime configuration outside the policy root.
func CompileWithResources(root, resources string) (*Policy, error) {
	return CompileFilesWithResources(root, "registry.yaml", "input-schema.yaml", resources)
}

// CompileWithDocument uses an in-memory provider configuration.
func CompileWithDocument(root string, resources map[string]any) (*Policy, error) {
	if resources == nil {
		return nil, errors.New("expected a resource configuration object")
	}
	return compile(map[string]any{"op": "compile", "root": root, "resources": resources}, nil)
}

// Capabilities describes the native library loaded by this binding.
func Capabilities() (json.RawMessage, error) {
	return invoke(map[string]any{"op": "capabilities"}, nil)
}

// Inspect resolves a qualified ID or lists resources for an empty ID.
func (p *runner) Inspect(resource string) (json.RawMessage, error) {
	req := map[string]any{"op": "inspect", "handle": p.handle}
	if resource != "" {
		req["resource"] = resource
	}
	return invoke(req, nil)
}

// Catalog returns the active managed runtime's logical resource snapshot.
func (p *runner) Catalog() (json.RawMessage, error) {
	return invoke(map[string]any{"op": "catalog", "handle": p.handle}, nil)
}

func CompileFilesWithResources(root, entry, input, resources string) (*Policy, error) {
	return compile(map[string]any{"op": "compile", "root": root, "entry": entry, "input": input, "resources": resources}, nil)
}

func compile(request map[string]any, provider Provider) (*Policy, error) {
	data, err := invoke(request, nil)
	if err != nil {
		return nil, err
	}
	var loaded struct {
		Handle   uint32
		Revision string
		Managed  bool
	}
	if err = json.Unmarshal(data, &loaded); err != nil {
		return nil, err
	}
	return &Policy{&runner{loaded.Handle, provider, loaded.Managed}, loaded.Revision}, nil
}

type ReloadConfig struct {
	Mode           string `json:"mode"`
	DebounceMs     uint64 `json:"debounce_ms,omitempty"`
	PollIntervalMs uint64 `json:"poll_interval_ms,omitempty"`
}

type ReloadStatus struct {
	Mode              string  `json:"mode"`
	Status            string  `json:"status"`
	Revision          string  `json:"revision"`
	Attempts          uint64  `json:"attempts"`
	LastReloadAt      *string `json:"last_reload_at"`
	LastReloadSuccess *bool   `json:"last_reload_success"`
	LastError         *string `json:"last_error"`
}

func (e *Engine) ReloadStatus() (ReloadStatus, error) {
	var status ReloadStatus
	data, err := invoke(map[string]any{"op": "reload_status", "handle": e.handle}, nil)
	if err != nil {
		return status, err
	}
	err = json.Unmarshal(data, &status)
	return status, err
}

func Open(root string, provider Provider, config ...ReloadConfig) (*Engine, error) {
	return OpenFiles(root, "registry.yaml", "input-schema.yaml", provider, config...)
}
func OpenFiles(root, entry, input string, provider Provider, config ...ReloadConfig) (*Engine, error) {
	return openEngine(map[string]any{"op": "open", "root": root, "entry": entry, "input": input}, provider, config...)
}
func OpenWithResources(root, resources string, config ...ReloadConfig) (*Engine, error) {
	return OpenFilesWithResources(root, "registry.yaml", "input-schema.yaml", resources, config...)
}

// OpenWithDocument retains the supplied configuration across policy reloads.
func OpenWithDocument(root string, resources map[string]any, config ...ReloadConfig) (*Engine, error) {
	if resources == nil {
		return nil, errors.New("expected a resource configuration object")
	}
	return openEngine(map[string]any{"op": "open", "root": root, "resources": resources}, nil, config...)
}

func OpenFilesWithResources(root, entry, input, resources string, config ...ReloadConfig) (*Engine, error) {
	return openEngine(map[string]any{"op": "open", "root": root, "entry": entry, "input": input, "resources": resources}, nil, config...)
}
func openEngine(command map[string]any, provider Provider, config ...ReloadConfig) (*Engine, error) {
	if len(config) > 1 {
		return nil, errors.New("expected one reload configuration")
	}
	if len(config) == 1 {
		command["reload"] = config[0]
	}
	command["host_provider"] = provider != nil
	p, err := compile(command, provider)
	if err != nil {
		return nil, err
	}
	return &Engine{p.runner}, nil
}
func (e *Engine) revision(op string) (string, error) {
	data, err := invoke(map[string]any{"op": op, "handle": e.handle}, nil)
	if err != nil {
		return "", err
	}
	var revision string
	err = json.Unmarshal(data, &revision)
	return revision, err
}
func (e *Engine) Revision() (string, error) { return e.revision("revision") }
func (e *Engine) Reload() (string, error)   { return e.revision("reload") }

// Snapshot returns an independent policy. The caller must close it.
func (e *Engine) Snapshot() (*Policy, error) {
	return compile(map[string]any{"op": "snapshot", "handle": e.handle}, e.provider)
}
func (p *runner) Execute(facts any, asOf int64) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "execute", "handle": p.handle, "facts": facts, "as_of": asOf}, p.provider)
}

func (p *runner) Dispatch(facts any, asOf int64, requestID, journal string) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "dispatch", "handle": p.handle, "facts": facts, "as_of": asOf, "request_id": requestID, "journal": journal}, p.provider)
}

func (p *runner) RecoverActions(requestID, journal string) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "recover_actions", "handle": p.handle, "request_id": requestID, "journal": journal}, p.provider)
}

func (p *runner) ActionStatus(journal, requestID string) (json.RawMessage, error) {
	req := map[string]any{"op": "action_status", "handle": p.handle, "journal": journal}
	if requestID != "" {
		req["request_id"] = requestID
	}
	return invoke(req, nil)
}

func (p *runner) AbandonAction(journal, requestID string) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "abandon_action", "handle": p.handle, "request_id": requestID, "journal": journal}, nil)
}

type Result struct {
	Decision json.RawMessage
	Err      error
}

func (p *runner) ExecuteAsync(facts any, asOf int64) <-chan Result {
	out := make(chan Result, 1)
	data, err := json.Marshal(facts)
	if err != nil {
		out <- Result{Err: err}
		close(out)
		return out
	}
	go func() {
		defer close(out)
		reply, err := p.ExecuteContext(context.Background(), json.RawMessage(data), asOf)
		out <- Result{reply, err}
	}()
	return out
}

// ExecuteContext releases the native call stack before invoking a Provider.
// The caller should also pass ctx to its own I/O operations.
func (p *runner) ExecuteContext(ctx context.Context, facts any, asOf int64) (decision json.RawMessage, failure error) {
	if p.managed && ctx.Done() != nil {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		input, err := json.Marshal(facts)
		if err != nil {
			return nil, err
		}
		run, err := invoke(map[string]any{"op": "reserve_run", "handle": p.handle}, nil)
		if err != nil {
			return nil, err
		}
		defer func() { _, _ = invoke(map[string]any{"op": "interrupt_run", "handle": p.handle, "run": run}, nil) }()
		req := map[string]any{"op": "start", "handle": p.handle, "facts": json.RawMessage(input), "as_of": asOf, "run": run}
		if deadline, ok := ctx.Deadline(); ok {
			remaining := time.Until(deadline)
			if remaining <= 0 {
				return nil, context.DeadlineExceeded
			}
			req["timeout_ms"] = remaining.Milliseconds() + 1
		}
		done := make(chan Result, 1)
		go func() {
			data, e := invoke(req, nil)
			var reply struct{ Result json.RawMessage }
			if e == nil {
				e = json.Unmarshal(data, &reply)
			}
			done <- Result{reply.Result, e}
		}()
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case r := <-done:
			if err := ctx.Err(); err != nil {
				return nil, err
			}
			return r.Decision, r.Err
		}
	}
	var token uint64
	defer func() {
		if recover() != nil {
			decision, failure = nil, &Diagnostic{Code: "E_PROVIDER", Message: "provider panic"}
		}
		if token != 0 {
			_, _ = invoke(map[string]any{"op": "cancel", "handle": p.handle, "pending": token}, nil)
		}
	}()
	req := map[string]any{"op": "start", "handle": p.handle, "facts": facts, "as_of": asOf}
	for {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		data, err := invoke(req, nil)
		if err != nil {
			return nil, err
		}
		var step struct {
			Pending  uint64
			Call     json.RawMessage
			Siblings []json.RawMessage
			Result   json.RawMessage
		}
		if err := json.Unmarshal(data, &step); err != nil {
			return nil, err
		}
		token = step.Pending
		if token == 0 {
			return step.Result, nil
		}
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		if len(step.Siblings) > 0 {
			calls := append([]json.RawMessage{step.Call}, step.Siblings...)
			replies := make([]map[string]any, len(calls))
			var group sync.WaitGroup
			group.Add(len(calls))
			for i, call := range calls {
				go func(index int, request json.RawMessage) {
					defer group.Done()
					replies[index] = p.reply(request)
				}(i, call)
			}
			group.Wait()
			req = map[string]any{"op": "resume", "handle": p.handle, "pending": token, "responses": replies}
			continue
		}
		response := p.reply(step.Call)
		req = map[string]any{"op": "resume", "handle": p.handle, "pending": token, "response": response}
	}
}

func (p *runner) reply(call json.RawMessage) (response map[string]any) {
	defer func() {
		if recover() != nil {
			response = map[string]any{"error": "E_PROVIDER"}
		}
	}()
	return providerReply(p.provider, call)
}

func providerReply(provider Provider, call json.RawMessage) map[string]any {
	if provider == nil {
		return map[string]any{"error": "E_BINDING"}
	}
	value, err := provider(call)
	if err == nil {
		return map[string]any{"ok": value}
	}
	var diag *Diagnostic
	if errors.As(err, &diag) && diag != nil {
		switch diag.Code {
		case "E_FEATURE_FRESHNESS", "E_AS_OF_UNAVAILABLE", "E_BINDING",
			"E_EXECUTION_LIMIT", "E_LIST_UNAVAILABLE", "E_TIMEOUT",
			"E_TRANSPORT", "E_STATE_CONFLICT", "E_STATE_ROUTE", "E_PROVIDER_BUSY":
			return map[string]any{"error": diag.Code}
		}
	}
	code := "E_PROVIDER"
	switch {
	case errors.Is(err, ErrFeatureFreshness):
		code = "E_FEATURE_FRESHNESS"
	case errors.Is(err, ErrAsOfUnavailable):
		code = "E_AS_OF_UNAVAILABLE"
	case errors.Is(err, ErrStateConflict):
		code = "E_STATE_CONFLICT"
	case errors.Is(err, ErrStateRoute):
		code = "E_STATE_ROUTE"
	case errors.Is(err, ErrBinding):
		code = "E_BINDING"
	case errors.Is(err, ErrExecutionLimit):
		code = "E_EXECUTION_LIMIT"
	case errors.Is(err, ErrListUnavailable):
		code = "E_LIST_UNAVAILABLE"
	case errors.Is(err, ErrProviderBusy):
		code = "E_PROVIDER_BUSY"
	case errors.Is(err, context.DeadlineExceeded):
		code = "E_TIMEOUT"
	case errors.Is(err, ErrTransport):
		code = "E_TRANSPORT"
	}
	return map[string]any{"error": code}
}

func (p *runner) ExecuteBatch(requests []any, asOf int64) ([]json.RawMessage, error) {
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
func (p *runner) Record(facts any, asOf int64) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "record", "handle": p.handle, "facts": facts, "as_of": asOf}, p.provider)
}

// ExecuteResponse returns the execution ID, public decision and optional trusted diagnostics.
func (p *runner) ExecuteResponse(facts any, asOf int64, trace bool) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "execute_response", "handle": p.handle, "facts": facts, "as_of": asOf, "trace": trace}, p.provider)
}

func (p *runner) RecordDetailed(facts any, asOf int64) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "record_detailed", "handle": p.handle, "facts": facts, "as_of": asOf}, p.provider)
}
func (p *runner) CheckCatalog(catalog json.RawMessage) (string, error) {
	data, err := invoke(map[string]any{"op": "check_catalog", "handle": p.handle, "catalog": catalog}, nil)
	if err != nil {
		return "", err
	}
	var revision string
	err = json.Unmarshal(data, &revision)
	return revision, err
}
func (p *runner) Simulate(tape json.RawMessage) (json.RawMessage, error) {
	return p.SimulateWithCatalog(tape, nil)
}
func (p *runner) SimulateWithCatalog(tape, catalog json.RawMessage) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "simulate", "handle": p.handle, "record": tape, "catalog": catalog}, nil)
}
func (p *runner) Replay(tape json.RawMessage) (json.RawMessage, error) {
	return p.ReplayWithCatalog(tape, nil)
}
func (p *runner) ReplayWithCatalog(tape, catalog json.RawMessage) (json.RawMessage, error) {
	return invoke(map[string]any{"op": "replay", "handle": p.handle, "record": tape, "catalog": catalog}, nil)
}
func (p *runner) Close() error {
	_, err := invoke(map[string]any{"op": "close", "handle": p.handle}, nil)
	return err
}
