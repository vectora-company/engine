package engine

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// TestRustServerIntegration exercises the Go client against the actual Rust
// server. Build vectora-engine-server and set VECTORA_ENGINE_SERVER_BIN to run.
func TestRustServerIntegration(t *testing.T) {
	binary := os.Getenv("VECTORA_ENGINE_SERVER_BIN")
	if binary == "" {
		t.Skip("set VECTORA_ENGINE_SERVER_BIN to the Rust server executable")
	}
	var providerCalls atomic.Int32
	provider := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/chat/completions" || r.Method != http.MethodPost {
			t.Errorf("unexpected provider request: %s %s", r.Method, r.URL.Path)
			http.NotFound(w, r)
			return
		}
		var input struct {
			Model    string    `json:"model"`
			Messages []Message `json:"messages"`
		}
		if err := json.NewDecoder(r.Body).Decode(&input); err != nil || input.Model != "test-model" || len(input.Messages) == 0 {
			t.Errorf("invalid provider request: %v", err)
			http.Error(w, "invalid request", http.StatusBadRequest)
			return
		}
		providerCalls.Add(1)
		w.Header().Set("Content-Type", "application/json")
		_, _ = fmt.Fprint(w, `{"choices":[{"message":{"role":"assistant","content":"Rust integration works"},"finish_reason":"stop"}]}`)
	}))
	defer provider.Close()

	dir := t.TempDir()
	config := fmt.Sprintf(`version = 1
bind = "127.0.0.1:0"
scope_id = "go-integration"
sqlite_path = %s
service_token = "integration-token"

[providers.local]
models = ["test-model"]
[providers.local.client]
protocol = "open_ai_compatible"
[providers.local.client.settings]
base_url = %s
`, strconv.Quote(filepath.Join(dir, "engine.sqlite3")), strconv.Quote(provider.URL+"/v1"))
	path := filepath.Join(dir, "server.toml")
	if err := os.WriteFile(path, []byte(config), 0600); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, binary, path)
	stderr, err := cmd.StderrPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	address := make(chan string, 1)
	go func() {
		scanner := bufio.NewScanner(stderr)
		for scanner.Scan() {
			if value, ok := strings.CutPrefix(scanner.Text(), "vectora-engine-server listening on "); ok {
				select {
				case address <- value:
				default:
				}
			}
		}
		close(address)
	}()
	var endpoint string
	select {
	case endpoint = <-address:
	case <-ctx.Done():
		t.Fatal("server startup timed out")
	}
	if endpoint == "" {
		t.Fatal("server exited before listening")
	}
	client, err := New("http://"+endpoint, "integration-token")
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	scope, actor := "go-integration", "go-test"
	request := RunRequest{
		Identity: Identity{ContractVersion: 1, RunID: "go-run", IdempotencyKey: "go-key",
			ThreadID: "go-thread", TurnID: "go-turn", ScopeID: &scope, ActorID: &actor, Capabilities: []string{}},
		Request:  ChatRequest{ContractVersion: 1, Model: "test-model", Messages: []Message{{Role: "user", Content: "hello"}}},
		Provider: "local", Model: "test-model",
	}
	result, err := client.Complete(ctx, request)
	if err != nil || result.RunID != "go-run" || result.Text != "Rust integration works" {
		t.Fatalf("completion: %+v, %v", result, err)
	}
	result, err = client.Complete(ctx, request)
	if err != nil || result.Text != "Rust integration works" || providerCalls.Load() != 1 {
		t.Fatalf("idempotent completion: %+v, calls=%d, %v", result, providerCalls.Load(), err)
	}
	request.Request.Messages[0].Content = "different"
	if _, err := client.Complete(ctx, request); err == nil {
		t.Fatal("expected idempotency conflict")
	}
	unauthorized, err := New("http://"+endpoint, "wrong-token")
	if err != nil {
		t.Fatal(err)
	}
	defer unauthorized.Close()
	if _, err := unauthorized.CreateRun(ctx, request); err == nil {
		t.Fatal("accepted invalid service token")
	}
}
