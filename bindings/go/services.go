package engine

import (
	"context"
	"errors"
	"net/http"
	"net/url"
)

type ServicesAccount struct {
	ID            string  `json:"id"`
	Email         string  `json:"email"`
	FullName      *string `json:"full_name"`
	Role          string  `json:"role"`
	Country       *string `json:"country"`
	Language      *string `json:"language"`
	EmailVerified *bool   `json:"email_verified"`
}

type ServicesOrganization struct {
	ID           string `json:"id"`
	Name         string `json:"name"`
	Status       string `json:"status"`
	SeatLimit    uint32 `json:"seatLimit"`
	SeatsUsed    uint32 `json:"seatsUsed"`
	Role         string `json:"role"`
	MemberStatus string `json:"memberStatus"`
}

type ServicesLibraryKind string

const (
	ServicesSkills        ServicesLibraryKind = "skills"
	ServicesMCP           ServicesLibraryKind = "mcp"
	ServicesMemoryBuckets ServicesLibraryKind = "memory-buckets"
)

func (kind ServicesLibraryKind) valid() bool {
	return kind == ServicesSkills || kind == ServicesMCP || kind == ServicesMemoryBuckets
}

type ServicesLibraryEntry struct {
	ID              string              `json:"id"`
	Kind            ServicesLibraryKind `json:"kind"`
	Slug            string              `json:"slug"`
	Name            string              `json:"name"`
	Description     string              `json:"description"`
	Origin          string              `json:"origin"`
	Version         *string             `json:"version"`
	Verified        bool                `json:"verified"`
	VectoraVerified bool                `json:"vectora_verified"`
}

type ServicesLibraryVersion struct {
	ID        string  `json:"id"`
	Version   string  `json:"version"`
	SizeBytes *uint64 `json:"size_bytes"`
	Checksum  *string `json:"checksum"`
	Status    string  `json:"status"`
}

type ServicesArtifact struct {
	Scope   string                 `json:"scope"`
	Entry   ServicesLibraryEntry   `json:"entry"`
	Version ServicesLibraryVersion `json:"version"`
}

func (c *Client) ServicesAccount(ctx context.Context) (ServicesAccount, error) {
	var out ServicesAccount
	resp, err := c.request(ctx, http.MethodGet, "/v1/services/account", nil, "")
	if err != nil {
		return out, err
	}
	err = decode(resp, &out)
	return out, err
}

func (c *Client) ServicesOrganizations(ctx context.Context) ([]ServicesOrganization, error) {
	var out []ServicesOrganization
	resp, err := c.request(ctx, http.MethodGet, "/v1/services/organizations", nil, "")
	if err != nil {
		return nil, err
	}
	err = decode(resp, &out)
	return out, err
}

func (c *Client) ServicesLibrary(ctx context.Context, kind ServicesLibraryKind, query string) ([]ServicesLibraryEntry, error) {
	if !kind.valid() {
		return nil, errors.New("invalid services library kind")
	}
	path := "/v1/services/library/" + string(kind)
	if query != "" {
		path += "?" + url.Values{"q": {query}}.Encode()
	}
	var out []ServicesLibraryEntry
	resp, err := c.request(ctx, http.MethodGet, path, nil, "")
	if err != nil {
		return nil, err
	}
	err = decode(resp, &out)
	return out, err
}

// ServicesInstall downloads and verifies an artifact on the server. Activation is separate.
func (c *Client) ServicesInstall(ctx context.Context, kind ServicesLibraryKind, slug, version string) (ServicesArtifact, error) {
	var out ServicesArtifact
	if !kind.valid() || !validID(slug) || !validID(version) {
		return out, errors.New("invalid services artifact")
	}
	body := struct {
		Slug    string `json:"slug"`
		Version string `json:"version"`
	}{slug, version}
	resp, err := c.request(ctx, http.MethodPost, "/v1/services/library/"+string(kind)+"/install", body, "")
	if err != nil {
		return out, err
	}
	err = decode(resp, &out)
	return out, err
}

func (c *Client) ServicesInstalled(ctx context.Context) ([]ServicesArtifact, error) {
	var out []ServicesArtifact
	resp, err := c.request(ctx, http.MethodGet, "/v1/services/installed", nil, "")
	if err != nil {
		return nil, err
	}
	err = decode(resp, &out)
	return out, err
}
