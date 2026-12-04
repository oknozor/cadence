use axum::Router;

use crate::app::AppState;

pub mod imports;

pub fn router() -> Router<AppState> {
    imports::router()
}
