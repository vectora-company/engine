package engine

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestServicesOperations(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer test" {
			t.Error("missing authorization")
		}
		switch r.URL.Path {
		case "/v1/services/account":
			_, _ = io.WriteString(w, `{"id":"account","email":"a@example.com","role":"user"}`)
		case "/v1/services/library/skills":
			if r.URL.Query().Get("q") != "hello world" {
				t.Error("invalid query")
			}
			_, _ = io.WriteString(w, `[{"id":"1","kind":"skills","slug":"test"}]`)
		case "/v1/services/library/skills/install":
			if r.Method != http.MethodPost {
				t.Error("invalid method")
			}
			_, _ = io.WriteString(w, `{"scope":"scope","entry":{"slug":"test"},"version":{"version":"1.0"}}`)
		default:
			w.WriteHeader(http.StatusForbidden)
		}
	}))
	defer server.Close()
	client, err := New(server.URL, "test")
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	ctx := context.Background()
	account, err := client.ServicesAccount(ctx)
	if err != nil || account.ID != "account" {
		t.Fatalf("account: %+v %v", account, err)
	}
	entries, err := client.ServicesLibrary(ctx, ServicesSkills, "hello world")
	if err != nil || len(entries) != 1 {
		t.Fatalf("library: %+v %v", entries, err)
	}
	artifact, err := client.ServicesInstall(ctx, ServicesSkills, "test", "1.0")
	if err != nil || artifact.Version.Version != "1.0" {
		t.Fatalf("install: %+v %v", artifact, err)
	}
	if _, err := client.ServicesInstall(ctx, ServicesSkills, "../escape", "1.0"); err == nil {
		t.Fatal("accepted traversal")
	}
	if _, err := client.ServicesLibrary(ctx, "unknown", ""); err == nil {
		t.Fatal("accepted invalid kind")
	}
}
