use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Serialize)]
pub struct Product {
    pub sku: String,
    pub name: String,
    pub category: String,
    pub price_cents: u32,
    pub in_stock: u32,
}

#[derive(Debug, Deserialize)]
pub struct ListProductsRequest {
    pub category: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ListProductsResponse {
    pub products: Vec<Product>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LineItem {
    pub sku: String,
    pub quantity: u32,
}

#[derive(Debug, Deserialize)]
pub struct QuoteOrderRequest {
    pub customer_id: String,
    pub items: Vec<LineItem>,
    pub coupon: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct QuotedItem {
    pub sku: String,
    pub name: String,
    pub quantity: u32,
    pub unit_price_cents: u32,
    pub line_total_cents: u32,
}

#[derive(Debug, Serialize)]
pub struct QuoteOrderResponse {
    pub customer_id: String,
    pub items: Vec<QuotedItem>,
    pub subtotal_cents: u32,
    pub discount_cents: u32,
    pub total_cents: u32,
}

#[derive(Debug, Deserialize)]
pub struct SubmitOrderRequest {
    pub customer_id: String,
    pub email: String,
    pub items: Vec<LineItem>,
    pub coupon: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SubmitOrderResponse {
    pub order_id: String,
    pub status: String,
    pub total_cents: u32,
    pub message: String,
}

#[derive(Debug, Clone)]
pub enum AppError {
    EmptyCart,
    InvalidEmail,
    InvalidQuantity {
        sku: String,
    },
    UnknownSku {
        sku: String,
    },
    InsufficientStock {
        sku: String,
        requested: u32,
        available: u32,
    },
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::EmptyCart => write!(f, "order must contain at least one line item"),
            AppError::InvalidEmail => write!(f, "email address is invalid"),
            AppError::InvalidQuantity { sku } => {
                write!(f, "quantity for sku {sku} must be greater than zero")
            }
            AppError::UnknownSku { sku } => write!(f, "unknown sku: {sku}"),
            AppError::InsufficientStock {
                sku,
                requested,
                available,
            } => write!(
                f,
                "insufficient stock for {sku}: requested {requested}, available {available}"
            ),
        }
    }
}
