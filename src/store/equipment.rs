use std::collections::{BTreeMap, BTreeSet};

use sqlx::{FromRow, SqliteConnection};

use crate::{
    equipment::{
        Equipment, EquipmentId, EquipmentImport, EquipmentImportAction, EquipmentImportApply,
        EquipmentImportEntry, EquipmentImportPlan, EquipmentInput, EquipmentProduct,
        EquipmentProductId, PhotoDigest, hex_bytes, photo_digest,
    },
    error::Error,
    home_assistant::{HomeAssistantReference, InstanceId, MAX_REGISTRY_TARGETS},
    models::{Actor, Item, ItemId, Page},
    store::{ItemRow, Store, check_limit, fingerprint, replay, save_replay},
};

macro_rules! equipment_select {
    () => {
        "SELECT e.id,e.details,e.revision,e.photo_sha256,e.catalog_owned,e.catalog_archived,
          p.definition AS product,e.product_overrides,
          (SELECT json_group_array(t.item_id) FROM equipment_tasks t WHERE t.equipment_id=e.id) AS item_ids
         FROM equipment e LEFT JOIN equipment_products p ON p.id=e.product_id"
    };
}

const EQUIPMENT_GET: &str = concat!(equipment_select!(), " WHERE e.id=?");
const EQUIPMENT_PAGE: &str = concat!(equipment_select!(), " WHERE e.id>? ORDER BY e.id LIMIT ?");
const EQUIPMENT_HOME_ASSISTANT_LINKS: &str = "SELECT DISTINCT link.value
     FROM equipment unit JOIN json_each(unit.details, '$.home_assistant') link
     WHERE unit.catalog_archived = 0 AND json_extract(link.value, '$.instance_id') = ?
     ORDER BY link.value LIMIT ?";
const EQUIPMENT_IMPORT_EXISTING: &str = concat!(
    equipment_select!(),
    " WHERE e.id IN (SELECT value FROM json_each(?))"
);
const TASK_EQUIPMENT: &str = concat!(
    equipment_select!(),
    " JOIN equipment_tasks link ON link.equipment_id=e.id
      WHERE link.item_id=? AND link.equipment_id>? ORDER BY link.equipment_id LIMIT ?"
);
const EXISTING_TASK_IDS: &str = "SELECT id FROM items WHERE id IN (SELECT value FROM json_each(?))";
const EQUIPMENT_INSERT: &str =
    "INSERT INTO equipment(id,details,revision,photo_sha256,catalog_owned,product_id,product_overrides)
     VALUES(?,?,1,?,?,?,?)";
const EQUIPMENT_UPDATE: &str =
    "UPDATE equipment SET details=?,photo_sha256=?,product_id=?,product_overrides=?,
     catalog_archived=0,revision=revision+1 WHERE id=?";
const PRODUCT_UPSERT: &str =
    "INSERT INTO equipment_products(id,definition,photo_sha256) VALUES(?,?,?)
     ON CONFLICT(id) DO UPDATE SET definition=excluded.definition,photo_sha256=excluded.photo_sha256
     WHERE equipment_products.definition <> excluded.definition";
const PRODUCTS_FOR_IMPORT: &str = "SELECT definition FROM equipment_products WHERE id IN (SELECT value FROM json_each(?)) ORDER BY id";
const PRODUCT_DEPENDENTS: &str =
    "SELECT id,revision FROM equipment WHERE product_id IN (SELECT value FROM json_each(?))
     AND id NOT IN (SELECT value FROM json_each(?)) AND (?=0 OR catalog_archived=1) ORDER BY id";
const REVISE_PRODUCT_DEPENDENTS: &str =
    "UPDATE equipment SET revision=revision+1 WHERE id IN (SELECT value FROM json_each(?))";
const EQUIPMENT_CATALOG_OMITTED: &str =
    "SELECT id,revision FROM equipment WHERE catalog_owned=1 AND catalog_archived=0
     AND id NOT IN (SELECT value FROM json_each(?)) ORDER BY id";
