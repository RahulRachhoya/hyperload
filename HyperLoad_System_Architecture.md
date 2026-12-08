# HyperLoad --- Multi-Connection Download Manager

## Product Requirements, System Architecture, and Implementation Blueprint

**Document status:** Architecture proposal\
**Target release:** Windows 10/11 MVP\
**Future platforms:** Linux and macOS\
**Working product name:** HyperLoad\
**Primary language:** Rust\
**Desktop framework:** Tauri 2 + React + TypeScript

------------------------------------------------------------------------

## 1. Executive summary

HyperLoad is a desktop download manager designed to improve download
throughput and resilience by using multiple available network interfaces
on one computer.

Examples of interfaces include:

-   Ethernet
-   Wi-Fi
-   USB tethering
-   Cellular modems
-   Other supported IP network adapters

The application combines two capabilities:

1.  **Parallel downloading:** Split a compatible HTTP resource into byte
    ranges and download multiple segments concurrently.
2.  **Multi-interface scheduling:** Bind independent download
    connections to selected local network interfaces and distribute work
    across them.

The application must also support pause/resume, crash recovery, retries,
integrity verification, per-interface statistics, and automatic
failover.

### Important technical limitation

Connecting Ethernet and Wi-Fi does not automatically combine their
bandwidth. A normal TCP connection generally follows one network path.
HyperLoad therefore uses multiple independent connections, each
explicitly associated with a selected interface, when the server
supports segmented downloads.

This does not guarantee the sum of the advertised interface speeds. The
download server, ISP, routing, NAT, shared upstream links, congestion,
disk speed, and protocol overhead can limit the result.

A true single logical multipath transport connection or system-wide
bonding may require Multipath TCP (MPTCP), a compatible remote endpoint,
a VPN/tunnel, or a cloud relay. These are advanced features and are not
prerequisites for the MVP.

------------------------------------------------------------------------

## 2. Product goals

### 2.1 Primary goals

-   Discover available Windows network interfaces.
-   Allow users to enable or disable interfaces for downloads.
-   Download HTTP/HTTPS files using parallel byte-range requests when
    supported.
-   Bind each worker's socket to a chosen local interface address.
-   Allocate work dynamically according to measured interface
    performance.
-   Continue downloads when an interface becomes unavailable.
-   Pause, resume, and recover downloads after application restart.
-   Show total speed and per-interface throughput.
-   Verify downloaded content before finalizing the file.
-   Provide a reliable Windows desktop experience.

### 2.2 Non-goals for the MVP

-   System-wide bonding for every application.
-   A custom Windows network filter driver.
-   Guaranteed aggregation of multiple ISP links.
-   Circumvention of server rate limits, authentication, or access
    controls.
-   Download acceleration when the origin server only permits one
    connection.
-   Cloud relay infrastructure.
-   Native MPTCP implementation on Windows.

### 2.3 Success criteria

The MVP is successful when it can:

1.  Download a large HTTP file using multiple ranges from a
    range-capable test server.
2.  Bind different workers to different local interface addresses.
3.  Demonstrate traffic on more than one enabled interface when the
    network topology permits it.
4.  Resume a partially completed download after pause, process
    termination, and interface failure.
5.  Detect invalid range responses and safely fall back to a single
    stream.
6.  Recover without corrupting already verified segments.
7.  Report measured throughput accurately.

------------------------------------------------------------------------

## 3. Core user experience

### 3.1 Main screens

  -----------------------------------------------------------------------
  Screen                              Responsibilities
  ----------------------------------- -----------------------------------
  Dashboard                           Overall speed, active jobs,
                                      completed jobs, total downloaded

  Downloads                           Queue, pause, resume, cancel,
                                      retry, open file

  Network Manager                     Available interfaces, status,
                                      enable/disable, metered status

  Speed Monitor                       Total and per-interface throughput
                                      graphs

  Download Details                    Segments, workers, interface
                                      assignments, retries

  Scheduler                           Connection limits, bandwidth
                                      limits, scheduling

  History                             Completed, failed, and cancelled
                                      downloads

  Settings                            Storage, concurrency, proxy,
                                      notifications, startup behavior
  -----------------------------------------------------------------------

### 3.2 Dashboard metrics

Display:

-   Aggregate application download throughput.
-   Throughput per interface.
-   Active download count.
-   Active worker count.
-   Downloaded bytes and total file size.
-   Estimated time remaining.
-   Current interface health.
-   Whether multi-interface scheduling is active.
-   Whether the server supports range requests.

Do not label the sum of interface link speeds as actual download speed.
Show measured application throughput separately from adapter link speed.

### 3.3 User workflow

