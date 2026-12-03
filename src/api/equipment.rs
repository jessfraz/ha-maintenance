use std::sync::Arc;

use anyhow::{Context as _, Result};
use dropshot::{
    ApiDescription, Body, ClientErrorStatusCode as Status, HttpError, HttpResponseHeaders,
    HttpResponseOk, HttpResponseUpdatedNoContent, Path, Query, RequestContext, TypedBody,
    UntypedBody, endpoint,
};
use http::Response;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    api::{
        Context, ItemHeaders, ItemPath, PrivateHeaders, administrator, fail, header, idempotency,
        ingress_access, page_limit, private, revision, static_response,
    },
    equipment::{
        Equipment, EquipmentId, EquipmentImport, EquipmentImportApply, EquipmentImportPlan,
        EquipmentInput, EquipmentProductId, PhotoDigest,
    },
    models::{Item, Page},
};

type EquipmentResponse = HttpResponseHeaders<HttpResponseOk<Equipment>, ItemHeaders>;
type EquipmentPage = HttpResponseHeaders<HttpResponseOk<Page<Equipment>>, PrivateHeaders>;
type ImportResponse = HttpResponseHeaders<HttpResponseOk<EquipmentImportPlan>, PrivateHeaders>;

fn equipment_response(record: Equipment, include_product: bool) -> EquipmentResponse {
    let headers = ItemHeaders {
        etag: format!("\"{}\"", record.revision),
        cache_control: "no-store".into(),
    };
    let mut record = record.present();
    if !include_product {
        record.omit_product();
    }
    HttpResponseHeaders::new(HttpResponseOk(record), headers)
}

fn equipment_page_response(mut page: Page<Equipment>, include_product: bool) -> EquipmentPage {
    if !include_product {
        page.items.iter_mut().for_each(Equipment::omit_product);
    }
    private(page)
}

#[derive(Deserialize, JsonSchema)]
struct EquipmentPath {
    id: EquipmentId,
}

#[derive(Deserialize, JsonSchema)]
struct EquipmentProductPath {
    id: EquipmentProductId,
}

