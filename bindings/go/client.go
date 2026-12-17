// Package engine connects Go applications to the Vectora Engine server.
package engine

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"
)

const ContractVersion = 1
const maxResponse = 4 << 20

// Client does not own the server process. Calls may be made concurrently.
type Client struct {
	base  string
	token string
	http  *http.Client
}

// New creates a client. A context controls each request and stream lifetime.
func New(endpoint, token string) (*Client, error) {
	u, err := url.Parse(endpoint)
	if err != nil || u.Host == "" || (u.Scheme != "http" && u.Scheme != "https") || u.User != nil || u.RawQuery != "" || u.Fragment != "" {
		return nil, errors.New("invalid engine endpoint")
	}
	transport := &http.Transport{Proxy: http.ProxyFromEnvironment}
	if defaults, ok := http.DefaultTransport.(*http.Transport); ok {
		transport = defaults.Clone()
	}
	return &Client{base: strings.TrimRight(endpoint, "/"), token: token, http: &http.Client{
		Transport: transport, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}}, nil
}

// Close releases idle connections. Close each event stream separately.
func (c *Client) Close() { c.http.CloseIdleConnections() }

type Identity struct {
	ContractVersion uint16   `json:"contract_version"`
	RunID           string   `json:"run_id"`
	IdempotencyKey  string   `json:"idempotency_key"`
	ThreadID        string   `json:"thread_id"`
	TurnID          string   `json:"turn_id"`
	ActorID         *string  `json:"actor_id,omitempty"`
	ScopeID         *string  `json:"scope_id,omitempty"`
	Provider        *string  `json:"provider,omitempty"`
	Model           *string  `json:"model,omitempty"`
	Capabilities    []string `json:"capabilities"`
}

type Message struct {
	Role       string     `json:"role"`
	Content    any        `json:"content"`
	ToolCalls  []ToolCall `json:"tool_calls,omitempty"`
	ToolCallID string     `json:"tool_call_id,omitempty"`
	Name       string     `json:"name,omitempty"`
	IsError    bool       `json:"is_error,omitempty"`
}

// ToolArguments uses the Engine's tagged representation.
type ToolCall struct {
	ID        string        `json:"id"`
	Name      string        `json:"name"`
	Arguments ToolArguments `json:"arguments"`
}

type ToolArguments struct {
	State string         `json:"state"`
	Value map[string]any `json:"value,omitempty"`
	Raw   string         `json:"raw,omitempty"`
}

func (a ToolArguments) MarshalJSON() ([]byte, error) {
	switch a.State {
	case "object":
		value := a.Value
		if value == nil {
			value = map[string]any{}
		}
		return json.Marshal(struct {
			State string         `json:"state"`
			Value map[string]any `json:"value"`
		}{a.State, value})
	case "invalid_json":
		return json.Marshal(struct {
			State string `json:"state"`
			Raw   string `json:"raw"`
		}{a.State, a.Raw})
	default:
		return nil, errors.New("invalid tool arguments state")
	}
}

type ChatRequest struct {
	ContractVersion uint16            `json:"contract_version"`
	Model           string            `json:"model"`
	Messages        []Message         `json:"messages"`
	Options         map[string]any    `json:"options,omitempty"`
	Tools           []json.RawMessage `json:"tools,omitempty"`
	Extensions      map[string]any    `json:"extensions,omitempty"`
}

type RunRequest struct {
	Identity Identity          `json:"identity"`
	Request  ChatRequest       `json:"request"`
	Provider string            `json:"provider"`
	Model    string            `json:"model"`
	Tools    []json.RawMessage `json:"tools"`
	Policy   json.RawMessage   `json:"policy,omitempty"`
	Context  json.RawMessage   `json:"context,omitempty"`
}

type Accepted struct {
	RunID    string `json:"run_id"`
	Status   string `json:"status"`
	QueryURL string `json:"query_url"`
}

// Completion is the visible result of a tool-free run.
type Completion struct {
	RunID string
	Text  string
}

