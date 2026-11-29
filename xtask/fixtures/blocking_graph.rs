//@ rules: blocking-in-async, blocking-fs-probe, blocking-transitive, unanalyzable-macro
//@ file: src/config.rs
pub struct Config;

impl Config {
    pub fn load() -> Self {
        std::fs::read_to_string("c");
        Self
    }

    pub fn fresh() -> Self {
        Self
    }

    async fn tick(&self) {
        self.reload(); //~ blocking-transitive
        self.quick();
        Self::load(); //~ blocking-transitive
        Self::fresh();
    }
}

//@ file: src/config_extra.rs
use crate::config::Config;

impl Config {
    pub fn reload(&self) {
        std::fs::read("x");
    }

    pub fn quick(&self) {}
}

//@ file: src/other.rs
pub struct Other;

impl Other {
    pub fn reload(&self) {}
    pub fn quick(&self) {}

    async fn tick(&self) {
        self.reload();
        self.quick();
    }
}

//@ file: src/app.rs
use crate::config::Config;

async fn assoc_fn() {
    Config::load(); //~ blocking-transitive
    Config::fresh();
    crate::config::Config::load(); //~ blocking-transitive
}

async fn builders_in_a_let() {
    let mut cmd = std::process::Command::new("x");
    cmd.arg("y");
    cmd.output(); //~ blocking-in-async
    let handle = std::thread::spawn(work);
    handle.join(); //~ blocking-in-async
    let spared = tokio::process::Command::new("x");
    spared.output();
    let file = std::fs::OpenOptions::new().read(true).open(path); //~ blocking-in-async
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    options.open(path); //~ blocking-in-async
    tokio::fs::OpenOptions::new().read(true).open(path).await;
}

async fn new_blockers() {
    std::thread::scope(|scope| {}); //~ blocking-in-async
    reqwest::blocking::get(url); //~ blocking-in-async
    let client = reqwest::blocking::Client::new(); //~ blocking-in-async
}

async fn awaited_receivers_are_not_paths() {
    entry.file_type().await.is_ok_and(|kind| kind.is_dir());
    let kind = entry.file_type().await?;
    kind.is_dir();
    tokio::fs::metadata(p).await.map(|meta| meta.is_file());
    p.is_dir(); //~ blocking-fs-probe
    let meta = p.metadata(); //~ blocking-fs-probe
}

fn only_probes() {
    if path.is_dir() {}
    path.metadata();
}

async fn probe_only_helper_is_not_a_blocker() {
    only_probes();
}

fn top_blocks() {
    std::fs::read(p);
}

mod inline {
    pub fn blocks() {
        std::fs::read(p);
    }

    async fn sibling() {
        blocks(); //~ blocking-transitive
        self::blocks(); //~ blocking-transitive
        super::top_blocks(); //~ blocking-transitive
    }
}

async fn from_outside() {
    inline::blocks(); //~ blocking-transitive
}

//@ file: src/util.rs
pub fn slow() {
    std::fs::read(p);
}

//@ file: src/glob_user.rs
use crate::util::*;

async fn through_a_glob() {
    slow(); //~ blocking-transitive
}

fn helper_blocks() {
    std::fs::read(p);
}

mod tests {
    use super::*;

    async fn through_super_glob() {
        helper_blocks(); //~ blocking-transitive
    }
}

//@ file: src/macros.rs
async fn unreadable_select() {
    tokio::select! { not an arm } //~ unanalyzable-macro
}

async fn readable_select() {
    tokio::select! {
        _ = tick() => {}
        else => break,
    }
}

//@ file: src/ui.rs
fn ui_helper() {
    std::fs::read(p);
}

//@ file: src/ui/lists.rs
use super::*;

async fn through_the_parent_module_glob() {
    ui_helper(); //~ blocking-transitive
}
