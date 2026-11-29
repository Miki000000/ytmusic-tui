//@ rules: lint-allow, todo-marker, blocking-in-async
//@ file: src/app.rs
use std::process::Command;

// lint-allow(todo-marker): tracked upstream
// TODO: x, because y

// lint-allow(todo-marker) //~ lint-allow
// TODO: x, because y //~ todo-marker

// lint-allow(nope): why //~ lint-allow
fn unknown_rule() {}

// lint-allow(todo-marker): stale //~ lint-allow
fn suppresses_nothing() {}

async fn allow_above_the_reported_method() {
    Command::new("x")
        .arg("y")
        // lint-allow(blocking-in-async): measured under 1 ms
        .output();
}

async fn allow_above_the_chain_start_misses_the_method() {
    // lint-allow(blocking-in-async): wrong line //~ lint-allow
    Command::new("x")
        .arg("y")
        .output(); //~ blocking-in-async
}

async fn trailing_allow() {
    std::thread::sleep(d); // lint-allow(blocking-in-async): dedicated thread
}

async fn allow_reaches_past_comments_and_blank_lines() {
    // lint-allow(blocking-in-async): measured
    // a second comment, since reviewers asked for context

    std::thread::sleep(d);
}
