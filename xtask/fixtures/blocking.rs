//@ rules: blocking-in-async, blocking-fs-probe, blocking-transitive, unanalyzable-macro
//@ file: src/store.rs
pub fn load() -> String {
    std::fs::read_to_string("x").unwrap_or_default()
}

pub fn pure() {}

pub fn outer() {
    middle();
}

fn middle() {
    self::inner();
}

fn inner() {
    std::fs::read(p);
}

pub fn ping() {
    pong();
}

fn pong() {
    ping();
}

pub fn ring() {
    ring_back();
}

fn ring_back() {
    ring();
    leaf();
}

fn leaf() {
    std::fs::read(p);
}

//@ file: src/app.rs
use std::fs;
use std::fs::File;
use std::process::Command;

use crate::store;

async fn direct() {
    std::thread::sleep(d); //~ blocking-in-async
    fs::read(p); //~ blocking-in-async
    File::open(p); //~ blocking-in-async
    Command::new("x").output(); //~ blocking-in-async
    let x = rx.recv()?; //~ blocking-in-async
    if let Ok(message) = rx.recv() {} //~ blocking-in-async
    rx.recv_timeout(d); //~ blocking-in-async
    futures::executor::block_on(x); //~ blocking-in-async
    std::io::stdin().read_line(&mut line); //~ blocking-in-async
    let all: Vec<_> = paths.iter().map(|path| std::fs::read(path)).collect(); //~ blocking-in-async
    std::thread::spawn(work).join(); //~ blocking-in-async
    std::net::TcpListener::bind(addr)?.accept(); //~ blocking-in-async
    std::net::UdpSocket::bind(addr)?.recv_from(&mut buf); //~ blocking-in-async
    std::sync::Condvar::wait(&cond, guard); //~ blocking-in-async
    std::sync::Barrier::new(3).wait(); //~ blocking-in-async
}

async fn chained_report_lands_on_the_method() {
    Command::new("x")
        .arg("y")
        .output(); //~ blocking-in-async
}

async fn spared() {
    rx.recv().await;
    tokio::time::timeout(d, rx.recv()).await;
    let fut = rx.recv();
    fut.await;
    spawn_blocking(|| std::fs::read(p));
    std::thread::Builder::new().spawn(move || std::fs::read(p));
    Command::new("x").spawn();
    tokio::time::sleep(d).await;
    let handle = std::io::stdin();
    p.try_exists().await;
    tokio::fs::try_exists(p).await;
    fn helper() {
        std::fs::read(p);
    }
}

fn sync_code_may_block() {
    std::thread::sleep(d);
    if p.is_dir() {}
}

async fn inner_use_shadows_outer() {
    use tokio::process::Command;
    Command::new("x").output().await;
}

mod inner {
    async fn parent_imports_are_not_inherited() {
        fs::read(p);
    }
}

async fn probes() {
    if p.is_dir() {} //~ blocking-fs-probe
    p.metadata(); //~ blocking-fs-probe
}

async fn macros() {
    tokio::select! {
        biased;
        Some(message) = rx.recv() => {}
        _ = tokio::time::sleep(d) => { std::thread::sleep(d); } //~ blocking-in-async
        _ = tick(), if std::fs::exists(p) => {} //~ blocking-in-async
        else => break,
    }
    tokio::select! {
        _ = tick() => idle(),
        else => std::thread::sleep(d), //~ blocking-in-async
    }
    tokio::select! {
        biased;
        _ = tick() => { spawn_blocking(|| std::fs::read(p)); }
    }
    tokio::task::spawn(work).await;
    join!(async { fs::read(p) }); //~ blocking-in-async
    assert!(std::fs::read(p).is_ok()); //~ blocking-in-async
    json!({ "a": 1 });
    tokio::select! { _ = tick() => HashMap::<K, V>::new() } //~ unanalyzable-macro
}

async fn macro_paths_use_the_callers_scope() {
    use tokio::fs;
    assert!(fs::read(p).await.is_ok());
}

fn async_block_inside_a_sync_macro() {
    vec![async { std::fs::read(p) }]; //~ blocking-in-async
}

struct App;

impl App {
    fn read_all(&self) {
        std::fs::read(p);
    }

    async fn run(&self) {
        store::load(); //~ blocking-transitive
        crate::store::pure();
        self.read_all(); //~ blocking-transitive
        store::outer(); //~ blocking-transitive
        store::ping();
        store::ring(); //~ blocking-transitive
    }
}
