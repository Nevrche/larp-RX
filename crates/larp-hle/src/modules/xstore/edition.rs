//! Offline edition selection for the GTA VI compatibility test.
//! Product identity comes from Microsoft's public catalog, not an invented SKU.
//! This describes ownership only; story progression and content availability
//! remain the title's responsibility. Restart to change edition.

use std::ffi::{c_char, c_void};
use std::sync::OnceLock;

pub const ULTIMATE_ID: &str = "9PN4LLBR8RCH";
pub const DURABLE: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edition {
    Standard,
    Ultimate,
}

fn parse(value: &str) -> Option<Edition> {
    match value {
        "standard" => Some(Edition::Standard),
        "ultimate" => Some(Edition::Ultimate),
        _ => None,
    }
}

pub fn ultimate() -> bool {
    static SELECTED: OnceLock<Edition> = OnceLock::new();
    let selected = SELECTED.get_or_init(|| {
        let value = std::env::var("LARP_EDITION").unwrap_or_else(|_| "ultimate".into());
        let selected = parse(&value).unwrap_or_else(|| {
            tracing::error!(value, "unrecognized LARP_EDITION; using standard");
            Edition::Standard
        });
        tracing::info!(?selected, "offline edition selected (restart to change)");
        selected
    });
    *selected == Edition::Ultimate && crate::runtime::title().id == 0x7952_987a
}

pub fn owns(id: &str, ultimate: bool) -> bool {
    ultimate && id == ULTIMATE_ID
}

// Public XStore ABI. Layout is also cross-checked against the title callbacks:
// product.kind +0x30, owned +0x91, skus +0xa8; SKU stride 0x110,
// SKU owned +0x79 and collection quantity +0xa0.
#[repr(C)]
#[derive(Clone, Copy)]
struct Price {
    base: f32,
    current: f32,
    recurrence: f32,
    currency: *const c_char,
    formatted_base: [u8; 16],
    formatted_current: [u8; 16],
    formatted_recurrence: [u8; 16],
    sale: bool,
    sale_end: i64,
}

#[repr(C)]
struct Collection {
    acquired: i64,
    start: i64,
    end: i64,
    trial: bool,
    trial_seconds: u32,
    quantity: u32,
    campaign: *const c_char,
    developer_offer: *const c_char,
}

#[repr(C)]
struct Subscription {
    trial: bool,
    trial_unit: u32,
    trial_period: u32,
    billing_unit: u32,
    billing_period: u32,
}

#[repr(C)]
struct Sku {
    id: *const c_char,
    title: *const c_char,
    description: *const c_char,
    language: *const c_char,
    price: Price,
    trial: bool,
    owned: bool,
    collection: Collection,
    subscription: bool,
    subscription_info: Subscription,
    bundle_count: u32,
    bundles: *const *const c_char,
    image_count: u32,
    images: *const c_void,
    video_count: u32,
    videos: *const c_void,
    availability_count: u32,
    availabilities: *const c_void,
}

#[repr(C)]
pub struct Product {
    id: *const c_char,
    title: *const c_char,
    description: *const c_char,
    language: *const c_char,
    offer: *const c_char,
    link: *const c_char,
    kind: u32,
    price: Price,
    download: bool,
    owned: bool,
    keyword_count: u32,
    keywords: *const *const c_char,
    sku_count: u32,
    skus: *const Sku,
    image_count: u32,
    images: *const c_void,
    video_count: u32,
    videos: *const c_void,
}

// SAFETY: these private immutable statics contain only pointers to immutable
// process-lifetime C strings and SKU data. The title receives const pointers.
unsafe impl Sync for Sku {}
unsafe impl Sync for Product {}

const fn empty_price() -> Price {
    // SAFETY: all fields are numbers, bools, byte arrays or raw pointers.
    unsafe { std::mem::zeroed() }
}

static SKU: Sku = {
    // SAFETY: these ABI types contain no references or nonzero-only fields.
    let mut sku: Sku = unsafe { std::mem::zeroed() };
    sku.id = c"0017".as_ptr();
    sku.title = c"Grand Theft Auto VI: Ultimate Edition Upgrade".as_ptr();
    sku.description = c"".as_ptr();
    sku.language = c"en-US".as_ptr();
    sku.price = empty_price();
    sku.owned = true;
    sku.collection.quantity = 1;
    sku.collection.campaign = c"".as_ptr();
    sku.collection.developer_offer = c"".as_ptr();
    sku
};

static PRODUCT: Product = {
    // SAFETY: all fields are valid when zero initialized.
    let mut product: Product = unsafe { std::mem::zeroed() };
    product.id = c"9PN4LLBR8RCH".as_ptr();
    product.title = c"Grand Theft Auto VI: Ultimate Edition Upgrade".as_ptr();
    product.description = c"".as_ptr();
    product.language = c"en-US".as_ptr();
    product.offer = c"Special Edition Content".as_ptr();
    product.link = c"".as_ptr();
    product.kind = DURABLE;
    product.price = empty_price();
    product.owned = true;
    // Entitlement-only product: no made-up installed package or download path.
    product.sku_count = 1;
    product.skus = &SKU;
    product
};

pub fn product() -> &'static Product {
    &PRODUCT
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;
    use std::mem::{offset_of, size_of};

    #[test]
    fn edition_test_is_scoped_to_the_ultimate_upgrade() {
        assert_eq!(parse("standard"), Some(Edition::Standard));
        assert_eq!(parse("ultimate"), Some(Edition::Ultimate));
        assert_eq!(parse("typo"), None);
        assert!(!owns(ULTIMATE_ID, false));
        assert!(owns(ULTIMATE_ID, true));
        assert!(!owns("9PLVSSH8849X", true)); // Separate Vintage pack.
        assert!(!owns("unrelated-product", true));
    }

    #[test]
    fn store_abi_matches_the_native_game_callbacks() {
        assert_eq!(size_of::<Price>(), 0x58);
        assert_eq!(size_of::<Sku>(), 0x110);
        assert_eq!(offset_of!(Sku, owned), 0x79);
        assert_eq!(
            offset_of!(Sku, collection) + offset_of!(Collection, quantity),
            0xa0
        );
        assert_eq!(offset_of!(Product, kind), 0x30);
        assert_eq!(offset_of!(Product, owned), 0x91);
        assert_eq!(offset_of!(Product, skus), 0xa8);
        assert_eq!(size_of::<Product>(), 0xd0);
        // SAFETY: immutable static NUL-terminated strings.
        assert_eq!(
            unsafe { CStr::from_ptr(PRODUCT.offer) }.to_bytes(),
            b"Special Edition Content"
        );
    }
}
