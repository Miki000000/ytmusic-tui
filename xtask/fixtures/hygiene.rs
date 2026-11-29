//@ rules: test-without-assertion, deferral-phrase, narrative-comment, blanket-expect, version-suffix-ident, const-named-after-value, unused-underscore-param
//@ file: src/app.rs
#[test]
fn runs_only() { run(); } //~ test-without-assertion

#[tokio::test]
async fn runs_async() { run().await; } //~ test-without-assertion

#[test]
fn asserts() { assert_eq!(run(), 1, "one"); }

#[test]
fn asserts_in_a_helper() { assert_played(&run()); }

#[test]
fn propagates() -> Result<(), Failure> { run()?; Ok(()) }

#[test]
fn returns_the_result() -> Result<(), Failure> { run() }

#[test]
#[should_panic]
fn panics() { run(); }

#[tokio::test]
async fn awaits_and_asserts() { assert!(run().await.is_ok(), "ok"); }

#[test]
fn result_without_failure_point() -> Result<(), Failure> { run(); Ok(()) } //~ test-without-assertion

#[test]
fn result_returns_an_error() -> Result<(), Failure> { run(); if bad() { return Err(Failure); } Ok(()) }

#[test]
fn unwraps() { run().unwrap(); }

#[test]
fn expects() { run().expect("runs"); }

#[test]
fn unwraps_err() { run().unwrap_err(); }

#[test]
fn expects_err() { run().expect_err("fails"); }

#[test]
fn panics_by_hand() { let Some(found) = run() else { panic!("no value") }; }

#[test]
fn unreachable_by_hand() { match run() { Ok(_) => {} Err(_) => unreachable!("never") } }

#[test]
fn only_a_name() { let asserted = run(); } //~ test-without-assertion

#[test]
fn defaults_instead_of_failing() { run().unwrap_or_default(); } //~ test-without-assertion

#[test]
fn question_mark_in_a_closure() { let f = || run()?; f(); } //~ test-without-assertion

#[test]
fn asserts_in_a_detached_thread() { std::thread::spawn(|| assert!(run(), "runs")); } //~ test-without-assertion

#[cfg(not(any(test, unix)))]
fn production_only() {
    // a mock of the player //~ deferral-phrase
}

fn not_a_test() { run(); }

#[cfg(test)]
fn helper() { run(); }

fn strings() {
    let a = "do this for now"; //~ deferral-phrase
    let b = "not yet implemented"; //~ deferral-phrase
    let c = "in a real implementation this would retry"; //~ deferral-phrase
    let d = "kept simple for simplicity"; //~ deferral-phrase
    let e = "stub";
    let f = "temporary fix";
    let g = "a dummy placeholder";
    let h = "known for nowhere";
}

fn comments() {
    // a stub until the api lands //~ deferral-phrase
    run();
    // placeholder //~ deferral-phrase
    run();
    // dummy data //~ deferral-phrase
    run();
    // a temporary workaround, since upstream is slow //~ deferral-phrase
    run();
    // for now we skip it, because it is rare //~ deferral-phrase
    run();
    // not yet implemented, since mpv lacks it //~ deferral-phrase
    run();
    // a mock of the player //~ deferral-phrase
    run();
    // temporary files live in /tmp, since cache is read only
    run();
    // stubborn retries are capped, because mpv hangs
    run();
}

#[cfg(test)]
mod tests {
    // a mock of the player
    fn mocked() {}
    // a stub for the clock //~ deferral-phrase
    fn stubbed() {}
}

fn narrative() {
    // now uses the cache, since reads were slow //~ narrative-comment
    run();
    // previously this blocked, because of the lock //~ narrative-comment
    run();
    // no longer needed, since mpv reports it //~ narrative-comment
    run();
    // changed to a vec, because order matters //~ narrative-comment
    run();
    // as requested, the list is sorted //~ narrative-comment
    run();
    // fixed: off by one, because slices are half open //~ narrative-comment
    run();
    // the cache is used since reads are slow
    run();
}

fn names() {
    let speed = 1;
    let speed_v2 = 1; //~ version-suffix-ident
    let speed_old = 1; //~ version-suffix-ident
    let speed_fixed = 1; //~ version-suffix-ident
    let speed_improved = 1; //~ version-suffix-ident
    let speed_enhanced = 1; //~ version-suffix-ident
    let speed_backup = 1; //~ version-suffix-ident
    let speed_updated = 1; //~ version-suffix-ident
    let speed_refactored = 1; //~ version-suffix-ident
    let speed_new = 1;
    let speed_final = 1;
    let speed_copy = 1;
    let speed_v = 1;
    let solved = 1;
    call_old(speed_v2);
}