const RETAINED_CHILD_EXISTS: &str =
    "SELECT EXISTS (SELECT 1 FROM equipment WHERE catalog_owned=1 AND catalog_archived=0
     AND json_extract(details,'$.part_of') IN (SELECT value FROM json_each(?))
     AND id NOT IN (SELECT value FROM json_each(?)))";
const EQUIPMENT_ARCHIVE: &str =
    "UPDATE equipment SET catalog_archived=1,revision=revision+1 WHERE id=?";
const LINK_DELETE: &str = "DELETE FROM equipment_tasks WHERE equipment_id=?";
const LINK_INSERT: &str =
    "INSERT INTO equipment_tasks(equipment_id,item_id) SELECT ?,value FROM json_each(?)";
const EQUIPMENT_TASKS: &str = concat!(
    item_select!(),
    " JOIN equipment_tasks t ON t.item_id=i.id WHERE t.equipment_id=? ORDER BY t.item_id"
);
const PHOTO_GET: &str =
    "SELECT f.sha256,f.bytes FROM equipment e LEFT JOIN equipment_products p ON p.id=e.product_id
     JOIN equipment_photos f ON f.sha256=coalesce(e.photo_sha256,p.photo_sha256) WHERE e.id=?";
const PRODUCT_PHOTO_GET: &str =
    "SELECT f.sha256,f.bytes FROM equipment_products p JOIN equipment_photos f ON f.sha256=p.photo_sha256
     WHERE p.id=?";
const PHOTO_PRESENT: &str = "SELECT EXISTS(SELECT 1 FROM equipment_photos WHERE sha256=?)";
const PHOTO_LINK: &str = "UPDATE equipment SET photo_sha256=?,revision=revision+1 WHERE id=?";
const PHOTO_INSERT: &str =
    "INSERT INTO equipment_photos(sha256,bytes) VALUES(?,?) ON CONFLICT(sha256) DO NOTHING";
const PHOTO_FOUND: &str =
    "SELECT sha256 FROM equipment_photos WHERE sha256 IN (SELECT value FROM json_each(?))";
const EQUIPMENT_LINK_REVISION: &str = "UPDATE equipment SET revision=revision+1 WHERE id IN
      (SELECT equipment_id FROM equipment_tasks WHERE item_id=?)";

#[derive(FromRow)]
struct EquipmentRow {
    id: String,
    details: String,
    revision: i64,
    photo_sha256: Option<String>,
    catalog_owned: bool,
    catalog_archived: bool,
    item_ids: String,
    product: Option<String>,
    product_overrides: Option<String>,
}

impl TryFrom<EquipmentRow> for Equipment {
    type Error = Error;

    fn try_from(row: EquipmentRow) -> Result<Self, Error> {
        let product: Option<EquipmentProduct> = row
            .product
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        let product_id = product.as_ref().map(|product| product.id.clone());
        let mut input = EquipmentInput {
            id: EquipmentId::try_from(row.id).map_err(|_| Error::Corrupt)?,
            details: serde_json::from_str(&row.details)?,
            item_ids: serde_json::from_str(&row.item_ids)?,
            photo_sha256: if product.is_some() {
                None
            } else {
                row.photo_sha256
                    .map(PhotoDigest::try_from)
                    .transpose()
                    .map_err(|_| Error::Corrupt)?
            },
            product_id,
            overrides: row
                .product_overrides
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?,
        };
        input.item_ids.sort_unstable();
        Ok(Self {
            input,
            revision: row.revision,
            catalog_owned: row.catalog_owned,
            catalog_archived: row.catalog_archived,
            product,
        })
    }
}

impl Store {
    pub(crate) async fn equipment_home_assistant_links(
        &self,
        instance_id: InstanceId,
    ) -> Result<Option<Vec<HomeAssistantReference>>, Error> {
        let links: Vec<String> = sqlx::query_scalar(EQUIPMENT_HOME_ASSISTANT_LINKS)
            .bind(String::from(instance_id))
            .bind(MAX_REGISTRY_TARGETS as i64 + 1)
            .fetch_all(&self.pool)
            .await?;
        // Never return a partial snapshot that could classify linked equipment as missing.
        if links.len() > MAX_REGISTRY_TARGETS {
            return Ok(None);
        }
        let references = links
            .iter()
            .map(|link| serde_json::from_str(link))
            .collect::<Result<_, _>>()?;
        Ok(Some(references))
    }