#[derive(Deserialize, JsonSchema)]
struct CatalogPhotoPath {
    sha256: PhotoDigest,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct EquipmentQuery {
    limit: Option<u32>,
    page_token: Option<EquipmentId>,
    include_product: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
struct EquipmentDetailQuery {
    include_product: Option<bool>,
}

#[endpoint {method=GET,path="/v1/equipment",tags=["equipment"]}]
async fn equipment_list(
    request: RequestContext<Arc<Context>>,
    query: Query<EquipmentQuery>,
) -> Result<EquipmentPage, HttpError> {
    administrator(&request).await?;
    let query = query.into_inner();
    Ok(equipment_page_response(
        request
            .context()
            .store
            .equipment_page(query.page_token, page_limit(query.limit)?)
            .await?,
        query.include_product.unwrap_or_default(),
    ))
}

#[endpoint {method=POST,path="/v1/equipment",tags=["equipment"]}]
async fn equipment_create(
    request: RequestContext<Arc<Context>>,
    body: TypedBody<EquipmentInput>,
) -> Result<EquipmentResponse, HttpError> {
    let principal = administrator(&request).await?;
    let record = request
        .context()
        .store
        .create_equipment(body.into_inner(), &principal.actor, idempotency(&request)?)
        .await?;
    Ok(equipment_response(record, false))
}

#[endpoint {method=GET,path="/v1/equipment/{id}",tags=["equipment"]}]
async fn equipment_get(
    request: RequestContext<Arc<Context>>,
    path: Path<EquipmentPath>,
    query: Query<EquipmentDetailQuery>,
) -> Result<EquipmentResponse, HttpError> {
    administrator(&request).await?;
    let record = request
        .context()
        .store
        .equipment(&path.into_inner().id)
        .await?;
    Ok(equipment_response(
        record,
        query.into_inner().include_product.unwrap_or_default(),
    ))
}

#[endpoint {method=PUT,path="/v1/equipment/{id}",tags=["equipment"]}]
async fn equipment_put(
    request: RequestContext<Arc<Context>>,
    path: Path<EquipmentPath>,
    body: TypedBody<EquipmentInput>,
) -> Result<EquipmentResponse, HttpError> {
    administrator(&request).await?;
    let record = request
        .context()
        .store
        .update_equipment(path.into_inner().id, body.into_inner(), revision(&request)?)
        .await?;
    Ok(equipment_response(record, false))
}

#[endpoint {method=GET,path="/v1/equipment/{id}/tasks",tags=["equipment"]}]
async fn equipment_tasks(
    request: RequestContext<Arc<Context>>,
    path: Path<EquipmentPath>,
) -> Result<HttpResponseHeaders<HttpResponseOk<Page<Item>>, PrivateHeaders>, HttpError> {
    administrator(&request).await?;
    Ok(private(
        request
            .context()
            .store
            .equipment_tasks(&path.into_inner().id)
            .await?,
    ))
}

#[endpoint {method=GET,path="/v1/items/{id}/equipment",tags=["equipment"]}]
async fn task_equipment(
    request: RequestContext<Arc<Context>>,
    path: Path<ItemPath>,
    query: Query<EquipmentQuery>,
) -> Result<EquipmentPage, HttpError> {
    administrator(&request).await?;
    let query = query.into_inner();
    Ok(equipment_page_response(
        request
            .context()
            .store
            .task_equipment(
                &path.into_inner().id,
                query.page_token,
                page_limit(query.limit)?,
            )
            .await?,
        query.include_product.unwrap_or_default(),
    ))
}

#[endpoint {method=GET,path="/v1/equipment/{id}/photo",tags=["equipment"]}]
async fn equipment_photo_get(
    request: RequestContext<Arc<Context>>,
    path: Path<EquipmentPath>,
) -> Result<Response<Body>, HttpError> {
    administrator(&request).await?;
    let (sha, photo) = request
        .context()
        .store
        .equipment_photo(&path.into_inner().id)
        .await?;
    photo_response(&sha, photo)
}

#[endpoint {method=GET,path="/v1/equipment-products/{id}/photo",tags=["equipment"]}]
async fn equipment_product_photo_get(
    request: RequestContext<Arc<Context>>,
    path: Path<EquipmentProductPath>,
) -> Result<Response<Body>, HttpError> {
    administrator(&request).await?;
    let (sha, photo) = request
        .context()
        .store
        .equipment_product_photo(&path.into_inner().id)
        .await?;
    photo_response(&sha, photo)
}

fn photo_response(sha: &str, photo: Vec<u8>) -> Result<Response<Body>, HttpError> {
    Response::builder()
        .header("content-type", "image/png")
        .header("etag", format!("\"{sha}\""))
        .header("cache-control", "no-store")
        .header("x-content-type-options", "nosniff")
        .header("content-security-policy", "default-src 'none'; sandbox")
        .body(Body::from(photo))
        .map_err(|_| HttpError::for_internal_error("photo unavailable".into()))
}

#[endpoint {method=PUT,path="/v1/equipment/{id}/photo",tags=["equipment"],request_body_max_bytes=5*1024*1024}]
async fn equipment_photo_put(
    request: RequestContext<Arc<Context>>,
    path: Path<EquipmentPath>,
    body: UntypedBody,
) -> Result<EquipmentResponse, HttpError> {
    administrator(&request).await?;
    if header(&request, "content-type") != Some("image/png") {
        return Err(fail(
            Status::UNSUPPORTED_MEDIA_TYPE,
            "equipment photos must be PNG",
        ));
    }
    let record = request
        .context()
        .store
        .set_equipment_photo(
            path.into_inner().id,
            revision(&request)?,
            Some(body.as_bytes()),
        )
        .await?;
    Ok(equipment_response(record, false))
}

#[endpoint {method=DELETE,path="/v1/equipment/{id}/photo",tags=["equipment"]}]
async fn equipment_photo_delete(
    request: RequestContext<Arc<Context>>,
    path: Path<EquipmentPath>,
) -> Result<EquipmentResponse, HttpError> {
    administrator(&request).await?;
    let record = request
        .context()
        .store
        .set_equipment_photo(path.into_inner().id, revision(&request)?, None)
        .await?;
    Ok(equipment_response(record, false))
}

#[endpoint {method=PUT,path="/v1/equipment-photos/{sha256}",tags=["equipment"],request_body_max_bytes=5*1024*1024}]
async fn equipment_photo_stage(
    request: RequestContext<Arc<Context>>,
    path: Path<CatalogPhotoPath>,
    body: UntypedBody,
) -> Result<HttpResponseUpdatedNoContent, HttpError> {
    administrator(&request).await?;
    if header(&request, "content-type") != Some("image/png") {
        return Err(fail(
            Status::UNSUPPORTED_MEDIA_TYPE,
            "equipment photos must be PNG",
        ));
    }
    request
        .context()
        .store
        .stage_equipment_photo(&path.into_inner().sha256, body.as_bytes())
        .await?;
    Ok(HttpResponseUpdatedNoContent())
}

#[endpoint {method=POST,path="/v1/equipment-imports/preview",tags=["equipment"]}]
async fn equipment_import_preview(
    request: RequestContext<Arc<Context>>,
    body: TypedBody<EquipmentImport>,
) -> Result<ImportResponse, HttpError> {
    administrator(&request).await?;
    Ok(private(
        request
            .context()
            .store
            .preview_equipment_import(body.into_inner())
            .await?,
    ))
}

#[endpoint {method=POST,path="/v1/equipment-imports",tags=["equipment"]}]
async fn equipment_import_apply(
    request: RequestContext<Arc<Context>>,
    body: TypedBody<EquipmentImportApply>,
) -> Result<ImportResponse, HttpError> {
    let principal = administrator(&request).await?;
    Ok(private(
        request
            .context()
            .store
            .apply_equipment_import(body.into_inner(), &principal.actor, idempotency(&request)?)
            .await?,
    ))
}

#[endpoint {method=GET,path="/equipment.js",tags=["web"]}]
async fn equipment_script(
    request: RequestContext<Arc<Context>>,
) -> Result<Response<Body>, HttpError> {
    ingress_access(&request)?;
    static_response(
        ha_app_ui::version_asset_links(include_str!("../../web/equipment.js")),
        "text/javascript; charset=utf-8",
    )
}

pub(super) fn register(api: &mut ApiDescription<Arc<Context>>) -> Result<()> {
    let endpoints: [dropshot::ApiEndpoint<Arc<Context>>; 14] = [
        equipment_list.into(),
        equipment_create.into(),
        equipment_get.into(),
        equipment_put.into(),
        equipment_tasks.into(),
        task_equipment.into(),
        equipment_photo_get.into(),
        equipment_product_photo_get.into(),
        equipment_photo_put.into(),
        equipment_photo_delete.into(),
        equipment_photo_stage.into(),
        equipment_import_preview.into(),
        equipment_import_apply.into(),
        equipment_script.into(),
    ];
    for endpoint in endpoints {
        api.register(endpoint)
            .context("register equipment API endpoint")?;
    }
    Ok(())
}