fn last() {}

fn lone_suffixes() {
    let api_v2 = 1;
    let create_backup = 1;
    let is_fixed = 1;
    let last_updated = 1;
}

struct Dates;

impl Dates {
    fn first(&self) {}
    fn last_updated(&self) {}

    fn date_updated(&self) {}

    fn create_backup(&self) {}

    fn restore_backup(&self) {}
}

fn parse() {}

fn parse_old() {} //~ version-suffix-ident

fn parse_v2() {} //~ version-suffix-ident

fn render() {}

mod other {
    fn render_v3() {}
}

struct Panel_v2 { //~ version-suffix-ident
    width: u16,
    width_old: u16, //~ version-suffix-ident
    name: u16,
    name_backup: u16, //~ version-suffix-ident
}

struct Panel {}

struct Wrapper_old {} //~ version-suffix-ident

struct Wrapper {}

enum Mode { Fast_v1, Fast, Slow } //~ version-suffix-ident

enum Gear { Low, Low_v1 } //~ version-suffix-ident

const LIMIT: u32 = 9;
const LIMIT_V2: u32 = 9; //~ version-suffix-ident
const SIZE_OLD: u32 = 9;

struct Cache;
struct Cache_old; //~ version-suffix-ident

impl Display for Panel {
    fn fmt_old(&self) {}

    fn fmt(&self) {}
}

impl Cache {
    fn load(&self) {}
}

impl Cache {
    fn load_v2(&self) {} //~ version-suffix-ident
}

const TWO_HUNDRED: u32 = 200; //~ const-named-after-value
const PADDING_3: u16 = 3; //~ const-named-after-value
const N_200: u32 = 200; //~ const-named-after-value
const ONE_THOUSAND_TWENTY_FOUR: u32 = 1024; //~ const-named-after-value
const ZERO: u32 = 0; //~ const-named-after-value
const SEEK_STEP: u32 = 5;
const PADDING: u16 = 3;
const POLL_MS_200: u32 = 250;
const TIMEOUT: u32 = 200;
const TWO_PASSES: u32 = 3;

fn params(_unused: u8, used: u8) {} //~ unused-underscore-param

struct Widget;

impl Widget {
    fn draw(&self, _area: u8) {} //~ unused-underscore-param
    fn on_key(&self, _key: u8) {}
    fn named_twice(_a: u8) {}
}

impl Other {
    fn named_twice(_b: u8) {}
}

fn registered(_event: u8) {}

fn registers() {
    handlers.push(registered);
    call_later(Self::on_key);
}

fn called_only(_event: u8) {} //~ unused-underscore-param

fn caller() {
    called_only(1);
}

impl Trait for Widget {
    fn required(&self, _ignored: u8) {}
}

trait Contract {
    fn hook(&self, _ignored: u8) {}
}

extern "C" fn exported(_arg: u8) {}

#[no_mangle]
fn symbol(_arg: u8) {}

#[get("/")]
fn route(_ctx: u8) {}

fn cfg_gated(_flag: u8) {
    #[cfg(unix)]
    use_it(_flag);
}

fn closure_params() {
    let f = |_x: u8| 1;
}

#[allow(clippy::all)] //~ blanket-expect
fn grouped() {}

#[expect(clippy::pedantic, reason = "legacy")] //~ blanket-expect
fn pedantic() {}

#[allow(warnings)] //~ blanket-expect
fn warned() {}

#[expect(unused, reason = "scaffold")] //~ blanket-expect
fn unusing() {}

#[allow(clippy::nursery, clippy::too_many_lines)] //~ blanket-expect
fn several() {}

#[cfg(test)]
#[allow(clippy::all)] //~ blanket-expect
mod tests {}

#[expect(clippy::too_many_lines, reason = "one match over every key")]
fn long() {}

#[expect(dead_code, reason = "used by the test crate")]
fn single() {}

//@ file: src/inner.rs
#![allow(dead_code)] //~ blanket-expect
#![expect(missing_docs, reason = "binary crate")] //~ blanket-expect

mod ui {
    #![allow(clippy::too_many_lines)] //~ blanket-expect
}

//@ file: src/clean.rs
#[expect(clippy::too_many_lines, reason = "one match over every key")]
fn precise() {
    // the cache is used since reads are slow
    let speed = 1;
}

const SEEK_STEP: u32 = 5;

#[test]
fn checked() { assert!(run(), "runs"); }

fn tidy(used: u8) {}