1.  User pastes a URL or opens a supported download link.
2.  HyperLoad inspects the resource and server capabilities.
3.  User chooses the destination and optional interfaces.
4.  The scheduler creates segments if range requests are supported.
5.  Workers download segments through selected interfaces.
6.  Progress and network statistics update in the UI.
7.  The engine verifies the completed file.
8.  The temporary file is atomically finalized at the destination.

------------------------------------------------------------------------

## 4. System architecture

### 4.1 High-level architecture

``` text
+----------------------------------------------------------+
|                  HyperLoad Desktop UI                    |
|              Tauri 2 + React + TypeScript                |
|                                                          |
| Dashboard | Downloads | Network | Settings | History    |
+-----------------------------+----------------------------+
                              |
                     Tauri Commands / Events
                              |
+-----------------------------v----------------------------+
|                    Application Service                   |
|                                                          |
| Job Manager | Queue Manager | Settings | Notifications  |
+-----------------------------+----------------------------+
                              |
+-----------------------------v----------------------------+
|                    Download Orchestrator                  |
|                                                          |
| Metadata Probe | Segment Planner | Retry Manager         |
| Resume Manager | Progress Aggregator | Finalizer         |
+-----------------------------+----------------------------+
                              |
             +----------------+----------------+
             |                                 |
+------------v-------------+       +-----------v------------+
|   Parallel HTTP Engine   |       | Multi-Interface Engine |
|                          |       |                        |
| HTTP Range workers       |       | Adapter discovery      |
| Single-stream fallback   |       | Local IP binding       |
| HTTP validators          |       | Health monitoring      |
| Redirect handling        |       | Interface selection    |
+------------+-------------+       +-----------+------------+
             |                                 |
             +----------------+----------------+
                              |
+-----------------------------v----------------------------+
|                 Segment Scheduler and Writer             |
|                                                          |
| Work allocation | Random-access writes | Checkpointing   |
+-----------------------------+----------------------------+
                              |
+-----------------------------v----------------------------+
|                 Integrity and Finalization               |
|                                                          |
| Segment validation | Optional SHA-256 | Atomic rename    |
+----------------------------------------------------------+

Supporting services:
- SQLite persistence
- Structured logging
- Windows IP Helper APIs
- Windows socket APIs
- Windows Credential Manager
```

### 4.2 Process model

Recommended initial model:

-   `hyperload-desktop`: Tauri UI and application shell.
-   `hyperload-engine`: Rust download engine running as a separate
    process, or initially as a library hosted by the Tauri backend.
-   `hyperload-store`: SQLite database accessed by the engine.
-   `hyperload-ipc`: typed messages and event definitions shared by the
    UI and engine.

For the first MVP, hosting the engine inside the Tauri Rust backend is
simpler. Keep crate boundaries clean so the engine can be moved into a
separate process later.

The engine must not depend on UI state. Closing or reloading the
frontend must not destroy persisted download progress.

------------------------------------------------------------------------

## 5. Download transport design

### 5.1 Metadata discovery

Before segmenting a file, inspect the resource.

Preferred sequence:

1.  Send a HEAD request when supported.
2.  Follow redirects safely, with a bounded redirect count.
3.  Read `Content-Length`, `Content-Type`, `ETag`, and `Last-Modified`
    when present.
4.  Check whether byte ranges are advertised.
5.  Verify range behavior with a small GET request using a `Range`
    header.
6.  Confirm that the server returns `206 Partial Content`.
7.  Validate `Content-Range` and the returned byte count.

Do not assume that `Accept-Ranges: bytes` alone guarantees correct range
support.

If HEAD is unsupported, use a small GET request or a range probe. If the
server does not support ranges, use single-stream mode.

### 5.2 HTTP range example

Request:

``` http
GET /large-file.zip HTTP/1.1
Host: downloads.example.com
Range: bytes=0-10485759
```

Expected response:

``` http
HTTP/1.1 206 Partial Content
Content-Range: bytes 0-10485759/104857600
Content-Length: 10485760
```

The worker must verify:

-   HTTP status is `206`.
-   `Content-Range` start and end match the requested range.
-   Total resource size is consistent.
-   Received byte count matches the requested range.
-   The response is for the expected resource version.

If the server returns `200 OK` to a range request, do not write the
response into a segment offset as though it were a partial response.

### 5.3 Segment planning

For a file of size `N` and `K` segments, define segment boundaries so
that every byte belongs to exactly one segment.

For segment `i`:

``` text
start_i = floor(i * N / K)
end_i   = floor((i + 1) * N / K) - 1
```

The last segment ends at `N - 1`.

Use configurable defaults rather than hard-coded values. An initial
default of 4--8 workers per download is reasonable for testing, but the
scheduler should adapt and enforce a global connection cap.

For small files, use one connection. Avoid segmenting files below a
configurable threshold.

### 5.4 Worker lifecycle