    pub async fn equipment_page(
        &self,
        after: Option<EquipmentId>,
        limit: u32,
    ) -> Result<Page<Equipment>, Error> {
        check_limit(limit)?;
        let rows: Vec<EquipmentRow> = sqlx::query_as(EQUIPMENT_PAGE)
            .bind(after.as_ref().map_or("", AsRef::as_ref))
            .bind(i64::from(limit) + 1)
            .fetch_all(&self.pool)
            .await?;
        page(rows, limit)
    }

    pub async fn equipment(&self, id: &EquipmentId) -> Result<Equipment, Error> {
        let mut connection = self.pool.acquire().await?;
        get(&mut connection, id).await
    }

    pub async fn equipment_tasks(&self, id: &EquipmentId) -> Result<Page<Item>, Error> {
        let mut transaction = self.pool.begin().await?;
        get(&mut transaction, id).await?;
        let rows: Vec<ItemRow> = sqlx::query_as(EQUIPMENT_TASKS)
            .bind(id.as_ref())
            .fetch_all(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(Page {
            items: rows
                .into_iter()
                .map(Item::try_from)
                .collect::<Result<_, _>>()?,
            next_page: None,
        })
    }

    pub async fn task_equipment(
        &self,
        item: &ItemId,
        after: Option<EquipmentId>,
        limit: u32,
    ) -> Result<Page<Equipment>, Error> {
        check_limit(limit)?;
        let rows: Vec<EquipmentRow> = sqlx::query_as(TASK_EQUIPMENT)
            .bind(item.as_ref())
            .bind(after.as_ref().map_or("", AsRef::as_ref))
            .bind(i64::from(limit) + 1)
            .fetch_all(&self.pool)
            .await?;
        page(rows, limit)
    }

    pub async fn create_equipment(
        &self,
        mut input: EquipmentInput,
        actor: &Actor,
        key: &str,
    ) -> Result<Equipment, Error> {
        input.validate()?;
        ensure_standalone(&input)?;
        input.details.validate_manufacturer()?;
        let fingerprint = fingerprint("create_equipment", &input)?;
        let mut transaction = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Some(record) = replay(&mut transaction, actor, key, &fingerprint).await? {
            return Ok(record);
        }
        if get_optional(&mut transaction, &input.id).await?.is_some() {
            return Err(Error::Conflict("this equipment ID already exists"));
        }
        validate_tasks(&mut transaction, &input.item_ids).await?;
        validate_photo(&mut transaction, input.photo_sha256.as_ref()).await?;
        insert(&mut transaction, &input, false).await?;
        let current = get(&mut transaction, &input.id).await?;
        save_replay(&mut transaction, actor, key, &fingerprint, &current).await?;
        transaction.commit().await?;
        Ok(current)
    }

    pub async fn update_equipment(
        &self,
        id: EquipmentId,
        mut input: EquipmentInput,
        revision: i64,
    ) -> Result<Equipment, Error> {
        input.validate()?;
        ensure_standalone(&input)?;
        if id != input.id {
            return Err(Error::Invalid("equipment ID cannot change"));
        }
        let mut transaction = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let current = get(&mut transaction, &id).await?;
        if current.revision != revision {
            return Err(Error::Precondition);
        }
        ensure_app_owned(&current)?;
        if input.details.manufacturer != current.input.details.manufacturer {
            input.details.validate_manufacturer()?;
        }
        if input == current.input {
            return Ok(current);
        }
        validate_tasks(&mut transaction, &input.item_ids).await?;
        if input.photo_sha256 != current.input.photo_sha256 {
            validate_photo(&mut transaction, input.photo_sha256.as_ref()).await?;
        }
        update(
            &mut transaction,
            &input,
            current.input.item_ids != input.item_ids,
        )
        .await?;
        let current = get(&mut transaction, &id).await?;
        transaction.commit().await?;
        Ok(current)
    }

    pub async fn equipment_photo(&self, id: &EquipmentId) -> Result<(String, Vec<u8>), Error> {
        sqlx::query_as(PHOTO_GET)
            .bind(id.as_ref())
            .fetch_optional(&self.pool)
            .await?
            .ok_or(Error::NotFound)
    }

    pub async fn equipment_product_photo(
        &self,
        id: &EquipmentProductId,
    ) -> Result<(String, Vec<u8>), Error> {
        sqlx::query_as(PRODUCT_PHOTO_GET)
            .bind(id.as_ref())
            .fetch_optional(&self.pool)
            .await?
            .ok_or(Error::NotFound)
    }

    pub async fn set_equipment_photo(
        &self,
        id: EquipmentId,
        revision: i64,
        photo: Option<&[u8]>,
    ) -> Result<Equipment, Error> {
        let sha = photo.map(photo_digest).transpose()?;
        let mut transaction = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let current = get(&mut transaction, &id).await?;
        if current.revision != revision {
            return Err(Error::Precondition);
        }
        ensure_app_owned(&current)?;
        if current.input.photo_sha256 == sha {
            return Ok(current);
        }
        if let (Some(sha), Some(bytes)) = (&sha, photo) {
            insert_photo(&mut transaction, sha, bytes).await?;
        }
        sqlx::query(PHOTO_LINK)
            .bind(sha.as_ref().map(AsRef::as_ref))
            .bind(id.as_ref())
            .execute(&mut *transaction)
            .await?;
        let current = get(&mut transaction, &id).await?;
        transaction.commit().await?;
        Ok(current)
    }

    pub async fn stage_equipment_photo(
        &self,
        sha: &PhotoDigest,
        photo: &[u8],
    ) -> Result<(), Error> {
        if &photo_digest(photo)? != sha {
            return Err(Error::Invalid(
                "the equipment photo does not match its SHA-256",
            ));
        }
        let mut connection = self.pool.acquire().await?;
        insert_photo(&mut connection, sha, photo).await
    }

    pub async fn preview_equipment_import(
        &self,
        mut input: EquipmentImport,
    ) -> Result<EquipmentImportPlan, Error> {
        input.catalog.validate()?;
        let mut transaction = self.pool.begin().await?;
        let report = import_plan(&mut transaction, &input).await?;
        transaction.commit().await?;
        Ok(report)
    }

    pub async fn apply_equipment_import(
        &self,
        apply: EquipmentImportApply,
        actor: &Actor,
        key: &str,
    ) -> Result<EquipmentImportPlan, Error> {
        let mut input = apply.input;
        input.catalog.validate()?;
        let fingerprint = fingerprint("import_equipment", &(&input, &apply.preview_token))?;
        let mut transaction = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Some(report) = replay(&mut transaction, actor, key, &fingerprint).await? {
            return Ok(report);
        }
        let report = import_plan(&mut transaction, &input).await?;
        if !report.applicable || report.preview_token != apply.preview_token {
            return Err(Error::Conflict(
                "equipment import no longer matches an applicable preview",
            ));
        }
        if !report.missing_photos.is_empty() {
            return Err(Error::Conflict(
                "catalog photos must be uploaded before applying",
            ));
        }
        for product in &input.catalog.products {
            sqlx::query(PRODUCT_UPSERT)
                .bind(product.id.as_ref())
                .bind(serde_json::to_string(product)?)
                .bind(product.photo_sha256.as_ref().map(AsRef::as_ref))
                .execute(&mut *transaction)
                .await?;
        }
        for (entry, item) in report.equipment.iter().zip(&input.catalog.equipment) {
            match entry.action {
                EquipmentImportAction::Create => insert(&mut transaction, item, true).await?,
                EquipmentImportAction::Update => update(&mut transaction, item, true).await?,
                _ => {}
            }
        }
        let dependents: Vec<_> = report
            .equipment
            .iter()
            .skip(input.catalog.equipment.len())
            .filter(|entry| entry.action == EquipmentImportAction::Update)
            .map(|entry| &entry.id)
            .collect();
        if !dependents.is_empty() {
            sqlx::query(REVISE_PRODUCT_DEPENDENTS)
                .bind(serde_json::to_string(&dependents)?)
                .execute(&mut *transaction)
                .await?;
        }
        for entry in report
            .equipment
            .iter()
            .filter(|row| row.action == EquipmentImportAction::Archive)
        {
            sqlx::query(EQUIPMENT_ARCHIVE)
                .bind(entry.id.as_ref())
                .execute(&mut *transaction)
                .await?;
        }
        save_replay(&mut transaction, actor, key, &fingerprint, &report).await?;
        transaction.commit().await?;
        Ok(report)
    }
}

pub(super) async fn revise_equipment_before_task_delete(
    connection: &mut SqliteConnection,
    id: &ItemId,
) -> Result<(), Error> {
    sqlx::query(EQUIPMENT_LINK_REVISION)
        .bind(id.as_ref())
        .execute(connection)
        .await?;
    Ok(())
}

fn page(rows: Vec<EquipmentRow>, limit: u32) -> Result<Page<Equipment>, Error> {
    // A small source catalog can project many copies of the same shared
    // specifications. Leave room for the HA bridge's 1 MiB response cap.
    const PAGE_BYTES: usize = 900 * 1024;
    let mut more = rows.len() > limit as usize;
    let mut bytes = 0;
    let mut items = Vec::new();
    for row in rows.into_iter().take(limit as usize) {
        let item = Equipment::try_from(row)?.present();
        bytes += serde_json::to_vec(&item)?.len() + 1;
        if !items.is_empty() && bytes > PAGE_BYTES {
            more = true;
            break;
        }
        items.push(item);
    }
    let next_page = items
        .last()
        .filter(|_| more)
        .map(|item| item.input.id.as_ref().to_owned());
    Ok(Page { items, next_page })
}

async fn get(connection: &mut SqliteConnection, id: &EquipmentId) -> Result<Equipment, Error> {
    get_optional(connection, id).await?.ok_or(Error::NotFound)
}

async fn get_optional(
    connection: &mut SqliteConnection,
    id: &EquipmentId,
) -> Result<Option<Equipment>, Error> {
    let row: Option<EquipmentRow> = sqlx::query_as(EQUIPMENT_GET)
        .bind(id.as_ref())
        .fetch_optional(connection)
        .await?;
    row.map(Equipment::try_from).transpose()
}

fn ensure_app_owned(record: &Equipment) -> Result<(), Error> {
    if record.catalog_owned {
        Err(Error::Conflict(
            "this item is managed by the equipment catalog",
        ))
    } else {
        Ok(())
    }
}

fn ensure_standalone(input: &EquipmentInput) -> Result<(), Error> {
    if input.product_id.is_some() || input.overrides.is_some() {
        return Err(Error::Invalid(
            "equipment products are managed through the catalog",
        ));
    }
    if input.details.part_of.is_some() {
        return Err(Error::Invalid(
            "equipment groups are managed through the catalog",
        ));
    }
    Ok(())
}

async fn insert(
    connection: &mut SqliteConnection,
    input: &EquipmentInput,
    catalog_owned: bool,
) -> Result<(), Error> {
    sqlx::query(EQUIPMENT_INSERT)
        .bind(input.id.as_ref())
        .bind(serde_json::to_string(&input.details)?)
        .bind(input.own_photo().map(AsRef::as_ref))
        .bind(catalog_owned)
        .bind(input.product_id.as_ref().map(AsRef::as_ref))
        .bind(
            input
                .overrides
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        )
        .execute(&mut *connection)
        .await?;
    insert_links(connection, input).await
}

async fn update(
    connection: &mut SqliteConnection,
    input: &EquipmentInput,
    update_links: bool,
) -> Result<(), Error> {
    sqlx::query(EQUIPMENT_UPDATE)
        .bind(serde_json::to_string(&input.details)?)
        .bind(input.own_photo().map(AsRef::as_ref))
        .bind(input.product_id.as_ref().map(AsRef::as_ref))
        .bind(
            input
                .overrides
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        )
        .bind(input.id.as_ref())
        .execute(&mut *connection)
        .await?;
    if update_links {
        sqlx::query(LINK_DELETE)
            .bind(input.id.as_ref())
            .execute(&mut *connection)
            .await?;
        insert_links(connection, input).await?;
    }
    Ok(())
}

async fn insert_photo(
    connection: &mut SqliteConnection,
    sha: &PhotoDigest,
    bytes: &[u8],
) -> Result<(), Error> {
    sqlx::query(PHOTO_INSERT)
        .bind(sha.as_ref())
        .bind(bytes)
        .execute(connection)
        .await?;
    Ok(())
}

async fn validate_photo(
    connection: &mut SqliteConnection,
    digest: Option<&PhotoDigest>,
) -> Result<(), Error> {
    if let Some(digest) = digest
        && !sqlx::query_scalar::<_, bool>(PHOTO_PRESENT)
            .bind(digest.as_ref())
            .fetch_one(connection)
            .await?
    {
        return Err(Error::Invalid("upload the equipment photo first"));
    }
    Ok(())
}

async fn insert_links(
    connection: &mut SqliteConnection,
    input: &EquipmentInput,
) -> Result<(), Error> {
    if !input.item_ids.is_empty() {
        sqlx::query(LINK_INSERT)
            .bind(input.id.as_ref())
            .bind(serde_json::to_string(&input.item_ids)?)
            .execute(connection)
            .await?;
    }
    Ok(())
}

async fn task_ids(
    connection: &mut SqliteConnection,
    ids: &BTreeSet<&ItemId>,
) -> Result<BTreeSet<String>, Error> {
    if ids.is_empty() {
        return Ok(BTreeSet::new());
    }
    let found: Vec<String> = sqlx::query_scalar(EXISTING_TASK_IDS)
        .bind(serde_json::to_string(ids)?)
        .fetch_all(connection)
        .await?;
    Ok(found.into_iter().collect())
}

async fn validate_tasks(connection: &mut SqliteConnection, ids: &[ItemId]) -> Result<(), Error> {
    let found = task_ids(connection, &ids.iter().collect()).await?;
    if found.len() != ids.len() {
        return Err(Error::Invalid("a linked maintenance task does not exist"));
    }
    Ok(())
}

async fn import_plan(
    connection: &mut SqliteConnection,
    input: &EquipmentImport,
) -> Result<EquipmentImportPlan, Error> {
    let ids: Vec<_> = input
        .catalog
        .equipment
        .iter()
        .map(|item| &item.id)
        .collect();
    let ids_json = serde_json::to_string(&ids)?;
    let existing: Vec<EquipmentRow> = sqlx::query_as(EQUIPMENT_IMPORT_EXISTING)
        .bind(&ids_json)
        .fetch_all(&mut *connection)
        .await?;
    let existing = existing
        .into_iter()
        .map(|row| {
            let item = Equipment::try_from(row)?;
            Ok((item.input.id.clone(), item))
        })
        .collect::<Result<BTreeMap<_, _>, Error>>()?;
    if !input.archive_missing {
        // A partial import can turn an existing parent into a child while
        // omitting and retaining some of its original children.
        let new_children: Vec<_> = input
            .catalog
            .equipment
            .iter()
            .filter(|item| item.details.part_of.is_some())
            .filter_map(|item| {
                let saved = existing.get(&item.id)?;
                (saved.catalog_owned
                    && !saved.catalog_archived
                    && saved.input.details.part_of.is_none())
                .then_some(&item.id)
            })
            .collect();
        if !new_children.is_empty()
            && sqlx::query_scalar::<_, bool>(RETAINED_CHILD_EXISTS)
                .bind(serde_json::to_string(&new_children)?)
                .bind(&ids_json)
                .fetch_one(&mut *connection)
                .await?
        {
            return Err(Error::Invalid("equipment groups cannot be nested"));
        }
    }
    let tasks = input
        .catalog
        .equipment
        .iter()
        .flat_map(|item| &item.item_ids)
        .collect();
    let found = task_ids(connection, &tasks).await?;
    let products = input.catalog.products_by_id();
    let stored_products = if products.is_empty() {
        Vec::new()
    } else {
        sqlx::query_scalar::<_, String>(PRODUCTS_FOR_IMPORT)
            .bind(serde_json::to_string(&products.keys().collect::<Vec<_>>())?)
            .fetch_all(&mut *connection)
            .await?
    };
    let mut equipment: Vec<_> = input
        .catalog
        .equipment
        .iter()
        .map(|item| {
            let missing_tasks: Vec<_> = item
                .item_ids
                .iter()
                .filter(|id| !found.contains(id.as_ref()))
                .cloned()
                .collect();
            let saved = existing.get(&item.id);
            let product = item
                .product_id
                .as_ref()
                .and_then(|id| products.get(id))
                .copied();
            let action = match (saved, missing_tasks.is_empty()) {
                (None, true) => EquipmentImportAction::Create,
                (Some(saved), true)
                    if saved.catalog_owned
                        && !saved.catalog_archived
                        && &saved.input == item
                        && saved.product.as_ref() == product =>
                {
                    EquipmentImportAction::Unchanged
                }
                (Some(saved), true) if saved.catalog_owned => EquipmentImportAction::Update,
                _ => EquipmentImportAction::Conflict,
            };
            EquipmentImportEntry {
                id: item.id.clone(),
                action,
                revision: saved.map(|record| record.revision),
                missing_tasks,
                app_owned_conflict: saved.is_some_and(|record| !record.catalog_owned),
            }
        })
        .collect();
    if input.archive_missing {
        let omitted: Vec<(String, i64)> = sqlx::query_as(EQUIPMENT_CATALOG_OMITTED)
            .bind(&ids_json)
            .fetch_all(&mut *connection)
            .await?;
        for (id, revision) in omitted {
            equipment.push(EquipmentImportEntry {
                id: EquipmentId::try_from(id).map_err(|_| Error::Corrupt)?,
                action: EquipmentImportAction::Archive,
                revision: Some(revision),
                missing_tasks: Vec::new(),
                app_owned_conflict: false,
            });
        }
    }
    let stored = stored_products
        .iter()
        .map(|record| {
            let product: EquipmentProduct = serde_json::from_str(record)?;
            Ok((product.id.clone(), product))
        })
        .collect::<Result<BTreeMap<_, _>, Error>>()?;
    let changed: Vec<_> = products
        .iter()
        .filter(|(id, product)| stored.get(*id) != Some(**product))
        .map(|(id, _)| id)
        .collect();
    if !changed.is_empty() {
        // Shared fields are part of each unit's read representation and ETag.
        // Active omitted units in archive mode are already in the plan above.
        let dependents: Vec<(String, i64)> = sqlx::query_as(PRODUCT_DEPENDENTS)
            .bind(serde_json::to_string(&changed)?)
            .bind(&ids_json)
            .bind(input.archive_missing)
            .fetch_all(&mut *connection)
            .await?;
        for (id, revision) in dependents {
            equipment.push(EquipmentImportEntry {
                id: EquipmentId::try_from(id).map_err(|_| Error::Corrupt)?,
                action: EquipmentImportAction::Update,
                revision: Some(revision),
                missing_tasks: Vec::new(),
                app_owned_conflict: false,
            });
        }
    }
    let photo_ids = input.catalog.photo_digests();
    let found_photos: Vec<String> = sqlx::query_scalar(PHOTO_FOUND)
        .bind(serde_json::to_string(&photo_ids)?)
        .fetch_all(&mut *connection)
        .await?;
    let found_photos: BTreeSet<_> = found_photos.into_iter().collect();
    let missing_photos = photo_ids
        .into_iter()
        .filter(|digest| !found_photos.contains(digest.as_ref()))
        .cloned()
        .collect();
    // Blob staging does not change the reviewed equipment plan.
    let preview = if products.is_empty() {
        fingerprint("preview_equipment", &(input, &equipment))?
    } else {
        fingerprint(
            "preview_equipment_products",
            &(input, &equipment, stored_products),
        )?
    };
    let preview_token = hex_bytes(&preview);
    Ok(EquipmentImportPlan {
        applicable: equipment
            .iter()
            .all(|row| row.action != EquipmentImportAction::Conflict),
        preview_token,
        equipment,
        missing_photos,
    })
}
