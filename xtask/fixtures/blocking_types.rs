//@ rules: blocking-transitive
//@ file: src/store.rs
pub struct Store;

impl Store {
    pub fn new() -> Self { Self }
    pub fn open(path: &str) -> Result<Self, Failure> { Ok(Self) }
    pub fn maybe() -> Option<Self> { None }
    pub fn count() -> usize { 0 }
    pub fn load(&self) { std::fs::read(p); }
    pub fn peek(&self) -> u8 { 0 }
}

pub struct Other;

impl Other {
    pub fn new() -> Self { Self }
    pub fn load(&self) {}
}

//@ file: src/app.rs
use std::rc::Rc;
use std::sync::Arc;
use crate::store::{Other, Store};

struct App {
    store: Store,
    shared: Arc<Store>,
    boxed: Box<Store>,
    counted: Rc<Store>,
    other: Other,
    size: u32,
}

impl App {
    async fn field(&self) {
        self.store.load(); //~ blocking-transitive
        self.shared.load(); //~ blocking-transitive
        self.boxed.load(); //~ blocking-transitive
        self.counted.load(); //~ blocking-transitive
        self.other.load();
        self.store.peek();
        self.size.load();
        self.missing.load();
    }
}

async fn parameters(store: &Store, shared: Arc<Store>, other: &mut Other, plain: u8) {
    store.load(); //~ blocking-transitive
    shared.load(); //~ blocking-transitive
    other.load();
    plain.load();
}

async fn annotated() {
    let store: Store = make();
    store.load(); //~ blocking-transitive
    let shared: Arc<Store> = make();
    shared.load(); //~ blocking-transitive
    let other: Other = make();
    other.load();
}

async fn constructed() -> Result<(), Failure> {
    let store = Store::new();
    store.load(); //~ blocking-transitive
    let opened = Store::open("x")?;
    opened.load(); //~ blocking-transitive
    let maybe = Store::maybe().expect("present");
    maybe.load(); //~ blocking-transitive
    let full = crate::store::Store::new();
    full.load(); //~ blocking-transitive
    let result = Store::open("x");
    result.load();
    let wrongly = Store::new()?;
    wrongly.load();
    let count = Store::count();
    count.load();
    let other = Other::new();
    other.load();
    Ok(())
}

async fn shadowed(other: Other) {
    let store = Store::new();
    let store = other;
    store.load();
    let outer = Store::new();
    {
        let outer = make_other();
        outer.load();
    }
    outer.load(); //~ blocking-transitive
}

async fn parameter_shadowed(store: &Store) {
    let store = unknown();
    store.load();
}

async fn bound_by_patterns(items: Vec<u8>) {
    let store = Store::new();
    items.iter().for_each(|store| { store.load(); });
    for store in items { store.load(); }
    if let Some(store) = find() { store.load(); }
    match find() { Some(store) => store.load(), None => {} }
    let (store, rest) = split();
    store.load();
}

async fn visible_after_inner_patterns(items: Vec<u8>) {
    let store = Store::new();
    for store in items { store.peek(); }
    store.load(); //~ blocking-transitive
}

fn sync_helper(store: &Store) {
    store.load();
}

async fn through_helper(store: &Store) {
    sync_helper(store); //~ blocking-transitive
}

//@ file: src/a.rs
pub struct Cache;

impl Cache {
    pub fn load(&self) { std::fs::read(p); }
}

//@ file: src/b.rs
pub struct Cache;

impl Cache {
    pub fn new() -> Self { Self }
    pub fn load(&self) {}
}

//@ file: src/user.rs
use crate::b;

// same-named types share one key, so the blocking `a::Cache::load` is attributed to `b::Cache::load` too
async fn same_name_other_module() {
    let cache = b::Cache::new();
    cache.load(); //~ blocking-transitive
}

//@ file: src/client.rs
pub struct Client;

impl Client {
    pub fn get(&self) { std::fs::read(p); }
}

//@ file: src/http.rs
use reqwest::Client as Http;

async fn external_type(client: &reqwest::Client, aliased: Http) {
    client.get();
    aliased.get();
}
