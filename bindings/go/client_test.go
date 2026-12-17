package engine

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"reflect"
	"strings"
	"testing"
)

func TestSharedRunIdentityFixture(t *testing.T) {
	data, err := os.ReadFile("../../tests/fixtures/conformance-v1.json")
	if err != nil {
		t.Fatal(err)
	}
	var fixture struct {
		RunLifecycle struct {
			Identity json.RawMessage `json:"identity"`
		} `json:"run_lifecycle"`
	}
	if err := json.Unmarshal(data, &fixture); err != nil {
		t.Fatal(err)
	}
	var identity Identity
	if err := json.Unmarshal(fixture.RunLifecycle.Identity, &identity); err != nil {
		t.Fatal(err)
	}
	if identity.ContractVersion != ContractVersion || identity.RunID == "" || identity.ScopeID == nil {
		t.Fatalf("invalid identity: %+v", identity)
	}
	encoded, err := json.Marshal(identity)
	if err != nil {
		t.Fatal(err)
	}
	var actual, expected any
	if err := json.Unmarshal(encoded, &actual); err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(fixture.RunLifecycle.Identity, &expected); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(actual, expected) {
		t.Fatalf("identity differs from Rust fixture: %s", encoded)
	}
}

func TestComplete(t *testing.T) {
	for _, tc := range []struct {
		name, run, kind, data string
		wantError             bool
	}{
		{"success", "run", "terminal", `{"status":"completed"}`, false},
		{"failure", "run", "terminal", `{"status":"failed"}`, true},
		{"wrong run", "other", "terminal", `{"status":"completed"}`, true},
		{"approval", "run", "approval_requested", `{"approval_id":"a"}`, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.URL.Path == "/v1/runs" {
					w.WriteHeader(http.StatusAccepted)
					_, _ = io.WriteString(w, `{"run_id":"run","status":"running"}`)
					return
				}
				w.Header().Set("Content-Type", "text/event-stream")
				write := func(seq int, run, kind, data string) {
					_, _ = fmt.Fprintf(w, "data: {\"contract_version\":1,\"event_id\":\"e%d\",\"conversation_id\":\"c\",\"run_id\":%q,\"sequence\":%d,\"source\":\"engine\",\"kind\":{\"type\":%q,\"data\":%s}}\n\n", seq, run, seq, kind, data)
				}
				write(1, "run", "message_delta", `{"text":"hello"}`)
				write(2, tc.run, tc.kind, tc.data)
			}))
			defer server.Close()
			client, err := New(server.URL, "")
			if err != nil {
				t.Fatal(err)
			}
			defer client.Close()
			result, err := client.Complete(context.Background(), RunRequest{Identity: Identity{RunID: "run", IdempotencyKey: "key"}})
			if (err != nil) != tc.wantError {
				t.Fatalf("result %+v, error %v", result, err)
			}
			if !tc.wantError && (result.RunID != "run" || result.Text != "hello") {
				t.Fatalf("result %+v", result)
			}
		})
	}
}

func TestCompleteRejectsToolsAndTruncatedStreams(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/runs" {
			_, _ = io.WriteString(w, `{"run_id":"run"}`)
			return
		}
		_, _ = io.WriteString(w, ": stream closed\n\n")
	}))
	defer server.Close()
	client, _ := New(server.URL, "")
	defer client.Close()
	input := RunRequest{Identity: Identity{RunID: "run", IdempotencyKey: "key"}, Tools: []json.RawMessage{json.RawMessage(`{}`)}}
	if _, err := client.Complete(context.Background(), input); err == nil {
		t.Fatal("accepted tools")
	}
	input.Tools = nil
	if _, err := client.Complete(context.Background(), input); err == nil || !strings.Contains(err.Error(), "terminal") {
		t.Fatalf("expected incomplete stream, got %v", err)
	}
}

