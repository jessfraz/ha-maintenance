# Maintenance

A local maintenance tracker for Home Assistant. Schedule work, keep checklists
and completion history, and link tasks to the devices and entities they belong to.

The Rust app stores data in SQLite. A Python integration adds a dashboard card,
to-do lists, sensors, actions, and a calendar to Home Assistant.

## Install

Install both the app and integration from this repository:

```text
https://github.com/jessfraz/ha-maintenance
```

1. Add the repository to the **Home Assistant App Store**, then install and start
   **Maintenance**.
2. Add the same repository to **HACS** as an **Integration**, download
   **Maintenance**, and restart Home Assistant.
3. Confirm the discovered connection in **Settings → Devices & services**.

See the [installation guide](home-maintenance/DOCS.md) for pairing, updates, and
backups. The app also runs [standalone with Docker](home-maintenance/DOCS.md#standalone-docker)
on amd64 and arm64.

## Tasks

Tasks can include a description, checklist, instructions, resource links, and
links to multiple Home Assistant devices or entities. Associations survive
entity renames. Completion records retain the checklist as it was when the work
was done; archiving a task preserves its history. Archived tasks can also be
permanently deleted, including their completion history.

| Type | Behavior |
| --- | --- |
| One-off | Closes when completed. The due date is optional. |
| Standing task | Stays active after completion, without a new due date. |
| Recurring | Calculates the next due date from when the work was completed. |
| Standing instruction | Cannot be checked off. Only the owner can edit or remove it. |

Recurring tasks require a first due date. The form defaults to today in the
task's time zone. Checklists reset for each new occurrence; completed history
stays unchanged.

## Equipment

Open **Equipment** to search appliances and other physical items by name,
model, or location. Each item can have a photo, manual, parts links, and
links to its existing maintenance tasks. Connected devices are optional.
Equipment records have no schedule. A task link preserves the task's due
date and completion history.

Home Assistant Repairs flags online equipment from recognized hardware
integrations after repeated online observations with no Equipment link to the
device or its entities. Open the
Repair to reach Equipment, then link the device to an existing item or add an
item. Home Assistant's Ignore action hides the Repair while that finding
remains open. Presence trackers, virtual devices, and services are excluded.

Add equipment in the app or manage it in a [private JSON catalog](docs/cli.md#equipment-catalog).
Use catalog sync to review changes before applying them. Keep real photos,
serial numbers, and records out of this repository.

## Home Assistant

Use the included [task-list card](home-maintenance/DOCS.md#dashboard-card) to open
tasks directly in Maintenance. Each row shows the task's current status and due date.

```yaml
type: custom:maintenance-task-list
title: Maintenance
view: active
limit: 100
```

The integration registers the card automatically. It also provides:

- A native task list and a read-only Instructions list when active instructions exist.
- A [read-only calendar](home-maintenance/DOCS.md#calendar) of current due dates.
- Sensors for active, overdue, and upcoming tasks, plus completion counts.
- Actions to check steps and complete work.
- [Assist LLM tools](home-maintenance/DOCS.md#assist) for read-only task queries, connection health, and optional completion.
- [Notification blueprints](home-maintenance/DOCS.md#notification-blueprints) for a daily digest and overdue alerts.

The app opens through authenticated ingress and requires a Home Assistant
administrator. Other users can complete work through the native to-do list and
integration actions. [Stable item links](home-maintenance/DOCS.md#nfc-tags) also
work with NFC tags.

[Native diagnostics](home-maintenance/DOCS.md#diagnostics) provide operational
metadata and aggregate counts for troubleshooting.

## API

The service exposes a bearer-authenticated JSON API for tasks, checklists,
completion history, imports, and reorder requests. Migration endpoints provide
a dry run and preserve source IDs, known completion timestamps, and history.

- [Native Rust CLI](docs/cli.md) (`ha-maintenance`, also packaged by Nix)
- [API reference](docs/api.md)
- [OpenAPI schema](openapi/api.json)
- [Example catalog](config/items.example.json) and [migration](config/migration.example.json)

## Development

Use the Nix dev shell:

```sh
nix develop
just check
```

Build `home_maintenance.zip` with `just integration-zip`. Attach the ZIP from
`work/` before publishing the release.

`just check` runs formatting, Clippy, Ruff, ty, privacy and version checks, and
Rust and Home Assistant tests. The integration tests use the compiled Rust
service. `just security` audits dependencies; `just container` tests the native
container and backup/restore flow with Docker. CI tests both amd64 and arm64.

To run the service locally, supply an owner token of at least 32 characters through
`MAINTENANCE_API_TOKEN` and run `cargo run --locked`. It binds to
`127.0.0.1:8080` by default; `MAINTENANCE_DATABASE` selects the SQLite path.

See [CONTRIBUTING.md](CONTRIBUTING.md) for development conventions and
[SECURITY.md](SECURITY.md) for vulnerability reporting and data handling.
Examples are fictional; keep credentials and personal catalogs out of the checkout.

## License

[MIT](LICENSE).

Home Assistant reports app availability failures in Settings → Repairs, with a
read-only link to the app logs. A fresh successful observation clears the Repair;
a missing or stale response cannot clear an existing failure.
Rejected credentials use Home Assistant’s native reauthentication Repair.