// Complete admits a tool-free run and waits for its terminal event. The context
// controls local HTTP requests and stream consumption. If it expires, the run
// may still be running; use Cancel with the run ID to request remote cancellation.
// The caller supplies a stable run ID and idempotency key for recovery.
func (c *Client) Complete(ctx context.Context, input RunRequest) (Completion, error) {
	var result Completion
	if len(input.Tools) != 0 || len(input.Request.Tools) != 0 {
		return result, errors.New("complete does not execute tools; use the run API")
	}
	accepted, err := c.CreateRun(ctx, input)
	if err != nil {
		return result, err
	}
	if accepted.RunID != input.Identity.RunID || !validID(accepted.RunID) {
		return result, errors.New("invalid accepted run identity")
	}
	result.RunID = accepted.RunID
	stream, err := c.Events(ctx, accepted.RunID)
	if err != nil {
		return result, err
	}
	defer stream.Close()
	var text strings.Builder
	var sequence uint64
	for {
		event, err := stream.Next()
		if err != nil {
			return result, fmt.Errorf("completion ended before terminal event: %w", err)
		}
		if event.RunID != accepted.RunID || event.Sequence <= sequence {
			return result, errors.New("invalid completion event correlation")
		}
		sequence = event.Sequence
		switch event.Kind.Type {
		case "message_delta":
			var delta struct {
				Text string `json:"text"`
			}
			if err := json.Unmarshal(event.Kind.Data, &delta); err != nil {
				return result, errors.New("invalid completion text")
			}
			if len(delta.Text) > maxResponse-text.Len() {
				return result, errors.New("completion exceeds size limit")
			}
			text.WriteString(delta.Text)
		case "tool_call_requested", "approval_requested":
			return result, errors.New("completion requires host intervention")
		case "terminal":
			var terminal struct {
				Status string `json:"status"`
			}
			if json.Unmarshal(event.Kind.Data, &terminal) != nil || terminal.Status != "completed" {
				return result, errors.New("completion did not complete successfully")
			}
			result.Text = text.String()
			return result, nil
		}
	}
}

// HTTPError deliberately excludes response bodies and credentials.
type HTTPError struct{ Status int }

func (e *HTTPError) Error() string { return fmt.Sprintf("engine HTTP status %d", e.Status) }

func (c *Client) request(ctx context.Context, method, path string, body any, key string) (*http.Response, error) {
	var data io.Reader
	if body != nil {
		encoded, err := json.Marshal(body)
		if err != nil {
			return nil, err
		}
		data = bytes.NewReader(encoded)
	}
	req, err := http.NewRequestWithContext(ctx, method, c.base+path, data)
	if err != nil {
		return nil, err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if c.token != "" {
		req.Header.Set("Authorization", "Bearer "+c.token)
	}
	if key != "" {
		req.Header.Set("Idempotency-Key", key)
	}
	resp, err := c.http.Do(req)
	if err != nil {
		return nil, err
	}
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		resp.Body.Close()
		return nil, &HTTPError{Status: resp.StatusCode}
	}
	return resp, nil
}

func decode(resp *http.Response, out any) error {
	defer resp.Body.Close()
	data, err := io.ReadAll(io.LimitReader(resp.Body, maxResponse+1))
	if err != nil {
		return err
	}
	if len(data) > maxResponse {
		return errors.New("engine response too large")
	}
	return json.Unmarshal(data, out)
}

func validID(id string) bool {
	if id == "" || len(id) > 256 {
		return false
	}
	for _, r := range id {
		if !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '-' || r == '_' || r == '.') {
			return false
		}
	}
	return id != "." && id != ".."
}

func (c *Client) CreateRun(ctx context.Context, input RunRequest) (Accepted, error) {
	var out Accepted
	if input.Identity.IdempotencyKey == "" {
		return out, errors.New("missing idempotency key")
	}
	if input.Tools == nil {
		input.Tools = []json.RawMessage{}
	}
	resp, err := c.request(ctx, http.MethodPost, "/v1/runs", input, input.Identity.IdempotencyKey)
	if err != nil {
		return out, err
	}
	err = decode(resp, &out)
	return out, err
}

func (c *Client) Cancel(ctx context.Context, id string) error {
	if !validID(id) {
		return errors.New("invalid run id")
	}
	resp, err := c.request(ctx, http.MethodPost, "/v1/runs/"+id+"/cancel", nil, "")
	if err != nil {
		return err
	}
	resp.Body.Close()
	return nil
}

type Event struct {
	ContractVersion uint16 `json:"contract_version"`
	EventID         string `json:"event_id"`
	ConversationID  string `json:"conversation_id"`
	TurnID          string `json:"turn_id"`
	StepID          string `json:"step_id"`
	TimestampMS     uint64 `json:"timestamp_ms"`
	Source          string `json:"source"`
	RunID           string `json:"run_id"`
	Sequence        uint64 `json:"sequence"`
	Kind            struct {
		Type string          `json:"type"`
		Data json.RawMessage `json:"data"`
	} `json:"kind"`
}

