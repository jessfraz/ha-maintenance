use home_maintenance::calendar::{Date, Timestamp};
use home_maintenance::{
    api::{self, Context, Role, System},
    models::{
        Actor, Change, ChecklistStep, CompleteItem, Completion, CreateItem, Definition,
        ImportCatalog, Item, ItemId, Page, Schedule, SetChecklistStep, Summary, TimeZone,
        UpdateItem,
    },
    store::{Management, Store},
};
use reqwest::{Client, Response, StatusCode};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

const OWNER: &str = "example-owner-credential-at-least-32-characters";
const INTEGRATION: &str = "example-integration-credential-at-least-32-characters";
struct Fixture {
    directory: tempfile::TempDir,
    store: Store,
    server: dropshot::HttpServer<Arc<Context>>,
    client: Client,
    origin: String,
}
impl Fixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(&directory.path().join("maintenance.sqlite3"))
            .await
            .unwrap();
        let context = Context::new(store.clone(), OWNER).with_integration(INTEGRATION);
        let server = api::start(SocketAddr::from(([127, 0, 0, 1], 0)), Arc::new(context)).unwrap();
        let origin = format!("http://{}", server.local_addr());
        Self {
            directory,
            store,
            server,
            client: Client::new(),
            origin,
        }
    }
    async fn create(&self, id: &str) -> Item {
        let response = self
            .client
            .post(format!("{}/v1/items", self.origin))
            .bearer_auth(OWNER)
            .header("Idempotency-Key", id)
            .json(&input(id))
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::CREATED,
            "{}",
            response.text().await.unwrap()
        );
        response.json().await.unwrap()
    }
    async fn get(&self, id: &str) -> Item {
        self.client
            .get(format!("{}/v1/items/{id}", self.origin))
            .bearer_auth(OWNER)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
    async fn finish(self) {
        self.server.close().await.unwrap();
        self.store.close().await.unwrap();
    }
}
fn input(id: &str) -> CreateItem {
    CreateItem {
        id: ItemId::try_from(id.to_owned()).unwrap(),
        due: Some(Date::new(2031, 2, 17).unwrap()),
        definition: Definition {
            name: "Example filter".into(),
            summary: "Replace the example filter".into(),
            description: Some("Replace the part and verify normal operation.".into()),
            timezone: TimeZone::try_from("Etc/UTC".to_owned()).unwrap(),
            location: None,
            group: None,
            schedule: Schedule::new(47, 0, 0).unwrap(),
            instructions: vec!["Replace the example filter.".into()],
            checklist: vec![
                ChecklistStep {
                    id: Uuid::from_u128(1),
                    summary: "Inspect the example part".into(),
                },
                ChecklistStep {
                    id: Uuid::from_u128(2),
                    summary: "Install the demonstration replacement".into(),
                },
            ],
            specs: vec![],
            resources: vec![],
            reorder_url: None,
            home_assistant: vec![],
        },
    }
}
async fn complete(f: &Fixture, item: &Item, key: &str) -> Response {
    f.client
        .post(format!(
            "{}/v1/items/{}/completions",
            f.origin,
            item.id.as_ref()
        ))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", item.revision))
        .header("Idempotency-Key", key)
        .json(&CompleteItem {
            occurrence_id: item.occurrence.id,
        })
        .send()
        .await
        .unwrap()
}

async fn set_step(f: &Fixture, item: &Item, step_id: Uuid, completed: bool, key: &str) -> Response {
    f.client
        .put(format!(
            "{}/v1/items/{}/checklist/{step_id}",
            f.origin,
            item.id.as_ref()
        ))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", item.revision))
        .header("Idempotency-Key", key)
        .json(&SetChecklistStep {
            occurrence_id: item.occurrence.id,
            completed,
        })
        .send()
        .await
        .unwrap()
}