``` text
PENDING
   |
   v
ASSIGNED
   |
   v
CONNECTING
   |
   v
DOWNLOADING
   |
   +------> RETRY_WAIT ------> CONNECTING
   |
   v
SEGMENT_COMPLETE
   |
   v
SEGMENT_VERIFIED
```

A worker must support cancellation, timeout, retry, interface loss, and
server response validation.

### 5.5 Single-stream fallback

When byte ranges are unavailable or invalid:

-   Use one HTTP stream.
-   Preserve progress where safe.
-   Resume only if the server supports a valid range resume and resource
    validators match.
-   Do not pretend that multiple independent streams are being used.
-   Clearly show the reason multi-connection mode is unavailable.

### 5.6 HTTP validators and changing files

Persist ETag and Last-Modified when available.

When resuming:

-   Prefer strong ETag validation.
-   Use `If-Range` where appropriate.
-   Detect resource size or validator changes.
-   Do not combine segments from different versions of a resource.
-   If the resource changed and safe recovery is impossible, restart the
    download or ask the user.

------------------------------------------------------------------------

## 6. Multi-interface networking

### 6.1 Interface discovery on Windows

Use Windows IP Helper APIs:

  API                           Purpose
  ----------------------------- -------------------------------------------
  `GetAdaptersAddresses()`      Enumerate adapters and their addresses
  `GetIfTable2()`               Read interface statistics
  `NotifyIpInterfaceChange()`   Receive interface change notifications
  `GetBestRoute2()`             Inspect route selection for a destination

Relevant Microsoft documentation:

-   https://learn.microsoft.com/windows/win32/api/iphlpapi/nf-iphlpapi-getadaptersaddresses
-   https://learn.microsoft.com/windows/win32/api/netioapi/nf-netioapi-getiftable2
-   https://learn.microsoft.com/windows/win32/api/netioapi/nf-netioapi-notifyipinterfacechange
-   https://learn.microsoft.com/windows/win32/api/netioapi/nf-netioapi-getbestroute2

### 6.2 Interface model

``` rust
pub struct NetworkInterface {
    pub id: String,
    pub name: String,
    pub interface_index: u32,
    pub local_ipv4: Option<std::net::Ipv4Addr>,
    pub local_ipv6: Option<std::net::Ipv6Addr>,
    pub is_connected: bool,
    pub is_metered: bool,
    pub enabled_for_downloads: bool,
    pub priority: u8,
    pub measured_throughput_bps: u64,
    pub latency_ms: Option<f64>,
    pub packet_loss_ratio: Option<f64>,
}
```

Treat interface index, local address, and adapter identity as runtime
data. Adapter names and indices can change after reconnects or driver
updates.

### 6.3 Binding workers to interfaces

Each worker should use a socket bound to a selected local IP address
before connecting.

Implementation considerations:

-   Use a socket library such as `socket2` or lower-level Winsock APIs.
-   Create the socket.
-   Bind it to the selected local address.
-   Apply required socket options.
-   Connect to the resolved remote address.
-   Ensure the HTTP client can use the preconfigured socket or
    connector.
-   Handle IPv4 and IPv6 separately.
-   Revalidate the interface before assigning new work.

Binding to a local IP is not equivalent to guaranteeing a specific
physical route in every network topology. Validate the actual route and
traffic behavior on Windows. Interface-specific routing may require
additional Windows socket options or route configuration.

Avoid changing global route tables in the MVP. Do not require
administrator privileges for normal application-level socket binding
where possible.

### 6.4 Interface health monitoring

Collect:

-   Link state.
-   Bytes received and sent.
-   Recent throughput.
-   Connection success/failure rate.
-   Request latency.
-   Timeout count.
-   Metered status where available.
-   Last successful request time.

Do not use a single ping result as the sole measure of interface
quality. The scheduler should measure performance against the actual
download endpoint when practical.

### 6.5 Dynamic interface allocation

The scheduler should assign new segments or work units based on recent
measured performance.

An initial score can be:

``` text
score_i = throughput_i * quality_i / (latency_i + epsilon)
```

Where:

-   `throughput_i` is measured usable throughput.
-   `quality_i` is a value between 0 and 1 based on failures and
    stability.
-   `latency_i` is measured latency in milliseconds.
-   `epsilon` prevents division by zero.

Normalize scores to calculate allocation weights.

Use smoothing and hysteresis so small measurement changes do not cause
constant reassignment. Do not move a segment that is already downloading
unless the current worker has failed or is clearly stalled.

The scheduler should also consider:

-   User-selected interface priority.
-   Metered connection preferences.
-   Data caps, if configured.
-   Battery status for mobile/tethered scenarios.
-   Server rate limits.
-   Global and per-download connection limits.

### 6.6 Failover behavior

When an interface disconnects:

