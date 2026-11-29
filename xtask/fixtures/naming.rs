//@ rules: short-ident, bool-literal-arg, magic-number
//@ file: src/queue.rs
use ratatui::layout::Constraint::{Fill, Length};

const SIZE: u32 = 544;

enum Kind {
    First = 7,
}

struct App;

impl App {
    fn cycle_kind(&mut self, forward: bool) {}

    fn run(&mut self, file: File) {
        self.cycle_kind(true); //~ bool-literal-arg
        step(rows, false); //~ bool-literal-arg
        file.read(true);
        std::fs::OpenOptions::new().create(true);
        ratatui::step(rows, false);
        let flag = std::convert::identity(true);
    }
}

fn step(rows: usize, down: bool) {}

fn idents(p: &Path) { //~ short-ident
    let t = now(); //~ short-ident
    for c in text.chars() {} //~ short-ident
    if let Some(v) = item {} //~ short-ident
    match item { Some(w) => {} None => {} } //~ short-ident
    items.iter().map(|e| { let key = e.key(); key }); //~ short-ident
    for i in 0..len {}
    items.iter().map(|e| e.kind());
    items.iter().map(|e| { e.kind() });
    let track = now();
}

fn coords(x: u16, y: u16) {}

fn numbers() {
    let millis = secs * 1000; //~ magic-number
    let ratio = 0.5; //~ magic-number
    let ok = [0, 1, 2, -1];
    open().mode(0o600);
    let grid: [u8; 64] = [0; 64];
    let clock = format!("{}:{:02}", secs / 3600, secs / 60 % 60); //~ magic-number
    assert!(volume <= 100, "volume {volume}"); //~ magic-number
}

fn layout(area: Rect) {
    let rows = Layout::vertical([Constraint::Length(3), Constraint::Min(8), Constraint::Percentage(40)]);
    let cols = Layout::horizontal([Length(24), Fill(1)]).spacing(3); //~ magic-number
}

#[cfg(test)]
mod tests {
    fn answer() {
        let answer = 42;
    }
}

#[tokio::test]
async fn async_test() {
    let answer = 42;
}

#[test]
#[ignore]
fn ignored_test() {
    let answer = 42;
}

#[cfg(all(test, unix))]
mod unix_tests {
    fn answer() {
        let answer = 42;
    }
}

#[cfg(not(test))]
fn production() {
    let answer = 42; //~ magic-number
}

//@ file: xtask/src/rules.rs
fn thresholds() {
    let limit = 80;
}
