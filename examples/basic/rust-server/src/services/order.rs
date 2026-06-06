use crate::domain::{
    AppError, LineItem, QuoteOrderRequest, QuoteOrderResponse, QuotedItem, SubmitOrderRequest,
    SubmitOrderResponse,
};
use crate::services::CatalogService;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub struct OrderService {
    catalog: Arc<CatalogService>,
    next_order_id: AtomicU64,
}

#[rustdge::rpc_service]
impl OrderService {
    pub fn new(catalog: Arc<CatalogService>) -> Self {
        OrderService {
            catalog,
            next_order_id: AtomicU64::new(1000),
        }
    }

    #[rpc(method = "Orders.Quote")]
    pub fn quote(&self, request: QuoteOrderRequest) -> Result<QuoteOrderResponse, AppError> {
        let (items, subtotal_cents) = self.price_items(&request.items)?;
        let discount_cents = discount_for(&request.coupon, subtotal_cents);
        let total_cents = subtotal_cents.saturating_sub(discount_cents);

        Ok(QuoteOrderResponse {
            customer_id: request.customer_id,
            items,
            subtotal_cents,
            discount_cents,
            total_cents,
        })
    }

    #[rpc(method = "Orders.Submit")]
    pub fn submit(&self, request: SubmitOrderRequest) -> Result<SubmitOrderResponse, AppError> {
        if !request.email.contains('@') {
            return Err(AppError::InvalidEmail);
        }

        let quote = self.quote(QuoteOrderRequest {
            customer_id: request.customer_id,
            items: request.items,
            coupon: request.coupon,
        })?;

        let id = self.next_order_id.fetch_add(1, Ordering::Relaxed);

        Ok(SubmitOrderResponse {
            order_id: format!("ORD-{id}"),
            status: "accepted".to_string(),
            total_cents: quote.total_cents,
            message: format!("order accepted for {}", quote.customer_id),
        })
    }

    fn price_items(&self, items: &[LineItem]) -> Result<(Vec<QuotedItem>, u32), AppError> {
        if items.is_empty() {
            return Err(AppError::EmptyCart);
        }

        let mut quoted_items = Vec::with_capacity(items.len());
        let mut subtotal_cents = 0u32;

        for item in items {
            if item.quantity == 0 {
                return Err(AppError::InvalidQuantity {
                    sku: item.sku.clone(),
                });
            }

            let product = self
                .catalog
                .find(&item.sku)
                .ok_or_else(|| AppError::UnknownSku {
                    sku: item.sku.clone(),
                })?;

            if item.quantity > product.in_stock {
                return Err(AppError::InsufficientStock {
                    sku: item.sku.clone(),
                    requested: item.quantity,
                    available: product.in_stock,
                });
            }

            let line_total_cents = product.price_cents * item.quantity;
            subtotal_cents += line_total_cents;

            quoted_items.push(QuotedItem {
                sku: product.sku.clone(),
                name: product.name.clone(),
                quantity: item.quantity,
                unit_price_cents: product.price_cents,
                line_total_cents,
            });
        }

        Ok((quoted_items, subtotal_cents))
    }
}

fn discount_for(coupon: &Option<String>, subtotal_cents: u32) -> u32 {
    match coupon.as_deref() {
        Some("RUST10") => subtotal_cents / 10,
        _ => 0,
    }
}