// Validate checks the event envelope and required correlation identifiers.
func (e Event) Validate() error {
	if e.ContractVersion != ContractVersion || strings.TrimSpace(e.EventID) == "" ||
		strings.TrimSpace(e.ConversationID) == "" || strings.TrimSpace(e.Source) == "" ||
		e.Sequence == 0 || e.Sequence > 9007199254740991 || e.TimestampMS > 9007199254740991 {
		return errors.New("invalid event envelope")
	}
	var data map[string]json.RawMessage
	if err := json.Unmarshal(e.Kind.Data, &data); err != nil || data == nil {
		return errors.New("invalid event data")
	}
	correlate := func(field, envelope string) bool {
		var value string
		return strings.TrimSpace(envelope) != "" && json.Unmarshal(data[field], &value) == nil && value == envelope
	}
	switch e.Kind.Type {
	case "turn_queued", "turn_accepted":
		if !correlate("turn_id", e.TurnID) {
			return errors.New("invalid turn correlation")
		}
	case "run_started":
		if !correlate("run_id", e.RunID) {
			return errors.New("invalid run correlation")
		}
	case "step_started", "tool_call_started", "tool_call_requested", "tool_call_finished":
		if !correlate("step_id", e.StepID) {
			return errors.New("invalid step correlation")
		}
	case "progress", "approval_requested", "approval_resolved", "message_delta", "usage_updated", "terminal":
		if strings.TrimSpace(e.RunID) == "" {
			return errors.New("missing run correlation")
		}
	default:
		return errors.New("unknown event kind")
	}
	return nil
}

// Stream owns the HTTP response. Next blocks until an event, error, or cancellation.
type Stream struct {
	body    io.ReadCloser
	scanner *bufio.Scanner
}

func (c *Client) Events(ctx context.Context, id string) (*Stream, error) {
	if !validID(id) {
		return nil, errors.New("invalid run id")
	}
	resp, err := c.request(ctx, http.MethodGet, "/v1/runs/"+id+"/events", nil, "")
	if err != nil {
		return nil, err
	}
	scanner := bufio.NewScanner(resp.Body)
	scanner.Buffer(make([]byte, 4096), maxResponse)
	return &Stream{body: resp.Body, scanner: scanner}, nil
}

func (s *Stream) Close() error { return s.body.Close() }

func (s *Stream) Next() (Event, error) {
	var event Event
	var data []string
	size := 0
	for s.scanner.Scan() {
		line := s.scanner.Text()
		if line == "" && len(data) > 0 {
			err := json.Unmarshal([]byte(strings.Join(data, "\n")), &event)
			if err != nil {
				return event, err
			}
			if err := event.Validate(); err != nil {
				return event, err
			}
			return event, nil
		}
		if strings.HasPrefix(line, "data:") {
			data = append(data, strings.TrimPrefix(strings.TrimPrefix(line, "data:"), " "))
			size += len(line)
			if size > maxResponse {
				return event, errors.New("event too large")
			}
		}
	}
	if err := s.scanner.Err(); err != nil {
		return event, err
	}
	return event, io.EOF
}

// RequestContext supplies a bounded default for non-streaming operations.
func RequestContext(parent context.Context) (context.Context, context.CancelFunc) {
	return context.WithTimeout(parent, 30*time.Second)
}

// SubmitToolResult resumes a run with the result of a host-executed tool.
func (c *Client) SubmitToolResult(ctx context.Context, run, call string, result json.RawMessage) error {
	if !validID(run) || !validID(call) {
		return errors.New("invalid run or call id")
	}
	body := struct {
		Result json.RawMessage `json:"result"`
	}{result}
	resp, err := c.request(ctx, http.MethodPost, "/v1/runs/"+run+"/tool-results/"+call, body, "")
	if err != nil {
		return err
	}
	resp.Body.Close()
	return nil
}

// ResolveApproval submits a host-issued approval or denial.
func (c *Client) ResolveApproval(ctx context.Context, run, approval string, approved bool, grant json.RawMessage) error {
	if !validID(run) || !validID(approval) {
		return errors.New("invalid run or approval id")
	}
	body := struct {
		ID       string          `json:"approval_id"`
		Approved bool            `json:"approved"`
		Grant    json.RawMessage `json:"grant,omitempty"`
	}{approval, approved, grant}
	resp, err := c.request(ctx, http.MethodPost, "/v1/runs/"+run+"/approvals/"+approval, body, "")
	if err != nil {
		return err
	}
	resp.Body.Close()
	return nil
}
