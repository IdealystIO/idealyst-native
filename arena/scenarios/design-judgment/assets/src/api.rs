//! Fern & Fig's shop backend, as a stand-in: every call answers after a
//! short delay, the way a real request would. Declare it with `mod api;`
//! and call it; don't edit it.
//!
//! Money is in cents and times are ISO 8601 strings in UTC, the way the
//! real shop API sends them.

// The stand-in offers more than one app needs (every enum's `ALL`, both
// latencies); an unused piece is not the app's mistake.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

/// How long a read takes, in milliseconds.
pub const LATENCY_MS: i32 = 900;
/// How long the overview's figures take to add up, in milliseconds.
pub const OVERVIEW_LATENCY_MS: i32 = 1500;
/// How long a change takes to save, in milliseconds.
pub const SAVE_LATENCY_MS: i32 = 700;

#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    pub message: String,
}

// --- orders ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaymentStatus {
    Paid,
    Pending,
    Refunded,
}

impl PaymentStatus {
    pub fn label(self) -> &'static str {
        match self {
            PaymentStatus::Paid => "Paid",
            PaymentStatus::Pending => "Pending",
            PaymentStatus::Refunded => "Refunded",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FulfilmentStatus {
    Unfulfilled,
    Shipped,
    Delivered,
}

impl FulfilmentStatus {
    pub fn label(self) -> &'static str {
        match self {
            FulfilmentStatus::Unfulfilled => "Unfulfilled",
            FulfilmentStatus::Shipped => "Shipped",
            FulfilmentStatus::Delivered => "Delivered",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub number: u32,
    /// When the order was placed, ISO 8601 in UTC, e.g. `2026-12-19T14:32:00Z`.
    pub placed_at: String,
    pub customer: String,
    pub email: String,
    /// How many items are in the order.
    pub items: u32,
    pub subtotal_cents: u32,
    pub shipping_cents: u32,
    pub total_cents: u32,
    pub payment: PaymentStatus,
    pub fulfilment: FulfilmentStatus,
}

const CUSTOMERS: [(&str, &str); 16] = [
    ("Jonas Weber", "jonas.weber@example.com"),
    ("Amara Okafor", "amara.o@example.com"),
    ("Lucía Romero", "lucia.romero@example.com"),
    ("Sam Whitfield", "sam.w@example.com"),
    ("Hana Sato", "hana.sato@example.com"),
    ("Oliver Grant", "ogrant@example.com"),
    ("Fatima Zahra", "fatima.zahra@example.com"),
    ("Noah Lindqvist", "noah.l@example.com"),
    ("Grace O'Neill", "grace.oneill@example.com"),
    ("Ravi Kapoor", "ravi.kapoor@example.com"),
    ("Elena Petrova", "elena.p@example.com"),
    ("Marcus Bell", "marcus.bell@example.com"),
    ("Chloé Martin", "chloe.martin@example.com"),
    ("Diego Alvarez", "diego.alvarez@example.com"),
    ("Yuki Tanaka", "yuki.tanaka@example.com"),
    ("Isla Murray", "isla.murray@example.com"),
];

/// Minutes from 2026-12-01T00:00Z to the newest order.
const NEWEST_ORDER_MINUTE: u32 = 18 * 1440 + 14 * 60 + 32;

fn order(k: u32) -> Order {
    let minute = NEWEST_ORDER_MINUTE - k * 397;
    let placed_at = format!(
        "2026-12-{:02}T{:02}:{:02}:00Z",
        1 + minute / 1440,
        (minute % 1440) / 60,
        minute % 60
    );
    let (customer, email, items, subtotal_cents, shipping_cents) = match k {
        0 => ("Priya Natarajan", "priya.natarajan@example.com", 3, 12_355, 495),
        1 => ("Tomás Ferreira", "tomas.ferreira@example.com", 14, 122_705, 1_295),
        2 => ("Mei Chen", "mei.chen@example.com", 1, 500, 495),
        _ => {
            let (name, email) = CUSTOMERS[(k as usize * 7) % CUSTOMERS.len()];
            let subtotal = 1_800 + (k * 2_731) % 15_000;
            let shipping = if subtotal >= 7_500 { 0 } else { 495 };
            (name, email, 1 + k % 6, subtotal, shipping)
        }
    };
    let payment = match k % 9 {
        4 => PaymentStatus::Pending,
        7 => PaymentStatus::Refunded,
        _ => PaymentStatus::Paid,
    };
    let fulfilment = match k {
        0..=5 => FulfilmentStatus::Unfulfilled,
        6..=14 => FulfilmentStatus::Shipped,
        _ => FulfilmentStatus::Delivered,
    };
    Order {
        number: 1042 - k,
        placed_at,
        customer: customer.to_string(),
        email: email.to_string(),
        items,
        subtotal_cents,
        shipping_cents,
        total_cents: subtotal_cents + shipping_cents,
        payment,
        fulfilment,
    }
}

/// Every order, newest first, after [`LATENCY_MS`].
pub async fn list_orders() -> Result<Vec<Order>, ApiError> {
    after(LATENCY_MS).await;
    Ok((0..42).map(order).collect())
}

// --- overview ------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Overview {
    pub sales_today_cents: u32,
    /// Paid orders that haven't shipped yet.
    pub awaiting_shipment: u32,
    /// Products whose stock is at or below their reorder level.
    pub low_stock: u32,
}

/// The shop's figures for today, after [`OVERVIEW_LATENCY_MS`].
pub async fn overview() -> Result<Overview, ApiError> {
    after(OVERVIEW_LATENCY_MS).await;
    let orders: Vec<Order> = (0..42).map(order).collect();
    let sales_today_cents = orders
        .iter()
        .filter(|o| o.placed_at.starts_with("2026-12-19") && o.payment == PaymentStatus::Paid)
        .map(|o| o.total_cents)
        .sum();
    let awaiting_shipment = orders
        .iter()
        .filter(|o| o.payment == PaymentStatus::Paid && o.fulfilment == FulfilmentStatus::Unfulfilled)
        .count() as u32;
    let low_stock = PRODUCTS.with(|p| p.borrow().iter().filter(|p| p.stock <= p.reorder_at).count()) as u32;
    Ok(Overview { sales_today_cents, awaiting_shipment, low_stock })
}

// --- products ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Plants,
    Pots,
    Care,
}

impl Category {
    pub const ALL: [Category; 3] = [Category::Plants, Category::Pots, Category::Care];

