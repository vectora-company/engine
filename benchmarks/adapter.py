#!/usr/bin/env python3
"""Configure each CLI against the benchmark proxy, in the temporary workspace."""

import json
import os
import pathlib
import sys

agent, mode, endpoint, prompt = sys.argv[1:]
if mode == "common":
    endpoint = endpoint.removesuffix("/v1") + "/common/v1"
# External agents receive only the environment required to run the benchmark.
env = {
    key: value
    for key, value in os.environ.items()
    if key in {"PATH", "LANG", "TERM", "TMPDIR", "SYSTEMROOT"} or key.startswith("LC_")
}

# Keep agent state and credentials isolated for every attempt.
home = pathlib.Path.cwd() / ".benchmark-home"
home.mkdir(exist_ok=True)
env.update(
    HOME=str(home),
    XDG_CONFIG_HOME=str(home / "config"),
    XDG_DATA_HOME=str(home / "data"),
    XDG_CACHE_HOME=str(home / "cache"),
    OPENCODE_DISABLE_AUTOUPDATE="1",
)
model = os.environ["BENCH_MODEL"]
env["ENGINE_API_KEY"] = "benchmark-proxy"
env["OPENAI_API_KEY"] = "benchmark-proxy"
if agent == "engine":
    config = {
        "chat": {
            "backend": "open_ai_compatible",
            "profile": "custom",
            "base_url": endpoint,
            "model": model,
            "api_key_env": "ENGINE_API_KEY",
        },
        "max_tool_turns": 6,
    }
    if mode == "default":
        config["workspace"] = str(pathlib.Path.cwd())
    path = pathlib.Path.cwd() / ".engine-benchmark.json"
    path.write_text(json.dumps(config))
    env["ENGINE_CLI_CONFIG"] = str(path)
    argv = ["engine-cli", "run", prompt]
elif agent == "goose":
    env.update(
        GOOSE_PROVIDER="openai",
        GOOSE_MODEL=model,
        OPENAI_HOST=endpoint.removesuffix("/v1"),
    )
    argv = ["goose", "run", "-t", prompt]
elif agent == "opencode":
    env["OPENCODE_CONFIG_CONTENT"] = json.dumps(
        {
            "model": "bench/" + model,
            "provider": {
                "bench": {
                    "npm": "@ai-sdk/openai-compatible",
                    "options": {"baseURL": endpoint, "apiKey": "benchmark-proxy"},
                    "models": {model: {"name": model}},
                }
            },
        }
    )
    argv = ["opencode", "run", "--model", "bench/" + model, prompt]
else:
    raise SystemExit("unknown benchmark agent")
os.execvpe(argv[0], argv, env)  # noqa: S606 - argv fixo por agente conhecido, sem shell
