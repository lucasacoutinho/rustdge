use crate::domain::{ListProductsRequest, ListProductsResponse, Product};
use std::collections::HashMap;

pub struct CatalogService {
    products: HashMap<String, Product>,
}

#[rustdge::rpc_service]
impl CatalogService {
    pub fn demo() -> Self {
        let products = [
            Product {
                sku: "book-rust".to_string(),
                name: "Rust Systems Patterns".to_string(),
                category: "books".to_string(),
                price_cents: 4599,
                in_stock: 12,
            },
            Product {
                sku: "mug-rpc".to_string(),
                name: "RPC Debugging Mug".to_string(),
                category: "gear".to_string(),
                price_cents: 1899,
                in_stock: 32,
            },
            Product {
                sku: "stickers-goridge".to_string(),
                name: "Goridge Sticker Pack".to_string(),
                category: "gear".to_string(),
                price_cents: 599,
                in_stock: 100,
            },
        ]
        .into_iter()
        .map(|product| (product.sku.clone(), product))
        .collect();

        CatalogService { products }
    }

    #[rpc(method = "Catalog.List")]
    pub fn list_products(&self, request: ListProductsRequest) -> ListProductsResponse {
        let mut products: Vec<_> = self
            .products
            .values()
            .filter(|product| {
                request
                    .category
                    .as_ref()
                    .is_none_or(|category| product.category == *category)
            })
            .cloned()
            .collect();
        products.sort_by(|left: &Product, right| left.sku.cmp(&right.sku));

        ListProductsResponse { products }
    }

    pub fn find(&self, sku: &str) -> Option<&Product> {
        self.products.get(sku)
    }
}