async fn delete_item(f: &Fixture, item: &Item) -> Response {
    f.client
        .delete(format!("{}/v1/items/{}", f.origin, item.id.as_ref()))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", item.revision))
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn permanent_delete_requires_authority_archive_and_current_revision() {
    let f = Fixture::new().await;
    let item = f.create("example-delete-authority").await;
    let url = format!("{}/v1/items/{}", f.origin, item.id.as_ref());
    assert_eq!(
        f.client.delete(&url).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    for (actor, admin) in [("ha:example-user", false), ("ha:automation", true)] {
        let actor_header = if actor == "ha:automation" {
            "X-Maintenance-System-Actor"
        } else {
            "X-Maintenance-Actor-Id"
        };
        assert_eq!(
            f.client
                .delete(&url)
                .bearer_auth(INTEGRATION)
                .header(actor_header, actor)
                .header("X-Maintenance-Admin", admin.to_string())
                .header("If-Match", "\"1\"")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        f.client
            .delete(&url)
            .bearer_auth(OWNER)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PRECONDITION_REQUIRED
    );
    for value in ["1", "\"0\"", "W/\"1\"", "\"1\",\"2\""] {
        assert_eq!(
            f.client
                .delete(&url)
                .bearer_auth(OWNER)
                .header("If-Match", value)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(delete_item(&f, &item).await.status(), StatusCode::CONFLICT);
    let archived = f
        .store
        .archive(&item.id, item.revision, true, Management::Owner)
        .await
        .unwrap();
    assert_eq!(
        delete_item(&f, &item).await.status(),
        StatusCode::PRECONDITION_FAILED
    );
    let response = f
        .client
        .delete(&url)
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-Actor-Id", "ha:example-admin")
        .header("X-Maintenance-Admin", "true")
        .header("If-Match", format!("\"{}\"", archived.revision))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(response.bytes().await.unwrap().is_empty());
    assert_eq!(
        delete_item(&f, &archived).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        delete_item(&f, &item).await.status(),
        StatusCode::PRECONDITION_FAILED
    );

    let protected = f
        .store
        .create(
            instruction_input("example-delete-instruction"),
            &Actor::System {
                id: home_maintenance::models::SystemActor::Owner,
                name: "Owner credential".into(),
            },
            "protected-create",
            Management::Owner,
        )
        .await
        .unwrap();
    let protected = f
        .store
        .archive(&protected.id, protected.revision, true, Management::Owner)
        .await
        .unwrap();
    let protected_url = format!("{}/v1/items/{}", f.origin, protected.id.as_ref());
    for deleted in [false, true] {
        assert_eq!(
            f.client
                .delete(&protected_url)
                .bearer_auth(INTEGRATION)
                .header("X-Maintenance-Actor-Id", "ha:example-admin")
                .header("X-Maintenance-Admin", "true")
                .header("If-Match", format!("\"{}\"", protected.revision))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        if !deleted {
            assert_eq!(
                delete_item(&f, &protected).await.status(),
                StatusCode::NO_CONTENT
            );
        }
    }
    f.finish().await;
}

#[tokio::test]
async fn permanent_delete_removes_only_selected_history_and_invalidates_item_retries() {
    let f = Fixture::new().await;
    let created = f.create("example-delete-history").await;
    let checked: Item = set_step(&f, &created, Uuid::from_u128(1), true, "delete-check")
        .await
        .json()
        .await
        .unwrap();
    let completed: Item = complete(&f, &checked, "delete-complete")
        .await
        .json()
        .await
        .unwrap();
    let unrelated = f.create("example-keep-history").await;
    let unrelated: Item = complete(&f, &unrelated, "keep-complete")
        .await
        .json()
        .await
        .unwrap();
    let kept_history = f.store.events(&unrelated.id, None, 100).await.unwrap();
    let archived = f
        .store
        .archive(&completed.id, completed.revision, true, Management::Owner)
        .await
        .unwrap();
    assert_eq!(f.store.summary().await.unwrap().completed, 2);
    assert_eq!(
        delete_item(&f, &archived).await.status(),
        StatusCode::NO_CONTENT
    );
    for suffix in ["", "/events"] {
        assert_eq!(
            f.client
                .get(format!(
                    "{}/v1/items/{}{suffix}",
                    f.origin,
                    archived.id.as_ref()
                ))
                .bearer_auth(OWNER)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(f.store.summary().await.unwrap().completed, 1);
    assert_eq!(
        serde_json::to_vec(&f.get(unrelated.id.as_ref()).await).unwrap(),
        serde_json::to_vec(&unrelated).unwrap()
    );
    assert_eq!(
        serde_json::to_vec(&f.store.events(&unrelated.id, None, 100).await.unwrap()).unwrap(),
        serde_json::to_vec(&kept_history).unwrap()
    );
    assert_eq!(
        set_step(&f, &created, Uuid::from_u128(1), true, "delete-check")
            .await
            .status(),
        StatusCode::GONE
    );
    assert_eq!(
        complete(&f, &checked, "delete-complete").await.status(),
        StatusCode::GONE
    );
    let create = |key: &str| {
        f.client
            .post(format!("{}/v1/items", f.origin))
            .bearer_auth(OWNER)
            .header("Idempotency-Key", key)
            .json(&input(created.id.as_ref()))
    };
    assert_eq!(
        create(created.id.as_ref()).send().await.unwrap().status(),
        StatusCode::GONE
    );
    assert_eq!(
        create("new-create-key").send().await.unwrap().status(),
        StatusCode::GONE
    );
    assert_eq!(
        set_step(&f, &created, Uuid::from_u128(1), false, "delete-check")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        f.client
            .post(format!("{}/v1/imports", f.origin))
            .bearer_auth(OWNER)
            .json(&ImportCatalog {
                items: vec![input("example-import-rollback"), input(created.id.as_ref())]
            })
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::GONE
    );
    assert!(
        f.store
            .get(&ItemId::try_from("example-import-rollback".to_owned()).unwrap())
            .await
            .is_err()
    );
    f.finish().await;
}

#[tokio::test]
async fn permanent_delete_prevents_source_resurrection_but_preserves_migration_receipts() {
    use home_maintenance::models::{
        ImportedCompletion, Migration, MigrationAction, MigrationReport,
    };
    let f = Fixture::new().await;
    let mut target = migration_item("example-delete-migration");
    target.history.push(ImportedCompletion {
        completed_at: Some(Timestamp::now()),
        ..Default::default()
    });
    let migration = Migration {
        items: vec![target, migration_item("example-keep-migration")],
    };
    let response = migration_request(&f, &migration, false, "delete-migration").await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let receipt: MigrationReport = response.json().await.unwrap();
    let item = f.get("example-delete-migration").await;
    let archived = f
        .store
        .archive(&item.id, item.revision, true, Management::Owner)
        .await
        .unwrap();
    assert_eq!(
        delete_item(&f, &archived).await.status(),
        StatusCode::NO_CONTENT
    );
    let replay: MigrationReport = migration_request(&f, &migration, false, "delete-migration")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(replay, receipt);
    for change_target in [false, true] {
        let mut retry = migration.clone();
        if change_target {
            retry.items[0].item.id =
                ItemId::try_from("example-reassigned-target".to_owned()).unwrap();
        }
        let report: MigrationReport = migration_request(&f, &retry, true, "unused")
            .await
            .json()
            .await
            .unwrap();
        assert!(!report.applicable);
        assert_eq!(report.items[0].action, MigrationAction::Conflict);
        assert!(
            report.items[0]
                .conflicts
                .iter()
                .any(|message| message.contains("permanently deleted"))
        );
        assert_eq!(report.items[1].action, MigrationAction::Unchanged);
        assert_eq!(
            migration_request(&f, &retry, false, "new-migration-key")
                .await
                .status(),
            StatusCode::CONFLICT
        );
    }
    assert_eq!(f.store.summary().await.unwrap().completed, 0);
    assert!(f.store.get(&item.id).await.is_err());
    assert_eq!(
        f.get("example-keep-migration").await.id.as_ref(),
        "example-keep-migration"
    );
    f.finish().await;
}

#[tokio::test]
async fn due_dates_leave_room_for_the_calendar_exclusive_end() {
    let f = Fixture::new().await;
    let last_day = Date::new(9999, 12, 31).unwrap();
    let last_due = Date::new(9999, 12, 30).unwrap();
    let mut invalid = input("example-invalid-date");
    invalid.due = Some(last_day);
    let response = f
        .client
        .post(format!("{}/v1/items", f.origin))
        .bearer_auth(OWNER)
        .header("Idempotency-Key", "invalid-calendar-date")
        .json(&invalid)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let mut valid = input("example-last-due");
    valid.due = Some(last_due);
    let response = f
        .client
        .post(format!("{}/v1/items", f.origin))
        .bearer_auth(OWNER)
        .header("Idempotency-Key", "last-calendar-date")
        .json(&valid)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let item: Item = response.json().await.unwrap();
    let response = f
        .client
        .patch(format!("{}/v1/items/{}", f.origin, item.id.as_ref()))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", item.revision))
        .json(&UpdateItem {
            due: Change(Some(Some(last_day))),
            ..UpdateItem::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(f.get(item.id.as_ref()).await.occurrence.due, Some(last_due));

    let response = f
        .client
        .post(format!("{}/v1/imports", f.origin))
        .bearer_auth(OWNER)
        .json(&ImportCatalog {
            items: vec![input("example-import-date"), invalid],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = f
        .client
        .get(format!("{}/v1/items/example-import-date", f.origin))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    f.finish().await;
}

#[tokio::test]
async fn checklist_checks_are_replayable_and_only_parent_completion_advances_the_schedule() {
    let f = Fixture::new().await;
    let before = f.create("example-checklist").await;
    let step = before.occurrence.checklist[0].id;
    let endpoint = format!("{}/v1/items/example-checklist/checklist/{step}", f.origin);
    let payload = SetChecklistStep {
        occurrence_id: before.occurrence.id,
        completed: true,
    };
    let unauthorized = f.client.put(&endpoint).json(&payload).send().await.unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    let no_revision = f
        .client
        .put(&endpoint)
        .bearer_auth(OWNER)
        .json(&payload)
        .send()
        .await
        .unwrap();
    assert_eq!(no_revision.status(), StatusCode::PRECONDITION_REQUIRED);
    let no_retry_key = f
        .client
        .put(&endpoint)
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", before.revision))
        .json(&payload)
        .send()
        .await
        .unwrap();
    assert_eq!(no_retry_key.status(), StatusCode::BAD_REQUEST);
    let (a, b) = tokio::join!(
        set_step(&f, &before, step, true, "check"),
        set_step(&f, &before, step, true, "check")
    );
    assert_eq!(a.status(), StatusCode::OK);
    assert_eq!(b.status(), StatusCode::OK);
    let checked: Item = a.json().await.unwrap();
    let replayed: Item = b.json().await.unwrap();
    assert_eq!(checked.occurrence.checklist, replayed.occurrence.checklist);
    assert_eq!(checked.revision, before.revision + 1);
    assert_eq!(checked.occurrence.id, before.occurrence.id);
    assert_eq!(checked.occurrence.due, before.occurrence.due);
    assert!(checked.last_completion.is_none());
    assert!(checked.occurrence.checklist[1].completion.is_none());
    let actor = &checked.occurrence.checklist[0]
        .completion
        .as_ref()
        .unwrap()
        .actor;
    assert_eq!(actor.key(), "system:owner");
    let summary = f.store.summary().await.unwrap();
    assert_eq!(summary.completed, 0);

    let unchanged: Item = set_step(&f, &checked, step, true, "check-no-op")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(unchanged.revision, checked.revision);
    assert_eq!(unchanged.occurrence.checklist, checked.occurrence.checklist);
    assert_eq!(
        set_step(&f, &checked, step, false, "check").await.status(),
        StatusCode::CONFLICT
    );
    let undone: Item = set_step(&f, &checked, step, false, "uncheck")
        .await
        .json()
        .await
        .unwrap();
    assert!(undone.occurrence.checklist[0].completion.is_none());
    let checked: Item = set_step(&f, &undone, step, true, "recheck")
        .await
        .json()
        .await
        .unwrap();
    let after: Item = complete(&f, &checked, "complete-parent")
        .await
        .json()
        .await
        .unwrap();
    assert_ne!(after.occurrence.id, before.occurrence.id);
    assert!(
        after
            .occurrence
            .checklist
            .iter()
            .all(|step| step.completion.is_none())
    );
    let event = after.last_completion.as_ref().unwrap();
    assert_eq!(event.checklist, checked.occurrence.checklist);
    assert_eq!(f.store.summary().await.unwrap().completed, 1);

    // A saved response for the old occurrence cannot apply its checks to the successor.
    let old_response: Item = set_step(&f, &before, step, true, "check")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(old_response.occurrence.id, before.occurrence.id);
    let current = f.get("example-checklist").await;
    assert_eq!(current.occurrence.id, after.occurrence.id);
    assert!(
        current
            .occurrence
            .checklist
            .iter()
            .all(|step| step.completion.is_none())
    );
    let mut wrong_occurrence = current.clone();
    wrong_occurrence.occurrence.id = before.occurrence.id;
    assert_eq!(
        set_step(&f, &wrong_occurrence, step, true, "stale-occurrence")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        set_step(&f, &current, Uuid::from_u128(999), true, "missing-step")
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    let archived = f
        .store
        .archive(&current.id, current.revision, true, Management::Owner)
        .await
        .unwrap();
    assert_eq!(
        set_step(&f, &archived, step, true, "archived-step")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    f.finish().await;
}

#[tokio::test]
async fn checklist_template_edits_reset_changed_work_and_preserve_historical_wording() {
    let f = Fixture::new().await;
    let item = f.create("example-template").await;
    let item: Item = set_step(&f, &item, Uuid::from_u128(1), true, "first")
        .await
        .json()
        .await
        .unwrap();
    let checked: Item = set_step(&f, &item, Uuid::from_u128(2), true, "second")
        .await
        .json()
        .await
        .unwrap();
    let mut steps = checked.definition.checklist.clone();
    steps[0].summary = "Inspect the replacement connection".into();
    steps.push(ChecklistStep {
        id: Uuid::from_u128(3),
        summary: "Check normal operation".into(),
    });
    let patch = UpdateItem {
        summary: Change(Some("Replace and verify the example filter".into())),
        description: Change(Some(None)),
        checklist: Change(Some(steps.clone())),
        ..UpdateItem::default()
    };
    let response = f
        .client
        .patch(format!("{}/v1/items/example-template", f.origin))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", checked.revision))
        .json(&patch)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let edited: Item = response.json().await.unwrap();
    assert_eq!(
        edited.definition.summary,
        "Replace and verify the example filter"
    );
    assert!(edited.definition.description.is_none());
    assert_eq!(edited.occurrence.due, checked.occurrence.due);
    assert!(edited.occurrence.checklist[0].completion.is_none());
    assert_eq!(
        edited.occurrence.checklist[1].completion,
        checked.occurrence.checklist[1].completion
    );
    assert!(edited.occurrence.checklist[2].completion.is_none());

    let mut duplicate = steps.clone();
    duplicate.push(steps[0].clone());
    let response = f
        .client
        .patch(format!("{}/v1/items/example-template", f.origin))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", edited.revision))
        .json(&UpdateItem {
            checklist: Change(Some(duplicate)),
            ..UpdateItem::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(f.get("example-template").await.revision, edited.revision);

    let completed: Item = complete(&f, &edited, "complete-template")
        .await
        .json()
        .await
        .unwrap();
    let snapshot = completed
        .last_completion
        .as_ref()
        .unwrap()
        .checklist
        .clone();
    let response = f
        .client
        .patch(format!("{}/v1/items/example-template", f.origin))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", completed.revision))
        .json(&UpdateItem {
            checklist: Change(Some(Vec::new())),
            ..UpdateItem::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cleared: Item = response.json().await.unwrap();
    assert!(cleared.occurrence.checklist.is_empty());
    assert_eq!(
        cleared.last_completion.as_ref().unwrap().checklist,
        snapshot
    );
    let history = f.store.events(&cleared.id, None, 100).await.unwrap();
    assert_eq!(history.items[0].checklist, snapshot);
    f.finish().await;
}

#[tokio::test]
async fn concurrent_steps_and_parent_completion_preserve_occurrence_ownership() {
    let f = Fixture::new().await;
    let before = f.create("example-race").await;
    let (a, b) = tokio::join!(
        set_step(&f, &before, Uuid::from_u128(1), true, "racing-step"),
        complete(&f, &before, "racing-parent")
    );
    assert!(matches!(
        (a.status(), b.status()),
        (StatusCode::OK, StatusCode::PRECONDITION_FAILED)
            | (StatusCode::PRECONDITION_FAILED, StatusCode::OK)
    ));
    let current = f.get("example-race").await;
    let after = if a.status() == StatusCode::OK {
        assert_eq!(current.occurrence.id, before.occurrence.id);
        assert!(current.occurrence.checklist[0].completion.is_some());
        complete(&f, &current, "finish-after-race")
            .await
            .json::<Item>()
            .await
            .unwrap()
    } else {
        current
    };
    assert_ne!(after.occurrence.id, before.occurrence.id);
    assert!(
        after
            .occurrence
            .checklist
            .iter()
            .all(|step| step.completion.is_none())
    );
    assert_eq!(f.store.summary().await.unwrap().completed, 1);
    f.finish().await;
}

#[tokio::test]
async fn concurrent_distinct_steps_require_refresh_instead_of_losing_a_check() {
    let f = Fixture::new().await;
    let before = f.create("example-step-race").await;
    let (a, b) = tokio::join!(
        set_step(&f, &before, Uuid::from_u128(1), true, "step-one"),
        set_step(&f, &before, Uuid::from_u128(2), true, "step-two")
    );
    assert!(matches!(
        (a.status(), b.status()),
        (StatusCode::OK, StatusCode::PRECONDITION_FAILED)
            | (StatusCode::PRECONDITION_FAILED, StatusCode::OK)
    ));
    let current = f.get("example-step-race").await;
    assert_eq!(
        current
            .occurrence
            .checklist
            .iter()
            .filter(|step| step.completion.is_some())
            .count(),
        1
    );
    let missing = current
        .occurrence
        .checklist
        .iter()
        .find(|step| step.completion.is_none())
        .unwrap();
    let after: Item = set_step(&f, &current, missing.id, true, "refreshed-step")
        .await
        .json()
        .await
        .unwrap();
    assert!(
        after
            .occurrence
            .checklist
            .iter()
            .all(|step| step.completion.is_some())
    );
    assert_eq!(after.occurrence.id, before.occurrence.id);
    assert_eq!(f.store.summary().await.unwrap().completed, 0);
    f.finish().await;
}

#[tokio::test]
async fn completion_is_atomic_replayable_and_scoped_to_one_occurrence() {
    let f = Fixture::new().await;
    let before = f.create("example-filter").await;
    let (first, second) = tokio::join!(
        complete(&f, &before, "same-request"),
        complete(&f, &before, "same-request")
    );
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(second.status(), StatusCode::OK);
    let first: Item = first.json().await.unwrap();
    let second: Item = second.json().await.unwrap();
    assert_eq!(first.occurrence.id, second.occurrence.id);
    assert_ne!(first.occurrence.id, before.occurrence.id);
    assert_eq!(first.revision, before.revision + 1);
    let event = first.last_completion.as_ref().unwrap();
    assert_eq!(event.occurrence_id, Some(before.occurrence.id));
    assert_eq!(
        event.next_due,
        Some(
            first
                .definition
                .schedule
                .next(
                    event
                        .completed_at
                        .unwrap()
                        .local_date(&first.definition.timezone.0)
                        .unwrap()
                )
                .unwrap()
        )
    );
    assert_eq!(
        complete(&f, &before, "different-request").await.status(),
        StatusCode::PRECONDITION_FAILED
    );
    let events: Page<Completion> = f
        .client
        .get(format!("{}/v1/items/example-filter/events", f.origin))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(events.items.len(), 1);
    assert_eq!(
        f.get("example-filter").await.occurrence.id,
        first.occurrence.id
    );
    let response = complete(&f, &first, "same-request").await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    f.finish().await;
}
#[tokio::test]
async fn concurrent_distinct_completions_commit_only_one_event() {
    let f = Fixture::new().await;
    let item = f.create("example-filter").await;
    let (a, b) = tokio::join!(
        complete(&f, &item, "request-a"),
        complete(&f, &item, "request-b")
    );
    assert!(matches!(
        (a.status(), b.status()),
        (StatusCode::OK, StatusCode::PRECONDITION_FAILED)
            | (StatusCode::PRECONDITION_FAILED, StatusCode::OK)
    ));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM completions")
        .fetch_one(f.store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    f.finish().await;
}
#[tokio::test]
async fn restart_and_cold_restore_keep_history_occurrences_and_idempotency() {
    let f = Fixture::new().await;
    let first = f.create("example-filter").await;
    let first: Item = set_step(&f, &first, Uuid::from_u128(1), true, "durable-step")
        .await
        .json()
        .await
        .unwrap();
    let after: Item = complete(&f, &first, "completion")
        .await
        .json()
        .await
        .unwrap();
    let backup = tempfile::tempdir().unwrap();
    let source = f.directory.path().join("maintenance.sqlite3");
    f.server.close().await.unwrap();
    f.store.close().await.unwrap();
    std::fs::copy(source, backup.path().join("restored.sqlite3")).unwrap();
    let restored = Store::open(&backup.path().join("restored.sqlite3"))
        .await
        .unwrap();
    let item = restored.get(&first.id).await.unwrap();
    assert_eq!(item.occurrence.id, after.occurrence.id);
    assert_eq!(
        item.last_completion.as_ref().unwrap().checklist,
        first.occurrence.checklist
    );
    assert!(
        item.occurrence
            .checklist
            .iter()
            .all(|step| step.completion.is_none())
    );
    assert_eq!(
        item.last_completion.as_ref().unwrap().id,
        after.last_completion.as_ref().unwrap().id
    );
    let replay = restored
        .complete(
            &first.id,
            first.revision,
            CompleteItem {
                occurrence_id: first.occurrence.id,
            },
            &Actor::System {
                id: home_maintenance::models::SystemActor::Owner,
                name: "Owner credential".into(),
            },
            "completion",
        )
        .await
        .unwrap();
    assert_eq!(replay.occurrence.id, after.occurrence.id);
    restored.close().await.unwrap();
}
#[tokio::test]
async fn import_validates_and_rolls_back_the_whole_catalog() {
    let f = Fixture::new().await;
    let response = f
        .client
        .post(format!("{}/v1/imports", f.origin))
        .bearer_auth(OWNER)
        .json(&ImportCatalog {
            items: vec![input("example-one"), input("example-one")],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert!(matches!(
        f.store.get(&input("example-one").id).await,
        Err(home_maintenance::error::Error::NotFound)
    ));
    let mut invalid = input("example-invalid");
    invalid.definition.name = String::new();
    assert!(
        f.store
            .import(
                ImportCatalog {
                    items: vec![input("example-two"), invalid]
                },
                Management::Owner,
            )
            .await
            .is_err()
    );
    assert_eq!(f.store.summary().await.unwrap().active, 0);
    f.finish().await;
}
#[tokio::test]
async fn typed_patch_clears_optionals_and_rejects_invalid_changes_without_writes() {
    let f = Fixture::new().await;
    let item = f.create("example-filter").await;
    let patch: UpdateItem =
        serde_json::from_str(r#"{"location":"Example room","group":null}"#).unwrap();
    let updated = f
        .store
        .update(&item.id, item.revision, patch, Management::Owner)
        .await
        .unwrap();
    assert_eq!(updated.definition.location.as_deref(), Some("Example room"));
    assert!(updated.definition.group.is_none());
    assert_eq!(updated.definition.name, item.definition.name);
    let patch: UpdateItem = serde_json::from_str(r#"{"location":null,"name":""}"#).unwrap();
    assert!(
        f.store
            .update(&item.id, updated.revision, patch, Management::Owner)
            .await
            .is_err()
    );
    assert_eq!(
        f.get("example-filter").await.definition.location.as_deref(),
        Some("Example room")
    );
    assert!(serde_json::from_str::<UpdateItem>(r#"{"name":null}"#).is_err());
    assert!(serde_json::from_str::<UpdateItem>(r#"{"unknown":true}"#).is_err());
    f.finish().await;
}
#[tokio::test]
async fn pagination_is_bounded_ordered_and_filter_scoped() {
    let f = Fixture::new().await;
    for id in ["example-a", "example-b", "example-c"] {
        f.create(id).await;
    }
    let page: Page<Item> = f
        .client
        .get(format!("{}/v1/items?limit=2", f.origin))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].id.as_ref(), "example-a");
    let cursor = page.next_page.unwrap();
    let page: Page<Item> = f
        .client
        .get(format!("{}/v1/items", f.origin))
        .query(&[("limit", "2"), ("page_token", &cursor)])
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id.as_ref(), "example-c");
    assert!(page.next_page.is_none());
    assert_eq!(
        f.client
            .get(format!("{}/v1/items", f.origin))
            .query(&[("archived", "true"), ("page_token", &cursor)])
            .bearer_auth(OWNER)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        f.client
            .get(format!("{}/v1/items?limit=0", f.origin))
            .bearer_auth(OWNER)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        f.client
            .get(format!("{}/v1/items?limit=201", f.origin))
            .bearer_auth(OWNER)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    f.finish().await;
}
#[tokio::test]
async fn event_cursor_cannot_cross_items_and_history_survives_archive() {
    let f = Fixture::new().await;
    let mut item = f.create("example-a").await;
    let other = f.create("example-b").await;
    for _ in 0..3 {
        item = complete(&f, &item, &Uuid::now_v7().to_string())
            .await
            .json()
            .await
            .unwrap();
    }
    let page = f.store.events(&item.id, None, 2).await.unwrap();
    assert_eq!(page.items.len(), 2);
    let cursor = page.next_page.unwrap();
    assert!(f.store.events(&other.id, Some(&cursor), 2).await.is_err());
    assert_eq!(
        f.store
            .events(&item.id, Some(&cursor), 2)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    let archived = f
        .store
        .archive(&item.id, item.revision, true, Management::Owner)
        .await
        .unwrap();
    assert!(archived.archived);
    assert!(
        f.store
            .list(false, None, 100)
            .await
            .unwrap()
            .items
            .iter()
            .all(|value| value.id != item.id)
    );
    assert_eq!(
        complete(&f, &archived, "archived").await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        f.store
            .events(&item.id, None, 100)
            .await
            .unwrap()
            .items
            .len(),
        3
    );
    let restored = f
        .store
        .archive(&item.id, archived.revision, false, Management::Owner)
        .await
        .unwrap();
    assert_eq!(restored.occurrence.id, item.occurrence.id);
    assert_eq!(f.store.summary().await.unwrap().completed, 3);
    f.finish().await;
}
#[tokio::test]
async fn bearer_auth_never_trusts_forged_ingress_or_owner_actor_headers() {
    let f = Fixture::new().await;
    assert_eq!(
        f.client
            .get(format!("{}/v1/items", f.origin))
            .header("X-Remote-User-Id", "example-user")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        f.client
            .get(format!("{}/health", f.origin))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let item = f.create("example-filter").await;
    let response = f
        .client
        .post(format!("{}/v1/items/example-filter/completions", f.origin))
        .bearer_auth(OWNER)
        .header("X-Maintenance-Actor-Id", "ha:forged")
        .header("X-Maintenance-Actor-Name", "Forged User")
        .header("If-Match", "\"1\"")
        .header("Idempotency-Key", "forged-owner")
        .json(&CompleteItem {
            occurrence_id: item.occurrence.id,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let result: Item = response.json().await.unwrap();
    assert!(matches!(
        result.last_completion.unwrap().actor,
        Some(Actor::System { .. })
    ));
    f.finish().await;
}
#[tokio::test]
async fn integration_permissions_require_authenticated_actor_and_admin_assertion() {
    let f = Fixture::new().await;
    let item = f.create("example-filter").await;
    let url = format!("{}/v1/items/example-filter", f.origin);
    assert_eq!(
        f.client
            .patch(&url)
            .bearer_auth(INTEGRATION)
            .header("X-Maintenance-Actor-Id", "ha:example-user")
            .json(&UpdateItem::default())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        f.client
            .post(format!("{url}/completions"))
            .bearer_auth(INTEGRATION)
            .header("If-Match", "\"1\"")
            .header("Idempotency-Key", "missing-actor")
            .json(&CompleteItem {
                occurrence_id: item.occurrence.id
            })
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let response = f
        .client
        .post(format!("{url}/completions"))
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-Actor-Id", "ha:example-user")
        .header("X-Maintenance-Actor-Name", "Demo User")
        .header("If-Match", "\"1\"")
        .header("Idempotency-Key", "user-complete")
        .json(&CompleteItem {
            occurrence_id: item.occurrence.id,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let result: Item = response.json().await.unwrap();
    assert!(
        matches!(result.last_completion.unwrap().actor,Some(Actor::User {id,..}) if id=="ha:example-user")
    );
    let system: System = f
        .client
        .get(format!("{}/v1/system", f.origin))
        .bearer_auth(INTEGRATION)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(matches!(system.credential_role, Role::Integration));
    f.finish().await;
}
#[tokio::test]
async fn ingress_is_peer_scoped_requires_identity_and_protects_mutations() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("test.sqlite3"))
        .await
        .unwrap();
    let rejected = api::start(
        ([127, 0, 0, 1], 0).into(),
        Arc::new(
            Context::new(store.clone(), OWNER).for_ingress(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1))),
        ),
    )
    .unwrap();
    assert_eq!(
        Client::new()
            .get(format!("http://{}/", rejected.local_addr()))
            .header("X-Remote-User-Id", "example-user")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    rejected.close().await.unwrap();
    let allowed = api::start(
        ([127, 0, 0, 1], 0).into(),
        Arc::new(Context::new(store.clone(), OWNER).for_ingress(IpAddr::V4(Ipv4Addr::LOCALHOST))),
    )
    .unwrap();
    let origin = format!("http://{}", allowed.local_addr());
    let client = Client::new();
    assert_eq!(
        client
            .get(format!("{origin}/v1/items"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .post(format!("{origin}/v1/items"))
            .header("X-Remote-User-Id", "example-user")
            .header("Idempotency-Key", "ingress")
            .json(&input("example-filter"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let response = client
        .post(format!("{origin}/v1/items"))
        .header("X-Remote-User-Id", "example-user")
        .header("X-Maintenance-Request", "1")
        .header("Idempotency-Key", "ingress")
        .json(&input("example-filter"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::CREATED,
        "{}",
        response.text().await.unwrap()
    );
    let page = client
        .get(format!("{origin}/items/example-filter"))
        .header("X-Ingress-Path", "/api/hassio_ingress/example-session")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(page.contains("/api/hassio_ingress/example-session/"));
    assert_eq!(
        client
            .get(format!("{origin}/"))
            .header("X-Ingress-Path", "//example.com")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    allowed.close().await.unwrap();
    store.close().await.unwrap();
}
#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
#[tokio::test]
async fn request_logging_cannot_disclose_paths_queries_tokens_or_error_text() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("test.sqlite3"))
        .await
        .unwrap();
    let output = LogBuffer::default();
    let server = api::start_with_logger(
        ([127, 0, 0, 1], 0).into(),
        Arc::new(Context::new(store.clone(), OWNER)),
        home_maintenance::logging::with_writer(output.clone()),
    )
    .unwrap();
    let logger = home_maintenance::logging::with_writer(output.clone());
    slog::error!(logger,"private example diagnostic";"token"=>OWNER);
    let response = Client::new()
        .get(format!(
            "http://{}/private-example-path?token=private-example-query",
            server.local_addr()
        ))
        .header("Authorization", format!("Bearer {OWNER}"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    server.close().await.unwrap();
    let output = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
    assert!(!output.contains("private-example"));
    assert!(!output.contains(OWNER));
    assert!(output.contains("request_completed"));
    store.close().await.unwrap();
}
#[test]
fn generated_openapi() {
    expectorate::assert_contents(
        "openapi/api.json",
        &format!(
            "{}\n",
            serde_json::to_string_pretty(&api::openapi().unwrap()).unwrap()
        ),
    );
}
#[tokio::test]
async fn summary_counts_archived_and_completed_separately() {
    let f = Fixture::new().await;
    let item = f.create("example-filter").await;
    let completed: Item = complete(&f, &item, "summary").await.json().await.unwrap();
    f.store
        .archive(&item.id, completed.revision, true, Management::Owner)
        .await
        .unwrap();
    let summary: Summary = f
        .client
        .get(format!("{}/v1/summary", f.origin))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(summary.active, 0);
    assert_eq!(summary.completed, 1);
    f.finish().await;
}

async fn reorderable(f: &Fixture, id: &str) -> Item {
    let item = f.create(id).await;
    f.store
        .update(
            &item.id,
            item.revision,
            UpdateItem {
                reorder_url: Change(Some(Some("https://example.invalid/replacement".into()))),
                specs: Change(Some(vec![home_maintenance::models::Spec {
                    label: "Size".into(),
                    value: "Demonstration medium".into(),
                }])),
                resources: Change(Some(vec![home_maintenance::models::Resource {
                    label: "Instructions".into(),
                    url: "https://example.invalid/instructions".into(),
                }])),
                ..Default::default()
            },
            Management::Owner,
        )
        .await
        .unwrap()
}

async fn reorder(f: &Fixture, item: &Item, key: &str) -> Response {
    f.client
        .post(format!(
            "{}/v1/items/{}/reorders",
            f.origin,
            item.id.as_ref()
        ))
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-System-Actor", "ha:integration")
        .header("If-Match", format!("\"{}\"", item.revision))
        .header("Idempotency-Key", key)
        .json(&home_maintenance::models::ReorderItem::default())
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn reorder_receipts_survive_source_edits_archive_deletion_and_resolution() {
    use home_maintenance::models::{
        Reorder, ReorderReceipt, ReorderResolution, ReorderStatus, ResolveReorder,
    };
    let f = Fixture::new().await;
    let item = reorderable(&f, "example-reorder").await;
    let before = serde_json::to_vec(&f.get(item.id.as_ref()).await).unwrap();
    let response = reorder(&f, &item, "physical-press").await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let receipt: ReorderReceipt = response.json().await.unwrap();
    assert_eq!(receipt.item_id, item.id);
    assert_eq!(receipt.item_revision, item.revision);
    assert_eq!(receipt.item.name, item.definition.name);
    assert_eq!(receipt.item.summary, item.definition.summary);
    assert_eq!(receipt.item.description, item.definition.description);
    assert_eq!(receipt.item.specs, item.definition.specs);
    assert_eq!(receipt.item.resources, item.definition.resources);
    assert_eq!(
        receipt.item.reorder_url,
        "https://example.invalid/replacement"
    );
    assert_eq!(receipt.actor.key(), "system:ha:integration");
    assert_eq!(
        serde_json::to_vec(&f.get(item.id.as_ref()).await).unwrap(),
        before
    );
    assert_eq!(f.store.summary().await.unwrap().completed, 0);

    let changed = f
        .store
        .update(
            &item.id,
            item.revision,
            UpdateItem {
                name: Change(Some("Updated example task".into())),
                summary: Change(Some("Inspect a different example".into())),
                description: Change(Some(None)),
                specs: Change(Some(vec![])),
                resources: Change(Some(vec![])),
                reorder_url: Change(Some(None)),
                ..Default::default()
            },
            Management::Owner,
        )
        .await
        .unwrap();
    let replay: ReorderReceipt = reorder(&f, &item, "physical-press")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(replay, receipt);
    let archived = f
        .store
        .archive(&item.id, changed.revision, true, Management::Owner)
        .await
        .unwrap();
    let replay: ReorderReceipt = reorder(&f, &item, "physical-press")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(replay, receipt);
    let owner = Actor::System {
        id: home_maintenance::models::SystemActor::Owner,
        name: "Owner credential".into(),
    };
    let resolved = f
        .store
        .resolve_reorder(
            receipt.id,
            1,
            ResolveReorder {
                status: ReorderResolution::Dismissed,
            },
            &owner,
        )
        .await
        .unwrap();
    assert_eq!(resolved.status, ReorderStatus::Dismissed);
    assert_eq!(
        delete_item(&f, &archived).await.status(),
        StatusCode::NO_CONTENT
    );
    let response = reorder(&f, &item, "physical-press").await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.json::<ReorderReceipt>().await.unwrap(), receipt);
    let response = f
        .client
        .get(format!("{}/v1/reorders/{}", f.origin, receipt.id))
        .bearer_auth(INTEGRATION)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["etag"], "\"2\"");
    assert_eq!(response.json::<Reorder>().await.unwrap(), resolved);
    assert!(
        f.store
            .reorders(ReorderStatus::Pending, None, 100)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    f.finish().await;
}

#[tokio::test]
async fn reorder_concurrency_actor_scope_and_shared_ledger_distinguish_physical_presses() {
    use home_maintenance::models::ReorderReceipt;
    let f = Fixture::new().await;
    let item = reorderable(&f, "example-concurrent-reorders").await;
    let (first, retry) = tokio::join!(reorder(&f, &item, "press-a"), reorder(&f, &item, "press-a"));
    assert_eq!(first.status(), StatusCode::CREATED);
    assert_eq!(retry.status(), StatusCode::CREATED);
    let first: ReorderReceipt = first.json().await.unwrap();
    assert_eq!(retry.json::<ReorderReceipt>().await.unwrap(), first);
    let (second, third) =
        tokio::join!(reorder(&f, &item, "press-b"), reorder(&f, &item, "press-c"));
    let second: ReorderReceipt = second.json().await.unwrap();
    let third: ReorderReceipt = third.json().await.unwrap();
    assert_ne!(first.id, second.id);
    assert_ne!(second.id, third.id);
    let endpoint = format!("{}/v1/items/{}/reorders", f.origin, item.id.as_ref());
    let owner_response = f
        .client
        .post(&endpoint)
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", item.revision))
        .header("Idempotency-Key", "press-a")
        .json(&home_maintenance::models::ReorderItem::default())
        .send()
        .await
        .unwrap();
    assert_eq!(owner_response.status(), StatusCode::CREATED);
    let owned: ReorderReceipt = owner_response.json().await.unwrap();
    assert_ne!(first.id, owned.id);
    assert_eq!(owned.actor.key(), "system:owner");
    // The same actor cannot reuse a receipt key for completion or a changed revision.
    let response = f
        .client
        .post(format!(
            "{}/v1/items/{}/completions",
            f.origin,
            item.id.as_ref()
        ))
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-System-Actor", "ha:integration")
        .header("If-Match", format!("\"{}\"", item.revision))
        .header("Idempotency-Key", "press-a")
        .json(&CompleteItem {
            occurrence_id: item.occurrence.id,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let mut changed_request = item.clone();
    changed_request.revision += 1;
    assert_eq!(
        reorder(&f, &changed_request, "press-a").await.status(),
        StatusCode::CONFLICT
    );
    let other = reorderable(&f, "example-other-reorder").await;
    assert_eq!(
        reorder(&f, &other, "press-a").await.status(),
        StatusCode::CONFLICT
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM reorders")
        .fetch_one(f.store.pool())
        .await
        .unwrap();
    assert_eq!(count, 4);
    assert_eq!(f.get(item.id.as_ref()).await.revision, item.revision);
    f.finish().await;
}

#[tokio::test]
async fn reorder_rejections_do_not_create_a_request_or_poison_a_key() {
    let f = Fixture::new().await;
    let item = f.create("example-no-reorder").await;
    let endpoint = format!("{}/v1/items/{}/reorders", f.origin, item.id.as_ref());
    let empty = home_maintenance::models::ReorderItem::default();
    for body in ["[]", "null", "\"example\""] {
        assert_eq!(
            f.client
                .post(&endpoint)
                .bearer_auth(OWNER)
                .header("If-Match", "\"1\"")
                .header("Idempotency-Key", "wrong-json-shape")
                .header("content-type", "application/json")
                .body(body)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        f.client
            .post(&endpoint)
            .json(&empty)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        f.client
            .post(&endpoint)
            .bearer_auth(INTEGRATION)
            .header("If-Match", "\"1\"")
            .header("Idempotency-Key", "untrusted")
            .json(&empty)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        f.client
            .post(&endpoint)
            .bearer_auth(OWNER)
            .header("Idempotency-Key", "missing-revision")
            .json(&empty)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PRECONDITION_REQUIRED
    );
    assert_eq!(
        f.client
            .post(&endpoint)
            .bearer_auth(OWNER)
            .header("If-Match", "\"1\"")
            .json(&empty)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        f.client
            .post(&endpoint)
            .bearer_auth(OWNER)
            .header("If-Match", "\"1\"")
            .header("Idempotency-Key", "untrusted-content")
            .header("content-type", "application/json")
            .body(r#"{"reorder_url":"https://example.invalid/forged"}"#)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        reorder(&f, &item, "retry-after-configure").await.status(),
        StatusCode::CONFLICT
    );
    let item = f
        .store
        .update(
            &item.id,
            item.revision,
            UpdateItem {
                reorder_url: Change(Some(Some("https://example.invalid/part".into()))),
                ..Default::default()
            },
            Management::Owner,
        )
        .await
        .unwrap();
    assert_eq!(
        reorder(&f, &item, "retry-after-configure").await.status(),
        StatusCode::CREATED
    );
    let mut stale = item.clone();
    stale.revision -= 1;
    assert_eq!(
        reorder(&f, &stale, "stale-press").await.status(),
        StatusCode::PRECONDITION_FAILED
    );
    let archived = f
        .store
        .archive(&item.id, item.revision, true, Management::Owner)
        .await
        .unwrap();
    assert_eq!(
        reorder(&f, &archived, "archived-press").await.status(),
        StatusCode::CONFLICT
    );
    let mut missing = item;
    missing.id = "example-missing".to_owned().try_into().unwrap();
    assert_eq!(
        reorder(&f, &missing, "missing-press").await.status(),
        StatusCode::NOT_FOUND
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM reorders")
        .fetch_one(f.store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    f.finish().await;
}

#[tokio::test]
async fn reorder_and_receipt_roll_back_together_when_the_ledger_write_fails() {
    use home_maintenance::models::ReorderReceipt;
    let f = Fixture::new().await;
    let item = reorderable(&f, "example-rollback").await;
    sqlx::query("CREATE TRIGGER fail_reorder_receipt BEFORE INSERT ON idempotency WHEN NEW.key='failing-press' BEGIN SELECT RAISE(ABORT,'test ledger unavailable'); END").execute(f.store.pool()).await.unwrap();
    assert_eq!(
        reorder(&f, &item, "failing-press").await.status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let requests: i64 = sqlx::query_scalar("SELECT count(*) FROM reorders")
        .fetch_one(f.store.pool())
        .await
        .unwrap();
    let receipts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM idempotency WHERE key='failing-press'")
            .fetch_one(f.store.pool())
            .await
            .unwrap();
    assert_eq!((requests, receipts), (0, 0));
    sqlx::query("DROP TRIGGER fail_reorder_receipt")
        .execute(f.store.pool())
        .await
        .unwrap();
    let response = reorder(&f, &item, "failing-press").await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let first: ReorderReceipt = response.json().await.unwrap();
    assert_eq!(
        reorder(&f, &item, "failing-press")
            .await
            .json::<ReorderReceipt>()
            .await
            .unwrap(),
        first
    );
    f.finish().await;
}

#[tokio::test]
async fn reorder_listing_and_terminal_resolution_are_bounded_and_concurrent_safe() {
    use home_maintenance::models::{
        Reorder, ReorderReceipt, ReorderResolution, ReorderStatus, ResolveReorder,
    };
    let f = Fixture::new().await;
    let item = reorderable(&f, "example-paged-reorders").await;
    let mut ids = Vec::new();
    for index in 0..5 {
        let receipt: ReorderReceipt = reorder(&f, &item, &format!("page-press-{index}"))
            .await
            .json()
            .await
            .unwrap();
        ids.push(receipt.id);
    }
    let list_url = format!("{}/v1/reorders", f.origin);
    let first: Page<Reorder> = f
        .client
        .get(&list_url)
        .bearer_auth(INTEGRATION)
        .query(&[("limit", "2")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        first
            .items
            .iter()
            .map(|record| record.request.id)
            .collect::<Vec<_>>(),
        ids[..2]
    );
    let cursor = first.next_page.unwrap();
    let resolution = format!("{}/v1/reorders/{}/resolution", f.origin, ids[0]);
    let fulfilled = ResolveReorder {
        status: ReorderResolution::Fulfilled,
    };
    assert_eq!(
        f.client
            .put(&resolution)
            .bearer_auth(INTEGRATION)
            .header("X-Maintenance-System-Actor", "ha:integration")
            .header("If-Match", "\"1\"")
            .json(&fulfilled)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let (one, two) = tokio::join!(
        f.client
            .put(&resolution)
            .bearer_auth(OWNER)
            .header("If-Match", "\"1\"")
            .json(&fulfilled)
            .send(),
        f.client
            .put(&resolution)
            .bearer_auth(OWNER)
            .header("If-Match", "\"1\"")
            .json(&ResolveReorder {
                status: ReorderResolution::Dismissed
            })
            .send()
    );
    let one = one.unwrap();
    let two = two.unwrap();
    assert!([one.status(), two.status()].contains(&StatusCode::OK));
    assert!([one.status(), two.status()].contains(&StatusCode::PRECONDITION_FAILED));
    let resolved = if one.status() == StatusCode::OK {
        one.json::<Reorder>().await.unwrap()
    } else {
        two.json::<Reorder>().await.unwrap()
    };
    assert_eq!(resolved.revision, 2);
    assert!(resolved.resolved_at.is_some());
    assert_eq!(resolved.resolved_by.as_ref().unwrap().key(), "system:owner");
    let same_status = match resolved.status {
        ReorderStatus::Fulfilled => ReorderResolution::Fulfilled,
        ReorderStatus::Dismissed => ReorderResolution::Dismissed,
        ReorderStatus::Pending => panic!("resolution remained pending"),
    };
    let repeated = f
        .client
        .put(&resolution)
        .bearer_auth(OWNER)
        .header("If-Match", "\"2\"")
        .json(&ResolveReorder {
            status: same_status,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(repeated.status(), StatusCode::OK);
    assert_eq!(repeated.json::<Reorder>().await.unwrap(), resolved);
    let other_status = match same_status {
        ReorderResolution::Fulfilled => ReorderResolution::Dismissed,
        ReorderResolution::Dismissed => ReorderResolution::Fulfilled,
    };
    assert_eq!(
        f.client
            .put(&resolution)
            .bearer_auth(OWNER)
            .header("If-Match", "\"2\"")
            .json(&ResolveReorder {
                status: other_status
            })
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let next: Page<Reorder> = f
        .client
        .get(&list_url)
        .bearer_auth(OWNER)
        .query(&[("limit", "2"), ("page_token", cursor.as_str())])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        next.items
            .iter()
            .map(|record| record.request.id)
            .collect::<Vec<_>>(),
        ids[2..4]
    );
    let final_page: Page<Reorder> = f
        .client
        .get(&list_url)
        .bearer_auth(OWNER)
        .query(&[
            ("limit", "2"),
            ("page_token", next.next_page.as_deref().unwrap()),
        ])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(final_page.items[0].request.id, ids[4]);
    assert!(final_page.next_page.is_none());
    for query in [
        vec![("status", "fulfilled"), ("page_token", cursor.as_str())],
        vec![("limit", "0")],
        vec![("limit", "201")],
        vec![("page_token", "invalid")],
        vec![("status", "unknown")],
    ] {
        assert_eq!(
            f.client
                .get(&list_url)
                .bearer_auth(OWNER)
                .query(&query)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    f.finish().await;
}

/// Own the real child even if an assertion fails, so tests never leave a server behind.
struct BackendProcess(std::process::Child);
impl BackendProcess {
    async fn start(database: &std::path::Path, address: SocketAddr) -> Self {
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_home-maintenance"))
            .args(["--bind", &address.to_string(), "--database"])
            .arg(database)
            .env("MAINTENANCE_API_TOKEN", OWNER)
            .env("MAINTENANCE_INTEGRATION_TOKEN", INTEGRATION)
            .env_remove("MAINTENANCE_INGRESS_BIND")
            .env_remove("SUPERVISOR_TOKEN")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut process = Self(child);
        let client = Client::new();
        for _ in 0..100 {
            assert!(
                process.0.try_wait().unwrap().is_none(),
                "backend exited during startup"
            );
            if client
                .get(format!("http://{address}/health"))
                .send()
                .await
                .is_ok_and(|response| response.status().is_success())
            {
                return process;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("backend did not become ready");
    }
    fn crash(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}
impl Drop for BackendProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn reorder_lost_response_survives_a_real_backend_process_crash_and_restart() {
    use home_maintenance::models::{Reorder, ReorderReceipt};
    use std::io::Write as _;
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("process.sqlite3");
    let store = Store::open(&database).await.unwrap();
    let mut create = input("example-process-reorder");
    create.definition.reorder_url = Some("https://example.invalid/replacement".into());
    let actor = Actor::System {
        id: home_maintenance::models::SystemActor::Owner,
        name: "Owner credential".into(),
    };
    let item = store
        .create(create, &actor, "seed-process", Management::Owner)
        .await
        .unwrap();
    store.close().await.unwrap();
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let mut process = BackendProcess::start(&database, address).await;
    let mut connection = std::net::TcpStream::connect(address).unwrap();
    write!(connection, "POST /v1/items/{}/reorders HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {INTEGRATION}\r\nX-Maintenance-System-Actor: ha:integration\r\nIf-Match: \"{}\"\r\nIdempotency-Key: lost-process-response\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}", item.id.as_ref(), item.revision).unwrap();
    connection.flush().unwrap();
    // The client never reads the response. Observe the transaction independently
    // before killing the actual process, without relying on an in-memory Store.
    let observer = Store::open(&database).await.unwrap();
    let mut committed = None;
    for _ in 0..100 {
        let receipt: Option<String> = sqlx::query_scalar("SELECT receipt FROM reorders")
            .fetch_optional(observer.pool())
            .await
            .unwrap();
        if let Some(receipt) = receipt {
            committed = Some(serde_json::from_str::<ReorderReceipt>(&receipt).unwrap());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let original = committed.expect("request was not committed");
    drop(connection);
    process.crash();
    observer.close().await.unwrap();
    let mut restarted = BackendProcess::start(&database, address).await;
    let client = Client::new();
    let response = client
        .post(format!(
            "http://{address}/v1/items/{}/reorders",
            item.id.as_ref()
        ))
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-System-Actor", "ha:integration")
        .header("If-Match", format!("\"{}\"", item.revision))
        .header("Idempotency-Key", "lost-process-response")
        .json(&home_maintenance::models::ReorderItem::default())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.json::<ReorderReceipt>().await.unwrap(), original);
    let page: Page<Reorder> = client
        .get(format!("http://{address}/v1/reorders"))
        .bearer_auth(INTEGRATION)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].request, original);
    restarted.crash();
}

fn migration_item(id: &str) -> home_maintenance::models::MigrationItem {
    use home_maintenance::models::{ItemStatus, MigrationItem, SourceRef};
    let mut definition = input(id);
    definition.due = None;
    definition.definition.schedule = Schedule::Once;
    MigrationItem {
        source: SourceRef {
            system: "example-source".into(),
            collection: "example-list".into(),
            id: format!("Opaque {id} / original"),
        },
        item: definition,
        status: ItemStatus::NeedsAction,
        archived: false,
        history: vec![],
    }
}
async fn migration_request(
    f: &Fixture,
    input: &home_maintenance::models::Migration,
    preview: bool,
    key: &str,
) -> Response {
    f.client
        .post(format!(
            "{}/v1/migrations{}",
            f.origin,
            if preview { "/preview" } else { "" }
        ))
        .bearer_auth(OWNER)
        .header("Idempotency-Key", key)
        .json(input)
        .send()
        .await
        .unwrap()
}
#[tokio::test]
async fn task_completion_lifecycles_preserve_once_standing_and_recurring_semantics() {
    use home_maintenance::models::ItemStatus;
    let f = Fixture::new().await;
    for (id, schedule) in [
        ("example-once", Schedule::Once),
        ("example-standing", Schedule::Standing),
        ("example-recurring", Schedule::new(10, 0, 0).unwrap()),
    ] {
        let mut definition = input(id);
        definition.due = if matches!(schedule, Schedule::Recurring { .. }) {
            Some(Timestamp::now().utc_date())
        } else {
            None
        };
        definition.definition.schedule = schedule;
        let response = f
            .client
            .post(format!("{}/v1/items", f.origin))
            .bearer_auth(OWNER)
            .header("Idempotency-Key", id)
            .json(&definition)
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::CREATED,
            "{}",
            response.text().await.unwrap()
        );
        let item: Item = response.json().await.unwrap();
        assert_eq!(item.occurrence.due, definition.due);
        assert_eq!(item.status, ItemStatus::NeedsAction);
        let response = complete(&f, &item, &format!("complete-{id}")).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "{}",
            response.text().await.unwrap()
        );
        let completed: Item = response.json().await.unwrap();
        let event = completed.last_completion.as_ref().unwrap();
        assert!(event.completed_at.is_some());
        assert!(event.actor.is_some());
        assert_eq!(event.previous_due, definition.due);
        match schedule {
            Schedule::Instruction => unreachable!("instructions are tested separately"),
            Schedule::Once => {
                assert_eq!(completed.status, ItemStatus::Completed);
                assert_eq!(completed.occurrence.id, item.occurrence.id);
                assert_eq!(event.next_due, None);
                assert_eq!(
                    complete(&f, &completed, "complete-closed").await.status(),
                    StatusCode::CONFLICT
                );
                assert_eq!(
                    set_step(&f, &completed, Uuid::from_u128(1), true, "check-closed")
                        .await
                        .status(),
                    StatusCode::CONFLICT
                );
            }
            Schedule::Standing => {
                assert_eq!(completed.status, ItemStatus::NeedsAction);
                assert_ne!(completed.occurrence.id, item.occurrence.id);
                assert_eq!(completed.occurrence.due, None);
                assert_eq!(event.next_due, None);
            }
            Schedule::Recurring { interval } => {
                assert_eq!(completed.status, ItemStatus::NeedsAction);
                assert_ne!(completed.occurrence.id, item.occurrence.id);
                assert_eq!(
                    completed.occurrence.due,
                    Some(
                        interval
                            .next(
                                event
                                    .completed_at
                                    .unwrap()
                                    .local_date(&completed.definition.timezone.0)
                                    .unwrap()
                            )
                            .unwrap()
                    )
                );
            }
        }
        let replay: Item = complete(&f, &item, &format!("complete-{id}"))
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_vec(&completed).unwrap(),
            serde_json::to_vec(&replay).unwrap()
        );
    }
    let summary = f.store.summary().await.unwrap();
    assert_eq!(summary.active, 2);
    assert_eq!(summary.due_soon, 1);
    assert_eq!(summary.overdue, 0);
    assert_eq!(summary.completed, 3);
    // Omitted schedule defaults to a once task, and omitted due stays unknown.
    let response = f.client.post(format!("{}/v1/items",f.origin)).bearer_auth(OWNER).header("Idempotency-Key","minimal-default")
        .header("Content-Type","application/json").body(r#"{"id":"example-default","name":"Example","summary":"Inspect example","timezone":"Etc/UTC"}"#).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let item: Item = response.json().await.unwrap();
    assert_eq!(item.definition.schedule, Schedule::Once);
    assert_eq!(item.occurrence.due, None);
    f.finish().await;
}
#[tokio::test]
async fn dated_then_unknown_pagination_and_due_clearing_are_null_safe() {
    let f = Fixture::new().await;
    for (id, due) in [
        ("example-undated-a", None),
        ("example-early", Some("2031-01-01")),
        ("example-undated-b", None),
        ("example-late", Some("2032-01-01")),
    ] {
        let mut item = input(id);
        item.due = due.map(|date| Date::parse_storage(date).unwrap());
        item.definition.schedule = Schedule::Once;
        f.store
            .create(
                item,
                &Actor::System {
                    id: home_maintenance::models::SystemActor::Owner,
                    name: "Owner credential".into(),
                },
                id,
                Management::Owner,
            )
            .await
            .unwrap();
    }
    let mut cursor = None;
    let mut ids = Vec::new();
    loop {
        let mut request = f
            .client
            .get(format!("{}/v1/items?limit=1", f.origin))
            .bearer_auth(OWNER);
        if let Some(value) = &cursor {
            request = request.query(&[("page_token", value)]);
        }
        let page: Page<Item> = request
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        ids.extend(page.items.iter().map(|item| item.id.as_ref().to_owned()));
        cursor = page.next_page;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        ids,
        [
            "example-early",
            "example-late",
            "example-undated-a",
            "example-undated-b"
        ]
    );
    let early = f.get("example-early").await;
    let response = f
        .client
        .patch(format!("{}/v1/items/example-early", f.origin))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", early.revision))
        .json(&UpdateItem {
            due: Change(Some(None)),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cleared: Item = response.json().await.unwrap();
    assert_eq!(cleared.occurrence.due, None);
    assert_eq!(f.store.summary().await.unwrap().active, 4);
    f.finish().await;
}
#[tokio::test]
async fn migration_preview_apply_history_and_replays_preserve_known_and_unknown_facts() {
    use home_maintenance::models::{
        ImportedCompletion, ItemStatus, Migration, MigrationAction, MigrationReport, SourceRef,
    };
    let f = Fixture::new().await;
    let mut active = migration_item("example-migrated");
    active.item.definition.schedule = Schedule::Standing;
    let known_time = "2025-02-03T04:05:06+02:00".parse::<Timestamp>().unwrap();
    let event_id = Uuid::from_u128(1234);
    let event_occurrence = Uuid::from_u128(5678);
    active.history = vec![
        ImportedCompletion {
            id: Some(event_id),
            occurrence_id: Some(event_occurrence),
            source: Some(SourceRef {
                system: "example-source".into(),
                collection: "history".into(),
                id: "Original event / AbC".into(),
            }),
            completed_at: Some(known_time),
            ..Default::default()
        },
        ImportedCompletion::default(),
    ];
    let mut closed = migration_item("example-closed");
    closed.status = ItemStatus::Completed;
    let input = Migration {
        items: vec![active.clone(), closed.clone()],
    };
    let preview = migration_request(&f, &input, true, "unused-preview").await;
    assert_eq!(preview.status(), StatusCode::OK);
    assert_eq!(preview.headers()["cache-control"], "no-store");
    let preview: MigrationReport = preview.json().await.unwrap();
    assert!(preview.applicable);
    assert!(
        preview
            .items
            .iter()
            .all(|item| item.action == MigrationAction::Created)
    );
    for (table, query) in [
        ("items", "SELECT count(*) FROM items"),
        ("completions", "SELECT count(*) FROM completions"),
        (
            "migration_sources",
            "SELECT count(*) FROM migration_sources",
        ),
        ("idempotency", "SELECT count(*) FROM idempotency"),
    ] {
        let rows: i64 = sqlx::query_scalar(query)
            .fetch_one(f.store.pool())
            .await
            .unwrap();
        assert_eq!(rows, 0, "preview wrote {table}");
    }
    // Concurrent retries model a response lost before the client could receive it.
    let (first, retry) = tokio::join!(
        migration_request(&f, &input, false, "migration-attempt"),
        migration_request(&f, &input, false, "migration-attempt")
    );
    assert_eq!(first.status(), StatusCode::CREATED);
    assert_eq!(retry.status(), StatusCode::CREATED);
    let receipt: MigrationReport = first.json().await.unwrap();
    assert_eq!(receipt, retry.json::<MigrationReport>().await.unwrap());
    let item = f.get("example-migrated").await;
    assert_eq!(item.source, Some(active.source));
    assert_eq!(item.status, ItemStatus::NeedsAction);
    assert_eq!(item.occurrence.due, None);
    let newest = item.last_completion.as_ref().unwrap();
    assert_eq!(newest.completed_at, None);
    assert_eq!(newest.actor, None);
    assert_eq!(newest.occurrence_id, None);
    assert_eq!(newest.previous_due, None);
    assert_eq!(newest.next_due, None);
    let page: Page<Completion> = f
        .client
        .get(format!("{}/v1/items/example-migrated/events", f.origin))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    let known = &page.items[1];
    assert_eq!(known.id, event_id);
    assert_eq!(known.occurrence_id, Some(event_occurrence));
    assert_eq!(known.completed_at, Some(known_time));
    assert_eq!(known.actor, None);
    assert_eq!(known.source, active.history[0].source);
    let completed = f.get("example-closed").await;
    assert_eq!(completed.status, ItemStatus::Completed);
    assert_eq!(completed.occurrence.due, None);
    assert!(completed.last_completion.is_none());
    let history: Page<Completion> = f
        .client
        .get(format!("{}/v1/items/example-closed/events", f.origin))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(history.items.is_empty());
    assert_eq!(
        complete(&f, &completed, "closed-no-event").await.status(),
        StatusCode::CONFLICT
    );
    let summary = f.store.summary().await.unwrap();
    assert_eq!(summary.active, 1);
    assert_eq!(summary.completed, 2);
    assert_eq!(summary.overdue, 0);
    assert_eq!(summary.due_soon, 0);
    let unchanged: MigrationReport = migration_request(&f, &input, true, "unused")
        .await
        .json()
        .await
        .unwrap();
    assert!(
        unchanged
            .items
            .iter()
            .all(|item| item.action == MigrationAction::Unchanged)
    );
    f.store
        .update(
            &item.id,
            item.revision,
            UpdateItem {
                name: Change(Some("Edited current item".into())),
                ..Default::default()
            },
            Management::Owner,
        )
        .await
        .unwrap();
    let replay: MigrationReport = migration_request(&f, &input, false, "migration-attempt")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(replay, receipt);
    let fresh: MigrationReport = migration_request(&f, &input, false, "migration-again")
        .await
        .json()
        .await
        .unwrap();
    assert!(
        fresh
            .items
            .iter()
            .all(|item| item.action == MigrationAction::Unchanged)
    );
    assert_eq!(
        f.get("example-migrated").await.definition.name,
        "Edited current item"
    );
    let mut changed = input.clone();
    changed.items[0].item.definition.summary = "Changed migration content".into();
    assert_eq!(
        migration_request(&f, &changed, false, "migration-attempt")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    let conflicting: MigrationReport = migration_request(&f, &changed, true, "unused")
        .await
        .json()
        .await
        .unwrap();
    assert!(!conflicting.applicable);
    assert_eq!(conflicting.items[0].action, MigrationAction::Conflict);
    assert_eq!(
        migration_request(&f, &changed, false, "different-migration")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    let mut colliding_history = migration_item("example-history-collision");
    colliding_history.history = vec![active.history[0].clone()];
    let colliding_history = Migration {
        items: vec![colliding_history],
    };
    let conflict: MigrationReport = migration_request(&f, &colliding_history, true, "unused")
        .await
        .json()
        .await
        .unwrap();
    assert!(!conflict.applicable);
    assert!(
        conflict.items[0]
            .conflicts
            .iter()
            .any(|reason| reason == "event id already exists")
    );
    assert!(
        conflict.items[0]
            .conflicts
            .iter()
            .any(|reason| reason == "event occurrence id already exists")
    );
    assert!(
        conflict.items[0]
            .conflicts
            .iter()
            .any(|reason| reason == "event source identity already exists")
    );
    assert_eq!(
        migration_request(&f, &colliding_history, false, "collision-with-history")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    // A cold reopen retains mapping and immutable receipts after current item edits.
    let database = f.directory.path().join("maintenance.sqlite3");
    f.server.close().await.unwrap();
    f.store.close().await.unwrap();
    let reopened = Store::open(&database).await.unwrap();
    let owner = Actor::System {
        id: home_maintenance::models::SystemActor::Owner,
        name: "Owner credential".into(),
    };
    assert_eq!(
        reopened
            .migrate(
                input.clone(),
                &owner,
                "migration-attempt",
                Management::Owner
            )
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(
        reopened
            .events(&item.id, None, 100)
            .await
            .unwrap()
            .items
            .len(),
        2
    );
    reopened.close().await.unwrap();
}
#[tokio::test]
async fn migration_conflicts_are_batched_atomic_and_cannot_claim_a_live_occurrence() {
    use home_maintenance::models::{ImportedCompletion, Migration, MigrationReport};
    let f = Fixture::new().await;
    let existing = f.create("example-existing").await;
    let mut claimed = migration_item("example-claim");
    claimed.history.push(ImportedCompletion {
        occurrence_id: Some(existing.occurrence.id),
        ..Default::default()
    });
    let attempt = Migration {
        items: vec![migration_item("example-before-conflict"), claimed],
    };
    let preview: MigrationReport = migration_request(&f, &attempt, true, "unused")
        .await
        .json()
        .await
        .unwrap();
    assert!(!preview.applicable);
    assert!(
        preview.items[1]
            .conflicts
            .iter()
            .any(|reason| reason.contains("event occurrence id already exists"))
    );
    assert_eq!(
        migration_request(&f, &attempt, false, "claim-attempt")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert!(matches!(
        f.store.get(&attempt.items[0].item.id).await,
        Err(home_maintenance::error::Error::NotFound)
    ));
    assert_eq!(
        complete(&f, &existing, "existing-still-completable")
            .await
            .status(),
        StatusCode::OK
    );
    let mut duplicate = migration_item("example-duplicate");
    let repeated = Uuid::from_u128(999);
    duplicate.history = vec![
        ImportedCompletion {
            id: Some(repeated),
            ..Default::default()
        },
        ImportedCompletion {
            id: Some(repeated),
            ..Default::default()
        },
    ];
    let duplicate = Migration {
        items: vec![duplicate],
    };
    let report: MigrationReport = migration_request(&f, &duplicate, true, "unused")
        .await
        .json()
        .await
        .unwrap();
    assert!(!report.applicable);
    assert_eq!(
        migration_request(&f, &duplicate, false, "duplicate-event")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    let first = Migration {
        items: vec![migration_item("example-raced")],
    };
    assert!(
        migration_request(&f, &first, true, "unused")
            .await
            .json::<MigrationReport>()
            .await
            .unwrap()
            .applicable
    );
    f.create("example-raced").await;
    assert_eq!(
        migration_request(&f, &first, false, "stale-preview")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    let duplicated = Migration {
        items: vec![
            migration_item("example-source-collision"),
            migration_item("example-source-collision"),
        ],
    };
    assert!(
        !migration_request(&f, &duplicated, true, "unused")
            .await
            .json::<MigrationReport>()
            .await
            .unwrap()
            .applicable
    );
    f.finish().await;
}
#[tokio::test]
async fn migration_requires_admin_and_validates_before_writing() {
    use home_maintenance::models::Migration;
    let f = Fixture::new().await;
    let input = Migration {
        items: vec![migration_item("example-auth")],
    };
    for path in ["migrations", "migrations/preview"] {
        let response = f
            .client
            .post(format!("{}/v1/{path}", f.origin))
            .bearer_auth(INTEGRATION)
            .header("X-Maintenance-System-Actor", "ha:integration")
            .header("Idempotency-Key", "forbidden-migration")
            .json(&input)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(
        f.client
            .post(format!("{}/v1/migrations", f.origin))
            .bearer_auth(OWNER)
            .json(&input)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let invalid = Migration { items: vec![] };
    assert_eq!(
        migration_request(&f, &invalid, false, "invalid-migration")
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(f.store.list(false, None, 200).await.unwrap().items.len(), 0);
    f.finish().await;
}

#[tokio::test]
async fn simultaneous_migrations_cannot_overwrite_one_target_or_duplicate_history() {
    use home_maintenance::models::{
        ImportedCompletion, Migration, MigrationAction, MigrationReport,
    };
    let f = Fixture::new().await;
    let mut original = migration_item("example-concurrent");
    original.history.push(ImportedCompletion::default());
    let input = Migration {
        items: vec![original.clone()],
    };
    let (first, second) = tokio::join!(
        migration_request(&f, &input, false, "concurrent-first"),
        migration_request(&f, &input, false, "concurrent-second")
    );
    assert_eq!(first.status(), StatusCode::CREATED);
    assert_eq!(second.status(), StatusCode::CREATED);
    let first: MigrationReport = first.json().await.unwrap();
    let second: MigrationReport = second.json().await.unwrap();
    assert_ne!(first.items[0].action, second.items[0].action);
    assert!([first.items[0].action, second.items[0].action].contains(&MigrationAction::Created));
    assert!([first.items[0].action, second.items[0].action].contains(&MigrationAction::Unchanged));
    assert_eq!(
        f.store
            .events(&original.item.id, None, 100)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(f.store.list(false, None, 100).await.unwrap().items.len(), 1);
    f.finish().await;
}

fn instruction_input(id: &str) -> CreateItem {
    let mut item = input(id);
    item.definition.schedule = Schedule::Instruction;
    item.definition.checklist.clear();
    item.due = None;
    item
}

#[tokio::test]
async fn recurring_due_is_required_at_every_definition_write_boundary() {
    use home_maintenance::models::{Migration, MigrationAction, MigrationReport};
    let f = Fixture::new().await;
    let mut recurring = input("example-no-first-date");
    recurring.due = None;
    for body in [
        serde_json::to_string(&recurring).unwrap(),
        r#"{"id":"example-omitted-date","name":"Example","summary":"Inspect example","timezone":"Pacific/Kiritimati","schedule":{"kind":"recurring","interval":{"days":1,"months":0,"years":0}}}"#.into(),
    ] {
        let response = f.client.post(format!("{}/v1/items", f.origin)).bearer_auth(OWNER)
            .header("Idempotency-Key", "reject-no-date").header("Content-Type", "application/json")
            .body(body).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let response = f
        .client
        .post(format!("{}/v1/imports", f.origin))
        .bearer_auth(OWNER)
        .json(&ImportCatalog {
            items: vec![input("example-valid-in-batch"), recurring.clone()],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(
        f.store
            .list(false, None, 100)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM idempotency")
        .fetch_one(f.store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);

    let mut source = migration_item("example-no-first-date");
    source.item = recurring;
    let migration = Migration {
        items: vec![source],
    };
    let report: MigrationReport = migration_request(&f, &migration, true, "preview")
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!report.applicable);
    assert_eq!(report.items[0].action, MigrationAction::Conflict);
    assert!(
        report.items[0]
            .conflicts
            .iter()
            .any(|conflict| conflict == "recurring tasks require a due date")
    );
    assert_eq!(
        migration_request(&f, &migration, false, "reject-migration")
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert!(
        f.store
            .list(false, None, 100)
            .await
            .unwrap()
            .items
            .is_empty()
    );

    let current = f.create("example-dated-task").await;
    let response = f
        .client
        .patch(format!("{}/v1/items/{}", f.origin, current.id.as_ref()))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", current.revision))
        .json(&UpdateItem {
            due: Change(Some(None)),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(f.get(current.id.as_ref()).await.revision, current.revision);

    let mut undated = input("example-undated-once");
    undated.definition.schedule = Schedule::Once;
    undated.due = None;
    let undated: Item = f
        .client
        .post(format!("{}/v1/items", f.origin))
        .bearer_auth(OWNER)
        .header("Idempotency-Key", "undated-once")
        .json(&undated)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let schedule = Schedule::new(0, 1, 0).unwrap();
    let conversion = UpdateItem {
        schedule: Change(Some(schedule)),
        ..Default::default()
    };
    let response = f
        .client
        .patch(format!("{}/v1/items/{}", f.origin, undated.id.as_ref()))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", undated.revision))
        .json(&conversion)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        f.get(undated.id.as_ref()).await.definition.schedule,
        Schedule::Once
    );
    let zone = TimeZone::try_from("Pacific/Kiritimati".to_owned()).unwrap();
    let today = Timestamp::now().local_date(&zone.0).unwrap();
    let response = f
        .client
        .patch(format!("{}/v1/items/{}", f.origin, undated.id.as_ref()))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", undated.revision))
        .json(&UpdateItem {
            schedule: Change(Some(schedule)),
            timezone: Change(Some(zone.clone())),
            due: Change(Some(Some(today))),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let updated: Item = response.json().await.unwrap();
    assert_eq!(updated.occurrence.due, Some(today));
    assert_eq!(
        String::from(updated.definition.timezone),
        String::from(zone)
    );
    f.finish().await;
}

#[tokio::test]
async fn instructions_are_reference_records_that_only_the_owner_can_manage() {
    use home_maintenance::models::{Migration, ReorderItem, SourceRef};
    let f = Fixture::new().await;
    let definition = instruction_input("example-instruction");
    let item: Item = f
        .client
        .post(format!("{}/v1/items", f.origin))
        .bearer_auth(OWNER)
        .header("Idempotency-Key", "owner-instruction")
        .json(&definition)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(f.store.summary().await.unwrap().active, 0);
    assert_eq!(f.store.list(false, None, 100).await.unwrap().items.len(), 1);
    for response in [
        complete(&f, &item, "never-complete").await,
        set_step(&f, &item, Uuid::from_u128(1), true, "never-check").await,
        f.client
            .post(format!(
                "{}/v1/items/{}/reorders",
                f.origin,
                item.id.as_ref()
            ))
            .bearer_auth(OWNER)
            .header("Idempotency-Key", "never-reorder")
            .header("If-Match", format!("\"{}\"", item.revision))
            .json(&ReorderItem::default())
            .send()
            .await
            .unwrap(),
    ] {
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }
    assert!(
        f.store
            .events(&item.id, None, 100)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(f.get(item.id.as_ref()).await.revision, item.revision);

    // A normal HA administrator can manage tasks, but has no instruction authority.
    let admin = || {
        f.client
            .patch(format!("{}/v1/items/{}", f.origin, item.id.as_ref()))
            .bearer_auth(INTEGRATION)
            .header("X-Maintenance-Actor-Id", "ha:example-admin")
            .header("X-Maintenance-Admin", "true")
            .header("If-Match", format!("\"{}\"", item.revision))
    };
    for patch in [
        UpdateItem {
            summary: Change(Some("Changed wording".into())),
            ..Default::default()
        },
        UpdateItem {
            schedule: Change(Some(Schedule::Once)),
            ..Default::default()
        },
    ] {
        assert_eq!(
            admin().json(&patch).send().await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
    for method in [reqwest::Method::PUT, reqwest::Method::DELETE] {
        let response = f
            .client
            .request(
                method,
                format!("{}/v1/items/{}/archive", f.origin, item.id.as_ref()),
            )
            .bearer_auth(INTEGRATION)
            .header("X-Maintenance-Actor-Id", "ha:example-admin")
            .header("X-Maintenance-Admin", "true")
            .header("If-Match", format!("\"{}\"", item.revision))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let mut new_instruction = definition.clone();
    new_instruction.id = "example-instruction-two".to_owned().try_into().unwrap();
    let mut migrated = migration_item("example-instruction-two");
    migrated.item = new_instruction.clone();
    migrated.source = SourceRef {
        system: "example".into(),
        collection: "instructions".into(),
        id: "two".into(),
    };
    for (route, body) in [
        ("items", serde_json::to_string(&new_instruction).unwrap()),
        (
            "imports",
            serde_json::to_string(&ImportCatalog {
                items: vec![new_instruction],
            })
            .unwrap(),
        ),
        (
            "migrations",
            serde_json::to_string(&Migration {
                items: vec![migrated],
            })
            .unwrap(),
        ),
    ] {
        let response = f
            .client
            .post(format!("{}/v1/{route}", f.origin))
            .bearer_auth(INTEGRATION)
            .header("X-Maintenance-Actor-Id", "ha:example-admin")
            .header("X-Maintenance-Admin", "true")
            .header("Idempotency-Key", "no-instruction-management")
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let task = f.create("example-conversion-task").await;
    let response = f
        .client
        .patch(format!("{}/v1/items/{}", f.origin, task.id.as_ref()))
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-Actor-Id", "ha:example-admin")
        .header("X-Maintenance-Admin", "true")
        .header("If-Match", format!("\"{}\"", task.revision))
        .json(&UpdateItem {
            schedule: Change(Some(Schedule::Instruction)),
            due: Change(Some(None)),
            checklist: Change(Some(vec![])),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // A verified HA owner may edit, remove reversibly, and restore the instruction.
    let edited: Item = admin()
        .header("X-Maintenance-Owner", "true")
        .json(&UpdateItem {
            description: Change(Some(Some("Keep this instruction visible.".into()))),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let archived: Item = f
        .client
        .put(format!(
            "{}/v1/items/{}/archive",
            f.origin,
            item.id.as_ref()
        ))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", edited.revision))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(archived.archived);
    let restored: Item = f
        .client
        .delete(format!(
            "{}/v1/items/{}/archive",
            f.origin,
            item.id.as_ref()
        ))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", archived.revision))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!restored.archived);
    assert_eq!(restored.definition.schedule, Schedule::Instruction);
    f.finish().await;
}

#[tokio::test]
async fn owner_capability_requires_verified_identity_and_ingress_presence() {
    let f = Fixture::new().await;
    let context = Context::new(f.store.clone(), OWNER).with_integration(INTEGRATION);
    let api = api::start(([127, 0, 0, 1], 0).into(), Arc::new(context.clone())).unwrap();
    let ingress = api::start(
        ([127, 0, 0, 1], 0).into(),
        Arc::new(context.for_ingress(IpAddr::V4(Ipv4Addr::LOCALHOST))),
    )
    .unwrap();
    let api_origin = format!("http://{}", api.local_addr());
    let ingress_origin = format!("http://{}", ingress.local_addr());
    for (actor, admin, owner) in [
        (None, true, true),
        (Some("ha:example-owner"), false, true),
        (Some("ha:example-admin"), true, false),
    ] {
        let mut request = f
            .client
            .get(format!("{api_origin}/v1/system"))
            .bearer_auth(INTEGRATION)
            .header("X-Maintenance-Admin", admin.to_string())
            .header("X-Maintenance-Owner", owner.to_string());
        if let Some(actor) = actor {
            request = request.header("X-Maintenance-Actor-Id", actor);
        }
        let system: System = request
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!system.can_manage_instructions);
    }
    let instruction = instruction_input("example-ingress-instruction");
    let ingress_write = |identity: &str| {
        f.client
            .post(format!("{ingress_origin}/v1/items"))
            .header("X-Remote-User-Id", identity)
            .header("X-Maintenance-Owner", "true")
            .header("X-Maintenance-Request", "1")
            .header("Idempotency-Key", "ingress-instruction")
            .json(&instruction)
    };
    assert_eq!(
        ingress_write("example-owner")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let report = home_maintenance::installation::PresenceReport {
        version: env!("CARGO_PKG_VERSION").into(),
        backup: Default::default(),
        owner_id: Some("example-owner".into()),
    };
    let response = f
        .client
        .post(format!("{api_origin}/v1/integration/presence"))
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-System-Actor", "ha:integration")
        .json(&report)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        ingress_write("example-admin")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let response = ingress_write("example-owner").send().await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let system: System = f
        .client
        .get(format!("{ingress_origin}/v1/system"))
        .header("X-Remote-User-Id", "example-owner")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(system.can_manage_instructions);
    let response = f
        .client
        .post(format!("{api_origin}/v1/integration/presence"))
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-System-Actor", "ha:integration")
        .json(&home_maintenance::installation::PresenceReport {
            owner_id: None,
            ..report
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let system: System = f
        .client
        .get(format!("{ingress_origin}/v1/system"))
        .header("X-Remote-User-Id", "example-owner")
        .header("X-Maintenance-Owner", "true")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!system.can_manage_instructions);
    ingress.close().await.unwrap();
    api.close().await.unwrap();
    f.finish().await;
}

#[tokio::test]
async fn instruction_constraints_and_transactional_management_prevent_bypasses() {
    use home_maintenance::models::{ItemStatus, Migration, MigrationReport};
    let f = Fixture::new().await;
    let valid = instruction_input("example-guarded-instruction");
    let mut dated = valid.clone();
    dated.due = Some(Timestamp::now().utc_date());
    let mut checked = valid.clone();
    checked.definition.checklist = input("unused").definition.checklist;
    let mut reordered = valid.clone();
    reordered.definition.reorder_url = Some("https://example.com/part".into());
    for invalid in [dated, checked, reordered] {
        let response = f
            .client
            .post(format!("{}/v1/items", f.origin))
            .bearer_auth(OWNER)
            .header("Idempotency-Key", "reject-instruction-state")
            .json(&invalid)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let mut migrated = migration_item(valid.id.as_ref());
    migrated.item = valid.clone();
    migrated.status = ItemStatus::Completed;
    let migration = Migration {
        items: vec![migrated],
    };
    let report: MigrationReport = migration_request(&f, &migration, true, "closed-preview")
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!report.applicable);
    assert_eq!(
        migration_request(&f, &migration, false, "closed-apply")
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let item: Item = f
        .client
        .post(format!("{}/v1/items", f.origin))
        .bearer_auth(OWNER)
        .header("Idempotency-Key", "guarded-instruction")
        .json(&valid)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let owner = f
        .client
        .patch(format!("{}/v1/items/{}", f.origin, item.id.as_ref()))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", item.revision))
        .json(&UpdateItem {
            schedule: Change(Some(Schedule::Once)),
            ..Default::default()
        });
    let admin = f
        .client
        .patch(format!("{}/v1/items/{}", f.origin, item.id.as_ref()))
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-Actor-Id", "ha:example-admin")
        .header("X-Maintenance-Admin", "true")
        .header("If-Match", format!("\"{}\"", item.revision))
        .json(&UpdateItem {
            summary: Change(Some("Unauthorized edit".into())),
            ..Default::default()
        });
    let (owner, admin) = tokio::join!(owner.send(), admin.send());
    assert_eq!(owner.unwrap().status(), StatusCode::OK);
    assert!(
        [StatusCode::FORBIDDEN, StatusCode::PRECONDITION_FAILED].contains(&admin.unwrap().status())
    );
    assert_eq!(
        f.get(item.id.as_ref()).await.definition.summary,
        valid.definition.summary
    );
    let current = f.get(item.id.as_ref()).await;
    let owner = f
        .client
        .patch(format!("{}/v1/items/{}", f.origin, item.id.as_ref()))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", current.revision))
        .json(&UpdateItem {
            schedule: Change(Some(Schedule::Instruction)),
            ..Default::default()
        });
    let admin = f
        .client
        .put(format!(
            "{}/v1/items/{}/archive",
            f.origin,
            item.id.as_ref()
        ))
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-Actor-Id", "ha:example-admin")
        .header("X-Maintenance-Admin", "true")
        .header("If-Match", format!("\"{}\"", current.revision));
    let (owner, admin) = tokio::join!(owner.send(), admin.send());
    let owner = owner.unwrap().status();
    let admin = admin.unwrap().status();
    match (owner, admin) {
        (StatusCode::OK, StatusCode::FORBIDDEN) => {
            let current = f.get(item.id.as_ref()).await;
            assert!(!current.archived);
            assert_eq!(current.definition.schedule, Schedule::Instruction);
        }
        (StatusCode::PRECONDITION_FAILED, StatusCode::OK) => {
            let current = f.get(item.id.as_ref()).await;
            assert!(current.archived);
            assert_eq!(current.definition.schedule, Schedule::Once);
        }
        other => panic!("unexpected concurrent results: {other:?}"),
    }
    f.finish().await;
}

fn example_ha_reference(
    kind: home_maintenance::home_assistant::ReferenceKind,
    id: &str,
) -> home_maintenance::home_assistant::HomeAssistantReference {
    home_maintenance::home_assistant::HomeAssistantReference {
        kind,
        instance_id: "example-instance".to_owned().try_into().unwrap(),
        id: id.to_owned().try_into().unwrap(),
    }
}

fn example_registry() -> home_maintenance::home_assistant::RegistrySnapshot {
    use home_maintenance::home_assistant::{RegistryArea, RegistryAvailability, RegistryTarget};
    home_maintenance::home_assistant::RegistrySnapshot {
        instance_id: "example-instance".to_owned().try_into().unwrap(),
        base_url: Some("https://example.invalid".to_owned().try_into().unwrap()),
        targets: vec![
            RegistryTarget::Device {
                area: Some(RegistryArea {
                    id: "example_area".into(),
                    name: "Example area".into(),
                }),
                availability: RegistryAvailability::Online,
                id: "example-device".to_owned().try_into().unwrap(),
                name: "Example device".into(),
                disabled: false,
            },
            RegistryTarget::Entity {
                area: None,
                availability: Default::default(),
                id: "example-entity".to_owned().try_into().unwrap(),
                name: "Example measurement".into(),
                disabled: false,
                entity_id: "sensor.example_measurement".to_owned().try_into().unwrap(),
                device_id: Some("example-device".to_owned().try_into().unwrap()),
            },
        ],
    }
}

async fn publish_registry(
    f: &Fixture,
    report: &home_maintenance::home_assistant::RegistryReport,
) -> Response {
    f.client
        .put(format!("{}/v1/integration/registry", f.origin))
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-System-Actor", "ha:integration")
        .json(report)
        .send()
        .await
        .unwrap()
}
async fn get_registry(f: &Fixture) -> home_maintenance::home_assistant::RegistryCatalog {
    f.client
        .get(format!("{}/v1/home-assistant/registry", f.origin))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn equipment_link_snapshot_is_complete_instance_scoped_and_integration_only() {
    use home_maintenance::{
        equipment::{
            EquipmentCatalog, EquipmentDetails, EquipmentImport, EquipmentImportApply,
            EquipmentInput,
        },
        home_assistant::{EquipmentLinks, HomeAssistantReference, ReferenceKind},
    };

    let f = Fixture::new().await;
    let linked = example_ha_reference(ReferenceKind::Device, "example-device");
    let entity = example_ha_reference(ReferenceKind::Entity, "example-entity");
    let archived = example_ha_reference(ReferenceKind::Device, "example-archived-device");
    let foreign = HomeAssistantReference {
        instance_id: "another-instance".to_owned().try_into().unwrap(),
        ..linked.clone()
    };
    let record = |id: &str, links| EquipmentInput {
        id: id.to_owned().try_into().unwrap(),
        details: EquipmentDetails {
            name: "Example equipment".into(),
            category: None,
            location: None,
            manufacturer: None,
            model: None,
            serial: None,
            status: Default::default(),
            part_of: None,
            specs: vec![],
            resources: vec![],
            reorder_url: None,
            home_assistant: links,
        },
        item_ids: vec![],
        photo_sha256: None,
        product_id: None,
        overrides: None,
    };
    let active = vec![
        record(
            "example-link-one",
            vec![linked.clone(), entity.clone(), foreign],
        ),
        record("example-link-two", vec![linked.clone()]),
    ];
    let actor = Actor::User {
        id: "example-owner".into(),
        name: "Example owner".into(),
    };
    let mut initial = active.clone();
    initial.push(record("example-archive", vec![archived]));
    for (key, equipment) in [("create-example", initial), ("archive-example", active)] {
        let catalog = EquipmentCatalog {
            equipment,
            products: vec![],
        };
        let preview = f
            .store
            .preview_equipment_import(EquipmentImport {
                catalog: catalog.clone(),
                archive_missing: true,
            })
            .await
            .unwrap();
        f.store
            .apply_equipment_import(
                EquipmentImportApply {
                    input: EquipmentImport {
                        catalog,
                        archive_missing: true,
                    },
                    preview_token: preview.preview_token,
                },
                &actor,
                key,
            )
            .await
            .unwrap();
    }

    let url = format!(
        "{}/v1/integration/equipment-links?instance_id=example-instance",
        f.origin
    );
    for (token, system) in [(OWNER, "ha:integration"), (INTEGRATION, "ha:automation")] {
        let response = f
            .client
            .get(&url)
            .bearer_auth(token)
            .header("X-Maintenance-System-Actor", system)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let response = f
        .client
        .get(url)
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-System-Actor", "ha:integration")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let snapshot: EquipmentLinks = response.json().await.unwrap();
    assert_eq!(snapshot.instance_id, linked.instance_id);
    assert_eq!(snapshot.references, [linked, entity]);
    f.finish().await;
}

#[tokio::test]
async fn home_assistant_references_are_scoped_many_to_many_and_preserved_by_item_lifecycle() {
    use home_maintenance::home_assistant::{ReferenceKind, RegistryCatalog};
    let f = Fixture::new().await;
    let references = vec![
        example_ha_reference(ReferenceKind::Device, "example-device"),
        example_ha_reference(ReferenceKind::Entity, "example-entity"),
    ];
    let mut first = input("example-linked-first");
    first.definition.home_assistant = references.clone();
    let response = f
        .client
        .post(format!("{}/v1/items", f.origin))
        .bearer_auth(OWNER)
        .header("Idempotency-Key", "linked-first")
        .json(&first)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let item: Item = response.json().await.unwrap();
    assert_eq!(item.definition.home_assistant, references);
    assert_eq!(get_registry(&f).await, RegistryCatalog::NotConnected); // Offline definitions remain valid.
    let mut changed_request = first.clone();
    changed_request.definition.home_assistant[0].id =
        "different-device".to_owned().try_into().unwrap();
    assert_eq!(
        f.client
            .post(format!("{}/v1/items", f.origin))
            .bearer_auth(OWNER)
            .header("Idempotency-Key", "linked-first")
            .json(&changed_request)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let mut second = first.clone();
    second.id = "example-linked-second".to_owned().try_into().unwrap();
    let imported: Page<Item> = f
        .client
        .post(format!("{}/v1/imports", f.origin))
        .bearer_auth(OWNER)
        .json(&ImportCatalog {
            items: vec![second],
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(imported.items[0].definition.home_assistant, references);
    let mut migrated = migration_item("example-linked-migrated");
    migrated.item.definition.home_assistant = references.clone();
    let response = migration_request(
        &f,
        &home_maintenance::models::Migration {
            items: vec![migrated],
        },
        false,
        "linked-migration",
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(
        f.get("example-linked-migrated")
            .await
            .definition
            .home_assistant,
        references
    );
    let edited: Item = f
        .client
        .patch(format!("{}/v1/items/{}", f.origin, item.id.as_ref()))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", item.revision))
        .json(&UpdateItem {
            summary: Change(Some("Updated linked task".into())),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(edited.definition.home_assistant, references);
    let completed: Item = complete(&f, &edited, "linked-completion")
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(completed.definition.home_assistant, references);
    let archived: Item = f
        .client
        .put(format!(
            "{}/v1/items/{}/archive",
            f.origin,
            item.id.as_ref()
        ))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", completed.revision))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(archived.definition.home_assistant, references);
    let restored: Item = f
        .client
        .delete(format!(
            "{}/v1/items/{}/archive",
            f.origin,
            item.id.as_ref()
        ))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", archived.revision))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(restored.definition.home_assistant, references);
    assert_eq!(
        publish_registry(
            &f,
            &home_maintenance::home_assistant::RegistryReport::Ready(example_registry())
        )
        .await
        .status(),
        StatusCode::NO_CONTENT
    );
    f.server.close().await.unwrap();
    f.store.close().await.unwrap();
    let reopened = Store::open(&f.directory.path().join("maintenance.sqlite3"))
        .await
        .unwrap();
    let persisted = reopened.get(&item.id).await.unwrap();
    assert_eq!(persisted.definition.home_assistant, references);
    assert_eq!(persisted.revision, restored.revision);
    let restarted = api::start(
        ([127, 0, 0, 1], 0).into(),
        Arc::new(Context::new(reopened.clone(), OWNER)),
    )
    .unwrap();
    let catalog: RegistryCatalog = f
        .client
        .get(format!(
            "http://{}/v1/home-assistant/registry",
            restarted.local_addr()
        ))
        .bearer_auth(OWNER)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(catalog, RegistryCatalog::NotConnected);
    restarted.close().await.unwrap();
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn home_assistant_reference_validation_rejects_invalid_edits_atomically() {
    use home_maintenance::home_assistant::ReferenceKind;
    let f = Fixture::new().await;
    let original = f.create("example-reference-validation").await;
    let reference = example_ha_reference(ReferenceKind::Entity, "example-entity");
    for references in [
        vec![reference.clone(), reference.clone()],
        (0..101)
            .map(|index| example_ha_reference(ReferenceKind::Entity, &format!("example-{index}")))
            .collect(),
    ] {
        let response = f
            .client
            .patch(format!("{}/v1/items/{}", f.origin, original.id.as_ref()))
            .bearer_auth(OWNER)
            .header("If-Match", format!("\"{}\"", original.revision))
            .json(&UpdateItem {
                home_assistant: Change(Some(references)),
                ..Default::default()
            })
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    for invalid in [
        r#"{"home_assistant":null}"#,
        r#"{"home_assistant":[{"kind":"entity","instance_id":"example-instance","id":"sensor.example"}]}"#,
        r#"{"home_assistant":[{"kind":"entity","instance_id":"","id":"example-entity"}]}"#,
        r#"{"home_assistant":[{"kind":"scene","instance_id":"example-instance","id":"example-entity"}]}"#,
        r#"{"home_assistant":[{"kind":"entity","instance_id":"example-instance","id":"example-entity","name":"extra-field"}]}"#,
    ] {
        let response = f
            .client
            .patch(format!("{}/v1/items/{}", f.origin, original.id.as_ref()))
            .bearer_auth(OWNER)
            .header("If-Match", format!("\"{}\"", original.revision))
            .header("Content-Type", "application/json")
            .body(invalid)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    assert_eq!(
        f.get(original.id.as_ref()).await.revision,
        original.revision
    );
    let mut another_instance = reference.clone();
    another_instance.instance_id = "another-instance".to_owned().try_into().unwrap();
    let references = vec![
        reference.clone(),
        another_instance,
        example_ha_reference(ReferenceKind::Device, "example-entity"),
    ];
    let updated: Item = f
        .client
        .patch(format!("{}/v1/items/{}", f.origin, original.id.as_ref()))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", original.revision))
        .json(&UpdateItem {
            home_assistant: Change(Some(references.clone())),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated.definition.home_assistant, references);
    let cleared: Item = f
        .client
        .patch(format!("{}/v1/items/{}", f.origin, original.id.as_ref()))
        .bearer_auth(OWNER)
        .header("If-Match", format!("\"{}\"", updated.revision))
        .json(&UpdateItem {
            home_assistant: Change(Some(vec![])),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(cleared.definition.home_assistant.is_empty());
    f.finish().await;
}

#[tokio::test]
async fn registry_catalog_has_separate_publish_and_admin_read_authorities() {
    use home_maintenance::home_assistant::{
        RegistryCatalog, RegistryReport, RegistryUnavailableReason,
    };
    let f = Fixture::new().await;
    assert_eq!(get_registry(&f).await, RegistryCatalog::NotConnected);
    let snapshot = example_registry();
    let ready = RegistryReport::Ready(snapshot.clone());
    for (token, system, user, admin) in [
        (OWNER, Some("ha:integration"), None, false),
        (INTEGRATION, Some("ha:automation"), None, true),
        (INTEGRATION, None, Some("ha:example-admin"), true),
    ] {
        let mut request = f
            .client
            .put(format!("{}/v1/integration/registry", f.origin))
            .bearer_auth(token)
            .header("X-Maintenance-Admin", admin.to_string())
            .header("X-Maintenance-Owner", "true")
            .json(&ready);
        if let Some(system) = system {
            request = request.header("X-Maintenance-System-Actor", system);
        }
        if let Some(user) = user {
            request = request.header("X-Maintenance-Actor-Id", user);
        }
        assert_eq!(
            request.send().await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        publish_registry(&f, &ready).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        get_registry(&f).await,
        RegistryCatalog::Ready(snapshot.clone())
    );
    for actor in [None, Some("ha:example-user")] {
        let mut request = f
            .client
            .get(format!("{}/v1/home-assistant/registry", f.origin))
            .bearer_auth(INTEGRATION)
            .header("X-Maintenance-Owner", "true");
        if let Some(actor) = actor {
            request = request.header("X-Maintenance-Actor-Id", actor);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(
            !response
                .text()
                .await
                .unwrap()
                .contains("Example measurement")
        );
    }
    let response = f
        .client
        .get(format!("{}/v1/home-assistant/registry", f.origin))
        .bearer_auth(INTEGRATION)
        .header("X-Maintenance-Actor-Id", "ha:example-admin")
        .header("X-Maintenance-Admin", "true")
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.json::<RegistryCatalog>().await.unwrap(),
        RegistryCatalog::Ready(snapshot.clone())
    );
    let context = Context::new(f.store.clone(), OWNER)
        .with_integration(INTEGRATION)
        .for_ingress(IpAddr::V4(Ipv4Addr::LOCALHOST));
    let ingress = api::start(([127, 0, 0, 1], 0).into(), Arc::new(context)).unwrap();
    let response = f
        .client
        .put(format!(
            "http://{}/v1/integration/registry",
            ingress.local_addr()
        ))
        .header("X-Remote-User-Id", "example-owner")
        .header("X-Maintenance-Request", "1")
        .header("X-Maintenance-System-Actor", "ha:integration")
        .bearer_auth(INTEGRATION)
        .json(&ready)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    ingress.close().await.unwrap();
    let unavailable = RegistryReport::Unavailable {
        instance_id: snapshot.instance_id.clone(),
        reason: RegistryUnavailableReason::LimitExceeded,
    };
    assert_eq!(
        publish_registry(&f, &unavailable).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        get_registry(&f).await,
        RegistryCatalog::Unavailable {
            instance_id: snapshot.instance_id,
            reason: RegistryUnavailableReason::LimitExceeded
        }
    );
    f.finish().await;
}

#[tokio::test]
async fn registry_publication_validates_whole_reports_and_route_specific_size_limits() {
    use home_maintenance::home_assistant::{RegistryCatalog, RegistryReport, RegistryTarget};
    let f = Fixture::new().await;
    let snapshot = example_registry();
    assert_eq!(
        publish_registry(&f, &RegistryReport::Ready(snapshot.clone()))
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    for invalid in [
        r#"{"status":"ready","instance_id":"example-instance","base_url":"javascript:alert(1)","targets":[]}"#,
        r#"{"status":"ready","instance_id":"example-instance","base_url":"https://example.invalid/?token=example","targets":[]}"#,
        r#"{"status":"ready","instance_id":"example-instance","base_url":null,"targets":[{"kind":"device","id":"sensor.example","name":"Example","disabled":false}]}"#,
        r#"{"status":"ready","instance_id":"example-instance","base_url":null,"targets":[{"kind":"scene","id":"example","name":"Example","disabled":false}]}"#,
        r#"{"status":"ready","instance_id":"example-instance","base_url":null,"targets":[{"kind":"entity","id":"example","name":"Example","disabled":false,"entity_id":"invalid","device_id":null}]}"#,
        r#"{"status":"ready","instance_id":"example-instance","base_url":null,"targets":[],"states":[]}"#,
    ] {
        let response = f
            .client
            .put(format!("{}/v1/integration/registry", f.origin))
            .bearer_auth(INTEGRATION)
            .header("X-Maintenance-System-Actor", "ha:integration")
            .header("Content-Type", "application/json")
            .body(invalid)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let mut duplicate = snapshot.clone();
    duplicate.targets.push(duplicate.targets[0].clone());
    assert_eq!(
        publish_registry(&f, &RegistryReport::Ready(duplicate))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let mut bad_name = snapshot.clone();
    bad_name.targets = vec![RegistryTarget::Device {
        area: None,
        availability: Default::default(),
        id: "example-device".to_owned().try_into().unwrap(),
        name: "example\ncontrol".into(),
        disabled: false,
    }];
    assert_eq!(
        publish_registry(&f, &RegistryReport::Ready(bad_name))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        get_registry(&f).await,
        RegistryCatalog::Ready(snapshot.clone())
    );
    let targets: Vec<_> = (0..20_000)
        .map(|index| RegistryTarget::Device {
            area: None,
            availability: Default::default(),
            id: format!("example-{index}").try_into().unwrap(),
            name: format!("Example device {index}"),
            disabled: false,
        })
        .collect();
    let mut large = home_maintenance::home_assistant::RegistrySnapshot {
        targets,
        ..snapshot
    };
    let report = RegistryReport::Ready(large.clone());
    assert!(serde_json::to_vec(&report).unwrap().len() > 512 * 1024);
    assert_eq!(
        publish_registry(&f, &report).await.status(),
        StatusCode::NO_CONTENT
    );
    let response = f
        .client
        .post(format!("{}/v1/imports", f.origin))
        .bearer_auth(OWNER)
        .json(&report)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let error: dropshot::HttpErrorResponseBody = response.json().await.unwrap();
    assert_eq!(
        error.message,
        "request body exceeded maximum size of 524288 bytes"
    );
    large.targets.push(RegistryTarget::Device {
        area: None,
        availability: Default::default(),
        id: "one-too-many".to_owned().try_into().unwrap(),
        name: "One too many".into(),
        disabled: false,
    });
    assert_eq!(
        publish_registry(&f, &RegistryReport::Ready(large.clone()))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    large.targets = vec![RegistryTarget::Device {
        area: None,
        availability: Default::default(),
        id: "oversized".to_owned().try_into().unwrap(),
        name: "x".repeat(8 * 1024 * 1024),
        disabled: false,
    }];
    let response = publish_registry(&f, &RegistryReport::Ready(large)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let error: dropshot::HttpErrorResponseBody = response.json().await.unwrap();
    assert_eq!(
        error.message,
        "request body exceeded maximum size of 8388608 bytes"
    );
    match get_registry(&f).await {
        RegistryCatalog::Ready(snapshot) => assert_eq!(snapshot.targets.len(), 20_000),
        other => panic!("invalid report replaced ready catalog: {other:?}"),
    }
    f.finish().await;
}

#[tokio::test]
async fn calendar_wire_preservation_dates_timezones_and_errors() {
    #[derive(serde::Serialize)]
    struct WireItem<'a> {
        id: &'a str,
        due: &'a str,
        #[serde(flatten)]
        definition: Definition,
    }
    #[derive(serde::Deserialize)]
    struct WireError {
        error_code: Option<String>,
    }
    let f = Fixture::new().await;
    for (index, (due, canonical, code)) in [
        ("2032-2-29", Some("2032-02-29"), None),
        (" 2032 - 2 - 29 ", Some("2032-02-29"), None),
        ("0001-01-01", Some("0001-01-01"), None),
        ("9999-12-30", Some("9999-12-30"), None),
        ("9999-12-31", None, Some("invalid_input")),
        ("0000-01-01", None, Some("invalid_input")),
        ("+10000-01-01", None, Some("invalid_input")),
        ("2031-02-29", None, None),
        ("2031-01-01junk", None, None),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("example-date-{index}");
        let response = f
            .client
            .post(format!("{}/v1/items", f.origin))
            .bearer_auth(OWNER)
            .header("Idempotency-Key", &id)
            .json(&WireItem {
                id: &id,
                due,
                definition: input(&id).definition,
            })
            .send()
            .await
            .unwrap();
        if let Some(canonical) = canonical {
            assert_eq!(response.status(), StatusCode::CREATED, "{due}");
            let item: Item = response.json().await.unwrap();
            assert_eq!(item.occurrence.due.unwrap().to_string(), canonical);
        } else {
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{due}");
            assert_eq!(
                response
                    .json::<WireError>()
                    .await
                    .unwrap()
                    .error_code
                    .as_deref(),
                code,
                "{due}"
            );
        }
    }
    for name in [
        "UTC",
        "Etc/UTC",
        "US/Eastern",
        "America/New_York",
        "Asia/Calcutta",
    ] {
        let timezone = TimeZone::try_from(name.to_owned()).unwrap();
        assert_eq!(
            serde_json::to_string(&timezone).unwrap(),
            format!("\"{name}\"")
        );
    }
    for name in [
        "utc",
        "america/new_york",
        "Etc/Unknown",
        "Factory",
        "+00:00",
        " America/New_York",
    ] {
        assert!(TimeZone::try_from(name.to_owned()).is_err(), "{name}");
    }
    f.finish().await;
}

#[tokio::test]
async fn calendar_wire_preservation_imported_history_survives_sqlite_restart() {
    #[derive(serde::Serialize)]
    struct WireEvent<'a> {
        completed_at: &'a str,
    }
    #[derive(serde::Serialize)]
    struct WireItem<'a> {
        source: home_maintenance::models::SourceRef,
        item: CreateItem,
        history: Vec<WireEvent<'a>>,
    }
    #[derive(serde::Serialize)]
    struct WireMigration<'a> {
        items: Vec<WireItem<'a>>,
    }
    #[derive(serde::Deserialize)]
    struct WireEventResult {
        completed_at: Option<String>,
    }
    let f = Fixture::new().await;
    let cases = [
        (
            "1969-12-31T23:59:59.123456789Z",
            "1969-12-31T23:59:59.123456789Z",
        ),
        ("2025-02-03T04:05:06+02:00", "2025-02-03T02:05:06Z"),
        ("2025-02-03t04:05:06.1-00:00", "2025-02-03T04:05:06.100Z"),
        (
            "2025-02-03 4:5:6.123400000123 UTC",
            "2025-02-03T04:05:06.123400Z",
        ),
        ("2016-12-31T23:59:60.25Z", "2016-12-31T23:59:60.250Z"),
        (
            "2017-01-01T01:59:60.123456+02:00",
            "2016-12-31T23:59:60.123456Z",
        ),
    ];
    for (index, (raw, canonical)) in cases.into_iter().enumerate() {
        let id = format!("example-history-{index}");
        let original = migration_item(&id);
        let body = WireMigration {
            items: vec![WireItem {
                source: original.source,
                item: original.item,
                history: vec![WireEvent { completed_at: raw }],
            }],
        };
        let response = f
            .client
            .post(format!("{}/v1/migrations", f.origin))
            .bearer_auth(OWNER)
            .header("Idempotency-Key", &id)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::CREATED,
            "{raw}: {}",
            response.text().await.unwrap()
        );
        let reopened = Store::open(&f.directory.path().join("maintenance.sqlite3"))
            .await
            .unwrap();
        let page = reopened
            .events(&ItemId::try_from(id.clone()).unwrap(), None, 10)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_string(&page.items[0].completed_at).unwrap(),
            format!("\"{canonical}\""),
            "{raw}"
        );
        reopened.close().await.unwrap();
        let page = f
            .client
            .get(format!("{}/v1/items/{id}/events", f.origin))
            .bearer_auth(OWNER)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Page<WireEventResult>>()
            .await
            .unwrap();
        assert_eq!(page.items[0].completed_at.as_deref(), Some(canonical));
    }
    f.finish().await;
}