1.  Mark it unavailable.
2.  Stop assigning new work to it.
3.  Detect workers whose sockets failed.
4.  Preserve already verified segment data.
5.  Mark incomplete segments as retryable.
6.  Reassign those segments to healthy interfaces.
7.  Reconnect and revalidate the interface when it returns.
8.  Resume normal allocation only after successful health checks.

Do not restart the entire file because one interface failed.

------------------------------------------------------------------------

## 7. Advanced bonding options

### 7.1 Application-level multi-interface scheduling

This is the recommended MVP.

Characteristics:

-   Multiple independent HTTP connections.
-   Each connection can be bound to a local interface.
-   Requires a range-capable origin for parallel segments.
-   No cloud server required.
-   Does not provide transparent bonding for unrelated applications.

### 7.2 Multipath TCP

MPTCP allows a logical transport connection to use multiple subflows
over different network paths.

Specification:

-   RFC 8684: https://www.rfc-editor.org/rfc/rfc8684

MPTCP requires support in the relevant endpoints and operating
system/network stack. Do not assume native Windows support or that an
ordinary download server supports MPTCP.

Treat MPTCP as an optional future transport backend after validating
Windows support and deployment constraints.

### 7.3 Cloud bonding relay

A future relay architecture could be:

``` text
Windows client
  |-- Ethernet subflow --|
  |-- Wi-Fi subflow -----|----> Cloud relay ----> Origin server
  |-- USB subflow -------|
```

The relay terminates or coordinates client-side paths and retrieves data
from the origin.

Benefits:

-   Can aggregate paths toward a common remote endpoint.
-   Can support scenarios where the origin does not understand the
    client's multiple paths.
-   Can provide a controlled endpoint for advanced transport.

Costs and limitations:

-   Cloud bandwidth and egress costs.
-   Additional latency.
-   Relay availability and scaling.
-   Authentication and abuse prevention.
-   Privacy and security obligations.
-   Potential origin restrictions.

Make this optional. The basic downloader must work without it.

### 7.4 System-wide bonding

System-wide bonding is a separate product capability. It may require a
VPN/tunnel, virtual adapter, routing integration, service, or signed
network driver. It is not the same as application-level download
acceleration.

Do not include a custom kernel driver in the MVP.

------------------------------------------------------------------------

## 8. Segment storage and file writing

### 8.1 Temporary file strategy

Create a temporary file in the destination filesystem. Preallocate the
expected file size when supported and practical.

Workers write bytes to their assigned offsets using
positional/random-access writes. Avoid sharing a mutable file cursor
among concurrent workers.

### 8.2 Segment states

  State           Meaning
  --------------- --------------------------------
  Pending         Not yet assigned
  Assigned        Assigned to a worker/interface
  Downloading     Bytes are being received
  Retry waiting   Failed and awaiting retry
  Complete        Expected byte count received
  Verified        Segment checks passed
  Failed          Retry policy exhausted

### 8.3 Checkpointing

Persist progress periodically and on important state changes:

-   Segment assignment.
-   Segment completion.
-   Segment verification.
-   Pause.
-   Cancellation.
-   Interface failure.
-   Application shutdown.

Avoid writing to SQLite for every network packet. Batch progress updates
and use a configurable checkpoint interval.

### 8.4 Finalization

When all segments are verified:

1.  Confirm total expected byte count.
2.  Optionally calculate SHA-256.
3.  Compare against a trusted checksum if one was provided by a trusted
    source.
4.  Flush file data as appropriate.
5.  Close handles.
6.  Atomically rename the temporary file to the final path on the same
    filesystem.
7.  Mark the job complete in the database.

A locally calculated hash proves consistency for later checks; it does
not prove authenticity unless compared with a trusted expected hash or
signature.

------------------------------------------------------------------------

## 9. Retry, pause, resume, and recovery

### 9.1 Retry policy

Use bounded exponential backoff with jitter.

Example policy:

-   Retry transient network errors.
-   Retry selected 5xx responses.
-   Respect HTTP 429 and `Retry-After`.
-   Do not repeatedly retry permanent 4xx responses such as invalid
    credentials or missing resources.
-   Refresh expiring signed URLs only through a supported user or
    application workflow.
-   Cap retries and expose a useful error to the user.

### 9.2 Pause

When paused:

-   Stop assigning new segments.
-   Cancel or gracefully stop active workers.
-   Persist verified segment state.
-   Flush relevant file writes.
-   Mark the job paused.

### 9.3 Resume

When resumed:

-   Re-probe or validate the resource as needed.
-   Compare stored validators.
-   Reconcile database progress with actual temporary-file state.
-   Requeue incomplete segments.
-   Resume only when the resource version is compatible.

### 9.4 Crash recovery

At startup:

