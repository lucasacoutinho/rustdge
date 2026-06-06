mod catalog;
mod orders;

use crate::app::AppState;
use rustdge::{Codec, RpcServer};

pub fn register_methods(server: &mut RpcServer<Codec>, app: AppState) {
    catalog::register(server, app.catalog);
    orders::register(server, app.orders);
}
