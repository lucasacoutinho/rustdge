use crate::services::{CatalogService, OrderService};
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub catalog: Arc<CatalogService>,
    pub orders: Arc<OrderService>,
}

impl AppState {
    pub fn demo() -> Self {
        let catalog = Arc::new(CatalogService::demo());
        let orders = Arc::new(OrderService::new(catalog.clone()));

        AppState { catalog, orders }
    }
}