1.  Load jobs not in terminal states.
2.  Inspect temporary files.
3.  Validate persisted segment state.
4.  Reconcile incomplete writes.
5.  Revalidate remote resource identity.
6.  Restore queue state.
7.  Resume only when the user setting allows automatic resume.

------------------------------------------------------------------------

## 10. Database design

Use SQLite for the MVP. Use migrations from the first release.

### 10.1 `downloads`

  Column             Type               Notes
  ------------------ ------------------ -----------------------------------------------
  id                 TEXT PRIMARY KEY   UUID
  url                TEXT               Original URL; protect sensitive query strings
  effective_url      TEXT               Final URL where safe to persist
  filename           TEXT               Suggested filename
  destination_path   TEXT               User-selected path
  temp_path          TEXT               Temporary file
  file_size          INTEGER            Nullable if unknown
  downloaded_size    INTEGER            Aggregate progress
  status             TEXT               Job state
  etag               TEXT               Resource validator
  last_modified      TEXT               Resource validator
  range_supported    INTEGER            Boolean
  created_at         TEXT               Timestamp
  updated_at         TEXT               Timestamp
  completed_at       TEXT               Nullable timestamp

### 10.2 `download_segments`

  Column                  Type               Notes
  ----------------------- ------------------ --------------------------
  id                      TEXT PRIMARY KEY   UUID
  download_id             TEXT               Foreign key
  start_byte              INTEGER            Inclusive
  end_byte                INTEGER            Inclusive
  downloaded_bytes        INTEGER            Current segment progress
  status                  TEXT               Segment state
  assigned_interface_id   TEXT               Nullable
  retry_count             INTEGER            Retry attempts
  updated_at              TEXT               Timestamp

### 10.3 `network_interfaces`

  Column            Type               Notes
  ----------------- ------------------ ------------------------------------
  id                TEXT PRIMARY KEY   Stable app identity where possible
  interface_index   INTEGER            Runtime index
  interface_name    TEXT               Display name
  local_ip          TEXT               Current address
  enabled           INTEGER            User preference
  priority          INTEGER            User priority
  metered           INTEGER            Metered status
  updated_at        TEXT               Timestamp

### 10.4 `download_statistics`

  Column           Type               Notes
  ---------------- ------------------ ---------------------
  id               TEXT PRIMARY KEY   UUID
  download_id      TEXT               Related job
  interface_id     TEXT               Related interface
  bytes_received   INTEGER            Sampled byte count
  throughput_bps   INTEGER            Measured throughput
  latency_ms       REAL               Optional
  recorded_at      TEXT               Timestamp

### 10.5 Persistence rules

-   Use foreign keys.
-   Use transactions for related state changes.
-   Add indexes for download status and segment lookup.
-   Use migrations.
-   Do not store passwords or bearer tokens in plaintext.
-   Use Windows Credential Manager for secrets.
-   Redact signed URLs and credentials from logs.

------------------------------------------------------------------------

## 11. Internal API and event contracts

Keep the frontend API typed and versioned.

### 11.1 Commands

  Command                    Purpose
  -------------------------- --------------------------------
  `add_download`             Create a download job
  `pause_download`           Pause a job
  `resume_download`          Resume a job
  `cancel_download`          Cancel a job
  `retry_download`           Retry a failed job
  `get_downloads`            List jobs
  `get_download_details`     Get job and segment details
  `get_interfaces`           List available interfaces
  `set_interface_enabled`    Change interface preference
  `set_interface_priority`   Change interface priority
  `get_network_stats`        Get interface statistics
  `set_connection_limit`     Set global/per-job concurrency
  `set_bandwidth_limit`      Set download bandwidth cap
  `choose_destination`       Select a destination folder

### 11.2 Progress event

Example event payload:

``` json
{
  "event": "download_progress",
  "download_id": "job-123",
  "downloaded_bytes": 524288000,
  "total_bytes": 1073741824,
  "total_speed_bps": 18150000,
  "active_connections": 6,
  "interfaces": [
    {
      "interface_id": "ethernet-1",
      "name": "Ethernet",
      "speed_bps": 11200000
    },
    {
      "interface_id": "wifi-1",
      "name": "Wi-Fi",
      "speed_bps": 6950000
    }
  ]
}
```

This is an illustrative contract. Use typed Rust structs and generated
TypeScript bindings where practical.

### 11.3 Other events

-   `download_state_changed`
-   `segment_state_changed`
-   `interface_state_changed`
-   `download_error`
-   `download_completed`
-   `engine_health_changed`

Avoid emitting an event for every received network buffer. Aggregate
updates at a controlled interval, such as 250--1000 ms.

------------------------------------------------------------------------

