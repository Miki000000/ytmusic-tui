//@ rules: data-interior-mutability
//@ file: src/state.rs
use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use crate::model::Track;

pub struct Data {
    pub queue: QueueState,
    pub tick: std::cell::Cell<u64>, //~ data-interior-mutability
    pub cover: Option<StatefulProtocol>,
}

pub struct QueueState {
    pub tracks: Vec<Track>,
    pub cache: Arc<Mutex<Vec<u8>>>, //~ data-interior-mutability
}

/// Not reachable from `Data`, so the app may keep a lock here.
pub struct Worker {
    pub jobs: Mutex<Vec<u8>>,
}

//@ file: src/model.rs
use std::sync::atomic::AtomicBool;

pub struct Track {
    pub id: String,
    pub liked: AtomicBool, //~ data-interior-mutability
    pub kind: Kind,
}

pub enum Kind {
    Song(RefCell<String>), //~ data-interior-mutability
    Video,
}

//@ file: src/app.rs
pub struct Worker {
    pub jobs: std::sync::Mutex<Vec<u8>>,
}
