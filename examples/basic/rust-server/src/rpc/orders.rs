use crate::services::OrderService;
use rustdge::{Codec, RpcServer};
use std::sync::Arc;

pub fn register(server: &mut RpcServer<Codec>, orders: Arc<OrderService>) {
    OrderService::register_rpc(server, orders);
}
