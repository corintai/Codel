package main

import (
	"context"
	"encoding/json"
	"fmt"
	"github.com/corintai/Codel/packages/codel-sdk-go"
	"os"
	"reflect"
	"time"
)

func check(e error) {
	if e != nil {
		panic(e)
	}
}
func main() {
	ready := make(chan struct{})
	group, err := codel.Compile("tests/policies/parallel-table", func(call json.RawMessage) (any, error) {
		var c struct{ Args struct{ Operation string } }
		check(json.Unmarshal(call, &c))
		if c.Args.Operation == "credit" {
			select {
			case <-ready:
			case <-time.After(3 * time.Second):
				return nil, fmt.Errorf("requests did not overlap")
			}
			return map[string]any{"status": 200, "body": map[string]int{"score": 750}}, nil
		}
		close(ready)
		return map[string]any{"status": 200, "body": map[string]int{"monthly": 20000}}, nil
	})
	check(err)
	defer group.Close()
	parallelDecision, err := group.ExecuteContext(context.Background(), map[string]int{"amount": 10}, 0)
	check(err)
	var got struct{ Set struct{ Limit int } }
	check(json.Unmarshal(parallelDecision, &got))
	if got.Set.Limit != 500000 {
		panic("wrong table row")
	}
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
	var tape struct{ Trace []any }
	check(json.Unmarshal(record, &tape))
	var decision struct {
		Outcome string
		Actions []string
	}
	check(json.Unmarshal(result, &decision))
	if len(tape.Trace) == 0 || string(result) != string(replayed) || decision.Outcome != "APPROVE" || !reflect.DeepEqual(decision.Actions, []string{"QUEUE_REVIEW"}) || !reflect.DeepEqual(calls, []string{"state", "state", "commit", "state", "state", "commit"}) {
		panic("contract mismatch")
	}
	batch, e := p.ExecuteBatch([]any{json.RawMessage(data), json.RawMessage(data)}, 0)
	check(e)
	async := <-p.ExecuteAsync(json.RawMessage(data), 0)
	check(async.Err)
	if len(batch) != 2 || string(batch[1]) != string(result) || string(async.Decision) != string(result) {
		panic("batch or async mismatch")
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	n := len(calls)
	if _, err := p.ExecuteContext(ctx, json.RawMessage(data), 0); err != context.Canceled || n != len(calls) {
		panic("cancelled call reached provider")
	}
	fmt.Println(p.Revision)
	if folder := os.Getenv("CODEL_TAPES"); folder != "" {
		q, e := codel.Compile("tests/bindings/numeric", nil)
		check(e)
		defer q.Close()
		if os.Getenv("CODEL_VERIFY_TAPES") != "" {
			for _, name := range []string{"go", "node", "java", "python"} {
				raw, e := os.ReadFile(folder + "/" + name + ".json")
				check(e)
				_, e = q.Replay(raw)
				check(e)
			}
		} else {
			raw, e := q.Record(map[string]any{"amount": 650, "label": "审批"}, 0)
			check(e)
			check(os.WriteFile(folder+"/go.json", raw, 0600))
		}
	}
}
