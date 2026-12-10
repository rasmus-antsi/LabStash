//! GET /openapi.json: an OpenAPI 3.1 description of the REST API, built by utoipa from
//! the `#[utoipa::path]` attributes on the handlers and `ToSchema` on the types.
//! The UI generates its TypeScript types from it.
//!
//! Every handler is listed in `paths(...)` below; tests/openapi.rs fails when one is
//! missing. Responses every protected route shares (401, 403, 404, 422) are added by
//! `CommonResponses`, so the handler attributes only list what's specific to them.

use axum::{Json, Router, routing::get};
use utoipa::{
    Modify, OpenApi,
    openapi::{
        self, ContentBuilder, PathItem, RefOr, ResponseBuilder,
        path::Operation,
        security::{HttpAuthScheme, HttpBuilder, SecurityRequirement, SecurityScheme},
    },
};

use crate::{AppState, error::ErrorBody};

pub fn routes() -> Router<AppState> {
    Router::new().route("/openapi.json", get(spec))
}

/// Routes that work without a key.
const PUBLIC: &[&str] = &["/health", "/openapi.json", "/v1/setup", "/v1/login"];

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Labstash",
        description = "Inventory for a DIY lab. Send `Authorization: Bearer inv_...`; \
                       get a key from POST /v1/login. Value rules: docs/CONVENTIONS.md."
    ),
    paths(
        crate::health,
        spec,
        super::users::setup,
        super::users::login,
        super::users::logout,
        super::users::me,
        super::users::change_password,
        super::users::list,
        super::users::create,
        super::users::update,
        super::keys::list,
        super::keys::create,
        super::keys::revoke,
        super::locations::list,
        super::locations::create,
        super::locations::get_one,
        super::locations::update,
        super::locations::remove,
        super::items::search,
        super::items::create,
        super::items::get_one,
        super::items::update,
        super::items::remove,
        super::units::list,
        super::units::create,
        super::units::shopping_list,
        super::operations::list,
        super::operations::create,
        super::operations::undo,
        super::backup::export,
        super::backup::import,
    ),
    components(schemas(ErrorBody)),
    modifiers(&CommonResponses),
    tags(
        (name = "session", description = "Setup, sign-in and who am I"),
        (name = "users", description = "People and agents (admin)"),
        (name = "keys", description = "API keys"),
        (name = "locations", description = "Shelves, positions, projects and loans"),
        (name = "items", description = "The catalog, with stock and units"),
        (name = "operations", description = "Moves, level and unit changes, undo"),
        (name = "backup", description = "Export everything; import it on an empty server (admin)"),
    )
)]
pub struct ApiDoc;

/// The description, with the version from Cargo.toml.
pub fn document() -> openapi::OpenApi {
    let mut doc = ApiDoc::openapi();
    doc.info.version = env!("CARGO_PKG_VERSION").to_string();
    doc
}

/// The OpenAPI description of this API.
#[utoipa::path(
    get,
    path = "/openapi.json", operation_id = "openapi",
    tag = "session",
    responses((status = 200, description = "OpenAPI 3.1 document", content_type = "application/json"))
)]
async fn spec() -> Json<openapi::OpenApi> {
    Json(document())
}

/// Adds the bearer scheme, and on every protected route its security requirement and
/// the error responses it can give.
struct CommonResponses;

impl Modify for CommonResponses {
    fn modify(&self, doc: &mut openapi::OpenApi) {
        let components = doc.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "bearer",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("inv_ + 64 hex characters")
                    .build(),
            ),
        );

        for (path, item) in doc.paths.paths.iter_mut() {
            let public = PUBLIC.contains(&path.as_str());
            let has_id = path.contains('{');
            for op in operations(item) {
                if !public {
                    op.security = Some(vec![SecurityRequirement::new(
                        "bearer",
                        Vec::<String>::new(),
                    )]);
                    add_error(
                        op,
                        "401",
                        "No key, or it's unknown, revoked or expired, or its user is disabled",
                    );
                    add_error(op, "403", "The role or the key's scopes don't allow this");
                }
                if has_id {
                    add_error(op, "404", "Nothing with that id");
                }
                if op.request_body.is_some() {
                    add_error(
                        op,
                        "422",
                        "The body breaks a rule; the message says how to fix it",
                    );
                }
            }
        }
    }
}

fn operations(item: &mut PathItem) -> impl Iterator<Item = &mut Operation> {
    [
        item.get.as_mut(),
        item.post.as_mut(),
        item.put.as_mut(),
        item.patch.as_mut(),
        item.delete.as_mut(),
    ]
    .into_iter()
    .flatten()
}

/// Adds an `ErrorBody` response unless the handler already documents that status.
fn add_error(op: &mut Operation, status: &str, description: &str) {
    op.responses
        .responses
        .entry(status.to_string())
        .or_insert_with(|| {
            RefOr::T(
                ResponseBuilder::new()
                    .description(description)
                    .content(
                        "application/json",
                        ContentBuilder::new()
                            .schema(Some(RefOr::Ref(openapi::Ref::from_schema_name(
                                "ErrorBody",
                            ))))
                            .build(),
                    )
                    .build(),
            )
        });
}