## 12. Recommended technology stack

  -----------------------------------------------------------------------
  Layer                   Technology              Reason
  ----------------------- ----------------------- -----------------------
  Desktop shell           Tauri 2                 Lightweight desktop
                                                  framework

  UI                      React + TypeScript      Component-based desktop
                                                  UI

  Styling                 Tailwind CSS            Consistent UI styling

  Core language           Rust                    Memory safety and
                                                  performance

  Async runtime           Tokio                   Concurrent I/O

  HTTP                    Hyper / reqwest         HTTP client and
                                                  transport

  Socket configuration    socket2 + Windows APIs  Local address binding

  Windows networking      IP Helper / Winsock     Adapter discovery and
                                                  socket controls

  Database                SQLite                  Local persistence

  Database access         SQLx or rusqlite        Typed/query-based
                                                  access

  Hashing                 sha2 crate              SHA-256

  Logging                 tracing                 Structured diagnostics

  Installer               WiX Toolset             Windows packaging
  -----------------------------------------------------------------------

Keep the network abstraction platform-neutral:

``` rust
pub trait NetworkPlatform {
    async fn list_interfaces(
        &self
    ) -> anyhow::Result<Vec<NetworkInterface>>;

    async fn bind_socket(
        &self,
        interface_id: &str,
        socket: &socket2::Socket
    ) -> anyhow::Result<()>;
}
```

The exact trait signatures may evolve. The goal is to keep
Windows-specific APIs out of the generic download scheduler.

------------------------------------------------------------------------

## 13. Suggested repository structure

``` text
hyperload/
├── apps/
│   └── desktop/
│       ├── src/
│       │   ├── components/
│       │   ├── pages/
│       │   ├── hooks/
│       │   ├── services/
│       │   ├── stores/
│       │   └── types/
│       ├── src-tauri/
│       │   ├── src/
│       │   ├── capabilities/
│       │   └── tauri.conf.json
│       └── package.json
│
├── crates/
│   ├── app-core/
│   ├── download-engine/
│   ├── http-client/
│   ├── network-manager/
│   ├── interface-binding/
│   ├── segment-scheduler/
│   ├── file-manager/
│   ├── integrity/
│   ├── persistence/
│   ├── ipc/
│   └── telemetry/
│
├── tests/
│   ├── unit/
│   ├── integration/
│   ├── networking/
│   ├── failover/
│   └── performance/
│
├── docs/
│   ├── architecture.md
│   ├── networking.md
│   ├── database.md
│   ├── security.md
│   └── testing.md
│
├── Cargo.toml
├── README.md
└── LICENSE
```

### Crate responsibilities

  Crate                 Responsibility
  --------------------- --------------------------------------------
  `app-core`            Application lifecycle and configuration
  `download-engine`     Job lifecycle and orchestration
  `http-client`         HTTP requests, redirects, range validation
  `network-manager`     Interface discovery and health
  `interface-binding`   Platform-specific socket binding
  `segment-scheduler`   Segment planning and work allocation
  `file-manager`        Temporary files and positional writes
  `integrity`           Segment checks and file hashing
  `persistence`         SQLite models and migrations
  `ipc`                 Commands, events, shared types
  `telemetry`           Logs and performance metrics

------------------------------------------------------------------------

## 14. Security requirements

The downloader accepts arbitrary URLs and writes files to disk. Treat
both networking and filesystem operations as security-sensitive.

### 14.1 URL and network security

-   Allow only HTTP and HTTPS initially.
-   Reject unsupported URL schemes.
-   Validate every redirect.
-   Block loopback, private, link-local, and cloud metadata destinations
    by default.
-   Resolve and validate DNS results before connecting.
-   Defend against DNS rebinding and redirect-based SSRF.
-   Revalidate destination addresses when reconnecting.
-   Do not disable TLS certificate validation.
-   Do not log authorization headers, cookies, or signed URL query
    strings.
-   Apply connection, response, and total download timeouts.

### 14.2 Filesystem security

-   Restrict writes to user-authorized destination paths.
-   Prevent path traversal.
-   Sanitize server-provided filenames.
-   Avoid overwriting existing files without user consent or an explicit
    policy.
-   Use temporary files and safe finalization.
-   Do not execute downloaded files automatically.
-   Handle disk-full and permission errors without corrupting completed
    data.

### 14.3 Credential security

-   Store credentials in Windows Credential Manager.
-   Keep secrets out of logs and crash reports.
-   Avoid storing cookies and bearer tokens in SQLite.
-   Provide a way to clear stored credentials.

### 14.4 Privileges

Ordinary downloading should not require administrator privileges. Avoid
installing a kernel driver or changing global routing configuration in
the MVP.

------------------------------------------------------------------------

## 15. Performance and resource management

