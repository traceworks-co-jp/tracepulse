# TracePulse

> Portable, single-binary network monitoring with an embedded Web UI.

[![CI](https://github.com/traceworks-co-jp/trace-pulse/actions/workflows/ci.yml/badge.svg)](https://github.com/traceworks-co-jp/trace-pulse/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE-APACHE)

TracePulse is a Rust-powered network device monitoring tool for SNMP health
monitoring, anomaly detection, flow analytics, discovery, and topology
mapping. It ships as one portable binary with an embedded SQLite database and
a browser-based Web UI.

- [Quick Start](#quick-start)
- [Screenshots](#screenshots)
- [Key Features](#key-features)
- [Architecture](#architecture)
- [Contributing](CONTRIBUTING.md)
- [English Documentation](#english)
- [日本語ドキュメント](#日本語)

---

## Quick Start

### Docker (Linux amd64 / arm64)

```bash
docker run -d --name tracepulse -p 8080:8080 -v tracepulse-data:/data ghcr.io/traceworks-co-jp/tracepulse:latest
```

Open <http://localhost:8080>. Docker selects the image for your platform,
including Raspberry Pi 4/5 with a 64-bit OS and Apple Silicon with Docker Desktop.
The named volume keeps the SQLite database and configuration across container
recreation. See [Docker Deployment](#docker-deployment) for networking and security.

### Native Binary

Download the archive for your platform from the [latest release](https://github.com/traceworks-co-jp/trace-pulse/releases/latest), extract it, and run one of the following commands:

```bash
# Embedded Web UI
./tracepulse --web
```

On Windows, use `tracepulse.exe --web`.
Web UI mode is available at `http://localhost:8080` after startup.

### Windows

Download from the [latest release](https://github.com/traceworks-co-jp/tracepulse/releases/latest):

- **Recommended — Setup:** run `TracePulse-Community-Setup-v<VERSION>-x64.exe`
  as an administrator. It installs an automatically started Windows service.
  Settings, `data.db`, and `secret.key` remain in `%ProgramData%\TracePulse`
  after uninstall. The optional firewall task permits the default NetFlow,
  IPFIX and sFlow UDP ports (2055, 4739 and 6343); configure firewall rules
  separately if those ports are changed.
- **Alternative — Portable:** extract `TracePulse-Community-Portable-v<VERSION>-x64.zip`
  to a writable folder and run `start-portable.bat`. No service is registered;
  data is stored in its `data` folder. Press Ctrl+C to stop.

Open <http://127.0.0.1:8080> (or the configured Web port). Community has no
login and listens on loopback by default; do not expose its Web UI to untrusted
networks. Enterprise and legacy TracePulse services must be stopped before
installing; the installer stops its own Community service for upgrades.

Setup executables may be unsigned even when the application binary is signed.
Windows SmartScreen may show a warning: verify the download against
`SHA256SUMS.txt` obtained from a trusted release channel first, then choose
**More info → Run anyway** only if you trust the publisher. For example:

```powershell
Get-FileHash .\TracePulse-Community-Setup-v<VERSION>-x64.exe -Algorithm SHA256
```

Compare the hash with the matching line in `SHA256SUMS.txt`. A checksum from
the same compromised source does not establish authenticity.

For a manual Enterprise migration, stop Community and Enterprise, back up
the entire Community data directory, and use a **fresh** Enterprise data
directory (`%ProgramData%\TracePulse Enterprise`). Copy the Community data
files together, including `config.toml`, `data.db`, any SQLite WAL/SHM files,
`secret.key`, and `custom_templates`, before starting Enterprise. Never
overwrite an existing Enterprise database, configuration, or key; resolve
conflicts with a backup and an explicit migration plan. If
`TRACEPULSE_MASTER_KEY` was used, the same key must be available to Enterprise.
Automatic migration is not performed.

To build both packages locally with Rust, the MSVC toolchain and Inno Setup 7:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1
```

Output is written to `dist\windows`, including `SHA256SUMS.txt`.

#### Windows（日本語）

推奨の Setup 版は管理者として実行し、自動起動する Windows サービスを
登録します。設定と監視データは `%ProgramData%\TracePulse` に保存され、
アンインストール後も保持されます。Portable ZIP 版は書き込み可能な
フォルダーに展開し、`start-portable.bat` で起動、Ctrl+C で終了します。
Web UI は既定で <http://127.0.0.1:8080>、パスワード認証なしのローカル
専用です。Enterprise と旧サービスの稼働中はセットアップを中止します。

SmartScreen の警告時は信頼できる配布元の `SHA256SUMS.txt` と上記の
`Get-FileHash` の結果を照合し、発行元を信頼できる場合に限り
「詳細情報」→「実行」を選択してください。チェックサム単独では
配布元の真正性を保証できません。Enterprise への移行は自動ではなく、
停止・バックアップ後、空の Enterprise データ領域へ設定・DB・暗号鍵を
まとめて移す必要があります。既存の Enterprise データは上書きしないでください。

## Screenshots

### Web UI Dashboard

![TracePulse Web UI dashboard](docs/assets/tracepulse-web.png)

### Topology Discovery & Mapping

<video controls preload="metadata" width="100%">
  <source src="https://raw.githubusercontent.com/traceworks-co-jp/tracepulse/main/docs/assets/videos/TopologyDiscovery%26Mapping.mp4" type="video/mp4">
  Your browser does not support embedded videos.
</video>

[Open the topology discovery video](docs/assets/videos/TopologyDiscovery%26Mapping.mp4)

### Device Details, Error Breakdown & Active Diagnostics

<video controls preload="metadata" width="100%">
  <source src="https://raw.githubusercontent.com/traceworks-co-jp/tracepulse/main/docs/assets/videos/DeviceDetails_ErrorBreakdown%26ActiveDiagnostics.mp4" type="video/mp4">
  Your browser does not support embedded videos.
</video>

[Open the device details and diagnostics video](docs/assets/videos/DeviceDetails_ErrorBreakdown%26ActiveDiagnostics.mp4)

## Key Features

- **Single Binary & Portable Execution**
  - Self-contained execution with SQLite (`data.db`) and configuration (`config.toml`). Portable across folders or USB drives without external database installation.
- **Embedded WebGUI**
  - Web dashboard featuring multi-device monitoring, real-time charts for bandwidth, error counters, and CPU/memory utilization, as well as auto-generated topology maps via LLDP/CDP.
- **Template-Driven Multi-Vendor Support**
  - RFC-standard defaults and Cisco, Yamaha RT, Juniper, Fortinet FortiGate, MikroTik RouterOS, Arista EOS, Palo Alto PAN-OS, Ubiquiti, HPE ProCurve AOS-S, Aruba AOS-CX, and Allied Telesis numeric-OID templates are embedded in the binary. Add or override vendor definitions under `custom_templates/`; raw MIB files are never parsed. **Settings → SNMP Settings** (`/settings/snmp`) combines connection credentials and monitoring definitions, with independent save buttons. The visual editor provides English/Japanese network-oriented labels, SQLite persistence, version-conflict checks, live application, profile reset, and TOML import/export without credentials. Diagnostics displays results without the editor in between. See [SNMP template specification](docs/design/03-snmp-collection.md#gui-managed-definitions-sqlite).
- **Network Discovery & Topology Detection**
  - Parallel CIDR host scanning and automated neighbor port discovery via LLDP and CDP.
- **Per-Device SNMP Credentials**
  - SNMPv2c and SNMPv3 credentials with per-field device-to-global fallback, encrypted storage, masked forms, and bulk credential replacement. Configure global defaults in Settings and individual overrides during manual registration or from device actions. See [credential behavior and security](docs/design/03-snmp-collection.md#デバイス別snmp認証と継承).
- **Health Scoring & Anomaly Detection**
  - Real-time detection of L1/L2 errors, discards, late collisions (duplex mismatch), traffic spikes, and automated health score calculation.

---

## Architecture

This repository is the public TracePulse Core. It owns the monitoring runtime,
the generic Web UI host, and the `WebExtensionProvider` integration contract.
It contains no Enterprise-only analytics routes, pages, or frontend assets.
Community includes built-in outbound notifications; other licensed Enterprise
features are implemented separately by TracePulse Enterprise, which registers
its own extension provider at startup.

---

## Notifications

Community includes outbound alert delivery to Slack, Teams, Syslog, generic
Webhooks, and SMTP. Configure destinations and send test notifications from
Settings. Notification channels are disabled until configured.

---

## System Requirements

- **OS**: Verified on Windows 11 and Ubuntu 26.04. TracePulse also builds for macOS (see the `cfg(target_os = "macos")` branches in `src/web/server.rs`), but macOS has not yet been verified by the maintainers.
- **Architecture**: x86_64; Docker images also support Linux arm64 (64-bit Raspberry Pi and Apple Silicon via Docker Desktop).
- **Network access**: SNMP reachability (UDP/161, v1/v2c/v3) to monitored devices, and optionally UDP 2055/4739/6343 if NetFlow/IPFIX/sFlow ingestion is used.
- No external database or additional runtime is required; TracePulse ships as a single portable binary with an embedded SQLite database.

## Supported Devices

### Supported vendors (OID templates)

TracePulse bundles RFC-standard monitoring plus numeric-OID templates for [Cisco](templates/cisco.toml), [Yamaha RT](templates/yamaha.toml), [Juniper](templates/juniper.toml), [Fortinet FortiGate](templates/fortinet.toml), [MikroTik RouterOS](templates/mikrotik.toml), [Arista EOS](templates/arista.toml), [Palo Alto PAN-OS](templates/paloalto.toml), [Ubiquiti](templates/ubiquiti.toml), [HPE ProCurve AOS-S](templates/hp_aos_s.toml), [Aruba AOS-CX](templates/aruba_cx.toml), and [Allied Telesis](templates/allied_telesis.toml) in the binary, release archives, and Docker image. Templates are automatically selected by sysObjectID. Place legally obtained additional TOML templates in `TRACEPULSE_DATA_DIR/custom_templates` (beside the executable when the variable is unset), then restart. A custom template with the same selector replaces its bundled vendor definition; a more specific selector takes precedence.

Devices without a dedicated template can still be monitored through the `generic.toml` template, which relies on standard MIBs (IF-MIB, HOST-RESOURCES-MIB, ENTITY-MIB, etc.).

> TracePulse uses RFC-compliant baseline monitoring and automatically selects bundled vendor templates for recognized devices. When using proprietary vendor OIDs or third-party templates, please ensure compliance with your respective hardware vendor's EULA and support agreements. TraceWorks Co., Ltd. assumes no liability for unauthorized access to proprietary vendor metrics.

See the [template schema, OID sources, Docker mount example, and migration guide](docs/design/03-snmp-collection.md). Vendor metric collection is defined in TOML, not hard-coded probes; LLDP/CDP topology discovery is retained separately. The new vendor definitions are tested with mock SNMP agents, not certified across physical device models.

Port-level optical Tx/Rx power is available through the Juniper DOM and compatible
Cisco ENTITY sensor templates. Unsupported ports display N/A; readings at or below
-20 dBm have a visual warning only. See the [DOM/DDM schema and limitations](docs/design/03-snmp-collection.md#optical-transceiver-power-dom--ddm)
for units, ifIndex mapping, Cisco compatibility, and per-lane exclusions.

### Verified hardware

- Cisco Catalyst 2960X series (verified on real hardware by the maintainers)

Devices outside this list are expected to work as long as they expose the relevant SNMP MIBs, but they have not been verified on real hardware. Verification reports from users are welcome via GitHub Discussions/Issues.

## Getting Started

### 1. First launch

1. Download the archive for your platform from the [latest release](https://github.com/traceworks-co-jp/trace-pulse/releases/latest), then extract it. RFC templates are embedded; `config.toml`, `data.db`, and optional `custom_templates/` live in the data directory (beside the executable by default).
2. Edit `config.toml`, at minimum `[snmp] default_community` and `[polling] interval_seconds`.
3. Start the Web UI:

   ```bash
   ./tracepulse --web
   ```

### 2. Register devices

- **Discovery (recommended)**: In the WebGUI, open the Device Discovery page. Specify a CIDR (e.g. `192.168.1.0/24`) and register the devices that respond over SNMP.
- **Manual registration**: Register a single device by IP address, SNMP community, and device type.
- **Bulk import**: Add `[[devices]]` entries to a TOML file, or import from CSV.

### 3. Confirm monitoring is working

1. After registration, the device appears in the device list and polling starts at the configured interval.
2. Over 1-2 polling cycles, confirm that interface status, In/Out errors, discards, and bandwidth utilization are updating.
3. Adjust thresholds under `[alert]` in `config.toml` as needed.

See [docs/guide/user-operation-flow.md](docs/guide/user-operation-flow.md) for a more detailed walkthrough.

---

## How to Run

### WebGUI Mode
Start the embedded web server and access via web browser:

```bash
cargo run -- --web
# Or:
./tracepulse --web
```
After launching, open `http://localhost:8080` in your web browser.

To use another port, run `./tracepulse --web --port 9090` (or `--port=9090`), then open `http://127.0.0.1:9090`. For a persistent default, add `[web]` with `port = 9090` to `config.toml` beside the executable. Priority: `--port` > `[web] port` > 8080. Ports must be integers from 1 to 65535. A command-line override applies only to that launch; it does not rewrite the configuration file. The listener defaults to local-only (`127.0.0.1`); `TRACEPULSE_WEB_HOST` overrides the bind address.

## Docker Deployment

Run the bundled [docker-compose.yml](docker-compose.yml) with:

```bash
docker compose up -d
```

Images are published to `ghcr.io/traceworks-co-jp/tracepulse` for `linux/amd64`
and `linux/arm64`. Use `:latest` for the most recently published `v*` tag or pin
a release such as `:v0.1.0`. The image contains only the runtime with embedded RFC
templates, service definitions, licenses, and a default configuration; Node.js
and the Rust toolchain are not shipped.

### Storage and Configuration

| Path / variable | Container default | Purpose |
| --- | --- | --- |
| `TRACEPULSE_DATA_DIR` | `/data` | Writable directory for `data.db`, SQLite sidecars, `config.toml`, and `secret.key` |
| `TRACEPULSE_WEB_HOST` | `0.0.0.0` | Web UI bind address inside the container |
| `TRACEPULSE_MASTER_KEY` | Unset | Optional 256-bit master key, encoded as 64 hex characters or standard padded Base64 |
| `/data/secret.key` | Created automatically | Raw 32-byte master key when the environment override is absent; Unix mode `0600` |
| `/data/custom_templates` | User TOML templates | Optional directory mount; loaded in addition to embedded RFC defaults at startup |
| `/opt/tracepulse/config/services.toml` | Bundled service definitions | Optional file mount for custom service names |

On first container startup, a default `config.toml` is copied into the data
directory only if no configuration exists. Later starts preserve it, including
changes saved from the Web UI. Both database and configuration are persisted by
the single `/data` volume. To supply your own configuration, place it in a
writable host data directory and mount that directory at `/data` instead of the
named volume. Do not bind-mount `config.toml` alone: migration and settings saves
atomically replace the file, which a single-file bind mount does not allow.
Restart the container after manually editing the configuration.
Keep `[web] port = 8080` when using the
default port mapping, or update the mapping to match your configured port.
Initial startup upgrades plaintext SNMP communities in the database and
configuration to encrypted envelopes; see [Credential protection](#credential-protection)
before upgrading, restoring a backup, or changing the master key.
Without these environment variables, native binaries retain their existing
executable-adjacent storage and loopback-only Web UI defaults.

### Networking and Security

The quick-start command publishes port 8080 on all host interfaces. The
Community Web UI has no authentication: use a trusted LAN only, restrict access
with a firewall, and never expose it directly to the Internet. For local-only
access, replace `-p 8080:8080` with `-p 127.0.0.1:8080:8080`.

Bridge networking normally permits outbound SNMP (UDP/161) and Ping. On native
Linux, host networking is recommended for direct LAN discovery and monitoring:
replace the port mapping with `--network host`, or enable `network_mode: host`
and remove `ports` in Compose. Docker Desktop requires supported, explicitly
enabled host networking; otherwise use bridge networking and explicit target
CIDRs. The image uses Docker's default root user for writable mounted storage
and ICMP sockets. Compose drops all capabilities except `NET_RAW`, needed for
Ping/traceroute; do not use `--privileged`. Hardened `docker run` deployments can
also use `--cap-drop ALL --cap-add NET_RAW`.

For flow ingestion with bridge networking, additionally publish the configured
UDP ports (defaults: `2055:2055/udp`, `4739:4739/udp`, `6343:6343/udp`); examples
are included in Compose. Do not publish UDP/161: TracePulse sends SNMP requests
to monitored devices, rather than acting as an SNMP agent.

### Build and Publish

```bash
docker build -t tracepulse:local .
```

[.github/workflows/docker-publish.yml](.github/workflows/docker-publish.yml)
builds and smoke-tests the image on relevant pull requests and manual runs.
Pushing a `v*` tag also builds both architectures with Buildx/QEMU and publishes
the exact version tag (including `v`) and `latest` to GHCR. This is independent
of the native-binary release workflow and uses the repository's `GITHUB_TOKEN`
with `packages: write`; no separate registry account or PAT is required.

Maintainers: after the first successful publication, open the `tracepulse`
package's settings on GitHub and change its visibility to **Public** so the
quick-start command can pull anonymously. If organization policy restricts
package creation or Actions access, allow this repository to publish first.
The workflow's OCI source label links the package to its source repository.

---

## Flow Analytics Scope

- The protocol-share and Top Talkers views use decoded NetFlow v5/v9, IPFIX, and sFlow v5 records. Default ports are UDP 2055, 4739, and 6343; they can be overridden under `[flow]` in `config.toml`.
- The WebGUI Device Detail page shows Traffic & Protocols after flow data is received. Once shown, its window controls remain available even if the selected period has no data; retrieval errors are displayed separately.
- NetFlow v9 and IPFIX require a Template FlowSet before data records can be analyzed. Templates are scoped to the exporter and Observation Domain/Source ID, expire after 30 minutes, and are capped at 256 entries per scope.
- Enterprise-bit fields, including RFC 5103 reverse counters, are skipped and are not included in flow analytics.
- sFlow v5 Flow Samples and Expanded Flow Samples decode Ethernet/VLAN, IPv4/IPv6, and TCP/UDP/ICMP headers. Sampling-rate correction is applied before persistence.
- Flow data is retained as raw records for five minutes and as one-minute protocol rollups for 24 hours. Values remain estimates when the exporter does not provide sampling metadata.
- Packet corruption, drops, and communication failures are monitored per port through SNMP IF-MIB counters, including `ifInErrors`, `ifOutErrors`, `ifInDiscards`, and `ifOutDiscards`.

---

## WebGUI Operations Guide

1. **Dashboard**
   - System-wide health summary cards (Online, Warning, Offline, Total, Error Spikes).
   - Registered device list with status indicators and recent alert stream.
2. **Device Detail**
   - Real-time Sparkline charts for Bandwidth Utilization (%), Error/Discard counters, CPU/Memory Utilization (%).
  - Choose a shared monitoring graph period: last 1 hour, 6 hours, 24 hours, 7 days, or a custom start/end in local time (up to 31 days). Available data depends on retention; long histories are sampled to at most 600 points per series. The interface status table continues to show current values.
   - Diagnostic status badges per port (e.g., Duplex Mismatch, Congestion, L1 Error).
   - Hardware environmental status (Temperature °C, Fan RPM, Power Supply status).
  - Interface counter details show the latest polling deltas for In/Out Errors, In/Out Discards, and Late Collisions, plus EtherLike-MIB FCS/CRC, Alignment, Oversized Frame, and MAC Receive breakdowns. The detail popover flips upward near the bottom rows to avoid clipping.


3. **Device Discovery & Topology Map**
  - Use the CIDR Range and Scan controls to find SNMP-responsive devices for registration.
  - Scans do not automatically register devices. Register a device from its result row, or select multiple rows for bulk registration. Confirmed registrations and existing devices immediately become non-selectable Registered rows; failed rows retain a retryable button and a localized error.
  - Enter a Seed Device IP and select Draw Topology to generate an LLDP/CDP topology map independently of a CIDR scan.
4. **Settings & Diagnostics**
   - Configure polling intervals, alert thresholds, and retention periods.
   - Real-time probe tool for sysObjectID, vendor OIDs, and candidates.

---

### Device aliases, tags, and sequential naming

Device detail pages provide **Edit alias and tags**. Display names and tags support
Unicode (including Japanese); an empty alias falls back to the original SNMP
hostname (`sysName`), then the IP address. Tags can be added with Enter or **Add
tag**, and removed individually. These fields do not change the device's
hostname, IP, SNMP community, or monitoring configuration.

On the dashboard, search incrementally across aliases, original hostnames, IPs,
and tags. Select devices with the row checkboxes, then choose **Bulk rename**.
Enter a prefix, start number (default `1`), minimum zero-padding width, and
optional suffix. **Preview** shows the exact IP-to-name mapping before **Apply
names** saves every name atomically. Changing an input requires a fresh preview.
Selection survives filtering and sorting; the header checkbox selects or clears
only the visible devices. `selection_order` preserves the order in which devices
were checked; `ip_asc` sorts addresses numerically (IPv4 before IPv6).

Metadata is preserved by discovery and polling updates. Existing databases
migrate automatically at startup.

API endpoints (subject to the same authorization/CSRF rules as other mutations):

- `POST /api/device/{ip}/metadata` replaces metadata, for example
  `{"display_name":"大阪支店SW-01","tags":["大阪","Core"]}`. Use `null` or an
  empty display name and `[]` to clear the fields.
- `POST /api/devices/bulk-rename/preview` validates without modifying the DB.
- `POST /api/devices/bulk-rename` applies the same request atomically:

  ```json
  {
    "device_ids": [2, 1],
    "prefix": "大阪支店SW-",
    "start_number": 1,
    "padding": 2,
    "suffix": "",
    "sort_by": "ip_asc"
  }
  ```

Both bulk endpoints return `{"ok":true,"devices":[...]}`, with one
`{"id":2,"ip":"192.0.2.2","display_name":"大阪支店SW-01"}` entry per selected device.
Single-device edits return `{"ok":true,"devices":null}`. Invalid requests return
HTTP 400 with an `error`; persistence errors return HTTP 500. Device list/detail
responses include numeric `id`, nullable `display_name`, and `tags`, while `name`
remains the original hostname and the detail endpoint's legacy `device_id`
remains the IP string.

Limits: aliases/generated names are at most 512 Unicode characters without
control characters; at most 64 tags of 1–64 characters each. Alias/tag outer
whitespace is trimmed; tags are deduplicated case-sensitively. Bulk requests
accept 1–1,000 distinct existing IDs, padding `0`–`10`, and unsigned 32-bit
sequence numbers (overflow is rejected). Padding never truncates larger numbers.
Aliases need not be unique.

## Credential protection

TracePulse encrypts **only `devices.community` and the persisted
`[snmp].default_community` setting**. CPU, memory, interface counters, optical
power, flow records, and other monitoring history remain ordinary SQLite values.
No SQLCipher or OpenSSL is used.

Each value has its own random 256-bit data key. ChaCha20-Poly1305 encrypts the
value and wraps that data key with the master key, using separate random 12-byte
nonces and authentication tags. Stored TEXT values start with `tpenc:v1:`.
Authenticated context binds device secrets to their IP/column and separates
configuration secrets. Copying an encrypted value to another device is rejected.
Plaintext is recovered only in application memory for SNMP use. SNMP v1/v2c
itself still transmits communities in plaintext on the network.

### Keys and recovery

- By default, first startup atomically creates `secret.key` beside `data.db`
  and `config.toml` in the data directory. It contains **32 raw bytes**, not hex.
  Unix files must have mode `0600`; generated Windows files have an owner-only
  protected DACL. Keys and temporary configuration files are written with
  restrictive permissions before secret bytes are written.
- `TRACEPULSE_MASTER_KEY` takes precedence over the file. Supply exactly 32 bytes
  encoded as 64 hex characters or standard padded Base64, ideally via a
  container/Kubernetes secret manager. Invalid or empty overrides fail startup;
  they never fall back to the file. An environment override does not generate a
  replacement key file.
- **Keep a recoverable copy of the correct master key separately from DB/config
  backups.** Restoring a database or encrypted config requires that same key.
  Losing it makes credentials unrecoverable. Missing, malformed, incorrect keys
  or tampered envelopes stop startup rather than returning ciphertext as a
  community or resetting credentials. Even an empty initialized database keeps
  an authenticated key-verification envelope.
- Do not simply replace the key or change the environment variable for existing
  encrypted data: automatic key rotation is not implemented. To switch from a
  file to the environment override, encode the **existing file's bytes**, not a
  new random value. Keep all processes on the same key. Moving a DB/config to
  another directory requires moving its key or configuring the matching override.

### Upgrade and UI behavior

Stop other TracePulse instances before the first upgrade. Database credential
migration is transactional and authenticates existing envelopes. Once plaintext
values are converted, a one-time SQLite `VACUUM` and WAL truncate checkpoint
remove old plaintext from active database pages/sidecars. This requires free
disk space and exclusive access; a durable cleanup marker makes interrupted
cleanup retry on the next startup. Normal metric INSERTs do not call encryption
or decryption and do not run this cleanup. The configuration file is atomically
rewritten, preserving unrecognized TOML sections (formatting/comments may change).
Old backups, filesystem snapshots, and deleted filesystem blocks are **not**
securely erased by this migration; protect or retire those separately.

The dashboard supports column filters for IP, display name, sysName, tags, status,
and health score. Device name (alias with hostname/IP fallback), original hostname,
and tags are displayed in separate sortable columns.
Use **Add condition** to combine conditions with AND; the
existing text search is also applied. Text comparisons are case-insensitive,
tags are compared individually, and blank filter values are ignored. Health
score comparisons accept numbers from 0 to 100 and exclude devices without a
measurement. **Clear conditions** removes column filters, not the text search.
Filters remain active during automatic refresh; they do not clear selected devices.
Use **Bulk actions** for selected devices to add tags, set/change display names
(with sequential numbering and preview), or unregister devices. Tagging appends
unique tags without replacing existing tags or aliases. Unregistering requires
confirmation of the target list and removes the devices' monitoring history.
Bulk tagging and unregistering are transactional: an error rolls back the entire
operation. Selection includes checked devices hidden by the current filters;
review the target list before confirming.
Each device row also has an **Actions** button with the same choices, scoped
only to that device regardless of checkbox selection. Row-level name changes
open the direct alias/tag editor instead of sequential bulk naming.

The dashboard device list omits the community column. Device APIs return
`community: "********"` and/or `community_configured`, never
the stored plaintext or envelope. Settings return an empty secret field plus a
configured flag; blank updates retain the existing secret. Type a new community
to replace it. Password inputs mask typed values. Discovery, manual registration,
and setup-guide community inputs include an eye button to show or hide the typed
value; they are hidden by default. SNMP diagnostic credentials are sent in POST
bodies rather than query strings. Discovery results no longer
echo communities; the browser retains the typed secret in memory for that scan's
registrations, not in result HTML attributes. Generic device/config serialization omits secrets, and Debug
representations redact them.

This is encryption at rest, **not authentication or protection from a compromised
running host**. An attacker with both the DB and key, or process-memory access,
can decrypt credentials. A full `/data` backup includes the default key unless
you separate it; prefer externally managed keys for DB-backup separation. Keep
the data directory private, use TLS at your reverse proxy, and do not log HTTP
request bodies or secret-bearing environment variables. Community edition still
has no WebGUI login. `credentials`/`users` tables and SNMP v3 are not implemented;
the reusable Argon2id hash/verify helpers are groundwork, not a new login system.

Embedding integrations must handle the now-fallible `Repository::new` and
`AppState::new` constructors so key or migration errors propagate instead of
being ignored.

## Configuration & File Structure

Configuration files and database are created and referenced in the same directory as the executable:

- `tracepulse` (Executable)
- `config.toml` (Configuration File)
- `data.db` (SQLite Database)
- `custom_templates/*.toml` (Optional user-supplied numeric OID templates)

### Example `config.toml`:

```toml
[polling]
interval_seconds = 30

[display]
timezone = "utc"
language = "en" # use "ja" for Japanese UI labels

[snmp]
default_community = "public"

[flow]
bind_addr = "0.0.0.0"
netflow_port = 2055
ipfix_port = 4739
sflow_port = 6343

[alert]
spike_threshold = 10
health_warning_threshold = 80
health_critical_threshold = 60
cpu = { warning = 80.0, critical = 90.0 }
memory = { warning = 80.0, critical = 90.0 }
bandwidth = { warning = 80.0, critical = 90.0 }
error_rate = { warning = 5.0, critical = 10.0 }

[retention]
history_days = 7
```

Metric thresholds are percentages: alerts fire at or above Warning / Critical, independently for each metric. Health score thresholds control the dashboard indicator only. Repeated alerts are suppressed until severity changes or the metric recovers. Error rate uses polling deltas: errors / (successful packets + errors) x 100; the first sample, idle intervals, and counter resets are not evaluated. CPU or memory values that cannot be collected are not treated as zero for alerting or health display.

Legacy `error_rate_threshold` fractions migrate to an error-rate Warning percentage on load, with Critical set to twice Warning (capped at 100%). Invalid legacy pairs use the 5% / 10% defaults.

---

## License

This project is licensed under the Apache License, Version 2.0. See
[LICENSE-APACHE](LICENSE-APACHE) or read the
[full license text](http://www.apache.org/licenses/LICENSE-2.0).
Use of the TracePulse name and logos is covered by the [Trademark Policy](TRADEMARK.md).

## Disclaimer

This software and its accompanying documentation are provided "AS IS",
without warranty of any kind, whether express or implied, including warranties
of quality, fitness for a particular purpose, and non-infringement.

The developers and copyright holders assume no liability and provide no
compensation for any direct or indirect damages arising from the use of, or
inability to use, this software, including loss of data, system outages,
business interruption, or financial loss. Use this software entirely at your
own risk.

### Third-Party Licenses

TracePulse depends on and distributes software under additional open-source
licenses. The following runtime dependencies are especially relevant to
redistribution:

- Rust dependencies such as `chrono`, `serde`, `socket2`, `thiserror`, and
  `toml` are available under MIT and/or Apache-2.0 terms. Other Rust
  dependencies use MIT-compatible terms; see `Cargo.toml` and `Cargo.lock` for
  the complete dependency set and versions.
- The embedded Web UI includes Apache ECharts under the Apache License 2.0,
  with its attribution in the ECharts `NOTICE` file.
- The ECharts distribution also includes `zrender` under BSD-3-Clause and
  `tslib` under 0BSD terms.

When redistributing a TracePulse binary, retain the applicable third-party
license and attribution notices. The development-only packages used for
frontend builds and browser tests, including TypeScript, esbuild, and
Playwright, are not embedded in the release binary. See
[`THIRD_PARTY_LICENSES.html`](THIRD_PARTY_LICENSES.html) for the repository's
third-party license notice page. Native release archives also include
`THIRD_PARTY_NOTICES.txt`, generated from the Rust dependency graph using
`cargo-about`.

---

## Community Edition and Enterprise Features

The public repository provides the Community edition. Both Community and Enterprise have a system ceiling of **200 monitored nodes per instance**, rather than an edition-specific registration cap. Enterprise integrations continue to supply the licensed `max_nodes` through `WebLimits.max_devices`; the effective limit is the smaller of that value and 200. Unset limits also use the 200-node ceiling. Community CIDR discovery remains restricted to a single `/24` subnet.

Enterprise-only analytics and their bundled assets are not included in the public repository. Other licensed Enterprise features are supplied through private provider implementations using the public extension interfaces. Community's built-in Slack, Teams, Syslog, Webhook, and SMTP notifications are available without an Enterprise integration. Changing the Community edition flag alone does not provide Enterprise-only features.

Modified builds must not be represented as official TracePulse Enterprise products or use TracePulse trademarks without permission. Choose Enterprise for automated predictive monitoring, automated security management and trust scoring, automatically saved topology with last-known-good (LKG) retention during failures, status-aware highlighting/filtering, additional licensed integrations, support, and updates—not to unlock additional nodes beyond the instance ceiling.

---

<a id="日本語"></a>
# 日本語

TracePulse は、SNMP を用いてネットワーク機器の異常兆候を検知する Rust 製のポータブル監視アプリケーションです。WebGUI を備え、単一バイナリで動作します。

## 主な特徴

- **ポータブル＆単一バイナリ**
  - 内蔵 SQLite (`data.db`) と設定ファイル (`config.toml`) により、外部 DB のセットアップ不要で USB メモリや単一フォルダで持ち運び可能な構成を実現。
- **直感的な WebGUI**
  - ブラウザから複数台の監視、帯域・エラー・CPU/メモリ使用率のリアルタイムグラフ、LLDP/CDP による自動トポロジー描画が可能。
- **テンプレート駆動マルチベンダー対応**
  - RFC 標準と Cisco・Yamaha RT・Juniper の数値 OID 定義をバイナリに内蔵。`custom_templates/*.toml` でベンダー定義を追加・上書きできます。「設定 → SNMP設定」（`/settings/snmp`）に接続・認証設定と監視定義を集約し、それぞれ独立したボタンで保存します。日本語・英語の用途別ラベルによる編集、SQLiteへの定義保存、競合検出、再起動なしの反映、リセット、認証情報を含めないTOML入出力が可能です。診断画面は編集欄を挟まず結果を表示します。生 MIB の解析は行いません。[SNMP テンプレート仕様](docs/design/03-snmp-collection.md#gui-managed-definitions-sqlite)を参照してください。
- **自動探索＆トポロジー認識 (Discovery)**
  - CIDR 並列スキャンと LLDP / CDP 隣接情報取得による対向機器・対向ポートの自動マッピング。
- **障害予兆＆健全度スコアリング**
  - L1/L2 エラー、ディスカード、Late Collision (Duplex 不整合)、帯域スパイクの検知とヘルススコア自動算出。

## Notifications

Community版には、Slack、Teams、Syslog、汎用Webhook、SMTPへの標準アラート通知機能が含まれます。設定画面の`アラート・通知`タブで通知先を設定し、通知設定の保存とテスト送信を別操作で行えます。無効チャネルはカードヘッダー行だけに畳まれ、有効時に詳細フィールドを展開します。各通知チャネルは設定するまで無効です。

---

## 実行環境

- **OS**: Windows 11 および Ubuntu 26.04 で動作確認済みです。macOS 向けのビルドにも対応しています（`src/web/server.rs` の `cfg(target_os = "macos")` 分岐を参照）が、現時点ではメンテナーによる動作確認は行われていません。
- **アーキテクチャ**: x86_64。
- **ネットワーク要件**: 監視対象機器への SNMP 到達性（UDP/161、v1/v2c/v3）。NetFlow/IPFIX/sFlow を利用する場合は UDP 2055/4739/6343 の受信も必要です。
- 外部データベースや追加ランタイムは不要です。単一バイナリと内蔵 SQLite（`data.db`）で完結します。

## 対応機器

### 対応ベンダー（OID テンプレート提供）

RFC 標準に加え、[Cisco](templates/cisco.toml)・[Yamaha RT](templates/yamaha.toml)・[Juniper](templates/juniper.toml) の数値 OID テンプレートをバイナリ・配布アーカイブ・Docker イメージに公式同梱し、sysObjectID で自動選択します。追加の TOML は利用権を確認した上で `TRACEPULSE_DATA_DIR/custom_templates`（環境変数未指定時は実行ファイルと同じ場所の `custom_templates`）に配置して再起動してください。同一セレクターの BYO 定義は内蔵ベンダー定義を置き換え、より具体的なセレクターがあればそちらを優先します。今回の追加定義は模擬 SNMP エージェントで検証しており、全機種での実機動作を保証するものではありません。

専用テンプレートがない機器でも、標準 MIB（IF-MIB, HOST-RESOURCES-MIB, ENTITY-MIB 等）に対応していれば `generic.toml` テンプレートで監視できます。

### 動作検証済み機器

- Cisco Catalyst 2960X シリーズ（メンテナーが実機で動作確認済み）

上記以外の機器は、該当する SNMP MIB に対応していれば動作する見込みですが、実機での動作検証は行われていません。動作報告は GitHub Discussions / Issues 経由で歓迎します。

## 利用の始め方

### 1. 初回起動

1. [GitHub Releases の最新版](https://github.com/traceworks-co-jp/trace-pulse/releases/latest) から利用環境向けのアーカイブをダウンロードして展開します。RFC 定義はバイナリ内蔵です。`config.toml`・`data.db`・任意の `custom_templates/` はデータディレクトリ（既定は実行ファイルと同じ場所）に配置してください。
2. `config.toml` を編集します。最低限 `[snmp] default_community` と `[polling] interval_seconds` を設定してください。
3. WebGUI を起動します。

   ```bash
   ./tracepulse --web
   ```

### 2. 機器の登録

- **自動検出（推奨）**: WebGUI の Device Discovery ページで CIDR（例: `192.168.1.0/24`）を指定し、SNMP 応答のあった機器を登録します。
- **手動登録**: IP アドレス・SNMP community・種別を指定して 1 台ずつ登録します。
- **一括登録**: TOML の `[[devices]]` または CSV からまとめて読み込みます。

### 3. 監視できていることの確認

1. 登録後、機器一覧に追加され、設定した間隔でポーリングが開始されます。
2. 1〜2 ポーリングサイクル観測し、インターフェース状態・In/Out エラー・ディスカード・帯域利用率が更新されることを確認します。
3. 必要に応じて `config.toml` の `[alert]` でしきい値を調整します。

より詳細な手順は [docs/guide/user-operation-flow.md](docs/guide/user-operation-flow.md) を参照してください。

---

## 実行方法

### WebGUI モード
内蔵 Web サーバーを起動し、ブラウザから確認できます。

```bash
cargo run -- --web
# または:
./tracepulse --web
```
起動後、ブラウザで `http://localhost:8080` へアクセスしてください。

別のポートを使う場合は `./tracepulse --web --port 9090`（または `--port=9090`）で起動し、`http://127.0.0.1:9090` へアクセスします。常用するポートは、実行ファイルと同じディレクトリの `config.toml` に `[web]` と `port = 9090` を設定します。優先順位は `--port` > `[web] port` > 8080、有効範囲は1〜65535の整数です。起動引数の指定はその起動中のみ有効で、設定ファイルを書き換えません。待受アドレスは従来どおり `127.0.0.1`（ローカルのみ）です。

---

## フロー分析の対象範囲

- プロトコル別通信シェアと Top Talkers は、NetFlow v5/v9、IPFIX、sFlow v5 のデコード結果を対象とします。既定ポートは UDP 2055/4739/6343 で、`config.toml` の `[flow]` で変更できます。
- WebGUI のデバイス詳細では、少なくとも1件のフローレコードを受信するまで「トラフィックとプロトコル」を表示しません。フローデータを送信しない環境では空の分析パネルは表示されません。
- NetFlow v9/IPFIX は Template FlowSet 受信後に解析します。テンプレートは送信元・Observation Domain/Source ID ごとに管理し、30分で期限切れ、スコープごとに最大256件です。
- RFC 5103 の逆方向カウンターを含む Enterprise bit 付きフィールドはスキップし、フロー分析には含めません。
- sFlow v5はFlow Sample/Expanded Flow SampleのEthernet/VLAN、IPv4/IPv6、TCP/UDP/ICMPヘッダーを解析し、サンプリング率を補正して保存します。
- フローデータはrawを5分、1分rollupを24時間保持します。サンプリング情報がない場合は補正なしの概算値です。
- パケット破損・破棄・通信エラーは、`ifInErrors`、`ifOutErrors`、`ifInDiscards`、`ifOutDiscards` など、SNMP IF-MIB のポート単位カウンタで監視します。

---

## WebGUI モード操作方法

1. **Dashboard (ダッシュボード)**
   - システム全体の健全度サマリ (Online / Warning / Offline / Total / Error Spikes)
   - 登録機器一覧、障害・スパイク発生インジケーター、アラートログ
2. **Device Detail (デバイス詳細)**
   - 帯域利用率 (%)、エラー / ディスカードカウンタ、CPU / メモリ使用率 (%) のリアルタイム Sparkline グラフ
  - 監視グラフ共通の表示期間を直近1時間・6時間・24時間・7日、または開始／終了日時（ローカル時刻、最大31日間）から選択できます。履歴の保存期間によって表示可能なデータは異なり、長い履歴は各系列最大600点に間引きます。インターフェース状態表は現在値を維持します。
   - ポート単位の健康状態・診断バッジ (Duplex Mismatch, Congestion, L1 Error 等)
   - ハードウェア環境センサー (温度 °C、ファン rpm、電源ステータス)
    - インターフェース表のエラー項目から、直近ポーリング差分（入力/出力エラー、入力/出力ディスカード、Late Collision）と、EtherLike-MIBのFCS/CRC、アライメント、フレーム超過、MAC受信エラーの内訳を確認可能。最下行付近ではポップオーバーを上向きに表示し、画面外へのクリップを防止。


3. **Device Discovery (デバイス探索)**
  - 「CIDR 範囲」と「スキャン」で SNMP 応答のある機器を検出して登録
  - スキャンでは自動登録しません。結果行の「登録」で1台ずつ、またはチェックした複数台を一括登録できます。登録成功・重複確認済みの行は即座に「登録済み」となり選択対象から外れます。失敗した行はエラーを表示し、再試行できます。
  - 「シード機器 IP」を入力し「トポロジー描画」を選択すると、CIDR スキャンを実行せずに LLDP / CDP 隣接関係のトポロジーマップを生成
4. **Settings & Diagnostics (設定・診断)**
   - ポーリング間隔、アラート閾値の設定
   - ベンダー OID プリセット・候補のリアルタイム試行プローブ

---

## 設定ファイル & 構成

実行ファイルと同じディレクトリに設定ファイルおよび DB が自動生成・参照されます。

- `tracepulse` (実行バイナリ)
- `config.toml` (設定ファイル)
- `data.db` (SQLite データベース)
- `custom_templates/*.toml` (任意のユーザー独自数値 OID テンプレート)

### `config.toml` 設定例:

```toml
[polling]
interval_seconds = 30

[display]
timezone = "utc"
language = "ja"

[snmp]
default_community = "public"

[flow]
bind_addr = "0.0.0.0"
netflow_port = 2055
ipfix_port = 4739
sflow_port = 6343

[alert]
spike_threshold = 10
health_warning_threshold = 80
health_critical_threshold = 60
cpu = { warning = 80.0, critical = 90.0 }
memory = { warning = 80.0, critical = 90.0 }
bandwidth = { warning = 80.0, critical = 90.0 }
error_rate = { warning = 5.0, critical = 10.0 }

[retention]
history_days = 7
```

個別閾値の単位は%です。CPU・メモリ・帯域利用率・エラー率それぞれで、値がWarning / Critical以上になると発報します。ヘルススコア閾値はダッシュボードの表示専用です。同じ重要度の継続超過は再発報せず、重要度の変化・回復後の再超過時に発報します。エラー率はポーリング間の差分から「エラー / (正常パケット + エラー) x 100」で計算し、初回・無通信・カウンタリセット時は判定しません。CPU・メモリ未取得時は0%とみなさず、スコアも未取得表示にします。

旧`error_rate_threshold`の小数設定は読込時にWarningの%値へ移行し、CriticalはWarningの2倍（上限100%）になります。移行後に有効な閾値の組が作れない場合は初期値5% / 10%を使用します。

---

## ライセンス

## 免責事項 (Disclaimer)

本ソフトウェア（および付属ドキュメント）は現状有姿（As-Is）で提供され、明示・黙示を問わず、品質、特定目的への適合性、非侵害性等についていかなる保証も行いません。

本ソフトウェアの使用、または使用不能から生じた直接的・間接的な損害（データの損失、システムの停止、事業の中断、金銭的損害等を含む）について、開発者および権利者は一切の責任および補償を負わないものとします。すべてご自身の責任においてご利用ください。

### Community 版と Enterprise 機能

公開リポジトリで提供するのは Community 版です。Community 版固有の台数制限を廃止し、Community・Enterprise 共通のシステム上限を **1インスタンスあたり最大200監視ノード** とします。Enterprise 連携では、引き続きライセンスの `max_nodes` を `WebLimits.max_devices` に指定し、その値と200の小さい方を適用します。上限未指定時も200ノードです。Community 版の CIDR 自動探索範囲は、引き続き単一の `/24` サブネットです。

Enterprise 専用の分析機能および専用アセットは公開リポジトリには含めません。その他のライセンス機能は、公開されている拡張インターフェースを通じて非公開のプロバイダー実装から提供します。Community版標準の Slack、Teams、Syslog、Webhook、SMTP 通知は Enterprise 連携なしで利用できます。Community版のエディションフラグを変更するだけでは Enterprise 専用機能を利用できません。

改変版を公式の TracePulse Enterprise と表示したり、許可なく TracePulse の商標を使用したりすることは禁止します。おまかせ予兆監視・おまかせセキュリティ管理／信用スコア・自動保存トポロジ（障害時LKG保持）・ステータス連動ハイライト＆フィルタリング、追加のライセンス連携、サポート、アップデートをご利用の場合は公式 Enterprise 版をご検討ください。Enterprise への移行でインスタンス上限が増えるものではありません。

本プロジェクトは Apache License, Version 2.0 の下で提供されます。詳細は
[LICENSE-APACHE](LICENSE-APACHE) または[ライセンス全文](http://www.apache.org/licenses/LICENSE-2.0)
を参照してください。
