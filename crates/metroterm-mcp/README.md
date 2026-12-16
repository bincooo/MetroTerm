# MCP transport foundation (unfinished)

The library can explicitly start an isolated, loopback-only transport with token/Host/Origin
checks and bounded SSE sessions. Without an explicitly supplied UI bridge it supports only
initialization, ping and an empty tool list; a supplied bridge exposes five read-only tools
and, only when writes were explicitly enabled by the owner, three write tools. `agent_wait` polls heuristic agent metadata
without copying the screen; no detected agent, connection generation change, or detected agent type change
fails the request. A disappearance and return of the same agent type between samples can be missed. It waits at most five seconds after a separately bounded initial lookup,
unlike the upstream longer wait; short-lived states can be missed and detection is imperfect. `wait_for_output` polls the bounded visible viewport by default, or bounded retained rows when
`source: recent` is explicitly selected. Viewport polling is every 150 ms and recent polling
every 500 ms; transient text can be missed. The wait is capped at five seconds after the initial
read; regex and returned lines are bounded. Lock transition or session generation changes fail
closed between samples. The upstream longer timeout and default scope are not implemented.
`read_terminal` defaults to the viewport; `source: recent` explicitly selects at most 2,000
newest retained physical rows (default 120), capped at 48 KiB. An oversized final row is rejected.
The capture does not move the viewport and uses the active screen; normal history is not exposed
while the alternate screen is active. Async capture rechecks lock transitions, server epoch,
tab identity and connection generation before reply. At most two retained-buffer bridge requests
can be in flight; excess requests fail immediately, without blocking viewport reads. Cancellation
can release a slot while a bounded formatter already running on a session worker finishes.
This differs from full upstream behavior.
It is never started automatically. The desktop has an explicitly enabled preview, not a complete
desktop MCP implementation. X11 tests connect to a real PTY, verify locked-screen reads are
denied, exercise the settings actions programmatically, and drive the write flow end to end.

Write tools are a bounded opt-in surface, not full upstream parity: `send_terminal_input` pastes
at most 4,096 characters into one terminal (optionally followed by one Enter), `close_pane` closes
the pane containing one terminal, and `new_tab` opens a local-shell tab in one workspace window.
Every write is refused unless all of the following hold, re-checked immediately before execution:
the owner enabled writes for this session, the client process was observed directly holding the
connection socket with a controlling terminal that maps to exactly one live MetroTerm terminal
(relays, shared sockets, closed or reused connections, or a client outside MetroTerm fail closed),
the target set excludes the caller's own terminal and every terminal resolves unambiguously, and
the user pressed Allow in the per-action confirmation dialog showing the action, bounded payload
preview, target, window and observed caller. Denial, expiry (30 seconds), lock, shutdown, or a
dropped connection has no effect. The reply is discarded if the caller's socket or process changed
during approval, so an action cannot be retroactively attributed. The transport-side caller
observation runs on every write request and must succeed before the UI sees the request; identity
binding is heuristic and not proof against same-user relays or races. These guarantees were
exercised by real X11/PTY/HTTP tests, but tests are not a security audit.

Linux caller-to-TTY lookup is adapted from MetroTerm commit
`06454921c2efa7c8eb786ff3ff18de32e38d7d5b` under Apache-2.0; see `UPSTREAM-LICENSE`.
It is now bound to write requests: each write carries the observation taken on its own
connection. It remains heuristic and does not prove the identity of a relayed connection. The experimental caller evidence rejects observed shared sockets and can
re-check socket/TTY/process start ticks after a delay, but process visibility, races and relays
mean it is not an authorization capability. On other platforms it returns unknown and writes
must fail closed.

Transport authenticates before reading request bodies, limits concurrent requests, request/response
sizes and SSE queues, and cancels in-flight requests and SSE on shutdown. A valid token grants
access to sensitive terminal data when an owner connects a bridge: loopback is not an identity
boundary against other processes of the same user. No security audit has been performed.

The explicit runtime owns a background thread, waits for bind success, and stops
the listener and in-flight requests on shutdown. Startup and shutdown can block and must not
run on the GPUI thread. The desktop opts in through its settings and uses an ephemeral token;
services are off on every launch.

`cargo test --release -p metroterm-mcp` covers the isolated foundation. For a separate Python
MCP SDK interoperability test, install MCP Python SDK 1.x in an isolated environment, build
`cargo build --release -p metroterm-mcp --example sdk_fixture`, set `MCP_FIXTURE_BIN` to the
resulting executable, then run `python scripts/tests/test-mcp-sdk.py`. This test uses a mock bridge,
not the desktop. It exercises initialize, discovery, valid/invalid calls over both HTTP and SSE,
but is not a full protocol conformance suite or security audit. The advertised protocol is
2025-06-18; newer protocol behavior is not claimed.