Initial engineering targets:

  Metric                                          Initial target
  ------------------------- ------------------------------------
  Supported OS                                 Windows 10/11 x64
  Concurrent downloads                                        10
  Workers per download                Configurable; default 4--8
  Discoverable interfaces                             At least 8
  UI update interval                                      500 ms
  Memory target               Under 150 MB for typical workloads
  Recovery                              Resume verified segments
  Download protocols                                  HTTP/HTTPS
  Persistence                                  Crash-recoverable

These are targets to validate, not guaranteed results.

### Resource controls

-   Global worker limit.
-   Per-download worker limit.
-   Per-interface worker limit.
-   Maximum memory buffer per worker.
-   Configurable bandwidth cap.
-   Disk write batching.
-   Bounded retry queues.
-   Bounded event frequency.
-   Cancellation propagation.

More connections do not always increase throughput. They can overload
the server, trigger rate limiting, increase retransmissions, or compete
with other users on the same network.

------------------------------------------------------------------------

## 16. Testing strategy

### 16.1 Unit tests

Test:

-   Segment boundary calculations.
-   Empty and very small files.
-   Unknown content length.
-   Range response parsing.
-   Content-Range validation.
-   Retry/backoff calculations.
-   Scheduler weighting.
-   State transitions.
-   Resume reconciliation.
-   Filename sanitization.

### 16.2 Integration tests

Use a controlled HTTP server that can simulate:

-   Correct `206 Partial Content`.
-   Incorrect `Content-Range`.
-   Ignored Range headers.
-   Missing Content-Length.
-   Redirects.
-   ETag changes.
-   HTTP 429 with `Retry-After`.
-   HTTP 5xx.
-   Slow responses.
-   Mid-stream disconnects.
-   Truncated bodies.

### 16.3 Multi-interface tests

Use a machine with Ethernet and Wi-Fi connected to genuinely independent
network paths where possible.

Test:

1.  Ethernet only.
2.  Wi-Fi only.
3.  Ethernet and Wi-Fi together.
4.  Disable one interface during a download.
5.  Re-enable the interface.
6.  Change local IP addresses.
7.  Use different NATs and upstream providers.
8.  Test metered-interface preferences.

Verify traffic using Windows interface counters and external network
monitoring. Do not rely solely on the application's own counters.

### 16.4 Performance comparisons

For every test, record:

-   File size.
-   Server and protocol.
-   Interface topology.
-   Single-interface throughput.
-   Multi-interface throughput.
-   Total elapsed time.
-   CPU usage.
-   Memory usage.
-   Disk throughput.
-   Retries and failures.

Compare results under equivalent server and network conditions.

------------------------------------------------------------------------

## 17. Development roadmap

### Phase 1 --- Core downloader

Deliverables:

-   Rust workspace.
-   HTTP metadata probe.
-   Range support detection.
-   Single-stream fallback.
-   Segment planner.
-   Concurrent HTTP workers.
-   Positional file writes.
-   SQLite persistence.
-   Pause and resume.
-   Basic integration tests.

**Exit criteria:** Reliably download and resume files from a controlled
range-capable server.

### Phase 2 --- Windows multi-interface support

Deliverables:

-   Adapter discovery.
-   Interface state monitoring.
-   Local IP socket binding.
-   Interface-specific worker assignment.
-   Per-interface counters.
-   Dynamic scheduler.
-   Interface failure recovery.

**Exit criteria:** Demonstrate that separate workers use separate
intended interfaces on a tested Windows machine.

### Phase 3 --- Desktop application

Deliverables:

-   Tauri 2 shell.
-   React dashboard.
-   Download queue.
-   Network manager.
-   Download details.
-   Settings.
-   History.
-   Windows installer.

**Exit criteria:** A user can add, monitor, pause, resume, and complete
downloads through the desktop UI.

### Phase 4 --- Intelligent acceleration

Deliverables:

-   Adaptive worker counts.
-   Throughput-based allocation.
-   Latency and failure scoring.
-   Hysteresis.
-   Metered connection policies.
-   Improved retry handling.
-   Performance telemetry.

**Exit criteria:** The scheduler improves or maintains throughput
without unstable interface switching or excessive retries.

### Phase 5 --- Advanced multipath

Deliverables:

-   MPTCP feasibility assessment.
-   Optional relay protocol design.
-   Cloud relay prototype.
-   Relay authentication.
-   Cost and bandwidth controls.
-   Cross-platform network backends.

**Exit criteria:** A separately tested advanced transport mode with
clear operational and cost boundaries.

------------------------------------------------------------------------

