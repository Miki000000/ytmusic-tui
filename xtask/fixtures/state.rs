//@ rules: state-boundary
//@ file: src/state.rs
pub struct Data;
pub struct QueueState;
pub enum View {}

impl QueueState {
    pub fn current_track(&self) {}
    pub fn next(&mut self) {}
}

//@ file: src/api.rs
use crate::state::{Data, View}; //~ state-boundary

fn reads(queue: &crate::state::QueueState) {} //~ state-boundary

//@ file: src/app/keys.rs
use crate::state::{Data, View};

fn writes(queue: &mut crate::state::QueueState) {}
