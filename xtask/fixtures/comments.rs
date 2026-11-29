//@ rules: comment-without-why, redundant-doc, redundant-comment, commented-out-code, todo-marker
//@ file: src/queue.rs
//! Queue. //~ redundant-doc

/// The play queue. //~ redundant-doc
struct Queue {
    play: u8,
}

/// The play queue, oldest first.
struct PlayQueue {}

/// Draws the frame; skipped while minimized.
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

//@ file: src/block.rs
fn blocks() {
    /* parse the header */ //~ comment-without-why
    parse();
    /* yt-dlp exits 1 on the homepage URL, so its status is ignored */
    run();
    /* //~ commented-out-code
     * let x = foo(1);
     */
    first();
    // foo(bar) //~ commented-out-code
    second();
    // .map(|item| item + 1) //~ commented-out-code
    third();
    // retry (see below), since reads race
    fourth();
    // done, because nothing is left
    fifth();
}

//@ file: src/clean.rs
//! Why this module exists, since the reader cannot guess it.

/// Seconds, not milliseconds, because mpv reports f64 seconds.
fn clean() {
    // yt-dlp exits 1 on the homepage URL, so its status is ignored
    run();
    // SAFETY: the pointer outlives the call
    run();
    // shortcut: linear scan, upgrade past 1k entries
    run();
    count += 1; // retry once since the first read can race
}