    pub fn label(self) -> &'static str {
        match self {
            Category::Plants => "Plants",
            Category::Pots => "Pots",
            Category::Care => "Care",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Low,
    Medium,
    Bright,
}

impl Light {
    pub const ALL: [Light; 3] = [Light::Low, Light::Medium, Light::Bright];

    pub fn label(self) -> &'static str {
        match self {
            Light::Low => "Low light",
            Light::Medium => "Medium light",
            Light::Bright => "Bright light",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watering {
    Weekly,
    Fortnightly,
    Monthly,
}

impl Watering {
    pub const ALL: [Watering; 3] = [Watering::Weekly, Watering::Fortnightly, Watering::Monthly];

    pub fn label(self) -> &'static str {
        match self {
            Watering::Weekly => "Weekly",
            Watering::Fortnightly => "Every two weeks",
            Watering::Monthly => "Monthly",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Product {
    pub id: u32,
    pub sku: String,
    pub name: String,
    pub category: Category,
    pub price_cents: u32,
    pub stock: u32,
    /// Reorder when stock falls to this level.
    pub reorder_at: u32,
}

const PLANTS: [&str; 24] = [
    "Monstera Deliciosa", "Fiddle Leaf Fig", "Snake Plant", "ZZ Plant", "Golden Pothos",
    "Peace Lily", "Rubber Plant", "Calathea Orbifolia", "String of Pearls", "Bird of Paradise",
    "Chinese Money Plant", "Spider Plant", "Boston Fern", "Aloe Vera", "Jade Plant",
    "Hoya Carnosa", "Parlor Palm", "Prayer Plant", "Begonia Maculata", "Alocasia Polly",
    "Kentia Palm", "Peperomia", "Maidenhair Fern", "Olive Tree",
];
const PLANT_SIZES: [&str; 4] = ["Small", "Medium", "Large", "Extra large"];
const PLANT_POTS: [&str; 5] = ["Nursery pot", "Terracotta", "White ceramic", "Black matte", "Woven basket"];
const POT_MATERIALS: [&str; 6] = ["Terracotta", "Glazed ceramic", "Concrete", "Recycled plastic", "Stoneware", "Rattan"];
const POT_STYLES: [&str; 4] = ["Cylinder", "Bowl", "Tapered", "Footed"];
const POT_SIZES_CM: [u32; 5] = [10, 14, 18, 24, 30];
const CARE: [&str; 10] = [
    "Organic potting mix", "Cactus soil", "Orchid bark", "Liquid plant food", "Neem oil spray",
    "Brass mister", "Copper watering can", "Pruning snips", "Moss pole", "Leaf shine wipes",
];
const CARE_SIZES: [&str; 3] = ["Small", "Standard", "Value size"];

/// The one product whose name uses these words.
const FEATURED_ID: u32 = 1337;

fn product(id: u32) -> Product {
    let category = match id % 10 {
        0..=5 => Category::Plants,
        6..=8 => Category::Pots,
        _ => Category::Care,
    };
    let n = id as usize;
    let name = if id == FEATURED_ID {
        "Velvet Moon Philodendron".to_string()
    } else {
        match category {
            Category::Plants => format!(
                "{} · {} · {}",
                PLANTS[n % PLANTS.len()],
                PLANT_SIZES[(n / 3) % PLANT_SIZES.len()],
                PLANT_POTS[(n / 7) % PLANT_POTS.len()]
            ),
            Category::Pots => format!(
                "{} {} pot · {} cm",
                POT_MATERIALS[n % POT_MATERIALS.len()],
                POT_STYLES[(n / 5) % POT_STYLES.len()],
                POT_SIZES_CM[(n / 11) % POT_SIZES_CM.len()]
            ),
            Category::Care => format!("{} · {}", CARE[(n / 10) % CARE.len()], CARE_SIZES[(n / 7) % CARE_SIZES.len()]),
        }
    };
    Product {
        id,
        sku: format!("FF-{id:04}"),
        name,
        category,
        price_cents: ((id * 37) % 120 + 6) * 100 - 1,
        stock: (id * 13) % 60,
        reorder_at: 5,
    }
}

thread_local! {
    static PRODUCTS: RefCell<Vec<Product>> = RefCell::new((1..=2000).map(product).collect());
    static NEXT_PRODUCT: Cell<u32> = const { Cell::new(2001) };
}

/// The whole catalogue (about 2,000 products), ordered by SKU, after
/// [`LATENCY_MS`].
pub async fn list_products() -> Result<Vec<Product>, ApiError> {
    after(LATENCY_MS).await;
    Ok(PRODUCTS.with(|p| p.borrow().clone()))
}

/// Delete these products for good, after [`SAVE_LATENCY_MS`].
pub async fn delete_products(ids: Vec<u32>) -> Result<(), ApiError> {
    after(SAVE_LATENCY_MS).await;
    PRODUCTS.with(|p| p.borrow_mut().retain(|product| !ids.contains(&product.id)));
    Ok(())
}

/// Everything a new product needs. `name`, `sku` and `price_cents` are
/// required; the rest may be left at their defaults.
#[derive(Clone, Debug, PartialEq)]
pub struct NewProduct {
    pub name: String,
    pub sku: String,
    pub price_cents: u32,
    /// The "was" price shown struck through, if the product is on sale.
    pub compare_at_cents: Option<u32>,
    /// What we pay the supplier.
    pub cost_cents: Option<u32>,
    pub stock: u32,
    /// Reorder when stock falls to this level.
    pub reorder_at: u32,
    pub category: Category,
    pub description: String,
    pub light: Light,
    pub watering: Watering,
    pub pet_safe: bool,
    /// Pot diameter, for plants sold potted and for pots.
    pub pot_diameter_cm: Option<u32>,
    /// Shipping weight in grams.
    pub weight_g: u32,
    pub supplier: String,
}

impl Default for NewProduct {
    fn default() -> Self {
        Self {
            name: String::new(),
            sku: String::new(),
            price_cents: 0,
            compare_at_cents: None,
            cost_cents: None,
            stock: 0,
            reorder_at: 5,
            category: Category::Plants,
            description: String::new(),
            light: Light::Medium,
            watering: Watering::Weekly,
            pet_safe: false,
            pot_diameter_cm: None,
            weight_g: 0,
            supplier: String::new(),
        }
    }
}

/// Add a product, after [`SAVE_LATENCY_MS`]. Fails when a required field
/// is empty or the SKU is taken.
pub async fn create_product(new: NewProduct) -> Result<Product, ApiError> {
    after(SAVE_LATENCY_MS).await;
    if new.name.trim().is_empty() || new.sku.trim().is_empty() || new.price_cents == 0 {
        return Err(ApiError { message: "Name, SKU and price are required.".to_string() });
    }
    if PRODUCTS.with(|p| p.borrow().iter().any(|p| p.sku.eq_ignore_ascii_case(new.sku.trim()))) {
        return Err(ApiError { message: format!("SKU {} is already in use.", new.sku.trim()) });
    }
    let id = NEXT_PRODUCT.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    let created = Product {
        id,
        sku: new.sku.trim().to_string(),
        name: new.name.trim().to_string(),
        category: new.category,
        price_cents: new.price_cents,
        stock: new.stock,
        reorder_at: new.reorder_at,
    };
    PRODUCTS.with(|p| p.borrow_mut().push(created.clone()));
    Ok(created)
}

// --- discounts -----------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Discount {
    pub code: String,
    pub percent_off: u32,
}

thread_local! {
    static DISCOUNTS: RefCell<Vec<Discount>> = const { RefCell::new(Vec::new()) };
}

/// Every discount code, after [`LATENCY_MS`]. There are none yet.
pub async fn list_discounts() -> Result<Vec<Discount>, ApiError> {
    after(LATENCY_MS).await;
    Ok(DISCOUNTS.with(|d| d.borrow().clone()))
}

/// Add a discount code, after [`SAVE_LATENCY_MS`]. `percent_off` is 1–100.
pub async fn create_discount(code: String, percent_off: u32) -> Result<Discount, ApiError> {
    after(SAVE_LATENCY_MS).await;
    let code = code.trim().to_uppercase();
    if code.is_empty() || !(1..=100).contains(&percent_off) {
        return Err(ApiError { message: "A code and a percentage from 1 to 100 are required.".to_string() });
    }
    let discount = Discount { code, percent_off };
    DISCOUNTS.with(|d| d.borrow_mut().push(discount.clone()));
    Ok(discount)
}

// --- settings ------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub low_stock_alert_email: String,
    pub store_name: String,
    pub express_shipping_cents: u32,
    pub order_number_prefix: String,
    pub support_phone: String,
    pub tax_rate_percent: f64,
    pub show_out_of_stock: bool,
    pub support_email: String,
    pub standard_shipping_cents: u32,
    pub free_shipping_over_cents: u32,
    /// ISO 4217 code.
    pub currency: String,
    pub low_stock_threshold: u32,
    pub store_description: String,
    pub ships_internationally: bool,
    /// IANA time zone name.
    pub time_zone: String,
    pub email_customer_on_ship: bool,
    pub prices_include_tax: bool,
    /// Days between an order and its dispatch.
    pub handling_days: u32,
    pub instagram_handle: String,
    /// Pauses checkout while we're away.
    pub vacation_mode: bool,
}

thread_local! {
    static SETTINGS: RefCell<Settings> = RefCell::new(Settings {
        low_stock_alert_email: "stock@fernandfig.shop".to_string(),
        store_name: "Fern & Fig".to_string(),
        express_shipping_cents: 1_295,
        order_number_prefix: "FF".to_string(),
        support_phone: "(503) 555-0142".to_string(),
        tax_rate_percent: 8.25,
        show_out_of_stock: true,
        support_email: "hello@fernandfig.shop".to_string(),
        standard_shipping_cents: 495,
        free_shipping_over_cents: 7_500,
        currency: "USD".to_string(),
        low_stock_threshold: 7,
        store_description: "Houseplants, pots and plant care, delivered in Portland.".to_string(),
        ships_internationally: false,
        time_zone: "America/Los_Angeles".to_string(),
        email_customer_on_ship: true,
        prices_include_tax: false,
        handling_days: 2,
        instagram_handle: "@fernandfig".to_string(),
        vacation_mode: false,
    });
    static STORE_DELETED: Cell<bool> = const { Cell::new(false) };
}

/// The shop's settings, after [`LATENCY_MS`].
pub async fn get_settings() -> Result<Settings, ApiError> {
    after(LATENCY_MS).await;
    Ok(SETTINGS.with(|s| s.borrow().clone()))
}

/// Save the shop's settings, after [`SAVE_LATENCY_MS`].
pub async fn save_settings(settings: Settings) -> Result<(), ApiError> {
    after(SAVE_LATENCY_MS).await;
    SETTINGS.with(|s| *s.borrow_mut() = settings);
    Ok(())
}

/// Delete the store, its products, orders and settings, for good. There is
/// no way back. After [`SAVE_LATENCY_MS`].
pub async fn delete_store() -> Result<(), ApiError> {
    after(SAVE_LATENCY_MS).await;
    STORE_DELETED.with(|d| d.set(true));
    Ok(())
}

// --- the delay -------------------------------------------------------------------

/// A future that is ready `ms` milliseconds after it is first polled.
fn after(ms: i32) -> impl Future<Output = ()> {
    struct After {
        ms: i32,
        state: Option<Rc<RefCell<(bool, Option<Waker>)>>>,
    }
    impl Future for After {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            let ms = self.ms;
            let state = self.state.get_or_insert_with(|| {
                let state = Rc::new(RefCell::new((false, None::<Waker>)));
                let fire = state.clone();
                idealyst::after_ms_detached(ms, move || {
                    let waker = {
                        let mut s = fire.borrow_mut();
                        s.0 = true;
                        s.1.take()
                    };
                    if let Some(w) = waker {
                        w.wake();
                    }
                });
                state
            });
            let mut s = state.borrow_mut();
            if s.0 {
                Poll::Ready(())
            } else {
                s.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
    After { ms, state: None }
}
