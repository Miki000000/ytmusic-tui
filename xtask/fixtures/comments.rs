//@ rules: comment-without-why, redundant-doc, redundant-comment, commented-out-code, todo-marker
//@ file: src/queue.rs
//! Queue. //~ redundant-doc

/// The play queue. //~ redundant-doc
struct Queue {
    play: u8,
}

/// The play queue, oldest first. //~ redundant-doc
struct PlayQueue {}

/// Draws the frame; skipped while minimized. //~ redundant-doc
fn draw_frame() {}

/// Char index into input, not a byte offset.
struct Cursor;

/// Blocks until the device is ready.
fn open() {}

fn work() {
    let mut count = 0;
    // increment count //~ redundant-comment
    count += 1;
    // parse the header //~ comment-without-why
    parse();
    // anything else is ignored //~ comment-without-why
    other();
    // yt-dlp exits 1 on the homepage URL, so its status is ignored
    run();
    // let x = foo(1); //~ commented-out-code
    // bar(x);
    first();
    // done; //~ comment-without-why
    finish();
    // TODO: later, since upstream is broken //~ todo-marker
}

fn trailing() {
    let mut count = 0;
    count += 1; // increment count //~ redundant-comment
}

// fn old() { //~ commented-out-code
//     1;
// }
fn current() {}

/// FIXME later //~ todo-marker
fn fixme() {}