func TestRunAndEvents(t *testing.T) {
	fixture, err := os.ReadFile("../../tests/fixtures/conversation-events-v1.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases struct {
		Cases []struct {
			Valid bool            `json:"valid"`
			Event json.RawMessage `json:"event"`
		} `json:"cases"`
	}
	if err := json.Unmarshal(fixture, &cases); err != nil {
		t.Fatal(err)
	}
	var event json.RawMessage
	for _, c := range cases.Cases {
		if c.Valid {
			event = c.Event
			break
		}
	}
	if event == nil {
		t.Fatal("no valid fixture")
	}
	var compact bytes.Buffer
	if err := json.Compact(&compact, event); err != nil {
		t.Fatal(err)
	}
	event = compact.Bytes()
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer test" {
			t.Error("missing authorization")
		}
		switch r.URL.Path {
		case "/v1/runs":
			if r.Header.Get("Idempotency-Key") != "key" {
				t.Error("missing idempotency key")
			}
			w.WriteHeader(http.StatusAccepted)
			_, _ = io.WriteString(w, `{"run_id":"run","status":"running","query_url":"/v1/runs/run"}`)
		case "/v1/runs/run/events":
			w.Header().Set("Content-Type", "text/event-stream")
			_, _ = io.WriteString(w, "data: "+string(event)+"\n\n")
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer server.Close()
	client, err := New(server.URL, "test")
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	accepted, err := client.CreateRun(context.Background(), RunRequest{Identity: Identity{IdempotencyKey: "key"}})
	if err != nil || accepted.RunID != "run" {
		t.Fatalf("create: %+v %v", accepted, err)
	}
	stream, err := client.Events(context.Background(), "run")
	if err != nil {
		t.Fatal(err)
	}
	defer stream.Close()
	e, err := stream.Next()
	if err != nil || e.ContractVersion != ContractVersion {
		t.Fatalf("event: %+v %v", e, err)
	}
	if _, err := stream.Next(); !errors.Is(err, io.EOF) {
		t.Fatalf("end: %v", err)
	}
}

func TestCancellationAndInvalidInput(t *testing.T) {
	if _, err := New("file:///tmp/x", ""); err == nil {
		t.Fatal("accepted invalid endpoint")
	}
	client, err := New("http://127.0.0.1:1", "")
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	if _, err := client.Events(context.Background(), "../other"); err == nil {
		t.Fatal("accepted path traversal")
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, err := client.Events(ctx, "run"); !errors.Is(err, context.Canceled) {
		t.Fatalf("cancel: %v", err)
	}
}

func TestSharedEventEnvelopeFixtures(t *testing.T) {
	data, err := os.ReadFile("../../tests/fixtures/conversation-events-v1.json")
	if err != nil {
		t.Fatal(err)
	}
	var fixture struct {
		Cases []struct {
			Name  string `json:"name"`
			Valid bool   `json:"valid"`
			Event Event  `json:"event"`
		} `json:"cases"`
	}
	if err := json.Unmarshal(data, &fixture); err != nil {
		t.Fatal(err)
	}
	for _, c := range fixture.Cases {
		t.Run(c.Name, func(t *testing.T) {
			if valid := c.Event.Validate() == nil; valid != c.Valid {
				t.Fatalf("valid = %v, want %v", valid, c.Valid)
			}
		})
	}
}

func TestToolArgumentsWireFormat(t *testing.T) {
	for _, tc := range []struct {
		args ToolArguments
		want string
	}{
		{ToolArguments{State: "object"}, `{"state":"object","value":{}}`},
		{ToolArguments{State: "invalid_json", Raw: "{"}, `{"state":"invalid_json","raw":"{"}`},
	} {
		got, err := json.Marshal(tc.args)
		if err != nil || string(got) != tc.want {
			t.Fatalf("got %s: %v", got, err)
		}
	}
	if _, err := json.Marshal(ToolArguments{}); err == nil {
		t.Fatal("accepted invalid state")
	}
}