## 18. Risks and mitigations

  -----------------------------------------------------------------------
  Risk                                Mitigation
  ----------------------------------- -----------------------------------
  Origin does not support ranges      Single-stream fallback

  Origin rate-limits parallel         Adaptive concurrency and backoff
  requests                            

  Interfaces share one bottleneck     Measure actual throughput; explain
                                      topology

  Local IP binding does not select    Validate route behavior and use
  expected route                      appropriate Windows socket APIs

  Resource changes during resume      ETag/Last-Modified validation

  Interface disconnects               Requeue incomplete segments

  Disk fills up                       Monitor free space and stop safely

  Server returns malformed ranges     Validate status, headers, and byte
                                      counts

  Signed URL expires                  Surface authentication/URL refresh
                                      workflow

  Cloud relay becomes expensive       Optional relay, quotas, cost
                                      visibility

  Driver or privilege complexity      No custom driver in MVP
  -----------------------------------------------------------------------

------------------------------------------------------------------------

## 19. Product acceptance checklist

### Download functionality

-   [ ] Add HTTP and HTTPS URL.
-   [ ] Detect file metadata.
-   [ ] Detect range support.
-   [ ] Download segments concurrently.
-   [ ] Fall back to single stream.
-   [ ] Pause and resume.
-   [ ] Cancel and retry.
-   [ ] Recover after application restart.
-   [ ] Verify segment lengths.
-   [ ] Finalize file safely.

### Networking

-   [ ] Discover Ethernet.
-   [ ] Discover Wi-Fi.
-   [ ] Discover USB tethering where exposed as a network adapter.
-   [ ] Display adapter state and IP addresses.
-   [ ] Enable/disable adapters for HyperLoad scheduling.
-   [ ] Bind workers to selected local addresses.
-   [ ] Display per-interface throughput.
-   [ ] Reassign failed work after interface loss.
-   [ ] Avoid unstable allocation changes.

### Desktop experience

-   [ ] Dashboard.
-   [ ] Download queue.
-   [ ] Network manager.
-   [ ] Download details.
-   [ ] Speed monitor.
-   [ ] Settings.
-   [ ] History.
-   [ ] Windows installer.
-   [ ] Clear error messages.

### Security and reliability

-   [ ] TLS validation enabled.
-   [ ] Redirects validated.
-   [ ] Private and metadata destinations blocked by default.
-   [ ] Filesystem paths sanitized.
-   [ ] Credentials stored securely.
-   [ ] Secrets redacted from logs.
-   [ ] No automatic execution of downloaded files.
-   [ ] Crash recovery tested.
-   [ ] Disk-full behavior tested.

------------------------------------------------------------------------

## 20. Technical references

Use primary documentation and standards as implementation references.

1.  **RFC 9110 --- HTTP Semantics:**
    https://www.rfc-editor.org/rfc/rfc9110\
    HTTP range requests, partial responses, validators, and conditional
    requests.

2.  **RFC 8684 --- Multipath TCP:**
    https://www.rfc-editor.org/rfc/rfc8684\
    Multipath TCP protocol specification.

3.  **Microsoft --- GetAdaptersAddresses:**
    https://learn.microsoft.com/windows/win32/api/iphlpapi/nf-iphlpapi-getadaptersaddresses\
    Windows adapter discovery.

4.  **Microsoft --- GetIfTable2:**
    https://learn.microsoft.com/windows/win32/api/netioapi/nf-netioapi-getiftable2\
    Interface statistics.

5.  **Microsoft --- NotifyIpInterfaceChange:**
    https://learn.microsoft.com/windows/win32/api/netioapi/nf-netioapi-notifyipinterfacechange\
    Interface change notifications.

6.  **Microsoft --- GetBestRoute2:**
    https://learn.microsoft.com/windows/win32/api/netioapi/nf-netioapi-getbestroute2\
    Route lookup.

7.  **Tauri documentation:** https://v2.tauri.app/\
    Desktop application framework.

8.  **Tokio documentation:** https://tokio.rs/\
    Rust asynchronous runtime.

9.  **Rust documentation:** https://www.rust-lang.org/\
    Rust language and tooling.

10. **SQLite documentation:** https://www.sqlite.org/docs.html\
    Local database.

------------------------------------------------------------------------

## 21. Final architectural recommendation

Build HyperLoad in this order:

1.  A reliable Rust HTTP downloader with range support.
2.  A Windows network-interface manager.
3.  Socket binding and interface-aware workers.
4.  An adaptive segment scheduler.
5.  A Tauri + React desktop UI.
6.  Recovery, integrity, and security hardening.
7.  Optional advanced multipath or cloud relay support.

The central architectural principle is:

**Keep the download engine independent of the UI, keep the scheduler
independent of the operating system, and isolate platform-specific
interface binding behind a networking abstraction.**

This provides a practical Windows-first product while preserving a path
to Linux, macOS, MPTCP experimentation, and optional relay-based
bonding.

The MVP should prove one thing above all: when two genuinely independent
network paths are available and the origin supports parallel range
requests, HyperLoad can use both paths for one file download, measure
the contribution of each path, and recover cleanly when either path
fails.
