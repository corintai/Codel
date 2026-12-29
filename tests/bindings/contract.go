package main

import (
	"context"
	"encoding/json"
	"fmt"
	"github.com/corintai/Codel/packages/codel-sdk-go"
	"os"
	"reflect"
	"strings"
	"sync/atomic"
	"time"
)

func check(e error) {
	if e != nil {
		panic(e)
	}
}
func checkReload(root string) {
	source := root + "/registry.cdl"
	original, err := os.ReadFile(source)
	check(err)
	engine, err := codel.Open(root, nil)
	check(err)
	pinned, err := engine.Snapshot()
	check(err)
	defer pinned.Close()
	revision, err := engine.Reload()
	check(err)
	if revision != pinned.Revision {
		panic("unchanged revision")
	}
	check(os.WriteFile(source, []byte("invalid: ["), 0600))
	if _, err := engine.Reload(); err == nil {
		panic("invalid reload succeeded")
	}
	revision, err = engine.Revision()
	check(err)
	before, err := engine.Execute(map[string]int{}, 0)
	check(err)
	if revision != pinned.Revision || !strings.Contains(string(before), "PASS") {
		panic("lost snapshot")
	}
	check(os.WriteFile(source, []byte(strings.ReplaceAll(string(original), "PASS", "DECLINE")), 0600))
	loaded, err := engine.Reload()
	check(err)
	revision, err = engine.Revision()
	check(err)
	after, err := engine.Execute(map[string]int{}, 0)
	check(err)
	if loaded != revision || revision == pinned.Revision || !strings.Contains(string(after), "DECLINE") {
		panic("reload")
	}
	check(engine.Close())
	old, err := pinned.Execute(map[string]int{}, 0)
	check(err)
	if !reflect.DeepEqual(old, before) {
		panic("pin")
	}
	check(os.WriteFile(source, original, 0600))
	for _, mode := range []string{"watch", "poll"} {
		live, err := codel.Open(root, nil, codel.ReloadConfig{Mode: mode, DebounceMs: 30, PollIntervalMs: 50})
		check(err)
		check(os.WriteFile(source, []byte(strings.ReplaceAll(string(original), "PASS", "DECLINE")), 0600))
		deadline := time.Now().Add(6 * time.Second)
		for {
			status, err := live.ReloadStatus()
			check(err)
			if status.Mode != mode || time.Now().After(deadline) {
				panic("automatic reload timed out")
			}
			if status.LastReloadSuccess != nil && *status.LastReloadSuccess {
				break
			}
			time.Sleep(20 * time.Millisecond)
		}
		updated, err := live.Execute(map[string]int{}, 0)
		check(err)
		if !strings.Contains(string(updated), "DECLINE") {
			panic("automatic reload")
		}
		check(live.Close())
		check(os.WriteFile(source, original, 0600))
	}
}

func incomparable(err error, reason string) bool {
	d, ok := err.(*codel.Diagnostic)
	return ok && d.Code == "E_INCOMPARABLE" && strings.Contains(d.Message, reason)
}

