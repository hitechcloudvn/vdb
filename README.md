<p align="center"><img src="docs/presentation/images/banner-en.png" alt="HiTechCloud vDB: Cloud databases that customers create, back up and scale themselves, across eight engines"></p>

# HiTechCloud vDB

**English** · [Tiếng Việt](README.vi.md)

HiTechCloud vDB is a cloud database platform. Customers create and manage PostgreSQL, MySQL, MariaDB, Redis, Valkey, Kafka, OpenSearch and vCAS (Memcached) from the web, an app, the command line or a REST API. The platform runs each instance on your Docker nodes, puts it behind a TLS gateway, takes backups and moves to a replica when the primary node fails.

**Showcase**: [features, flow, components](docs/presentation/SHOWCASE.md) · **Overview deck**: [PowerPoint](docs/presentation/vdb-en.pptx), [PDF](docs/presentation/vdb-en.pdf)

<p align="center"><img src="docs/presentation/images/features-en.png" alt="What customers get: Eight engines; Replicas and failover; Backup and recovery; Tools on the web; Alerts and metrics; Projects and billing"></p>

<p align="center">
<img src="docs/presentation/images/shot-create.png" width="32%" alt="Create an instance: engine, plan, price">
<img src="docs/presentation/images/shot-instance.png" width="32%" alt="Connection details of a sample PostgreSQL instance">
<img src="docs/presentation/images/shot-admin.png" width="32%" alt="Staff overview on a local trial">
</p>

## How it works

<p align="center"><img src="docs/presentation/images/flow-en.png" alt="Pick engine and plan → Scheduler chooses nodes → Containers start → Gateway opens a port → Monitoring takes over"></p>

## Features

- Create, change plan, add or remove nodes, stop, restart, change parameters
- Primary and replica for PostgreSQL, MySQL, MariaDB, Redis and Valkey, automatic failover when the primary node fails, separate read-only port for the replica
- Three-node clusters for Kafka and OpenSearch
- TLS required with a private CA, allowed IP list, users with separate rights
- Scheduled backups, download, restore or clone into a new instance
- SQL and Redis console on the web, session and slow query lists, session kill, Kafka consumer lag, OpenSearch index list
- Data import from an external PostgreSQL, MySQL or MariaDB server, engine version upgrade, tuning suggestions
- PostgreSQL recovery to any exact second
- Instances declared in a YAML file with `vdb apply`
- Alerts by webhook, Telegram and email, metrics for Prometheus
- Labels, cost by group, CSV download
- REST API with an OpenAPI description at `/api/v1/openapi.json`
- Projects with several members and three access levels, API tokens, activity log
- Prepaid invoices, renewal, suspension when overdue, coupons

## Components

| Part | Folder | Technology |
|---|---|---|
| Server: API, orchestration, monitoring, TCP gateway | `crates/server` | Rust, axum, sqlx, bollard |
| `vdb` command line | `crates/cli` | Rust, clap |
| Shared engines, parameters and naming rules | `crates/core` | Rust |
| Customer site and admin site | `web` | React, Vite |
| Windows, macOS, Linux, Android and iOS apps | `apps/tauri` | Tauri 2 |
| HarmonyOS app | `apps/harmonyos` | ArkTS |

## Local trial

You need Rust, Node 22 or later, pnpm and Docker.

```bash
docker run -d --name vdb-meta -p 127.0.0.1:5499:5432 -e POSTGRES_PASSWORD=dev -e POSTGRES_DB=vdb postgres:17-alpine
```

```bash
pnpm -C web install --frozen-lockfile && pnpm -C web build
```

```bash
set -a; . deploy/dev.env; set +a; cargo run -p vdb-server
```

Open `http://localhost:8080` as a customer and `http://localhost:8080/admin/` as staff. `deploy/dev.env` turns on a passwordless trial login. Do not use it in a real environment.

## Tests

```bash
cargo test --workspace
```

```bash
python3 tests/e2e.py
```

`tests/e2e.py` creates real instances on Docker and connects through the gateway with the official clients. Add names to run only a part, for example `python3 tests/e2e.py valkey canhbao`. `tests/auth.py` checks the SSO flow against a mock OIDC server.

## Documentation

These documents are in Vietnamese.

- [Operation](docs/van-hanh.md): installation, adding nodes, SSO, backups, billing, current limits
- [API and command line](docs/api.md)
- [Building and signing the apps](docs/ung-dung.md)

## Project documents

[Security policy](SECURITY.md) · [Contributing](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Support](SUPPORT.md) · [Changelog](CHANGELOG.md)
