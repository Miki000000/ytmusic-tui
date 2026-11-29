//@ rules: state-boundary, ui-state-write
//@ file: src/state.rs
pub struct State;
pub struct QueueState;
pub enum LibrarySection {}

impl QueueState {
    pub fn current_track(&self) {}
    pub fn next(&mut self) {}
}

//@ file: src/api.rs
use crate::state::{LibrarySection, State}; //~ state-boundary

fn reads(queue: &crate::state::QueueState) {} //~ state-boundary

//@ file: src/app/keys.rs
use crate::state::{LibrarySection, State};

fn writes(queue: &mut crate::state::QueueState) {}

//@ file: src/ui/lists.rs
use crate::state::State;

mod sub;

fn helper(state: &mut State) {}

fn draw(frame: &mut Frame, state: &mut State) {
    state.view = View::Queue; //~ ui-state-write
    state.tick += 1; //~ ui-state-write
    let queue = &mut state.queue; //~ ui-state-write
    state.queue.tracks.clear(); //~ ui-state-write
    state.queue.next(); //~ ui-state-write
    let popup = state.account.as_mut(); //~ ui-state-write
    let alias = state; //~ ui-state-write
    helper(&mut state.search); //~ ui-state-write
    crate::app::poke(state); //~ ui-state-write
    frame.render(area, state); //~ ui-state-write
    for track in state.queue.tracks.iter_mut() {} //~ ui-state-write
    println!("{}", { state.tick = 0; 1 }); //~ ui-state-write
    state
        .queue
        .tracks
        .clear(); //~ ui-state-write
    frame.render_stateful_widget(widget, area, &mut state.search.list);
    state.lyrics.scroll = 3;
    if let Some(cover) = state.cover.as_mut() {
        draw_cover(cover);
    }
    let list = state.account.as_mut().map(|popup| &mut popup.list);
    let len = state.queue.tracks.len();
    let track = state.queue.current_track();
    let queue = &state.queue;
    sub::draw(frame, area, state);
    helper(state);
    super::theme::paint(state);
    let text = format!("{}", state.tick);
}

fn renamed(view: &mut State) {} //~ ui-state-write

fn reader(state: &State) {
    let alias = state;
}
