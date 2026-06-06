use crate::services::CatalogService;
use rustdge::{Codec, RpcServer};
use std::sync::Arc;

pub fn register(server: &mut RpcServer<Codec>, catalog: Arc<CatalogService>) {
    CatalogService::register_rpc(server, catalog);
}
