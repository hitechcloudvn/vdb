<p align="center"><img src="images/banner-en.png" alt="HiTechCloud vDB"></p>

# HiTechCloud vDB: showcase

**English** · [Tiếng Việt](SHOWCASE.vi.md) · [Back to README](../../README.md)

Cloud databases that customers create, back up and scale themselves, across eight engines.

Download: [PowerPoint](vdb-en.pptx) · [PDF](vdb-en.pdf)

## Why run it as a service

| Before | With this project |
| --- | --- |
| Each team installs and patches its own database | Engines, versions and parameters come from one catalogue |
| Backups exist but nobody has restored one | Backups can be restored or cloned into a new instance from the web |
| Databases are opened to the Internet by mistake | TLS is required and each instance has a list of allowed IP addresses |

## What customers get

<img src="images/features-en.png" alt="Eight engines; Replicas and failover; Backup and recovery; Tools on the web; Alerts and metrics; Projects and billing">

## Screenshots

**Create an instance: engine, plan, price**

<img src="../../docs/presentation/images/shot-create.png" alt="Create an instance: engine, plan, price">

**Connection details of a sample PostgreSQL instance**

<img src="../../docs/presentation/images/shot-instance.png" alt="Connection details of a sample PostgreSQL instance">

**Staff overview on a local trial**

<img src="../../docs/presentation/images/shot-admin.png" alt="Staff overview on a local trial">

## What happens when an instance is created

<img src="images/flow-en.png" alt="Pick engine and plan → Scheduler chooses nodes → Containers start → Gateway opens a port → Monitoring takes over">

## How the code is organised

| Part | What it does |
| --- | --- |
| crates/server | API, orchestration, monitoring and TCP gateway in Rust with axum, sqlx and bollard |
| crates/cli | The vdb command line |
| crates/core | Engines, parameters and naming rules shared by the server and the CLI |
| web | Customer site and admin site, React and Vite |
| apps/tauri | Windows, macOS, Linux, Android and iOS apps |
| apps/harmonyos | HarmonyOS app in ArkTS |

## Try it on one machine

1. Install Rust, Node 22 or later, pnpm and Docker
2. Start the metadata database, build the web and run the server
3. Sign in with the trial login, add your machine as a node in /admin/
4. Create an instance and connect with the official client

```bash
# metadata database for a local trial
docker run -d --name vdb-meta -p 127.0.0.1:5499:5432 \
  -e POSTGRES_PASSWORD=dev -e POSTGRES_DB=vdb postgres:17-alpine

# web, then server (deploy/dev.env is for trials only)
pnpm -C web install --frozen-lockfile && pnpm -C web build
set -a; . deploy/dev.env; set +a
cargo run -p vdb-server

# http://localhost:8080 customers, /admin/ staff
```

## Current limits

- **Replication is asynchronous.** A failover can lose the last writes. Detection takes about 30 seconds.
- **Point-in-time recovery.** Only PostgreSQL can be restored to an exact second.
- **Kafka and OpenSearch.** No backups and no scaling for these two engines yet.
- **Trial settings are not safe.** deploy/dev.env has a public key and passwordless login. Never use it in production.

## Deck preview

[<img src="images/deck-en.png" alt="Deck preview">](vdb-en.pdf)