func main() {
	{
		windows, err := codel.Compile("examples/policies/fraud", nil)
		check(err)
		minute, err := windows.Inspect("feature.declines_10m")
		check(err)
		month, err := windows.Inspect("feature.payment_amount_previous_month")
		check(err)
		check(windows.Close())
		if !strings.Contains(string(minute), "\"window_seconds\":600") ||
			!strings.Contains(string(month), "\"calendar\":\"1mo\"") ||
			!strings.Contains(string(month), "\"include_current\":false") {
			panic("aggregate windows")
		}
	}
	{
		root := "packages/codel-sdk-python/examples/runtime-home/policy"
		data, err := os.ReadFile("tests/bindings/devices.json")
		check(err)
		var document map[string]any
		check(json.Unmarshal(data, &document))
		fixed, err := codel.CompileWithDocument(root, document)
		check(err)
		live, err := codel.OpenWithDocument(root, document)
		check(err)
		info, err := codel.Capabilities()
		check(err)
		node, err := fixed.Inspect("pipeline.screen")
		check(err)
		if !strings.Contains(string(info), `"catalog_version":12`) || !strings.Contains(string(node), "registry.0") {
			panic("missing agent contract")
		}
		catalog, err := live.Catalog()
		check(err)
		decision, err := fixed.Execute(map[string]string{"device": "device-7"}, 0)
		check(err)
		revision, err := fixed.CheckCatalog(catalog)
		check(err)
		tape, err := fixed.Record(map[string]string{"device": "device-7"}, 0)
		check(err)
		var pinned map[string]json.RawMessage
		check(json.Unmarshal(tape, &pinned))
		pinned["catalog_revision"], err = json.Marshal(revision)
		check(err)
		tape, err = json.Marshal(pinned)
		check(err)
		if _, err := fixed.Replay(tape); err == nil {
			panic("missing Catalog")
		}
		replayed, err := fixed.ReplayWithCatalog(tape, catalog)
		check(err)
		if string(replayed) != string(decision) {
			panic("catalog replay")
		}
		raw, err := fixed.RecordDetailed(map[string]string{"device": "device-7"}, 0)
		check(err)
		var detailed struct {
			Record struct {
				Observations []map[string]json.RawMessage
			}
			Details struct {
				Pipeline struct{ ID string }
			}
		}
		check(json.Unmarshal(raw, &detailed))
		observations := detailed.Record.Observations
		if detailed.Details.Pipeline.ID != "screen" || len(observations) != 1 || string(observations[0]["response"]) != `{"Ok":true}` {
			panic("managed detailed record")
		}
		simulated, err := fixed.SimulateWithCatalog(tape, catalog)
		check(err)
		if string(simulated) != string(decision) {
			panic("catalog simulation")
		}
		if _, err = fixed.Simulate(tape); !incomparable(err, "original Catalog") {
			panic("simulation requires the original Catalog")
		}
		conflict := map[string]json.RawMessage{"call": observations[0]["call"], "response": json.RawMessage(`{"Ok":false}`)}
		pinned["observations"], err = json.Marshal(append(observations, conflict))
		check(err)
		tape, err = json.Marshal(pinned)
		check(err)
		if _, err = fixed.SimulateWithCatalog(tape, catalog); !incomparable(err, "ambiguous_observation") {
			panic(fmt.Sprintf("expected ambiguous evidence, got %v", err))
		}
		var snapshot struct {
			Revision string
			Version  int `json:"schema_version"`
			Lists    map[string]struct {
				MatchType string `json:"match_type"`
			} `json:"lists"`
		}
		check(json.Unmarshal(catalog, &snapshot))
		if snapshot.Revision == "" || snapshot.Revision != revision || snapshot.Version != 12 || snapshot.Lists["flagged_devices"].MatchType != "EXACT" ||
			!strings.Contains(string(decision), "REVIEW") {
			panic("in-memory resources")
		}
		check(fixed.Close())
		check(live.Close())
	}
	spec, err := codel.Spec()
	check(err)
	for _, path := range []string{"versions.json", "0.1/overall.md", "0.1/schema/language.json"} {
		want, err := os.ReadFile("spec/" + path)
		check(err)
		if spec[path] != string(want) {
			panic("incorrect bundled spec: " + path)
		}
	}
	if root := os.Getenv("CODEL_RELOAD"); root != "" {
		checkReload(root)
	}
	if path := os.Getenv("CODEL_SLOW_RESOURCES"); path != "" {
		slow, e := codel.CompileWithResources("tests/policies/parallel-table", path)
		check(e)
		ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
		_, e = slow.ExecuteContext(ctx, map[string]int{"amount": 10}, 120)
		cancel()
		check(slow.Close())
		if e != context.DeadlineExceeded {
			panic(fmt.Sprintf("cancel failed: %v", e))
		}
	}
	var expected struct {
		Numeric, Parallel         json.RawMessage
		BatchError, UnknownCommit string
	}
	fixture, err := os.ReadFile("tests/bindings/expected.json")
	check(err)
	check(json.Unmarshal(fixture, &expected))
	assertDecision := func(actual, want json.RawMessage) {
		var a, b any
		check(json.Unmarshal(actual, &a))
		check(json.Unmarshal(want, &b))
		if !reflect.DeepEqual(a, b) {
			panic(fmt.Sprintf("got %s, expected %s", actual, want))
		}
	}
	if path := os.Getenv("CODEL_TEST_RESOURCES"); path != "" {
		report, err := codel.CheckSQLSchema(path, "")
		check(err)
		var schema struct{ Checked []string }
		check(json.Unmarshal(report, &schema))
		if len(schema.Checked) != 1 {
			panic("expected one SQL provider")
		}
		selected, err := codel.CheckSQLSchema(path, schema.Checked[0])
		check(err)
		if string(report) != string(selected) {
			panic("SQL schema selection")
		}
		bound, err := codel.OpenWithResources("tests/bindings/runtime", path)
		check(err)
		defer bound.Close()
		loaded, err := bound.Reload()
		check(err)
		current, err := bound.Revision()
		check(err)
		if loaded != current {
			panic("bound reload")
		}
		input := map[string]string{"user_id": "alice"}
		decision, err := bound.Execute(input, 120)
		check(err)
		assertDecision(decision, json.RawMessage(`{"outcome":"DECLINE","set":{"count":12}}`))
		tape, err := bound.Record(input, 120)
		check(err)
		detailed, err := bound.RecordDetailed(input, 120)
		check(err)
		var saved struct{ Record json.RawMessage }
		check(json.Unmarshal(detailed, &saved))
		var ordinary, recorded map[string]json.RawMessage
		check(json.Unmarshal(tape, &ordinary))
		check(json.Unmarshal(saved.Record, &recorded))
		for _, field := range []string{"evidence", "feature_freshness"} {
			assertDecision(recorded[field], ordinary[field])
		}
		var evidence []struct{ ID string }
		var freshness map[string]struct{ Watermark int }
		check(json.Unmarshal(recorded["evidence"], &evidence))
		check(json.Unmarshal(recorded["feature_freshness"], &freshness))
		if len(evidence) != 1 || evidence[0].ID != "transaction_count_5m" || freshness["transaction_count_5m"].Watermark != 115 {
			panic("managed lookup evidence")
		}
		replayed, err := bound.Replay(saved.Record)
		check(err)
		assertDecision(replayed, decision)
		if folder := os.Getenv("CODEL_TAPES"); folder != "" {
			journal := folder + "/actions.sqlite"
			report, err := bound.Dispatch(input, 120, "rq_shared", journal)
			check(err)
			var data map[string]json.RawMessage
			check(json.Unmarshal(report, &data))
			assertDecision(data["request_id"], json.RawMessage(`"rq_shared"`))
			assertDecision(data["decision"], decision)
			recovered, err := bound.RecoverActions("rq_shared", journal)
			check(err)
			assertDecision(recovered, report)
			status, err := bound.ActionStatus(journal, "rq_shared")
			check(err)
			assertDecision(status, report)
		}
		async := <-bound.ExecuteAsync(input, 120)
		check(async.Err)
		assertDecision(decision, async.Decision)
	}
	history, err := codel.Compile("tests/bindings/history", func(json.RawMessage) (any, error) {
		return nil, codel.ErrAsOfUnavailable
	})
	check(err)
	defer history.Close()
	_, syncErr := history.Execute(map[string]int{}, 0)
	_, asyncErr := history.ExecuteContext(context.Background(), map[string]int{}, 0)
	for _, e := range []error{syncErr, asyncErr} {
		if d, ok := e.(*codel.Diagnostic); !ok || d.Code != "E_AS_OF_UNAVAILABLE" {
			panic("historical failure produced a decision")
		}
	}
	ready := make(chan struct{})
	var entered atomic.Int32
	group, err := codel.Compile("tests/policies/parallel-table", func(call json.RawMessage) (any, error) {
		var c struct{ Args struct{ Operation string } }
		check(json.Unmarshal(call, &c))
		if entered.Add(1) == 2 {
			close(ready)
		}
		select {
		case <-ready:
		case <-time.After(3 * time.Second):
			return nil, fmt.Errorf("requests did not overlap")
		}
		if c.Args.Operation == "credit" {
			return map[string]any{"status": 200, "body": map[string]int{"score": 750}}, nil
		}
		return map[string]any{"status": 200, "body": map[string]int{"monthly": 20000}}, nil
	})
	check(err)
	defer group.Close()
	parallelDecision, err := group.ExecuteContext(context.Background(), map[string]int{"amount": 10}, 0)
	check(err)
	assertDecision(parallelDecision, expected.Parallel)
	var calls []string
	p, e := codel.Compile("tests/policies/case-review", func(call json.RawMessage) (any, error) {
		var c struct{ Kind string }
		check(json.Unmarshal(call, &c))
		calls = append(calls, c.Kind)
		if c.Kind == "commit" {
			return map[string]bool{"committed": true}, nil
		}
		return map[string]bool{"found": false}, nil
	})
	check(e)
	defer p.Close()
	if _, err := p.Execute(map[string]bool{}, 0); err == nil || err.(*codel.Diagnostic).Code != "E_INPUT_SCHEMA" {
		panic("invalid diagnostic")
	}
	data, e := os.ReadFile("tests/bindings/request.json")
	check(e)
	result, e := p.Execute(json.RawMessage(data), 0)
	check(e)
	record, e := p.Record(json.RawMessage(data), 0)
	check(e)
	replayed, e := p.Replay(record)
	check(e)
	simulated, e := p.Simulate(record)
	check(e)
	if string(simulated) != string(result) {
		panic("incorrect simulation")
	}
	var tape struct{ Trace []any }
	check(json.Unmarshal(record, &tape))
	var decision struct {
		Outcome string
		Actions []map[string]string
	}
	check(json.Unmarshal(result, &decision))
	if len(tape.Trace) == 0 || string(result) != string(replayed) || decision.Outcome != "APPROVE" || !reflect.DeepEqual(decision.Actions, []map[string]string{{"action": "QUEUE_REVIEW"}}) || !reflect.DeepEqual(calls, []string{"state", "state", "commit", "state", "state", "commit"}) {
		panic("contract mismatch")
	}
	batch, e := p.ExecuteBatch([]any{json.RawMessage(data), json.RawMessage(data)}, 0)
	check(e)
	async := <-p.ExecuteAsync(json.RawMessage(data), 0)
	check(async.Err)
	if len(batch) != 2 || string(batch[1]) != string(result) || string(async.Decision) != string(result) {
		panic("batch or async mismatch")
	}
	_, err = p.ExecuteBatch([]any{json.RawMessage(data), map[string]any{}, json.RawMessage(data)}, 0)
	if d, ok := err.(*codel.Diagnostic); !ok || d.Code != expected.BatchError || !strings.HasPrefix(d.Message, "batch[1] ") {
		panic("invalid batch diagnostic")
	}
	attempts := 0
	lost, err := codel.Compile("tests/policies/case-review", func(call json.RawMessage) (any, error) {
		var c struct{ Kind string }
		check(json.Unmarshal(call, &c))
		if c.Kind == "commit" {
			attempts++
			return nil, context.DeadlineExceeded
		}
		return map[string]bool{"found": false}, nil
	})
	check(err)
	defer lost.Close()
	failed, err := lost.Record(json.RawMessage(data), 0)
	check(err)
	_, err = lost.Replay(failed)
	if d, ok := err.(*codel.Diagnostic); !ok || d.Code != expected.UnknownCommit || !strings.Contains(d.Message, "commit outcome unknown") || attempts != 1 {
		panic("wrong commit diagnostic or repeated commit")
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	n := len(calls)
	if _, err := p.ExecuteContext(ctx, json.RawMessage(data), 0); err != context.Canceled || n != len(calls) {
		panic("cancelled call reached provider")
	}
	fmt.Println(p.Revision)
	if folder := os.Getenv("CODEL_TAPES"); folder != "" {
		calendar, e := codel.Compile("tests/bindings/calendar", nil)
		check(e)
		raw, e := os.ReadFile(folder + "/calendar.json")
		check(e)
		var tape struct{ Result struct{ Ok json.RawMessage } }
		check(json.Unmarshal(raw, &tape))
		replayed, e := calendar.Replay(raw)
		check(e)
		assertDecision(replayed, tape.Result.Ok)
		simulatedCalendar, e := calendar.Simulate(raw)
		check(e)
		assertDecision(simulatedCalendar, tape.Result.Ok)
		check(calendar.Close())
		q, e := codel.Compile("tests/bindings/numeric", nil)
		check(e)
		defer q.Close()
		if os.Getenv("CODEL_VERIFY_TAPES") != "" {
			for _, name := range []string{"go", "node", "java", "python"} {
				raw, e := os.ReadFile(folder + "/" + name + ".json")
				check(e)
				decision, e := q.Replay(raw)
				check(e)
				assertDecision(decision, expected.Numeric)
				simulated, err := q.Simulate(raw)
				check(err)
				assertDecision(simulated, expected.Numeric)
			}
		} else {
			input := map[string]any{"amount": 650, "label": "审批"}
			detail, e := q.RecordDetailed(input, 0)
			check(e)
			var full struct {
				Record  json.RawMessage
				Details struct{ Pipeline json.RawMessage }
			}
			check(json.Unmarshal(detail, &full))
			if len(full.Details.Pipeline) == 0 {
				panic("missing pipeline")
			}
			replayed, e := q.Replay(full.Record)
			check(e)
			assertDecision(replayed, expected.Numeric)
			raw, e := q.Record(input, 0)
			check(e)
			check(os.WriteFile(folder+"/go.json", raw, 0600))
		}
	}
}
