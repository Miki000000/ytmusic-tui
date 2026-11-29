//@ rules: ui-mut-data, view-state-fields
//@ file: src/state.rs
use ratatui::widgets::ListState;
use ratatui_image::protocol::StatefulProtocol;

pub struct Data {
    pub tick: u64,
}

pub struct ViewState {
    pub search_list: ListState,
    pub lyrics_scroll: u16,
    pub cover: Option<StatefulProtocol>,
    pub tracks: Vec<Track>, //~ view-state-fields
    pub dirty: bool, //~ view-state-fields
}

//@ file: src/ui/lists.rs
use crate::state::{Data, ViewState};

fn draw(data: &Data, view: &mut ViewState) {}

fn writes(data: &mut Data) {} //~ ui-mut-data

fn owned(data: Data) {} //~ ui-mut-data

fn nested(slot: Option<&mut Data>) {} //~ ui-mut-data

fn shared(slot: Option<&Data>, all: &[&Data]) {}

//@ file: src/app.rs
use crate::state::Data;

fn update(data: &mut Data) {}
